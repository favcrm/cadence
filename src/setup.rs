//! `cadence setup` — the idempotent first run (CAD-312).
//!
//! Setup is a list of [`Check`]s run in order. Each check has three
//! parts: `detect` (read only), an optional `apply`, and `fix` (the
//! command an operator can copy and paste). The runner is the only
//! place that decides what happens:
//!
//! - present → `ok` ("already present"); `apply` is never called, so an
//!   existing install is never re-initialised;
//! - absent with an `apply` → run it, detect again → `created` (or
//!   `started` when its state already existed — a stopped daemon or
//!   board), or `failed` when the check still does not pass;
//! - absent without an `apply`, or absent but the operator's to create
//!   (`Found::Manual`) → `missing` plus the fix;
//! - broken → `failed` plus the fix; unknown → `unknown` plus the fix.
//!
//! A check whose prerequisite (`needs`) is not `ok`/`created` is not
//! applied. A new check (platforms, vault) is one more entry in
//! [`checks`], not a new branch.
//!
//! Setup reuses the verbs that already exist: the state dir resolver,
//! `Pm::init` (`issue init`), `skill::sync`, `client::daemon_start_as`
//! (`daemon start`, which reports `already_running` rather than start a
//! second daemon on a state dir) and `ui start`. Under a CAD-310
//! sandbox profile the skill is never written into `$HOME`; an
//! installed skill that differs from this binary is reported, never
//! rewritten; a tailnet-shared board is never restarted (that would
//! re-run `tailscale serve`).
//!
//! Provider CLIs are detected with their version and a sign-in signal
//! that is cheap and never a secret — see [`PROVIDERS`]. Setup never
//! reads a credential file (only whether it exists) and never prints
//! the output of a status command, only its exit code.
//!
//! | CLI | version | sign-in signal |
//! |---|---|---|
//! | `claude` | `claude --version` | `claude auth status` exit code |
//! | `codex` | `codex --version` | `codex login status` exit code |
//! | `cursor-agent` | `cursor-agent --version` | `$XDG_CONFIG_HOME/cursor/auth.json` exists (`cursor-agent status` exits 0 signed out) |
//! | `devin` | `devin --version` | `$XDG_DATA_HOME/devin/credentials.toml` exists (`devin auth status` exits 0 signed out) |
//! | `pi` | `pi --version` | `$PI_CODING_AGENT_DIR/auth.json` (default `~/.pi/agent`) exists; `pi auth` can print or refresh credentials, so it is not run |
//!
//! A probe that does not answer within 10 s is `unknown`. A
//! login held only in an API-key environment variable is not inspected
//! and reads as not signed in.
//!
//! The board's `/setup` page (CAD-327) runs the same list through
//! [`board_detect`]: detect only — [`detect_checks`] never calls an
//! `apply` — with the `ui` check answered by the serving board and each
//! provider probe bounded by [`BOARD_PROBE_TIMEOUT`]. Its master step
//! (CAD-448) also gets [`MasterOffer`]s — the providers `master start`
//! accepts ([`crate::master::PROVIDERS`]), each ready one with its exact
//! `master start --provider <bin>` command — and the `master_login`
//! check reports the master's own Claude login (CAD-439's separate
//! `CLAUDE_CONFIG_DIR`), never the operator's.
//!
//! Hooks for work in other lanes: the single-use operator login link
//! is CAD-313 ([`login_link`] returns `None` until its `cadence ui
//! login` lands), and the master agent's files and bootstrap are
//! CAD-339 (`cadence master start`) — setup only reports them.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use serde_json::json;

use crate::client;
use crate::error::{Error, Result};

#[path = "setup/handover.rs"]
mod handover;
#[path = "setup/plan_offer.rs"]
mod plan_offer;
#[path = "setup/provider.rs"]
mod provider;

#[cfg(test)]
use handover::saved_logins_in;
pub use handover::{
    billing_offer, saved_hosted_logins, Handover, OfferRead, PlanFact, PlanState, SavedLogins,
    SignInFact, LIVE_INSTRUCTION, SCOPE_HOSTED, SCOPE_LOCAL,
};
pub use plan_offer::plan_fact;
use provider::{confinement, login_check, master_check, master_login_check, provider_check};
pub use provider::{login_link, Provider, SignIn, PROVIDERS};
#[cfg(test)]
use provider::{signed_in, version, version_token};

