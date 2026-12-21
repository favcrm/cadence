//! The board's HTTP server core: the request dispatcher (`handle`), the
//! accept loop (`serve`), the response/static-file helpers they share, the
//! embedded SPA build, and the `/api/agents` read model it serves.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use cadence_core::board_api::{MetaDaemon, MetaResponse};
use serde_json::{json, Value};
#[cfg(test)]
pub(super) use tiny_http::StatusCode;
use tiny_http::{Header, Method, Request, Response, Server};

use super::cloud_agents;
use super::human_threads;
use super::notify_service;
#[cfg(test)]
pub(super) use super::setup::WRITE_LOCK;
use super::setup::{board_boot_agent_uid, setup_get, setup_refusal};
use super::stream::stream_events;
use super::write_path::{
    agent_settings_get, artifact_response, header_value, model_defaults_get, request_identity,
    send, with_agents, write_route, HttpResp,
};
use super::{
    agent_access, app_assistant, app_audiences, app_chat, app_content, app_contexts, app_explorer,
    app_records, app_release, app_runs, app_screens, approvals, apps, assist_route,
    business_templates, cli_route, connections, credential_entry, crm_send, delivery_sync,
    endpoints, home, lane, locale, member_assist, my_work, operator, platform_account, read_model,
    routines, social_publish, stages, threads, time_zone, topics, updates, wiki, wiki_envelope,
    work_conversations, workflows,
};
use super::{
    push_device_login_config, ready_file, startup_failed_file, tailnet_url, ServeOpts,
    READY_NONCE_ENV,
};
use crate::client;
use crate::error::{Error, Result};
use crate::issue::{board, context, history, model, project, Pm};

mod agents;
mod http;
mod issue_projects;
mod issue_search;
mod member_scope;
mod read_guard;
#[cfg(test)]
mod tests;

pub(crate) use agents::agents_payload_typed;
#[cfg(test)]
pub(crate) use agents::{agent_activity_seconds, agents_payload_from, running_json};
pub(crate) use http::{
    add_security_headers, content_type, context_query, err_response, host_allowed, json_response,
    pct_decode, static_answer_for, static_file, StaticAnswer,
};
pub(crate) use member_scope::{board_job_list, TaskBinding};
pub(super) use member_scope::{
    consume_agent_scope, member_agent_scope, member_board_over, readable_job_state,
    readable_member_board, readable_task_bindings, restrict_member_agent_rows, scope_member_agents,
    MemberAgentScope,
};
pub(super) use read_guard::{
    acquire_write_lock, board_busy_response, read_admit, read_dispatch, WRITE_LOCK_WAIT,
};
use read_guard::{
    hidden_project, project_read_scope, run_serialized_write, screen_read_only, serialized_write,
};
#[cfg(test)]
pub(super) use read_guard::{table_read_guard, ReadRoute};

// ---------- server ----------

#[cfg(feature = "ui")]
pub(super) mod embedded {
    use std::collections::HashMap;
    use std::sync::LazyLock;

    pub const INDEX: &str = include_str!("../../ui/dist/index.html");
    pub const JS: &str = include_str!("../../ui/dist/assets/index.js");
    pub const CSS: &str = include_str!("../../ui/dist/assets/index.css");
    /// Brotli and gzip siblings the build's precompress step emits beside them.
    pub const INDEX_BR: &[u8] = include_bytes!("../../ui/dist/index.html.br");
    pub const INDEX_GZ: &[u8] = include_bytes!("../../ui/dist/index.html.gz");
    pub const JS_BR: &[u8] = include_bytes!("../../ui/dist/assets/index.js.br");
    pub const JS_GZ: &[u8] = include_bytes!("../../ui/dist/assets/index.js.gz");
    pub const CSS_BR: &[u8] = include_bytes!("../../ui/dist/assets/index.css.br");
    pub const CSS_GZ: &[u8] = include_bytes!("../../ui/dist/assets/index.css.gz");
    pub const FAVICON: &[u8] = include_bytes!("../../ui/dist/favicon.svg");
    pub const ICON: &[u8] = include_bytes!("../../ui/dist/icon.svg");
    pub const APPLE_TOUCH_ICON: &[u8] = include_bytes!("../../ui/dist/apple-touch-icon.png");
    pub const NOTIFICATIONS_SW: &[u8] = include_bytes!("../../ui/dist/notifications-sw.js");

    // Emitted latin woff2 fonts and code-split route chunks (plus `.br`/`.gz`
    // siblings) collected by `crates/cadence-ui/build.rs` when `--features ui`
    // is enabled.
    include!(concat!(env!("OUT_DIR"), "/embedded_ui_assets.rs"));
}

