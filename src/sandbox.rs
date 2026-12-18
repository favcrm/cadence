//! `cadence dev` (alias `sandbox`) — a disposable Cadence beside
//! production (CAD-310, CAD-1187).
//!
//! One marked root per name under the sandbox base: `.cadence-sandbox`
//! (the marker `reset` requires), `state/` (0700), `pm/` (its own
//! tracker) and `sandbox.env`. `up` starts a daemon and a board from the
//! invoking binary with `CADENCE_PROFILE=sandbox:<name>` exported, and
//! that profile is the one switch the daemon and the UI read to gate
//! global side effects: no skill sync into `$HOME`, no tailnet unless
//! the sandbox was started with `CADENCE_SANDBOX_ALLOW_GLOBAL=1`, an
//! observe-only provider WAL watcher, no Cursor `cli-config.json` merge.
//! Every verb first refuses a root that overlaps production's state
//! dir (and so its socket), tracker, home or config dir.
//!
//! CAD-1922: the sandbox is its own home. Its children carry
//! `CADENCE_PROFILE`, `CADENCE_STATE_DIR`, `CADENCE_PM_DIR` and
//! `XDG_CONFIG_HOME=<root>/config`; the resolver maps the profile to the
//! sandbox root, so a caller's consolidated home, system install or
//! hosted credentials cannot leak vault, repos, workspace or credentials
//! in. `CADENCE_HOME` is deliberately not set for children: the overlap
//! guard reads it as evidence of a real installation.
//!
//! CAD-1187: whether a store may change build without the rollout lease
//! is a property of the STORE, not of the caller's env. `up` writes a
//! dev marker (`<state>/.cadence-dev`) into the store, naming its own
//! resolved path; [`dev_owner`] (what `rollout::sandbox_exempt` asks)
//! is true only for a store that holds that marker AND sits directly
//! under the sandbox base. `CADENCE_PROFILE=sandbox:x` alone, a marker
//! copied to another directory, or a root marker without the dev marker
//! unlock nothing. `reload` restarts a dev store from a local binary
//! and checks the same gate first.

use std::net::TcpListener;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use clap::Subcommand;
#[cfg(test)]
use serde_json::json;
use serde_json::Value;

use crate::error::{Error, Result};

mod agenticos;
mod guard;
mod lifecycle;
mod provider;

#[cfg(test)]
use agenticos::pending_approvals;
use agenticos::run_agenticos;
#[cfg(test)]
use guard::dev_owner_under;
pub(crate) use guard::resolved;
pub use guard::{adopt, dev_owner, marker_for, owner_of};
use guard::{production_dirs, refuse_production_readonly};
pub(in crate::sandbox) use guard::{
    read_marker, refuse_production, refuse_unmarked_nonempty, require_marker, write_dev_marker,
};
use lifecycle::{down, ls, reload, reset, runnable, running_exe, sandbox_roots, status, up};

/// The file that makes a directory a sandbox root. `reset` deletes
/// nothing that lacks it.
pub(super) const MARKER: &str = ".cadence-sandbox";
/// CAD-1187: the dev marker inside the store (`<root>/state`). It names
/// the store's own resolved path, so a copy elsewhere proves nothing.
pub const DEV_MARKER: &str = ".cadence-dev";
/// The name `cadence dev up` uses when none is given.
pub(super) const DEFAULT_NAME: &str = "dev";
pub(super) const PROFILE_PREFIX: &str = "sandbox:";
/// The production board's port — never a sandbox's.
const PRODUCTION_UI_PORT: u16 = 3010;
const PORTS: std::ops::RangeInclusive<u16> = 3110..=3199;
/// The operator's explicit opt-in for an overridable global write.
pub const ALLOW_GLOBAL_ENV: &str = "CADENCE_SANDBOX_ALLOW_GLOBAL";

