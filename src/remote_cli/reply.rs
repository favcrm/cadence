//! Hosted reply classification and bounded refusal decoding.

use std::time::Duration;

use serde_json::Value;

use super::protocol::WAKE_WAIT_MAX;
use super::reject;
use crate::error::{Error, Result};

/// The remote did not establish why the credential was refused.
pub const REMOTE_CREDENTIAL_UNCERTAIN: &str = "remote_credential_uncertain";

/// The board refused the call at its own gate, before the verb reached the
/// platform. Its refusal carries the `board` hop marker; the platform's own
/// answers do not. A gate refusal is therefore a definite pre-effect
/// refusal, not an ambiguous outcome.
pub(super) fn board_gate_refused(body: Option<&Value>) -> bool {
    body.and_then(|b| b.pointer("/error/hop"))
        .and_then(Value::as_str)
        == Some("board")
}

/// The explicitly uncertain answers take precedence over any wake hint: a
/// contradictory response cannot prove the write was not forwarded.
pub(super) fn explicit_mutation_uncertainty(body: Option<&Value>) -> Option<&str> {
    match refusal_fields(body).0 {
        Some(code @ ("mutation_outcome_uncertain" | "invite_email_uncertain")) => Some(code),
        _ => None,
    }
}

/// Only the documented 503 waking response authorizes a wake retry.
pub(super) fn worker_waking(status: u16, body: Option<&Value>) -> bool {
    status == 503
        && body.and_then(|b| b["state"].as_str()) == Some("waking")
        && explicit_mutation_uncertainty(body).is_none()
}

/// The legacy CLI relay also reports a failed wake before forwarding.
/// This state is not proof for separate upload endpoints.
fn cli_wake_failed(status: u16, body: Option<&Value>) -> bool {
    status == 503 && body.and_then(|b| b["state"].as_str()) == Some("wake_failed")
}

/// A 5xx after a possible commit is unknown unless the response proves it
/// preceded the write. CLI wake failure and the native tracker's refusal are
/// such proof only for the CLI route, not for separate upload endpoints.
pub(super) fn post_forward_failure(status: u16, body: Option<&Value>, cli_route: bool) -> bool {
    status >= 500
        && status != 501
        && !worker_waking(status, body)
        && !board_gate_refused(body)
        && !(cli_route
            && (cli_wake_failed(status, body) || tracker_unavailable_before_verb(status, body)))
        && explicit_mutation_uncertainty(body).is_none()
}

/// The native CLI route opens its tracker before executing a verb and answers
/// HTTP 503 `tracker_unavailable` when that open fails.
pub(super) fn tracker_unavailable_before_verb(status: u16, body: Option<&Value>) -> bool {
    status == 503 && refusal_fields(body).0 == Some("tracker_unavailable")
}

/// A usable success body for a write is a JSON object: every hosted mutation
/// answers a receipt object, so an absent, `null` or non-object 2xx body proves
/// nothing about the write it answered.
pub(super) fn is_object_body(body: Option<&Value>) -> bool {
    body.is_some_and(Value::is_object)
}

pub(super) fn two_factor_refusal_code(status: u16, code: Option<&str>) -> Option<&'static str> {
    if status != 403 {
        return None;
    }
    match code {
        Some("two_factor_enrollment_required") => Some("two_factor_enrollment_required"),
        Some("two_factor_verification_required") => Some("two_factor_verification_required"),
        Some("two_factor_required") => Some("two_factor_required"),
        _ => None,
    }
}

/// Outcome of one call attempt: either the answer is final, the remote
/// answered a checked write conflict (HTTP 409 + `{conflict,…}` — the
/// caller resyncs, never a retry), or the remote is waking and `wait`
/// is how long to sleep before the next attempt.
pub(super) enum Verdict {
    Done(Result<Value>),
    Conflict(Value),
    Waking(Duration),
}

/// CAD-1434: the safe decoding of a gateway refusal, shared by authorize,
/// cli/wiki call and blob upload. It reads the AOS gateway envelope
/// `{ok:false,error:{code,reason?}}` (or a legacy top-level `code`). The raw
/// body is never echoed. Renewal is a separate adapter; see `renewal_refusal`.
///
/// The gateway's real refusal shapes (AOS-243, `apps/api/src/board/routes.ts`):
/// - authorize/call/upload refusals are `401` with `error.code: "unauthorized"`
///   and, when proven at that layer, `error.reason` naming a policy outcome;
/// - a bare `401 unauthorized` without a reason means the bearer did not
///   resolve, but the server cannot say whether it expired or was revoked;
/// - explicit mutation uncertainty is not a safe retry; other 5xx are availability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Refusal {
    /// The caller was authenticated and a policy outcome refused the action.
    /// A fresh login does not change it, so it never advises login.
    Authorization,
    /// The gateway proved the bearer's session is gone (a terminal code). The
    /// one precise case where a fresh login is the known remedy.
    Authentication,
    /// A 401 the server did not explain. It is not confirmed expiry or
    /// revocation: diagnose read-only before any login.
    Uncertain,
    /// An action may have committed; reconcile it before any repeat.
    MutationUncertain,
    /// Other 5xx: retry later; saved credentials and pending renewal are kept.
    Availability,
    /// An answer whose shape we do not recognise. Conservative fallback.
    Unknown,
}

impl Refusal {
    pub(super) fn with_message(self, text: String) -> Error {
        match self {
            Self::MutationUncertain => Error::unknown(text),
            Self::Uncertain => Error::invalid(REMOTE_CREDENTIAL_UNCERTAIN, text),
            _ => reject(text),
        }
    }

