//! The Overview slice — `GET /api/overview` and `cadence overview`.
//!
//! One derived answer to "what is waiting on a human or the PM right
//! now, and with which command" plus "is what we merged actually
//! running". Nothing is stored: agents and approvals come from daemon
//! RPCs, review/blocked/project rows from the tracker, PR and CI state
//! from `gh` behind a 60 s cache in the state dir, deploy drift from
//! git walks bounded through `proc::run_bounded`. Every source degrades
//! — an unreachable daemon, a missing tracker, or a failing `gh`
//! narrows the screen instead of failing it.
//!
//! The sources run concurrently and every external probe is bounded
//! (CAD-249): daemon RPCs by [`PROBE_TIMEOUT`] under a pass budget, `gh`
//! by [`GH_TIMEOUT`] plus a caller wait past which the board serves the
//! cache. A probe that misses its bound becomes a `degraded` note.
//! Rows naming the same subject merge into one row carrying `causes`
//! (CAD-252).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::process::Command;
#[cfg(test)]
use std::sync::mpsc::{channel, Receiver};
#[cfg(test)]
use std::sync::Mutex;
use std::time::Duration;
#[cfg(test)]
use std::time::Instant;

use serde_json::{json, Value};

use crate::adapter::registry;
use crate::client;
use crate::inbox;
use crate::issue::line_times::LineTimes;
use crate::issue::{board, project};

#[path = "overview/assembly.rs"]
mod assembly;
#[path = "overview/commands.rs"]
mod commands;
#[path = "overview/github.rs"]
mod github;
#[path = "overview/github_cache.rs"]
mod github_cache;
#[path = "overview/main_ci.rs"]
mod main_ci;
#[path = "overview/monitoring.rs"]
pub mod monitoring;
#[path = "overview/needs_merge.rs"]
mod needs_merge;
#[path = "overview/sources.rs"]
mod sources;

pub use commands::{
    cmd_agent_answer, cmd_agent_attach, cmd_agent_respond, cmd_agent_resume, cmd_agent_show,
    cmd_agent_unfence, cmd_delivery_decline, cmd_delivery_merge, cmd_delivery_sync, cmd_inbox,
    cmd_issue_set_ready, cmd_issue_show, CMD_DELIVERY_SYNC, CMD_ISSUE_SYNC, CMD_RESTART_WHEN_IDLE,
    CMD_UPGRADE_LATEST_MAIN,
};
use github::{build_repo_match, compute_drift, gh_repo, git_text, GH_TIMEOUT};
#[cfg(test)]
use github_cache::github_bounded;
#[cfg(test)]
use github_cache::github_bounded_notify;
#[cfg(test)]
use github_cache::write_cache;
use github_cache::{cache_file, github, read_cache};
use main_ci::main_ci_view;
#[cfg(test)]
use main_ci::{classify_main_ci, main_ci_alerts, CiState, ShaCi};
pub use monitoring::monitoring;
#[doc(hidden)]
pub use monitoring::{monitoring_for_tasks, monitoring_unavailable};
use needs_merge::{merge_by_subject, sort_needs};
#[cfg(test)]
use sources::probe_agent;
pub use sources::{daemon_sources, DaemonSources, Reuse};
use sources::{AgentProbe, DaemonView};

/// Git identity baked in by build.rs — `unknown` when git or a repo
/// was absent at build time, which every consumer reads as "cannot
/// tell", never as zero.
pub use cadence_agent::build_info::{
    BUILD_COMMIT, BUILD_ID, BUILD_REMOTE, BUILD_ROOT, BUILD_TIME, BUILD_VERSION,
};
pub use cadence_agent::delivery::checks_green_pub;

/// `gh` results are cached this long in the state dir — the board and
/// the CLI share one cache, and GitHub is the only source allowed to
/// be a network call.
const GH_CACHE_SECS: i64 = 60;
const GH_CACHE_MAX_SECS: i64 = 3600;

/// Only the overview's display cache. Delivery observations have their
/// own bounded scheduler and must not inherit this setting (CAD-627).
fn gh_cache_secs(raw: Option<&str>) -> i64 {
    raw.and_then(|s| s.trim().parse::<i64>().ok())
        .filter(|n| (GH_CACHE_SECS..=GH_CACHE_MAX_SECS).contains(n))
        .unwrap_or(GH_CACHE_SECS)
}
/// Read bound on each daemon RPC the overview makes (CAD-249).
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// The per-agent probe pass starts no probe past this budget; agents
/// it never reached become one `degraded` note.
const PROBE_BUDGET: Duration = Duration::from_secs(4);
/// The board waits this long on a gh refresh before serving the last
/// cache; the refresh keeps running and lands for the next request.
const GH_BOARD_WAIT: Duration = Duration::from_millis(1500);

fn now_epoch() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

/// `YYYY-MM-DDTHH:MM:SSZ` → epoch — the shape `issue::time::iso`
/// writes and the shape `gh` returns for `updatedAt`.
fn parse_iso(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[19] != b'Z' {
        return None;
    }
    let num = |from: usize, to: usize| -> Option<i64> { s.get(from..to)?.parse().ok() };
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (h, mi, sec) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    // Days-from-civil (Howard Hinnant).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + h * 3600 + mi * 60 + sec)
}

/// `(#123)` at the end of a squash-merge subject → the PR number.
fn pr_number(subject: &str) -> Option<u64> {
    let tail = subject.trim_end();
    let inner = tail.strip_suffix(')')?.rsplit("(#").next()?;
    let n: u64 = inner.parse().ok()?;
    Some(n)
}

use cadence_agent::delivery::checks_green_pub as checks_green;

/// The `qa-verdict` commit status on the rollup — "SUCCESS", "FAILURE",
/// "PENDING", or `None` when nobody posted one.
fn verdict_state(rollup: &[Value]) -> Option<String> {
    for e in rollup {
        let name = e["context"].as_str().or(e["name"].as_str()).unwrap_or("");
        if name.eq_ignore_ascii_case("qa-verdict") {
            return e["state"]
                .as_str()
                .or(e["conclusion"].as_str())
                .map(str::to_string);
        }
    }
    None
}