#[derive(Subcommand)]
pub enum DevAction {
    /// Create (or reuse) the dev Cadence and start its daemon and board:
    /// its own state dir, tracker and a free port in 3110-3199, plus a
    /// durable dev marker in the new store. Prints the paths, URL and
    /// env file as JSON.
    Up {
        /// Name: [a-z0-9][a-z0-9-]{0,31} [default: dev].
        name: Option<String>,
        /// The same, as a flag.
        #[arg(
            long = "name",
            id = "name_flag",
            value_name = "NAME",
            conflicts_with = "name"
        )]
        name_flag: Option<String>,
        /// Board port [default: the sandbox's last port, else the first
        /// free one in 3110-3199]. 3010 is refused.
        #[arg(long)]
        port: Option<u16>,
        /// Start the daemon and board from this binary instead of the
        /// invoking one.
        #[arg(long, value_name = "PATH")]
        build: Option<PathBuf>,
    },
    /// Restart the dev daemon and board from a local binary: no rollout
    /// lease, no attestation, no backup. Refused unless the store holds
    /// the dev marker and sits under the sandbox base; nothing is
    /// stopped or started when refused.
    Reload {
        /// The dev Cadence to reload [default: the store this shell
        /// points at (`CADENCE_STATE_DIR` / `--state-dir`)].
        #[arg(long)]
        name: Option<String>,
        /// The binary to start [default: the newest of the repo's
        /// `target/release/cadence` and `target/debug/cadence`].
        #[arg(long, value_name = "PATH")]
        build: Option<PathBuf>,
    },
    /// Print the export lines, for `eval "$(cadence dev env)"`.
    Env { name: Option<String> },
    /// Stop the board and daemon; the files stay.
    Down { name: Option<String> },
    /// Show whether the dev Cadence is running, and its port.
    Status { name: Option<String> },
    /// Stop the sandbox, then delete its root — only a directory under
    /// the sandbox base that holds this sandbox's marker.
    Reset { name: String },
    /// List the sandboxes under the base with running status.
    #[command(visible_alias = "list")]
    Ls,
    /// Point this sandbox at real AgenticOS and wire one app.
    Agenticos {
        #[command(subcommand)]
        action: AgenticosAction,
    },
}

#[derive(Subcommand)]
pub enum AgenticosAction {
    /// Write the sandbox provider profile and 0600 credentials.
    ///
    /// `--token-dir` must contain `send.token` (`publish.send`) and either
    /// `provider.token` (`provider.read` + `provider.draft`) or
    /// `read.token`; `draft.token` is optional and defaults to the read
    /// credential.
    Setup {
        /// The dev Cadence [default: `CADENCE_PROFILE`, else `dev`].
        #[arg(long)]
        name: Option<String>,
        /// AgenticOS API origin (no path).
        #[arg(long, default_value = "https://api-v2.agenticos.hk")]
        origin: String,
        /// Exact company workspace account, `ws_<uuid>`.
        #[arg(long)]
        workspace: String,
        /// Reviewed external-provider manifest pin.
        #[arg(long, default_value = "agenticos-external-provider-tools@4")]
        pin: String,
        /// Directory holding provider.token (or read.token) and send.token.
        #[arg(long)]
        token_dir: PathBuf,
    },
    /// Install one app and bind its source/image/writer/publication slots.
    Bind {
        /// The dev Cadence [default: `CADENCE_PROFILE`, else `dev`].
        #[arg(long)]
        name: Option<String>,
        /// App bundle root (`app.md` at the top level).
        #[arg(long, default_value = "app")]
        bundle: PathBuf,
        /// Context label to create (or reuse).
        #[arg(long, default_value = "Default")]
        context: String,
        /// Connected Instagram destination; the first live row when omitted.
        #[arg(long)]
        destination_id: Option<String>,
        /// IANA timezone recorded on the publication binding.
        #[arg(long, default_value = "UTC")]
        timezone: String,
        /// Do not set the publication destination or sender.
        #[arg(long)]
        no_publish: bool,
    },
    /// Approve every awaiting run and waiting effect for one installation.
    ///
    /// Sandbox-only: it refuses a state directory that is not a dev store.
    /// Each approval uses the row's exact snapshot or effect digest.
    Approve {
        /// The dev Cadence [default: `CADENCE_PROFILE`, else `dev`].
        #[arg(long)]
        name: Option<String>,
        /// Installation ID to clear.
        #[arg(long)]
        install_id: String,
        /// Optional exact context.
        #[arg(long)]
        context_id: Option<String>,
        /// List the candidates without approving.
        #[arg(long)]
        dry_run: bool,
    },
}

/// `cadence dev …`. `state_dir` is the store this shell points at; it
/// names the default target of `reload`, `env`, `down` and `status`.
pub fn run_cli(state_dir: &Path, action: &DevAction) -> Result<i32> {
    let out = match action {
        DevAction::Up {
            name,
            name_flag,
            port,
            build,
        } => {
            let name = name
                .as_deref()
                .or(name_flag.as_deref())
                .unwrap_or(DEFAULT_NAME);
            let exe = match build {
                Some(path) => runnable(path)?,
                None => running_exe()?,
            };
            up(&Sandbox::open(name)?, *port, &exe)?
        }
        DevAction::Reload { name, build } => reload(state_dir, name.as_deref(), build.as_deref())?,
        DevAction::Env { name } => {
            let sb = target(state_dir, name.as_deref())?;
            refuse_production_readonly(&sb)?;
            let marker = require_marker(&sb)?;
            let allow = marker["allow_global"].as_bool() == Some(true);
            print!("{}", env_lines(&sb, persisted_port(&sb.state_dir()), allow));
            return Ok(0);
        }
        DevAction::Down { name } => {
            let sb = target(state_dir, name.as_deref())?;
            refuse_production(&sb)?;
            require_marker(&sb)?;
            down(&sb)?
        }
        DevAction::Status { name } => {
            let sb = target(state_dir, name.as_deref())?;
            refuse_production_readonly(&sb)?;
            require_marker(&sb)?;
            status(&sb)
        }
        DevAction::Reset { name } => reset(&Sandbox::open(name)?)?,
        DevAction::Ls => ls()?,
        DevAction::Agenticos { action } => run_agenticos(state_dir, action)?,
    };
    println!("{}", crate::output::json_text(&out).unwrap_or_default());
    Ok(0)
}