    pub(super) fn category(self) -> &'static str {
        match self {
            Self::Authorization => "authorization",
            Self::Authentication => "authentication",
            Self::Uncertain => "uncertain",
            Self::MutationUncertain => "outcome_unknown",
            Self::Availability => "availability",
            Self::Unknown => "unknown",
        }
    }
}

/// Policy outcomes the gateway names on a 401 (`error.reason`). Each is proven
/// at its own gate, so a fresh login would not change it. Allowlisted: an
/// unknown reason is never trusted as policy.
const POLICY_REASONS: &[&str] = &["scope_not_granted", "grant_narrowed", "binding_mismatch"];

/// The Cadence container's own envelope gate (`src/ui/wiki_envelope.rs`) answers
/// a 403 `insufficient_scope` when the signed grant does not cover the action or
/// the target path. It runs before any daemon mutation. It is authorization, not
/// a login problem, and only on 403: the same code on another status is unknown.
const CONTAINER_SCOPE_CODE: &str = "insufficient_scope";

/// `envelope_invalid` is a structural, expired or legacy-shape envelope. The
/// bearer may be fine, so it is neither terminal session loss nor policy.
const ENVELOPE_REASONS: &[&str] = &["envelope_invalid"];

/// Gateway codes that the issuer or gateway states outright: the session is
/// gone. Only these may ask for a fresh login as the known remedy.
const TERMINAL_CODES: &[&str] = &[
    "invalid_token",
    "invalid_grant",
    "session_expired",
    "session_revoked",
    "lineage_terminal",
];

/// HTTP 403 error codes emitted when workspace org-2FA policy blocks the session.
const TWO_FACTOR_CODES: &[&str] = &[
    "two_factor_enrollment_required",
    "two_factor_verification_required",
    "two_factor_required",
];

const SAFE_APP_AUTH_CODES: &[&str] = &[
    "grant_forbidden",
    "read_only_mode",
    "owner_required",
    "no_decider",
    "not_permitted",
    "approval_authority_changed",
    "authority_changed",
    "otp_invalid",
    "challenge_expired",
    "challenge_invalid",
];

/// Next steps for allowlisted workspace and project HTTP 403 refusals.
fn scoped_403_next_action(code: &str) -> Option<&'static str> {
    match code {
         "membership_changed" => Some(
             "the board could not verify the caller's membership — check your current workspace role \
              and the acting identity for the selected org",
         ),
        "reviewer_not_bound" => Some(
            "this principal is not bound as a reviewer for the project — ask the workspace owner \
             to check `cadence --org <workspace> audit reviewers --project <key>` for the workspace \
             that refused the call, then add the principal while preserving the existing reviewers",
        ),
        "identity_unattested" => Some(
            "this principal's GitHub login is not attested — ask the workspace owner to check \
             `cadence --org <workspace> audit identities` for the workspace that refused the call, \
             then attest the login while preserving the existing identities",
        ),
        "project_not_authorized" => Some(
            "the target issue/project is not authorized for this operation or the project is \
             archived — check the `--project` key and project status",
        ),
        "project_mismatch" => Some(
            "the issue does not belong to the requested project or the project is archived — \
             check the `--project` key and issue/project match",
        ),
        "not_selected" => Some(
            "this repository is not selected for the project — ask the workspace owner to select \
             the repo for this project in the board's GitHub settings (GitHub App project repo \
             plus workspace authorization)",
        ),
        "reviewer_read_only" => Some(
            "reviewer credentials cannot perform tracker writes; this is not a login problem — \
             ask a workspace member authorized for this action to make the change",
        ),
        _ => None,
    }
}

/// A definite hosted delivery or review conflict gets local guidance, never a replay.
fn hosted_conflict_next_action(status: u16, code: Option<&str>) -> Option<&'static str> {
    if status != 409 {
        return None;
    }
    match code? {
        "gate_refused" => Some(
            "the PR did not pass the delivery gate — inspect the reasons with \
             `cadence --org <workspace> delivery check --project <key> --issue <id> \
             --repo <owner/repo> --pr <number> --head <sha>` using the original workspace and head",
        ),
        "head_moved" => Some(
            "the PR head changed — read the current head from GitHub and check that exact SHA \
             before making a new request; the old approval does not apply",
        ),
        "target_changed" => Some(
            "the pinned target changed or is no longer eligible — re-read the linked PR or \
             artifact and pin its current revision; do not reuse approval for the old target",
        ),
        "enqueue_in_progress" => Some(
            "an enqueue is already in progress — check the GitHub merge queue entry and the \
             recorded approval for this exact head; do not enqueue again while it is pending",
        ),
        "review_cancel_required" => Some(
            "the review attempt is not revoked — inspect it with `cadence issue review-assignments`. \
             If it failed without filing a verdict, use `cadence issue cancel-review` for the exact \
             assignment and generation before retrying",
        ),
        _ => None,
    }
}

fn safe_month_token(v: Option<&str>) -> Option<&str> {
    v.filter(|s| {
        s.len() == 7
            && s.as_bytes()[4] == b'-'
            && s.bytes()
                .enumerate()
                .all(|(i, b)| i == 4 || b.is_ascii_digit())
    })
}