pub(super) fn handle(
    mut request: Request,
    state_dir: &Path,
    pm_dir: &Path,
    opts: &ServeOpts,
    dedicated: Option<&str>,
) {
    // CAD-482: a seam-armed board honors the assertion headers; the
    // scope makes the asserted identity visible to attribution and to
    // the daemon calls this request relays. Absent headers, or absent
    // the seam, the real peer checks run unchanged. A malformed or
    // forged assertion refuses the request outright.
    let _seam_scope = match crate::test_seam::scope_headers(
        opts.seam.as_ref(),
        header_value(&request, crate::test_seam::AS_HEADER).as_deref(),
        header_value(&request, crate::test_seam::TOKEN_HEADER).as_deref(),
    ) {
        Ok(scope) => scope,
        Err(why) => {
            let _ = request.respond(err_response(403, &why));
            return;
        }
    };
    let method = request.method().clone();
    let head_only = method == Method::Head;
    let is_write = matches!(
        method,
        Method::Post | Method::Patch | Method::Delete | Method::Put
    );
    if !matches!(method, Method::Get | Method::Head) && !is_write {
        let _ = request.respond(err_response(405, "method not allowed"));
        return;
    }
    let host = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("Host"))
        .map(|h| h.value.as_str().to_string())
        .unwrap_or_default();
    let at_entry_origin = credential_entry::accepts_host(opts, &host);
    if !host_allowed(&host, opts.port, &opts.allow_hosts) && !at_entry_origin {
        let _ = request.respond(err_response(421, "misdirected request — Host not allowed"));
        return;
    }
    let raw_url = request.url().to_string();
    let (raw_path, raw_query) = raw_url.split_once('?').unwrap_or((&raw_url, ""));
    let Some(path) = pct_decode(raw_path) else {
        let _ = request.respond(err_response(400, "malformed path"));
        return;
    };
    if path.contains("..") || path.contains('\0') {
        let _ = request.respond(err_response(400, "bad path"));
        return;
    }
    let query = |key: &str| -> Option<String> {
        raw_query.split('&').find_map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            if k == key {
                pct_decode(v)
            } else {
                None
            }
        })
    };

    // Every value of a repeatable key — `tag=a&tag=b` and `tag=a,b` agree.
    let query_all = |key: &str| -> Vec<String> {
        raw_query
            .split('&')
            .filter_map(|kv| {
                let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
                (k == key).then(|| pct_decode(v)).flatten()
            })
            .flat_map(|v| {
                v.split(',')
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .collect()
    };

    let send = |req: Request, resp: HttpResp| send(req, resp, head_only);

    // CAD-1085: the ONE auth-only cross-origin exception. It is exact
    // path+method on the pinned origin, accepts only a configured Board
    // Origin and a strict form body, and never applies to the secret
    // session/submit routes (which require the entry Origin). It runs
    // before the generic write guard so the board-origin form can reach it.
    if is_write && path == credential_entry::AUTH_PATH {
        let response = credential_entry::authenticate(&mut request, state_dir, opts);
        send(request, response);
        return;
    }

    // CAD-1085: the trusted credential origin gate runs before every
    // handler and every body read. The entry page and its secret-bearing
    // session/submit/cancel routes exist only on the root-pinned origin;
    // the ordinary board 404s the page and refuses those writes with a
    // closed refusal, so a credential body is never collected there. On a
    // protected profile the legacy directly-typed connection bodies are
    // refused here too, before `read_body`.
    if let Some(response) = credential_entry::gate(&request, opts, &path, is_write) {
        send(request, response);
        return;
    }

    // CAD-786: the recipient's unsubscribe confirmation page — the
    // token in the path is the credential, so the page is answered
    // before every session gate, on any host this board serves. The
    // matching POST is handled as a `RecipientToken` write.
    if matches!(method, Method::Get) && path.starts_with("/unsubscribe/") {
        let response = match crm_send::unsubscribe_token(&path) {
            Some(token) => crm_send::unsubscribe_page(&token),
            None => err_response(404, "not found"),
        };
        send(request, response);
        return;
    }

    // CAD-526: a request that names this board's public host is on the
    // platform sign-in surface. `/__platform/*` is the contract's
    // reserved prefix; every other request needs the
    // `__Host-aos-board-session` the session endpoint mints — never the
    // local login flow (`operator::open` refuses `Origin::Public` too).
    let public_host = opts
        .public
        .as_ref()
        .is_some_and(|p| host.trim().eq_ignore_ascii_case(&p.host));
    // CAD-747: a hosted agent shares this network namespace and can dial
    // the board's loopback port (or the image's blind TCP relay) itself.
    // Host is therefore a surface selector, never proof of the Worker.
    // In public-only mode a local Host still cannot reach the board.
    // The separately pinned entry host has already passed its own narrower
    // route/origin gate above; it never enters the public board dispatcher.
    if opts.board_public_only && !public_host && !at_entry_origin {
        if matches!(method, Method::Get | Method::Head)
            && raw_path == "/api/health"
            && raw_query.is_empty()
        {
            send(
                request,
                json_response(json!({
                    "ok": true,
                    "build": crate::overview::BUILD_COMMIT,
                })),
            );
        } else {
            send(
                request,
                err_response(421, "hosted board requires its public Host"),
            );
        }
        return;
    }
    // Closed screen services use the SAME admitted HTTP peer proof as the
    // ordinary write dispatcher, on local and public surfaces. CAD-1537:
    // `call` is `ScreenRead` — a member or `--read-only` board caller is
    // held to the read allowlist; the SLOT routes stay OperatorOnly.
    if let Some(rpc) = app_screens::service_route(&path) {
        if method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let caller = match operator::admit(&request, method.as_str(), &path, state_dir, opts) {
            Ok(caller) => caller,
            Err(response) => {
                send(request, response);
                return;
            }
        };
        let read_only = opts.read_only
            || matches!(&caller, Some(operator::Caller::Named(named)) if !named.operator);
        let (response, mutated) =
            app_screens::service(&mut request, state_dir, opts, rpc, read_only);
        if mutated {
            read_model::get(state_dir, pm_dir).invalidate();
        }
        send(request, response);
        return;
    }
    if public_host {
        if path.starts_with("/__platform/") {
            let resp = match (method.as_str(), path.as_str()) {
                ("GET" | "HEAD", "/__platform/login") => {
                    operator::platform_login(opts, raw_query, dedicated)
                }
                ("GET" | "HEAD", _) => operator::platform_read(&path, dedicated),
                ("POST", "/__platform/session") => {
                    operator::platform_session(&mut request, state_dir, opts, dedicated)
                }
                _ => operator::platform_unknown(),
            };
            send(request, resp);
            return;
        }
        // CAD-1019: `POST /api/cli/<verb>` — the container end of the
        // remote CLI (AOS-128's `/__platform/cli/call` forwards here).
        // The `wikienv_` bearer is the credential — cookie sessions
        // never satisfy it and it satisfies no other route — so the
        // family is diverted ahead of the session gates and the write
        // path's guards (its content-type/origin marks are the
        // platform relay's, not a browser's). The verb's own checks
        // run inside `cli_route::post`, before any body or handler.
        if let Some(tail) = path.strip_prefix("/api/cli/") {
            let resp = cli_route::post(&mut request, &method, tail, state_dir, pm_dir, opts);
            send(request, resp);
            return;
        }
        // CAD-1401: a `wikienv_` bearer on `/api/wiki/<tail>` is the wiki
        // envelope credential (the proxy's translated routes). Only that
        // bearer diverts here, ahead of the session and write gates; a
        // browser request has no such bearer and takes the unchanged path.
        if let Some(tail) = path.strip_prefix("/api/wiki/") {
            if wiki_envelope::is_envelope_request(&request) {
                let resp = wiki_envelope::handle(
                    &mut request,
                    &method,
                    tail,
                    &query,
                    state_dir,
                    pm_dir,
                    opts,
                );
                send(request, resp);
                return;
            }
        }
        // CAD-1380/AOS-216: `POST /api/assist/<verb>` — the container end of
        // the member-assistant surface (`/__platform/assistant/call`
        // forwards here). Same diversion point as `/api/cli/`: the
        // `wikienv_` assistant-envelope bearer is the only credential, and
        // it satisfies no other route. Verified + jti-consumed inside
        // `assist_route::post` before any handler.
        if let Some(tail) = path.strip_prefix("/api/assist/") {
            let resp = assist_route::post(&mut request, &method, tail, state_dir, pm_dir, opts);
            send(request, resp);
            return;
        }
        // CAD-1423: the platform delivery service. Diverted ahead of the cookie
        // gates; the daemon RPC verifies the platform proof before any business
        // check. A browser session never satisfies it.
        if let Some(tail) = path.strip_prefix("/api/internal/notifications/") {
            let resp = notify_service::post(&mut request, &method, tail, state_dir, opts);
            send(request, resp);
            return;
        }
        // CAD-1485: `/api/member-assistant/<verb>` — the member's own
        // browser chat. Cookie-facing twin of `/api/assist`: the public
        // session cookie is the credential, and the route mints a fresh
        // assistant envelope server-side (the AOS `board-authorize`
        // issuer) before running the same member dispatch. Diverted ahead
        // of the cookie gates alongside the assist family; the route's
        // own write_guard + verified-session check run inside.
        if let Some(tail) = path.strip_prefix("/api/member-assistant/") {
            let resp = member_assist::post(&mut request, &method, tail, state_dir, pm_dir, opts);
            send(request, resp);
            return;
        }
        // CAD-1412: the human-rooms family owns its own guards. It runs
        // before the generic write route so POST/DELETE reach its CSRF
        // header check and member-role rules, and it does not widen the
        // generic write gate for any other path.
        if let Some(rest) = path.strip_prefix("/api/human-threads") {
            if rest.is_empty() || rest.starts_with('/') {
                let resp = human_threads::dispatch(
                    &mut request,
                    &method,
                    &path,
                    raw_query,
                    state_dir,
                    opts,
                );
                send(request, resp);
                return;
            }
        }
        if is_write {
            let send_write = |req: Request, resp: HttpResp| {
                read_model::get(state_dir, pm_dir).invalidate();
                send(req, resp)
            };
            write_route(
                request,
                &method,
                &path,
                &query,
                state_dir,
                pm_dir,
                opts,
                &send_write,
            );
            return;
        }
    }

    if is_write {
        // The writer's next read must see its write (CAD-325): drop the
        // read model's daemon-side caches before the answer goes out.
        let send_write = |req: Request, resp: HttpResp| {
            read_model::get(state_dir, pm_dir).invalidate();
            send(req, resp)
        };
        write_route(
            request,
            &method,
            &path,
            &query,
            state_dir,
            pm_dir,
            opts,
            &send_write,
        );
        return;
    }

    // Every private API read is admitted before dispatch, including future
    // routes and streams. Local bootstrap/static files are public. The
    // screen document instead owns a one-use, live-session-bound capability.
    let private_api = path.starts_with("/api/")
        && !matches!(
            path.as_str(),
            "/api/meta" | "/api/health" | "/api/version" | "/api/protected-entry"
        )
        && app_screens::frame_route(&path).is_none();
    let public_read = public_host && !matches!(path.as_str(), "/api/health" | "/api/version");
    let read_admission = if private_api || public_read {
        match operator::admit_read(&request, state_dir, opts) {
            Ok(admission) => Some(admission),
            Err(resp) => {
                let resp = if public_host && resp.status_code().0 == 401 {
                    operator::session_bounce(&request, &path, opts, dedicated)
                } else {
                    resp
                };
                send(request, resp);
                return;
            }
        }
    } else {
        None
    };

    // A multi-segment tail under `/api/agents/` was the old arm's invalid
    // alias (`a/b` carries `/`) and answered 400 before any handler. The
    // table's single-segment row cannot bind it, so the answer is kept here.
    if let Some(tail) = path.strip_prefix("/api/agents/") {
        // CAD-1085: `/api/agents/<alias>/access` is one real bounded
        // subresource; every other multi-segment tail stays the old 400.
        if tail.contains('/') && agent_access::route(&path).is_none() {
            send(request, err_response(400, "bad agent alias"));
            return;
        }
    }

    // CAD-1696: a table read row answers from its own declaration, so the
    // board's reads and writes share one route authority. It runs after the
    // generic read gate above — the same place the arms it replaces ran — so
    // an unsigned caller still sees that gate's 401 (and, on the public host,
    // its session bounce) before any per-row role guard. A path the table does
    // not own falls through to the chain below, unchanged.
    if let Some(bound) = endpoints::resolve(method.as_str(), &path) {
        let response = read_dispatch(
            &mut request,
            state_dir,
            pm_dir,
            opts,
            read_admission.as_ref(),
            bound,
        );
        send(request, response);
        return;
    }

    // The catalogue proxy is a signed-in read: the container no longer serves
    // an anonymous directory. The browser must not be sent at the catalog
    // origin; loopback is this board's machine, which a tunneled viewer
    // cannot reach.
    if super::public_directory::is_public_catalog_route(&path) {
        if !matches!(method, Method::Get | Method::Head) {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = super::public_directory::proxy_public_catalog(&path, raw_query);
        send(request, resp);
        return;
    }

    match path.as_str() {
        "/api/my-work" => {
            let Some(admission) = read_admission.as_ref() else {
                send(request, err_response(503, "read admission is missing"));
                return;
            };
            let response = my_work::get(&request, state_dir, pm_dir, opts, admission, raw_query);
            send(request, response);
        }
        p if p.starts_with("/api/my-work/issues/") => {
            let id = &p["/api/my-work/issues/".len()..];
            let Some(admission) = read_admission.as_ref() else {
                send(request, err_response(503, "read admission is missing"));
                return;
            };
            let response =
                my_work::get_issue(&request, state_dir, pm_dir, opts, admission, id, raw_query);
            send(request, response);
        }
        "/api/locale" => {
            let response = locale::get(&request, state_dir, opts);
            send(request, response);
        }
        "/api/time-zone" => {
            let response = time_zone::get(&request, state_dir, opts);
            send(request, response);
        }
        // What the SPA needs to render itself correctly for this
        // client: read-only mode, the actor this request would write
        // as, and the tailnet URL when sharing is armed. Build identity
        // rides too — the serving binary's, plus the daemon's when
        // reachable (`daemon_info` carries the running build, which is
        // the one deploy drift measures).
        "/api/meta" => {
            // CAD-1193: one shared read budget for every daemon fact
            // this courtesy answer needs (target 5 s end to end). A
            // dependency that cannot answer in it produces `null` —
            // unknown — never a granted role or a manufactured
            // sign-out. Writes are untouched: their guards keep the
            // full RPC bound.
            let budget = client::MetaBudget::fresh(client::MetaBudget::LIMIT);
            let session = operator::meta(&request, state_dir, opts, &budget);
            let signed_in = session.signed_in == Some(true);
            let daemon = budget
                .read(state_dir, "daemon_info", json!({}))
                .ok()
                .map(|info| MetaDaemon {
                    build_commit: info["build_commit"].clone(),
                    build_time: info["build_time"].clone(),
                    started_at: info["started_at"].clone(),
                });
            let (actor, tailnet_proof) = request_identity(&request, opts);
            let actor = if signed_in {
                actor
            } else {
                super::UI_ACTOR.to_string()
            };
            // CAD-432: may this client make the operator's board
            // decisions — the same proof those writes run. It walks
            // /proc, so it is computed only when asked (`?operator=1`,
            // once per page load), never on the 30 s poll.
            // `Some(true|false)` is the proven answer; `None` — a
            // dependency could not answer in budget — serializes as
            // `operator: null`, which the UI shows as unavailable,
            // never as a resolved non-operator.
            let operator = (signed_in
                && matches!(query("operator").as_deref(), Some("1" | "true")))
            .then(|| home::operator_viewer(&request, state_dir, opts, &budget))
            .flatten();
            // Display the same verified identity that attributes public
            // board writes, never a name supplied by request fields.
            // Public-origin sessions carry a verified user; every other
            // session is the operator's, matching `held_of`'s
            // attribution exactly.
            let actor = if session.session["origin"].as_str() == Some("public") {
                serde_json::from_value::<crate::operator_auth::BoardUser>(
                    session.session["user"].clone(),
                )
                .map(|user| user.actor())
                .unwrap_or(actor)
            } else {
                actor
            };
            let anonymous_reads_allowed =
                operator::anonymous_reads_on(opts, operator::request_origin_kind(&request, opts));
            send(
                request,
                json_response(
                    serde_json::to_value(MetaResponse {
                        read_only: opts.read_only,
                        anonymous_reads: anonymous_reads_allowed,
                        signed_in: session.signed_in,
                        hosted: session.hosted,
                        session: session.session,
                        login_hint: session.login_hint.to_string(),
                        device_login: session.device_login,
                        tab_signed_out: session.tab_signed_out,
                        actor,
                        tailnet_proof,
                        operator,
                        platform_account_configured: opts
                            .public
                            .as_ref()
                            .is_some_and(|board| board.issuer == "http://api.internal"),
                        tailnet_url: opts
                            .tailnet
                            .as_ref()
                            .map(|(dns, port)| tailnet_url(dns, *port)),
                        version: crate::overview::BUILD_VERSION.to_string(),
                        build_commit: crate::overview::BUILD_COMMIT.to_string(),
                        build_time: crate::overview::BUILD_TIME.to_string(),
                        daemon,
                        // CAD-446: the `gh` this board's sync runs, fixed at
                        // start; `null` when the board runs no sync.
                        delivery_sync: signed_in
                            .then(|| opts.delivery_sync.as_ref().map(|s| s.meta()))
                            .flatten(),
                    })
                    .expect("meta serializes"),
                ),
            );
        }
        // CAD-1085: the SPA's origin gate — where the trusted credential
        // form lives (root-pinned) and where this board is. Metadata only:
        // no request, credential or capability.
        "/api/protected-entry" => send(request, json_response(credential_entry::config_json(opts))),
        // CAD-561: the Update card's view and the draining banner.
        "/api/update" => send(request, updates::get(state_dir)),
        "/api/update/banner" => send(request, updates::banner_get(state_dir)),
        "/api/settings/model-defaults" => {
            send(request, model_defaults_get(state_dir, opts.read_only));
        }
        "/api/settings/agents" => match operator::admit_operator_read(&request, state_dir, opts) {
            Ok(()) => send(request, agent_settings_get(state_dir, opts.read_only)),
            Err(resp) => send(request, resp),
        },
        "/api/platform-account" => send(request, platform_account::get(opts)),
        // CAD-1393: operator-only reads of company templates and drafts.
        "/api/templates/list"
        | "/api/templates/show"
        | "/api/documents/show"
        | "/api/documents/export"
        | "/api/templates/sample" => {
            let route = business_templates::route(&path).expect("route listed above");
            match operator::admit_operator_read(&request, state_dir, opts) {
                Ok(()) => send(
                    request,
                    business_templates::handle_read(state_dir, route, raw_query),
                ),
                Err(resp) => send(request, resp),
            }
        }
        // CAD-1218: whether the shown head has an approval (drawer state).
        "/api/approvals/state" => {
            let resp = approvals::state(&request, state_dir, opts, raw_query);
            send(request, resp);
        }
        // CAD-615: the operator's master permission rules and pending
        // requests. The board relays over its own daemon connection, so
        // the HTTP peer is admitted here — the same operator proof as
        // the decision writes.
        // CAD-1374: the owner activity trail. The operator proof gates the
        // local path; a public-host request also carries its server-held
        // session, which the daemon re-checks as the owner role.
        "/api/activity" | "/api/activity/export" => {
            let method = if path == "/api/activity" {
                "activity_query"
            } else {
                "activity_export"
            };
            let resp = match activity_get(&request, state_dir, opts, raw_query, method) {
                Ok(resp) => resp,
                Err(resp) => resp,
            };
            send(request, resp);
        }
        "/api/master/permissions" => {
            if let Err(resp) = operator::admit_operator_read(&request, state_dir, opts) {
                send(request, resp);
            } else {
                let resp = match client::rpc(state_dir, "master_permission_list", json!({})) {
                    Ok(out) => json_response(out),
                    Err(e) => home::rpc_err(&e, "master_permission_list"),
                };
                send(request, resp);
            }
        }
        // The serving binary's build id and nothing else — cheap, and
        // unauthenticated like `/api/health`, so a tab whose stream is
        // stuck reconnecting can compare it against its own bundle's.
        "/api/version" => {
            send(
                request,
                json_response(json!({"build": crate::overview::BUILD_ID})),
            );
        }
        "/api/health" => {
            // Health probes are public, but the workspace projection is
            // not. Keep authenticated status chips truthful without
            // leaking tracker paths/counts to an unsigned probe.
            let admission = match operator::admit_read(&request, state_dir, opts) {
                Ok(admission) => Some(admission),
                Err(resp) if resp.status_code().0 == 401 => None,
                Err(resp) => {
                    send(request, resp);
                    return;
                }
            };
            let mut health = json!({
                "ok": true,
                "embedded": cfg!(feature = "ui"),
                "build": crate::overview::BUILD_COMMIT,
            });
            if let Some(admission) = admission {
                let pm = Pm::at(pm_dir).ok();
                // CAD-2212: the tracker path and workspace-wide totals are
                // the operator's. Anyone else counts only the projects
                // their policy admits; an unresolved caller or an
                // unreadable tracker gets no counts at all.
                let actor = operator::read_actor(&admission, &request, state_dir, opts).ok();
                let operator = actor.as_deref() == Some("operator");
                let counts = match (&pm, actor.as_deref()) {
                    (Some(pm), Some("operator")) => {
                        match (
                            project::list_checked(&pm.dir),
                            board::load_all(&pm.dir, None),
                        ) {
                            (Ok(projects), Ok(issues)) => Some((projects.len(), issues.len())),
                            _ => None,
                        }
                    }
                    // `readable` fails closed to an empty set on an
                    // unreadable tracker; check the listing so that case
                    // omits the counts instead of reporting zeros.
                    (Some(pm), Some(actor)) if project::list_checked(&pm.dir).is_ok() => {
                        let readable = crate::project_policy::readable(pm, actor);
                        board::load_all(&pm.dir, None).ok().map(|issues| {
                            let issues = issues
                                .iter()
                                .filter(|i| readable.contains(&i.project))
                                .count();
                            (readable.len(), issues)
                        })
                    }
                    _ => None,
                };
                let budget = client::MetaBudget::fresh(client::MetaBudget::READ_CAP);
                let daemon = if budget.read(state_dir, "health", json!({})).is_ok() {
                    "reachable"
                } else {
                    "unreachable"
                };
                if operator {
                    health["pm_dir"] = json!(pm.as_ref().map(|pm| &pm.dir));
                }
                health["pm_present"] = json!(pm.is_some());
                if let Some((projects, issues)) = counts {
                    health["projects"] = json!(projects);
                    health["issues"] = json!(issues);
                }
                health["daemon"] = json!(daemon);
            }
            send(request, json_response(health));
        }
        "/api/setup" => {
            // Refused before anything runs: no probe for a viewer.
            let resp = match setup_refusal(&request, opts) {
                Some(refused) => refused,
                None => {
                    let fresh = matches!(query("fresh").as_deref(), Some("1" | "true"));
                    setup_get(state_dir, pm_dir, opts.port, fresh)
                }
            };
            send(request, resp);
        }
        "/api/overview" => {
            let mut overview = read_model::get(state_dir, pm_dir).overview();
            // CAD-446: a page view asks for a delivery sync (bounded,
            // never during a back-off) and shows the sync's problem.
            if let Some(sync) = &opts.delivery_sync {
                sync.nudge();
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                if let Some(needs) = overview["needs_me"].as_array_mut() {
                    needs.extend(sync.needs_rows(now));
                }
                // CAD-574: the sync rows are appended after the build —
                // the dismissal filter runs again over the union so a
                // sync row is suppressible like any other.
                let dismissed = crate::needs_dismiss::dismissed(state_dir);
                if !dismissed.is_empty() {
                    if let Some(needs) = overview["needs_me"].as_array_mut() {
                        let kept = crate::needs_dismiss::filter_rows(
                            std::mem::take(needs),
                            &dismissed,
                            now,
                        );
                        *needs = kept;
                    }
                }
            }
            let actor = match read_admission
                .as_ref()
                .map(|a| operator::read_actor(a, &request, state_dir, opts))
            {
                Some(Ok(actor)) => actor,
                Some(Err(resp)) => {
                    send(request, resp);
                    return;
                }
                None => {
                    send(request, err_response(503, "read admission is missing"));
                    return;
                }
            };
            match Pm::at(pm_dir) {
                Ok(pm) => {
                    let mut readable = super::project_policy::readable(&pm, &actor);
                    let list = match project::list(&pm.dir) {
                        Ok(list) => list,
                        Err(e) => {
                            send(request, err_response(503, &e.to_string()));
                            return;
                        }
                    };
                    for proj in list {
                        if proj.archived {
                            readable.remove(&proj.key);
                        }
                    }
                    super::project_policy::retain_overview(&mut overview, &readable);
                    if actor == "operator"
                        && operator::admit_operator_read(&request, state_dir, opts).is_ok()
                    {
                        if let Ok(res) = crate::client::rpc(state_dir, "routine_list", json!({})) {
                            let waiting: Vec<Value> = res["routines"]
                                .as_array()
                                .map(|rows| {
                                    rows.iter()
                                        .filter(|r| {
                                            matches!(
                                                r["status"].as_str(),
                                                Some("waiting_approval" | "repoint_required")
                                            )
                                        })
                                        .cloned()
                                        .collect()
                                })
                                .unwrap_or_default();
                            if !waiting.is_empty() {
                                overview["routine_needs"] = json!(waiting);
                            }
                            let proposals: Vec<Value> = res["staged_proposals"]
                                .as_array()
                                .map(|rows| {
                                    rows.iter()
                                        .filter(|p| p["state"].as_str() == Some("pending"))
                                        .cloned()
                                        .collect()
                                })
                                .unwrap_or_default();
                            if !proposals.is_empty() {
                                overview["routine_proposals"] = json!(proposals);
                            }
                            let step_holds: Vec<Value> =
                                res["waiting_runs"].as_array().cloned().unwrap_or_default();
                            if !step_holds.is_empty() {
                                overview["routine_step_holds"] = json!(step_holds);
                            }
                        }
                    } else if actor != "operator" {
                        let proof = read_admission
                            .as_ref()
                            .expect("private read admission")
                            .relay_proof();
                        overview["monitoring"] =
                            match readable_task_bindings(state_dir, &pm, &actor, &proof) {
                                Ok(bindings) => {
                                    let allowed = bindings.into_keys().collect::<HashSet<_>>();
                                    let mut relay = json!({});
                                    proof.attach(&mut relay);
                                    crate::overview::monitoring_for_tasks(
                                        state_dir, &allowed, &relay,
                                    )
                                }
                                Err(_) => crate::overview::monitoring_unavailable(
                                    "project task scope is unavailable",
                                ),
                            };
                    }
                    send(request, json_response(overview));
                }
                Err(e) => send(request, err_response(503, &e.to_string())),
            }
        }
        "/api/projects" => match Pm::at(pm_dir) {
            Ok(pm) => {
                let actor = match read_admission
                    .as_ref()
                    .map(|a| operator::read_actor(a, &request, state_dir, opts))
                {
                    Some(Ok(actor)) => actor,
                    Some(Err(resp)) => {
                        send(request, resp);
                        return;
                    }
                    None => {
                        send(request, err_response(503, "read admission is missing"));
                        return;
                    }
                };
                // AOS-274: a project this caller may not read contributes
                // no row, and no issue count, to the listing.
                let readable = super::project_policy::readable(&pm, &actor);
                let model = read_model::get(state_dir, pm_dir);
                let mut payload = if query("archived").as_deref() == Some("1") {
                    model.archived_projects(&pm)
                } else {
                    model.projects(&pm)
                };
                if let Some(rows) = payload.get_mut("projects").and_then(|v| v.as_array_mut()) {
                    rows.retain(|row| {
                        row.get("key")
                            .and_then(|k| k.as_str())
                            .is_some_and(|key| readable.contains(key))
                    });
                }
                send(request, json_response(payload));
            }
            Err(e) => send(request, err_response(503, &e.to_string())),
        },
        "/api/issues" | "/api/issue-search" | "/api/issue-projects" => match Pm::at(pm_dir) {
            Ok(pm) => {
                let ids = if path == "/api/issue-projects" {
                    let Some(ids) = issue_projects::query(raw_query) else {
                        send(
                            request,
                            err_response(400, "expected 1 to 64 valid id parameters"),
                        );
                        return;
                    };
                    Some(ids)
                } else {
                    None
                };
                let search = if path == "/api/issue-search" {
                    let Some(q) = issue_search::query(raw_query) else {
                        send(
                            request,
                            err_response(400, "expected one non-empty q of at most 256 characters"),
                        );
                        return;
                    };
                    Some(q)
                } else {
                    None
                };
                let filter = query("project");
                if let Some(p) = &filter {
                    if !model::valid_key(p) {
                        send(request, err_response(400, "bad project key"));
                        return;
                    }
                }
                // The same slices as `issue ls`: tag (all of — the
                // grammar's exception), every other key any-of over
                // repeated/comma values, open=1.
                let slice = board::Filter {
                    tags: query_all("tag"),
                    epics: query_all("epic"),
                    owners: query_all("owner"),
                    statuses: query_all("status"),
                    components: query_all("component"),
                    priorities: query_all("priority"),
                    types: query_all("type"),
                    milestones: query_all("milestone"),
                    plans: query_all("plan"),
                    open: query("open").is_some_and(|v| v == "1" || v == "true"),
                };
                if let Err(e) = slice.validate() {
                    send(request, err_response(400, &e.to_string()));
                    return;
                }
                let actor = match read_admission
                    .as_ref()
                    .map(|a| operator::read_actor(a, &request, state_dir, opts))
                {
                    Some(Ok(actor)) => actor,
                    Some(Err(resp)) => {
                        send(request, resp);
                        return;
                    }
                    None => {
                        send(request, err_response(503, "read admission is missing"));
                        return;
                    }
                };
                if let Some(ids) = ids {
                    let result = if actor == "operator" {
                        (|| {
                            let readable = issue_projects::active_readable(&pm, &actor)?;
                            let result = issue_projects::resolve(&pm, &readable, &ids)?;
                            if issue_projects::active_readable(&pm, &actor)? != readable {
                                return Err(Error::rejected("project read scope changed"));
                            }
                            Ok(result)
                        })()
                    } else {
                        let Some(admission) = read_admission.as_ref() else {
                            send(request, err_response(503, "read admission is missing"));
                            return;
                        };
                        member_scope::readable_issue_projects(
                            state_dir,
                            &pm,
                            &actor,
                            &admission.relay_proof(),
                            &ids,
                        )
                    };
                    match result {
                        Ok(payload) => send(request, json_response(payload)),
                        Err(_) => send(
                            request,
                            err_response(503, "issue project scope is unavailable"),
                        ),
                    }
                    return;
                }
                // AOS-274: filter before the slice and the card, so a
                // restricted project contributes no row or count.
                let readable = super::project_policy::readable(&pm, &actor);
                let want_archived = query("archived").as_deref() == Some("1");
                let archived_keys: HashSet<String> = match project::list(&pm.dir) {
                    Ok(list) => list
                        .into_iter()
                        .filter(|p| p.archived)
                        .map(|p| p.key)
                        .collect(),
                    Err(e) => {
                        send(request, err_response(503, &e.to_string()));
                        return;
                    }
                };
                if let Some(q) = search {
                    let views = if actor == "operator" {
                        read_model::get(state_dir, pm_dir).search_views(&pm, None)
                    } else {
                        let Some(admission) = read_admission.as_ref() else {
                            send(request, err_response(503, "read admission is missing"));
                            return;
                        };
                        match member_scope::readable_search_views(
                            state_dir,
                            &pm,
                            &actor,
                            &admission.relay_proof(),
                        ) {
                            Ok(views) => views,
                            Err(_) => {
                                send(
                                    request,
                                    err_response(503, "member read scope is unavailable"),
                                );
                                return;
                            }
                        }
                    };
                    let selected = views.iter().filter(|v| {
                        readable.contains(&v.issue.project)
                            && !archived_keys.contains(&v.issue.project)
                    });
                    send(request, json_response(issue_search::search(selected, &q)));
                    return;
                }
                // Active project boards slice the same authorized view as the
                // workspace board. Deriving from one project first loses
                // cross-project blockers, parents, and children.
                let derivation_project = if want_archived {
                    filter.as_deref()
                } else {
                    None
                };
                let model = read_model::get(state_dir, pm_dir);
                let read = if actor == "operator" {
                    model.board(&pm, derivation_project)
                } else {
                    let Some(admission) = read_admission.as_ref() else {
                        send(request, err_response(503, "read admission is missing"));
                        return;
                    };
                    let proof = admission.relay_proof();
                    match readable_member_board(state_dir, &pm, &actor, &proof, derivation_project)
                    {
                        Ok(read) => read,
                        Err(_) => {
                            send(
                                request,
                                err_response(503, "member read scope is unavailable"),
                            );
                            return;
                        }
                    }
                };
                let show_archived = want_archived && filter.is_some();
                let selected = read.views.iter().filter(|v| {
                    filter.as_deref().is_none_or(|p| v.issue.project == p)
                        && readable.contains(&v.issue.project)
                        && archived_keys.contains(&v.issue.project) == show_archived
                        && slice.matches(v)
                });
                let by_id = if filter.is_some() && !want_archived {
                    // Card work fields look up their parent and direct children
                    // only. Avoid cloning every workspace ID on a scoped read.
                    let mut related = HashSet::new();
                    for view in selected.clone() {
                        related.extend(view.issue.front.parent.as_deref());
                        related.extend(view.children.iter().map(String::as_str));
                    }
                    if related.is_empty() {
                        HashMap::new()
                    } else {
                        read.views
                            .iter()
                            .filter(|v| related.contains(v.issue.front.id.as_str()))
                            .map(|v| (v.issue.front.id.clone(), v))
                            .collect()
                    }
                } else {
                    read.by_id()
                };
                let ctx = read.ctx(&by_id);
                let body = cadence_core::board_api::IssuesResponse {
                    issues: selected.map(|v| read.card_item(&ctx, v)).collect(),
                    freshness: read.freshness.clone(),
                };
                send(
                    request,
                    json_response(serde_json::to_value(body).expect("issues serialize")),
                );
            }
            Err(e) => send(request, err_response(503, &e.to_string())),
        },
        // `GET /api/epics?project=` — issues with children and their
        // children's progress; the payload `issue epic ls --json` prints.
        "/api/epics" => match Pm::at(pm_dir) {
            Ok(pm) => {
                let filter = query("project");
                if filter.as_ref().is_some_and(|p| !model::valid_key(p)) {
                    send(request, err_response(400, "bad project key"));
                    return;
                }
                // Every project loads so cross-project children count, so
                // the caller's readable set is applied to the view slice
                // first: a restricted project contributes no epic, child
                // or count.
                let actor = match read_admission
                    .as_ref()
                    .map(|a| operator::read_actor(a, &request, state_dir, opts))
                {
                    Some(Ok(actor)) => actor,
                    Some(Err(resp)) => {
                        send(request, resp);
                        return;
                    }
                    None => {
                        send(request, err_response(503, "read admission is missing"));
                        return;
                    }
                };
                let read = if actor == "operator" {
                    read_model::get(state_dir, pm_dir).board(&pm, None)
                } else {
                    let Some(admission) = read_admission.as_ref() else {
                        send(request, err_response(503, "read admission is missing"));
                        return;
                    };
                    match readable_member_board(
                        state_dir,
                        &pm,
                        &actor,
                        &admission.relay_proof(),
                        None,
                    ) {
                        Ok(read) => read,
                        Err(_) => {
                            send(
                                request,
                                err_response(503, "member read scope is unavailable"),
                            );
                            return;
                        }
                    }
                };
                let readable = super::project_policy::readable(&pm, &actor);
                let visible: Vec<&crate::issue::board::View> = read
                    .views
                    .iter()
                    .filter(|v| readable.contains(&v.issue.project))
                    .collect();
                send(
                    request,
                    json_response(json!({
                        "epics": crate::issue::work::epics_json(
                            &pm.dir,
                            &visible,
                            filter.as_deref(),
                            crate::issue::time::now_epoch(),
                            &read.approvals,
                        ),
                    })),
                );
            }
            Err(e) => send(request, err_response(503, &e.to_string())),
        },
        "/api/milestones" => {
            let Some(admission) = read_admission.as_ref() else {
                send(request, err_response(503, "read admission is missing"));
                return;
            };
            let actor = match operator::read_actor(admission, &request, state_dir, opts) {
                Ok(actor) => actor,
                Err(response) => {
                    send(request, response);
                    return;
                }
            };
            let response = stages::milestones(
                state_dir,
                pm_dir,
                query("project").as_deref(),
                &actor,
                &admission.relay_proof(),
            );
            send(request, response);
        }
        "/api/agents" => {
            // CAD-1767: running-message text is the operator's; anyone else
            // (fail closed) gets the allowlisted rows.
            let operator = operator::admit_operator_read(&request, state_dir, opts).is_ok();
            let mut payload = read_model::get(state_dir, pm_dir).agents();
            if !operator {
                let actor = match read_admission
                    .as_ref()
                    .map(|admission| operator::read_actor(admission, &request, state_dir, opts))
                {
                    Some(Ok(actor)) => actor,
                    Some(Err(response)) => {
                        send(request, response);
                        return;
                    }
                    None => {
                        send(request, err_response(503, "read admission is missing"));
                        return;
                    }
                };
                let proof = read_admission
                    .as_ref()
                    .expect("private read admission")
                    .relay_proof();
                let scope = match member_agent_scope(state_dir, &proof) {
                    Ok(scope) => scope,
                    Err(_) => {
                        send(
                            request,
                            err_response(503, "agent read scope is unavailable"),
                        );
                        return;
                    }
                };
                let bindings = match Pm::at(pm_dir)
                    .and_then(|pm| readable_task_bindings(state_dir, &pm, &actor, &proof))
                {
                    Ok(bindings) => bindings,
                    Err(_) => {
                        send(
                            request,
                            err_response(503, "project task scope is unavailable"),
                        );
                        return;
                    }
                };
                restrict_member_agent_rows(&mut payload, &scope);
                scope_member_agents(&mut payload, &bindings, &scope);
            }
            send(request, json_response(payload))
        }
        // CAD-546: the `local` platform's outbox — an operator-only
        // read, the same proof the board's operator write routes take.
        "/api/outbox" => {
            let resp = home::outbox(&request, state_dir, opts, query("effect_id"));
            send(request, resp);
        }
        "/api/memories" => match Pm::at(pm_dir) {
            Ok(pm) => {
                // The `memory ls` grammar: keys repeat and comma-join
                // (any-of), different keys AND.
                let project = query_all("project");
                let status = query_all("status");
                let kind = query_all("type");
                let component = query_all("component");
                let paths = query_all("path");
                if let Err(e) = crate::filter::check_set("status", &status, crate::memory::STATUSES)
                    .and_then(|_| crate::filter::check_set("type", &kind, crate::memory::TYPES))
                {
                    send(request, err_response(400, &e.to_string()));
                    return;
                }
                let actor = match read_admission
                    .as_ref()
                    .map(|a| operator::read_actor(a, &request, state_dir, opts))
                {
                    Some(Ok(actor)) => actor,
                    Some(Err(resp)) => {
                        send(request, resp);
                        return;
                    }
                    None => {
                        send(request, err_response(503, "read admission is missing"));
                        return;
                    }
                };
                let readable = super::project_policy::readable(&pm, &actor);
                let projects = project::list(&pm.dir).unwrap_or_default();
                let mut mems = Vec::new();
                let mut errors = Vec::new();
                for selected in projects.iter().filter(|p| readable.contains(&p.key)) {
                    let (project_memories, project_errors) =
                        crate::memory::load_project_report(&pm.dir, &selected.key);
                    mems.extend(project_memories);
                    errors.extend(project_errors);
                }
                let payload: Vec<Value> =
                    mems.iter()
                        .filter(|m| {
                            let scope = &m.front.scope;
                            crate::filter::any_of(&project, Some(m.project.as_str()))
                                && crate::filter::any_of(&status, Some(m.front.status.as_str()))
                                && crate::filter::any_of(&kind, Some(m.front.kind.as_str()))
                                && (component.is_empty()
                                    || scope.project
                                    || scope.components.iter().any(|c| component.contains(c)))
                                && (paths.is_empty()
                                    || scope.project
                                    || scope.paths.iter().any(|g| {
                                        paths.iter().any(|p| crate::memory::glob_match(g, p))
                                    }))
                        })
                        .map(|m| {
                            let fresh = crate::memory::Freshness::among(&projects, &m.project);
                            crate::memory::card_json(m, &fresh)
                        })
                        .collect();
                send(
                    request,
                    json_response(json!({
                        "memories": payload,
                        "memory_errors": errors,
                    })),
                );
            }
            Err(e) => send(request, err_response(503, &e.to_string())),
        },
        "/api/stream" => {
            if head_only {
                send(request, err_response(405, "stream is GET only"));
            } else {
                let admission = read_admission.expect("private stream admission");
                let actor = match operator::read_actor(&admission, &request, state_dir, opts) {
                    Ok(actor) => actor,
                    Err(resp) => {
                        send(request, resp);
                        return;
                    }
                };
                // A signed member's stream is projected per reader: every
                // caller the project policy can describe gets live updates for
                // what it may read, and a caller it cannot describe (or a
                // tracker that cannot be checked) is refused before the head.
                let operator = operator::admit_operator_read(&request, state_dir, opts).is_ok();
                if !operator && !super::stream::member_stream_available(pm_dir, &actor) {
                    send(
                        request,
                        err_response(403, "live updates are unavailable for this reader"),
                    );
                    return;
                }
                stream_events(
                    request,
                    state_dir,
                    pm_dir,
                    admission,
                    operator,
                    &actor,
                    #[cfg(test)]
                    opts.member_stream_batch_hook.as_deref(),
                );
            }
        }
        _ => {
            // The wiki reads (CAD-580): the request's caller — session,
            // named member, attributed agent — rides `wiki_as`; a caller
            // the board cannot attribute is refused before the daemon
            // sees it. Blob pages stream `.blobs/<sha>` with ranges.
            if let Some(tail) = path.strip_prefix("/api/wiki/") {
                let resp = wiki::read(&request, tail, &query, state_dir, pm_dir, opts);
                send(request, resp);
                return;
            }
            // A selected project's bounded, tracked-document context. The
            // project key is resolved through the PM registry before any repo
            // path is touched; no request value becomes a filesystem path.
            if let Some(tail) = path.strip_prefix("/api/projects/") {
                let mut segs = tail.split('/');
                let key = segs.next().unwrap_or_default();
                let sub = segs.next();
                // `/api/projects/<key>/policy` (CAD-1950) — the recorded
                // access policy the Settings section renders. Absent policy
                // and workspace-visible are different records, so `recorded`
                // says which this is; the page must not show one as the other.
                if sub == Some("policy") && segs.next().is_none() {
                    if !model::valid_key(key) {
                        send(request, err_response(400, "bad project key"));
                        return;
                    }
                    let actor = match read_admission
                        .as_ref()
                        .map(|a| operator::read_actor(a, &request, state_dir, opts))
                    {
                        Some(Ok(actor)) => actor,
                        Some(Err(resp)) => {
                            send(request, resp);
                            return;
                        }
                        None => {
                            send(request, err_response(503, "read admission is missing"));
                            return;
                        }
                    };
                    match Pm::at(pm_dir) {
                        Ok(pm) => match project::list(&pm.dir) {
                            Ok(projects) => match projects.iter().find(|p| p.key == key) {
                                Some(selected) => {
                                    // AOS-274: a restricted project answers
                                    // like an absent one, so the refusal does
                                    // not name what it is hiding.
                                    if super::project_policy::refused(&pm, &selected.key, &actor) {
                                        send(request, err_response(404, "unknown project"));
                                        return;
                                    }
                                    let policy = selected.policy.clone();
                                    send(
                                        request,
                                        json_response(json!({
                                            "project": selected.key,
                                            "recorded": policy.is_some(),
                                            "policy": policy,
                                            "private_available":
                                                crate::issue::write::private_available(),
                                        })),
                                    )
                                }
                                None => send(request, err_response(404, "unknown project")),
                            },
                            Err(error) => send(request, err_response(503, &error.to_string())),
                        },
                        Err(error) => send(request, err_response(503, &error.to_string())),
                    }
                    return;
                }
                if sub == Some("context") && segs.next().is_none() {
                    if !model::valid_key(key) {
                        send(request, err_response(400, "bad project key"));
                        return;
                    }
                    let (role, expected_revision) = match context_query(raw_query) {
                        Ok(query) => query,
                        Err(error) => {
                            send(request, err_response(400, error));
                            return;
                        }
                    };
                    match Pm::at(pm_dir) {
                        Ok(pm) => match project::list(&pm.dir) {
                            Ok(projects) => match projects.iter().find(|p| p.key == key) {
                                Some(selected) => {
                                    let actor = match read_admission
                                        .as_ref()
                                        .map(|a| operator::read_actor(a, &request, state_dir, opts))
                                    {
                                        Some(Ok(actor)) => actor,
                                        Some(Err(resp)) => {
                                            send(request, resp);
                                            return;
                                        }
                                        None => {
                                            send(
                                                request,
                                                err_response(503, "read admission is missing"),
                                            );
                                            return;
                                        }
                                    };
                                    // AOS-274: a restricted project answers
                                    // like an absent one, with no bundle.
                                    if super::project_policy::refused(&pm, &selected.key, &actor) {
                                        send(request, err_response(404, "unknown project"));
                                        return;
                                    }
                                    send(
                                        request,
                                        json_response(context::bundle(
                                            &pm,
                                            selected,
                                            role.as_deref(),
                                            expected_revision.as_deref(),
                                        )),
                                    )
                                }
                                None => send(request, err_response(404, "unknown project")),
                            },
                            Err(error) => send(request, err_response(503, &error.to_string())),
                        },
                        Err(error) => send(request, err_response(503, &error.to_string())),
                    }
                    return;
                }
                // `/api/projects/<key>/workflows[/<name>/preview]` — the
                // project's workflow templates beside PROJECT.md (CAD-496).
                if let Some(read) = workflows::read_route(&path) {
                    let pm = match Pm::at(pm_dir) {
                        Ok(pm) => pm,
                        Err(e) => {
                            send(request, err_response(503, &e.to_string()));
                            return;
                        }
                    };
                    let scope = match project_read_scope(
                        read_admission.as_ref(),
                        &request,
                        &pm,
                        state_dir,
                        opts,
                    ) {
                        Ok(scope) => scope,
                        Err(resp) => {
                            send(request, resp);
                            return;
                        }
                    };
                    let resp = hidden_project(scope.as_ref(), read.project())
                        .unwrap_or_else(|| workflows::read(&pm, state_dir, &query, read));
                    send(request, resp);
                    return;
                }
            }
            // CAD-1006: the nonce-consumed frame document — exact prefix,
            // ordered before every `/api/app-installations/` arm. The
            // nonce is the SOLE authority relayed to `app_screen_consume`
            // (peer guard + burned cap + stored-session liveness + digest/
            // approval re-proof), so it deliberately does NOT run
            // `admit_operator_read`.
            if let Some(nonce) = app_screens::frame_route(&path) {
                let response = app_screens::frame(&request, state_dir, opts, nonce);
                send(request, response);
                return;
            }
            // CAD-1110: the approved app's chat descriptor — the install
            // id is the path's only, the operator proof is the sibling
            // reads', and every non-found case is one 404.
            if let Some(install) = app_chat::route(&path) {
                if let Err(response) = operator::admit_operator_read(&request, state_dir, opts) {
                    send(request, response);
                    return;
                }
                send(request, app_chat::handle(state_dir, install));
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                app_assistant::route(&path),
                operator::admit_operator_read,
                |req, route| app_assistant::handle(req, state_dir, route, raw_query),
            ) {
                send(request, response);
                return;
            }
            // CAD-1177: operator read of retained standalone tool receipts
            // for one installation — same operator-read gate as app reads.
            if app_screens::tool_results_route(&path) {
                if method != Method::Get {
                    send(request, err_response(405, "method not allowed"));
                    return;
                }
                if let Err(response) = operator::admit_operator_read(&request, state_dir, opts) {
                    send(request, response);
                    return;
                }
                let response = app_screens::tool_results(&request, state_dir);
                send(request, response);
                return;
            }
            // CAD-1537: a member's screen needs the context receipt.
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                app_contexts::route(&path),
                screen_read_only,
                |req, route| app_contexts::handle(req, state_dir, route, false),
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                app_audiences::route(&path),
                operator::admit_operator_read,
                |req, route| app_audiences::handle(req, state_dir, route, false),
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                app_records::route(&path),
                operator::admit_operator_read,
                |req, route| {
                    app_records::handle(
                        req,
                        state_dir,
                        route,
                        false,
                        operator::PublicRelay::NotPublic,
                    )
                },
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                app_content::route(&path),
                operator::admit_operator_read,
                |req, route| {
                    app_content::handle(
                        req,
                        state_dir,
                        route,
                        false,
                        operator::PublicRelay::NotPublic,
                    )
                },
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                connections::route(&path),
                operator::admit_operator_read,
                |req, route| connections::handle(req, state_dir, route, false),
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                credential_entry::route(&path),
                operator::admit_operator_read,
                |req, route| credential_entry::handle_read(req, state_dir, opts, route),
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                routines::route(&path),
                operator::admit_operator_read,
                |_req, route| routines::handle_read(state_dir, route, raw_query),
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                agent_access::route(&path),
                operator::admit_operator_read,
                |_req, route| agent_access::handle(state_dir, route),
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                crm_send::route(&path),
                operator::admit_operator_read,
                |_, route| crm_send::handle_read(state_dir, route, &query),
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                app_release::route(&path),
                operator::admit_operator_read,
                |req, route| {
                    let relay = operator::public_relay(req, opts);
                    app_release::handle_with_relay(req, state_dir, route, false, relay, opts)
                },
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                app_runs::route(&path),
                operator::admit_operator_read,
                |req, route| app_runs::handle(req, state_dir, route, false, opts),
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                social_publish::route(&path),
                operator::admit_operator_read,
                |req, route| social_publish::handle(req, state_dir, route, false),
            ) {
                send(request, response);
                return;
            }
            // CAD-1129: the apps Explorer — `/api/app-catalog`,
            // `/api/app-home`, `/api/app-favorites`, `/api/app-requests`.
            // Member-capable reads ride `board_caller` like `/api/wiki`;
            // the daemon re-proves `member_as` before a member row leaves.
            if path == "/api/app-catalog"
                || path.starts_with("/api/app-catalog/")
                || path == "/api/app-home"
                || path == "/api/app-favorites"
                || path == "/api/app-requests"
            {
                let response = app_explorer::read(&request, &path, &query, state_dir, opts);
                send(request, response);
                return;
            }
            // `/api/apps[/<project>/<name>[/runs|/outputs]]` — installed
            // apps: the list, or one app's guide, workflows, rubrics,
            // bindings and doctor findings, its runs and its outputs
            // (CAD-557, CAD-563).
            if let Some(read) = apps::read_route(&path) {
                let pm = match Pm::at(pm_dir) {
                    Ok(pm) => pm,
                    Err(e) => {
                        send(request, err_response(503, &e.to_string()));
                        return;
                    }
                };
                let scope = match project_read_scope(
                    read_admission.as_ref(),
                    &request,
                    &pm,
                    state_dir,
                    opts,
                ) {
                    Ok(scope) => scope,
                    Err(resp) => {
                        send(request, resp);
                        return;
                    }
                };
                // `?project=` names a project on the list route too.
                let named = read
                    .project()
                    .map(str::to_string)
                    .or_else(|| query("project"));
                let resp = named
                    .and_then(|key| hidden_project(scope.as_ref(), &key))
                    .unwrap_or_else(|| {
                        apps::read(&request, &pm, state_dir, opts, &query, read, scope.as_ref())
                    });
                send(request, resp);
                return;
            }
            // `/api/memories/<project>/<slug>` — memory detail.
            if let Some(tail) = path.strip_prefix("/api/memories/") {
                let mut segs = tail.splitn(2, '/');
                let (key, slug) = (
                    segs.next().unwrap_or_default(),
                    segs.next().unwrap_or_default(),
                );
                if !crate::memory::valid_slug(slug) || key.is_empty() || slug.contains('/') {
                    send(request, err_response(400, "bad memory path"));
                    return;
                }
                let actor = match read_admission
                    .as_ref()
                    .map(|a| operator::read_actor(a, &request, state_dir, opts))
                {
                    Some(Ok(actor)) => actor,
                    Some(Err(resp)) => {
                        send(request, resp);
                        return;
                    }
                    None => {
                        send(request, err_response(503, "read admission is missing"));
                        return;
                    }
                };
                let pm = match Pm::at(pm_dir) {
                    Ok(pm) => pm,
                    Err(e) => {
                        send(request, err_response(503, &e.to_string()));
                        return;
                    }
                };
                if !super::project_policy::readable(&pm, &actor).contains(key) {
                    send(request, err_response(404, "Unknown memory"));
                    return;
                }
                let wiki_caller =
                    match operator::board_caller(&request, state_dir, opts, false, None) {
                        Ok(operator::Caller::Operator(_)) => crate::wiki::Caller::Operator,
                        Ok(operator::Caller::Named(named)) if named.operator => {
                            crate::wiki::Caller::Operator
                        }
                        Ok(operator::Caller::Named(named))
                            if crate::ident::is_handle(&named.sub, crate::ident::HANDLE_MAX)
                                && named.author == named.sub =>
                        {
                            crate::wiki::Caller::User(named.sub)
                        }
                        Ok(operator::Caller::Named(_)) => crate::wiki::Caller::Public,
                        Ok(operator::Caller::Agent(alias)) => crate::wiki::Caller::Agent {
                            alias,
                            project: None,
                        },
                        Err(response) => {
                            send(request, response);
                            return;
                        }
                    };
                match crate::memory::find(&pm, Some(key), slug) {
                    Ok((proj, m)) => {
                        let fresh = crate::memory::Freshness::for_project(Some(&proj));
                        send(
                            request,
                            json_response(crate::memory::detail_json_with_evidence(
                                &m,
                                &fresh,
                                Some(&pm),
                                Some(&wiki_caller),
                            )),
                        )
                    }
                    Err(_) => send(request, err_response(404, "Unknown memory")),
                }
                return;
            }
            // `/api/master/models` — the master's model-picker read
            // (CAD-575): operator-gated like the `master_models` RPC
            // it relays.
            if path == "/api/master/models" {
                let resp = home::master_models(&request, state_dir, opts);
                send(request, resp);
                return;
            }
            // `/api/master/summary?since=` — "since you left" (CAD-328).
            if path == "/api/master/summary" {
                let Some(admission) = read_admission.as_ref() else {
                    send(request, err_response(503, "read admission is missing"));
                    return;
                };
                let actor = match operator::read_actor(admission, &request, state_dir, opts) {
                    Ok(actor) => actor,
                    Err(resp) => {
                        send(request, resp);
                        return;
                    }
                };
                send(request, home::master_summary(state_dir, &query, &actor));
                return;
            }
            // `/api/master/state` — the header chips + turn state (CAD-551).
            if path == "/api/master/state" {
                // CAD-1767: only a proven operator reads the turn's text.
                let operator = operator::admit_operator_read(&request, state_dir, opts).is_ok();
                // CAD-2215: the reader's own proof goes to the daemon, which
                // re-proves it and answers only for that reader.
                let proof = read_admission
                    .as_ref()
                    .expect("private read admission")
                    .relay_proof();
                send(request, home::master_state(state_dir, operator, &proof));
                return;
            }
            // CAD-819: the cross-agent work conversation view (read-only).
            if let Some(id) = work_conversations::route(&path) {
                if let Err(response) = operator::admit_operator_read(&request, state_dir, opts) {
                    send(request, response);
                    return;
                }
                if id.is_empty() {
                    send(request, work_conversations::list(state_dir, &query));
                } else {
                    send(request, work_conversations::read(state_dir, id, &query));
                }
                return;
            }
            // CAD-810: a topic's transcript and per-subscriber receipts (read-only).
            if let Some((id, None)) = topics::route(&path) {
                if !id.is_empty() {
                    if let Err(response) = operator::admit_operator_read(&request, state_dir, opts)
                    {
                        send(request, response);
                        return;
                    }
                    send(request, topics::read(state_dir, id, &query));
                    return;
                }
            }
            // CAD-1853: cloud-agent connections. Operator-only reads; the
            // daemon projects identity/runtime/capabilities and the canonical
            // Threads link. No second conversation store is read here.
            if path == "/api/cloud-agents" {
                if let Err(response) = operator::admit_operator_read(&request, state_dir, opts) {
                    send(request, response);
                    return;
                }
                send(request, cloud_agents::list(state_dir));
                return;
            }
            if let Some(id) = path.strip_prefix("/api/cloud-agents/") {
                if !id.is_empty() && !id.contains('/') {
                    if let Err(response) = operator::admit_operator_read(&request, state_dir, opts)
                    {
                        send(request, response);
                        return;
                    }
                    send(request, cloud_agents::show(state_dir, id));
                    return;
                }
            }
            // `/api/threads/<alias>[/stream]` — an agent's chat (CAD-319).
            if let Some((alias, sub)) = threads::route(&path) {
                // CAD-1767: only a proven operator reads a thread whole; every
                // other reader gets the member view (fail closed).
                let operator = operator::admit_operator_read(&request, state_dir, opts).is_ok();
                match sub {
                    None => send(
                        request,
                        threads::read(
                            state_dir,
                            alias,
                            &query,
                            operator,
                            &read_admission
                                .as_ref()
                                .expect("private read admission")
                                .relay_proof(),
                        ),
                    ),
                    Some("stream") if head_only => {
                        send(request, err_response(405, "stream is GET only"))
                    }
                    Some("stream") => threads::stream(
                        request,
                        state_dir,
                        alias,
                        &query,
                        read_admission.expect("private stream admission"),
                        operator,
                    ),
                    Some(_) => send(request, err_response(404, "no such thread route")),
                }
                return;
            }
            // `/api/issues/<ID>[/file|/activity|/history|/artifacts/<name>]`
            // — id grammar checked before the id is ever a path component.
            if let Some(tail) = path.strip_prefix("/api/issues/") {
                let mut segs = tail.splitn(2, '/');
                let id_raw = segs.next().unwrap_or_default();
                let sub = segs.next();
                if sub.is_some_and(|s| {
                    !matches!(
                        s,
                        "file"
                            | "activity"
                            | "history"
                            | "kickoff"
                            | "lane"
                            | "lane/snapshots"
                            | "lane/snapshots/diff"
                    ) && !s.starts_with("artifacts/")
                }) {
                    send(request, err_response(404, "no such route"));
                    return;
                }
                let Ok(id) = model::check_id(id_raw) else {
                    send(request, err_response(400, "bad issue id"));
                    return;
                };
                match Pm::at(pm_dir) {
                    Ok(pm) => {
                        // AOS-274: a restricted project answers like an
                        // absent issue, without naming the project.
                        let actor = match read_admission
                            .as_ref()
                            .map(|a| operator::read_actor(a, &request, state_dir, opts))
                        {
                            Some(Ok(actor)) => actor,
                            Some(Err(resp)) => {
                                send(request, resp);
                                return;
                            }
                            None => {
                                send(request, err_response(503, "read admission is missing"));
                                return;
                            }
                        };
                        let read = if actor == "operator" {
                            read_model::get(state_dir, pm_dir).board(&pm, None)
                        } else {
                            let Some(admission) = read_admission.as_ref() else {
                                send(request, err_response(503, "read admission is missing"));
                                return;
                            };
                            match readable_member_board(
                                state_dir,
                                &pm,
                                &actor,
                                &admission.relay_proof(),
                                None,
                            ) {
                                Ok(read) => read,
                                Err(_) => {
                                    send(
                                        request,
                                        err_response(503, "member read scope is unavailable"),
                                    );
                                    return;
                                }
                            }
                        };
                        let by_id = read.by_id();
                        let Some(view) = by_id.get(&id) else {
                            send(request, err_response(404, "unknown issue"));
                            return;
                        };
                        if super::project_policy::refused(&pm, &view.issue.project, &actor) {
                            send(request, err_response(404, "unknown issue"));
                            return;
                        }
                        match sub {
                            Some("kickoff") => {
                                let resp = home::kickoff_options(&request, state_dir, opts, &id);
                                send(request, resp);
                            }
                            None => send(
                                request,
                                json_response(with_agents(
                                    crate::issue::work::detail(&pm.dir, &read.ctx(&by_id), view),
                                    &read.by_issue,
                                    &id,
                                )),
                            ),
                            Some("file") => {
                                let file = view.issue.dir.join("issue.md");
                                match std::fs::read(&file) {
                                    Ok(bytes) => {
                                        let mut resp = Response::from_data(bytes);
                                        resp.add_header(
                                            Header::from_bytes(
                                                "Content-Type",
                                                "text/markdown; charset=utf-8",
                                            )
                                            .unwrap(),
                                        );
                                        send(request, resp);
                                    }
                                    Err(_) => send(request, err_response(404, "no issue.md")),
                                }
                            }
                            Some("activity") => send(
                                request,
                                json_response(json!({
                                    "id": id,
                                    "activity": board::activity_json(&pm.dir, view),
                                })),
                            ),
                            // `GET /api/issues/<ID>/history?limit=N` —
                            // the same entries `issue log` prints.
                            Some("history") => {
                                let limit = match query("limit") {
                                    Some(raw) => match raw.parse::<usize>() {
                                        Ok(n) if n > 0 => n,
                                        _ => {
                                            send(request, err_response(400, "bad limit"));
                                            return;
                                        }
                                    },
                                    None => 50,
                                };
                                match history::log(&pm.dir, &view.issue, limit) {
                                    Ok(h) => send(
                                        request,
                                        json_response(json!({"id": id, "history": h})),
                                    ),
                                    Err(e) => send(request, err_response(503, &e.to_string())),
                                }
                            }
                            Some("lane") => send(request, lane::show(state_dir, &id)),
                            Some("lane/snapshots") => {
                                send(request, lane::snapshots(state_dir, &id))
                            }
                            Some("lane/snapshots/diff") => send(
                                request,
                                lane::snapshot_diff(
                                    state_dir,
                                    &id,
                                    query("from").as_deref(),
                                    query("to").as_deref(),
                                ),
                            ),
                            Some(s) if s.starts_with("artifacts/") => {
                                let name = s.strip_prefix("artifacts/").unwrap_or_default();
                                send(request, artifact_response(view, name));
                            }
                            Some(_) => unreachable!(),
                        }
                    }
                    Err(e) => send(request, err_response(503, &e.to_string())),
                }
                return;
            }
            if path.starts_with("/api/") {
                send(request, err_response(404, "no such route"));
                return;
            }
            // CAD-1085: every private entry document is the real SPA
            // shell with a server-owned memory-only marker (and, after the
            // auth POST, its one-use bootstrap). It must be uncompressed
            // so the marker can be injected.
            if at_entry_origin {
                if let Some(request_id) = credential_entry::entry_page_id(&path) {
                    send(
                        request,
                        credential_entry::handoff_document(opts, request_id),
                    );
                    return;
                }
                if path == "/login" || path == "/login/" {
                    let response = match credential_entry::entry_document(opts, None) {
                        Some(bytes) => credential_entry::document_response(bytes, 200),
                        None => err_response(
                            503,
                            "no SPA build — pass --dist or rebuild with --features ui",
                        ),
                    };
                    send(request, response);
                    return;
                }
            }
            // Static: a file of the build, the SPA shell for a client
            // route, or 404 for a file that is not there.
            match static_answer_for(
                opts.dist.as_deref(),
                &path,
                header_value(&request, "Accept").as_deref(),
                header_value(&request, "Accept-Encoding").as_deref(),
            ) {
                StaticAnswer::File(name, bytes, encoding) => {
                    let mut resp = Response::from_data(bytes);
                    resp.add_header(
                        Header::from_bytes("Content-Type", content_type(&name)).unwrap(),
                    );
                    resp.add_header(Header::from_bytes("Cache-Control", "no-store").unwrap());
                    // Raw and compressed answers differ on this header,
                    // so it varies every file answer, not only the coded one.
                    resp.add_header(Header::from_bytes("Vary", "Accept-Encoding").unwrap());
                    if let Some(encoding) = encoding {
                        resp.add_header(Header::from_bytes("Content-Encoding", encoding).unwrap());
                    }
                    send(request, resp);
                }
                StaticAnswer::Missing => send(request, err_response(404, "no such file")),
                StaticAnswer::NotAcceptable => {
                    send(request, err_response(406, "no acceptable content encoding"))
                }
                StaticAnswer::NoBuild => send(
                    request,
                    err_response(
                        503,
                        "no SPA build — pass --dist or rebuild with --features ui",
                    ),
                ),
            }
        }
    }
}
pub fn serve(state_dir: &Path, pm_dir: &Path, opts: &ServeOpts) -> Result<()> {
    #[cfg(test)]
    {
        serve_inner(state_dir, pm_dir, opts, None)
    }
    #[cfg(not(test))]
    {
        serve_inner(state_dir, pm_dir, opts)
    }
}

#[cfg(all(test, feature = "test-seam", debug_assertions))]
pub(crate) fn serve_with_listener(
    state_dir: &Path,
    pm_dir: &Path,
    opts: &ServeOpts,
    listener: std::net::TcpListener,
) -> Result<()> {
    serve_inner(state_dir, pm_dir, opts, Some(listener))
}

fn serve_inner(
    state_dir: &Path,
    pm_dir: &Path,
    opts: &ServeOpts,
    #[cfg(test)] listener: Option<std::net::TcpListener>,
) -> Result<()> {
    let dedicated = operator::dedicated_config(opts)?.map(std::sync::Arc::<str>::from);
    if opts.board_public_only && opts.public.is_none() {
        return Err(Error::rejected(
            "board public-only mode requires a public board identity",
        ));
    }
    // CAD-526: a publicly-named board hands the daemon its trust root —
    // `operator/board-identity.json`, under the same uid-private rules
    // as the operator secret — before the first request can mint a
    // session against it.
    if let Some(public) = &opts.public {
        crate::board_identity::write_config(
            state_dir,
            &crate::board_identity::Config {
                host: public.host.clone(),
                issuer: public.issuer.clone(),
                company: public.company.clone(),
            },
        )?;
    }
    let mut opts = opts.clone();
    // The readiness nonce reaches a spawned board through its
    // environment (`ui start` sets it); an in-process fixture sets the
    // field. Either way it is consumed here — it never appears in a
    // response, and nothing after this point needs the env var.
    if let Ok(nonce) = std::env::var(READY_NONCE_ENV) {
        std::env::remove_var(READY_NONCE_ENV);
        if !nonce.is_empty() && opts.ready_nonce.is_none() {
            opts.ready_nonce = Some(nonce);
        }
    }
    // The tailnet proof's operator latch starts with this process: read
    // tailscaled's operator user now, never trust a caller-made latch.
    opts.agent_uid = board_boot_agent_uid(state_dir, opts.agent_uid)?;
    // CAD-1085: the root profile pins the credential-entry origin. It is
    // resolved from the daemon once (no agent or loaded guest needed), so
    // every later Host/Origin decision is the deployment's, not a request
    // field. A fixture may inject it; nothing else sets it. An absent or
    // non-separate origin disables trusted entry EXPLICITLY — it never
    // falls back to this board's own origin.
    if opts.credential_entry_origin.is_none() {
        let (installed, origin) = super::credential_entry_config(state_dir);
        // `installed` alone (even with the owner down, or with an origin
        // this deployment cannot use) blocks the legacy secret paths.
        opts.protected_profile = opts.protected_profile || installed;
        opts.credential_entry_origin = origin;
    }
    let entry = credential_entry::EntryOrigin::from_opts(&opts);
    let entry_hosts = entry
        .as_ref()
        .map(credential_entry::EntryOrigin::host_forms)
        .unwrap_or_default();
    if entry_hosts.is_empty() && opts.credential_entry_origin.is_some() {
        eprintln!(
            "warning: the protected profile's credential origin is not a separate https origin \
             — trusted credential entry is unsupported"
        );
        opts.credential_entry_origin = None;
    }
    // The entry host is NOT added to the ordinary board allowlist: it is
    // accepted only by the credential-entry gate, which serves just its own
    // page/API there. Its https Origin is a valid same-origin write Origin.
    if let Some(origin) = entry.as_ref().map(credential_entry::EntryOrigin::origin) {
        if !opts
            .allow_origins
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(origin))
        {
            opts.allow_origins.push(origin.to_string());
        }
    }
    opts.tailnet_latch = if opts.tailnet.is_some() {
        crate::tailnet_proof::OperatorLatch::at_startup(opts.tailscaled_socket.as_deref())
    } else {
        Default::default()
    };
    // CAD-1283 test seam: pause before the actual bind so a driver can
    // hold this start's port and reproduce a native AddrInUse collision.
    // Delays only `Server::http` below — nonce, identity, pid and
    // readiness proofs are unchanged, and no failure is fabricated.
    // Compiled only under the `test-seam` feature, which release builds
    // refuse (CAD-482). Valid range 1..=1000 ms.
    #[cfg(feature = "test-seam")]
    if let Ok(ms) = std::env::var("CADENCE_TEST_UI_BIND_DELAY_MS") {
        if let Ok(ms) = ms.parse::<u64>() {
            if (1..=1000).contains(&ms) {
                std::thread::sleep(Duration::from_millis(ms));
            }
        }
    }
    #[cfg(test)]
    let server = match listener {
        Some(listener) => Server::from_listener(listener, None),
        None => Server::http(format!("{}:{}", opts.host, opts.port)),
    };
    #[cfg(not(test))]
    let server = Server::http(format!("{}:{}", opts.host, opts.port));
    let server = server.map_err(|e| {
        let kind = e
            .downcast_ref::<std::io::Error>()
            .map_or(std::io::ErrorKind::Other, std::io::Error::kind);
        if let Some(startup) = opts.startup.take() {
            let _ = startup.send(Err(kind));
        }
        // CAD-1283: an actual AddrInUse with this start's nonce writes
        // `ui.startup-failed-{pid}` — the only writer — so `ui start`
        // can classify its dead child's failure as typed evidence
        // rather than a log substring. The path is scoped to this
        // process's own pid: `create_new` refuses any existing path
        // (stale record under a reused pid, foreign file, symlink,
        // FIFO, dir) and leaves it untouched — no temp, no rename, no
        // overwrite, no unlink; O_NOFOLLOW refuses a planted symlink.
        // A partial or malformed frame reads as false to the consumer,
        // which only ever reads after its own child exited. Absent or
        // unwritable nonce/dir records nothing (a `ui run` with no
        // starter proves nothing to anyone).
        if kind == std::io::ErrorKind::AddrInUse {
            if let Some(nonce) = opts.ready_nonce.as_ref() {
                use std::io::Write;
                use std::os::unix::fs::OpenOptionsExt;
                let frame = json!({
                    "pid": std::process::id(),
                    "nonce": nonce,
                    "kind": "addr_in_use",
                });
                let path = startup_failed_file(state_dir, std::process::id());
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                    .open(path)
                {
                    let _ = f.write_all(frame.to_string().as_bytes());
                }
            }
        }
        Error::internal(format!("ui bind {}:{}: {e}", opts.host, opts.port))
    })?;
    // CAD-841: the daemon owns the device-login config — no pin file,
    // no lock, nothing else for a board process to write or clear. A
    // `ui run --device-login-*` push lands only now, bound port in
    // hand: a failed start never replaced the live settings other
    // boards of this state dir serve (review r1).
    if let Some(triple) = &opts.device_login_push {
        push_device_login_config(state_dir, triple)?;
    }
    // CAD-446: merge decisions appear without a terminal — this process
    // (the operator's, when it proves so) reads the loop's PRs with the
    // operator's `gh`. Started only once the port is ours; a read-only
    // board writes nothing, observations included.
    // `gh` is fixed to an absolute path once, here: neither the sync
    // nor Merge looks it up on PATH again.
    let gh = delivery_sync::resolve_gh(
        opts.gh.as_deref().unwrap_or(Path::new(crate::delivery::GH)),
        std::env::var_os("PATH").as_deref(),
    );
    if let Ok(abs) = &gh {
        opts.gh = Some(abs.clone());
    }
    // CAD-482: a seam-armed board attaches to the credential its
    // fixture daemon minted — refused loudly on other builds/dirs so a
    // fixture never silently falls back to ambient identity. A state
    // dir that still carries the minted token re-attaches: `daemon
    // restart --ui` respawns this process without the arming env.
    opts.seam = crate::test_seam::attach_if_requested(
        state_dir,
        opts.test_seam || crate::test_seam::armed(state_dir),
    )?;
    opts.delivery_sync = (!opts.read_only).then(|| {
        delivery_sync::start(
            state_dir,
            pm_dir,
            opts.delivery_sync_every,
            gh,
            opts.seam.is_some(),
        )
    });
    if let Some(startup) = opts.startup.take() {
        let _ = startup.send(Ok(()));
    }
    let opts = &opts;
    // Only now — the port is bound — prove readiness to the `ui start`
    // that spawned this board. A bind failure above never writes it, so
    // the waiting start sees the dead child plus its ui.log, not a
    // foreign board's health answer (CAD-817).
    // CAD-1207 test seam: a board that binds but never proves readiness,
    // so `ui start`'s timeout path can be exercised. Compiled only under
    // the `test-seam` feature, which release builds refuse (CAD-482).
    #[cfg(feature = "test-seam")]
    let withhold_ready = std::env::var_os("CADENCE_TEST_UI_WITHHOLD_READY").is_some();
    #[cfg(not(feature = "test-seam"))]
    let withhold_ready = false;
    // CAD-1251 test seam: a board whose readiness report comes late (a
    // loaded host's slow cold start), in milliseconds.
    #[cfg(feature = "test-seam")]
    if let Some(ms) = std::env::var("CADENCE_TEST_UI_READY_DELAY_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        std::thread::sleep(Duration::from_millis(ms));
    }
    if let Some(nonce) = opts.ready_nonce.as_ref().filter(|_| !withhold_ready) {
        let marker = json!({"pid": std::process::id(), "nonce": nonce});
        // A `ui.json` save owns `ui.tmp`; keep the marker's sidecar apart.
        let tmp = ready_file(state_dir).with_extension("ready.tmp");
        if std::fs::write(&tmp, marker.to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, ready_file(state_dir));
        }
    }
    eprintln!("cadence ui listening on http://{}:{}", opts.host, opts.port);
    loop {
        let request = match &opts.stop {
            None => match server.recv() {
                Ok(request) => request,
                Err(_) => break,
            },
            Some(stop) => {
                if stop.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                match server.recv_timeout(Duration::from_millis(100)) {
                    Ok(Some(request)) => request,
                    Ok(None) => continue,
                    Err(_) => break,
                }
            }
        };
        // Thread per request: `/api/stream` holds its connection open
        // for the session's lifetime and must not starve the board.
        let (state_dir, pm_dir, opts, dedicated) = (
            state_dir.to_path_buf(),
            pm_dir.to_path_buf(),
            opts.clone(),
            dedicated.clone(),
        );
        std::thread::spawn(move || {
            // CAD-777: the device sign-in exchange is exempt — its
            // handlers make issuer HTTP calls (up to 20 s each), so a
            // slow issuer or a `/code` spammer would stall every
            // unrelated board write. Safe: their only shared state is
            // the pending map under its own mutex, and the daemon
            // serializes the mint itself.
            if serialized_write(request.method(), request.url()) {
                if let Some(busy) = run_serialized_write(
                    request,
                    &state_dir,
                    &pm_dir,
                    &opts,
                    dedicated.as_deref(),
                    WRITE_LOCK_WAIT,
                ) {
                    // A writer that never returns must not queue the board
                    // behind it: answer the retryable refusal the client
                    // already renders as busy (CAD-1653).
                    let _ = busy.respond(board_busy_response());
                }
            } else {
                handle(request, &state_dir, &pm_dir, &opts, dedicated.as_deref());
            }
        });
    }
    Ok(())
}

