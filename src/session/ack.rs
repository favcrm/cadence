use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::host::scrub_line;
use super::{Finding, Sev};
use crate::error::{Error, Result};
use crate::issue::time as itime;

// ---------- acknowledgements ----------

/// The longest an acknowledgement may run — a known backlog is parked
/// for two weeks at most, then it fails the gate again.
const ACK_MAX_SECS: i64 = 14 * 86_400;

/// One `cadence session ack` record. Times are ISO-8601 UTC.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Ack {
    pub(super) key: String,
    pub(super) reason: String,
    pub(super) actor: String,
    pub(super) created: String,
    pub(super) expires: String,
}

#[derive(Default, Serialize, Deserialize)]
struct AckFile {
    acks: Vec<Ack>,
}

/// The acknowledgements the gate reads. `error` names an unreadable
/// store — the gate then applies none (an ack can only soften) and
/// says so in its own row.
#[derive(Default)]
pub(super) struct Acks {
    pub(super) list: Vec<Ack>,
    pub(super) error: Option<String>,
}

impl Acks {
    pub(super) fn load(state_dir: &Path) -> Self {
        match read_acks(state_dir) {
            Ok(list) => Self { list, error: None },
            Err(e) => Self {
                list: Vec::new(),
                error: Some(e.to_string()),
            },
        }
    }

    /// The record with the latest expiry for `key` decides: unexpired,
    /// a `fail` finding downgrades to `warn` and prints `(acknowledged
    /// until …: reason)`; expired, the finding keeps its severity and
    /// prints `(acknowledgement expired …)`. An ack never hides an item.
    pub(super) fn apply(&self, f: &mut Finding, now: i64) {
        let Some(a) = self
            .list
            .iter()
            .filter(|a| a.key == f.key)
            .max_by_key(|a| itime::parse_iso(&a.expires).unwrap_or(0))
        else {
            return;
        };
        if itime::parse_iso(&a.expires).is_some_and(|e| e > now) {
            if f.sev == Sev::Fail {
                f.sev = Sev::Warn;
            }
            f.ack = Some(format!("(acknowledged until {}: {})", a.expires, a.reason));
        } else {
            f.ack = Some(format!(
                "(acknowledgement expired {}: {})",
                a.expires, a.reason
            ));
        }
    }
}

/// `<state>/sessions/acks.json` — beside the handoff notes.
fn acks_path(state_dir: &Path) -> PathBuf {
    state_dir.join("sessions").join("acks.json")
}

/// Every recorded acknowledgement, expired ones included. A missing
/// file is an empty store; an unparsable one is an error, never an
/// empty store (a rewrite would drop the history).
fn read_acks(state_dir: &Path) -> Result<Vec<Ack>> {
    let path = acks_path(state_dir);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::internal(format!("{}: {e}", path.display()))),
    };
    serde_json::from_str::<AckFile>(&text)
        .map(|f| f.acks)
        .map_err(|e| Error::internal(format!("{} is not an ack store: {e}", path.display())))
}

/// `--expires`: a duration (`90m`, `12h`, `3d`, bare seconds) from
/// `now`, or an absolute `YYYY-MM-DDTHH:MM:SSZ`. Must land in the
/// future and within `ACK_MAX_SECS`.
pub(super) fn parse_expiry(spec: &str, now: i64) -> Result<i64> {
    let at = match itime::parse_iso(spec) {
        Some(t) => t,
        None => {
            let (num, mult) = match spec.chars().last() {
                Some('s') => (&spec[..spec.len() - 1], 1),
                Some('m') => (&spec[..spec.len() - 1], 60),
                Some('h') => (&spec[..spec.len() - 1], 3_600),
                Some('d') => (&spec[..spec.len() - 1], 86_400),
                _ => (spec, 1),
            };
            let n: i64 = num.parse().map_err(|_| {
                Error::rejected(format!(
                    "--expires '{spec}': use a duration (90m, 12h, 3d) or YYYY-MM-DDTHH:MM:SSZ"
                ))
            })?;
            now.saturating_add(n.saturating_mul(mult))
        }
    };
    if at <= now {
        return Err(Error::rejected(format!(
            "--expires '{spec}' is not in the future"
        )));
    }
    if at - now > ACK_MAX_SECS {
        return Err(Error::rejected(format!(
            "--expires '{spec}' is past the 14-day maximum — acknowledge again when it lapses"
        )));
    }
    Ok(at)
}

