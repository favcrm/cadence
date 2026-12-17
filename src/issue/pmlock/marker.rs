/// Content of `.write.lock` while a new-protocol writer holds it:
/// [`MARKER`] plus an optional diagnostic trailer, one `key=value`
/// line each. Liveness comes from the flock alone; the trailer only
/// names the holder in refusal messages and doctor output.
pub(in super::super) const MARKER: &str =
    "cadence-pm-write-lock v2 (kernel flock on .git/cadence-write.flock)\n";
/// Trailer keys a writer may append after [`MARKER`]. The set is
/// closed: an unknown key is a malformed tail, and a malformed tail
/// is a legacy lock, never ours. `cmd` is the binary basename only:
/// a full argv could leak secrets (CAD-108), a basename cannot.
const TRAILER_KEYS: [&str; 5] = ["pid", "host", "version", "started_at", "cmd"];

/// Diagnostic trailer parsed from a `.write.lock` this build wrote.
/// Every field is optional: markers from builds that predate trailers
/// carry none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MarkerMeta {
    pub pid: Option<u32>,
    pub host: Option<String>,
    pub version: Option<String>,
    pub started_at: Option<i64>,
    pub cmd: Option<String>,
}

/// What `.write.lock` content means. `Ours` only for exact [`MARKER`]
/// or MARKER plus a strictly well-formed trailer; anything else —
/// empty, foreign, non-UTF-8, or MARKER with a malformed tail — is
/// `Foreign` and is never removed, aged out or guessed at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MarkerClass {
    Ours(Option<MarkerMeta>),
    Foreign,
}

/// Trailer values are short printable tokens: no whitespace, no path
/// separators, no shell metacharacters. Anything else is malformed.
fn trailer_value(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 128
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+' | b':'))
}

pub(super) fn parse_marker(content: &[u8]) -> MarkerClass {
    let text = match std::str::from_utf8(content) {
        Ok(t) => t,
        Err(_) => return MarkerClass::Foreign,
    };
    let Some(tail) = text.strip_prefix(MARKER) else {
        return MarkerClass::Foreign;
    };
    if tail.is_empty() {
        return MarkerClass::Ours(None);
    }
    let mut meta = MarkerMeta::default();
    let mut seen: u8 = 0;
    for line in tail.split_terminator('\n') {
        let Some((k, v)) = line.split_once('=') else {
            return MarkerClass::Foreign;
        };
        if !TRAILER_KEYS.contains(&k) || !trailer_value(v) {
            return MarkerClass::Foreign;
        }
        let bit = 1u8 << TRAILER_KEYS.iter().position(|t| *t == k).unwrap_or(5);
        if seen & bit != 0 {
            return MarkerClass::Foreign;
        }
        seen |= bit;
        match k {
            "pid" => match v.parse::<u32>() {
                Ok(n) => meta.pid = Some(n),
                Err(_) => return MarkerClass::Foreign,
            },
            "host" => meta.host = Some(v.to_string()),
            "version" => meta.version = Some(v.to_string()),
            "started_at" => match v.parse::<i64>() {
                Ok(n) => meta.started_at = Some(n),
                Err(_) => return MarkerClass::Foreign,
            },
            "cmd" => meta.cmd = Some(v.to_string()),
            _ => return MarkerClass::Foreign,
        }
    }
    MarkerClass::Ours(Some(meta))
}

/// Best-effort hostname for the marker trailer, via libc: no new
/// dependency for one syscall. Absent on error — the trailer simply
/// omits the key.
fn host_name() -> Option<String> {
    let mut buf = [0 as libc::c_char; 256];
    // SAFETY: a valid buffer with its length, owned by this frame.
    if unsafe { libc::gethostname(buf.as_mut_ptr(), buf.len()) } != 0 {
        return None;
    }
    // SAFETY: gethostname succeeded, so the buffer holds a NUL-ended name.
    let name = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) }.to_string_lossy();
    let name = name.trim().to_string();
    if trailer_value(&name) {
        Some(name)
    } else {
        None
    }
}

pub(super) fn cmd_name() -> Option<String> {
    let base = std::env::current_exe()
        .ok()?
        .file_name()?
        .to_string_lossy()
        .into_owned();
    trailer_value(&base).then_some(base)
}

