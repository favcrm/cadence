//! The I2 write path: the four cross-site guards (`write_guard`), the
//! write-route dispatcher (`write_route`) and every mutating handler it
//! fans out to, plus the shared response plumbing (`send`, `coded_response`,
//! `write_reply`) the read side reuses.

mod http;
mod projects;
mod settings;
#[cfg(test)]
mod tests;

pub(crate) use http::{
    agent_roots, artifact_response, busy_response, coded_response, guard_fail, header_value,
    origin_allowed, parse_json, parse_multipart, proxied_actor, read_body, request_identity, send,
    tailnet_host, tailnet_proxy, with_agents, write_err, write_guard, write_reply, HttpResp,
    BUSY_RETRY_AFTER_SECS, JSON_CAP,
};
pub(crate) use projects::{
    issue_payloads, post_agent, post_agent_profile, post_project, post_report,
};
#[cfg(test)]
pub(crate) use settings::health_supports_model_defaults;
pub(crate) use settings::{
    activity_pm, agent_settings_get, agent_settings_post, model_defaults_get, model_defaults_post,
};

use std::path::Path;

use cadence_core::board_api::{CommentReq, LinkReq, NewIssueReq, PatchReq, RefReq};
use serde_json::{json, Value};
use tiny_http::{Method, Request};

use super::endpoints::RouteId;
use super::operator::RouteClass;
use super::serve::{err_response, json_response};
use super::ServeOpts;
use super::{
    app_assistant, app_audiences, app_content, app_contexts, app_explorer, app_media, app_records,
    app_release, app_runs, app_screens, app_social_drafts, approvals, apps, business_templates,
    connections, credential_entry, crm_send, crm_smtp, endpoints, home, lane, operator, routines,
    social_publish, stages, threads, updates, whatsapp, wiki, workflows,
};
use crate::client;
use crate::error::Error;
use crate::issue::{model, write as issue_write, Pm};
use http::explorer_write;
use projects::{
    post_deliverable_decide, post_deliverable_submit, project_archive_write, project_policy_write,
    relay_agent_project_rpc, relay_business_rpc,
};

