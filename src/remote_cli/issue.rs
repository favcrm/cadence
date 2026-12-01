//! Hosted issue, project, and timeline replies.

use serde_json::{Map, Value};

use super::trim_tenant_text;

/// The issue-write receipt, correlated by the issue it names. The two surfaces
/// answer two proven variants:
///
/// - native `write_reply` (`src/ui/cli_route.rs`): `{issue, card, warnings}`
///   for `issue_new`, `issue_comment` and `issue_set`;
/// - tenant `apps/api/src/tenant-board/cli.ts`: `{issue, card, warnings}` for
///   `issue_new` (L683) and `issue_set` (L748), but
///   `{comment, issue}` for `issue_comment` (L767-770) — no card, no warnings.
///
/// A reply whose `issue.id` is not the ticket this call wrote cannot prove the
/// write landed, whatever else it carries.
pub(super) fn issue_receipt_correlates(
    verb: &str,
    reply: &Value,
    arguments: &Map<String, Value>,
) -> bool {
    let issue_id = reply.pointer("/issue/id").and_then(Value::as_str);
    let card_id = reply.pointer("/card/id").and_then(Value::as_str);
    let object = |key: &str| reply.get(key).is_some_and(Value::is_object);
    let same = |sent: Option<&str>| {
        issue_id.zip(sent).is_some_and(|(got, want)| {
            !got.is_empty() && !want.is_empty() && got.eq_ignore_ascii_case(want)
        })
    };
    if !object("issue") || issue_id.is_none_or(str::is_empty) {
        return false;
    }
    match verb {
        // A keyed tenant create is correlated by its immutable request receipt:
        // the current issue's title and project may have changed since creation.
        "issue_new" if arguments.contains_key("request_id") => {
            object("card")
                && card_id == issue_id
                && arguments
                    .get("request_id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .zip(reply.get("request_id").and_then(Value::as_str))
                    .is_some_and(|(sent, got)| sent == got)
        }
        // Unkeyed creates have no receipt, so bind the allocated id to the
        // project and title. The tenant trims both; the native route preserves
        // the title.
        "issue_new" => {
            let project = arguments
                .get("project")
                .and_then(Value::as_str)
                .map(trim_tenant_text)
                .filter(|project| !project.is_empty());
            let sent_title = arguments.get("title").and_then(Value::as_str);
            let title = reply.pointer("/card/title").and_then(Value::as_str);
            object("card")
                && card_id == issue_id
                && reply
                    .pointer("/card/project")
                    .and_then(Value::as_str)
                    .zip(project)
                    .is_some_and(|(got, want)| got == want)
                && sent_title
                    .zip(title)
                    .is_some_and(|(sent, got)| got == sent || got == trim_tenant_text(sent))
        }
        // Either variant must name the ticket the comment was sent to.
        "issue_comment" => {
            (object("comment") || object("card"))
                && same(arguments.get("id").and_then(Value::as_str))
        }
        // An edit may legitimately be a no-op that keeps the revision, so only
        // the ticket identity is required — never `rev != if_rev`.
        "issue_set" => {
            object("card")
                && card_id == issue_id
                && same(
                    arguments
                        .get("ids")
                        .and_then(|ids| ids.get(0))
                        .and_then(Value::as_str),
                )
        }
        // A link write answers the card it changed, so the receipt must name
        // the ticket the link was sent for — a 200 naming another card, or one
        // naming none, cannot prove this link landed.
        "issue_link" | "issue_unlink" => {
            object("card")
                && card_id == issue_id
                && same(arguments.get("id").and_then(Value::as_str))
        }
        _ => false,
    }
}

/// Stable code for a board that predates `limit` on `issue_ls`.
pub const ISSUE_LS_LIMIT_UNSUPPORTED: &str = "issue_ls_limit_unsupported";

/// CAD-2240: a board that predates `project_timeline` answers `501
/// not_implemented`; an older control relay rejects the unknown verb name as
/// `400 invalid_request`/`unknown_verb`. Both are a release-order problem, not
/// an outage. A current board also answers 400 to a bad cursor, so a 400 only
/// counts when no `--before` was sent; the client validates the key, kinds
/// and `--since` range locally, the inputs a current board answers 400 to.
pub(super) fn timeline_board_too_old(
    verb: &str,
    status: u16,
    code: Option<&str>,
    arguments: &Map<String, Value>,
) -> Option<String> {
    if verb != "project_timeline" {
        return None;
    }
    let unknown_verb = status == 400
        && matches!(code, Some("invalid_request" | "unknown_verb"))
        && !arguments.contains_key("before");
    if status != 501 && !unknown_verb {
        return None;
    }
    Some(format!(
        "this board cannot serve the project timeline yet (HTTP {status}{}) — update the board \
         first, then use this client. Nothing was read",
        code.map_or(String::new(), |c| format!(", {c}"))
    ))
}

/// A hosted issue-id prefix as the registry stores it: 1-16 ASCII
/// letters/digits starting with a letter (the board normalizes case, so the
/// shape is what matters; the caller's own spelling is compared
/// case-insensitively).
fn valid_hosted_prefix(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 16
        && value.starts_with(|c: char| c.is_ascii_alphabetic())
        && value.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// CAD-1999: a `project_new` 2xx is usable only when it carries the
/// requested project back — a `project` object whose `key` and `name` are
/// exactly the ones sent, and whose `prefix` is a valid stored issue-id
/// prefix that matches the requested `--prefix` case-insensitively (when
/// one was sent). Anything less (a `null` or `{ok:true}` body, a foreign
/// project, a missing/invalid prefix or another project's prefix) cannot
/// establish that THIS create landed under the intended namespace, so the
/// outcome is unknown and is reconciled with `issue project ls`, never
/// called a failure and never replayed blindly.
pub(super) fn project_receipt_correlates(receipt: &Value, arguments: &Map<String, Value>) -> bool {
    let project = receipt.get("project").and_then(Value::as_object);
    let bound = |key: &str| {
        arguments
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|expected| {
                !expected.is_empty()
                    && project
                        .and_then(|fields| fields.get(key))
                        .and_then(Value::as_str)
                        == Some(expected)
            })
    };
    let prefix_ok = project
        .and_then(|fields| fields.get("prefix"))
        .and_then(Value::as_str)
        .is_some_and(|actual| {
            valid_hosted_prefix(actual)
                && arguments
                    .get("prefix")
                    .and_then(Value::as_str)
                    .is_none_or(|requested| actual.eq_ignore_ascii_case(requested))
        });
    project.is_some() && bound("key") && bound("name") && prefix_ok
}