// ---------- profile gating ----------

/// The sandbox name when `CADENCE_PROFILE=sandbox:<name>` — `None` for
/// production.
pub fn profile() -> Option<String> {
    parse_profile(std::env::var("CADENCE_PROFILE").ok().as_deref())
}

fn parse_profile(raw: Option<&str>) -> Option<String> {
    raw?.strip_prefix(PROFILE_PREFIX).map(str::to_string)
}

/// The selected sandbox home, or `None` only when no sandbox profile is set.
/// A stale or invalid profile refuses rather than selecting the host's home.
pub fn active_home() -> Result<Option<PathBuf>> {
    pinned_home(|name| std::env::var(name).ok())
}

/// The sandbox home an instance is pinned to, from the instance's own
/// variables (a daemon's captured provider environment), for the one caller
/// that must not fall back: a daemon binds an upload workspace to it.
/// `Ok(None)` means no sandbox profile is set. A profile that is set but
/// resolves to no valid root — a missing marker, a marker naming another
/// sandbox, a base that cannot be named — is an error, never the host's
/// own home.
pub fn pinned_home(lookup: impl Fn(&str) -> Option<String>) -> Result<Option<PathBuf>> {
    let Some(name) = parse_profile(lookup("CADENCE_PROFILE").as_deref()) else {
        return Ok(None);
    };
    validate_name(&name)?;
    let base = base_dir_with(&lookup)?;
    let sb = Sandbox {
        root: base.join(&name),
        name: name.clone(),
        base,
    };
    match home_of(sb)? {
        Some(root) => Ok(Some(root)),
        None => Err(Error::rejected(format!(
            "CADENCE_PROFILE selects the sandbox '{name}', but no sandbox root with a marker \
             naming it exists under the sandbox base — refusing to fall back to the host's \
             own home; run `cadence dev up --name {name}` or unset CADENCE_PROFILE"
        ))),
    }
}

fn home_of(sb: Sandbox) -> Result<Option<PathBuf>> {
    let name = sb.name.clone();
    // The marker must name this sandbox: a copy of another sandbox's
    // marker is not a home for this profile.
    let Some(marker) = read_marker(&sb)? else {
        return Ok(None);
    };
    if marker["name"].as_str() != Some(name.as_str()) {
        return Ok(None);
    }
    // The home this profile selects must not be a live installation. The
    // marker is hand-writable, so a planted `{name}` beside a real
    // `CADENCE_HOME` would otherwise point credential and vault reads at
    // that install while the store ownership check only saw some other
    // state dir. Fail closed instead of falling back to the environment:
    // the environment is what the marker was trying to overrule.
    refuse_home_overlap(&sb)?;
    Ok(Some(sb.root))
}

/// Refuse a sandbox home that is, contains or sits inside a live dir. An
/// export or `CADENCE_HOME` that names this very root is the sandbox
/// claiming itself and is exempt; anything else that overlaps is a real
/// installation and refuses. Stricter than the store guard on purpose:
/// the resolver consults this before every home-derived path.
fn refuse_home_overlap(sb: &Sandbox) -> Result<()> {
    let root = resolved(&sb.root);
    for (label, dir) in production_dirs(sb, true)? {
        let live = resolved(&dir);
        // A sandbox's own children export its state and tracker, which
        // sit strictly inside its root; those are the sandbox itself. A
        // `CADENCE_HOME` is never exempt: it names a real installation
        // even when that installation sits inside the candidate root. An
        // equal exported path is not exempt either.
        let exported = label.starts_with("the exported ");
        if exported && live != root && live.starts_with(&root) {
            continue;
        }
        if root.starts_with(&live) || live.starts_with(&root) {
            return Err(Error::rejected(format!(
                "sandbox '{}' at {} overlaps {label} {} — refusing to use it as the home; \
                 point CADENCE_SANDBOX_ROOT at a scratch dir",
                sb.name,
                sb.root.display(),
                dir.display()
            )));
        }
    }
    Ok(())
}

/// Refuse `what` — a write to state shared by the whole host — under a
/// sandbox profile.
pub fn refuse_global(what: &str) -> Result<()> {
    global_gate(profile().as_deref(), None, what)
}