/// Dispatch POST/PATCH/DELETE on the write routes. Every route passes
/// `write_guard` before reading a body or touching the PM dir, and every
/// op goes through `issue::write` — one write path for CLI and API.
#[allow(clippy::too_many_arguments)]
pub(crate) fn write_route(
    mut request: Request,
    method: &Method,
    path: &str,
    query: &dyn Fn(&str) -> Option<String>,
    state_dir: &Path,
    pm_dir: &Path,
    opts: &ServeOpts,
    send: &dyn Fn(Request, HttpResp),
) {
    // CAD-1664: every route the endpoint table owns dispatches from its row —
    // method, admission class and bound parameters in one declaration, so the
    // dispatcher and `route_class` cannot disagree. A path no row owns falls
    // through to the remaining chain below, unchanged.
    if let Some(bound) = endpoints::resolve_or_path(method.as_str(), path) {
        let endpoint = bound.endpoint;
        // Admission runs before the method check for every non-Session row:
        // a read-only board or an unauthenticated caller used to refuse these
        // paths before the arm's own 405, and must still.
        let caller = if endpoint.class == RouteClass::Session {
            None
        } else {
            match operator::admit(&request, method.as_str(), path, state_dir, opts) {
                Ok(caller) => caller,
                Err(resp) => {
                    send(request, resp);
                    return;
                }
            }
        };
        if endpoint.method != method.as_str() {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        // Validators run after admission, so an unauthenticated caller still
        // sees the same refusal it saw before the migration.
        if let Some(resp) = bound.invalid() {
            send(request, resp);
            return;
        }
        let resp = match endpoint.id {
            // The read rows never reach this dispatcher: `read_dispatch`
            // answers them from `handle` before a write is considered.
            RouteId::WorkspaceList
            | RouteId::WorkspaceShow
            | RouteId::ConversationsRead
            | RouteId::ArtifactRead
            | RouteId::ArtifactVersions
            | RouteId::AgentDetail
            | RouteId::AgentRoles
            | RouteId::AutomaticUpdatesGet
            | RouteId::MemberAccessGet
            | RouteId::ProjectLifecycle
            | RouteId::ProjectFinancialsGet => {
                err_response(500, "a read row reached the write dispatcher")
            }
            RouteId::SessionOpen => operator::open(&mut request, state_dir, opts),
            RouteId::SessionLogout => operator::logout(&request, state_dir, opts),
            RouteId::SessionDeviceCode => operator::device_code(&mut request, state_dir, opts),
            RouteId::SessionDevicePoll => operator::device_poll(&mut request, state_dir, opts),
            RouteId::WorkspaceInstall => {
                apps::workspace(&mut request, state_dir, "app_workspace_install", None)
            }
            RouteId::WorkspaceCheck => {
                apps::workspace(&mut request, state_dir, "app_workspace_install_check", None)
            }
            RouteId::WorkspaceUpload => apps::workspace_upload(&mut request, state_dir),
            RouteId::WorkspaceUploadCheck => apps::workspace_upload_check(&mut request, state_dir),
            RouteId::WorkspaceMigrate => {
                apps::workspace(&mut request, state_dir, "app_workspace_migrate", None)
            }
            RouteId::CatalogRecover => apps::workspace(
                &mut request,
                state_dir,
                "app_workspace_migration_recover",
                bound.get("id"),
            ),
            RouteId::WorkspaceRecover => apps::workspace(
                &mut request,
                state_dir,
                "app_workspace_recover",
                bound.get("id"),
            ),
            RouteId::WorkspaceUpgrade => apps::workspace(
                &mut request,
                state_dir,
                "app_workspace_upgrade",
                bound.get("id"),
            ),
            RouteId::WorkspaceUpgradeCheck => apps::workspace(
                &mut request,
                state_dir,
                "app_workspace_upgrade_check",
                bound.get("id"),
            ),
            RouteId::WorkspaceUpgradeRecover => apps::workspace(
                &mut request,
                state_dir,
                "app_workspace_upgrade_recover",
                bound.get("id"),
            ),
            RouteId::Conversations => {
                let relay = operator::public_relay(&request, opts);
                threads::post_conversation(
                    &mut request,
                    state_dir,
                    crate::master::ALIAS,
                    bound.get("id"),
                    relay,
                )
            }
            RouteId::ExplorerUpdateCheck => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::UpdateCheck,
                bound.get("id"),
            ),
            RouteId::AutomaticUpdatesSet => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::AutomaticUpdatesSet,
                bound.get("id"),
            ),
            RouteId::ExplorerRemovePreview => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::RemovePreview,
                bound.get("id"),
            ),
            RouteId::ExplorerRemove => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::Remove,
                bound.get("id"),
            ),
            RouteId::ExplorerRestore => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::Restore,
                bound.get("id"),
            ),
            RouteId::MemberAccessGrant => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::MemberAccessGrant,
                bound.get("id"),
            ),
            RouteId::MemberAccessRevoke => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::MemberAccessRevoke,
                bound.get("id"),
            ),
            RouteId::Mount => app_screens::mount(
                &mut request,
                state_dir,
                opts,
                bound.get("id").unwrap_or_default(),
                bound.get("tag").unwrap_or_default(),
            ),
            RouteId::UpdateStart => updates::start(state_dir, opts),
            RouteId::UpdateCheck => updates::check_now(state_dir),
            RouteId::SettingsAgents => agent_settings_post(&mut request, state_dir, None),
            RouteId::SettingsAgentsCatalog => {
                agent_settings_post(&mut request, state_dir, Some("catalog"))
            }
            RouteId::SettingsAgentsSync => {
                agent_settings_post(&mut request, state_dir, Some("sync"))
            }
            RouteId::SettingsAgentsPreview => {
                agent_settings_post(&mut request, state_dir, Some("preview"))
            }
            RouteId::ModelDefaults => model_defaults_post(&mut request, state_dir),
            RouteId::Locale => super::locale::post(&mut request, state_dir, opts),
            RouteId::TimeZone => super::time_zone::post(&mut request, state_dir, opts),
            RouteId::Reports => match caller.as_ref() {
                Some(caller) => post_report(&mut request, state_dir, pm_dir, caller),
                None => err_response(500, "unadmitted write"),
            },
            RouteId::AgentRegister => post_agent(&mut request, state_dir),
            RouteId::AgentProfileCreate => post_agent_profile(&mut request, state_dir),
            RouteId::ProjectCreate => post_project(&mut request, state_dir),
            // CAD-1950: the one writer for a project's access policy — the
            // same `set_project_policy` the CLI calls, so version bumping,
            // grant validation and the commit cannot diverge.
            RouteId::ProjectPolicy => match caller.as_ref() {
                Some(caller) => project_policy_write(
                    &mut request,
                    pm_dir,
                    bound.get("key").unwrap_or_default(),
                    caller.actor(),
                ),
                None => err_response(500, "unadmitted write"),
            },
            RouteId::ProjectArchive | RouteId::ProjectRestore => match caller.as_ref() {
                Some(caller) => project_archive_write(
                    &mut request,
                    state_dir,
                    pm_dir,
                    bound.get("key").unwrap_or_default(),
                    caller.actor(),
                    bound.endpoint.id == RouteId::ProjectArchive,
                ),
                None => err_response(500, "unadmitted write"),
            },
            RouteId::ProjectPatch => relay_business_rpc(
                &mut request,
                state_dir,
                "project_patch",
                &[("key", bound.get("key").unwrap_or_default())],
                false,
            ),
            RouteId::MilestoneCreate => relay_business_rpc(
                &mut request,
                state_dir,
                "milestone_upsert",
                &[("project", bound.get("key").unwrap_or_default())],
                true,
            ),
            RouteId::IssueDeliverableSubmit => match caller.as_ref() {
                Some(caller) => post_deliverable_submit(
                    &mut request,
                    state_dir,
                    pm_dir,
                    bound.get("issue").unwrap_or_default(),
                    caller,
                ),
                None => err_response(500, "unadmitted write"),
            },
            RouteId::IssueDeliverableDecide => post_deliverable_decide(
                &mut request,
                state_dir,
                pm_dir,
                bound.get("issue").unwrap_or_default(),
            ),
            RouteId::ProjectBudgetUpsert => relay_business_rpc(
                &mut request,
                state_dir,
                "project_budget_upsert",
                &[("project", bound.get("key").unwrap_or_default())],
                false,
            ),
            RouteId::ProjectVariationPropose => relay_agent_project_rpc(
                &mut request,
                state_dir,
                pm_dir,
                bound.get("key").unwrap_or_default(),
                caller.as_ref(),
                "project_variation_propose",
                true,
            ),
            RouteId::ProjectVariationApprove => relay_business_rpc(
                &mut request,
                state_dir,
                "project_variation_approve",
                &[
                    ("project", bound.get("key").unwrap_or_default()),
                    ("id", bound.get("item").unwrap_or_default()),
                ],
                false,
            ),
            RouteId::ProjectQuotationDraft => relay_agent_project_rpc(
                &mut request,
                state_dir,
                pm_dir,
                bound.get("key").unwrap_or_default(),
                caller.as_ref(),
                "project_quotation_draft",
                true,
            ),
            RouteId::ProjectVendorQuoteAward => relay_business_rpc(
                &mut request,
                state_dir,
                "project_vendor_quote_award",
                &[
                    ("project", bound.get("key").unwrap_or_default()),
                    ("id", bound.get("item").unwrap_or_default()),
                ],
                false,
            ),
            RouteId::ProjectClientQuoteAdvance => relay_business_rpc(
                &mut request,
                state_dir,
                "project_client_quote_advance",
                &[
                    ("project", bound.get("key").unwrap_or_default()),
                    ("id", bound.get("item").unwrap_or_default()),
                ],
                false,
            ),
            RouteId::ProjectBillSubmit => relay_agent_project_rpc(
                &mut request,
                state_dir,
                pm_dir,
                bound.get("key").unwrap_or_default(),
                caller.as_ref(),
                "project_bill_submit",
                true,
            ),
            RouteId::ProjectClientInvoiceDraft => relay_business_rpc(
                &mut request,
                state_dir,
                "project_client_invoice_draft",
                &[
                    ("project", bound.get("key").unwrap_or_default()),
                    ("id", bound.get("item").unwrap_or_default()),
                ],
                false,
            ),
            RouteId::ProjectVendorBillApprove => relay_business_rpc(
                &mut request,
                state_dir,
                "project_vendor_bill_approve",
                &[
                    ("project", bound.get("key").unwrap_or_default()),
                    ("id", bound.get("item").unwrap_or_default()),
                ],
                false,
            ),
            RouteId::ProjectVendorAssign => relay_business_rpc(
                &mut request,
                state_dir,
                "project_vendor_assign",
                &[("project", bound.get("key").unwrap_or_default())],
                true,
            ),
            RouteId::ProjectShareLinkCreate => relay_business_rpc(
                &mut request,
                state_dir,
                "project_share_link_create",
                &[("project", bound.get("key").unwrap_or_default())],
                true,
            ),
            RouteId::ProjectShareLinkRevoke => relay_business_rpc(
                &mut request,
                state_dir,
                "project_share_link_revoke",
                &[
                    ("project", bound.get("key").unwrap_or_default()),
                    ("id", bound.get("item").unwrap_or_default()),
                ],
                false,
            ),
            RouteId::CatalogInstall => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::CatalogInstall,
                None,
            ),
            RouteId::CatalogGitCheck => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::CatalogGitCheck,
                None,
            ),
            RouteId::CatalogRequest => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::CatalogRequest,
                None,
            ),
            RouteId::FavoriteSet => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::FavoriteSet,
                None,
            ),
            RouteId::FavoriteDefault => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::FavoriteDefault,
                None,
            ),
            RouteId::FavoriteOpened => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::FavoriteOpened,
                None,
            ),
            RouteId::RequestDismiss => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::RequestDismiss,
                None,
            ),
        };
        send(request, resp);
        return;
    }
    // Setup is detect only in the board: applying a fix is the
    // operator's command to run (CAD-327).
    if path == "/api/setup" {
        send(
            request,
            err_response(405, "setup is read-only here — GET only"),
        );
        return;
    }
    // CAD-786: the recipient's one-click unsubscribe — the token in
    // the path is the credential, so the write bypasses the board's
    // session gate entirely (classified `RecipientToken` in
    // `operator::WRITE_ROUTES`). Only the exact 43-char minted shape
    // reaches the daemon; anything else is a plain 404.
    if path.starts_with("/unsubscribe/") {
        match (crm_send::unsubscribe_token(path), *method == Method::Post) {
            (Some(token), true) => {
                let response = crm_send::unsubscribe_redeem(&token, state_dir);
                send(request, response);
            }
            (Some(_), false) => send(request, err_response(405, "method not allowed")),
            (None, _) => send(request, err_response(404, "not found")),
        }
        return;
    }
    // CAD-313: every other write is admitted HERE by its class in
    // `operator::WRITE_ROUTES` (unlisted: operator-only) before any
    // handler runs; the handlers below check no caller themselves.
    let caller = match operator::admit(&request, method.as_str(), path, state_dir, opts) {
        Ok(caller) => caller,
        Err(resp) => {
            send(request, resp);
            return;
        }
    };
    // Monitor acknowledgement: this is a daemon-owned durable write, kept
    // beside (and behind the same browser write guards as) tracker writes.
    // The UI never mutates the monitor SQLite store directly, which keeps a
    // board built from a newer binary compatible with an older live daemon.
    if let Some(tail) = path.strip_prefix("/api/monitors/") {
        let mut segs = tail.split('/');
        let monitor = segs.next().unwrap_or_default();
        let alerts = segs.next().unwrap_or_default();
        let seq = segs.next().unwrap_or_default();
        let ack = segs.next().unwrap_or_default();
        let shape_ok = *method == Method::Post
            && !monitor.is_empty()
            && alerts == "alerts"
            && seq.parse::<i64>().is_ok_and(|n| n > 0)
            && ack == "ack"
            && segs.next().is_none();
        if !shape_ok {
            send(request, err_response(404, "no such monitor write route"));
            return;
        }
        let Some(caller) = caller else {
            send(request, err_response(500, "unadmitted write"));
            return;
        };
        // `MonitorAlert` uses the protocol identifier grammar for its audit
        // actor.  The browser actor includes a display suffix, so record
        // the derived author — `operator`, or the pane's alias — rather
        // than passing an invalid or user-controlled value to the daemon.
        let seq = seq.parse::<i64>().unwrap_or_default();
        match client::rpc(
            state_dir,
            "monitor_alert_ack",
            json!({"monitor": monitor, "alert": seq, "by": caller.author()}),
        ) {
            Ok(value) => send(
                request,
                json_response(json!({"ok": true, "alert": value["alert"]})),
            ),
            Err(error) => send(request, err_response(400, &error.to_string())),
        }
        return;
    }

    // Memory curation: POST /api/memories/<project>/<slug>/accept|reject.
    // The CSRF/write guards still run first, but HTTP cannot prove the
    // native socket/PTY identity required by the memory daemon. Refuse
    // explicitly instead of proxying the UI server's peer as a PM.
    if let Some(tail) = path.strip_prefix("/api/memories/") {
        let mut segs = tail.splitn(3, '/');
        let (key, slug, verb) = (
            segs.next().unwrap_or_default(),
            segs.next().unwrap_or_default(),
            segs.next(),
        );
        let shape_ok = matches!(verb, Some("accept" | "reject"))
            && *method == Method::Post
            && !key.is_empty()
            && crate::memory::valid_slug(slug);
        if !shape_ok {
            send(request, err_response(404, "no such write route"));
            return;
        }
        if opts.read_only {
            send(
                request,
                guard_fail("read_only", "board is read-only — writes are disabled"),
            );
            return;
        }
        if let Err(resp) = write_guard(&request, "application/json", opts) {
            send(request, resp);
            return;
        }
        let _ = (key, slug, verb);
        send(
            request,
            write_err(&Error::rejected(
                "memory curation through HTTP is unsupported — use an authenticated native agent endpoint",
            )),
        );
        return;
    }
    // The operator's plan decision (CAD-328 → CAD-360 RPCs) and answer
    // to a question report (CAD-341) — guarded, operator-only, inside
    // `home`.
    if let Some(id) = home::idea_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let Some(caller) = &caller else {
            send(request, err_response(500, "unadmitted write"));
            return;
        };
        let resp = home::decide_idea(&mut request, state_dir, pm_dir, caller.actor(), id);
        send(request, resp);
        return;
    }
    if let Some((epic, verb)) = home::plan_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = home::decide_plan(&mut request, state_dir, epic, verb);
        send(request, resp);
        return;
    }
    // CAD-1393: company template and draft writes — OperatorOnly in
    // `WRITE_ROUTES`, admitted above; the handler relays the daemon RPC.
    if let Some(route) = business_templates::route(path) {
        // Intake is a POST that stores nothing, admitted as OperatorOnly like
        // every other template write (WRITE_ROUTES); the daemon reads it only.
        if *method != Method::Post
            || !(business_templates::is_write(&route)
                || matches!(
                    route,
                    business_templates::Route::Intake | business_templates::Route::DocumentExport
                ))
        {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let Some(caller) = &caller else {
            send(request, err_response(500, "unadmitted write"));
            return;
        };
        let resp = business_templates::handle_write(&mut request, state_dir, caller, route);
        send(request, resp);
        return;
    }
    // CAD-1218: the operator's PR-head approval and its revoke — guarded,
    // operator-only, and only a `Caller::Operator` inside `approvals`.
    if let Some(route) = approvals::route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let Some(caller) = &caller else {
            send(request, err_response(500, "unadmitted write"));
            return;
        };
        let resp = approvals::handle(&mut request, state_dir, caller, route);
        send(request, resp);
        return;
    }
    // CAD-431: the operator's merge decision — guarded, operator-only,
    // inside `home`.
    if let Some((id, verb)) = home::delivery_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let Some(caller) = &caller else {
            send(request, err_response(500, "unadmitted write"));
            return;
        };
        let resp = home::decide_delivery(&mut request, state_dir, caller.actor(), id, verb);
        send(request, resp);
        return;
    }
    // An epic stage move (CAD-432) — relayed to the daemon's
    // `epic_stage`, operator-only on the board (see `stages`).
    if let Some(epic) = stages::stage_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = stages::move_stage(&mut request, state_dir, epic);
        send(request, resp);
        return;
    }
    // A workflow run (CAD-496) — relayed to the daemon's
    // `plan_propose`, operator-only on the board (see `workflows`).
    if let Some((key, name)) = workflows::propose_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = workflows::propose(&mut request, state_dir, key, name);
        send(request, resp);
        return;
    }
    if let Some(route) = app_assistant::route(path) {
        if route.is_read() {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let context = query("context_id")
            .map(|value| format!("context_id={value}"))
            .unwrap_or_default();
        let relay = operator::public_relay(&request, opts);
        let response =
            app_assistant::handle_with_relay(&mut request, state_dir, route, &context, relay);
        send(request, response);
        return;
    }
    if let Some(route) = app_contexts::route(path) {
        let writable = matches!(route, app_contexts::Route::List(_)) || !route.is_read();
        if *method != Method::Post || !writable {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_contexts::handle(&mut request, state_dir, route, true);
        send(request, response);
        return;
    }
    if let Some(route) = app_audiences::route(path) {
        let writable = !route.is_read();
        if *method != Method::Post || !writable {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_audiences::handle(&mut request, state_dir, route, true);
        send(request, response);
        return;
    }
    if let Some(route) = app_records::route(path) {
        let writable = matches!(route, app_records::Route::List(..)) || !route.is_read();
        if *method != Method::Post || !writable {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let relay = operator::public_relay(&request, opts);
        let response = app_records::handle(&mut request, state_dir, route, true, relay);
        send(request, response);
        return;
    }
    if let Some(route) = app_content::route(path) {
        let writable = !route.is_read();
        if *method != Method::Post || !writable {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let relay = operator::public_relay(&request, opts);
        let response = app_content::handle(&mut request, state_dir, route, true, relay);
        send(request, response);
        return;
    }
    if let Some(route) = routines::route(path) {
        if *method != Method::Post || !route.is_writable() {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = routines::handle_write(&mut request, state_dir, route);
        send(request, response);
        return;
    }
    if let Some(route) = connections::route(path) {
        let writable = matches!(route, connections::Route::List) || !route.is_read();
        if *method != Method::Post || !writable {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = connections::handle(&mut request, state_dir, route, true);
        send(request, response);
        return;
    }
    // CAD-1085: the trusted credential-entry writes. `admit` ran above as
    // OperatorOnly; these relays then re-prove the operator in the daemon
    // and bind the form nonce to the live browser session.
    if let Some(route) = credential_entry::route(path) {
        if *method != Method::Post
            || matches!(
                route,
                credential_entry::Route::Show(_) | credential_entry::Route::ManagementStatus
            )
        {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = credential_entry::handle_write(&mut request, state_dir, opts, route);
        send(request, response);
        return;
    }
    // CAD-785: every CRM SMTP route is operator-proof POST-only —
    // there is no read section, so even `show` requires the full
    // operator session, exactly like the daemon RPC it relays.
    if let Some(route) = crm_smtp::route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = crm_smtp::handle(&mut request, state_dir, route);
        send(request, response);
        return;
    }
    // CAD-1562: every WhatsApp route is operator-proof POST-only, reads
    // included, exactly like the daemon RPCs it relays.
    if let Some(route) = whatsapp::route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = whatsapp::handle(&mut request, state_dir, route);
        send(request, response);
        return;
    }
    // CAD-786: the send verbs — operator-proof POST-only writes,
    // exactly like the daemon RPCs they relay.
    if let Some(route) = crm_send::route(path) {
        // Origin is both: POST writes it, GET reads it (read
        // dispatch below takes the GET).
        let write = !route.is_read() || route.is_origin();
        if *method != Method::Post || !write {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = crm_send::handle_write(&mut request, state_dir, route);
        send(request, response);
        return;
    }
    if let Some(route) = app_release::route(path) {
        if *method != Method::Post || !route.is_write() {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_release::handle(&mut request, state_dir, route, true);
        send(request, response);
        return;
    }
    if let Some(route) = app_runs::route(path) {
        let writable =
            matches!(route, app_runs::Route::List | app_runs::Route::Team(_)) || !route.is_read();
        if *method != Method::Post || !writable {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let relay = operator::public_relay(&request, opts);
        let response =
            app_runs::handle_with_relay(&mut request, state_dir, route, true, relay, opts);
        send(request, response);
        return;
    }
    if let Some(route) = social_publish::route(path) {
        let writable = matches!(route, social_publish::Route::List) || !route.is_read();
        if *method != Method::Post || !writable {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = social_publish::handle(&mut request, state_dir, route, true);
        send(request, response);
        return;
    }
    // CAD-1177: the standalone tool invoke — OperatorOnly write route,
    // relays the live session + mount action context to `app_tool_invoke`.
    if app_screens::tool_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_screens::tool_invoke(&mut request, state_dir, opts);
        send(request, response);
        return;
    }
    // CAD-1177: the host's mount-teardown revoke — OperatorOnly write
    // route, relays the live session + the mount's action token.
    if app_screens::tool_revoke_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_screens::tool_revoke(&mut request, state_dir, opts);
        send(request, response);
        return;
    }
    // CAD-1365: the media catalog read — OperatorOnly write route (the
    // unlisted fail-closed default), relays the request's proven session
    // + mount action token to `app_media_read`. Closed body
    // `{action_token, input}`; a body credential/scope field is 400.
    if app_media::read_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_media::media_read(&mut request, state_dir, opts);
        send(request, response);
        return;
    }
    if app_media::chat_attach_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_media::media_chat_attach(&mut request, state_dir, opts);
        send(request, response);
        return;
    }
    // CAD-1365: the media catalog publish — the same unlisted
    // OperatorOnly write-route fallback, relays the request's proven
    // session + mount action token to `app_media_publish`. Closed body
    // `{action_token, asset_id, expected_revision, request_id}`; a body
    // credential/scope field is 400.
    if app_media::publish_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_media::media_publish(&mut request, state_dir, opts);
        send(request, response);
        return;
    }
    // CAD-1365: the original download — the same unlisted OperatorOnly
    // write-route fallback, relays the request's proven session + mount
    // action token to `app_media_original` and streams the verified
    // bytes back. Closed body `{action_token, asset_id}`; a body
    // credential/ref/scope field is 400 before dispatch.
    // CAD-1962: copy one retained image into the shared workspace
    // library. Closed body `{action_token, receipt_id, request_id}`; a
    // body credential/scope field is 400 before dispatch.
    if app_media::import_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_media::media_import(&mut request, state_dir, opts);
        send(request, response);
        return;
    }
    if app_media::original_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_media::media_original(&mut request, state_dir, opts);
        send(request, response);
        return;
    }
    if let Some(action) = app_social_drafts::route(path) {
        let response = app_social_drafts::handle(&mut request, state_dir, opts, action);
        send(request, response);
        return;
    }
    // CAD-996: operator-only bounded manual bundle upload — a `{files}` map
    // staged to a server-derived external temp dir (NOT under pm.dir, which
    // the installer refuses as a source), then installed via the unchanged
    // source-path installer. OperatorOnly in WRITE_ROUTES.
    // An app approval (CAD-557) — relayed to the daemon's
    // `app_approve`, operator-only on the board (see `apps`).
    if let Some((key, name)) = apps::approve_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = apps::approve(&mut request, state_dir, key, name);
        send(request, resp);
        return;
    }
    // An app revocation (CAD-577) — relayed to the daemon's
    // `app_revoke`, operator-only on the board (see `apps`).
    if let Some((key, name)) = apps::revoke_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = apps::revoke(&mut request, state_dir, key, name);
        send(request, resp);
        return;
    }
    // The app's default team (CAD-577) — relayed to the daemon's
    // `app_set_team`, operator-only on the board (see `apps`).
    if let Some((key, name)) = apps::team_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = apps::set_team(&mut request, state_dir, key, name);
        send(request, resp);
        return;
    }
    // "Add worker" (CAD-577) — relayed to the daemon's `app_add_worker`,
    // operator-only on the board (see `apps`).
    if let Some((key, name)) = apps::worker_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = apps::add_worker(&mut request, state_dir, key, name);
        send(request, resp);
        return;
    }
    if let Some(id) = home::answer_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let Some(caller) = &caller else {
            send(request, err_response(500, "unadmitted write"));
            return;
        };
        let resp = home::answer(&mut request, state_dir, pm_dir, caller.actor(), id);
        send(request, resp);
        return;
    }
    // CAD-606: operator Kick off. `admit` already required an operator
    // session; the handler relays `issue_kickoff`, which checks the
    // connection again.
    if let Some(id) = home::kickoff_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        if let Ok(pm) = Pm::at(pm_dir) {
            if let Ok((proj, _)) = crate::issue::write::issue_dir(&pm, id) {
                if let Err(e) = crate::issue::write::require_project_active(&proj) {
                    send(request, write_err(&e));
                    return;
                }
            }
        }
        let resp = home::post_kickoff(&mut request, state_dir, pm_dir, id);
        send(request, resp);
        return;
    }
    // The composer's slash commands and Stop (CAD-551) — operator-only,
    // relayed to the daemon's `master_command`; `home::master_command`
    // refuses every verb outside its own allowlist before the relay.
    if path == "/api/master/command" {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = home::master_command(&mut request, state_dir);
        send(request, resp);
        return;
    }
    // CAD-1817: the workspace coordinator's identity write. OperatorOnly in
    // `WRITE_ROUTES` (admitted above); the handler narrows the body and the
    // daemon proves the operator connection again.
    if path == "/api/master/identity" {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = home::master_identity(&mut request, state_dir);
        send(request, resp);
        return;
    }
    // CAD-1168: the chat attachment upload — OperatorOnly in
    // `WRITE_ROUTES` (admitted above with the multipart carve-out);
    // the handler streams the part into staging and relays
    // `chat_file_upload` over the board's operator connection.
    if path == "/api/chat/upload" {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let proof = operator::chat_upload_session_proof(&request, opts);
        let resp = threads::post_upload(&mut request, state_dir, proof);
        send(request, resp);
        return;
    }
    // CAD-1853: cloud-agent writes. `WRITE_ROUTES` classifies them
    // OperatorOnly and `admit` ran before this handler, so a peer or
    // forged-identity caller never reaches the daemon relay.
    if let Some(tail) = path.strip_prefix("/api/cloud-agents/") {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let mut segments = tail.split('/');
        let id = segments.next().unwrap_or_default();
        let handled = if id.is_empty() || id.contains('?') {
            err_response(400, "bad cloud agent id")
        } else {
            match (segments.next(), segments.next(), segments.next()) {
                (Some("messages"), None, None) => {
                    super::cloud_agents::post_message(&mut request, state_dir, id)
                }
                (Some("operations"), Some(operation), Some("read"))
                    if segments.next().is_none() =>
                {
                    super::cloud_agents::post_read(&mut request, state_dir, id, operation)
                }
                _ => err_response(404, "no such cloud agent write route"),
            }
        };
        send(request, handled);
        return;
    }
    // The operator's chat message to an agent (CAD-319) — guarded and
    // caller-attributed inside `threads::post_message`.
    if let Some((alias, sub)) = threads::route(path) {
        if *method != Method::Post || !matches!(sub, Some("messages" | "conversations")) {
            send(request, err_response(404, "no such thread write route"));
            return;
        }
        let resp = if sub == Some("conversations") {
            let relay = operator::public_relay(&request, opts);
            threads::post_conversation(&mut request, state_dir, alias, None, relay)
        } else {
            match operator::public_relay(&request, opts) {
                operator::PublicRelay::Missing => {
                    send(
                        request,
                        err_response(401, "board session required for this chat"),
                    );
                    return;
                }
                relay => {
                    let proof = operator::chat_upload_session_proof(&request, opts);
                    threads::post_message(&mut request, state_dir, alias, proof, relay)
                }
            }
        };
        send(request, resp);
        return;
    }
    // CAD-810 / CAD-821: the topic writes — operator-only (the admit gate
    // above classifies each as `OperatorOnly`), relayed to the daemon's
    // topic verbs, which re-prove the connection.
    if path == "/api/topics" {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = super::topics::create(state_dir, &mut request);
        send(request, resp);
        return;
    }
    if let Some((id, sub)) = super::topics::route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = match sub {
            Some("subscribers") => super::topics::membership(state_dir, id, &mut request),
            Some("posts") => super::topics::publish(state_dir, id, &mut request),
            Some("requests") => super::topics::request(state_dir, id, &mut request),
            _ => err_response(404, "no such topic write route"),
        };
        send(request, resp);
        return;
    }
    // The Needs-you rail's snooze/dismiss (CAD-574) — operator-only,
    // relayed to the daemon's `needs_dismiss`.
    if let Some((id, verb)) = home::permission_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = home::decide_permission(&mut request, state_dir, id, verb);
        send(request, resp);
        return;
    }
    if let Some(verb) = home::needs_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = home::decide_need(&mut request, state_dir, verb);
        send(request, resp);
        return;
    }
    // The rail's agent resume/unfence (CAD-574) — operator-only on the
    // board; the daemon's own rules for each verb still apply.
    if let Some((alias, verb)) = home::agent_action_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = home::agent_action(&mut request, state_dir, alias, verb);
        send(request, resp);
        return;
    }
    // CAD-608: the issue page's lane. Admitted above (operator-only);
    // the handler then relays on an operator assertion so an in-process
    // board test reaches the daemon's operator gate. Production builds
    // leave that assertion as a no-op — the board process is the proof.
    if let Some(tail) = path.strip_prefix("/api/issues/") {
        if let Some((id, verb)) = lane::write_target(tail) {
            if *method != Method::Post {
                send(request, err_response(405, "method not allowed"));
                return;
            }
            if let Ok(pm) = Pm::at(pm_dir) {
                if let Ok((proj, _)) = crate::issue::write::issue_dir(&pm, id) {
                    if let Err(e) = crate::issue::write::require_project_active(&proj) {
                        send(request, write_err(&e));
                        return;
                    }
                }
            }
            let resp = lane::post(&mut request, state_dir, id, verb);
            send(request, resp);
            return;
        }
    }
    // The wiki routes (CAD-580): the caller `admit` derived rides
    // `wiki_as` to the daemon — writes and uploads relay, paths and
    // ACLs are the daemon's, the board only ever shrinks a caller.
    if let Some(tail) = path.strip_prefix("/api/wiki/") {
        let Some(caller) = caller else {
            send(request, err_response(500, "unadmitted write"));
            return;
        };
        let relay = operator::public_relay(&request, opts);
        let resp = wiki::write(
            &mut request,
            method,
            tail,
            &caller,
            query,
            (state_dir, pm_dir),
            relay,
        );
        send(request, resp);
        return;
    }
    let Some(rest) = path.strip_prefix("/api/issues") else {
        send(request, err_response(404, "no such write route"));
        return;
    };
    let (id, sub) = if rest.is_empty() {
        (None, None)
    } else if let Some(tail) = rest.strip_prefix('/') {
        let mut segs = tail.splitn(2, '/');
        (Some(segs.next().unwrap_or_default()), segs.next())
    } else {
        send(request, err_response(404, "no such write route"));
        return;
    };
    // Route shape → expected method. A known shape with the wrong
    // method is 405; an unknown shape is 404.
    let known_sub = matches!(sub, Some("links" | "refs" | "comments" | "artifacts"));
    let shape_ok = matches!(
        (id.is_some(), sub, method),
        (false, None, &Method::Post)
            | (true, None, &Method::Patch)
            | (true, Some("links"), &Method::Post | &Method::Delete)
            | (true, Some("refs" | "comments" | "artifacts"), &Method::Post)
    );
    if !shape_ok {
        let code = if id.is_none() && sub.is_none() || known_sub || (id.is_some() && sub.is_none())
        {
            405
        } else {
            404
        };
        send(request, err_response(code, "no such write route"));
        return;
    }
    let Some(caller) = caller else {
        send(request, err_response(500, "unadmitted write"));
        return;
    };
    let actor = caller.actor().to_string();
    // Project authorization uses the verified subject, not the attribution
    // handle, which can collide after sanitization.
    let spelling = operator::policy_caller(&caller);
    let pm = match Pm::at(pm_dir) {
        Ok(pm) => pm,
        Err(e) => {
            send(request, err_response(503, &e.to_string()));
            return;
        }
    };

    if id.is_none() {
        // POST /api/issues — create.
        let bytes = match read_body(&mut request, JSON_CAP) {
            Ok(b) => b,
            Err(resp) => {
                send(request, resp);
                return;
            }
        };
        let req: NewIssueReq = match parse_json(&bytes) {
            Ok(r) => r,
            Err(resp) => {
                send(request, resp);
                return;
            }
        };
        let blocked_by = req.blocked_by.unwrap_or_default();
        // CAD-140: a blank body keeps `new_issue`'s default; a real one
        // is capped like `cadence report`'s (BODY_MAX) so a paste cannot
        // stuff the tracker through the board in one call.
        let composed_body = issue_write::append_acceptance_checklist(
            req.body.as_deref(),
            req.checklist.as_deref().unwrap_or(&[]),
        );
        let body = composed_body.as_deref();
        if body.is_some_and(|b| b.len() > crate::issue::report::BODY_MAX) {
            send(
                request,
                err_response(400, "issue body exceeds the 32 KB cap — trim it"),
            );
            return;
        }
        let Ok(project) = model::check_key(&req.project) else {
            send(request, err_response(400, "bad project key"));
            return;
        };
        // AOS-274: a caller may only file work into a project it can use;
        // a restricted project answers exactly like an absent one.
        if super::project_policy::refused(&pm, &project, &spelling) {
            send(request, err_response(404, "unknown project"));
            return;
        }
        let pm = match activity_pm(
            pm,
            &request,
            opts,
            state_dir,
            "issue_created",
            &format!("project:{project}"),
        ) {
            Ok(pm) => pm,
            Err(resp) => {
                send(request, resp);
                return;
            }
        };
        match issue_write::new_issue(
            &pm,
            &pm.dir,
            Some(&req.project),
            &req.title,
            req.priority.as_deref(),
            req.parent.as_deref(),
            &blocked_by,
            req.owner.as_deref(),
            req.component.as_deref(),
            &req.tags.unwrap_or_default(),
            None,
            body,
            &actor,
        ) {
            Ok(out) => {
                let new_id = out["id"].as_str().unwrap_or_default().to_string();
                let has_extra = req.start_date.is_some()
                    || req.due_date.is_some()
                    || req.work_type.is_some()
                    || req.milestone.is_some()
                    || req.custom_fields.is_some()
                    || req.commercial.is_some();
                if has_extra {
                    if let Err(e) = issue_write::patch_issue(
                        &pm,
                        &new_id,
                        &issue_write::IssuePatch {
                            start_date: req.start_date,
                            due_date: req.due_date,
                            work_type: req.work_type,
                            milestone: req.milestone,
                            custom_fields: req.custom_fields,
                            commercial: req.commercial,
                            ..Default::default()
                        },
                        None,
                        &actor,
                        Some(state_dir),
                    ) {
                        send(request, write_err(&e));
                        return;
                    }
                }
                send(
                    request,
                    write_reply(&pm, state_dir, &new_id, out, true, &spelling),
                );
            }
            Err(e) => send(request, write_err(&e)),
        }
        return;
    }

    let id_raw = id.unwrap_or_default();
    let Ok(id) = model::check_id(id_raw) else {
        send(request, err_response(400, "bad issue id"));
        return;
    };
    // AOS-274: every write against an existing issue must pass the same
    // project decision, and a restricted project answers like an absent
    // issue. An unknown id keeps each verb's own not-found answer.
    if let Ok(issue) = crate::issue::board::find_issue(&pm.dir, &id) {
        if super::project_policy::refused(&pm, &issue.project, &spelling) {
            send(request, err_response(404, "unknown issue"));
            return;
        }
    }
    if sub == Some("artifacts") {
        // POST /api/issues/:id/artifacts?name=<basename> — raw bytes.
        let name = query("name").unwrap_or_default();
        if !model::valid_artifact_name(&name) {
            send(
                request,
                err_response(
                    400,
                    "bad artifact name — [A-Za-z0-9._-]{1,120}, no leading dot",
                ),
            );
            return;
        }
        let cap = pm.config.artifact_max_bytes;
        let bytes = match read_body(&mut request, cap) {
            Ok(b) => b,
            Err(resp) => {
                send(request, resp);
                return;
            }
        };
        let pm = match activity_pm(
            pm,
            &request,
            opts,
            state_dir,
            "issue_artifact_added",
            &format!("issue:{id}"),
        ) {
            Ok(pm) => pm,
            Err(resp) => {
                send(request, resp);
                return;
            }
        };
        match issue_write::attach_bytes(&pm, &id, &name, &bytes, false, &actor) {
            Ok(out) => send(
                request,
                write_reply(&pm, state_dir, &id, out, false, &spelling),
            ),
            Err(e) => send(request, write_err(&e)),
        }
        return;
    }

    let bytes = match read_body(&mut request, JSON_CAP) {
        Ok(b) => b,
        Err(resp) => {
            send(request, resp);
            return;
        }
    };
    let resource = format!("issue:{id}");
    // Each arm parses and validates its body first, then prepares the
    // activity receipt, then writes. The prepared PM feeds the reply too.
    let (pm, out) = match (sub, method) {
        (None, &Method::Patch) => match parse_json::<PatchReq>(&bytes) {
            Ok(req) => match activity_pm(pm, &request, opts, state_dir, "issue_updated", &resource)
            {
                Ok(pm) => {
                    let out = issue_write::patch_issue(
                        &pm,
                        &id,
                        &issue_write::IssuePatch {
                            status: req.status,
                            priority: req.priority,
                            owner: req.owner,
                            component: req.component,
                            title: req.title,
                            body: req.body,
                            tags: req.tags,
                            start_date: req.start_date,
                            due_date: req.due_date,
                            work_type: req.work_type,
                            milestone: req.milestone,
                            custom_fields: req.custom_fields,
                            commercial: req.commercial,
                        },
                        req.if_rev.as_deref(),
                        &actor,
                        Some(state_dir),
                    );
                    (pm, out)
                }
                Err(resp) => {
                    send(request, resp);
                    return;
                }
            },
            Err(resp) => {
                send(request, resp);
                return;
            }
        },
        (Some("links"), m) => match parse_json::<LinkReq>(&bytes) {
            Ok(req) => match activity_pm(
                pm,
                &request,
                opts,
                state_dir,
                "issue_link_changed",
                &resource,
            ) {
                Ok(pm) => {
                    let out = issue_write::link(
                        &pm,
                        &id,
                        &req.kind,
                        &req.target,
                        m == &Method::Delete,
                        req.if_rev.as_deref(),
                        &actor,
                        Some(state_dir),
                    );
                    (pm, out)
                }
                Err(resp) => {
                    send(request, resp);
                    return;
                }
            },
            Err(resp) => {
                send(request, resp);
                return;
            }
        },
        (Some("refs"), _) => match parse_json::<RefReq>(&bytes) {
            Ok(req) => {
                let target = match (req.url, req.path) {
                    (Some(u), None) | (None, Some(u)) => u,
                    _ => {
                        send(
                            request,
                            err_response(400, "send exactly one of url or path"),
                        );
                        return;
                    }
                };
                match activity_pm(pm, &request, opts, state_dir, "issue_ref_added", &resource) {
                    Ok(pm) => {
                        let out = issue_write::add_ref(
                            &pm,
                            &id,
                            &req.kind,
                            &target,
                            req.label.as_deref(),
                            None,
                            None,
                            req.if_rev.as_deref(),
                            &actor,
                        );
                        (pm, out)
                    }
                    Err(resp) => {
                        send(request, resp);
                        return;
                    }
                }
            }
            Err(resp) => {
                send(request, resp);
                return;
            }
        },
        (Some("comments"), _) => match parse_json::<CommentReq>(&bytes) {
            Ok(req) => match activity_pm(
                pm,
                &request,
                opts,
                state_dir,
                "issue_comment_added",
                &resource,
            ) {
                Ok(pm) => {
                    let out = issue_write::add_comment(
                        &pm,
                        &id,
                        &req.body,
                        Some(caller.author()),
                        Some("ui"),
                        req.if_rev.as_deref(),
                        &actor,
                    );
                    let out = match out {
                        Ok(mut reply)
                            if reply.get("committed").and_then(Value::as_bool) == Some(true)
                                && matches!(
                                    caller,
                                    operator::Caller::Operator(_) | operator::Caller::Named(_)
                                ) =>
                        {
                            let parsed = crate::store::mentions::parse_mentions(&req.body, false);
                            if (parsed.silent || !parsed.handles.is_empty())
                                && client::socket_path(state_dir).exists()
                            {
                                let comment_key = reply["comment"].as_str().unwrap_or("comment");
                                let mut params = json!({
                                    "issue_id": id,
                                    "comment_key": comment_key,
                                    "body": req.body,
                                });
                                let public_tok = operator::session_token_for(
                                    &request,
                                    opts,
                                    crate::operator_auth::Origin::Public,
                                );
                                let can_dispatch = match (&caller, public_tok) {
                                    (operator::Caller::Named(_), Some(tok))
                                    | (operator::Caller::Operator(_), Some(tok)) => {
                                        params["token"] = json!(tok);
                                        true
                                    }
                                    (operator::Caller::Operator(_), None) => {
                                        params["local_operator"] = json!(true);
                                        true
                                    }
                                    (operator::Caller::Named(_), None)
                                    | (operator::Caller::Agent(_), _) => false,
                                };
                                if can_dispatch {
                                    match client::rpc(state_dir, "issue_comment_mentions", params) {
                                        Ok(res) => {
                                            reply["silent"] = res["silent"].clone();
                                            reply["mention_outcomes"] = res["outcomes"].clone();
                                        }
                                        Err(err) => {
                                            let note = Value::String(format!(
                                                "mention dispatch skipped: {err}"
                                            ));
                                            if let Some(arr) = reply
                                                .get_mut("warnings")
                                                .and_then(Value::as_array_mut)
                                            {
                                                arr.push(note);
                                            } else {
                                                reply["warnings"] = json!([note]);
                                            }
                                        }
                                    }
                                }
                            }
                            Ok(reply)
                        }
                        other => other,
                    };
                    (pm, out)
                }
                Err(resp) => {
                    send(request, resp);
                    return;
                }
            },
            Err(resp) => {
                send(request, resp);
                return;
            }
        },
        _ => unreachable!("shape_ok gated"),
    };
    match out {
        Ok(out) => send(
            request,
            write_reply(&pm, state_dir, &id, out, false, &spelling),
        ),
        Err(e) => send(request, write_err(&e)),
    }
}