/// `sun_path` holds 108 bytes including the NUL.
const SOCKET_PATH_MAX: usize = 107;
/// The board port `ui start` takes when nothing else is persisted.
const DEFAULT_UI_PORT: u16 = 3010;
/// Bound on each provider probe (`--version`, a status subcommand).
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// Bound on the daemon `health` probe.
const HEALTH_TIMEOUT: Duration = Duration::from_secs(5);

/// What `detect` saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Present(String),
    Absent(String),
    Unknown(String),
    /// Present but unusable — never repaired by `apply`. `fix`
    /// overrides the check's own fix when the cause needs another one.
    Broken {
        detail: String,
        fix: Option<String>,
    },
    /// Absent, but only the operator may create it — `missing`, never
    /// applied. `fix` is exactly this one (`None`: no command exists).
    Manual {
        detail: String,
        fix: Option<String>,
    },
}

impl Found {
    fn broken(detail: impl Into<String>) -> Self {
        Found::Broken {
            detail: detail.into(),
            fix: None,
        }
    }
    fn detail(&self) -> &str {
        match self {
            Found::Present(d) | Found::Absent(d) | Found::Unknown(d) => d,
            Found::Broken { detail, .. } | Found::Manual { detail, .. } => detail,
        }
    }
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Created,
    /// Applied over state that already existed — a stopped daemon or
    /// board started again, not a new install.
    Started,
    Missing,
    Failed,
    Unknown,
}

impl Status {
    fn ready(self) -> bool {
        matches!(self, Status::Ok | Status::Created | Status::Started)
    }
    fn label(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Created => "created",
            Status::Started => "started",
            Status::Missing => "missing",
            Status::Failed => "failed",
            Status::Unknown => "unknown",
        }
    }
}

/// One line of `setup --json`: `{check, status, detail, fix}`. `fix`
/// is a copy-paste command, `null` when there is nothing to do.
#[derive(Serialize, Debug, Clone)]
pub struct Outcome {
    pub check: String,
    pub status: Status,
    pub detail: String,
    pub fix: Option<String>,
}

type Detect = Box<dyn Fn(&Ctx) -> Found>;
type Apply = Box<dyn Fn(&Ctx) -> Result<Applied>>;

/// What an `apply` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applied {
    /// Made something that did not exist.
    Created(String),
    /// Started something whose state already existed.
    Started(String),
}
type Fix = Box<dyn Fn(&Ctx) -> String>;

/// One setup step: detect, an optional apply, and the fix command.
pub struct Check {
    pub name: String,
    needs: Vec<&'static str>,
    detect: Detect,
    apply: Option<Apply>,
    fix: Fix,
}