/// `refuse_global`, with both the exact environment opt-in and the
/// matching sandbox's persisted grant. A shell override cannot grant
/// authority that `sandbox up` did not record.
pub fn refuse_global_unless_allowed(what: &str) -> Result<()> {
    let profile = profile();
    let mut allowed = std::env::var(ALLOW_GLOBAL_ENV).is_ok_and(|v| v == "1");
    if allowed {
        if let Some(name) = profile.as_deref() {
            let sb = Sandbox::open(name)?;
            refuse_production_readonly(&sb)?;
            let marker = require_marker(&sb)?;
            allowed = marker["allow_global"].as_bool() == Some(true);
        }
    }
    global_gate(profile.as_deref(), Some(allowed), what)
}

/// `allowed: None` — not overridable.
fn global_gate(profile: Option<&str>, allowed: Option<bool>, what: &str) -> Result<()> {
    let Some(name) = profile else {
        return Ok(());
    };
    match allowed {
        Some(true) => Ok(()),
        // The opt-in must reach the sandbox's daemon, which does the
        // write — so it is a restart, not a variable in this shell.
        Some(false) => Err(Error::rejected(format!(
            "{what} is global to this host — refused under \
             CADENCE_PROFILE={PROFILE_PREFIX}{name}; to allow it, restart the \
             dev instance with the opt-in: `cadence dev down {name}` then \
             `{ALLOW_GLOBAL_ENV}=1 cadence dev up {name}`"
        ))),
        None => Err(Error::rejected(format!(
            "{what} is global to this host — refused under \
             CADENCE_PROFILE={PROFILE_PREFIX}{name}; a sandbox never touches it, run it \
             against production from a shell without the sandbox env"
        ))),
    }
}

// ---------- layout ----------

/// Where sandbox roots live: `$CADENCE_SANDBOX_ROOT`, else
/// `$XDG_STATE_HOME/cadence-sandbox`, else
/// `~/.local/state/cadence-sandbox`. Always a plain absolute path: a
/// relative one follows the cwd, and a `..` would land somewhere other
/// than the path the production guard compares.
pub fn base_dir() -> Result<PathBuf> {
    base_dir_with(|name| std::env::var(name).ok())
}

/// [`base_dir`] over a caller-supplied variable source — a daemon's captured
/// provider environment rather than the process's own.
fn base_dir_with(lookup: impl Fn(&str) -> Option<String>) -> Result<PathBuf> {
    let var = |name: &str| {
        lookup(name)
            .filter(|d| !d.is_empty())
            .map(std::ffi::OsString::from)
    };
    let (source, base) = if let Some(dir) = var("CADENCE_SANDBOX_ROOT") {
        ("CADENCE_SANDBOX_ROOT", PathBuf::from(dir))
    } else if let Some(dir) = var("XDG_STATE_HOME") {
        ("XDG_STATE_HOME", PathBuf::from(dir).join("cadence-sandbox"))
    } else {
        let home = var("HOME")
            .ok_or_else(|| Error::rejected("HOME is not set — export CADENCE_SANDBOX_ROOT"))?;
        (
            "HOME",
            PathBuf::from(home).join(".local/state/cadence-sandbox"),
        )
    };
    let plain = base.is_absolute()
        && !base
            .components()
            .any(|c| matches!(c, Component::CurDir | Component::ParentDir));
    if !plain {
        return Err(Error::rejected(format!(
            "sandbox base {} (from {source}) must be an absolute path with no \
             `.` or `..` — export CADENCE_SANDBOX_ROOT as one",
            base.display()
        )));
    }
    Ok(base)
}

pub(super) struct Sandbox {
    pub(super) name: String,
    pub(super) base: PathBuf,
    pub(super) root: PathBuf,
}

impl Sandbox {
    pub(super) fn open(name: &str) -> Result<Self> {
        validate_name(name)?;
        let base = base_dir()?;
        Ok(Self {
            name: name.to_string(),
            root: base.join(name),
            base,
        })
    }
    pub(super) fn state_dir(&self) -> PathBuf {
        self.root.join("state")
    }
    pub(super) fn pm_dir(&self) -> PathBuf {
        self.root.join("pm")
    }
    /// The sandbox's own `XDG_CONFIG_HOME` — hosted config and
    /// credentials stay inside the sandbox, never the caller's.
    pub(super) fn config_dir(&self) -> PathBuf {
        self.root.join("config")
    }
    pub(super) fn env_file(&self) -> PathBuf {
        self.root.join("sandbox.env")
    }
    pub(super) fn marker(&self) -> PathBuf {
        self.root.join(MARKER)
    }
    pub(super) fn dev_marker(&self) -> PathBuf {
        self.state_dir().join(DEV_MARKER)
    }
    /// The sandbox a state dir is the `state` of, by layout alone
    /// (`<base>/<name>/state`) — nothing is trusted until the callers'
    /// checks pass.
    pub(super) fn from_state_dir(state_dir: &Path) -> Option<Self> {
        if state_dir.file_name().and_then(|n| n.to_str()) != Some("state") {
            return None;
        }
        let root = state_dir.parent()?;
        let name = root.file_name()?.to_str()?.to_string();
        Some(Self {
            name,
            base: root.parent()?.to_path_buf(),
            root: root.to_path_buf(),
        })
    }
    pub(super) fn profile(&self) -> String {
        format!("{PROFILE_PREFIX}{}", self.name)
    }
}

