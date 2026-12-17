use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::client;
use crate::error::{Error, Result};
use crate::issue::model::Front;
use crate::issue::parse::AcceptanceItem;
use crate::issue::{write, Pm};

use super::context::redacted_fact;
use super::early_kickoff::{message_refs, message_row, row_mode, same_path, DispatchMode};
use super::kickoff::acceptance_warning;
use super::{body_has_intake_scope, lane_head, DispatchArgs, LIVE_MESSAGE_STATES};

pub(super) struct RecordCtx<'a> {
    pub(super) pm: &'a Pm,
    pub(super) id: &'a str,
    pub(super) args: &'a DispatchArgs,
    pub(super) actor: &'a str,
    pub(super) state_dir: &'a Path,
    pub(super) front: &'a Front,
    pub(super) started: &'a Value,
    pub(super) message: &'a str,
    pub(super) bootstrap_id: &'a str,
    pub(super) bootstrap_state: Option<String>,
    pub(super) fold: bool,
    pub(super) lessons: Vec<String>,
    pub(super) lessons_file: Option<PathBuf>,
    pub(super) lessons_error: Option<String>,
    pub(super) lessons_withheld: Vec<(String, String)>,
    pub(super) lessons_omitted: Vec<(String, String)>,
    pub(super) acceptance_warning: Option<String>,
    pub(super) cwd_override: Option<String>,
    pub(super) agent: &'a Value,
    pub(super) note: &'a Path,
    pub(super) dispatch_pm: Option<&'a str>,
    pub(super) sent_state: (&'static str, Value),
    pub(super) out: Value,
}