impl Check {
    pub fn new(
        name: impl Into<String>,
        detect: impl Fn(&Ctx) -> Found + 'static,
        fix: impl Fn(&Ctx) -> String + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            needs: Vec::new(),
            detect: Box::new(detect),
            apply: None,
            fix: Box::new(fix),
        }
    }

    pub fn apply(mut self, apply: impl Fn(&Ctx) -> Result<Applied> + 'static) -> Self {
        self.apply = Some(Box::new(apply));
        self
    }

    /// Checks that must be `ok` or `created` before this one applies.
    pub fn needs(mut self, names: &[&'static str]) -> Self {
        self.needs.extend_from_slice(names);
        self
    }

    fn outcome(&self, status: Status, detail: String, fix: Option<String>) -> Outcome {
        Outcome {
            check: self.name.clone(),
            status,
            detail,
            fix,
        }
    }

    /// The runner — the one place the status rules live.
    pub fn run(&self, ctx: &Ctx, done: &[Outcome]) -> Outcome {
        self.run_as(ctx, done, Mode::Apply)
    }

    fn run_as(&self, ctx: &Ctx, done: &[Outcome], mode: Mode) -> Outcome {
        // An empty fix is "no command exists in this build".
        let fix = || Some((self.fix)(ctx)).filter(|f| !f.is_empty());
        // Detect only: an absent check is reported with its fix, exactly
        // as a check without an `apply` is.
        let apply = self.apply.as_ref().filter(|_| mode == Mode::Apply);
        if let Some(dep) = self
            .needs
            .iter()
            .find(|dep| !done.iter().any(|o| o.check == **dep && o.status.ready()))
        {
            return self.outcome(Status::Missing, format!("needs `{dep}` first"), fix());
        }
        match (self.detect)(ctx) {
            Found::Present(d) if self.apply.is_some() => {
                self.outcome(Status::Ok, format!("already present — {d}"), None)
            }
            Found::Present(d) => self.outcome(Status::Ok, d, None),
            Found::Unknown(d) => self.outcome(Status::Unknown, d, fix()),
            Found::Broken { detail, fix: own } => {
                self.outcome(Status::Failed, detail, own.or_else(fix))
            }
            Found::Manual { detail, fix: own } => self.outcome(Status::Missing, detail, own),
            Found::Absent(d) => match apply {
                None => self.outcome(Status::Missing, d, fix()),
                Some(apply) => match apply(ctx) {
                    Err(e) => self.outcome(Status::Failed, format!("{d}; {e}"), fix()),
                    Ok(applied) => {
                        let (status, did) = match applied {
                            Applied::Created(d) => (Status::Created, d),
                            Applied::Started(d) => (Status::Started, d),
                        };
                        match (self.detect)(ctx) {
                            Found::Present(_) => self.outcome(status, did, None),
                            after => self.outcome(
                                Status::Failed,
                                format!("{did}, but the check still fails: {}", after.detail()),
                                fix(),
                            ),
                        }
                    }
                },
            },
        }
    }
}

/// Whether the runner may call a check's `apply`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Apply,
    DetectOnly,
}

/// What every check reads.
pub struct Ctx {
    pub state_dir: PathBuf,
    pub pm_dir: PathBuf,
    pub home: PathBuf,
    /// `--port`, when given.
    pub port: Option<u16>,
    /// `CADENCE_PROFILE=sandbox:<name>`.
    pub sandbox: Option<String>,
    /// Environment lookups (tests pass a map; the CLI the process env).
    pub env: fn(&str) -> Option<String>,
    /// Bound on each provider probe.
    pub probe_timeout: Duration,
    /// This binary's top-level verbs — a fix names only one that exists.
    pub verbs: Vec<String>,
}

fn process_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

impl Ctx {
    /// `cadence`, plus `--state-dir` when this state dir is not the one
    /// a bare `cadence` resolves — so every fix pastes as is.
    pub(super) fn cadence(&self, verb: &str) -> String {
        if client::state_dir().ok().as_deref() == Some(self.state_dir.as_path()) {
            format!("cadence {verb}")
        } else {
            format!(
                "cadence --state-dir {} {verb}",
                sh_quote(&self.state_dir.to_string_lossy())
            )
        }
    }

    /// The board port: the running board's own (`ui.json`); with none
    /// running, `--port`, else the persisted port, else `ui start`'s
    /// default.
    pub fn board_port(&self) -> u16 {
        board_port(&self.state_dir, self.port)
    }

    pub(super) fn has_verb(&self, verb: &str) -> bool {
        self.verbs.iter().any(|v| v == verb)
    }

    pub fn board_url(&self) -> String {
        board_url(&self.state_dir, self.port)
    }

    /// `$<var>`, else `$HOME/<fallback>`.
    pub(super) fn xdg(&self, var: &str, fallback: &str) -> PathBuf {
        (self.env)(var)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| self.home.join(fallback))
    }
}

/// The board port for a state dir: the running board's own (`ui.json`);
/// with none running, `--port`, else the persisted port, else
/// `ui start`'s default. Shared by [`Ctx`] and by the first-run handover,
/// which reports the URL the same run started the board on.
pub fn board_port(state_dir: &Path, port: Option<u16>) -> u16 {
    let persisted = crate::ui::persisted_opts(state_dir).port;
    if crate::ui::detached_pid(state_dir).is_some() {
        return persisted.unwrap_or(DEFAULT_UI_PORT);
    }
    port.or(persisted).unwrap_or(DEFAULT_UI_PORT)
}

