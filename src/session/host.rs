use std::path::{Path, PathBuf};

use serde_json::Value;

use super::ack::Acks;
use super::{Finding, Row, Sev};
use crate::doctor;
use crate::error::{Error, Result};

/// `key<sep>value` credential spans that argv shape can't see — text
/// like `Authorization: Basic <cred>` or `--auth-token "Bearer <tok>"`,
/// where the value may be a two-token `scheme credential` pair or sit
/// inside quotes. A keyword counts only bounded by non-alphanumerics
/// on both sides (`Authorization:` and `x-api-key` qualify; `monkey`,
/// `author`, `keystore` don't — the unbounded scan ate the word after
/// them) — except glued env names, which need an explicit `=`/`:` to
/// count (`PGPASSWORD=hunter2` masks, `monkey business` stays prose).
/// `=`/`:` and quoted values mask unconditionally; a whitespace-only
/// separator masks only when the value `looks_secret` — `token is
/// expired` and `pytest tests/auth test_x` are not credentials.
fn scrub_auth_spans(s: &str) -> String {
    const KEYWORDS: &[&str] = &[
        "authorization",
        "credentials",
        "credential",
        "password",
        "passwd",
        "passphrase",
        "apikey",
        "bearer",
        "secret",
        "token",
        "access",
        "cookie",
        "private",
        "auth",
        "cred",
        "pass",
        "pwd",
        "key",
    ];
    let b = s.as_bytes();
    let alnum = |c: u8| c.is_ascii_alphanumeric();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        let kw = KEYWORDS.iter().find_map(|kw| {
            (i + kw.len() <= b.len()
                && b[i..i + kw.len()].eq_ignore_ascii_case(kw.as_bytes())
                && (i == 0
                    || !alnum(b[i - 1])
                    || (i + kw.len() < b.len() && matches!(b[i + kw.len()], b'=' | b':')))
                && (i + kw.len() == b.len() || !alnum(b[i + kw.len()])))
            .then_some(kw.len())
        });
        let Some(kw) = kw else {
            let n = s[i..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&s[i..i + n]);
            i += n;
            continue;
        };
        // A keyword counts only with a separator and a value after it.
        let mut j = i + kw;
        while j < b.len() && matches!(b[j], b'=' | b':' | b' ' | b'\t') {
            j += 1;
        }
        if j == i + kw || j >= b.len() {
            out.push_str(&s[i..j]);
            i = j;
            continue;
        }
        // `=`/`:` in the run means the value is implied — mask
        // unconditionally. Whitespace-only means prose may follow;
        // the value must look secret to mask.
        let implied = s[i + kw..j].contains(['=', ':']);
        if b[j] == b'"' || b[j] == b'\'' {
            let q = b[j];
            out.push_str(&s[i..=j]);
            let mut k = j + 1;
            while k < b.len() && b[k] != q {
                k += 1;
            }
            out.push_str("[REDACTED]");
            if k < b.len() {
                out.push(q as char);
                k += 1;
            }
            i = k;
            continue;
        }
        let mut k = j;
        while k < b.len() && !b[k].is_ascii_whitespace() {
            k += 1;
        }
        // An alpha-only first token is a scheme word (`Basic`,
        // `Bearer`, `Token`, `ApiKey`, `Negotiate`) — the credential
        // itself is the token after it. Space-separated it must
        // still look secret to mask.
        if s[j..k].bytes().all(|c| c.is_ascii_alphabetic()) {
            let mut m0 = k;
            while m0 < b.len() && b[m0].is_ascii_whitespace() {
                m0 += 1;
            }
            let mut m = m0;
            while m < b.len() && !b[m].is_ascii_whitespace() {
                m += 1;
            }
            if implied || looks_secret(&s[m0..m]) {
                out.push_str(&s[i..j]);
                out.push_str("[REDACTED]");
                i = m;
                continue;
            }
        } else if implied || looks_secret(&s[j..k]) {
            // Keep a quote the value ran up against — `-H
            // "Authorization: Basic x=="` eats through the close
            // quote otherwise.
            let quote = k > j && matches!(b[k - 1], b'"' | b'\'');
            if quote {
                k -= 1;
            }
            out.push_str(&s[i..j]);
            out.push_str("[REDACTED]");
            i = k;
            continue;
        }
        // Not a credential use — emit through the separators and let
        // the value text scan on its own.
        out.push_str(&s[i..j]);
        i = j;
    }
    out
}