/// CAD-1374: the owner activity GET. Refuses before any RPC unless the
/// caller is the local operator or a live board owner. The params come only
/// from the allowlisted query fields; the public session is server-held.
fn activity_get(
    request: &Request,
    state_dir: &Path,
    opts: &ServeOpts,
    raw_query: &str,
    method: &str,
) -> std::result::Result<HttpResp, HttpResp> {
    // A live named session (owner or member) reaches the daemon, which
    // checks the owner role and records a member refusal. Missing, invalid
    // or stolen proofs still fail closed in `board_caller`.
    let what = format!(
        "GET {}",
        request.url().split('?').next().unwrap_or_default()
    );
    let caller = operator::board_caller(request, state_dir, opts, false, None)?;
    match &caller {
        operator::Caller::Agent(alias) => {
            return Err(super::write_path::guard_fail(
                "operator_only",
                &format!(
                    "{what} is the operator's decision — this request comes from agent '{alias}'"
                ),
            ))
        }
        operator::Caller::Operator(_) => {
            super::home::prove_operator_peer(request, state_dir, opts, &what, None)?
        }
        operator::Caller::Named(_) => {}
    }
    let mut params = activity_params(raw_query).map_err(|e| err_response(400, e))?;
    let relay = operator::public_relay(request, opts);
    operator::relay_owner_proof(&mut params, relay)?;
    match client::rpc(state_dir, method, params) {
        Ok(out) => Ok(json_response(out)),
        Err(e) => Err(home::rpc_err(&e, method)),
    }
}

