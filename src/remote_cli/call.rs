//! Shared authorize-and-call flow for CLI and wiki verbs.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use super::agent::{
    enroll_receipt_correlates, profile_board_too_old, profile_receipt_correlates,
    skill_receipt_correlates, skill_refusal,
};
use super::artifact::{
    artifact_tenant_too_old, document_lifecycle_unavailable, document_submit_receipt,
    document_submit_refusal, is_template_or_document_verb, template_receipt_correlates,
    template_store_refusal, template_tenant_too_old,
};
use super::delivery::{
    delivery_enqueue_failure, enqueue_failed_message, policy_receipt_correlates,
    review_claim_receipt_correlates, review_diff_page_usable, review_job_board_too_old,
    review_job_not_enrolled, review_submit_receipt_correlates, tenant_cannot_serve,
    HOSTED_MERGE_GATE_VERBS, PROJECT_SCOPED_GATE_VERBS, VERDICT_AGENT_REVIEWS_UNSUPPORTED,
    VERDICT_BODY_UNSUPPORTED,
};
use super::http::{post, request_timeout};
use super::issue::{
    issue_receipt_correlates, project_receipt_correlates, timeline_board_too_old,
    ISSUE_LS_LIMIT_UNSUPPORTED,
};
use super::message::{
    ack_receipt_correlates, channel_post_receipt_correlates, send_receipt_correlates,
    ticket_receipt_correlates,
};
use super::platform::{
    app_action_refusal, connected_effect_stage_answer, connection_authorization_url,
    connection_list_answer, connection_providers_answer, contains_qr_key, platform_error_details,
    project_whatsapp_connection_answer,
};
use super::protocol::{
    call_effect, cli_requested_scopes, mutation_reconcile, settings_op_scope, Surface,
    AUTH_TIMEOUT, CALL_TIMEOUT, MAX_TTL, RECONCILE_MESSAGE_ACK, RECONCILE_UNKNOWN,
    REMOTE_MASTER_STATUS_VERB, REMOTE_SETTINGS_VERB, REMOTE_VERBS,
};
use super::reply::{
    ambiguous_mutation_error, board_gate_refused, classify_with_refusal, decode_refusal,
    explicit_mutation_uncertainty, is_object_body, message_family_refusal, post_forward_failure,
    refusal_correlation, refusal_error, refusal_fields, tracker_unavailable_before_verb,
    unusable_success_error, Refusal, Verdict,
};
use super::session::{renewed_credential, Credential};
use super::settings::settings_receipt_correlates;
use super::team::{team_argument_shape, team_receipt_correlates};
use super::wiki::{
    wiki_argument_keys, wiki_copy_refusal, wiki_copy_unserved, wiki_transfer_shape,
    wiki_write_receipt_correlates, WIKI_ACTIONS,
};
use super::{
    actor_credential, agent_credential, reject, AgentSlot, RemoteAnswer, RemoteTarget,
    CREDENTIAL_REJECTED,
};
use crate::error::{Error, Result};
use crate::remote_auth::auth_dir;

/// `POST /__platform/{cli,wiki}/authorize` — exchange the live `hct_` for one
/// actor envelope scoped to `scopes`. The request is the strict relay shape;
/// the answer must echo the version and carry a compact-JWS envelope.
pub(super) fn authorize(
    target: &RemoteTarget,
    cred: &Credential,
    surface: Surface,
    verb: &str,
    scopes: &[&str],
    timeout: Duration,
) -> Result<String> {
    let (status, _, body) = authorize_answer(target, cred, surface, scopes, MAX_TTL, timeout)?;
    match status {
        200 => envelope_of(surface, body),
        s if (300..400).contains(&s) => Err(reject("remote redirect refused")),
        401 => {
            // Only a 401 about the bearer itself may be answered by re-minting
            // a cached agent credential. A policy 401 (for example
            // `scope_not_granted`) is authorization and stays final.
            let (refusal, _) = decode_refusal(status, body.as_ref());
            match refusal {
                Refusal::Authentication | Refusal::Uncertain => Err(Error::invalid(
                    CREDENTIAL_REJECTED,
                    refusal_error(status, body.as_ref()).to_string(),
                )),
                _ => Err(refusal_error(status, body.as_ref())),
            }
        }
        403 if refusal_fields(body.as_ref()).0
            == Some(agent_credential::HUMAN_SESSION_REQUIRED) =>
        {
            Err(Error::invalid(
                agent_credential::HUMAN_SESSION_REQUIRED,
                refusal_error(status, body.as_ref()).to_string(),
            ))
        }
        403 if matches!(verb, "issue_message_send" | "issue_messages_read")
            && body
                .as_ref()
                .and_then(|b| b.pointer("/error/code"))
                .and_then(Value::as_str)
                == Some("forbidden") =>
        {
            Err(Error::invalid(
                "insufficient_scope",
                "this login cannot write to this workspace (it lacks cli.write), and a new login \
                 only helps if your role allows it. Nothing was sent (insufficient_scope, HTTP 403)",
            ))
        }
        _ => Err(refusal_error(status, body.as_ref())),
    }
}

/// The strict authorize request and its raw answer, before any refusal is
/// decoded, so `doctor` can classify what `authorize` turns into an error.
pub(super) fn authorize_answer(
    target: &RemoteTarget,
    cred: &Credential,
    surface: Surface,
    scopes: &[&str],
    ttl_seconds: u64,
    timeout: Duration,
) -> Result<(u16, Option<u64>, Option<Value>)> {
    let (relay, version) = surface.relay();
    post(
        &target.endpoint,
        &format!("{relay}/authorize"),
        &cred.access_token,
        &json!({
            "version": version,
            "organization_id": target.org_id,
            "audience": target.endpoint,
            "requested_scopes": scopes,
            "ttl_seconds": ttl_seconds,
        }),
        timeout,
    )
}