/// The URL that port serves: the board this run started or found.
pub fn board_url(state_dir: &Path, port: Option<u16>) -> String {
    format!("http://127.0.0.1:{}", board_port(state_dir, port))
}

fn sh_quote(s: &str) -> String {
    if s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"/._-+:@".contains(&b))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

// ---------- the checks ----------

/// Every setup check, in the order they run.
pub fn checks() -> Vec<Check> {
    let mut list = vec![state_dir_check(), tracker_check(), skill_check()];
    list.push(daemon_check());
    list.push(ui_check());
    list.extend(PROVIDERS.iter().map(provider_check));
    list.push(master_check());
    list.push(master_login_check());
    list.push(login_check());
    // A provider `master start` accepts must be a check here — the
    // wizard's offer (CAD-448) reads that outcome, never re-probes.
    debug_assert!(crate::master::PROVIDERS
        .iter()
        .all(|bin| list.iter().any(|c| c.name == *bin)));
    list
}

fn state_dir_check() -> Check {
    Check::new(
        "state_dir",
        |ctx| {
            let socket = client::socket_path(&ctx.state_dir);
            let len = socket.as_os_str().len();
            if len > SOCKET_PATH_MAX {
                return Found::Broken {
                    detail: format!(
                        "socket path {} is {len} bytes, over the {SOCKET_PATH_MAX}-byte \
                         Unix socket limit",
                        socket.display()
                    ),
                    fix: Some("cadence --state-dir /tmp/cadence-state setup".into()),
                };
            }
            match std::fs::metadata(&ctx.state_dir) {
                Ok(m) if m.is_dir() => Found::Present(ctx.state_dir.display().to_string()),
                Ok(_) => Found::broken(format!(
                    "{} exists and is not a directory",
                    ctx.state_dir.display()
                )),
                Err(_) => Found::Absent(format!("no {}", ctx.state_dir.display())),
            }
        },
        |ctx| {
            format!(
                "mkdir -p -m 700 {}",
                sh_quote(&ctx.state_dir.to_string_lossy())
            )
        },
    )
    .apply(|ctx| {
        std::fs::create_dir_all(&ctx.state_dir)?;
        std::fs::set_permissions(&ctx.state_dir, std::fs::Permissions::from_mode(0o700))?;
        Ok(Applied::Created(format!(
            "created {} (0700)",
            ctx.state_dir.display()
        )))
    })
}

fn tracker_check() -> Check {
    Check::new(
        "tracker",
        |ctx| {
            let dir = &ctx.pm_dir;
            if dir.join("pm.yaml").exists() {
                return match crate::issue::Pm::at(dir) {
                    Ok(_) => Found::Present(format!("tracker at {}", dir.display())),
                    Err(e) => Found::broken(e.to_string()),
                };
            }
            match std::fs::read_dir(dir).map(|mut entries| entries.next().is_some()) {
                Ok(true) => Found::Broken {
                    detail: format!(
                        "{} exists, is not empty and holds no pm.yaml — refusing to \
                         initialise a tracker over it",
                        dir.display()
                    ),
                    fix: Some("CADENCE_PM_DIR=$HOME/cadence-pm cadence setup".into()),
                },
                Ok(false) => Found::Absent(format!("{} is empty", dir.display())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    Found::Absent(format!("no tracker at {}", dir.display()))
                }
                Err(e) => Found::broken(format!("cannot read {}: {e}", dir.display())),
            }
        },
        |_| "cadence issue init".into(),
    )
    .apply(|ctx| {
        crate::issue::Pm::init(&ctx.pm_dir)?;
        Ok(Applied::Created(format!(
            "initialised a git tracker at {}",
            ctx.pm_dir.display()
        )))
    })
}