pub(super) fn record(ctx: RecordCtx<'_>) -> Result<Value> {
    let RecordCtx {
        pm,
        id,
        args,
        actor,
        state_dir,
        front,
        started,
        message,
        bootstrap_id,
        bootstrap_state,
        fold,
        lessons,
        lessons_file,
        lessons_error,
        lessons_withheld,
        lessons_omitted,
        acceptance_warning,
        cwd_override,
        agent,
        note,
        dispatch_pm,
        sent_state,
        out,
    } = ctx;
    let mut out = out;
    let dispatch_record = match dispatch_pm {
        // An in-daemon dispatch writes the record itself — its pm is
        // the master's alias, not whatever a round-trip connection
        // would derive — and it may replace any prior record (the
        // daemon's own dispatch is the operator-grade writer).
        Some(pm_alias) => {
            let record = json!({
                "issue": front.id,
                "pm": pm_alias,
                "pm_kind": "daemon",
                "worker": args.to,
                "worktree": started["worktree"],
                "branch": started["branch"],
                "message": message,
                "at": crate::issue::time::iso(crate::issue::time::now_epoch()),
            });
            crate::issue::areas::record_dispatch(state_dir, &front.id, record.clone(), true)
                .map(|_| record)
        }
        None => client::rpc(
            state_dir,
            "dispatch_record",
            json!({
                "issue": front.id,
                "message": message,
            }),
        ),
    };

    // The comment rides its own commit through the existing helper. A
    // second line records which lessons were injected.
    let mut comment_text = format!("Dispatched to {}: {}", args.to, note.display());
    if !lessons.is_empty() {
        comment_text.push_str(&format!("\nLessons injected: {}", lessons.join(", ")));
    }
    if !lessons_withheld.is_empty() {
        let items: Vec<String> = lessons_withheld
            .iter()
            .map(|(slug, reason)| format!("{slug} ({})", redacted_fact(reason)))
            .collect();
        comment_text.push_str(&format!("\nLessons withheld: {}", items.join("; ")));
    }
    if !lessons_omitted.is_empty() {
        let items: Vec<String> = lessons_omitted
            .iter()
            .map(|(slug, reason)| format!("{slug} ({})", redacted_fact(reason)))
            .collect();
        comment_text.push_str(&format!("\nLessons omitted: {}", items.join("; ")));
    }
    // A `--job` dispatch's override is already recorded by `issue
    // start`, which re-checks the assignee; the plain path records it
    // here, with the dispatch it allowed.
    if let Some(note) = cwd_override.as_ref().filter(|_| args.job_spec.is_none()) {
        comment_text.push_str(&format!("\n{note}"));
    }
    // CAD-159: the empty-acceptance warning is recorded once, on this
    // dispatch's own comment — a duplicate run returns before here.
    if let Some(warning) = &acceptance_warning {
        comment_text.push_str(&format!("\nAcceptance warning: {warning}"));
    }
    // CAD-467: the fold's outcome is recorded on the dispatch's own
    // comment — both ways. A cancelled row's history names this
    // kickoff; a refused cancel (the bootstrap was claimed first)
    // means this kickoff still carries the onboarding text while the
    // bootstrap turn runs too — at worst the worker reads it twice.
    match bootstrap_state.as_deref() {
        Some("folded") => comment_text.push_str(&format!(
            "\nBootstrap {bootstrap_id} folded into this kickoff — the queued \
             onboarding turn was cancelled; its instructions ride this message."
        )),
        Some(state) if fold => comment_text.push_str(&format!(
            "\nBootstrap {bootstrap_id} was meant to fold into this kickoff but \
             the cancel was refused (row is now {state}) — this kickoff carries \
             the onboarding text; the bootstrap turn delivers it again."
        )),
        _ => {}
    }
    // CAD-378: the advisory lease warnings, recorded with the dispatch
    // they were raised on — never a refusal.
    for line in crate::issue::areas::warning_lines(&started["leases"]) {
        comment_text.push_str(&format!("\nLease warning: {line}"));
    }
    let comment = write::add_comment(pm, id, &comment_text, None, Some("dispatch"), None, actor)?;

    // The worker's current probe verdict — pty only; the operator
    // learns whether delivery happens now or when the pane idles.
    let probe = if agent["endpoint_kind"].as_str() == Some("pty")
        && agent["dead"].as_bool() != Some(true)
    {
        client::rpc(state_dir, "agent_probe", json!({"alias": args.to})).ok()
    } else {
        None
    };

    out["dispatched"] = json!(true);
    out["dispatch_record"] = dispatch_record
        .as_ref()
        .map(|r| r.clone())
        .unwrap_or(Value::Null);
    out["dispatch_record_error"] = dispatch_record
        .as_ref()
        .err()
        .map(|e| json!(e.to_string()))
        .unwrap_or(Value::Null);
    out["message"] = json!(message);
    out[sent_state.0] = sent_state.1;
    out["lessons"] = json!(lessons);
    out["lessons_file"] = lessons_file
        .as_ref()
        .map(|p| json!(p))
        .unwrap_or(Value::Null);
    out["lessons_withheld"] = json!(lessons_withheld
        .iter()
        .map(|(slug, reason)| json!({"slug": slug, "reason": redacted_fact(reason)}))
        .collect::<Vec<_>>());
    out["lessons_omitted"] = json!(lessons_omitted
        .iter()
        .map(|(slug, reason)| json!({"slug": slug, "reason": redacted_fact(reason)}))
        .collect::<Vec<_>>());
    out["lessons_error"] = lessons_error
        .as_ref()
        // The common construction already redacts; this covers a pin written
        // before that boundary and any legacy variant. Redaction failure
        // yields the marker, never the raw value.
        .map(|e| json!(redacted_fact(e)))
        .unwrap_or(Value::Null);
    out["comment"] = comment["comment"].clone();
    // CAD-467: `folded` when the queued bootstrap was cancelled into
    // this kickoff; a live-but-unfolded bootstrap (`queued`/`running`)
    // means the kickoff delivers after it reports — surfaced so the PM
    // sees why this kickoff is not the lane's first turn.
    out["bootstrap"] = bootstrap_state.map(|s| json!(s)).unwrap_or(Value::Null);
    out["job"] = started["job"].clone();
    out["task"] = started["task"].clone();
    out["probe"] = probe.unwrap_or(Value::Null);
    out["cwd_override"] = cwd_override.map(Value::from).unwrap_or(Value::Null);
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn duplicate(
    pm: &Pm,
    id: &str,
    args: &DispatchArgs,
    actor: &str,
    state_dir: &Path,
    front: &Front,
    started: &Value,
    show_now: &Value,
    items: &[AcceptanceItem],
    next_body: Option<&str>,
    context_active: bool,
    next_contract_digest: Option<&str>,
    intake_suffix: Option<&str>,
    out: &mut Value,
) -> Result<bool> {
    let mode = if args.job_spec.is_some() {
        DispatchMode::Job
    } else {
        DispatchMode::Plain
    };
    let started_task = started["task"].as_str();
    let mut live: Option<Value> = None;
    let mut reported: Option<Value> = None;
    for (mid, owner) in message_refs(front, &args.to) {
        let Some(found) = message_row(state_dir, &owner, &args.to, show_now, &mid) else {
            continue;
        };
        // An arbitrary user-authored row is never a kickoff of either mode.
        let Some(found_mode) = row_mode(&found) else {
            continue;
        };
        let state = found["state"].as_str().unwrap_or_default();
        if LIVE_MESSAGE_STATES.contains(&state) {
            if found_mode != mode {
                // Another kind of kickoff already holds this lane; a second
                // one would run two tasks against it. Nothing more is queued.
                return Err(Error::rejected(format!(
                    "{}'s lane {} already has a live {} kickoff {} ({}) — wait for it \
                     to finish or reconcile it; no kickoff was queued",
                    front.id,
                    Path::new(started["worktree"].as_str().unwrap_or_default()).display(),
                    found_mode.label(),
                    found["id"].as_str().unwrap_or("?"),
                    state,
                )));
            }
            live = Some(found);
            break;
        }
        // The proof is the daemon-recorded row: this issue's kickoff,
        // delivered to THIS worker (the row's `alias` is the send's
        // target — a kickoff reported by another worker is their
        // history, not this dispatch's), on THIS lane's worktree, of THIS
        // dispatch's kind — and for a job, this exact native task, so a
        // sibling task can never suppress another.
        let reported_here = state == "completed"
            && found["alias"].as_str() == Some(args.to.as_str())
            && found["issue"].as_str() == Some(front.id.as_str())
            && match (found["worktree"].as_str(), started["worktree"].as_str()) {
                (Some(recorded), Some(lane)) => same_path(Path::new(recorded), Path::new(lane)),
                _ => false,
            }
            && found_mode == mode
            && (mode == DispatchMode::Plain || found["task_id"].as_str() == started_task);
        if reported_here {
            reported = Some(found);
        }
    }
    if let Some(msg) = live {
        out["dispatched"] = json!(false);
        out["duplicate"] = json!(true);
        out["duplicate_kind"] = json!("live");
        // CAD-300 (QA R4): a duplicate sends nothing, so its warning
        // must not say it dispatched.
        if items.is_empty() {
            out["acceptance"]["warning"] = json!(self::acceptance_warning(&front.id, false));
        }
        out["message"] = msg["id"].clone();
        out["message_state"] = msg["state"].clone();
        return Ok(true);
    }
    if let Some(msg) = reported {
        // An opted-in task's changed actionable contract/body is a revision,
        // not a duplicate. History is preserved: the old message and its ref stay,
        // and the new kickoff is added beside them. A live duplicate above
        // still suppresses, so an in-flight task is never silently retargeted,
        // and a non-opted project keeps the legacy reported-duplicate outcome
        // even when `--summary` changes the body.
        if let Some(next) = next_body {
            let same = msg["body"].as_str().is_some_and(|previous| {
                if let Some(scope) = intake_suffix {
                    if next_contract_digest.is_none() {
                        return body_has_intake_scope(previous, scope);
                    }
                    return previous.ends_with(next)
                        || previous
                            .split_once(next)
                            .is_some_and(|(_, tail)| tail.starts_with(" Lessons:"));
                }
                previous == next
                    || previous
                        .strip_prefix(next)
                        .is_some_and(|suffix| suffix.starts_with(" Lessons:"))
            });
            let same_contract = match next_contract_digest {
                Some(next) => {
                    let previous = client::rpc(
                        state_dir,
                        "agent_show",
                        json!({
                            "alias": args.to,
                            "limit": 0,
                            "context_message": msg["id"],
                        }),
                    )?;
                    previous["context_contract_digest"].as_str() == Some(next)
                }
                None => true,
            };
            if context_active && (!same || !same_contract) {
                out["revised"] = json!(true);
                out["previous_message"] = msg["id"].clone();
                let _ = write::add_comment(
                    pm,
                    id,
                    &format!(
                        "Revised dispatch to {}: kickoff {} already reported a \
                         different task revision; a new kickoff is dispatched and \
                         the earlier message/ref stay as history.",
                        args.to,
                        msg["id"].as_str().unwrap_or_default(),
                    ),
                    None,
                    Some("dispatch"),
                    None,
                    actor,
                );
                return Ok(false);
            }
        }
        // The kickoff's own report sha against the lane's head now —
        // equal is the cleanest late duplicate; either way the issue
        // was reported by this worker in this lane, so nothing
        // re-sends. Both sides are recorded so the PM can judge.
        let mid = msg["id"].as_str().unwrap_or_default();
        let reported_sha = msg["result"]["sha"].as_str();
        let via = msg["result"]["via"].as_str().unwrap_or("report");
        let lane_head = started["worktree"]
            .as_str()
            .and_then(|wt| lane_head(Path::new(wt)));
        let same_head = match (reported_sha, lane_head.as_deref()) {
            (Some(s), Some(h)) => Some(s == h),
            _ => None,
        };
        out["dispatched"] = json!(false);
        out["duplicate"] = json!(true);
        out["duplicate_kind"] = json!("reported");
        if items.is_empty() {
            out["acceptance"]["warning"] = json!(self::acceptance_warning(&front.id, false));
        }
        out["message"] = msg["id"].clone();
        out["message_state"] = msg["state"].clone();
        out["reported"] = json!({
            "sha": reported_sha,
            "via": via,
            "lane_head": lane_head,
            "same_head": same_head,
        });
        let _ = write::add_comment(
            pm,
            id,
            &format!(
                "Late duplicate dispatch suppressed: {} already reported \
                 kickoff {} (via {}, sha {}, lane head {}) — nothing re-sent.",
                args.to,
                mid,
                via,
                reported_sha.unwrap_or("none recorded"),
                lane_head.as_deref().unwrap_or("unreadable"),
            ),
            None,
            Some("dispatch"),
            None,
            actor,
        );
        return Ok(true);
    }
    Ok(false)
}