/// A needs-me row before the subject merge and the urgency sort.
struct Item {
    rank: u8,
    age: i64,
    /// `(kind, id)` — rows naming the same agent, issue or PR merge
    /// into one ([`merge_by_subject`]).
    subject: (&'static str, String),
    /// Aliases the row belongs to — `--group` keeps a row when one of
    /// them is a group member.
    agents: Vec<String>,
    /// Who is responsible for acting on the row (CAD-253): an agent
    /// row's upstream PM, an issue or PR row's issue owner, a stale
    /// inbox's owner. `None` — nobody resolvable.
    owner: Option<String>,
    /// Set by [`classify_needs`]; a merged row takes its most urgent cause's.
    audience: Audience,
    /// Epoch seconds when the row's condition began — the unhandled
    /// clock (CAD-253). `None` when the kind has no reliable start: the
    /// row then escalates by owner only, never by age.
    since: Option<i64>,
    json: Value,
}

/// A team-class needs-me row unhandled this long is the operator's
/// (CAD-253, operator decision 2026-09-23).
pub(crate) const ESCALATE_AFTER_SECS: i64 = 60 * 60;

/// Who a needs-me row is for, most urgent first — the derived `Ord`
/// is the merge order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Audience {
    /// "Needs your decision".
    Operator,
    /// A live owner can act on it.
    Team,
    /// Waiting on something outside the fleet (a restart when idle).
    Dependency,
    /// Nothing to decide.
    Info,
}

impl Audience {
    fn as_str(self) -> &'static str {
        match self {
            Self::Operator => "operator",
            Self::Team => "team",
            Self::Dependency => "dependency",
            Self::Info => "info",
        }
    }

    /// The class a kind starts in. Only `team` rows escalate. An
    /// unknown kind is team work, so it can still escalate.
    fn of_kind(kind: &str) -> Self {
        match kind {
            // A fenced agent's exit is `agent unfence` / `message
            // reconcile`, which only the operator may run (CAD-374).
            // CAD-339 Needs-you: a question the master escalated and a
            // plan awaiting approval are the operator's to decide.
            // CAD-477: a checkup-escalated blocked report and a stopped
            // agent holding queued work take the same operator row.
            // CAD-484: an idle lane with no safe next step is the
            // operator's call too.
            "approval" | "fenced" | "question" | "plan" | "blocked" | "stopped"
            | "next_action"
            // CAD-139: a researched idea waiting on the operator, and a
            // near-duplicate the pipeline linked instead of researching.
            | "idea_plan" | "idea_duplicate"
            // CAD-615: the master wants to run a command.
            | "master_permission" => Self::Operator,
            // CAD-431: the merge decision, a review that did not
            // converge, one nobody can take, and auto-merge left on a
            // moved head are the operator's.
            "merge_decision"
            | "review_escalated"
            | "review_unstaffed"
            | "unattended_held"
            | "auto_merge_on"
            | "delivery_unreadable"
            // CAD-449: a merged ticket the merge could not mark done.
            | "merged_not_done"
            // CAD-506: a restart-reconciled send and a read-back
            // mismatch are the operator's to resolve (§5.4).
            | "effect_reconcile" | "effect_unverified" => Self::Operator,
            "drift" => Self::Dependency,
            // CAD-439: informs the operator; nothing for the team.
            "inbox_unread" | "tracker_behind" | "master_unconfined" | "master_login"
            // CAD-506: a draft ran without a press — information only.
            | "platform_draft" => Self::Info,
            // CAD-446: the board's own GitHub read is failing or is not
            // the operator's — merge decisions may lag; nothing to decide.
            "delivery_sync" => Self::Info,
            _ => Self::Team,
        }
    }
}

/// Owner liveness from the `agent_list` rows the overview already read.
struct Owners<'a> {
    reachable: bool,
    agents: HashMap<&'a str, &'a Value>,
}

impl<'a> Owners<'a> {
    fn new(reachable: bool, agents: &'a [Value]) -> Self {
        Self {
            reachable,
            agents: agents
                .iter()
                .filter_map(|a| a["alias"].as_str().map(|alias| (alias, a)))
                .collect(),
        }
    }

    /// Why `owner` cannot act on a row — `None` when a live owner can.
    fn cannot_act(&self, owner: Option<&str>) -> Option<String> {
        let Some(owner) = owner.filter(|o| !o.is_empty()) else {
            return Some("no owner".into());
        };
        if owner == inbox::OPERATOR {
            return Some("owner is the operator".into());
        }
        if !self.reachable {
            return Some(format!("owner {owner} unknown — daemon unreachable"));
        }
        let Some(a) = self.agents.get(owner) else {
            return Some(format!("owner {owner} is absent"));
        };
        if a["dead"].as_bool().unwrap_or(false) {
            return Some(format!("owner {owner} is dead"));
        }
        match a["state"].as_str() {
            Some("attention") => return Some(format!("owner {owner} is fenced")),
            Some("stopped") => return Some(format!("owner {owner} is stopped")),
            _ => {}
        }
        // A mailbox owner acts only through whoever drains it.
        if a["inbox_health"]["stale"].as_bool().unwrap_or(false) {
            return Some(format!("owner {owner} has no inbox consumer"));
        }
        None
    }
}

/// Resolve every row's `audience` + `audience_reason` (CAD-253). Kinds
/// already operator-class stay operator; a team row escalates to the
/// operator when its owner cannot act or its condition has stood
/// unhandled past `escalate_after` seconds — measured from `since`,
/// never from the subject's age; a row without `since` escalates by
/// owner only. Runs before [`merge_by_subject`] so each cause is judged
/// on its own owner and clock. The CLI and the board render this
/// field — neither maps kinds to audiences.
fn classify_needs(items: &mut [Item], owners: &Owners, now: i64, escalate_after: i64) {
    for it in items {
        let kind = it.json["kind"].as_str().unwrap_or_default();
        let unhandled = it.since.map(|s| (now - s).max(0));
        let (audience, reason) = match Audience::of_kind(kind) {
            Audience::Operator => (Audience::Operator, Some("operator decision".to_string())),
            Audience::Team => match owners.cannot_act(it.owner.as_deref()) {
                Some(why) => (Audience::Operator, Some(why)),
                None if unhandled.is_some_and(|u| u > escalate_after) => (
                    Audience::Operator,
                    Some(format!("unhandled {}m", unhandled.unwrap_or(0) / 60)),
                ),
                None => (
                    Audience::Team,
                    Some(format!(
                        "owner {} can act",
                        it.owner.as_deref().unwrap_or("")
                    )),
                ),
            },
            other => (other, None),
        };
        it.audience = audience;
        it.json["audience"] = json!(audience.as_str());
        it.json["audience_reason"] = json!(reason);
    }
}