/// The allowlisted activity query fields, decoded from the request query.
/// Unknown keys refuse, so nothing a browser names reaches the daemon.
fn activity_params(raw_query: &str) -> std::result::Result<Value, &'static str> {
    let mut out = serde_json::Map::new();
    for raw_pair in raw_query.split('&').filter(|pair| !pair.is_empty()) {
        let (raw_key, raw_value) = raw_pair
            .split_once('=')
            .ok_or("activity query values must use key=value")?;
        let key = pct_decode(raw_key).ok_or("malformed activity query")?;
        let value = pct_decode(raw_value).ok_or("malformed activity query")?;
        if out.contains_key(&key) {
            return Err("duplicate activity query field");
        }
        match key.as_str() {
            "sub" | "action" | "target" | "outcome" | "cursor" => {
                out.insert(key, Value::String(value));
            }
            "from" | "until" => {
                let n: f64 = value
                    .parse()
                    .map_err(|_| "activity time must be a UTC epoch")?;
                if !n.is_finite() {
                    return Err("activity time must be a UTC epoch");
                }
                out.insert(key, json!(n));
            }
            "limit" => {
                let n: u64 = value
                    .parse()
                    .map_err(|_| "activity limit must be an integer")?;
                out.insert(key, json!(n));
            }
            _ => return Err("unknown activity query field"),
        }
    }
    Ok(Value::Object(out))
}
