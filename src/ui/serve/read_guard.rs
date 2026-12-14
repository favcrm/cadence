use std::path::Path;
use std::sync::{MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use serde_json::json;
use tiny_http::{Header, Method, Request};

use super::agents::{agent_detail, AgentReadError};
use super::handle;
use super::http::{err_response, json_response, pct_decode};
use super::member_scope::{member_agent_scope, readable_job_state, scope_member_agent_detail};
use crate::client;
use crate::error::Error;
use crate::issue::Pm;
use crate::ui::setup::WRITE_LOCK;
use crate::ui::write_path::{coded_response, HttpResp, BUSY_RETRY_AFTER_SECS};
use crate::ui::{
    agent_access, app_assistant, app_audiences, app_content, app_contexts, app_explorer,
    app_records, app_release, app_runs, app_screens, apps, artifacts, connections,
    credential_entry, crm_send, endpoints, home, operator, routines, social_publish, threads,
    ServeOpts,
};

/// A board read block's route, by whether it is a read at all.
///
/// One impl per module's `Route` enum (`read_route_enums!`), so a block
/// cannot be copied without the check: [`read_admit`] runs it before any
/// guard or handler.
pub(in crate::ui) trait ReadRoute {
    fn is_read_route(&self) -> bool;
}

macro_rules! read_route_enums {
    ($($t:ty),* $(,)?) => {$(
        impl ReadRoute for $t {
            fn is_read_route(&self) -> bool {
                <$t>::is_read(*self)
            }
        }
    )*};
}

read_route_enums!(
    app_assistant::Route<'_>,
    app_contexts::Route<'_>,
    agent_access::Route<'_>,
    app_audiences::Route<'_>,
    app_records::Route<'_>,
    app_content::Route<'_>,
    connections::Route<'_>,
    credential_entry::Route<'_>,
    crm_send::Route,
    app_release::Route<'_>,
    app_runs::Route<'_>,
    routines::Route<'_>,
    social_publish::Route<'_>,
);

/// [`operator::admit_screen_read`] as the unit refusal [`read_admit`] takes
/// — the screen blocks discard the admitted caller, as they always did.
pub(super) fn screen_read_only(
    request: &Request,
    state_dir: &Path,
    opts: &ServeOpts,
) -> std::result::Result<(), HttpResp> {
    operator::admit_screen_read(request, state_dir, opts).map(|_| ())
}

/// The caller's project scope for a read that names a project (CAD-2212).
/// `Ok(None)` is the operator, served unfiltered; `Ok(Some(set))` is any
/// other caller's readable projects; `Err` is the response to send.
pub(super) fn project_read_scope(
    read_admission: Option<&operator::ReadAdmission>,
    request: &Request,
    pm: &Pm,
    state_dir: &Path,
    opts: &ServeOpts,
) -> std::result::Result<Option<std::collections::BTreeSet<String>>, HttpResp> {
    let Some(admission) = read_admission else {
        return Err(err_response(503, "read admission is missing"));
    };
    let actor = operator::read_actor(admission, request, state_dir, opts)?;
    Ok((actor != "operator").then(|| crate::project_policy::readable(pm, &actor)))
}

/// A project outside a non-operator caller's scope — absent or refused —
/// answers as unknown, in words that name no project (CAD-2212). The
/// handlers' own unknown-project error lists every registered key, so it
/// is kept for the operator only.
pub(super) fn hidden_project(
    scope: Option<&std::collections::BTreeSet<String>>,
    key: &str,
) -> Option<HttpResp> {
    scope
        .is_some_and(|readable| !readable.contains(key))
        .then(|| err_response(404, "unknown project"))
}

/// The one admit sequence for a board read block: a route that matched a
/// write surface is `405`, the guard runs before the handler, and only an
/// admitted caller reaches it. `None` means no route matched and the
/// caller's chain continues; `Some` is the response to send.
pub(in crate::ui) fn read_admit<R: ReadRoute>(
    request: &mut Request,
    state_dir: &Path,
    opts: &ServeOpts,
    matched: Option<R>,
    admit: fn(&Request, &Path, &ServeOpts) -> std::result::Result<(), HttpResp>,
    handle: impl FnOnce(&mut Request, R) -> HttpResp,
) -> Option<HttpResp> {
    let route = matched?;
    if !route.is_read_route() {
        return Some(err_response(405, "method not allowed"));
    }
    if let Err(response) = admit(request, state_dir, opts) {
        return Some(response);
    }
    Some(handle(request, route))
}

/// A table read row's admission, chosen by its class (CAD-1696).
///
/// The read and write guards differ beyond the class name: a read never runs
/// the browser write guard, and `ScreenRead` admits a member where
/// `OperatorOnly` refuses one. A class with no read rule is refused rather
/// than admitted, so a read row cannot be declared with a write-only class.
pub(in crate::ui) fn table_read_guard(
    class: operator::RouteClass,
    request: &Request,
    state_dir: &Path,
    opts: &ServeOpts,
) -> std::result::Result<(), HttpResp> {
    match class {
        operator::RouteClass::OperatorOnly => {
            operator::admit_operator_read(request, state_dir, opts)
        }
        operator::RouteClass::ScreenRead => {
            operator::admit_screen_read(request, state_dir, opts).map(|_| ())
        }
        operator::RouteClass::AgentAllowed => {
            operator::admit_read(request, state_dir, opts).map(|_| ())
        }
        // `CallerScoped` means "the generic read gate is the whole guard": it
        // already admitted this request, and a second `admit_read` would only
        // repeat it. `endpoints::tests::only_the_agent_detail_row_is_gate_only`
        // pins that meaning to the one read row that relies on it.
        operator::RouteClass::CallerScoped => Ok(()),
        operator::RouteClass::Session
        | operator::RouteClass::RecipientToken
        | operator::RouteClass::Refused => Err(err_response(
            500,
            "this endpoint table row cannot be served as a read",
        )),
    }
}

/// Run one table read row: guard by class, then the row's handler
/// (CAD-1696). `None` means no read row matched and the chain continues.
pub(in crate::ui) fn read_dispatch(
    request: &mut Request,
    state_dir: &Path,
    pm_dir: &Path,
    opts: &ServeOpts,
    admission: Option<&operator::ReadAdmission>,
    bound: endpoints::Bound<'_>,
) -> HttpResp {
    let row = bound.endpoint;
    if let Err(response) = table_read_guard(row.class, request, state_dir, opts) {
        return response;
    }
    // A bound value that fails its validator answers the row's own refusal,
    // exactly as the write dispatcher does — never the handler.
    if let Some(response) = bound.invalid() {
        return response;
    }
    match row.id {
        endpoints::RouteId::WorkspaceList => {
            apps::workspace(request, state_dir, "app_workspace_list", None)
        }
        endpoints::RouteId::WorkspaceShow => {
            apps::workspace(request, state_dir, "app_workspace_show", bound.get("id"))
        }
        endpoints::RouteId::AutomaticUpdatesGet => {
            app_explorer::automatic_updates_get(state_dir, bound.get("id").unwrap_or_default())
        }
        endpoints::RouteId::MemberAccessGet => app_explorer::member_access_get(
            request,
            bound.get("id").unwrap_or_default(),
            state_dir,
            opts,
        ),
        endpoints::RouteId::AgentDetail => {
            let alias = bound.get("alias").unwrap_or_default();
            // The viewer verdict the OperatorOnly reads use: only the
            // operator's session (with peer proof) gets the saved job text.
            let operator = operator::admit_operator_read(request, state_dir, opts).is_ok();
            let Some(admission) = admission else {
                return err_response(503, "read admission is missing");
            };
            let proof = admission.relay_proof();
            match agent_detail(
                state_dir,
                alias,
                operator,
                &proof,
                #[cfg(test)]
                opts.agent_detail_show_hook.as_deref(),
            ) {
                Ok(mut detail) => {
                    #[cfg(test)]
                    if let Some(hook) = opts.agent_detail_read_hook.as_ref() {
                        hook(alias);
                    }
                    if operator {
                        if let Err(response) =
                            operator::admit_operator_read(request, state_dir, opts)
                        {
                            return response;
                        }
                    } else {
                        let actor = match operator::read_actor(admission, request, state_dir, opts)
                        {
                            Ok(actor) => actor,
                            Err(response) => return response,
                        };
                        let pm = match Pm::at(pm_dir) {
                            Ok(pm) => pm,
                            Err(_) => {
                                return err_response(503, "project task scope is unavailable")
                            }
                        };
                        let jobs = match readable_job_state(state_dir, &pm, &actor, &proof) {
                            Ok(jobs) => jobs,
                            Err(_) => {
                                return err_response(503, "project task scope is unavailable")
                            }
                        };
                        let scope = match member_agent_scope(state_dir, &proof) {
                            Ok(scope) => scope,
                            Err(_) => return err_response(503, "agent read scope is unavailable"),
                        };
                        let current_jobs = readable_job_state(state_dir, &pm, &actor, &proof);
                        let current_scope = member_agent_scope(state_dir, &proof);
                        if current_jobs
                            .as_ref()
                            .map(|current| current.fingerprint)
                            .ok()
                            != Some(jobs.fingerprint)
                            || current_scope.as_ref().ok() != Some(&scope)
                        {
                            return err_response(503, "agent read scope changed");
                        }
                        if !detail["agent"]["alias"]
                            .as_str()
                            .is_some_and(|target| scope.has_alias(target))
                        {
                            return err_response(404, "Unknown managed agent");
                        }
                        scope_member_agent_detail(&mut detail, &jobs.bindings);
                    }
                    json_response(detail)
                }
                Err(AgentReadError::Unavailable) => {
                    err_response(503, "agent read scope is unavailable")
                }
                Err(AgentReadError::Daemon(error)) => err_response(404, &error),
            }
        }
        endpoints::RouteId::AgentRoles => match client::rpc(state_dir, "agent_roles", json!({})) {
            Ok(roles) => json_response(roles),
            Err(error) => home::rpc_err(&error, "agent_roles"),
        },
        endpoints::RouteId::ArtifactRead => artifacts::read(
            request,
            state_dir,
            bound.get("artifact").unwrap_or_default(),
            bound.get("version").unwrap_or_default(),
        ),
        endpoints::RouteId::ArtifactVersions => artifacts::versions(
            request,
            state_dir,
            bound.get("artifact").unwrap_or_default(),
        ),
        endpoints::RouteId::ConversationsRead => {
            let install = bound.get("id").unwrap_or_default();
            threads::conversations(state_dir, crate::master::ALIAS, &|key: &str| {
                (key == "install").then(|| install.to_string())
            })
        }
        endpoints::RouteId::ProjectLifecycle => {
            let key = bound.get("key").unwrap_or_default();
            match Pm::at(pm_dir) {
                Ok(pm) => {
                    match crate::issue::write::project_lifecycle_checked(&pm, state_dir, key) {
                        Ok(out) => json_response(out),
                        Err(Error::Rejected(m)) if m.starts_with("no project ") => {
                            err_response(404, "unknown project")
                        }
                        Err(e) => err_response(503, &e.to_string()),
                    }
                }
                Err(error) => err_response(503, &error.to_string()),
            }
        }
        endpoints::RouteId::ProjectFinancialsGet => {
            let key = bound.get("key").unwrap_or_default();
            let actor = match admission.map(|a| operator::read_actor(a, request, state_dir, opts)) {
                Some(Ok(actor)) => actor,
                Some(Err(resp)) => return resp,
                None => return err_response(503, "read admission is missing"),
            };
            let pm = match Pm::at(pm_dir) {
                Ok(pm) => pm,
                Err(error) => return err_response(503, &error.to_string()),
            };
            if crate::issue::project::get(&pm.dir, key)
                .ok()
                .flatten()
                .is_none()
                || crate::ui::project_policy::refused(&pm, key, &actor)
            {
                return err_response(404, "unknown project");
            }
            match client::rpc(
                state_dir,
                "project_financials_summary",
                json!({ "project": key }),
            ) {
                Ok(out) => json_response(out),
                Err(e) => err_response(503, &e.to_string()),
            }
        }
        _ => err_response(500, "a write row reached the read dispatcher"),
    }
}

/// A board write waits this long for the one writer before answering
/// `resource_busy`: long enough for an ordinary write queued behind
/// another, short enough that a stuck request never queues the board.
pub(in crate::ui) const WRITE_LOCK_WAIT: Duration = Duration::from_secs(5);

/// [`WRITE_LOCK`] with a deadline. `None` means another write still holds
/// it after `within`, so the caller answers a retryable refusal instead of
/// blocking its thread for the holder's whole daemon call. A poisoned lock
/// is recovered exactly as the blocking `lock()` did.
pub(in crate::ui) fn acquire_write_lock(within: Duration) -> Option<MutexGuard<'static, ()>> {
    let deadline = Instant::now() + within;
    loop {
        match WRITE_LOCK.try_lock() {
            Ok(guard) => return Some(guard),
            Err(TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) if Instant::now() >= deadline => return None,
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// Whether this request takes the board's one writer. Every method
/// `handle` treats as a write is serialized — `PUT` included, because the
/// wiki serves PUT writes — except the device sign-in exchange (CAD-777),
/// frame mount minting, mount token teardown, and closed screen-service calls
/// (`app_screens::service` acquires [`WRITE_LOCK`] only for mutating ops so
/// read-only screen queries do not contend with board writes; CAD-2534).
pub(super) fn serialized_write(method: &Method, url: &str) -> bool {
    if !matches!(
        method,
        Method::Post | Method::Patch | Method::Delete | Method::Put
    ) {
        return false;
    }
    let raw_path = url.split('?').next().unwrap_or("");
    // Match `handle`'s percent-decoded path so encoded equivalents never take
    // the outer lock and spin on `app_screens::service_with_lock_wait`; malformed
    // escapes fail closed as serialized.
    let Some(path) = pct_decode(raw_path) else {
        return true;
    };
    !(method == &Method::Post
        && (matches!(
            path.as_str(),
            "/api/session/device/code"
                | "/api/session/device/poll"
                | "/api/app-screen-services/call"
        ) || app_screens::tool_revoke_route(&path)
            || matches!(
                endpoints::resolve("POST", &path).map(|b| b.endpoint.id),
                Some(endpoints::RouteId::Mount)
            )))
}

/// Run one write under [`WRITE_LOCK`]. The guard is dropped only after
/// `handle` returns, so no write can dispatch without it. `Some(request)`
/// means the writer stayed busy for `within`: the request is unanswered
/// and the caller refuses it (CAD-1658).
pub(super) fn run_serialized_write(
    request: Request,
    state_dir: &Path,
    pm_dir: &Path,
    opts: &ServeOpts,
    dedicated: Option<&str>,
    within: Duration,
) -> Option<Request> {
    let Some(_guard) = acquire_write_lock(within) else {
        return Some(request);
    };
    handle(request, state_dir, pm_dir, opts, dedicated);
    None
}

/// The board's writer is still busy: transient, like a daemon `busy`
/// refusal (`busy_response`), so the client retries instead of failing.
pub(in crate::ui) fn board_busy_response() -> HttpResp {
    let mut resp = coded_response(
        503,
        "resource_busy",
        "the board is finishing another write — retry shortly",
        None,
    );
    resp.add_header(Header::from_bytes("Retry-After", BUSY_RETRY_AFTER_SECS.to_string()).unwrap());
    resp
}