/// `[a-z0-9][a-z0-9-]{0,31}` — safe as one path segment and in a
/// profile value.
pub(super) fn validate_name(name: &str) -> Result<()> {
    let ok = (1..=32).contains(&name.len())
        && name
            .bytes()
            .enumerate()
            .all(|(i, b)| b.is_ascii_lowercase() || b.is_ascii_digit() || (i > 0 && b == b'-'));
    if ok {
        Ok(())
    } else {
        Err(Error::rejected(format!(
            "sandbox name '{name}' must match [a-z0-9][a-z0-9-]{{0,31}} — \
             e.g. `cadence dev up smoke`"
        )))
    }
}

/// The sandbox a verb acts on: `name` when given, else the one this
/// shell's state dir belongs to, else `dev`.
fn target(state_dir: &Path, name: Option<&str>) -> Result<Sandbox> {
    match name {
        Some(name) => Sandbox::open(name),
        None => match Sandbox::from_state_dir(state_dir) {
            Some(sb) if sb.marker().exists() => {
                validate_name(&sb.name)?;
                Ok(sb)
            }
            _ => Sandbox::open(DEFAULT_NAME),
        },
    }
}

// ---------- port ----------

/// A cooperating test suite fences board ports with an exclusive
/// `flock` on `<dir>/<port>.lock` — `tests/setup.rs` leases 3110-3199
/// there. Without it the free pick probes bindability only, and a port
/// a test just leased — probe-bound, then released — can be stolen in
/// the gap before its `ui run` binds; the thief then answers the
/// test's requests. When the env names a dir the pick skips fenced
/// ports, and the fence `choose_port` returns is held until `up`'s
/// `ui start` has bound — neither side can take the other's port in
/// its pick-to-bind window. Test-only: unset outside the suite.
///
/// The fence outlives that window only if a suite member keeps it: a
/// sandbox goes on claiming its port in `state/ui.json` after `up`
/// returns, and the port is free and unfenced the moment `down` kills
/// the board. A holder records whose claim it protects by writing
/// `sandbox:<name>` into the lock file — [`port_claim`] — so a later
/// `up` can tell "fenced for me" from "fenced by another test".
pub const TEST_PORT_LOCK_DIR: &str = "CADENCE_TEST_PORT_LOCK_DIR";

/// The lease dir [`TEST_PORT_LOCK_DIR`] names — created when absent
/// so the fence file can be opened in it.
pub(super) fn port_lock_dir() -> Option<PathBuf> {
    let dir = std::env::var_os(TEST_PORT_LOCK_DIR).map(PathBuf::from)?;
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// `Ok(Some(f))` holds the port's lease until `f` drops; `Ok(None)`
/// when no lease dir is configured; `Err` when the lock file cannot be
/// opened or a cooperating process already holds the port's lease —
/// either way the port is not ours to take.
fn fenced_lease(lock_dir: &Option<PathBuf>, port: u16) -> std::io::Result<Option<std::fs::File>> {
    let Some(dir) = lock_dir else {
        return Ok(None);
    };
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(format!("{port}.lock")))?;
    crate::fd_fs::flock_exclusive_nonblocking(&lock)?;
    Ok(Some(lock))
}

/// What the holder of a port's fence writes into its lock file while
/// it protects `name`'s claim — see [`TEST_PORT_LOCK_DIR`]. `up`
/// writes it when it fences; a suite member that keeps the fence
/// across `down` writes it too, and a later `up` for the same sandbox
/// reads it to know the hold is for its own claim.
pub fn port_claim(name: &str) -> String {
    format!("sandbox:{name}")
}

/// `true` when the port's fence is already held for this sandbox —
/// [`fenced_lease`] lost the `flock`, and the lock file says the
/// holder protects this sandbox's claim. `false` for no lock dir, an
/// unreadable file, or a foreign claim — either way the port is not
/// ours to take.
fn claim_held(lock_dir: &Option<PathBuf>, port: u16, sb: &Sandbox) -> bool {
    let Some(dir) = lock_dir else {
        return false;
    };
    std::fs::read_to_string(dir.join(format!("{port}.lock")))
        .is_ok_and(|text| text.trim() == port_claim(&sb.name))
}