fn skill_check() -> Check {
    Check::new(
        "skill",
        |ctx| {
            let status = crate::skill::status(&ctx.home);
            let path = status["root"].as_str().unwrap_or("").to_string();
            if status["has_files"] != true {
                return match &ctx.sandbox {
                    Some(name) => Found::Unknown(format!(
                        "not installed; the sandbox profile ({name}) never writes the \
                         skill into $HOME"
                    )),
                    None => Found::Absent("not installed".into()),
                };
            }
            // Any existing files make this an observed install, including a
            // partial bundle. Only explicit `skill install` refreshes it.
            let mut differs = Vec::new();
            for skill in status["skills"].as_array().into_iter().flatten() {
                let name = skill["name"].as_str().unwrap_or("skill");
                if skill["installed"] != true {
                    differs.push(format!("{name} files missing"));
                } else if skill["content_match"] != true {
                    differs.push(format!("{name} content"));
                }
                for (dir, state) in skill["links"].as_object().into_iter().flatten() {
                    if state == "foreign" {
                        differs.push(format!(
                            "{name} {dir} link is a foreign entry and was left unchanged"
                        ));
                    } else if state != "ok" {
                        differs.push(format!(
                            "{name} {dir} link {}",
                            state.as_str().unwrap_or("?")
                        ));
                    }
                }
            }
            // A foreign provider entry must stay visible. Returning
            // `Unknown` here would also make a first install `failed`:
            // apply re-detects, and only `Present` counts as created.
            // The detail carries the conflict, and scope prints
            // `provider_discovery`, so the skill line is not a silent ok.
            if status["provider_discovery"] != "current" {
                if let Some(note) = status["attention"].as_str() {
                    if !differs.iter().any(|item| item.contains("foreign")) {
                        differs.push(note.to_string());
                    }
                }
            }
            if differs.is_empty() {
                Found::Present(path)
            } else if status["content_match"] == true
                && differs.iter().all(|item| item.contains("foreign"))
            {
                Found::Present(format!("{path}; {}", differs.join("; ")))
            } else {
                Found::Unknown(format!(
                    "{path} differs from this binary ({}) — left as is",
                    differs.join(", ")
                ))
            }
        },
        |ctx| {
            if ctx.sandbox.is_some() {
                "env -u CADENCE_PROFILE -u CADENCE_STATE_DIR -u CADENCE_PM_DIR cadence skill install"
                    .into()
            } else {
                "cadence skill install".into()
            }
        },
    )
    .apply(|ctx| {
        let report = crate::skill::sync(&ctx.home, false, None)?;
        Ok(Applied::Created(format!(
            "installed {}",
            report["root"].as_str().unwrap_or("the skill bundle")
        )))
    })
}

fn daemon_check() -> Check {
    Check::new(
        "daemon",
        |ctx| match client::rpc_timeout(&ctx.state_dir, "health", json!({}), HEALTH_TIMEOUT) {
            Ok(health) => Found::Present(format!(
                "running (pid {}) on {}",
                health["pid"],
                client::socket_path(&ctx.state_dir).display()
            )),
            Err(_) => Found::Absent("not running".into()),
        },
        |ctx| ctx.cadence("daemon start"),
    )
    .needs(&["state_dir"])
    // `daemon start` answers `already_running` when any daemon owns
    // this state dir — setup never starts a second one.
    .apply(|ctx| {
        let existed = crate::rollout::db_file(&ctx.state_dir).exists();
        let result = client::daemon_start_as(&ctx.state_dir, None)?;
        let state = result["state"].as_str().unwrap_or("started");
        let detail = format!(
            "{state} on {}",
            client::socket_path(&ctx.state_dir).display()
        );
        Ok(if existed || state != "started" {
            Applied::Started(detail)
        } else {
            Applied::Created(detail)
        })
    })
}