fn item(
    rank: u8,
    kind: &str,
    title: &str,
    age: i64,
    project: &str,
    link: Option<&str>,
    command: &str,
) -> Item {
    let age = age.max(0);
    // Until `about` names it, a row is its own subject.
    let id = format!("{kind}:{title}");
    Item {
        rank,
        age,
        json: json!({
            "kind": kind, "cause": kind, "title": title, "age": age,
            "project": project, "link": link, "command": command,
            "subject": {"kind": "row", "id": id}, "since": null,
        }),
        subject: ("row", id),
        agents: Vec::new(),
        owner: None,
        audience: Audience::of_kind(kind),
        since: None,
    }
}

/// CAD-1219: display-only text caps (characters).
const SHORT_TITLE_MAX: usize = 50;
const WHY_MAX: usize = 140;

/// Invisible characters: Unicode format (Cf) plus default-ignorable code
/// points (combining grapheme joiner, Hangul fillers, variation selectors).
fn strip_invisible(raw: &str) -> String {
    use std::sync::OnceLock;
    static INVISIBLE: OnceLock<regex::Regex> = OnceLock::new();
    INVISIBLE
        .get_or_init(|| {
            regex::Regex::new(r"[\p{Cf}\p{Default_Ignorable_Code_Point}]")
                .expect("valid Unicode categories")
        })
        .replace_all(raw, "")
        .into_owned()
}

/// Lookalikes of the letters of "cadence" (c, a, d, e, n) folded to ASCII
/// before the `cadence` check, so a homoglyph spelling is refused too.
fn fold_lookalikes(lower: &str) -> String {
    lower
        .chars()
        .map(|c| match c {
            // NFKC turns Greek lunate sigma (U+03F2/U+03F9) into sigma (U+03C2/U+03C3).
            '\u{441}' | '\u{3F2}' | '\u{3C2}' | '\u{3C3}' | '\u{217D}' | '\u{1D04}' => 'c',
            '\u{430}' | '\u{251}' | '\u{3B1}' => 'a',
            '\u{501}' | '\u{217E}' => 'd',
            '\u{435}' => 'e',
            '\u{578}' => 'n',
            c => c,
        })
        .collect()
}