/// Whitespace-separator gate for `scrub_auth_spans` — is this token
/// secret-looking enough to mask on a bare space? `hunter2` yes
/// (length plus a digit), `expired`/`test_x`/`localhost` no. The
/// provider-prefix set is the shared [`doctor::host::has_secret_prefix`]
/// — one list for every credential gate (CAD-440).
fn looks_secret(tok: &str) -> bool {
    let t = tok.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ')'));
    t.len() >= 12
        || (t.len() >= 6 && t.bytes().any(|b| b.is_ascii_digit()))
        || t.ends_with('=')
        || crate::secret::shared_has_secret_prefix(t)
        || (t.starts_with("eyJ") && t.contains('.'))
}

/// `docker login -u <user> <password>` — the password is positional:
/// no keyword names it and a plain value carries no credential
/// shape. Only the token after the `-u`/`--user` value masks, and
/// only for `login`.
fn mask_docker_login_positional(words: &mut [String]) {
    let Some(login) = words.iter().position(|w| w == "login") else {
        return;
    };
    let Some(u) = words.iter().position(|w| w == "-u" || w == "--user") else {
        return;
    };
    if u <= login {
        return;
    }
    if let Some(w) = words.get_mut(u + 2).filter(|w| !w.starts_with('-')) {
        *w = "[REDACTED]".to_string();
    }
}

/// An unquoted token run through docker-positional masking and the
/// shared argv scrubber — `(rendered, masked?)`.
fn scrub_tokens(words: &[String]) -> (String, bool) {
    let mut w = words.to_vec();
    let pre = w.join(" ");
    mask_docker_login_positional(&mut w);
    let red = doctor::host::redact_argv(&w);
    let masked = red != pre;
    (red, masked)
}

/// One display line: `scrub_auth_spans` masks `key<sep>value`
/// expressions argv-tokenization can't see, then CAD-108's shared
/// `doctor::host::redact_argv` masks flag/env/URI/credential-shape
/// values per token; `mask_docker_login_positional` covers `login
/// -u`'s bare positional password. A quoted run is one argv element's
/// surface — whitespace inside it must not split it into independent
/// tokens, or a secret *inside* a single element still prints
/// (CAD-141): the interior scrubs as a unit and the whole blob masks
/// when it differs. Process argv itself never reaches here — orphans
/// display as `exe (arg count)`. A line nothing masked keeps its
/// original whitespace.
pub(super) fn scrub_line(s: &str) -> String {
    let spanned = scrub_auth_spans(s);
    let b = spanned.as_bytes();
    let mut changed = false;
    let mut out = String::with_capacity(spanned.len());
    let mut words: Vec<String> = Vec::new();
    let mut pending_ws = false;
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_whitespace() {
            pending_ws = !out.is_empty() || !words.is_empty();
            i += 1;
            continue;
        }
        // A quote with a matching close opens a blob — one argv
        // element's worth of text, interior whitespace included.
        if matches!(b[i], b'"' | b'\'') && spanned[i + 1..].contains(b[i] as char) {
            if !words.is_empty() {
                let (red, ch) = scrub_tokens(&words);
                if pending_ws && !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(&red);
                changed |= ch;
                words.clear();
            }
            let q = b[i];
            let mut j = i + 1;
            while j < b.len() && b[j] != q {
                j += 1;
            }
            let iw: Vec<String> = spanned[i + 1..j]
                .split_whitespace()
                .map(str::to_string)
                .collect();
            let (_red, ch) = scrub_tokens(&iw);
            if pending_ws && !out.is_empty() {
                out.push(' ');
            }
            pending_ws = false;
            if ch && !iw.is_empty() {
                // The element's interior masks — emit the whole blob
                // masked, keeping its quotes.
                changed = true;
                out.push(q as char);
                out.push_str("[REDACTED]");
                if j < b.len() {
                    out.push(q as char);
                }
            } else {
                let end = if j < b.len() { j + 1 } else { j };
                out.push_str(&spanned[i..end]);
            }
            i = if j < b.len() { j + 1 } else { j };
            continue;
        }
        // A plain word — ends at whitespace or at a quote that opens
        // a blob (an unmatched quote is literal text, not a blob).
        let mut j = i;
        while j < b.len()
            && !b[j].is_ascii_whitespace()
            && !(matches!(b[j], b'"' | b'\'') && spanned[j + 1..].contains(b[j] as char))
        {
            j += 1;
        }
        words.push(spanned[i..j].to_string());
        i = j;
    }
    if !words.is_empty() {
        let (red, ch) = scrub_tokens(&words);
        if pending_ws && !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&red);
        changed |= ch;
    }
    if !changed {
        return spanned;
    }
    // `auth:` is itself a header shape — the argv pass re-masks it
    // and keeps the span's own mask token, doubling the marker.
    let mut scrubbed = out;
    while scrubbed.contains("[REDACTED] [REDACTED]") {
        scrubbed = scrubbed.replace("[REDACTED] [REDACTED]", "[REDACTED]");
    }
    scrubbed
}

