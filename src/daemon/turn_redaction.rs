//! Withhold live turn credentials from responses outside the owning lane.

use super::*;

/// A token long enough to mask inside prose without corrupting other
/// text: every scheme a report accepts (`pty-<gen>-<nonce>`,
/// `claude-<gen>-<nonce>`) is far longer; a short schemeless token
/// (`fake-turn-1`, which `fake-turn-10` contains) is withheld only
/// where it is a whole value.
fn quotable(token: &str) -> bool {
    token.len() >= 16
}

/// Fields that usually name a record: a string under one of them that
/// EXACTLY equals a token's text is an id collision (a caller-chosen
/// message id may be anything) and is left alone. Any other string
/// there is prose and is masked like everywhere else.
const ID_FIELDS: &[&str] = &[
    "id",
    "message",
    "message_id",
    "dispatch_message",
    "request",
    "task",
    "task_id",
    "job",
    "alias",
];

/// Withhold `tokens` from `value` (CAD-375). Only token-bearing places
/// change: a `turn_id` — or CAD-886's `agent_wait` `turn` — field holding
/// one becomes `null`, and prose quoting a [`quotable`] token has it
/// masked — in any field, except an [`ID_FIELDS`] value that is exactly
/// the token (an id collision). A short schemeless token (a codex
/// `t-1`, a fake `fake-turn-1`) is withheld only as a `turn_id`/`turn`
/// value — elsewhere the same text is someone else's data.
pub(super) fn redact_tokens(value: &mut Value, tokens: &[&str]) {
    match value {
        Value::String(text) => {
            if tokens.iter().any(|t| quotable(t) && text.contains(t)) {
                let mut masked = text.clone();
                for token in tokens.iter().filter(|t| quotable(t)) {
                    masked = masked.replace(token, "[turn token withheld]");
                }
                *value = Value::String(masked);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| redact_tokens(v, tokens)),
        Value::Object(map) => {
            for (key, v) in map.iter_mut() {
                // An exact token text under a token-bearing key is the
                // credential — anything else there (an object, prose)
                // still recurses below.
                if (key == "turn_id" || key == "turn")
                    && v.as_str().is_some_and(|t| tokens.contains(&t))
                {
                    *v = Value::Null;
                } else if !(ID_FIELDS.contains(&key.as_str())
                    && v.as_str().is_some_and(|t| tokens.contains(&t)))
                {
                    // Under an id key only an EXACT token text is an id
                    // collision left alone; prose there (a Devin event's
                    // `message`) is masked like anywhere else.
                    redact_tokens(v, tokens);
                }
            }
        }
        _ => {}
    }
}

/// The fail-closed form of [`redact_tokens`] when the running turns
/// cannot be read: every `turn_id` — and every `turn` string — value is
/// withheld.
pub(super) fn withhold_all_turn_ids(mut value: Value) -> Value {
    fn walk(value: &mut Value) {
        match value {
            Value::Array(items) => items.iter_mut().for_each(walk),
            Value::Object(map) => {
                for (key, v) in map.iter_mut() {
                    // `turn` joins `turn_id`: CAD-886's `agent_wait`
                    // answers the live token under `turn`, and only an
                    // exact string there is the credential — objects
                    // (the master session's `turn` summary) still recurse.
                    if (key == "turn_id" || key == "turn") && v.is_string() {
                        *v = Value::Null;
                    } else {
                        walk(v);
                    }
                }
            }
            _ => {}
        }
    }
    walk(&mut value);
    value
}

impl Shared {
    /// CAD-375: a running turn's token is the one credential
    /// `message_report` checks, so no answer carries it to anyone but
    /// the agent that owns the turn — the connection whose `/proc`
    /// ancestry derives that agent ([`Self::slot_identity`]). The
    /// operator, the board and every other agent read `null` where a
    /// `turn_id` held it (and a redaction marker where prose quoted
    /// it), on every read path at once: `agent_show`/`agent_list`
    /// (`awaiting_report`, message rows), events, job and task views,
    /// threads, pane captures.
    ///
    /// EVERY running message's token is withheld, whatever its
    /// currency: a hot restart clears the generation while adopted
    /// turns keep running and then restores it, so a token that is not
    /// current now can be current again in a moment (review R1). The
    /// owner derivation reads panes and enrollments only; it can miss
    /// the owner (a pane whose facts are not published yet) and then
    /// withholds from the owner too — never the other way round. Fail
    /// closed: a caller whose identity cannot be derived owns nothing,
    /// and unreadable running turns withhold every `turn_id`.
    pub(super) fn withhold_turn_tokens(&self, answer: Value, peer_pid: u32) -> Value {
        let live = match self.store.running_turn_tokens() {
            Ok(rows) => rows,
            Err(_) => return withhold_all_turn_ids(answer),
        };
        if live.is_empty() {
            return answer;
        }
        let text = answer.to_string();
        let present: Vec<&(String, String)> = live
            .iter()
            .filter(|(_, token)| text.contains(token.as_str()))
            .collect();
        if present.is_empty() {
            return answer;
        }
        let owner = self
            .revalidate_enrollments()
            .and_then(|()| self.slot_identity(peer_pid))
            .ok()
            .flatten()
            .map(|who| who.lane().to_string())
            .filter(|lane| !lane.is_empty());
        let foreign: Vec<&str> = present
            .into_iter()
            .filter(|(alias, _)| owner.as_deref() != Some(alias.as_str()))
            .map(|(_, token)| token.as_str())
            .collect();
        if foreign.is_empty() {
            return answer;
        }
        let mut answer = answer;
        redact_tokens(&mut answer, &foreign);
        answer
    }
}