/// Make `raw` safe to show as a card's plain-words text: NFKC-folded
/// (so fullwidth lookalikes become their ASCII form), whitespace and
/// newlines collapsed, control and format characters dropped, clipped to
/// `max` characters on a char boundary. Anything that reads as a
/// command (a backtick, `$(`, `${`, the word `cadence` anywhere, also
/// spelled with lookalike letters) yields
/// `None`, so the field is omitted rather than shown. Never returns an
/// empty string.
fn display_text(raw: &str, max: usize) -> Option<String> {
    use unicode_normalization::UnicodeNormalization;
    let spaced: String = strip_invisible(raw)
        .nfkc()
        .filter_map(|c| match c {
            '\n' | '\r' | '\t' | '\u{2800}' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect();
    let joined = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
    // A markdown heading marker is not part of the words.
    let text = joined.trim_start_matches('#').trim_start().to_string();
    if text.is_empty()
        || text.contains('`')
        || text.contains("$(")
        || text.contains("${")
        || fold_lookalikes(&text.to_lowercase()).contains("cadence")
    {
        return None;
    }
    if text.chars().count() <= max {
        return Some(text);
    }
    let clipped: String = text.chars().take(max.saturating_sub(1)).collect();
    Some(format!("{}…", clipped.trim_end()))
}

/// [`display_text`] limited to the first sentence — for `why`.
fn display_sentence(raw: &str, max: usize) -> Option<String> {
    let text = display_text(raw, usize::MAX)?;
    let end = text
        .char_indices()
        .find(|&(i, c)| {
            matches!(c, '.' | '!' | '?')
                && text[i + c.len_utf8()..].starts_with(' ')
                && !{
                    let head = text[..i].to_lowercase();
                    head.ends_with("e.g") || head.ends_with("i.e")
                }
        })
        .map_or(text.len(), |(i, c)| i + c.len_utf8());
    display_text(&text[..end], max)
}

impl Item {
    /// CAD-1219: optional plain-words `short_title` and `why` for a To do
    /// card. Display text only — nothing reads them back. A field whose
    /// source is missing or fails [`display_text`] is left out.
    fn set_display(&mut self, short_title: Option<&str>, why: Option<&str>) {
        if let Some(t) = short_title.and_then(|t| display_text(t, SHORT_TITLE_MAX)) {
            self.json["short_title"] = json!(t);
        }
        // A reason that only repeats the title adds nothing.
        if let Some(w) = why
            .and_then(|w| display_sentence(w, WHY_MAX))
            .filter(|w| self.json["short_title"].as_str() != Some(w))
        {
            self.json["why"] = json!(w);
        }
    }

    fn with_display(mut self, short_title: Option<&str>, why: Option<&str>) -> Self {
        self.set_display(short_title, why);
        self
    }

    /// Name the row's subject: `agent`, `issue`, `pr`, `repo`,
    /// `deploy`, `tracker` or `report`.
    fn about(mut self, kind: &'static str, id: &str) -> Self {
        self.json["subject"] = json!({"kind": kind, "id": id});
        self.subject = (kind, id.to_string());
        self
    }

    fn for_agent(mut self, alias: &str) -> Self {
        if !alias.is_empty() && !self.agents.iter().any(|a| a == alias) {
            self.agents.push(alias.to_string());
        }
        self
    }

    /// Name who must act on the row (CAD-253 escalation reads it).
    fn owned_by(mut self, owner: Option<&str>) -> Self {
        self.owner = owner.filter(|o| !o.is_empty()).map(str::to_string);
        self
    }

    /// When the row's condition began (epoch secs), when known.
    fn since(mut self, since: Option<i64>) -> Self {
        self.set_since(since);
        self
    }

    fn set_since(&mut self, since: Option<i64>) {
        self.since = since;
        self.json["since"] = json!(since);
    }
}

/// CAD-431 Needs-you rows from the daemon's worker-loop record — the
/// only source; a report file cannot raise them. One "merge?" row per
/// PASS that the operator's process saw open and green at the reviewed
/// head, with owner, age, PR link, the verdict's summary and diff stats;
/// one row per review that did not converge or that nobody can take;
/// one per PR whose auto-merge must be turned off.
fn delivery_items(state_dir: &Path, now: i64) -> Vec<Item> {
    let mut out = Vec::new();
    let records = match crate::delivery::load(state_dir) {
        Ok(records) => records,
        Err(e) => {
            // Never a silent empty loop: the operator sees it is broken.
            out.push(
                item(
                    12,
                    "delivery_unreadable",
                    &format!("the review loop's record is unreadable — {e}"),
                    0,
                    "",
                    None,
                    "cadence delivery ls",
                )
                .about("tracker", "delivery.json"),
            );
            return out;
        }
    };
    // CAD-2215: shared Needs-you rows come only from records standing on
    // an exact native dispatch receipt. A legacy candidate is operator
    // recovery evidence (`cadence delivery ls`), never a shared row.
    for rec in crate::delivery::ordinary_in_order(&records)
        .into_iter()
        .cloned()
    {
        let id = rec.issue.as_str();
        let age = now - rec.since;
        let pr = rec.pr.as_deref();
        if rec.disable_auto {
            out.push(
                item(
                    18,
                    "auto_merge_on",
                    &format!("{id}: auto-merge is on for a head nobody approved — turn it off"),
                    age,
                    &rec.project,
                    pr,
                    &cmd_delivery_sync(id),
                )
                .about("issue", id)
                .for_agent(&rec.worker)
                .since(Some(rec.since)),
            );
        }
        if rec.state == crate::delivery::State::Merged {
            if let Some(why) = rec.ticket_done.as_ref().and_then(|d| d.open()) {
                out.push(
                    item(
                        20,
                        "merged_not_done",
                        &format!("{id}: merged, but not marked done — {why}"),
                        age,
                        &rec.project,
                        pr,
                        &format!("cadence issue set {id} status=done"),
                    )
                    .about("issue", id)
                    .for_agent(&rec.worker)
                    .owned_by(Some("operator"))
                    .since(Some(rec.since)),
                );
            }
        }
        let row = match rec.state {
            _ if rec.unattended_hold && !rec.state.terminal() => {
                let mut held = item(
                    17,
                    "unattended_held",
                    &format!(
                        "{id}: {}",
                        rec.note
                            .as_deref()
                            .unwrap_or("unattended work needs operator verification")
                    ),
                    age,
                    &rec.project,
                    pr,
                    "cadence delivery ls",
                )
                .about("issue", id)
                .for_agent(&rec.worker)
                .owned_by(Some("operator"))
                .since(Some(rec.since))
                .with_display(
                    Some("Unattended work needs your decision"),
                    rec.note.as_deref(),
                );
                if let Some(turn) = rec.unattended_turn.as_deref() {
                    held.json["unattended_turn"] = json!(turn);
                }
                Some(held)
            }
            crate::delivery::State::Passed if rec.merge_ready() => {
                let v = rec
                    .verdict
                    .clone()
                    .unwrap_or_else(|| crate::delivery::VerdictRec {
                        verdict: String::new(),
                        sha: String::new(),
                        reviewer: String::new(),
                        summary: String::new(),
                        report: String::new(),
                        at: rec.since,
                    });
                let o = rec.observed.clone().unwrap_or_default();
                let pr_ref = pr.and_then(crate::delivery::pr_ref);
                let number = pr_ref
                    .as_deref()
                    .map(|r| format!(" {r}"))
                    .unwrap_or_default();
                let mut row = item(
                    // A concrete, reviewed merge action outranks the
                    // generic rank-20 "no safe next step" alert.
                    19,
                    "merge_decision",
                    &format!(
                        "merge? {id}{number} by {} — PASS by {}: {} (+{} −{}, {} files)",
                        rec.worker, v.reviewer, v.summary, o.additions, o.deletions, o.files
                    ),
                    now - v.at,
                    &rec.project,
                    pr,
                    &cmd_delivery_merge(id),
                )
                .about("issue", id)
                .for_agent(&rec.worker)
                .owned_by(Some(&rec.worker))
                .since(Some(v.at));
                row.json["merge"] = json!({
                    "issue": id, "pr": pr, "pr_ref": pr_ref, "sha": v.sha, "owner": rec.worker,
                    "reviewer": v.reviewer, "verdict_summary": v.summary,
                    "report": v.report, "additions": o.additions,
                    "deletions": o.deletions, "files": o.files,
                    "decline": cmd_delivery_decline(id),
                });
                Some(row)
            }
            crate::delivery::State::Escalated => Some(
                item(
                    24,
                    "review_escalated",
                    &format!(
                        "{id}: {} REVISE verdicts — the review did not converge",
                        rec.revisions
                    ),
                    age,
                    &rec.project,
                    pr,
                    &cmd_issue_show(id),
                )
                .about("issue", id)
                .for_agent(&rec.worker)
                .since(Some(rec.since)),
            ),
            crate::delivery::State::Unstaffed => Some(
                item(
                    26,
                    "review_unstaffed",
                    &format!("{id}: no reviewer is staffed for its review"),
                    age,
                    &rec.project,
                    pr,
                    "cadence agent list",
                )
                .about("issue", id)
                .for_agent(&rec.worker)
                .since(Some(rec.since)),
            ),
            _ => None,
        };
        out.extend(row);
    }
    out
}

/// CAD-446: a board delivery-sync problem as one Needs-you `info` row
/// (`kind: delivery_sync`, subject `tracker:<subject>`), shaped like
/// every other row after classification and the subject merge. `title`
/// is the board's text — already one line, bounded and redacted;
/// `since` is when the problem began (epoch secs).
#[doc(hidden)]
pub fn delivery_sync_row(title: &str, subject: &str, since: i64, now: i64) -> Value {
    let mut rows = vec![item(
        120,
        "delivery_sync",
        title,
        now - since,
        "",
        None,
        CMD_DELIVERY_SYNC,
    )
    .about("tracker", subject)
    .since(Some(since))];
    classify_needs(
        &mut rows,
        &Owners::new(false, &[]),
        now,
        ESCALATE_AFTER_SECS,
    );
    merge_by_subject(rows)
        .into_iter()
        .next()
        .map(|i| i.json)
        .unwrap_or(Value::Null)
}

/// Row scope for `cadence overview --project/--group` (CAD-252).
#[derive(Clone, Debug, Default)]
pub struct Scope {
    /// Keep rows attributed to this tracker project key.
    pub project: Option<String>,
    /// Keep rows owned by this group root or one of its members
    /// (`params.upstream == root`), the way `cadence status --group`
    /// resolves a group.
    pub group: Option<String>,
}

/// How one overview build bounds its sources (CAD-249).
#[derive(Clone, Debug)]
pub struct Options {
    pub scope: Scope,
    /// Serve the gh block from the cache only — never fetch, never write.
    pub cache_only: bool,
    /// How long to wait on a gh refresh before serving the last cache.
    pub gh_wait: Duration,
    /// Display-cache age, clamped to 60..=3600 seconds. The default reads
    /// CADENCE_OVERVIEW_GH_CACHE_SECS from the board/CLI environment.
    pub gh_cache_secs: i64,
    /// Read bound on each daemon RPC.
    pub probe_timeout: Duration,
    /// The per-agent probe pass starts no probe past this budget.
    pub probe_budget: Duration,
}

impl Options {
    /// One-shot callers (`cadence overview`, `session`): the process
    /// exits after one build, so a background gh refresh would never
    /// land — wait it out (each gh call is bounded by [`GH_TIMEOUT`]).
    pub fn cli() -> Self {
        Self {
            scope: Scope::default(),
            cache_only: false,
            gh_wait: GH_TIMEOUT * 2 + Duration::from_secs(1),
            gh_cache_secs: gh_cache_secs(
                std::env::var("CADENCE_OVERVIEW_GH_CACHE_SECS")
                    .ok()
                    .as_deref(),
            ),
            probe_timeout: PROBE_TIMEOUT,
            probe_budget: PROBE_BUDGET,
        }
    }

    /// The long-lived board server: past [`GH_BOARD_WAIT`] the last
    /// cache is served (`github.state: stale`, with `as_of`) while the
    /// refresh finishes in the background for the next request.
    pub fn board() -> Self {
        Self {
            gh_wait: GH_BOARD_WAIT,
            ..Self::cli()
        }
    }
}

// ---------- default-branch CI (CAD-267) ----------

/// The whole screen. `pm_dir` names the tracker dir (it may not exist
/// — that just empties the tracker sections); `state_dir` names the
/// runtime dir (daemon socket + the gh cache).
pub fn overview(state_dir: &Path, pm_dir: &Path) -> Value {
    unscoped(overview_with(state_dir, pm_dir, &Options::cli()))
}

/// The overview with the gh block served from the cache only — a dry
/// run must write nothing, cache included, so it never fetches.
#[cfg(all(debug_assertions, feature = "test-seam"))]
#[doc(hidden)]
pub fn overview_cached(state_dir: &Path, pm_dir: &Path) -> Value {
    let opts = Options {
        cache_only: true,
        ..Options::cli()
    };
    unscoped(overview_with(state_dir, pm_dir, &opts))
}
#[cfg(not(all(debug_assertions, feature = "test-seam")))]
pub(crate) fn overview_cached(state_dir: &Path, pm_dir: &Path) -> Value {
    let opts = Options {
        cache_only: true,
        ..Options::cli()
    };
    unscoped(overview_with(state_dir, pm_dir, &opts))
}

/// `GET /api/overview` — bounded gh wait, background refresh.
pub fn overview_board(state_dir: &Path, pm_dir: &Path) -> Value {
    unscoped(overview_with(state_dir, pm_dir, &Options::board()))
}

/// Only a scope can fail a build, and these callers pass none.
fn unscoped(view: Result<Value, String>) -> Value {
    view.unwrap_or_else(|e| json!({"error": e}))
}

/// A `degraded` note: one source answered late or not at all, and the
/// screen narrowed instead of failing.
fn degraded(source: &str, subject: &str, detail: impl Into<String>) -> Value {
    json!({"source": source, "subject": subject, "detail": detail.into()})
}

/// Wall time the tracker line times may take to load per build (a cold
/// cache or a moved HEAD walks git); past it rows get no clock
/// (owner-only escalation) and one `degraded` note.
const STATUS_CLOCK_BUDGET: Duration = Duration::from_secs(3);

/// When each issue entered its current effective status (CAD-253). A
/// `file` status is the tracker's last `status:` change, read from the
/// cached [`LineTimes`] (CAD-403 — no git walk per issue); a `notes`
/// status is the deriving note's time; a `rollup` or `job` status has
/// no single change to point at, so no clock.
struct StatusClock<'a> {
    /// `None` when the line times could not be loaded in time.
    times: Option<&'a LineTimes>,
    /// Issues asked for whose `file` status has no clock because the
    /// line times are missing, each counted once.
    skipped: std::collections::HashSet<String>,
}

impl<'a> StatusClock<'a> {
    fn new(times: Option<&'a LineTimes>) -> Self {
        Self {
            times,
            skipped: Default::default(),
        }
    }

    fn since(&mut self, v: &board::View) -> Option<i64> {
        let id = &v.issue.front.id;
        match v.status_source {
            "file" => match self.times {
                Some(t) => t.status_at(&v.issue.project, id),
                None => {
                    self.skipped.insert(id.clone());
                    None
                }
            },
            "notes" => v.chain.last().and_then(|n| parse_iso(&n.at)),
            _ => None,
        }
    }
}

/// The tracker project an agent works in: the longest declared repo
/// path its cwd sits under (worktrees under `.cadence/wt/` included).
/// "" — a global row — when nothing matches, and also when the deepest
/// match is a tie: a checkout several projects register (CAD-2001)
/// attributes the agent to none of them rather than to the last
/// equal-depth claimant, which would relabel its rows for the wrong
/// project and soften a real failure under `--project`.
fn agent_project(a: &Value, repos: &[(PathBuf, String)]) -> String {
    let Some(cwd) = a["cwd"].as_str().filter(|c| !c.is_empty()) else {
        return String::new();
    };
    let cwd = PathBuf::from(cwd);
    let cwd = cwd.canonicalize().unwrap_or(cwd);
    // One entry per project: several rows may name the same checkout.
    let mut hits: Vec<(&str, usize)> = Vec::new();
    for (path, key) in repos {
        if !cwd.starts_with(path) {
            continue;
        }
        let depth = path.components().count();
        match hits.iter_mut().find(|entry| entry.0 == key.as_str()) {
            Some(entry) => entry.1 = entry.1.max(depth),
            None => hits.push((key.as_str(), depth)),
        }
    }
    let deepest = hits.iter().map(|(_, depth)| *depth).max().unwrap_or(0);
    let mut at_depth = hits
        .iter()
        .filter(|(_, depth)| *depth == deepest)
        .map(|(key, _)| *key);
    match (at_depth.next(), at_depth.next()) {
        (Some(only), None) => only.to_string(),
        _ => String::new(),
    }
}

/// The needs-me rows one agent contributes: its `agent_list` row (state,
/// stall view, mailbox backlog and health) plus its probe.
/// CAD-439 (operator decision): a confined master whose own provider
/// config dir (`master/claude`, `master/pi`) holds no login cannot
/// authenticate — one info row naming the command that gives it its
/// own, until the login exists.
fn master_login_item(a: &Value, state_dir: &Path, project: &str, now: i64) -> Option<Item> {
    let alias = a["alias"].as_str().unwrap_or_default();
    let provider = a["provider"].as_str().unwrap_or("claude");
    let confined =
        crate::master::is_confined(Some(&a["params"]), crate::confine::available().is_ok());
    if !crate::master::is_master(alias)
        || !confined
        || a["state"].as_str() == Some("stopped")
        || crate::master::has_login_for(provider, state_dir)
    {
        return None;
    }
    let command = crate::master::login_command_for(provider, state_dir);
    let age = now - a["updated"].as_f64().unwrap_or(now as f64) as i64;
    Some(
        item(
            90,
            "master_login",
            &format!("master has no {provider} login — give it its own: {command}"),
            age,
            project,
            None,
            &command,
        )
        .about("agent", alias)
        .for_agent(alias)
        .owned_by(None),
    )
}

fn agent_items(a: &Value, probe: &AgentProbe, project: &str, now: i64) -> Vec<Item> {
    let alias = a["alias"].as_str().unwrap_or_default();
    let age = now - a["updated"].as_f64().unwrap_or(now as f64) as i64;
    // The agent's PM acts on its rows (CAD-253); a root agent has none.
    let pm = a["params"]["upstream"].as_str();
    let row = |rank: u8, kind: &str, title: &str, age: i64, command: &str| {
        item(rank, kind, title, age, project, None, command)
            .about("agent", alias)
            .for_agent(alias)
            .owned_by(pm)
    };
    let mut items = Vec::new();
    // CAD-439 (operator decision): a master started `--unconfined` on a
    // host without Landlock shows for as long as it is registered and
    // not stopped.
    if crate::master::is_master(alias)
        && crate::master::unconfined(Some(&a["params"]))
        && a["state"].as_str() != Some("stopped")
    {
        items.push(
            row(
                90,
                "master_unconfined",
                "master runs unconfined — no filesystem sandbox on this host; it can read and \
                 write your files",
                age,
                &cmd_agent_show(alias),
            )
            .owned_by(None),
        );
    }
    // Condition clocks (CAD-253): a daemon-measured age is a start
    // time; `updated` is not — any params/model write moves it.
    let secs_ago = |key: &str| a[key].as_f64().map(|s| now - s as i64);
    let queued = a["inbox"]["queued"]
        .as_i64()
        .or_else(|| probe.show.as_ref().and_then(|s| s["queued"].as_i64()))
        .unwrap_or(0);
    // CAD-413: an auto-resume for queued work failed — the agent is
    // down with a message waiting. The more specific row: it replaces
    // the generic `fenced` row a failed open would otherwise raise.
    let resume_failed = &a["auto_resume_failed"];
    if resume_failed.is_object() {
        let at = resume_failed["at"].as_f64().map(|at| at as i64);
        items.push(
            row(
                30,
                "auto_resume_failed",
                &format!(
                    "agent {alias} auto-resume failed — message {} waiting: {}",
                    resume_failed["message"].as_str().unwrap_or("?"),
                    resume_failed["reason"].as_str().unwrap_or("unknown error"),
                ),
                at.map_or(age, |at| now - at),
                &cmd_agent_resume(alias),
            )
            .since(at),
        );
    } else if a["state"].as_str() == Some("attention") {
        items.push(
            row(
                30,
                "fenced",
                &format!("agent {alias} fenced — reconcile then resume"),
                age,
                &cmd_agent_unfence(alias),
            )
            // Operator only (CAD-374): the PM escalates, it cannot act.
            .owned_by(None)
            .since(fenced_since(a, probe)),
        );
    }
    // CAD-477: a stopped agent still holding queued work is a lane
    // nobody drives. The idle timer's own stop is auto-resume's to
    // restart (CAD-413) — every other stop is the operator's.
    if a["state"].as_str() == Some("stopped")
        && !a["auto_stopped"].is_object()
        && !resume_failed.is_object()
        && queued > 0
    {
        items.push(
            row(
                30,
                "stopped",
                &format!("agent {alias} stopped with {queued} queued — resume it"),
                age,
                &cmd_agent_resume(alias),
            )
            .owned_by(None),
        );
    }
    if a["stalled"].as_bool().unwrap_or(false) {
        items.push(
            row(
                40,
                "stalled",
                &format!("agent {alias} turn silent"),
                a["silent_secs"].as_f64().unwrap_or(age as f64) as i64,
                &cmd_agent_show(alias),
            )
            .since(secs_ago("silent_secs")),
        );
    }
    // CAD-520: the delivery watchdog — a queued head has outlived
    // `delivery_watch_secs` while the pane probes ready. Something is
    // wedged between the queue and the pane; the row names the agent,
    // the wedged message, and the probe's verdict.
    if let Some(ds) = a["delivery_stalled"].as_object() {
        let msg = ds["message"].as_str().unwrap_or("?");
        let verdict = ds["verdict"].as_str().unwrap_or("idle");
        items.push(row(
            30,
            "delivery_stalled",
            &format!(
                "agent {alias} message {msg} queued past the watchdog bound while \
                     the pane probes '{verdict}' — delivery stalled"
            ),
            age,
            &cmd_agent_show(alias),
        ));
    }
    // A sampled approval menu ranks with brokered approvals — the pane
    // is waiting on a human either way.
    if let Some(line) = a["pane_menu"].as_str() {
        items.push(row(
            20,
            "approval_menu",
            &format!("agent {alias} approval menu: {line}"),
            age,
            &cmd_agent_answer(alias),
        ));
    }
    // CAD-250: an unreported turn holds the actor's queue — a row only
    // once real work waits behind it, so a healthy turn in progress is
    // never needs-me noise. Past the bound the turn goes `unknown` and
    // the `fenced` row takes over.
    let awaiting = &a["awaiting_report"];
    let behind = awaiting["queued_behind"].as_i64().unwrap_or(0);
    if awaiting.is_object() && behind > 0 {
        let waited = awaiting["since_secs"].as_u64().unwrap_or(0);
        let bound = match awaiting["remaining_secs"].as_u64() {
            Some(left) => format!("unknown in {}", inbox::fmt_age(left)),
            None => "no report bound set".to_string(),
        };
        items.push(
            row(
                40,
                "awaiting_report",
                &format!(
                    "agent {alias} awaiting report for {} — {behind} queued behind it; {bound}",
                    inbox::fmt_age(waited)
                ),
                waited as i64,
                &cmd_agent_show(alias),
            )
            .since(Some(now - waited as i64)),
        );
    }
    if a["silent_ended"].as_bool().unwrap_or(false) {
        // CAD-468: the daemon fires one report-reminder nudge at the
        // silent-end edge — say so on the row when a `sys-nudge-` row
        // carrying the report command exists for this agent, so the
        // operator knows the worker was already prompted in band.
        let reminded = probe.show.as_ref().is_some_and(|s| {
            s["messages"].as_array().is_some_and(|ms| {
                ms.iter().any(|m| {
                    m["source"].as_str() == Some("nudge")
                        && m["id"]
                            .as_str()
                            .is_some_and(|id| id.starts_with("sys-nudge-"))
                        && m["body"]
                            .as_str()
                            .is_some_and(|b| b.contains("message result"))
                })
            })
        });
        let text = if reminded {
            format!(
                "agent {alias} turn ended at an idle pane — never reported; report reminder sent"
            )
        } else {
            format!("agent {alias} turn ended at an idle pane — never reported")
        };
        items.push(
            row(
                40,
                "silent_end",
                &text,
                a["ended_secs"].as_f64().unwrap_or(age as f64) as i64,
                &cmd_agent_attach(alias),
            )
            .since(secs_ago("ended_secs")),
        );
    }
    if a["provider"].as_str() == Some(registry::INBOX) && queued > 0 {
        items.push(row(
            100,
            "inbox_unread",
            &format!("{queued} unread for {alias}"),
            age,
            &cmd_inbox(alias),
        ));
    }
    // CAD-251: a mailbox past its unread threshold with no recent
    // `inbox_read`, attributed to its owner (group root, else operator).
    let health = &a["inbox_health"];
    if health["stale"].as_bool().unwrap_or(false) {
        let owner = health["owner"].as_str().unwrap_or(inbox::OPERATOR);
        let oldest = health["oldest_unread_age_secs"].as_i64().unwrap_or(0);
        let mut stale = row(
            95,
            "inbox_stale",
            &format!(
                "inbox {alias} has no consumer — {} unread, oldest {}, owner {owner}",
                health["unread"].as_u64().unwrap_or(0),
                inbox::fmt_age(oldest.max(0) as u64),
            ),
            oldest,
            &cmd_inbox(alias),
        )
        .for_agent(owner)
        .owned_by(Some(owner))
        .since(
            health["oldest_unread_age_secs"]
                .as_i64()
                .map(|secs| now - secs),
        );
        stale.json["owner"] = json!(owner);
        items.push(stale);
    }
    for req in &probe.requests {
        let handle = req["request"].as_str().unwrap_or_default();
        let method = req["method"].as_str().unwrap_or("request");
        let what = if method == "item/tool/requestUserInput" {
            "input request"
        } else {
            "approval"
        };
        items.push(row(
            20,
            "approval",
            &format!("{method} {what} for {alias}"),
            age,
            &cmd_agent_respond(alias, handle, method),
        ));
    }
    items
}

/// CAD-213: quota-blocked, retrying, and still-queued intake relay work.
/// The poller does not wake a provider to discover this; the row is the
/// PM's attention surface until a later sync can dispatch.
fn relay_attention_items(state_dir: &Path, now: i64) -> Vec<Item> {
    crate::issue::relay::attention(state_dir, now)
        .into_iter()
        .map(|row| {
            let since = (row.age_secs > 0).then_some(now.saturating_sub(row.age_secs));
            let mut item = item(
                86,
                "intake_relay",
                &row.title,
                row.age_secs,
                &row.project,
                None,
                &row.command,
            )
            .about("report", &row.subject_id)
            .since(since);
            if let Some(owner) = row.owner.as_deref() {
                item = item.for_agent(owner).owned_by(Some(owner));
            }
            item
        })
        .collect()
}

/// CAD-506 §5.4: Needs-you rows from the durable pending-effect table
/// and the information-only draft rows (Q3). One `platform_effects`
/// read — an operator-proven board sees all rows; a board run inside
/// a pane gets a caller-rule refusal, which degrades to no rows rather
/// than a board error.
fn platform_effect_items(state_dir: &Path, now: i64, timeout: Duration) -> Vec<Item> {
    let Ok(view) = client::rpc_timeout(state_dir, "platform_effects", json!({}), timeout) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in view["needs_you"].as_array().cloned().unwrap_or_default() {
        let (kind, what) = match e["state"].as_str().unwrap_or_default() {
            "reconcile" => (
                "effect_reconcile",
                "accepted send lacks a proven outcome — inspect the platform, then close",
            ),
            _ => (
                "effect_unverified",
                "send's read-back does not match the approved input",
            ),
        };
        let id = e["effect_id"].as_str().unwrap_or_default();
        let agent = e["agent"].as_str().unwrap_or_default();
        out.push(
            item(
                18,
                kind,
                &format!(
                    "{}: {}",
                    e["tool"].as_str().unwrap_or("platform send"),
                    what
                ),
                0,
                "",
                None,
                &format!("cadence platform effect-close --effect-id {id}"),
            )
            .about("effect", id)
            .for_agent(agent)
            .owned_by(Some("operator")),
        );
    }
    for d in view["drafts"].as_array().cloned().unwrap_or_default() {
        let agent = d["agent"].as_str().unwrap_or_default();
        let label = d["label"].as_str().unwrap_or("draft");
        let summary = d["input_summary"].as_str().unwrap_or_default();
        let id = d["artifact"].as_str().unwrap_or_default().to_string();
        let ran = (d["ran_at"].as_f64().unwrap_or(now as f64)) as i64;
        out.push(
            item(
                96,
                "platform_draft",
                &format!("{agent} ran {label}: {summary}"),
                (now - ran).max(0),
                "",
                None,
                "cadence platform effects",
            )
            .about("draft", &id)
            .for_agent(agent)
            .since(Some(ran)),
        );
    }
    out
}

/// `(earliest start, latest finish)` over a PR head's rollup, epoch
/// secs: a CheckRun contributes `startedAt` and `completedAt`, a status
/// context its `startedAt` (when it was posted).
fn rollup_span(rollup: &[Value]) -> (Option<i64>, Option<i64>) {
    // gh reports a not-yet-started check as `0001-01-01T00:00:00Z`.
    let at = |c: &Value, key: &str| c[key].as_str().and_then(parse_iso).filter(|t| *t > 0);
    let starts = rollup.iter().filter_map(|c| at(c, "startedAt"));
    let ends = rollup
        .iter()
        .filter_map(|c| at(c, "completedAt").or_else(|| at(c, "startedAt")));
    (starts.min(), ends.max())
}

/// A fence began when its turn went `unknown`: the earliest `completed`
/// among the agent's unknown messages (the probe's `agent_show`). A
/// fence with no such message (a provider disconnect while idle, a
/// restart mismatch) falls back to the row's `updated`: every write
/// that enters `attention` stamps it and no unstamped write does, so an
/// agent still in `attention` has held it at least since `updated` — a
/// later params or model write only shortens the clock, never inflates it.
fn fenced_since(a: &Value, probe: &AgentProbe) -> Option<i64> {
    let unknown = probe
        .show
        .as_ref()
        .and_then(|show| show["messages"].as_array())
        .and_then(|ms| {
            ms.iter()
                .filter(|m| m["state"].as_str() == Some("unknown"))
                .filter_map(|m| m["completed"].as_f64())
                .map(|t| t as i64)
                .min()
        });
    unknown.or_else(|| a["updated"].as_f64().map(|t| t as i64))
}

/// Scope the merged rows: `--project` keeps rows attributed to the key,
/// `--group` keeps rows owned by the root or a member.
fn scope_rows(items: Vec<Item>, project: Option<&str>, members: Option<&[String]>) -> Vec<Item> {
    items
        .into_iter()
        .filter(|i| project.is_none_or(|p| i.json["project"].as_str() == Some(p)))
        .filter(|i| members.is_none_or(|m| i.agents.iter().any(|a| m.contains(a))))
        .collect()
}

/// A group's aliases — the root plus every agent whose upstream names
/// it (one level, like `cadence status --group`). An alias no agent
/// carries is an error, not an empty screen.
fn group_members(view: &DaemonView, root: &str) -> Result<Vec<String>, String> {
    if !view.reachable {
        return Err(format!("cannot resolve group '{root}': daemon unreachable"));
    }
    if !view
        .agents
        .iter()
        .any(|a| a["alias"].as_str() == Some(root))
    {
        return Err(format!(
            "unknown group '{root}' — no registered agent has that alias (see `cadence agent list`)"
        ));
    }
    Ok(view
        .agents
        .iter()
        .filter(|a| {
            a["alias"].as_str() == Some(root) || a["params"]["upstream"].as_str() == Some(root)
        })
        .filter_map(|a| a["alias"].as_str().map(str::to_string))
        .collect())
}

/// Build the screen under `opts`. The daemon probes, the gh refresh and
/// the tracker read run concurrently — each bounded — so the view costs
/// its slowest source, not their sum. Fails only on a scope naming an
/// unknown project key or group.
pub fn overview_with(state_dir: &Path, pm_dir: &Path, opts: &Options) -> Result<Value, String> {
    overview_from(state_dir, pm_dir, opts, None)
}

/// The board read model's build (CAD-325): the tracker, daemon and clock
/// inputs come from `reuse`; only `gh` (from its cache, waiting at most
/// `gh_wait`) and the local git reads run here.
pub fn overview_board_from(
    state_dir: &Path,
    pm_dir: &Path,
    reuse: Reuse<'_>,
    gh_wait: Duration,
) -> Value {
    let opts = Options {
        gh_wait,
        ..Options::board()
    };
    unscoped(overview_from(state_dir, pm_dir, &opts, Some(reuse)))
}

fn overview_from(
    state_dir: &Path,
    pm_dir: &Path,
    opts: &Options,
    reuse: Option<Reuse<'_>>,
) -> Result<Value, String> {
    let snapshot = sources::collect(state_dir, pm_dir, opts, reuse)?;
    assembly::assemble(state_dir, opts, snapshot)
}

// ---------- shared with `cadence session` ----------

/// `session`'s reconcile/handoff share the gh fetch (and its cache)
/// rather than re-running `gh pr list` — same slug set, same data.
pub(crate) fn github_repos(state_dir: &Path, slugs: &[String]) -> (HashMap<String, Value>, Value) {
    github(state_dir, slugs)
}

/// The cache body only — never fetches, never writes. `session end
/// --dry-run` must write nothing at all, cache included, so it reads
/// what a previous real fetch left and reports `unavailable` when the
/// cache is empty or covers a different slug set.
pub(crate) fn github_repos_cached(
    state_dir: &Path,
    slugs: &[String],
) -> (HashMap<String, Value>, Value) {
    match read_cache(&cache_file(state_dir)) {
        Some(c) if c.slugs == slugs => (
            c.repos,
            json!({"state": "cached", "at": c.at, "as_of": c.at}),
        ),
        _ => (HashMap::new(), json!({"state": "unavailable"})),
    }
}

/// Drift of an arbitrary commit against the repo's default ref —
/// `session start` measures the *binary* build this way.
pub(crate) fn drift_of(repo: &Path, commit: &str) -> Value {
    compute_drift(repo, commit)
}

/// Which tracker project owns the repo this binary was built from.
pub(crate) fn build_repo_match_pub(projects: &[project::Project]) -> Option<(String, PathBuf)> {
    build_repo_match(projects)
}

/// Verdict + checks on a PR rollup, for the session-end handoff.
pub(crate) fn verdict_state_pub(rollup: &[Value]) -> Option<String> {
    verdict_state(rollup)
}

#[cfg(test)]
#[path = "overview/tests.rs"]
mod tests;