/// The host scan with the command's cwd — `Scan::host` defaults to
/// the process cwd, which is the same thing in practice but the
/// explicit override keeps the option field honest.
/// `fixture <path>` when the host report came from `--host-report`,
/// `scan` when the real `doctor::host::run` ran — the `--json` payload
/// labels it so no fixture run reads as a real scan.
pub(super) fn host_source(fixture: Option<&Path>) -> String {
    fixture
        .map(|p| format!("fixture {}", p.display()))
        .unwrap_or_else(|| "scan".to_string())
}

pub(super) fn host_scan_for(state_dir: PathBuf, cwd: PathBuf) -> doctor::host::Scan {
    let mut scan = doctor::host::Scan::host(&state_dir);
    scan.cwd = cwd;
    scan
}

/// The host report — `doctor::host::run`, or the JSON fixture passed
/// explicitly via `--host-report`. Not an env var: an ambient
/// `CADENCE_*` must never soften the go/no-go gate, and an unreadable
/// or unparsable fixture is a hard error — never a silent fallthrough
/// to the real scan (a typo'd path would read the real host again with
/// no signal, reintroducing the coupling the fixture exists to remove).
pub(super) fn host_report(scan: &doctor::host::Scan, fixture: Option<&Path>) -> Result<Value> {
    match fixture {
        None => Ok(doctor::host::run(scan)),
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .map_err(|e| Error::rejected(format!("--host-report {}: {e}", path.display())))?;
            let report: Value = serde_json::from_str(&text).map_err(|e| {
                Error::rejected(format!(
                    "--host-report {}: not a doctor --host report ({e})",
                    path.display()
                ))
            })?;
            if !matches!(report["level"].as_str(), Some("ok" | "warn" | "fail"))
                || !report["checks"].is_array()
            {
                return Err(Error::rejected(format!(
                    "--host-report {}: not a doctor --host report (expected level and checks array)",
                    path.display()
                )));
            }
            Ok(report)
        }
    }
}

/// Display detail for one check — the orphans check's own detail
/// embeds cmdlines, and session output never prints argv (CAD-108 QA:
/// every scrubber leaks some shape — `user:tok@host`, joined
/// `-p<pass>`), so it degrades to a count. Checks without `pids`
/// (fixture shorthand) keep their detail — it's the fixture's text.
fn check_detail(c: &Value) -> String {
    if c["name"].as_str() == Some("orphans") {
        if let Some(pids) = c["value"]["pids"].as_array() {
            return format!("{} orphaned pid(s)", pids.len());
        }
    }
    c["detail"].as_str().unwrap_or_default().to_string()
}

/// argv0 → the executable name. argv0 can be one shell string holding
/// the whole command — `sh -c 'npm exec --api-key=…'` — so the
/// executable is the first word, then its basename.
pub(super) fn exe_of(argv0: &str) -> String {
    let word = argv0.split_whitespace().next().unwrap_or_default();
    Path::new(word)
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| "(unknown)".to_string())
}

