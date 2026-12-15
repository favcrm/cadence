//! `cadence session start` / `cadence session end` — the SESSION.md
//! bookends as two verbs.
//!
//! `start` is the morning gate: host, binary, daemon, board, reconcile
//! and inbox checks print `ok|warn|fail` with a one-line remedy and the
//! process exits 0 (all ok), 1 (warnings) or 2 (failures) — the PM's
//! first command of a day is the same every time. Read-only by
//! default; `--fix` performs only the reversible fixes (`daemon start`,
//! `ui start`, `ui tailscale start` when sharing is persisted). It
//! never restarts a running daemon and never removes anything.
//!
//! `end` is the evening sweep: the merged-worktree finish (CAD-93's
//! `issue finish --merged` as the library call, dry-run honoured),
//! `agent stop` for agents idle past `--idle-secs` with nothing queued
//! and no running message — re-verified against a live `agent_show`
//! immediately before each stop so a just-dispatched agent is skipped,
//! never killed mid-turn — `agent gc --older-than 1h`, a host sweep
//! (orphaned processes are reported, never killed, and process argv
//! never reaches output — orphans show executable + argument count),
//! note under `<state>/sessions/<timestamp>-end.md` (real runs never
//! overwrite; `--dry-run` writes nothing and previews the markdown).
//! It never stops a busy agent and never stops the daemon while work
//! is live.
//!
//! Every check is composed from the existing implementations — doctor,
//! `daemon_info`, `ui status`, overview's needs-me rows, the tracker
//! views, `issue finish`'s sweep — never re-computed here.

#[path = "session/ack.rs"]
mod ack;
#[path = "session/end.rs"]
mod end;
#[path = "session/host.rs"]
mod host;
#[path = "session/scope.rs"]
mod scope;
#[path = "session/start.rs"]
mod start;
#[cfg(test)]
#[path = "session/tests.rs"]
mod tests;

pub use ack::{run_ack, AckOptions};
pub use end::{run_end, EndOptions};
pub use start::{run_start, StartOptions};

#[cfg(test)]
#[allow(unused_imports)]
use ack::{actor, parse_expiry, Ack, Acks};
#[cfg(test)]
#[allow(unused_imports)]
use end::{
    gc_not_permitted, orphan_worktree_key, orphan_worktree_remedy, orphan_worktree_text, str_list,
    uptime_mins,
};
#[cfg(test)]
#[allow(unused_imports)]
use host::exe_of;
use host::scrub_line;
#[cfg(test)]
#[allow(unused_imports)]
use scope::{checkout_project, scope, worktree_dirs, Scope};
#[cfg(test)]
#[allow(unused_imports)]
use start::{agent_projects, findings_row, focus_from_claimants, need_key, others_row, Focus};

#[cfg(test)]
#[allow(unused_imports)]
use std::collections::HashMap;
#[cfg(test)]
#[allow(unused_imports)]
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

#[cfg(test)]
#[allow(unused_imports)]
use crate::issue::{board, project, time as itime};
#[cfg(test)]
#[allow(unused_imports)]
use crate::worktree::layout;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Sev {
    Ok,
    Warn,
    Fail,
}

impl Sev {
    fn name(self) -> &'static str {
        match self {
            Sev::Ok => "ok",
            Sev::Warn => "warn",
            Sev::Fail => "fail",
        }
    }
}

/// One reported line: the check, its worst finding, and the fix.
struct Row {
    name: &'static str,
    sev: Sev,
    detail: String,
    remedy: Option<String>,
    /// What `--fix` did, when it acted.
    fixed: Option<String>,
    /// Sub-findings inside one named check (reconcile rows).
    items: Vec<String>,
    /// Ack key of the finding the detail line names (the host row's
    /// head check) and its acknowledgement note.
    key: Option<String>,
    ack: Option<String>,
    /// Keyed sub-findings — each one acknowledgeable on its own.
    findings: Vec<Finding>,
}