/// The envelope in a 200 authorize answer: it must echo the version and carry
/// a compact JWS.
pub(super) fn envelope_of(surface: Surface, body: Option<Value>) -> Result<String> {
    let (_, version) = surface.relay();
    let body = body.ok_or_else(|| reject("remote authorize answered non-JSON"))?;
    let envelope = body["envelope"].as_str().unwrap_or_default();
    let compact_jws = envelope.split('.').all(|p| {
        !p.is_empty()
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    }) && envelope.split('.').count() == 3;
    if body["version"].as_str() != Some(version) || !compact_jws {
        return Err(reject("remote authorize returned an invalid envelope"));
    }
    Ok(envelope.to_string())
}

/// One `POST /__platform/{cli,wiki}/call` attempt: fresh envelope, strict
/// body, never an authority-shaped key. A wiki envelope requests only the
/// scope its action needs (`write` → `wiki.write`, else `wiki.read`).
/// `arguments` carries only the verb's own payload (identity/org/destination
/// live only in the verified envelope).
fn call_once(
    target: &RemoteTarget,
    cred: &Credential,
    surface: Surface,
    verb: &str,
    arguments: &Map<String, Value>,
    deadline: Instant,
) -> Result<(u16, Option<u64>, Option<Value>)> {
    let scopes: &[&str] = match surface {
        // CAD-1586: the settings verb mints a narrow envelope scoped to
        // the operation (read vs write); master status exposes the
        // configured model/allowlist, so it mints settings.read (manager
        // ruling — generic cli.read never implies Settings access).
        Surface::Cli if verb == REMOTE_SETTINGS_VERB => &[settings_op_scope(
            arguments
                .get("operation")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        )],
        Surface::Cli if verb == REMOTE_MASTER_STATUS_VERB => &["settings.read"],
        Surface::Cli => cli_requested_scopes(verb),
        Surface::Wiki if verb == "write" => &["wiki.write"],
        Surface::Wiki => &["wiki.read"],
    };
    let envelope = authorize(
        target,
        cred,
        surface,
        verb,
        scopes,
        request_timeout(deadline, AUTH_TIMEOUT)?,
    )?;
    let (relay, version) = surface.relay();
    // A wiki body always carries `arguments` (`{}` when there are none).
    let mut body = match surface {
        Surface::Cli => json!({"version": version, "envelope": envelope, "verb": verb}),
        Surface::Wiki => {
            json!({"version": version, "envelope": envelope, "action": verb, "arguments": {}})
        }
    };
    if !arguments.is_empty() {
        body["arguments"] = Value::Object(arguments.clone());
    }
    // A mutation's transport failure after the call was attempted is
    // outcome-unknown, not a rejection — the write may have landed, so the
    // caller must reconcile with the verb's own read, never assume nothing
    // landed. This covers the CLI writes and the wiki `write` action alike:
    // the surface decides, not a CLI-only verb list.
    let effect = call_effect(surface, verb, arguments);
    post(
        &target.endpoint,
        &format!("{relay}/call"),
        &cred.access_token,
        &body,
        request_timeout(deadline, CALL_TIMEOUT)?,
    )
    .map_err(|e| {
        if effect.is_mutation() && e.kind() != "unknown" {
            Error::unknown(format!(
                "{e} — {}",
                effect.reconciliation().unwrap_or(RECONCILE_UNKNOWN)
            ))
        } else {
            e
        }
    })
}

/// Execute within the command-owned deadline. Continuations reuse it rather
/// than starting a fresh wake budget for each range.
pub fn call_verb(
    target: &RemoteTarget,
    verb: &str,
    arguments: Map<String, Value>,
    deadline: Instant,
    wake_timeout: u64,
    note: impl Fn(&str),
) -> Result<RemoteAnswer> {
    let dir = auth_dir(None).map_err(|_| {
        reject("remote credential directory is unavailable — set HOME or XDG_CONFIG_HOME")
    })?;
    let session = agent_credential::bound_session();
    call_verb_until_retry(
        target,
        verb,
        arguments,
        deadline,
        wake_timeout,
        &dir,
        true,
        session.as_deref(),
        note,
        std::thread::sleep,
    )
}

#[allow(clippy::too_many_arguments)]
#[doc(hidden)]
pub fn call_verb_for_slot(
    dir: &Path,
    target: &RemoteTarget,
    verb: &str,
    arguments: Map<String, Value>,
    deadline: Instant,
    wake_timeout: u64,
    agent: &AgentSlot,
    note: impl Fn(&str),
) -> Result<RemoteAnswer> {
    call_verb_until_retry(
        target,
        verb,
        arguments,
        deadline,
        wake_timeout,
        dir,
        true,
        Some(agent),
        note,
        std::thread::sleep,
    )
}