/// Who acknowledged: the cadence alias inside a pane, else the OS user.
pub(super) fn actor() -> String {
    std::env::var("CADENCE_ALIAS")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("USER").ok())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "operator".to_string())
}

pub struct AckOptions {
    pub key: Option<String>,
    pub reason: Option<String>,
    pub expires: Option<String>,
    pub list: bool,
    pub json: bool,
    pub state_dir: PathBuf,
}

/// `cadence session ack <key> --reason … --expires …` records one
/// acknowledgement; `--list` prints every record, expired ones marked
/// expired. Records are appended, never rewritten or pruned.
pub fn run_ack(opts: &AckOptions) -> Result<i32> {
    let now = itime::now_epoch();
    let path = acks_path(&opts.state_dir);
    let mut acks = read_acks(&opts.state_dir)?;
    if opts.list {
        let state = |a: &Ack| {
            if itime::parse_iso(&a.expires).is_some_and(|e| e > now) {
                "active"
            } else {
                "expired"
            }
        };
        if opts.json {
            let rows: Vec<Value> = acks
                .iter()
                .map(|a| {
                    let mut v = serde_json::to_value(a).unwrap_or_default();
                    v["state"] = json!(state(a));
                    v
                })
                .collect();
            println!(
                "{}",
                crate::output::json_text(&json!({
                    "kind": "session-acks", "path": path, "acks": rows,
                }))
                .unwrap_or_default()
            );
        } else if acks.is_empty() {
            println!("no acknowledgements ({})", path.display());
        } else {
            println!("acknowledgements ({})", path.display());
            for a in &acks {
                let st = state(a);
                println!(
                    "{st:<8} {}  {} {}  by {} at {}: {}",
                    a.key,
                    if st == "active" { "until" } else { "expired" },
                    a.expires,
                    a.actor,
                    a.created,
                    scrub_line(&a.reason)
                );
            }
        }
        return Ok(0);
    }
    let key = opts
        .key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty() && !k.contains(char::is_whitespace))
        .ok_or_else(|| {
            Error::rejected("an ack needs the item key session start printed in [brackets]")
        })?;
    let reason = opts
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .ok_or_else(|| Error::rejected("--reason is required — say why this is known"))?;
    // CAD-109: the reason is agent-authored text written durably — a
    // credential-shaped reason is refused before anything is written.
    let allow = crate::secret::Allowlist::load(&opts.state_dir)?;
    let secret_warnings = crate::secret::guard_with("session ack", reason, &allow)?;
    let expires = parse_expiry(
        opts.expires
            .as_deref()
            .ok_or_else(|| Error::rejected("--expires is required (at most 14d)"))?,
        now,
    )?;
    let ack = Ack {
        key: key.to_string(),
        reason: reason.to_string(),
        actor: actor(),
        created: itime::iso(now),
        expires: itime::iso(expires),
    };
    acks.push(ack.clone());
    let dir = opts.state_dir.join("sessions");
    let tmp = dir.join(format!(".acks.json.{}", std::process::id()));
    let body = serde_json::to_string_pretty(&AckFile { acks })
        .map_err(|e| Error::internal(e.to_string()))?;
    std::fs::create_dir_all(&dir)
        .and_then(|_| std::fs::write(&tmp, body))
        .and_then(|_| std::fs::rename(&tmp, &path))
        .map_err(|e| Error::internal(format!("{}: {e}", path.display())))?;
    if opts.json {
        println!(
            "{}",
            crate::output::json_text(&json!({
                "kind": "session-ack", "path": path, "ack": ack,
                "secret_warnings": crate::secret::warnings_json(&secret_warnings),
            }))
            .unwrap_or_default()
        );
    } else {
        println!(
            "acknowledged {} until {} — {} ({})",
            ack.key,
            ack.expires,
            scrub_line(&ack.reason),
            path.display()
        );
    }
    Ok(0)
}