fn safe_remediation_text(v: Option<&str>) -> Option<String> {
    let trimmed = v?.trim();
    if trimmed.is_empty() || trimmed.len() > 240 {
        return None;
    }
    if trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Extract bounded, sanitized remediation hints from a typed refusal envelope
/// (`remediation`, `latest_closed`, `earliest_open_month`, `retry_after_seconds`)
/// so arbitrary untrusted server prose never reaches the terminal raw.
pub(super) fn refusal_remediation_suffix(status: u16, body: Option<&Value>) -> Option<String> {
    // These refusals have local guidance. A server hint must not contradict it.
    if status == 403
        || (status == 409 && hosted_conflict_next_action(status, refusal_fields(body).0).is_some())
    {
        return None;
    }
    let body = body?;
    let err = body.get("error");
    let field_str = |key: &str| {
        err.and_then(|e| e.get(key))
            .or_else(|| err.and_then(|e| e.get("details")).and_then(|d| d.get(key)))
            .or_else(|| body.get(key))
            .and_then(Value::as_str)
    };
    let field_u64 = |key: &str| {
        err.and_then(|e| e.get(key))
            .or_else(|| err.and_then(|e| e.get("details")).and_then(|d| d.get(key)))
            .or_else(|| body.get(key))
            .and_then(Value::as_u64)
    };
    let latest_closed = safe_month_token(field_str("latest_closed"));
    let earliest_open = safe_month_token(field_str("earliest_open_month"));
    let retry_after = field_u64("retry_after_seconds");
    let remediation = safe_remediation_text(field_str("remediation"));

    let mut out = String::new();
    let mut month_parts = Vec::new();
    if let Some(lc) = latest_closed {
        month_parts.push(format!("latest_closed: {lc}"));
    }
    if let Some(eo) = earliest_open {
        month_parts.push(format!("earliest_open_month: {eo}"));
    }
    if !month_parts.is_empty() {
        out.push_str(&format!(" [{}]", month_parts.join(", ")));
    }
    if let Some(secs) = retry_after {
        out.push_str(&format!(" — retry after {secs}s"));
    }
    if let Some(rem) = remediation {
        out.push_str(&format!(" — {rem}"));
    }
    (!out.is_empty()).then_some(out)
}

/// Read the safe `error.code` and `error.reason` (or legacy top-level `code`).
/// Only lowercase, bounded tokens survive; anything else is dropped.
pub(super) fn refusal_fields(body: Option<&Value>) -> (Option<&str>, Option<&str>) {
    fn safe(v: Option<&str>) -> Option<&str> {
        v.filter(|c| c.len() <= 64 && c.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
    }
    let error = body.and_then(|b| b.get("error"));
    let code = error
        .and_then(|e| e.get("code"))
        .or_else(|| body.and_then(|b| b.get("code")))
        .and_then(Value::as_str);
    let reason = error.and_then(|e| e.get("reason")).and_then(Value::as_str);
    (safe(code), safe(reason))
}

/// CAD-1434 / AOS-243: the correlation a refusal carries, read only when it is
/// safe to show. `hop` is an allowlisted name (today only the board names a
/// hop) and `request_id` must be a bounded UUID. Anything else is dropped, so
/// no arbitrary server text reaches the message or a log.
pub(super) fn refusal_correlation(body: Option<&Value>) -> Option<String> {
    let error = body.and_then(|b| b.get("error"))?;
    let hop = error
        .get("hop")
        .and_then(Value::as_str)
        .filter(|h| *h == "board")?;
    let id = error
        .get("request_id")
        .and_then(Value::as_str)
        .filter(|id| id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))?;
    Some(format!(" (hop {hop}, request {id})"))
}

/// Decode one refusal to its category plus the safe reason to show. The reason
/// is returned only when it is a known allowlisted value, never raw server text.
pub(super) fn decode_refusal(status: u16, body: Option<&Value>) -> (Refusal, Option<String>) {
    let (code, reason) = refusal_fields(body);
    if matches!(
        code,
        Some("mutation_outcome_uncertain" | "invite_email_uncertain")
    ) {
        return (Refusal::MutationUncertain, code.map(str::to_owned));
    }
    let known_reason =
        reason.filter(|r| POLICY_REASONS.contains(r) || ENVELOPE_REASONS.contains(r));
    let scoped_code = code.filter(|code| scoped_403_next_action(code).is_some());
    if let Some(code) = scoped_code.filter(|_| status == 403 && known_reason.is_none()) {
        return (Refusal::Authorization, Some(code.to_owned()));
    }
    let category = match status {
        // Explicit post-effect uncertainty was handled above.
        500..=599 => Refusal::Availability,
        // A non-auth refusal keeps its safe code (for example `payload_too_large`
        // or a legacy `too_large`) so the caller sees what was refused. It is not
        // a login or availability claim.
        400 | 404 | 409 | 413 | 422 | 429 => Refusal::Unknown,
        401 | 403 => match (code, known_reason) {
            // A policy outcome proven at a gate is authorization, whatever the code.
            (_, Some(r)) if POLICY_REASONS.contains(&r) => Refusal::Authorization,
            (_, Some(_)) => Refusal::Uncertain, // envelope_invalid: not terminal, not policy
            (Some(c), None) if TERMINAL_CODES.contains(&c) => Refusal::Authentication,
            (Some(c), None) if status == 403 && TWO_FACTOR_CODES.contains(&c) => {
                Refusal::Authentication
            }
            (Some("forbidden"), None) => Refusal::Authorization,
            // The container's path/scope refusal: authorization on 403 only.
            (Some(CONTAINER_SCOPE_CODE), None) if status == 403 => Refusal::Authorization,
            (Some(c), None) if status == 403 && SAFE_APP_AUTH_CODES.contains(&c) => {
                Refusal::Authorization
            }
            // A generic 403 with no safe code is still an access denial, never a
            // login or expiry claim.
            (None, None) if status == 403 => Refusal::Authorization,
            (Some("unauthorized"), None) | (None, None) => Refusal::Uncertain,
            _ => Refusal::Unknown,
        },
        _ => Refusal::Unknown,
    };
    // The shown reason: an allowlisted policy/envelope/2FA reason on 401/403, or the
    // safe `error.code` on a non-auth refusal (a payload-size or validation code).
    // Auth-class codes are never shown as a free reason.
    let shown = match status {
        400 | 404 | 409 | 413 | 422 | 429 if scoped_code.is_none() => code.map(str::to_owned),
        403 if code == Some(CONTAINER_SCOPE_CODE) => Some(CONTAINER_SCOPE_CODE.to_owned()),
        403 if code.is_some_and(|c| SAFE_APP_AUTH_CODES.contains(&c)) => code.map(str::to_owned),
        403 if category == Refusal::Authentication
            && code.is_some_and(|c| TWO_FACTOR_CODES.contains(&c)) =>
        {
            code.map(str::to_owned)
        }
        _ => known_reason.map(str::to_owned),
    };
    (category, shown)
}

/// The next action for a decoded refusal. Login is named only for a terminal
/// session loss. Everything else is diagnosed read-only and never retried.
pub(super) fn refusal_message(refusal: Refusal, reason: Option<&str>, status: u16) -> String {
    let code = reason.map_or(String::new(), |r| format!(", reason {r}"));
    let category = refusal.category();
    match refusal {
        Refusal::Authentication if reason.is_some_and(|r| TWO_FACTOR_CODES.contains(&r)) => {
            format!(
                "workspace requires two-factor authentication ({category}, HTTP {status}{code}) — \
                 complete two-factor setup or verification in the browser, then run `cadence login` again"
            )
        }
        Refusal::Authentication => format!(
            "the remote session ended ({category}, HTTP {status}{code}) — run `cadence login` again once"
        ),
        Refusal::Authorization => match reason
            .filter(|_| status == 403)
             .and_then(scoped_403_next_action)
        {
            Some(next_action) => format!(
                "the remote refused this action as not permitted ({category}, HTTP {status}{code}); \
                 {next_action}. Nothing was retried"
            ),
            None => format!(
                "the remote refused this action as not permitted ({category}, HTTP {status}{code}); \
                 a new login does not grant it — check the workspace role and target path (see \
                 docs/REMOTE-AUTH.md, read-only diagnosis), then ask the owner. Nothing was retried"
            ),
        },
        Refusal::Uncertain => format!(
            "the remote did not confirm why it refused the credential ({category}, HTTP {status}{code}); \
             it may or may not be expired — run the read-only diagnosis in docs/REMOTE-AUTH.md \
             before any login. Nothing was retried"
        ),
        Refusal::MutationUncertain => format!(
            "the remote action may already have committed ({category}, HTTP {status}{code}); \
             inspect `team list` or `team invites` with the same explicit --org before \
             repeating the mutation. Nothing was retried; saved credentials are kept"
        ),
        Refusal::Availability => format!(
            "the remote is unavailable ({category}, HTTP {status}{code}) — retry later; \
             saved credentials are kept"
        ),
        Refusal::Unknown => match hosted_conflict_next_action(status, reason) {
            Some(next_action) => format!(
                "the remote refused the request (HTTP {status}{code}) — {next_action}. \
                 Nothing was retried"
            ),
            None => format!(
                "the remote refused the request ({category}, HTTP {status}{code}); it did not match \
                 a known refusal, so nothing was retried"
            ),
        },
    }
}

pub(super) fn classify(status: u16, retry_after: Option<u64>, body: Option<Value>) -> Verdict {
    classify_with_refusal(status, retry_after, body, |body| {
        refusal_error(status, body)
    })
}

/// Let a command choose the terminal refusal before its message is rendered.
pub(super) fn classify_with_refusal(
    status: u16,
    retry_after: Option<u64>,
    body: Option<Value>,
    render_refusal: impl FnOnce(Option<&Value>) -> Error,
) -> Verdict {
    match status {
        200..=299 => Verdict::Done(body.ok_or_else(|| reject("remote answer was not JSON"))),
        503 => {
            let state = body
                .as_ref()
                .and_then(|b| b["state"].as_str())
                .unwrap_or_default();
            let advertised = body
                .as_ref()
                .and_then(|b| b["retry_after_s"].as_u64())
                .or(retry_after)
                .unwrap_or(5);
            match state {
                // Only an explicit `waking` reply may retry — a bare 503
                // (`board_unreachable`, `capability_unavailable`,
                // `runtime_unavailable`) is terminal, like `wake_failed`.
                "waking" => Verdict::Waking(Duration::from_secs(advertised).min(WAKE_WAIT_MAX)),
                "wake_failed" => Verdict::Done(Err(reject(format!(
                    "remote org is not running ({})",
                    body.and_then(|b| b["code"].as_str().map(str::to_string))
                        .unwrap_or_else(|| "wake_failed".into())
                )))),
                // CAD-1434: a bare 503 is availability, decoded the same as
                // every other refusal (no retry, saved login kept).
                _ => Verdict::Done(Err(render_refusal(body.as_ref()))),
            }
        }
        401 | 403 => Verdict::Done(Err(render_refusal(body.as_ref()))),
        s if (300..400).contains(&s) => Verdict::Done(Err(reject("remote redirect refused"))),
        409 => {
            // A checked conflict (`{conflict, current_rev, card, error}`
            // — the payload `write_reply` maps a stale `if_rev` to) is a
            // definite "not written" verdict, never a refusal of the
            // call itself and never retried. The body rides up so the
            // CLI can resync on the spot. Settings RPC uses the typed
            // `{ok:false,error:{code:"revision_conflict",message}}` shape.
            // Other 409 bodies remain generic refusals.
            match body {
                Some(b)
                    if b.get("conflict").is_some()
                        || b.pointer("/error/code").and_then(Value::as_str)
                            == Some("revision_conflict") =>
                {
                    Verdict::Conflict(b)
                }
                _ => Verdict::Done(Err(render_refusal(body.as_ref()))),
            }
        }
        // CAD-1434: 400/413/422/5xx and any other status use the same decoder,
        // so the safe code or availability category is shown, never a bare
        // generic message. None of these retries.
        _ => Verdict::Done(Err(render_refusal(body.as_ref()))),
    }
}

/// CAD-1434: the one place a non-success gateway answer becomes an error. It
/// decodes the safe category and reason, then names the next action.
pub(super) fn refusal_error(status: u16, body: Option<&Value>) -> Error {
    let (refusal, reason) = decode_refusal(status, body);
    let mut text = refusal_message(refusal, reason.as_deref(), status);
    if let Some(correlation) = refusal_correlation(body) {
        text.push_str(&correlation);
    }
    if let Some(hint) = refusal_remediation_suffix(status, body) {
        text.push_str(&hint);
    }
    refusal.with_message(text)
}

/// The answer to a mutating verb whose reply was ambiguous: the write may
/// already have committed, so the outcome is unknown and the caller
/// reconciles with the verb's own read before repeating it. It never advises
/// a bare retry, and it never claims the write failed. `correlation` is the
/// bounded board correlation the refusal may carry.
pub(super) fn ambiguous_mutation_error(
    status: u16,
    correlation: Option<String>,
    reconcile: &str,
) -> Error {
    let mut text = format!(
        "the remote action may already have committed (outcome_unknown, HTTP {status}); \
         {reconcile}. Nothing was retried; saved credentials are kept"
    );
    if let Some(correlation) = correlation {
        text.push_str(&correlation);
    }
    Error::unknown(text)
}

/// A 2xx that cannot be a receipt for the write it answered — no JSON body at
/// all, or a body that is not an object. The call may have committed, so the
/// outcome is unknown: the caller reconciles with the verb's own read rather
/// than replaying the write or reading the empty answer as a success.
pub(super) fn unusable_success_error(status: u16, reconcile: &str) -> Error {
    Error::unknown(format!(
        "the remote answered HTTP {status} without a usable success body — the outcome is \
         unknown; {reconcile}. Nothing was retried; saved credentials are kept"
    ))
}

const PROFILE_WRITE_NOT_PERMITTED: &str = "defining or editing a profile is a live human \
    workspace owner's act, and this login is a member or not a user principal. If you are the \
    owner and this login may have ended, run `cadence login` once. Nothing was written";

/// CAD-1568: actionable text for a verb's typed refusals, keyed on the
/// container's bounded `error.code` — the raw `error.message` the route
/// returns is never shown (a `cli_fail` body can carry arbitrary server
/// text). Today it covers the `cli_message_*` family, CAD-1999's
/// `project_new` registry refusals and a wiki `read` of a missing path
/// (CAD-2260). Unknown or absent codes defer to the generic decoder.
pub(super) fn message_family_refusal(
    verb: &str,
    status: u16,
    code: Option<&str>,
    body: Option<&Value>,
) -> Option<Error> {
    let action: Option<(&'static str, &'static str)> = match (verb, code) {
        ("message_send", Some("recipient_class_unsupported")) => Some((
            "recipient_class_unsupported",
            "remote send reaches `master` (human workspace owner only) or an active \
             workspace specialist alias; that recipient is not available in this workspace",
        )),
        ("message_send", Some("ambiguous_recipient")) => Some((
            "ambiguous_recipient",
            "more than one active specialist matches that alias in this workspace — \
             address the unique profile alias; nothing was sent",
        )),
        ("message_send", Some("app_context_not_bound")) => Some((
            "app_context_not_bound",
            "that `--context-app` is not actively bound to the target specialist \
             for this owner — check the specialist's app bindings; nothing was sent",
        )),
        ("message_send", Some("ambiguous_app_context")) => Some((
            "ambiguous_app_context",
            "that specialist is bound to multiple apps — pass `--context-app <app>` \
             to select one; nothing was sent",
        )),
        ("message_send", Some("message_id_conflict")) => Some((
            "message_id_conflict",
            "that --message id was already used with different content (or \
             belongs to another member) — mint a fresh id; different content \
             under a reused id is a conflict, never a resubmit",
        )),
        ("message_send", Some("rejected")) => Some((
            "rejected",
            "the recipient or the --message id was refused — `sys-` ids are \
             daemon-owned; inspect the selected workspace's recipients and use a \
             non-reserved stable message id",
        )),
        ("message_send", Some("not_permitted")) => Some((
            "not_permitted",
            "remote send requires a verified human workspace owner (or an owner's \
             approved assistant for specialist aliases); agent and ordinary-member \
             credentials are not permitted",
        )),
        ("message_send", Some("insufficient_scope")) => Some((
            "insufficient_scope",
            "this remote login lacks the cli.write grant a send needs — re-login \
             with write scope, then retry",
        )),
        ("message_send", Some("invalid_request")) => Some((
            "invalid_request",
            "the send was refused at the request boundary — the remote call \
             needs a non-empty body and the stable --message id",
        )),
        ("message_ack", Some("not_permitted")) => Some((
            "not_permitted",
            "remote inbox acknowledgement requires the human workspace owner or \
             sending principal; nothing was acknowledged",
        )),
        ("message_ack", Some("insufficient_scope")) => Some((
            "insufficient_scope",
            "this remote login lacks the cli.write grant `inbox ack` needs — \
             re-login with write scope, then retry",
        )),
        ("message_ack", Some("invalid_request")) => Some((
            "invalid_request",
            "remote `inbox ack` was refused at the request boundary — pass a \
             valid alias and positive seq(s) or --through; nothing was acknowledged",
        )),
        ("message_read", Some("not_permitted")) | ("message_inbox", Some("not_permitted")) => {
            Some((
                "not_permitted",
                "remote message readback requires the sending human's identity; \
                 passive inbox inspection requires a human workspace owner",
            ))
        }
        ("channel_post", Some("client_id_conflict")) => Some((
            "client_id_conflict",
            "that --id was already used with different content or in another channel — pick \
             a new --id; nothing was posted",
        )),
        ("channel_post", Some("agent_chain_limit_reached")) => Some((
            "agent_chain_limit_reached",
            "the consecutive autonomous agent reply limit was reached in this channel; wait for \
             a human message before agents post again",
        )),
        ("channel_post", Some("channels_post_disabled")) => Some((
            "channels_post_disabled",
            "proactive channel posting is off for this agent profile — ask the workspace owner \
             to enable `channels_post` on its Agent page before posting autonomously",
        )),
        ("channel_post", Some("dm_not_supported")) => Some((
            "dm_not_supported",
            "channel tools do not access direct-message rooms — use a shared channel room id",
        )),
        ("channel_post", Some("reviewer_read_only")) if status == 403 => Some((
            "reviewer_read_only",
            "a read-only reviewer session cannot post to channels; nothing was sent — ask a \
             workspace member who can post in this channel to send the message",
        )),
        ("channel_read" | "channel_post", Some("not_member")) => Some((
            "not_member",
            "you are not an active member of that channel; nothing was read or sent",
        )),
        ("channel_read" | "channel_post", Some("human_room_forbidden")) => Some((
            "human_room_forbidden",
            "this identity is not permitted to access that room; nothing was read or sent",
        )),
        ("channel_read" | "channel_post", Some("not_found")) => Some((
            "not_found",
            "this workspace has no channel with that id; run `cadence channel ls --org <name>` \
             to list visible channels. Nothing was read or sent",
        )),
        ("channel_read" | "channel_post", Some("human_room_not_found")) => Some((
            "human_room_not_found",
            "this workspace has no channel with that id; run `cadence channel ls --org <name>` \
             to list visible channels. Nothing was read or sent",
        )),
        ("channel_list" | "channel_read" | "channel_post", Some("not_permitted")) => Some((
            "not_permitted",
            "this login is not permitted to access channels here (Home assistants and unpaired \
             callers cannot read or post channels); nothing was read or sent",
        )),
        ("channel_list" | "channel_read" | "channel_post", Some("insufficient_scope")) => {
            Some((
                "insufficient_scope",
                "this remote login lacks the required CLI scope (`cli.read` / `cli.write`) for \
                 channel access — re-login with the required scope and retry",
            ))
        }
        ("channel_list" | "channel_read" | "channel_post", Some("invalid_request")) => Some((
            "invalid_request",
            "the channel call was refused at the request boundary: check room id, cursor, limit, \
             and body bounds (or ensure the hosted server supports channels). Nothing was changed",
        )),
        ("issue_message_send", Some("message_id_conflict")) => Some((
            "message_id_conflict",
            "that --message id was already used with different content, on another ticket, \
             or by another member — pick a new id; nothing was stored",
        )),
        ("issue_message_send" | "issue_messages" | "issue_messages_read", Some("not_found")) => {
            Some((
                "not_found",
                "this workspace has no ticket with that id; nothing was read or changed",
            ))
        }
        // Not what today's relay sends, which refuses at mint (see `authorize`).
        ("issue_message_send" | "issue_messages_read", Some("insufficient_scope")) => Some((
            "insufficient_scope",
            "this remote login lacks the cli.write grant this needs — nothing was sent",
        )),
        // An older relay refuses a verb it does not know the same way, so this
        // cannot say which of the two happened.
        (
            "issue_message_send" | "issue_messages" | "issue_messages_read",
            Some("invalid_request"),
        ) => Some((
            "invalid_request",
            "the call was refused at the request boundary: a value was invalid, or this \
             workspace's hosted service predates ticket messages. Nothing was read or changed",
        )),
        ("message_read", Some("not_found")) => Some((
            "not_found",
            "no CLI message with that id is visible to this human identity; \
             reconcile the original workspace and login before retrying the same id",
        )),
        // CAD-2063: the tenant has no runtime to serve these, so a retry or a
        // new login cannot help.
        (
            "agent_show" | "message_inbox" | "master_status" | "settings_agents",
            Some("container_required"),
        ) => Some((
            "container_required",
            "a hosted workspace cannot serve this command. Retrying will not help, and \
             nothing was changed",
        )),
        // CAD-2101: the profile verbs' typed refusals. The code stays in the
        // text and the board's own message is not shown. (A stale revision is
        // not here: it is a conflict answer, which prints the board's body.)
        ("agent_profile_create" | "agent_profile_update", Some("not_permitted")) => {
            Some(("not_permitted", PROFILE_WRITE_NOT_PERMITTED))
        }
        ("agent_profile_create" | "agent_profile_update", Some("unauthorized")) => {
            Some(("unauthorized", PROFILE_WRITE_NOT_PERMITTED))
        }
        ("agent_profile_show", Some("not_permitted")) => Some((
            "not_permitted",
            "this login may not read that profile; nothing was read",
        )),
        // AOS-727: an agent reviewer's own verdict, refused before it is recorded.
        ("audit_verdict_project", Some("reviewer_profile_not_eligible")) => Some((
            "reviewer_profile_not_eligible",
            "this agent's profile is not active, so its verdicts cannot count; the workspace \
             owner must reactivate it or use an active profile. Nothing was recorded",
        )),
        ("audit_verdict_project", Some("reviewer_is_author")) => Some((
            "reviewer_is_author",
            "this agent's profile worked on the ticket, so it cannot review it; use a \
             profile that did not. Nothing was recorded",
        )),
        ("audit_verdict_project", Some("agent_review_kind_not_allowed")) => Some((
            "agent_review_kind_not_allowed",
            "an agent reviewer files only `standards` and `spec-security` verdicts; Browser \
             QA and combined reviews stay with people. Nothing was recorded",
        )),
        ("agent_profile_show" | "agent_profile_update", Some("not_found")) => Some((
            "not_found",
            "this workspace has no profile with that id, or it is archived and only the \
             owner can read it; nothing was read or changed",
        )),
        ("agent_profile_create", Some("alias_taken")) => Some((
            "alias_taken",
            "a profile or a runtime already holds that alias; pick another. Nothing was written",
        )),
        (
            "agent_profile_show" | "agent_profile_create" | "agent_profile_update",
            Some("invalid_request"),
        ) => Some((
            "invalid_request",
            "the board refused the request: a value or field was not accepted (the board \
                 owns the field names and limits), or this workspace's board predates agent \
                 profile commands — if the values are right, update the board first. Nothing \
                 was written",
        )),
        // A write's 503 with no `state` is an unknown outcome (exit 1) before
        // it gets here, so only the read reaches this arm.
        ("agent_profile_show", Some("capability_unavailable")) => Some((
            "capability_unavailable",
            "the board could not reach its profile store; nothing was read. Try again later",
        )),
        // CAD-2396: workspace skills. A package refusal (`skill_refused`) is
        // answered with its reason by `skill_refusal`, before this table.
        (
            "workspace_skill_approve" | "workspace_skill_revoke" | "workspace_skill_delete",
            Some("not_permitted" | "unauthorized" | "owner_required"),
        ) => Some((
            "not_permitted",
            "approving, revoking or deleting a workspace skill is a live human workspace \
             owner's decision; this login is not one. Nothing was changed",
        )),
        (
            "workspace_skill_show"
            | "workspace_skill_approve"
            | "workspace_skill_revoke"
            | "workspace_skill_delete",
            Some("not_found"),
        ) => Some((
            "not_found",
            "this workspace has no such skill, or no such revision of it; nothing was read or \
             changed",
        )),
        ("workspace_skill_approve" | "workspace_skill_revoke", Some("digest_mismatch")) => Some((
            "digest_mismatch",
            "the digest is not the one this decision needs — read `workspace-skill show` again \
             and pass the digest it prints. Nothing was changed",
        )),
        ("workspace_skill_delete", Some("approved_skill")) => Some((
            "approved_skill",
            "that skill is approved, so agents may be reading it — revoke it first, then \
             delete. Nothing was changed",
        )),
        ("workspace_skill_draft", Some("skill_limit")) => Some((
            "skill_limit",
            "this workspace holds the most skills it can; the owner deletes an unused one to \
             make room, or draft a new revision of an existing skill. Nothing was written",
        )),
        ("workspace_skill_approve", Some("approved_limit")) => Some((
            "approved_limit",
            "this workspace already has the most approved skills an agent can list; revoke one \
             first. Nothing was changed",
        )),
        (
            "workspace_skill_list"
            | "workspace_skill_show"
            | "workspace_skill_check"
            | "workspace_skill_draft"
            | "workspace_skill_approve"
            | "workspace_skill_revoke"
            | "workspace_skill_delete",
            Some("invalid_request"),
        ) => Some((
            "invalid_request",
            "the board refused the request: a value was not accepted, or this workspace's \
             board predates workspace skills — if the values are right, update the board \
             first. Nothing was written",
        )),
        // CAD-1999: the hosted project registry's own typed refusals. A key
        // that already exists as a ticket-only project conflicts exactly like
        // a registered one; only the identical key+name+prefix is a reuse.
        ("project_new", Some("project_exists")) => Some((
            "project_exists",
            "that project key is already registered, or already exists as its \
             tickets' project with a different name or prefix — `issue project \
             ls` shows the stored record; pick another key, or repeat the same \
             key, name and prefix to reuse it. Nothing was written",
        )),
        ("project_new", Some("prefix_conflict")) => Some((
            "prefix_conflict",
            "that issue-id prefix already belongs to another project (registered, \
             or spelled by existing ticket ids) — pass a different --prefix; \
             nothing was written",
        )),
        ("project_new", Some("not_permitted")) => Some((
            "not_permitted",
            "remote `project new` requires a verified human workspace owner; an \
             agent, service or ordinary-member credential cannot register \
             workspace structure",
        )),
        ("project_new", Some("invalid_request")) => Some((
            "invalid_request",
            "the project was refused at the request boundary — the key must be \
             1-32 lowercase letters, digits or hyphens, --name 1-200 bytes, and \
             --prefix 1-16 letters/digits starting with a letter; nothing was written",
        )),
        // CAD-2260: the tenant board answers a wiki `read` with `404
        // not_found` for a missing path, and for a blob whose stored bytes are
        // gone. The code is what `wiki cp` reads as "the destination is new".
        ("read", Some("not_found")) => Some((
            "not_found",
            "this workspace's wiki has no readable page at that path for this login; nothing \
             was read",
        )),
        (
            "agent_enroll_list" | "agent_enroll_approve" | "agent_enroll_revoke",
            Some("approval_scope_required"),
        ) => Some((
            "approval_scope_required",
            "this login does not carry `audit.approve`; run `cadence login --audit-approve` once \
             and retry. Nothing was changed",
        )),
        (
            "agent_enroll_list" | "agent_enroll_approve" | "agent_enroll_revoke",
            Some("owner_required" | "not_permitted"),
        ) => Some((
            "owner_required",
            "listing, approving, or revoking CLI enrollments requires a live human workspace \
             owner; this login is not one. Nothing was changed",
        )),
        ("agent_enroll_start", Some("approver_login_cannot_enroll")) => Some((
            "approver_login_cannot_enroll",
            "a login carrying `audit.approve` cannot enroll as an agent profile; use a separate \
             `cadence login` without `--audit-approve`. Nothing was written",
        )),
        ("agent_enroll_approve", Some("self_approval_refused")) => Some((
            "self_approval_refused",
            "a login cannot approve its own CLI enrollment request; approve from a separate owner \
             login carrying `audit.approve`. Nothing was changed",
        )),
        ("agent_enroll_approve" | "agent_enroll_revoke", Some("not_found")) => Some((
            "not_found",
            "this workspace has no CLI enrollment request with that id; check `cadence agent \
             enroll list --org <name>`. Nothing was changed",
        )),
        ("agent_enroll_start" | "agent_enroll_status", Some("renewable_login_required")) => Some((
            "renewable_login_required",
            "CLI enrollment requires a renewable CLI login session; run `cadence login` again. \
             Nothing was changed",
        )),
        ("agent_enroll_approve", Some("not_pending")) => Some((
            "not_pending",
            "this CLI enrollment request is no longer pending (it was already decided or expired); \
             check `cadence agent enroll list --org <name>`. Nothing was changed",
        )),
        ("agent_enroll_approve", Some("authority_changed")) => Some((
            "authority_changed",
            "the requesting login or workspace membership changed before approval committed; ask \
             the agent session to run `cadence agent enroll start` again. Nothing was changed",
        )),
        ("agent_enroll_approve", Some("profile_unavailable")) => Some((
            "profile_unavailable",
            "that agent profile is missing or not active in this workspace; inspect `cadence agent \
             profile ls --org <name>` and retry with an active `ap_...` profile id. Nothing was \
             changed",
        )),
        ("agent_enroll_start", Some("login_revoked")) => Some((
            "login_revoked",
            "this CLI login session is no longer live; run `cadence login` again from a fresh \
             session. Nothing was written",
        )),
        (
            "agent_enroll_start"
            | "agent_enroll_status"
            | "agent_enroll_list"
            | "agent_enroll_approve"
            | "agent_enroll_revoke",
            Some("invalid_request"),
        ) => Some((
            "invalid_request",
            "the board refused the request: a value was not accepted, or this workspace predates \
             CLI enrollment commands. Nothing was changed",
        )),
        ("agent_enroll_status" | "agent_enroll_list", Some("capability_unavailable")) => Some((
            "capability_unavailable",
            "CLI enrollment is currently unavailable on this workspace (approval page missing or \
             feature disabled). Nothing was changed",
        )),
        (
            "app_autonomy_show" | "app_autonomy_set",
            Some("not_permitted" | "owner_required"),
        ) => Some((
            "not_permitted",
            "reading or changing app autonomy is a live human workspace owner's act; this login \
             is not one. Nothing was changed",
        )),
        (
            "app_autonomy_show" | "app_autonomy_set",
            Some("invalid_request" | "validation_failed"),
        ) => Some((
            "invalid_request",
            "the board refused the request: check the app name, flags, and revision, or verify \
             that this workspace supports app autonomy controls. Nothing was changed",
        )),
        (
            "app_autonomy_show" | "app_autonomy_set",
            Some("capability_unavailable"),
        ) => Some((
            "capability_unavailable",
            "app autonomy settings are currently unavailable on this workspace. Nothing was changed",
        )),
        (
            "app_pending_approve" | "app_pending_reject",
            Some("not_permitted" | "owner_required" | "approval_authority_changed"),
        ) => Some((
            "not_permitted",
            "approving or rejecting staged app actions requires a verified live human workspace \
             owner with `audit.approve` (`cadence login --audit-approve`). Nothing was changed",
        )),
        ("app_pending_approve", Some("consent_required")) => Some((
            "consent_required",
            "standing grant creation requires explicit consent (`--always` confirms standing \
             auto-approval for matching safe actions). Nothing was changed",
        )),
        ("app_pending_approve" | "app_grants_create", Some("grant_forbidden")) => Some((
            "grant_forbidden",
            "standing approval grants cannot be created for ledger-mutating accounting operations \
             (`journal.*`, `period.*`, `document.*`); approve the action once instead",
        )),
        ("app_pending_approve" | "app_pending_reject", Some("not_pending")) => Some((
            "not_pending",
            "this staged action is no longer pending (it was already approved, rejected, or \
             expired). Inspect `cadence app pending --org <workspace>`",
        )),
        (
            "app_grants_list" | "app_grants_create" | "app_grants_revoke",
            Some("not_permitted" | "owner_required"),
        ) => Some((
            "owner_required",
            "viewing or managing standing app grants requires a live human workspace owner; this \
             login cannot manage standing grants",
        )),
        (
            "app_pending_approve" | "app_pending_reject" | "app_grants_revoke",
            Some("not_found"),
        ) => Some((
            "not_found",
            "no matching staged action or standing grant id exists in this workspace. Nothing was \
             changed",
        )),
        (
            "app_pending_approve"
            | "app_pending_reject"
            | "app_grants_list"
            | "app_grants_create"
            | "app_grants_revoke",
            Some("rate_limited" | "too_many_requests"),
        ) => Some((
            "rate_limited",
            "too many requests were sent in a short window; wait briefly before retrying",
        )),
        (
            "app_pending_approve"
            | "app_pending_reject"
            | "app_grants_list"
            | "app_grants_create"
            | "app_grants_revoke",
            Some("payload_too_large" | "body_too_large"),
        ) => Some((
            "payload_too_large",
            "the request payload exceeded the workspace size limit; reduce payload size and retry",
        )),
        _ => None,
    };
    let (wire_code, text) = action?;
    let mut message = format!("{text} ({wire_code}, HTTP {status})");
    if let Some(hint) = refusal_remediation_suffix(status, body) {
        message.push_str(&hint);
    }
    Some(Error::invalid(wire_code, message))
}