/// `call_verb` with the credential dir and the sleep injectable — tests
/// drive the wake loop without wall-clock cost and point the credential
/// dir at a fixture. The verb allowlist is checked *here*, on the shared
/// path, so no caller can bypass it.
#[cfg(test)]
pub(super) fn call_verb_in(
    target: &RemoteTarget,
    verb: &str,
    arguments: Map<String, Value>,
    wake_timeout: u64,
    dir: &Path,
    note: impl Fn(&str),
    sleep: impl Fn(Duration),
) -> Result<RemoteAnswer> {
    // I2: an unlisted verb is refused before a credential is even loaded.
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(wake_timeout))
        .ok_or_else(|| reject("invalid wake timeout"))?;
    call_verb_until(
        target,
        verb,
        arguments,
        deadline,
        wake_timeout,
        dir,
        note,
        sleep,
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn call_verb_until(
    target: &RemoteTarget,
    verb: &str,
    arguments: Map<String, Value>,
    deadline: Instant,
    wake_timeout: u64,
    dir: &Path,
    note: impl Fn(&str),
    sleep: impl Fn(Duration),
) -> Result<RemoteAnswer> {
    call_verb_until_retry(
        target,
        verb,
        arguments,
        deadline,
        wake_timeout,
        dir,
        true,
        None,
        note,
        sleep,
    )
}

/// One remote verb under an existing deadline. `retry_wake` is false for
/// wiki transfer writes and `job_status`: a busy or unknown result is not
/// replayed. Reads and enumerates keep the existing wake loop.
#[allow(clippy::too_many_arguments)]
pub(crate) fn call_bounded(
    target: &RemoteTarget,
    verb: &str,
    arguments: Map<String, Value>,
    deadline: Instant,
    wake_timeout: u64,
    retry_wake: bool,
    note: impl Fn(&str),
) -> Result<RemoteAnswer> {
    let dir = auth_dir(None).map_err(|_| {
        reject("remote credential directory is unavailable — set HOME or XDG_CONFIG_HOME")
    })?;
    let session = agent_credential::bound_session();
    call_verb_until_retry(
        target,
        verb,
        arguments,
        deadline,
        wake_timeout,
        &dir,
        retry_wake,
        session.as_deref(),
        note,
        std::thread::sleep,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn call_verb_until_retry(
    target: &RemoteTarget,
    verb: &str,
    arguments: Map<String, Value>,
    deadline: Instant,
    wake_timeout: u64,
    dir: &Path,
    retry_wake: bool,
    agent: Option<&AgentSlot>,
    note: impl Fn(&str),
    sleep: impl Fn(Duration),
) -> Result<RemoteAnswer> {
    // I2: an unlisted verb is refused before a credential is even loaded.
    let surface = if REMOTE_VERBS.contains(&verb) {
        Surface::Cli
    } else if WIKI_ACTIONS.contains(&verb) {
        Surface::Wiki
    } else {
        return Err(reject(format!(
            "verb '{verb}' is not in the remote allowlist — never sent"
        )));
    };
    if matches!(surface, Surface::Wiki) {
        let allowed = wiki_argument_keys(verb);
        if let Some(key) = arguments.keys().find(|k| !allowed.contains(&k.as_str())) {
            return Err(reject(format!(
                "wiki {verb} argument '{key}' is not in the allowlist — never sent"
            )));
        }
        wiki_transfer_shape(verb, &arguments)?;
    }
    team_argument_shape(verb, &arguments)?;
    // What this call can change, and the read that reconciles an answer which
    // does not prove the effect. Fixed for the whole call (the wake retry only
    // ever follows a pre-forward `waking` verdict), so a lost or unusable
    // answer is classified once, the same way on every surface.
    let effect = call_effect(surface, verb, &arguments);
    let budget_over = || -> Error {
        Error::busy_coded(
            "waking",
            format!(
                "org '{}' is still waking after {}s — retry, or pass a \
                 larger --wake-timeout",
                target.org, wake_timeout
            ),
        )
    };
    if wake_timeout == 0 {
        return Err(budget_over());
    }
    // CAD-2149: a managed session's hosted verbs ride its own credential.
    // `None` means the member's login, as for every human shell.
    let mut on_agent = agent_credential::applies(agent, target, surface, verb);
    let keyed_create = matches!(surface, Surface::Cli)
        && verb == "issue_new"
        && arguments.contains_key("request_id");
    // Inspection and both legs of an attempt change must keep the bound actor.
    // Initial dispatch keeps its existing compatibility behavior.
    let review_attempt = verb == "review_assignments"
        || (verb == "review_assignments_write"
            && matches!(
                arguments.get("action").and_then(Value::as_str),
                Some("cancel" | "retry")
            ));
    let pin_managed_actor = keyed_create || review_attempt;
    let identity_changed = || {
        if review_attempt {
            return Error::invalid(
                "agent_credential_required",
                "A managed assigned-review operation needs its own agent credential; the member login was not used.",
            );
        }
        reject(
            "retryable issue creation requires the same acting identity; this attempt was not \
             run. If an earlier result is unknown, inspect the board before trying from a \
             different agent or login",
        )
    };
    if pin_managed_actor && agent.is_some() && on_agent.is_none() {
        return Err(identity_changed());
    }
    let require_agent =
        (verb == "platform_call" && agent.is_some()) || agent.is_some_and(|s| s.require_agent);
    if require_agent && on_agent.is_none() {
        return Err(agent_credential::platform_agent_required());
    }
    if agent.is_some() && verb.starts_with("agent_enroll_") {
        return Err(Error::invalid(
            "managed_caller_refused",
            "hosted CLI enrollment verbs cannot run inside a managed daemon session — never sent",
        ));
    }
    if agent.is_some() && matches!(verb, "app_autonomy_show" | "app_autonomy_set") {
        return Err(Error::invalid(
            "managed_caller_refused",
            "app autonomy verbs cannot run inside a managed daemon session — never sent",
        ));
    }
    let managed_pane = agent.is_some();
    let mut reissued = false;
    loop {
        request_timeout(deadline, AUTH_TIMEOUT)?;
        let (agent_cred, from_agent_cache) = match on_agent {
            Some(slot) => {
                match agent_credential::bearer(
                    slot,
                    target,
                    dir,
                    deadline,
                    &note,
                    !(pin_managed_actor || require_agent),
                )? {
                    Some((credential, source)) => (
                        Some(credential),
                        matches!(source, agent_credential::Source::Cached),
                    ),
                    None if pin_managed_actor => return Err(identity_changed()),
                    None if require_agent => {
                        return Err(agent_credential::platform_agent_required());
                    }
                    None => (None, false),
                }
            }
            None => (None, false),
        };
        let using_agent = agent_cred.is_some();
        let (cred, actor_source) = match agent_cred {
            Some(cred) => (cred, None),
            None if managed_pane => (renewed_credential(dir, target, deadline)?, None),
            None => {
                let op = if verb == "review_assignments_write" {
                    arguments.get("action").and_then(Value::as_str)
                } else {
                    arguments.get("operation").and_then(Value::as_str)
                };
                let (c, src) =
                    actor_credential::bearer_for(target, dir, deadline, surface, verb, op)?;
                (c, Some(src))
            }
        };
        let from_cache =
            from_agent_cache || actor_source.as_ref().is_some_and(|src| src.is_cached());
        // A login that records its capabilities must hold the wiki scope the
        // action needs; a legacy login with none is left to the server's check.
        if matches!(surface, Surface::Wiki) && !cred.capabilities.is_empty() {
            let scope = if verb == "write" {
                "wiki.write"
            } else {
                "wiki.read"
            };
            if !cred.capabilities.iter().any(|c| c == scope) {
                return Err(reject(format!(
                    "wiki {verb} needs the {scope} capability, which this remote login \
                     lacks — nothing was sent. CLI commands are unaffected. `cadence login` \
                     does not request wiki access by default; wiki access needs a login the \
                     workspace owner grants with {scope}"
                )));
            }
        }
        // CAD-1586: `settings_agents` needs the operation's narrow
        // settings.* scope; `master_status` needs settings.read. A login
        // without the needed scope is refused here, before a request is
        // built — never downgraded to another verb or the local org.
        //
        // CAD-2165: the managed refusal for these owner-class verbs lives in
        // `cli::remote`, which runs before this call. It is not repeated here:
        // duplicating it implied a second authority, and the scope checks
        // below still refuse an agent credential that lacks the operation.
        if verb == REMOTE_SETTINGS_VERB && !cred.capabilities.is_empty() {
            let operation = arguments
                .get("operation")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let scope = settings_op_scope(operation);
            if !cred.capabilities.iter().any(|c| c == scope) {
                return Err(reject(format!(
                    "`settings agents` operation '{operation}' needs the {scope} \
                     capability, which this remote login lacks — nothing was sent. \
                     `cadence login` does not request settings access by default; \
                     settings access needs a login the workspace owner grants with {scope}"
                )));
            }
        }
        if verb == REMOTE_MASTER_STATUS_VERB
            && !cred.capabilities.is_empty()
            && !cred.capabilities.iter().any(|c| c == "settings.read")
        {
            return Err(reject(
                "`master status` needs the settings.read capability, which this \
                 remote login lacks — nothing was sent. `cadence login` does not \
                 request settings access by default; it needs a login the workspace \
                 owner grants with settings.read",
            ));
        }
        if Instant::now() >= deadline {
            return Err(Error::busy_coded(
                "timeout",
                "remote command deadline elapsed during session renewal",
            ));
        }
        let answered = call_once(target, &cred, surface, verb, &arguments, deadline);
        // A tenant that predates the agent identity refuses the credential with
        // exactly this code, before it forwards or runs anything. That one
        // answer keeps the login; every other refusal is the agent's own.
        let refused_agent = match (&answered, on_agent) {
            (Err(error), Some(_)) if using_agent => {
                error.code() == Some(agent_credential::HUMAN_SESSION_REQUIRED)
            }
            (Ok((403, _, body)), Some(_)) if using_agent => {
                refusal_fields(body.as_ref()).0 == Some(agent_credential::HUMAN_SESSION_REQUIRED)
            }
            _ => false,
        };
        if refused_agent {
            if review_attempt {
                return Err(Error::invalid(
                    agent_credential::HUMAN_SESSION_REQUIRED,
                    "The workspace refused the managed agent credential for assigned reviews; the member login was not used.",
                ));
            }
            if keyed_create {
                return Err(identity_changed());
            }
            if require_agent {
                return Err(Error::invalid(
                    agent_credential::HUMAN_SESSION_REQUIRED,
                    "This platform action requires a person. The member login was not used for the action.",
                ));
            }
            if let Some(slot) = on_agent.take() {
                slot.keep_login(&note, "this workspace has not been updated to accept it");
            }
            continue;
        }
        // CAD-2165: a cached bearer the board no longer accepts (rotation or
        // revocation) is dropped and re-minted once. A freshly minted bearer is
        // the agent's own refusal and stays final, and a 401 is answered before
        // the verb runs, so the retry cannot double-apply a write.
        let rejected_cached = (using_agent
            || actor_source.as_ref().is_some_and(|src| src.is_cached()))
            && from_cache
            && !reissued
            && match &answered {
                Ok((401, ..)) => true,
                Err(error) => error.code() == Some(CREDENTIAL_REJECTED),
                _ => false,
            };
        if rejected_cached {
            if let Some(slot) = on_agent {
                slot.invalidate();
            }
            if let Some(src) = actor_source {
                src.invalidate_cached();
            }
            reissued = true;
            continue;
        }
        let (status, retry_after, mut body) = answered.map_err(|error| {
            if verb == "delivery_enqueue" && error.kind() == "unknown" {
                return delivery_enqueue_failure(&target.org, &arguments, None).unwrap_or(error);
            }
            error
        })?;
        if verb == "delivery_enqueue" {
            if let Some(error) =
                delivery_enqueue_failure(&target.org, &arguments, Some((status, body.as_ref())))
            {
                return Err(error);
            }
        }
        let platform_operation = (verb == "platform_call")
            .then(|| arguments.get("operation").and_then(Value::as_str))
            .flatten();
        if effect.is_mutation() {
            let uncertainty = explicit_mutation_uncertainty(body.as_ref()).or_else(|| {
                if platform_operation == Some("call")
                    && arguments.get("tool").and_then(Value::as_str)
                        == Some("private_app_review_apply")
                {
                    return refusal_fields(body.as_ref())
                        .0
                        .filter(|code| *code == "operation_uncertain");
                }
                None
            });
            if let Some(code) = uncertainty {
                return Err(Error::unknown(format!(
                    "the remote action may already have committed \
                     (outcome_unknown, HTTP {status}, reason {code}); {}. \
                     Nothing was retried; saved credentials are kept",
                    effect.reconciliation().unwrap_or(RECONCILE_UNKNOWN)
                )));
            }
        }
        if (200..300).contains(&status) {
            match platform_operation {
                Some("call")
                    if !body.as_ref().is_some_and(|answer| {
                        answer.get("ok").and_then(Value::as_bool) == Some(true)
                            && answer.get("data").is_some_and(Value::is_object)
                    }) =>
                {
                    if let Some(reconcile) = effect.reconciliation() {
                        return Err(Error::unknown(format!(
                            "remote tool returned no usable receipt — {reconcile}"
                        )));
                    }
                    return Err(reject("remote tool returned no usable response"));
                }
                Some("call") if body.as_ref().is_some_and(contains_qr_key) => {
                    return Err(reject(
                        "refused unsafe app response containing pairing QR material",
                    ));
                }
                Some("connected_read")
                    if !body.as_ref().is_some_and(|answer| {
                        crate::platform::agenticos_provider::valid_connected_read_receipt(answer)
                            && answer.pointer("/data/effect").and_then(Value::as_str)
                                == Some("read")
                            && answer.pointer("/data/price").is_some()
                            && answer
                                .pointer("/data/result")
                                .is_some_and(|result| !result.is_null())
                    }) =>
                {
                    return Err(Error::unknown(format!(
                        "remote connected read returned no usable settled receipt — {}",
                        effect.reconciliation().unwrap_or(RECONCILE_UNKNOWN)
                    )));
                }
                Some("connected_effect")
                    if !body.as_ref().is_some_and(connected_effect_stage_answer) =>
                {
                    return Err(Error::unknown(format!(
                        "remote connected-effect stage returned no usable answer — {}",
                        effect.reconciliation().unwrap_or(RECONCILE_UNKNOWN)
                    )));
                }
                Some("status")
                    if !body.as_ref().is_some_and(|answer| {
                        answer.get("ok").and_then(Value::as_bool) == Some(true)
                            && answer.get("data").is_some_and(Value::is_object)
                            && matches!(
                                answer.pointer("/data/outcome").and_then(Value::as_str),
                                Some("recorded" | "unrecorded" | "unknown")
                            )
                            && arguments
                                .get("key")
                                .is_none_or(|key| answer.pointer("/data/key") == Some(key))
                            && arguments
                                .get("jobId")
                                .is_none_or(|job| answer.pointer("/data/job/id") == Some(job))
                    }) =>
                {
                    return Err(reject(
                        "the remote platform status lookup returned no usable answer",
                    ));
                }
                Some("artifact")
                    if !body.as_ref().is_some_and(|answer| {
                        answer.get("ok").and_then(Value::as_bool) == Some(true)
                            && answer.get("data").is_some_and(Value::is_object)
                    }) =>
                {
                    return Err(reject(
                        "the remote platform artifact read returned no usable window",
                    ));
                }
                Some("tools")
                    if !body
                        .as_ref()
                        .and_then(|answer| answer.get("tools"))
                        .is_some_and(Value::is_array) =>
                {
                    return Err(reject("the remote tool catalog is unavailable"));
                }
                Some("connection_providers")
                    if !body.as_ref().is_some_and(connection_providers_answer) =>
                {
                    return Err(reject(
                        "the hosted connection providers answer is incomplete — \
                         nothing was listed; no empty catalog is reported",
                    ));
                }
                Some("connection_list") if !body.as_ref().is_some_and(connection_list_answer) => {
                    return Err(reject(
                        "the hosted connection list answer is incomplete — \
                         nothing was listed; no empty connection list is reported",
                    ));
                }
                Some("connection_start")
                    if !body
                        .as_ref()
                        .is_some_and(|answer| connection_authorization_url(answer).is_some()) =>
                {
                    return Err(Error::unknown(format!(
                        "remote connection enrollment returned no usable authorization \
                         link — {}",
                        effect.reconciliation().unwrap_or(RECONCILE_UNKNOWN)
                    )));
                }
                Some(op) if op.starts_with("whatsapp_") => {
                    if body.as_ref().is_some_and(contains_qr_key) {
                        return Err(reject(
                            "refused unsafe WhatsApp response containing pairing QR material",
                        ));
                    }
                    let Some(projected) = body
                        .as_ref()
                        .and_then(|raw| project_whatsapp_connection_answer(op, raw))
                    else {
                        if let Some(reconcile) = effect.reconciliation() {
                            return Err(Error::unknown(format!(
                                "remote WhatsApp lifecycle call returned no usable allowlisted answer — {reconcile}"
                            )));
                        }
                        return Err(reject(
                            "the hosted WhatsApp response is incomplete — nothing was emitted",
                        ));
                    };
                    body = Some(projected);
                }
                _ => {}
            }
        }
        // A successful status without the complete, correlated enqueue
        // receipt cannot establish whether — or as whose message, in which
        // workspace and conversation — the mutation landed. Unknown, never
        // a rejection and never a false success to replay blindly.
        if verb == "message_send"
            && (200..300).contains(&status)
            && !body
                .as_ref()
                .is_some_and(|receipt| send_receipt_correlates(receipt, &arguments, target, &cred))
        {
            return Err(Error::unknown(
                "remote send returned no usable correlated receipt — enqueue outcome is unknown",
            ));
        }
        if verb == "message_ack"
            && (200..300).contains(&status)
            && !body
                .as_ref()
                .is_some_and(|receipt| ack_receipt_correlates(receipt, &arguments, target))
        {
            return Err(Error::unknown(format!(
                "remote inbox ack returned no usable correlated receipt — {RECONCILE_MESSAGE_ACK}"
            )));
        }
        // A 2xx that does not echo this write is not evidence it landed. Reading
        // it as a refusal invites a new --message and a second stored copy, and
        // reading it as success claims something nobody saw.
        if matches!(verb, "issue_message_send" | "issue_messages_read")
            && (200..300).contains(&status)
            && !body
                .as_ref()
                .is_some_and(|receipt| ticket_receipt_correlates(verb, receipt, &arguments))
        {
            return Err(Error::unknown(format!(
                "the remote answered without a matching receipt — {}",
                mutation_reconcile(verb).unwrap_or(RECONCILE_UNKNOWN)
            )));
        }
        if verb == "issue_attach" && (200..300).contains(&status) {
            let expected_id = arguments.get("id").and_then(Value::as_str);
            let expected_name = arguments
                .get("name")
                .and_then(Value::as_str)
                .map(|name| format!("hosted:{name}"));
            let encoded = arguments.get("data").and_then(Value::as_str);
            let expected_size = encoded.filter(|data| data.len() % 4 == 0).and_then(|data| {
                (data.len() / 4 * 3)
                    .checked_sub(data.bytes().rev().take_while(|byte| *byte == b'=').count())
            });
            let correlated = body.as_ref().is_some_and(|reply| {
                reply
                    .get("id")
                    .and_then(Value::as_str)
                    .zip(expected_id)
                    .is_some_and(|(actual, expected)| actual.eq_ignore_ascii_case(expected))
                    && reply.get("artifact").and_then(Value::as_str) == expected_name.as_deref()
                    && reply.get("size").and_then(Value::as_u64)
                        == expected_size.map(|size| size as u64)
                    && expected_id.is_some()
                    && expected_name.is_some()
                    && expected_size.is_some()
            });
            if !correlated {
                return Err(Error::unknown(
                    "remote attachment returned no correlated receipt — outcome is unknown",
                ));
            }
        }
        if verb == "issue_review" && (200..300).contains(&status) {
            // The committed verdict must be the one this call asked for: same
            // artifact, and the digest the tenant verified from storage. A
            // reply that names anything else is not evidence this verdict
            // landed, so the outcome stays unknown rather than becoming a
            // refusal.
            let correlated = arguments
                .get("artifact")
                .and_then(Value::as_str)
                .zip(arguments.get("digest").and_then(Value::as_str))
                .zip(arguments.get("decision").and_then(Value::as_str))
                .is_some_and(|((artifact, digest), decision)| {
                    body.as_ref()
                        .and_then(|reply| reply.get("review"))
                        .is_some_and(|review| {
                            review.get("artifact").and_then(Value::as_str) == Some(artifact)
                                && review.get("digest").and_then(Value::as_str) == Some(digest)
                                && review.get("decision").and_then(Value::as_str) == Some(decision)
                        })
                });
            if !correlated {
                return Err(Error::unknown(
                    "remote review returned no correlated receipt — outcome is unknown",
                ));
            }
        }
        // A 2xx is a success only when it carries a JSON object: an absent,
        // null or non-object body cannot be a receipt for the write it
        // answered. The call may have committed, so the outcome is unknown —
        // never a false success, never a rejection, never a replay. (The
        // verbs with a required correlated receipt check their own shape
        // above, before this.)
        if effect.is_mutation() && (200..300).contains(&status) && !is_object_body(body.as_ref()) {
            return Err(unusable_success_error(
                status,
                effect.reconciliation().unwrap_or(RECONCILE_UNKNOWN),
            ));
        }
        // AOS-777: a diff page is evidence only when it names the pinned
        // revisions. An empty or foreign page must not read as "no more".
        if verb == "review_diff" && (200..300).contains(&status) {
            let usable = body.as_ref().is_some_and(review_diff_page_usable);
            if !usable {
                return Err(Error::rejected(
                    "remote `review_diff` returned no usable page; nothing was read",
                ));
            }
        }
        // A 2xx object is a receipt only when it names what this call wrote —
        // the tenant's own reply contract, mirrored by the native route. A
        // malformed or foreign receipt cannot prove the write landed, so it is
        // the same unknown outcome a lost answer is, never a false success.
        let receipt_missing = effect.is_mutation()
            && (200..300).contains(&status)
            && body.as_ref().is_some_and(|reply| match verb {
                "issue_new" | "issue_comment" | "issue_set" | "issue_link" | "issue_unlink" => {
                    !issue_receipt_correlates(verb, reply, &arguments)
                }
                "project_policy" => !policy_receipt_correlates(reply, &arguments),
                "project_new" => !project_receipt_correlates(reply, &arguments),
                "agent_profile_create" | "agent_profile_update" => {
                    !profile_receipt_correlates(verb, reply, &arguments)
                }
                "workspace_skill_draft"
                | "workspace_skill_approve"
                | "workspace_skill_revoke"
                | "workspace_skill_delete" => !skill_receipt_correlates(verb, reply, &arguments),
                "document_submit" => !document_submit_receipt(reply),
                "review_claim" => !review_claim_receipt_correlates(reply, &arguments),
                "review_submit" => !review_submit_receipt_correlates(reply, &arguments),
                "team_invite" | "team_revoke_invite" | "team_set_role" | "team_remove" => {
                    !team_receipt_correlates(verb, status, reply, &arguments)
                }
                REMOTE_SETTINGS_VERB => !settings_receipt_correlates(
                    arguments
                        .get("operation")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    reply,
                    &arguments,
                ),
                "write" if matches!(surface, Surface::Wiki) && arguments.contains_key("text") => {
                    !wiki_write_receipt_correlates(reply, &arguments)
                }
                "template_create" | "template_revise" | "template_approve" | "document_create"
                | "document_export" => !template_receipt_correlates(verb, reply, &arguments),
                "agent_enroll_start" | "agent_enroll_approve" | "agent_enroll_revoke" => {
                    !enroll_receipt_correlates(verb, reply, &arguments)
                }
                "channel_post" => !channel_post_receipt_correlates(reply),
                _ => false,
            });
        if receipt_missing {
            return Err(Error::unknown(format!(
                "remote `{verb}` returned no correlated receipt — outcome is unknown; {}",
                effect.reconciliation().unwrap_or(RECONCILE_UNKNOWN)
            )));
        }
        let refusal_code = refusal_fields(body.as_ref()).0.map(str::to_owned);
        let refusal_reason = refusal_fields(body.as_ref()).1.map(str::to_owned);
        // A 5xx with no pre-forward proof may come from the platform *after*
        // the mutation was attempted: the write may have landed behind an
        // unanswerable reply, so it is an unknown outcome, never availability
        // ("retry later") and never a refusal. Only a documented waking
        // response, the board's gate refusal, a CLI tracker refusal or a
        // 501 not-implemented are treated as pre-effect.
        let after_forward = effect.is_mutation()
            && post_forward_failure(status, body.as_ref(), matches!(surface, Surface::Cli));
        // A funded platform call may still be in progress or uncertain on
        // a same-key replay; preserve its dedicated reconciliation guidance.
        // CAD-2226: an uncertain `connection_start` is the same unresolved
        // outcome — the one-time link may exist but cannot be read back.
        let platform_outcome_unknown = effect.is_mutation()
            && matches!(
                platform_operation,
                Some(
                    "call"
                        | "connected_read"
                        | "connection_start"
                        | "whatsapp_connect"
                        | "whatsapp_start"
                        | "whatsapp_stop"
                        | "whatsapp_disconnect"
                        | "whatsapp_rescope"
                )
            )
            && !board_gate_refused(body.as_ref())
            && !tracker_unavailable_before_verb(status, body.as_ref())
            && ((status == 409
                && matches!(
                    refusal_code.as_deref(),
                    Some("uncertain" | "idempotency_in_progress")
                ))
                || (status >= 500
                    && status != 501
                    && body.as_ref().and_then(|b| b["state"].as_str()).is_none()));
        let unknown_correlation = refusal_correlation(body.as_ref());
        // CAD-2101: a board without the profile verbs answers 501; say to
        // update it, not that coordination is unavailable.
        if let Some(error) = profile_board_too_old(verb, status) {
            return Err(error);
        }
        if let Some(error) = review_job_board_too_old(verb, status) {
            return Err(error);
        }
        if let Some(error) = review_job_not_enrolled(verb, status, refusal_code.as_deref()) {
            return Err(error);
        }
        if let Some(why) = timeline_board_too_old(verb, status, refusal_code.as_deref(), &arguments)
        {
            return Err(reject(why));
        }
        if let Some(error) = wiki_copy_unserved(verb, status, refusal_code.as_deref(), &arguments) {
            return Err(error);
        }
        // A 409 that carries a `conflict` body stays a checked conflict.
        let conflict_body = body.as_ref().is_some_and(|b| b.get("conflict").is_some());
        if !conflict_body {
            if let Some(error) =
                wiki_copy_refusal(verb, status, refusal_code.as_deref(), &arguments)
            {
                return Err(error);
            }
        }
        let platform_details = if platform_outcome_unknown {
            platform_error_details(body.as_ref())
        } else {
            String::new()
        };
        // CAD-2001: a project-scoped gate verb the tenant cannot serve is a
        // release-order problem, not an availability blip and not "no
        // evidence". Report it before the generic decoder can call it
        // retryable. A checked write conflict keeps its own verdict: the call
        // ran and proved nothing was written.
        if status == 501
            && matches!(
                verb,
                "issue_message_send"
                    | "issue_messages"
                    | "issue_messages_read"
                    | "message_ack"
                    | "channel_list"
                    | "channel_read"
                    | "channel_post"
            )
        {
            let nothing = if matches!(verb, "issue_messages" | "channel_list" | "channel_read") {
                "read"
            } else {
                "changed"
            };
            let command = match verb {
                "issue_message_send" => "issue say",
                "issue_messages_read" => "issue messages-read",
                "message_ack" => "inbox ack",
                "channel_list" => "channel ls",
                "channel_read" => "channel read",
                "channel_post" => "channel post",
                _ => "issue messages",
            };
            return Err(Error::invalid(
                "not_implemented",
                artifact_tenant_too_old(command, status, nothing),
            ));
        }
        if status == 501 && matches!(verb, "artifact_find" | "artifact_show" | "artifact_read") {
            let verb = verb.replacen('_', " ", 1);
            return Err(reject(artifact_tenant_too_old(&verb, status, "read")));
        }
        // CAD-2286: availability is decided by the type list alone, and a
        // submit refusal keeps the store's code.
        if let Some(error) = document_lifecycle_unavailable(verb, status, body.as_ref())
            .or_else(|| document_submit_refusal(verb, status, body.as_ref()))
        {
            return Err(error);
        }
        if status == 501 && is_template_or_document_verb(verb) {
            let nothing = if matches!(
                verb,
                "template_list" | "template_show" | "template_blob_read" | "document_show"
            ) {
                "read"
            } else {
                "changed"
            };
            let command = verb.replacen('_', " ", 1);
            return Err(Error::invalid(
                "not_implemented",
                template_tenant_too_old(&command, status, nothing),
            ));
        }
        if let Some(error) = template_store_refusal(verb, status, body.as_ref()) {
            return Err(error);
        }
        // AOS-727: a board that predates `include_agent_reviews` refuses it the
        // same way. Checked first: a board that knows it knows `include_body`,
        // so a refusal with both fields names this one.
        if verb == "audit_verdicts_project"
            && arguments.contains_key("include_agent_reviews")
            && status == 400
            && refusal_code.as_deref() == Some("invalid_request")
        {
            return Err(Error::invalid(
                VERDICT_AGENT_REVIEWS_UNSUPPORTED,
                "the board does not know `include_agent_reviews` for verdicts",
            ));
        }
        // CAD-2150: a board that predates `include_body` refuses the field as an
        // invalid request. That is not "the tenant cannot serve the verb": the
        // plain read still works, so the caller gets a typed code and re-reads
        // without the field instead of the release-order refusal.
        if verb == "audit_verdicts_project"
            && arguments.contains_key("include_body")
            && status == 400
            && refusal_code.as_deref() == Some("invalid_request")
        {
            return Err(Error::invalid(
                VERDICT_BODY_UNSUPPORTED,
                "the board does not know `include_body` for verdicts",
            ));
        }
        // CAD-2277: a board that predates `limit` on `issue_ls` refuses the field
        // as `invalid_request` (400). Surface a typed code so the CLI can retry
        // once without `limit` and slice locally instead of failing outright.
        if verb == "issue_ls"
            && arguments.contains_key("limit")
            && status == 400
            && refusal_code.as_deref() == Some("invalid_request")
        {
            return Err(Error::invalid(
                ISSUE_LS_LIMIT_UNSUPPORTED,
                "the board does not know `limit` for `issue ls`",
            ));
        }
        if PROJECT_SCOPED_GATE_VERBS.contains(&verb) || HOSTED_MERGE_GATE_VERBS.contains(&verb) {
            let checked_conflict = body.as_ref().is_some_and(|b| {
                b.get("conflict").is_some()
                    || b.pointer("/error/code").and_then(Value::as_str) == Some("revision_conflict")
            });
            if !checked_conflict {
                if let Some(why) = tenant_cannot_serve(verb, status, body.as_ref()) {
                    return Err(reject(why));
                }
            }
        }
        if platform_operation == Some("connected_read")
            && status == 400
            && refusal_code.as_deref() == Some("invalid_request")
        {
            return Err(Error::invalid(
                "invalid_request",
                "the connected read was refused: check the input and connection, or update \
                 the hosted tenant server if it predates connected-read support",
            ));
        }
        // AOS-627: the stage's refusals are named by the board (`not_allowlisted`,
        // `connection_access_denied`, `capability_unavailable`, ...). The generic
        // classification drops the code of a 403, 404 or 503, so print it here.
        // A board that predates the operation refuses it as `invalid_request`.
        // Only the stage's own pre-effect refusals are definite: 400/403/404/409,
        // and the two 503 codes the board returns before staging. A 401 keeps its
        // login remedy, a waking answer keeps its wake path, and any other 5xx
        // stays an unknown outcome (the row may exist), reconciled by replaying
        // the same stage.
        if platform_operation == Some("connected_effect")
            && !board_gate_refused(body.as_ref())
            && !tracker_unavailable_before_verb(status, body.as_ref())
        {
            let definite = match (status, refusal_code.as_deref()) {
                (400 | 403 | 404 | 409, Some(code)) => Some(code),
                (503, Some(code @ ("capability_unavailable" | "authority_unavailable"))) => {
                    Some(code)
                }
                _ => None,
            };
            if let Some(code) = definite {
                let hint = if code == "invalid_request" {
                    " — check the input and connection, or update the hosted tenant server if \
                     it predates connected-effect support"
                } else {
                    ""
                };
                return Err(reject(format!(
                    "the stage was refused (HTTP {status}, {code}){hint}; nothing was staged \
                     and nothing ran"
                )));
            }
        }
        if matches!(platform_operation, Some("status" | "artifact"))
            && (status == 501
                || (status == 400
                    && matches!(
                        refusal_code.as_deref(),
                        Some("invalid_request" | "unknown_verb")
                    )
                    && arguments.get("body").is_none()
                    && arguments.get("query").is_none()))
        {
            let op_name = platform_operation.unwrap_or("status");
            return Err(reject(format!(
                "the tenant could not serve `platform {op_name}` (HTTP {status}{}) — update the \
                 tenant server first, then this Cadence client; nothing was started or billed",
                refusal_code
                    .as_deref()
                    .map_or(String::new(), |c| format!(", {c}"))
            )));
        }
        // CAD-2226: a hosted server that predates the owner-enrollment
        // operations answers the unknown operation with 501 or 400
        // `invalid_request`/`unknown_verb`. That is a release-order problem:
        // it is not an empty catalog, not an empty connection list and not a
        // missing link, so nothing is invented and nothing falls back to the
        // local daemon.
        if matches!(
            platform_operation,
            Some("connection_providers" | "connection_list" | "connection_start")
        ) && (status == 501
            || (status == 400
                && matches!(
                    refusal_code.as_deref(),
                    Some("invalid_request" | "unknown_verb")
                )))
        {
            let operation = platform_operation.unwrap_or_default();
            let consequence = if operation == "connection_start" {
                "no authorization link exists and no account was linked"
            } else {
                "this is not an empty list"
            };
            return Err(reject(format!(
                "the hosted tenant server does not serve `platform call` operation \
                 `{operation}` (HTTP {status}{}) — update the hosted server first, then this \
                 Cadence client; {consequence}",
                refusal_code
                    .as_deref()
                    .map_or(String::new(), |c| format!(", {c}"))
            )));
        }
        if matches!(
            platform_operation,
            Some(
                "whatsapp_status"
                    | "whatsapp_connect"
                    | "whatsapp_start"
                    | "whatsapp_stop"
                    | "whatsapp_disconnect"
                    | "whatsapp_rescope"
            )
        ) && (status == 501
            || (status == 400
                && matches!(
                    refusal_code.as_deref(),
                    Some("invalid_request" | "unknown_verb")
                )))
        {
            let operation = platform_operation.unwrap_or_default();
            return Err(reject(format!(
                "the hosted tenant server does not serve `platform call` operation \
                 `{operation}` (HTTP {status}{}) — update the hosted server first, then this \
                 Cadence client",
                refusal_code
                    .as_deref()
                    .map_or(String::new(), |c| format!(", {c}"))
            )));
        }
        let tool_name = arguments.get("tool").and_then(Value::as_str);
        if platform_operation == Some("call")
            && matches!(
                tool_name,
                Some(
                    "app_call"
                        | "app_describe"
                        | "app_skill"
                        | "board_pending_actions"
                        | "board_request_approval_code"
                        | "board_confirm_action_code"
                )
            )
            && !(status == 503 && tool_name != Some("board_request_approval_code"))
        {
            if let Some(error) = app_action_refusal(status, refusal_code.as_deref(), body.as_ref())
            {
                return Err(error);
            }
        }
        let verdict = classify_with_refusal(status, retry_after, body, |body| {
            if verb == "approval_request_decide" {
                if let Some(message) = enqueue_failed_message(status, body) {
                    return Error::invalid("enqueue_failed", message);
                }
            }
            // Older tenants reject the new issue_set field as invalid_request.
            // Keep the safe code so the command can explain the version boundary.
            if verb == "issue_set"
                && status == 400
                && refusal_code.as_deref() == Some("invalid_request")
            {
                return Error::invalid("invalid_request", refusal_error(status, body).to_string());
            }
            if let Some(error) = skill_refusal(
                verb,
                status,
                refusal_code.as_deref(),
                refusal_reason.as_deref(),
            ) {
                return error;
            }
            message_family_refusal(verb, status, refusal_code.as_deref(), body)
                .unwrap_or_else(|| refusal_error(status, body))
        });
        match verdict {
            Verdict::Done(Err(_e)) if platform_outcome_unknown => {
                return Err(Error::unknown(format!(
                    "remote platform call returned HTTP {status}{platform_details} — {}",
                    effect.reconciliation().unwrap_or(RECONCILE_UNKNOWN)
                )));
            }
            Verdict::Done(Err(_e)) if after_forward => {
                return Err(ambiguous_mutation_error(
                    status,
                    unknown_correlation,
                    effect.reconciliation().unwrap_or(RECONCILE_UNKNOWN),
                ));
            }
            Verdict::Done(result) => return result.map(RemoteAnswer::Ok),
            Verdict::Conflict(body) => return Ok(RemoteAnswer::Conflict(body)),
            Verdict::Waking(wait) => {
                if !retry_wake {
                    return Err(budget_over());
                }
                let now = Instant::now();
                let remaining = deadline
                    .checked_duration_since(now)
                    .ok_or_else(budget_over)?;
                if wait >= remaining {
                    return Err(budget_over());
                }
                note(&format!(
                    "Starting {}… waiting for it to become ready",
                    target.org
                ));
                sleep(wait);
            }
        }
    }
}