/// One keyed finding inside a check — the unit an operator
/// acknowledges (`cadence session ack <key>`) and the unit the cwd
/// scope sorts (CAD-257). `project` is `None` when nothing attributes
/// it to a project: an unattributed finding always stays in scope, so
/// the scope can only narrow what it can name (fail closed).
struct Finding {
    key: String,
    project: Option<String>,
    sev: Sev,
    text: String,
    /// `(acknowledged until …: reason)` or `(acknowledgement expired …)`.
    ack: Option<String>,
}

impl Finding {
    fn new(key: String, project: Option<String>, sev: Sev, text: String) -> Self {
        Self {
            key,
            project,
            sev,
            text,
            ack: None,
        }
    }

    fn json(&self) -> Value {
        json!({
            "key": self.key, "project": self.project,
            "severity": self.sev.name(), "text": scrub_line(&self.text),
            "acknowledged": self.ack.as_deref().map(scrub_line),
        })
    }
}

impl Row {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            sev: Sev::Ok,
            detail: String::new(),
            remedy: None,
            fixed: None,
            items: Vec::new(),
            key: None,
            ack: None,
            findings: Vec::new(),
        }
    }

    fn ok(mut self, detail: impl Into<String>) -> Self {
        self.sev = Sev::Ok;
        self.detail = detail.into();
        self
    }

    fn warn(mut self, detail: impl Into<String>, remedy: impl Into<String>) -> Self {
        self.sev = Sev::Warn;
        self.detail = detail.into();
        let r = remedy.into();
        if !r.is_empty() {
            self.remedy = Some(r);
        }
        self
    }

    fn fail(mut self, detail: impl Into<String>, remedy: impl Into<String>) -> Self {
        self.sev = Sev::Fail;
        self.detail = detail.into();
        let r = remedy.into();
        if !r.is_empty() {
            self.remedy = Some(r);
        }
        self
    }

    fn json(&self) -> Value {
        json!({
            "name": self.name, "severity": self.sev.name(),
            "detail": scrub_line(&self.detail),
            "remedy": self.remedy.as_deref().map(scrub_line),
            "fixed": self.fixed.as_deref().map(scrub_line),
            "items": self.items.iter().map(|i| scrub_line(i)).collect::<Vec<_>>(),
            "key": self.key,
            "acknowledged": self.ack.as_deref().map(scrub_line),
            "findings": self.findings.iter().map(Finding::json).collect::<Vec<_>>(),
        })
    }
}

/// Print `first` after `lead`, then any further lines of a multi-line
/// text (a kill remedy is one line per pid) indented under it. Every
/// line is scrubbed on its own — a newline is not an argv separator.
fn print_lines(lead: &str, text: &str, tail: &str) {
    let mut lines = text.lines();
    println!(
        "{lead}{}{tail}",
        scrub_line(lines.next().unwrap_or_default())
    );
    for l in lines {
        println!("               {}", scrub_line(l));
    }
}

/// ` (acknowledged until …: reason)` — empty without an ack note.
fn ack_tail(ack: &Option<String>) -> String {
    ack.as_deref()
        .map(|a| format!(" {}", scrub_line(a)))
        .unwrap_or_default()
}

fn print_row(r: &Row) {
    // Keys print unscrubbed: they are ids, aliases and paths the
    // gate built itself, and an operator must copy them verbatim.
    let key = r
        .key
        .as_deref()
        .map(|k| format!("[{k}] "))
        .unwrap_or_default();
    let mut line = format!(
        "{:<9} {:<4} {key}{}",
        r.name,
        r.sev.name(),
        scrub_line(&r.detail)
    );
    // A multi-line remedy (named kill lines) joins the detail line with
    // its first line; the rest follow indented.
    let mut rest = "".lines();
    if let Some(rem) = &r.remedy {
        let mut lines = rem.lines();
        line.push_str(&format!(
            " — {}",
            scrub_line(lines.next().unwrap_or_default())
        ));
        rest = lines;
    }
    println!("{line}{}", ack_tail(&r.ack));
    for l in rest {
        println!("               {}", scrub_line(l));
    }
    for i in &r.items {
        print_lines("           · ", i, "");
    }
    for f in &r.findings {
        print_lines(
            &format!("           · [{}] ", f.key),
            &f.text,
            &ack_tail(&f.ack),
        );
    }
    if let Some(f) = &r.fixed {
        println!("           fixed: {}", scrub_line(f));
    }
}
