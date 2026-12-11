//! Correlated receipts for hosted messages, acknowledgements, and channel posts.

use serde_json::{Map, Value};

use super::session::Credential;
use super::RemoteTarget;

/// Whether a ticket message write's 2xx names the write that was asked for.
/// The ticket id can come back in its stored case.
pub(super) fn ticket_receipt_correlates(
    verb: &str,
    receipt: &Value,
    arguments: &Map<String, Value>,
) -> bool {
    let sent = |key: &str| arguments.get(key).and_then(Value::as_str);
    let got = |key: &str| receipt.get(key).and_then(Value::as_str);
    let same_ticket = sent("id")
        .zip(got("id"))
        .is_some_and(|(sent, got)| sent.eq_ignore_ascii_case(got));
    same_ticket
        && if verb == "issue_message_send" {
            sent("message").is_some()
                && got("message") == sent("message")
                && got("to") == sent("to")
                && got("state") == Some("stored")
        } else {
            sent("role").is_some()
                && got("role") == sent("role")
                && receipt.get("read_through").is_some_and(Value::is_u64)
        }
}

/// CAD-1568 revision: a `message_send` 2xx is a usable receipt only when it
/// carries the complete correlated enqueue binding:
///
/// - `message` — the caller-chosen stable id echoed exactly (the
///   reconciliation key a lost reply is retried under);
/// - `state` — a known lifecycle state and `duplicate` — a real bool;
/// - `alias` — the requested recipient echoed (case-insensitive for
///   specialist profile names alongside canonical `master`);
/// - `workspace_id` — the immutable organization id for this destination
///   (the `org_id` pinned at login, never the registry slug);
/// - `sender_subject` — the authenticated human's canonical subject; when
///   the saved login recorded one it must be exactly that subject;
/// - `sender` — the retained `cli-<handle>` display attribution, nonempty;
/// - `conversation` — the persisted message_conversation Home thread id
///   the enqueue fixed, nonempty (returned again on duplicates/readback).
///
/// Anything less cannot establish that THIS send landed as THIS caller's
/// message in the target workspace — the outcome is unknown and is
/// reconciled by the stable id, never called a success or replayed.
pub(super) fn send_receipt_correlates(
    receipt: &Value,
    arguments: &Map<String, Value>,
    target: &RemoteTarget,
    cred: &Credential,
) -> bool {
    let exact = |key: &str| {
        arguments
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|expected| {
                !expected.is_empty() && receipt.get(key).and_then(Value::as_str) == Some(expected)
            })
    };
    let alias_matches = arguments
        .get("alias")
        .and_then(Value::as_str)
        .is_some_and(|expected| {
            !expected.is_empty()
                && receipt
                    .get("alias")
                    .and_then(Value::as_str)
                    .is_some_and(|got| !got.is_empty() && expected.eq_ignore_ascii_case(got))
        });
    let mode_matches = arguments
        .get("mode")
        .and_then(Value::as_str)
        .is_none_or(|expected| receipt.get("mode").and_then(Value::as_str) == Some(expected));
    exact("message")
        && alias_matches
        && mode_matches
        && matches!(
            receipt.get("state").and_then(Value::as_str),
            Some(
                "queued"
                    | "delivered"
                    | "answered"
                    | "submitting"
                    | "running"
                    | "completed"
                    | "failed"
                    | "cancelled"
                    | "unknown"
            )
        )
        && receipt.get("duplicate").and_then(Value::as_bool).is_some()
        && receipt.get("workspace_id").and_then(Value::as_str) == Some(target.org_id.as_str())
        && receipt
            .get("sender_subject")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty() && cred.subject_id.as_deref().is_none_or(|sub| sub == s))
        && receipt
            .get("sender")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
        && receipt
            .get("conversation")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
}

pub(super) fn ack_receipt_correlates(
    receipt: &Value,
    arguments: &Map<String, Value>,
    target: &RemoteTarget,
) -> bool {
    let alias_matches = arguments
        .get("alias")
        .and_then(Value::as_str)
        .is_some_and(|expected| {
            !expected.is_empty()
                && receipt
                    .get("alias")
                    .and_then(Value::as_str)
                    .is_some_and(|got| !got.is_empty() && expected.eq_ignore_ascii_case(got))
        });
    alias_matches
        && receipt.get("workspace_id").and_then(Value::as_str) == Some(target.org_id.as_str())
        && receipt.get("acked_count").and_then(Value::as_u64).is_some()
        && receipt
            .get("acked_seqs")
            .and_then(Value::as_array)
            .is_some_and(|seqs| {
                seqs.iter()
                    .all(|seq| seq.as_u64().is_some_and(|value| value > 0))
            })
}

/// Hosted `channel_post` returns either `{ post, created }` (human) or
/// `{ post, duplicate, agent_chain_count, agent_chain_limit }` (agent).
/// Requiring a post id + string body plus one explicit idempotency flag ensures
/// an empty or malformed 2xx cannot claim a post landed.
pub(super) fn channel_post_receipt_correlates(receipt: &Value) -> bool {
    let Some(post) = receipt.get("post").and_then(Value::as_object) else {
        return false;
    };
    let post_ok = post
        .get("id")
        .and_then(Value::as_str)
        .is_some_and(|id| !id.is_empty())
        && post.get("body").and_then(Value::as_str).is_some();
    let flag_ok = receipt.get("created").is_some_and(Value::is_boolean)
        || receipt.get("duplicate").is_some_and(Value::is_boolean);
    post_ok && flag_ok
}