fn bindable(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok()
}

/// The port `ui.json` under `state_dir` records.
pub(super) fn persisted_port(state_dir: &Path) -> Option<u16> {
    let text = std::fs::read_to_string(state_dir.join("ui.json")).ok()?;
    let opts: Value = serde_json::from_str(&text).ok()?;
    opts["port"].as_u64().and_then(|p| u16::try_from(p).ok())
}

/// `--port` when given, else the sandbox's own last port, else the
/// first bindable port in 3110-3199 that no other sandbox records and
/// no lease fences. 3010 is production's in every case. The returned
/// lease (when a lock dir is configured) is held until the caller
/// drops it — `up` keeps it until the board has bound.
pub(super) fn choose_port(
    sb: &Sandbox,
    wanted: Option<u16>,
    lock_dir: &Option<PathBuf>,
) -> Result<(u16, Option<std::fs::File>)> {
    choose_port_skip(sb, wanted, lock_dir, &[])
}

/// `choose_port` plus ports the caller already proved unusable — `up`'s
/// bind-collision retry must not re-pick a candidate whose own child
/// just died `AddrInUse`, and must not be pointed back at the failed
/// port's own `ui.json` record (a fresh allocation's persisted port is
/// the failed candidate's, not an established claim).
pub(super) fn choose_port_skip(
    sb: &Sandbox,
    wanted: Option<u16>,
    lock_dir: &Option<PathBuf>,
    skip: &[u16],
) -> Result<(u16, Option<std::fs::File>)> {
    let state = sb.state_dir();
    let running = crate::ui::detached_pid(&state)
        .is_some()
        .then(|| persisted_port(&state))
        .flatten();
    // Where the port came from decides the hint when it cannot be used:
    // only a `--port` the caller typed can be "omitted".
    let (port, flag, mut fence) = match (wanted, running) {
        (Some(p), Some(r)) if p != r => {
            return Err(Error::rejected(format!(
                "sandbox '{}' board is running on port {r} — \
                 `cadence dev down {}` first to move it",
                sb.name, sb.name
            )))
        }
        (Some(p), _) => (p, true, None),
        (None, Some(r)) => (r, false, None),
        (None, None) => {
            // A `ui.json` port this `up` already proved a failed
            // bind is a skipped candidate, not an established claim.
            let persisted = persisted_port(&state).filter(|p| !skip.contains(p));
            match persisted {
                Some(p) => (p, false, None),
                None => {
                    let taken = sandbox_roots(&sb.base)
                        .iter()
                        .filter_map(|root| persisted_port(&root.join("state")))
                        .collect::<Vec<_>>();
                    let mut free = None;
                    for port in PORTS {
                        if taken.contains(&port) || skip.contains(&port) {
                            continue;
                        }
                        let Ok(lease) = fenced_lease(lock_dir, port) else {
                            continue;
                        };
                        if bindable(port) {
                            free = Some((port, lease));
                            break;
                        }
                    }
                    match free {
                        Some((p, lease)) => (p, false, lease),
                        None => {
                            return Err(Error::rejected(
                                "no free port in 3110-3199 — pass `--port <n>`",
                            ))
                        }
                    }
                }
            }
        }
    };
    let hint = if flag {
        "pass another `--port` or omit it"
    } else {
        "it is this sandbox's last port (state/ui.json); free it or pass \
         `--port <n>` to move the board"
    };
    if port == PRODUCTION_UI_PORT {
        return Err(Error::rejected(format!(
            "port {PRODUCTION_UI_PORT} is the production board — {hint}"
        )));
    }
    if running.is_none() {
        if fence.is_none() {
            match fenced_lease(lock_dir, port) {
                Ok(lease) => fence = lease,
                // A suite member may hold the fence for this sandbox's
                // own claim — its hold covers the bind, so no lease.
                Err(_) if claim_held(lock_dir, port, sb) => {}
                Err(_) => {
                    // The holder may have gone between the `flock`
                    // and the claim read — take the lease if it did.
                    fence = fenced_lease(lock_dir, port).map_err(|_| {
                        Error::rejected(format!("port {port} is in use on 127.0.0.1 — {hint}"))
                    })?;
                }
            }
        }
        if !bindable(port) {
            return Err(Error::rejected(format!(
                "port {port} is in use on 127.0.0.1 — {hint}"
            )));
        }
        if let Some(lease) = &fence {
            use std::io::Write;
            let mut lease = lease;
            let _ = lease.set_len(0);
            let _ = lease.write_all(port_claim(&sb.name).as_bytes());
        }
    }
    Ok((port, fence))
}