fn ui_check() -> Check {
    Check::new(
        "ui",
        |ctx| {
            let url = ctx.board_url();
            match crate::ui::detached_pid(&ctx.state_dir) {
                Some(pid) => match crate::ui::health(&ctx.state_dir) {
                    Some((200, _)) => {
                        let running = ctx.board_port();
                        let moved = match ctx.port {
                            Some(p) if p != running => format!(
                                "; --port {p} differs from the running board — `{}` then \
                                 `{}` moves it",
                                ctx.cadence("ui stop"),
                                ctx.cadence(&format!("ui start --port {p}"))
                            ),
                            _ => String::new(),
                        };
                        Found::Present(format!("board at {url} (pid {pid}){moved}"))
                    }
                    _ => Found::Broken {
                        detail: format!("board pid {pid} is alive but {url} does not answer"),
                        fix: Some(format!(
                            "{} && {}",
                            ctx.cadence("ui stop"),
                            ctx.cadence("ui start")
                        )),
                    },
                },
                // `tailscale serve` is the operator's to re-run: setup
                // never touches the tailnet.
                None if crate::ui::persisted_opts(&ctx.state_dir)
                    .tailscale
                    .is_some() =>
                {
                    Found::Manual {
                        detail: "not running, and ui.json shares it on the tailnet — setup \
                                 does not re-run `tailscale serve`"
                            .into(),
                        fix: Some(ctx.cadence("ui start")),
                    }
                }
                None if !bindable(ctx.board_port()) => Found::Broken {
                    detail: format!(
                        "port {} is taken by another process — not this state dir's board",
                        ctx.board_port()
                    ),
                    fix: Some(ctx.cadence(&format!(
                        "setup --port {}",
                        FREE_PORTS.clone().find(|p| bindable(*p)).unwrap_or(3110)
                    ))),
                },
                None => Found::Absent("not running".into()),
            }
        },
        |ctx| ctx.cadence("ui start"),
    )
    .needs(&["state_dir", "tracker", "daemon"])
    .apply(|ctx| {
        let existed = crate::ui::opts_present(&ctx.state_dir);
        let flags = crate::ui::UiFlags {
            port: ctx.port,
            ..Default::default()
        };
        crate::ui::start_quiet(&ctx.state_dir, &flags, false)?;
        let detail = format!("board at {}", ctx.board_url());
        Ok(if existed {
            Applied::Started(detail)
        } else {
            Applied::Created(detail)
        })
    })
}

/// Where a fix looks for a free board port — never production's 3010.
const FREE_PORTS: std::ops::RangeInclusive<u16> = 3110..=3199;

fn bindable(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
}

// ---------- the CLI ----------

/// Run `checks` in order, handing each outcome to `emit` as it lands.
pub fn run_checks(ctx: &Ctx, checks: &[Check], emit: impl FnMut(&Outcome)) -> Vec<Outcome> {
    run_checks_selective(ctx, checks, &[], emit)
}

/// [`run_checks`] with the named checks detect-only: a hosted run reports
/// the daemon and board without starting either, so signing in never
/// starts a local service. Everything else is applied as usual, and a
/// detect-only check still reports `missing` with its fix.
fn run_checks_selective(
    ctx: &Ctx,
    checks: &[Check],
    detect_only: &[&str],
    mut emit: impl FnMut(&Outcome),
) -> Vec<Outcome> {
    if cfg!(debug_assertions) {
        validate(checks);
    }
    let mut done = Vec::with_capacity(checks.len());
    for check in checks {
        let mode = if detect_only.contains(&check.name.as_str()) {
            Mode::DetectOnly
        } else {
            Mode::Apply
        };
        let outcome = check.run_as(ctx, &done, mode);
        emit(&outcome);
        done.push(outcome);
    }
    done
}

/// Run `checks` detect only: no `apply` is ever called, so nothing is
/// created, started or written — an absent check is `missing` with its
/// fix. The `needs` rule still holds (a check whose prerequisite is not
/// ready reports that instead of probing).
pub fn detect_checks(ctx: &Ctx, checks: &[Check]) -> Vec<Outcome> {
    if cfg!(debug_assertions) {
        validate(checks);
    }
    let mut done: Vec<Outcome> = Vec::with_capacity(checks.len());
    for check in checks {
        let outcome = check.run_as(ctx, &done, Mode::DetectOnly);
        done.push(outcome);
    }
    done
}

// ---------- the board's detect-only entry point (CAD-327) ----------

/// Bound on each provider probe when the board runs the checks: a
/// browser waits on the answer, so it is half the CLI's.
pub const BOARD_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// This binary's top-level verbs, registered by `main` before a board
/// serves — the library cannot see the CLI, and a fix may name only a
/// verb that exists (`master start` arrives with CAD-339).
static VERBS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