/// Marker content for a new fence file: [`MARKER`] plus a best-effort
/// diagnostic trailer. Values that fail validation are omitted, never
/// mangled: the parser must accept whatever this writes.
pub(super) fn marker_content() -> String {
    let mut out = MARKER.to_string();
    let mut line = |k: &str, v: &str| {
        if trailer_value(v) {
            out.push_str(k);
            out.push('=');
            out.push_str(v);
            out.push('\n');
        }
    };
    line("pid", &std::process::id().to_string());
    if let Some(h) = host_name() {
        line("host", &h);
    }
    line("version", env!("CARGO_PKG_VERSION"));
    line("started_at", &crate::issue::time::now_epoch().to_string());
    if let Some(b) = cmd_name() {
        line("cmd", &b);
    }
    out
}

/// A process holding a coordination file, found by scanning /proc.
/// `comm` is the kernel's 15-byte process name, never argv: naming a
/// holder must not leak secrets. Linux only: without /proc there is
/// nothing to scan, so the type does not exist there either.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(target_os = "linux")]
pub struct HolderInfo {
    pub pid: u32,
    pub comm: String,
}

/// Result of a best-effort holder scan. `Unavailable` where /proc is
/// absent (CAD-315) or unreadable: callers degrade, never crash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HolderScan {
    Unavailable,
    NoneFound,
    #[cfg(target_os = "linux")]
    Found(Vec<HolderInfo>),
}

#[cfg(target_os = "linux")]
fn sanitize_comm(c: &str) -> String {
    let c: String = c.chars().filter(|ch| !ch.is_control()).take(32).collect();
    if c.is_empty() {
        "?".to_string()
    } else {
        c
    }
}

/// Find processes holding the file at `(dev, ino)` by scanning
/// `/proc/<pid>/fd`, comparing via fstat so hardlinks and renames
/// cannot hide a holder. The caller itself is excluded. Best effort:
/// exited processes and permission-denied fd dirs are skipped, and
/// the result is capped — this runs on refusal paths, not hot ones.
#[cfg(target_os = "linux")]
pub(super) fn scan_holders(dev: u64, ino: u64) -> HolderScan {
    use std::os::unix::fs::MetadataExt;
    let me = std::process::id();
    let Ok(proc_) = std::fs::read_dir("/proc") else {
        return HolderScan::Unavailable;
    };
    let mut found = Vec::new();
    for entry in proc_.flatten() {
        let pid: u32 = match entry.file_name().to_str().and_then(|s| s.parse().ok()) {
            Some(p) if p != me => p,
            _ => continue,
        };
        let dir = entry.path().join("fd");
        let Ok(fds) = std::fs::read_dir(&dir) else {
            continue;
        };
        for fd in fds.flatten() {
            let Ok(m) = std::fs::metadata(fd.path()) else {
                continue;
            };
            if m.dev() == dev && m.ino() == ino {
                let comm = std::fs::read_to_string(entry.path().join("comm"))
                    .map(|c| sanitize_comm(c.trim()))
                    .unwrap_or_else(|_| "?".to_string());
                found.push(HolderInfo { pid, comm });
                break;
            }
        }
        if found.len() >= 8 {
            break;
        }
    }
    if found.is_empty() {
        HolderScan::NoneFound
    } else {
        HolderScan::Found(found)
    }
}

#[cfg(not(target_os = "linux"))]
pub(super) fn scan_holders(_dev: u64, _ino: u64) -> HolderScan {
    HolderScan::Unavailable
}

/// One human-readable holder attribution for refusal messages and
/// doctor output: who holds the file, what the marker trailer claims,
/// or a positive statement that nobody does.
pub(super) fn describe_holder(scan: &HolderScan, meta: Option<&MarkerMeta>) -> String {
    let mut s = match scan {
        #[cfg(target_os = "linux")]
        HolderScan::Found(hs) => {
            let who: Vec<String> = hs
                .iter()
                .map(|h| format!("pid {} ({})", h.pid, h.comm))
                .collect();
            format!("holder: {}", who.join(", "))
        }
        HolderScan::NoneFound => "no live holder found".to_string(),
        HolderScan::Unavailable => "holder scan unavailable on this platform".to_string(),
    };
    if let Some(m) = meta {
        let mut bits = Vec::new();
        if let Some(p) = m.pid {
            bits.push(format!("pid={p}"));
        }
        if let Some(h) = &m.host {
            bits.push(format!("host={h}"));
        }
        if let Some(v) = &m.version {
            bits.push(format!("version={v}"));
        }
        if let Some(t) = m.started_at {
            bits.push(format!("started_at={t}"));
        }
        if let Some(b) = &m.cmd {
            bits.push(format!("cmd={b}"));
        }
        if !bits.is_empty() {
            s.push_str("; marker trailer ");
            s.push_str(&bits.join(" "));
        }
    }
    s
}