/// `/proc/<pid>/cmdline` re-read at display time — the orphan line is
/// the executable basename and the argument count, never the
/// arguments. A pid that vanished or is unreadable still names the
/// pid; `head` (the raw cmdline) is never a fallback.
fn orphan_pid_item(o: &Value) -> String {
    let pid = o["pid"].as_u64().unwrap_or_default();
    let reasons = o["reasons"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|r| r.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let exe_argc = std::fs::read(format!("/proc/{pid}/cmdline"))
        .ok()
        .and_then(|raw| {
            let parts: Vec<&[u8]> = raw.split(|b| *b == 0).filter(|s| !s.is_empty()).collect();
            parts.first().map(|p| {
                format!(
                    "{} ({} arg(s))",
                    exe_of(&String::from_utf8_lossy(p)),
                    parts.len()
                )
            })
        })
        .unwrap_or_else(|| "(argv unavailable)".to_string());
    format!("orphan pid {pid} — {exe_argc} ({reasons})")
}

/// Per-pid `exe (N arg(s))` lines for an orphans check — the argv-free
/// replacement for cmdline heads. Capped: the count detail already
/// carries the full number.
fn orphan_items(c: &Value) -> Vec<String> {
    let Some(pids) = c["value"]["pids"].as_array() else {
        return vec![];
    };
    let mut items: Vec<String> = pids.iter().take(8).map(orphan_pid_item).collect();
    if pids.len() > 8 {
        items.push(format!("… and {} more orphan pid(s)", pids.len() - 8));
    }
    items
}

/// `ok|warn|fail` text → `Sev`; anything else reads as ok.
fn sev_of(level: &Value) -> Sev {
    match level.as_str() {
        Some("fail") => Sev::Fail,
        Some("warn") => Sev::Warn,
        _ => Sev::Ok,
    }
}

/// A `doctor --host` report as one Row: worst level wins, each non-ok
/// check becomes a keyed finding (`host:<check>`) with its remedy — so
/// a known host condition can be acknowledged like any other item.
/// Orphan checks get count-only details plus per-pid `exe (arg count)`
/// items — no argv. A fixture (`--host-report`) is labelled in the row
/// — no fixture run can be mistaken for a real scan.
pub(super) fn host_row(
    name: &'static str,
    report: &Value,
    fixture: Option<&Path>,
    acks: &Acks,
    now: i64,
) -> Row {
    let mut row = Row::new(name);
    if let Some(path) = fixture {
        row.items.push(format!(
            "fixture {} — real host not scanned",
            path.display()
        ));
    }
    let checks = report["checks"].as_array().cloned().unwrap_or_default();
    let bad: Vec<&Value> = checks
        .iter()
        .filter(|c| c["level"].as_str().unwrap_or("ok") != "ok")
        .collect();
    let head = bad
        .iter()
        .position(|c| c["level"].as_str() == Some("fail"))
        .unwrap_or(0);
    // A report with no non-ok checks keeps its own level (fixture
    // shorthand); otherwise the worst check after acknowledgements.
    let mut worst = if bad.is_empty() {
        sev_of(&report["level"])
    } else {
        Sev::Ok
    };
    for (i, c) in bad.iter().enumerate() {
        let cname = c["name"].as_str().unwrap_or("?");
        let detail = check_detail(c);
        let remedy = c["remedy"].as_str().unwrap_or_default();
        let text = if i == head || remedy.is_empty() {
            format!("{cname}: {detail}")
        } else {
            format!("{cname}: {detail} — {remedy}")
        };
        let mut f = Finding::new(format!("host:{cname}"), None, sev_of(&c["level"]), text);
        acks.apply(&mut f, now);
        worst = worst.max(f.sev);
        if i == head {
            row.detail = f.text;
            if !remedy.is_empty() {
                row.remedy = Some(remedy.to_string());
            }
            row.key = Some(f.key);
            row.ack = f.ack;
        } else {
            row.findings.push(f);
        }
        row.items.extend(orphan_items(c));
    }
    if bad.is_empty() {
        row.detail = "host clean".to_string();
    }
    row.sev = worst;
    row
}