pub fn register_verbs(verbs: Vec<String>) {
    let _ = VERBS.set(verbs);
}

/// Which wizard step a check belongs to — `provider` for each CLI in
/// [`PROVIDERS`], `master` for the master agent (files and its own
/// login), else `environment`.
pub fn check_group(name: &str) -> &'static str {
    if PROVIDERS.iter().any(|p| p.bin == name) {
        "provider"
    } else if matches!(name, "master" | "master_login") {
        "master"
    } else {
        "environment"
    }
}

/// One provider `master start` can run the master on (CAD-448): the
/// wizard's master step offers each of [`crate::master::PROVIDERS`]
/// with its sign-in state and — when installed and signed in — the
/// exact start command, `--unconfined` included where this host cannot
/// confine the master. Detect only: the command is the operator's to
/// paste, never run from the board.
#[derive(Serialize, Debug, Clone)]
pub struct MasterOffer {
    /// The provider check's name — `claude` today.
    pub bin: &'static str,
    /// Its check is ready: the CLI is installed and signed in.
    pub ready: bool,
    /// `cadence … master start --provider <bin>`; `None` while the
    /// provider is not ready, this build has no `master` verb, or the
    /// `master` check's own prerequisites are unmet — the wizard shows
    /// one command for starting the master, not two.
    pub start: Option<String>,
    /// [`crate::master::UNCONFINED_WARNING`] when the offered command
    /// runs the master without a filesystem sandbox — the operator's
    /// `--unconfined` decision is opt-in with the risk spelled out.
    pub warning: Option<&'static str>,
}

/// What `/api/setup` answers: the detect-only checks, and the master
/// step's provider offers — one per provider `master start` accepts,
/// read from the provider checks that already ran (never re-probed).
pub struct BoardDetect {
    pub checks: Vec<Outcome>,
    pub master_providers: Vec<MasterOffer>,
}

/// The master step's provider offers (CAD-448). `done` holds the
/// checks' outcomes; a ready provider earns its exact start command,
/// but only once the `master` check's own prerequisites (`tracker`)
/// are met — before that the step's one command is the check's fix.
fn master_offers(ctx: &Ctx, list: &[Check], done: &[Outcome]) -> Vec<MasterOffer> {
    let unconfined = confinement(ctx).is_err();
    let prereqs_met = list.iter().find(|c| c.name == "master").is_some_and(|m| {
        m.needs
            .iter()
            .all(|dep| done.iter().any(|o| o.check == *dep && o.status.ready()))
    });
    crate::master::PROVIDERS
        .iter()
        .map(|bin| {
            let ready = done
                .iter()
                .find(|o| o.check == *bin)
                .is_some_and(|o| o.status.ready());
            let start = (ready && prereqs_met && ctx.has_verb("master")).then(|| {
                if unconfined {
                    ctx.cadence(&format!("master start --unconfined --provider {bin}"))
                } else {
                    ctx.cadence(&format!("master start --provider {bin}"))
                }
            });
            let warning =
                (start.is_some() && unconfined).then_some(crate::master::UNCONFINED_WARNING);
            MasterOffer {
                bin,
                ready,
                start,
                warning,
            }
        })
        .collect()
}

/// The board itself: it is answering this request, so it is running.
/// Replaces the `ui` check, whose detect would probe the board over
/// HTTP and try to bind its port.
fn board_self_check(url: String) -> Check {
    Check::new(
        "ui",
        move |_| Found::Present(format!("board at {url} (serving this page)")),
        |ctx| ctx.cadence("ui status"),
    )
}

/// The checks the board runs: setup's list, the `ui` check answered by
/// the serving board.
pub fn board_checks(board_url: &str) -> Vec<Check> {
    checks()
        .into_iter()
        .map(|c| {
            if c.name == "ui" {
                board_self_check(board_url.to_string())
            } else {
                c
            }
        })
        .collect()
}