/// Under a sandbox profile, refuse the production board's port — the
/// default a board without a persisted port would otherwise take.
pub fn refuse_production_port(port: u16) -> Result<()> {
    production_port_gate(profile().as_deref(), port)
}

fn production_port_gate(profile: Option<&str>, port: u16) -> Result<()> {
    match profile {
        Some(name) if port == PRODUCTION_UI_PORT => Err(Error::rejected(format!(
            "port {PRODUCTION_UI_PORT} is the production board — refused under \
             CADENCE_PROFILE={PROFILE_PREFIX}{name}; pass `--port <n>`, or \
             `cadence dev up {name}` picks a free one"
        ))),
        _ => Ok(()),
    }
}

// ---------- verbs ----------

/// The command that stops a sandbox's persisted tailnet share under the grant.
pub(super) fn share_stop_command(sb: &Sandbox) -> String {
    use crate::printed_command::{command, Part};
    let state_dir = sb.state_dir();
    command(&[
        Part::Fixed(ALLOW_GLOBAL_ENV),
        Part::Fixed("=1 cadence --state-dir "),
        Part::Path(&state_dir),
        Part::Fixed(" ui tailscale stop"),
    ])
}

/// Single-quoted for `sh`.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

pub(super) fn env_lines(sb: &Sandbox, port: Option<u16>, allow_global: bool) -> String {
    // A revoked grant must not linger in an eval'd shell: unset it.
    let unset = if allow_global {
        "CADENCE_ALIAS CADENCE_ROLLOUT_AS"
    } else {
        "CADENCE_ALIAS CADENCE_ROLLOUT_AS CADENCE_SANDBOX_ALLOW_GLOBAL"
    };
    let mut text = format!(
        "# cadence dev {name} — `eval \"$(cadence dev env {name})\"`\n\
         unset {unset}\n\
         export XDG_CONFIG_HOME={config}\n\
         export CADENCE_STATE_DIR={state}\n\
         export CADENCE_PM_DIR={pm}\n\
         export CADENCE_PROFILE={profile}\n\
         export CADENCE_SANDBOX_ROOT={base}\n",
        name = sb.name,
        unset = unset,
        config = sh_quote(&sb.config_dir().to_string_lossy()),
        state = sh_quote(&sb.state_dir().to_string_lossy()),
        pm = sh_quote(&sb.pm_dir().to_string_lossy()),
        profile = sh_quote(&sb.profile()),
        base = sh_quote(&sb.base.to_string_lossy()),
    );
    if let Ok(Some(profile)) = provider::load(&sb.root) {
        text.push_str(&profile.env_exports(&sb.root));
    }
    if allow_global {
        text.push_str(&format!("export {ALLOW_GLOBAL_ENV}=1\n"));
    }
    if let Some(port) = port {
        text.push_str(&format!(
            "# board: http://127.0.0.1:{port} (persisted in state/ui.json)\n"
        ));
    }
    text
}

/// `<exe> --state-dir <state> <args>` inside the sandbox env. A
/// sandbox never runs as the caller's pane identity or rollout holder.
/// The caller's own grant: `CADENCE_SANDBOX_ALLOW_GLOBAL=1` in this env.
pub(super) fn env_grant() -> bool {
    std::env::var(ALLOW_GLOBAL_ENV).is_ok_and(|v| v == "1")
}

/// `grant` is passed to the child, never read off our own env here, so a
/// verb that must use the recorded grant (`reload`) cannot be fooled by —
/// or have to rewrite — the caller's env.
fn child(sb: &Sandbox, exe: &Path, args: &[&str], grant: bool) -> Command {
    let mut cmd = Command::new(exe);
    cmd.arg("--state-dir")
        .arg(sb.state_dir())
        .args(args)
        // CAD-1922: the sandbox is its own home through the profile the
        // resolver maps to this root, so the caller's CADENCE_HOME (a
        // consolidated install, a system install) never leaks its vault,
        // repos or workspace in. It is removed rather than shadowed: the
        // overlap guard reads it as production evidence.
        .env_remove("CADENCE_HOME")
        .env("XDG_CONFIG_HOME", sb.config_dir())
        .env("CADENCE_STATE_DIR", sb.state_dir())
        .env("CADENCE_PM_DIR", sb.pm_dir())
        .env("CADENCE_PROFILE", sb.profile())
        // The dev gate compares the store with the sandbox base: pin the
        // base the children (and the daemon) see to the one `up` used.
        .env("CADENCE_SANDBOX_ROOT", &sb.base)
        .env_remove("CADENCE_ALIAS")
        .env_remove("CADENCE_ROLLOUT_AS")
        .stdin(Stdio::null());
    // Children get exactly the grant `up` records: `1` or nothing.
    if grant {
        cmd.env(ALLOW_GLOBAL_ENV, "1");
    } else {
        cmd.env_remove(ALLOW_GLOBAL_ENV);
    }
    cmd
}