/// `GET /api/setup` — every setup check, detect only, for the board at
/// `port`, plus the master step's provider offers (CAD-448). Reads the
/// process environment as `cadence setup` does; never applies, starts
/// or writes anything; provider probes are bounded by
/// [`BOARD_PROBE_TIMEOUT`] and report only a version token and an exit
/// code or a file's presence (the rules in [`PROVIDERS`]).
pub fn board_detect(state_dir: &Path, pm_dir: &Path, port: u16) -> Result<BoardDetect> {
    let home = process_env("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| Error::rejected("HOME is not set to an absolute path"))?;
    let ctx = Ctx {
        state_dir: state_dir.to_path_buf(),
        pm_dir: pm_dir.to_path_buf(),
        home,
        port: Some(port),
        sandbox: crate::sandbox::profile(),
        env: process_env,
        probe_timeout: BOARD_PROBE_TIMEOUT,
        verbs: VERBS.get().cloned().unwrap_or_default(),
    };
    let list = board_checks(&ctx.board_url());
    let mut checks = detect_checks(&ctx, &list);
    let master_providers = master_offers(&ctx, &list, &checks);
    // CAD-448 review (N4): one command for starting the master. Once an
    // offer carries the provider-qualified command, the `master`
    // check's bare `master start` fix is the same action — the offer
    // absorbs it.
    if master_providers.iter().any(|o| o.start.is_some()) {
        if let Some(m) = checks.iter_mut().find(|o| o.check == "master") {
            m.fix = None;
        }
    }
    Ok(BoardDetect {
        checks,
        master_providers,
    })
}

/// Every `needs` names a check that runs earlier — a dependency that is
/// unknown or ordered later could never be ready, which is a bug in
/// the list, not a state of the host.
pub fn validate(checks: &[Check]) {
    for (i, check) in checks.iter().enumerate() {
        for dep in &check.needs {
            assert!(
                checks[..i].iter().any(|c| c.name == *dep),
                "setup check `{}` needs `{dep}`, which is not an earlier check",
                check.name
            );
        }
    }
}

/// `cadence setup [--json] [--port <n>]`. Exit 1 when any check
/// failed; `missing` and `unknown` are facts, not failures. The outcomes
/// are returned so the first-run handover reports what this run actually
/// found and started, never a re-probe. With `start_services` false the
/// daemon and board checks are detect-only: a hosted run reports them and
/// starts neither.
pub fn cli(
    state_dir: &Path,
    port: Option<u16>,
    json: bool,
    verbs: Vec<String>,
    start_services: bool,
) -> Result<(i32, Vec<Outcome>)> {
    let home = process_env("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| Error::rejected("HOME is not set to an absolute path"))?;
    // CAD-1227: a test process must not create in the invoking user's
    // real consolidated home. The state and tracker initialization below
    // use plain `create_dir_all`, so the guard belongs here, on the
    // effectful path and before the first effect.
    let pm_dir = crate::issue::default_dir()?;
    crate::home::refuse_real_home(state_dir)?;
    crate::home::refuse_real_home(&pm_dir)?;
    let ctx = Ctx {
        state_dir: state_dir.to_path_buf(),
        pm_dir,
        home,
        port,
        sandbox: crate::sandbox::profile(),
        env: process_env,
        probe_timeout: PROBE_TIMEOUT,
        verbs,
    };
    // The daemon and the board are local services: a run that did not
    // choose this machine reports them without starting either.
    let detect_only: &[&str] = if start_services {
        &[]
    } else {
        &["daemon", "ui"]
    };
    let outcomes = run_checks_selective(&ctx, &checks(), detect_only, |o| {
        if json {
            println!("{}", serde_json::to_string(o).unwrap_or_default());
        } else {
            println!("{:<8} {:<13} {}", o.status.label(), o.check, o.detail);
            if let Some(fix) = &o.fix {
                println!("{:<22} fix: {fix}", "");
            }
        }
    });
    if !json {
        if start_services {
            println!("\nboard: {}", ctx.board_url());
        } else {
            println!(
                "\nboard: {} (not started — this run did not choose this machine; \
                 `cadence ui start` starts it)",
                ctx.board_url()
            );
        }
    }
    let failed = outcomes.iter().any(|o| o.status == Status::Failed);
    Ok((i32::from(failed), outcomes))
}

#[cfg(test)]
#[path = "setup/tests.rs"]
mod tests;