/// Run an exit-only child verb; successful output is deliberately ignored.
pub(super) fn run_child(sb: &Sandbox, exe: &Path, args: &[&str], grant: bool) -> Result<()> {
    run_child_output(sb, exe, args, grant, &[]).map(|_| ())
}

/// Startup commands must report a usable state, not merely exit successfully.
pub(super) fn run_child_state(
    sb: &Sandbox,
    exe: &Path,
    args: &[&str],
    grant: bool,
    env: &[(String, String)],
) -> Result<String> {
    #[derive(serde::Deserialize)]
    struct ChildState {
        state: String,
    }

    let output = run_child_output(sb, exe, args, grant, env)?;
    // Struct decoding also accepts positional arrays; this protocol needs an object.
    let start = output
        .iter()
        .position(|byte| !matches!(*byte, b' ' | b'\n' | b'\r' | b'\t'))
        .unwrap_or(output.len());
    let output = &output[start..];
    if output.first() != Some(&b'{') {
        return Err(Error::rejected(format!(
            "`cadence {}` in dev '{}' returned invalid startup state: expected a JSON object",
            args.join(" "),
            sb.name
        )));
    }
    let response: ChildState = serde_json::from_slice(output).map_err(|error| {
        Error::rejected(format!(
            "`cadence {}` in dev '{}' returned invalid startup state: {error}",
            args.join(" "),
            sb.name
        ))
    })?;
    if response.state.trim().is_empty() {
        return Err(Error::rejected(format!(
            "`cadence {}` in dev '{}' returned an empty startup state",
            args.join(" "),
            sb.name
        )));
    }
    Ok(response.state)
}

/// Run a child with its own environment and retain stdout for state consumers.
/// `up` passes only the board retry's remaining budget, without changing this
/// process's environment or another child's.
fn run_child_output(
    sb: &Sandbox,
    exe: &Path,
    args: &[&str],
    grant: bool,
    env: &[(String, String)],
) -> Result<Vec<u8>> {
    let mut cmd = child(sb, exe, args, grant);
    match provider::load(&sb.root) {
        Ok(Some(profile)) => profile.apply_env(&mut cmd, &sb.root),
        Ok(None) => {}
        // A broken profile must not make `down` or `reload` unable to reach
        // the sandbox. Startup (`up`) validates it before any child starts.
        Err(error) => eprintln!("dev provider profile ignored: {error}"),
    }
    for (key, value) in env {
        cmd.env(key, value);
    }
    let out = crate::reaper::output(&mut cmd)?;
    if !out.status.success() {
        // The child's own error frame is typed: preserve its `kind`,
        // never reclassify from the message text. Only the one kind `up`
        // retries — a verified own-child `AddrInUse` — becomes the
        // distinct variant; every other kind is the ordinary wrap.
        let detail = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let kind = serde_json::from_str::<Value>(&detail)
            .ok()
            .and_then(|v| v["kind"].as_str().map(str::to_string));
        let what = format!(
            "`cadence {}` in dev '{}' failed: {} — see {}/*.log; \
             `cadence dev down {}` stops what did start, \
             `cadence dev reset {}` starts the dev instance over",
            args.join(" "),
            sb.name,
            detail,
            sb.state_dir().display(),
            sb.name,
            sb.name
        );
        return Err(match kind.as_deref() {
            Some("ui_bind_in_use") => Error::ui_bind_in_use(what),
            _ => Error::rejected(what),
        });
    }
    Ok(out.stdout)
}

/// `sun_path` holds 108 bytes including the NUL — a longer socket path
/// fails only inside the detached daemon, so `up` checks it first.
pub(super) const SOCKET_PATH_MAX: usize = 107;

/// One `up` at a time per sandbox: the grant is recorded before the
/// children start, and a concurrent caller must wait to see that
/// marker — an unlocked window let two `up`s with opposite grants both
/// pass the change check, leaving the winner's live processes under a
/// marker the loser overwrote.
pub(super) fn up_lock(sb: &Sandbox) -> Result<std::fs::File> {
    std::fs::create_dir_all(&sb.base).map_err(|e| {
        Error::rejected(format!(
            "cannot create sandbox base {}: {e}",
            sb.base.display()
        ))
    })?;
    let path = sb.base.join(format!(".up-{}.lock", sb.name));
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| Error::rejected(format!("cannot open {}: {e}", path.display())))?;
    if let Err(e) = crate::fd_fs::flock_exclusive(&lock) {
        return Err(Error::rejected(format!(
            "cannot lock {}: {}",
            path.display(),
            e
        )));
    }
    Ok(lock)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "sandbox/cad1922_acceptance_20261103.rs"]
mod cad1922_acceptance_20261103;

#[cfg(test)]
mod agenticos_approve_tests;
