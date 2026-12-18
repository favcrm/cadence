//! Destination resolution, routing, and local-maintenance selectors for
//! `cadence org`.

use std::path::{Path, PathBuf};

use cadence_agent::error::{Error, Result};

use super::{
    eprint_line, inherited_local_pin, managed_org_refused, pin_conflict, read_registry_raw, select,
    settle_managed, unknown_org, Connection, Destination, Registry, RegistryFile, RegistryMode,
    Resolved, Routed, Selected, LOCAL_ORG,
};

/// Settle this invocation's destination once — the shared body of [`resolve`]
/// and [`route`], so the two can never disagree. `org` is `--org`. A
/// managed caller keeps its inherited local daemon and never consults
/// the registry. `--org` is accepted only when the live daemon reports
/// exactly one running message whose trusted hosted binding names that org.
/// OMP review roles obtain the binding and scoped credential from the
/// peer-authenticated daemon; legacy turns retain their saved-login check.
/// A binding with no member pin stays unavailable. An explicit
/// `--state-dir`, or a tracker path other than the inherited
/// `CADENCE_PM_DIR`, still conflicts. For every other caller,
/// `state`/`tracker` are pins — either wins over the registry and
/// refuses `--org`. Never resolves the tracker for a managed, pinned or
/// ambient caller — those never needed it (the CAD-313 `ui login`
/// residual runs with no `HOME`).
fn settle(
    org: Option<&str>,
    state: Option<PathBuf>,
    tracker: Option<PathBuf>,
    mode: RegistryMode,
) -> Result<Selected> {
    if std::env::var_os("CADENCE_ALIAS").is_some() {
        return settle_managed(org, state, tracker);
    }
    // An explicit flag or inherited binding is a pin; it conflicts with
    // `--org` rather than mixing roots.
    let pinned = state.is_some() || tracker.is_some() || inherited_local_pin();
    if pinned {
        if org.is_some() {
            return Err(pin_conflict());
        }
        return Ok(Selected::Local { root: state });
    }
    let org_env = std::env::var("CADENCE_ORG").ok();
    let org = org.or(org_env.as_deref());
    // No org anywhere and no registry → ambient local; the registry never
    // has to exist for standalone local use.
    let registry = read_selection_registry(mode)?;
    let selection = match (&registry, org) {
        (None, Some(name)) if name != LOCAL_ORG => return Err(unknown_org(name, false)),
        (Some(registry), _) => {
            if org == Some(LOCAL_ORG) {
                registry
                    .connections
                    .iter()
                    .find(|c| c.selection.org == LOCAL_ORG)
                    .cloned()
            } else {
                select(registry, org)?
            }
        }
        _ => None,
    };
    let Some(conn) = selection else {
        return Ok(Selected::Local { root: None });
    };
    match conn.destination {
        Destination::Local {
            state_dir,
            tracker_dir,
        } => Ok(Selected::LocalConnection {
            org: conn.selection.org,
            state_dir,
            tracker_dir,
        }),
        Destination::Remote { endpoint, org_id } => {
            // The destination is the issuer-verified endpoint recorded at
            // login — `remote_cli` refuses to send this org's credential
            // anywhere else, and there is no local fallback.
            eprint_line(&format!(
                "cadence org={} remote={}",
                conn.selection.org, endpoint
            ));
            Ok(Selected::Remote(cadence_agent::remote_cli::RemoteTarget {
                identity: None,
                org: conn.selection.org,
                endpoint,
                org_id,
            }))
        }
    }
}

/// The registry a settlement reads. `Locked` keeps the exclusive-lock read
/// every other verb uses. `ReadOnly` answers a pure read through the same shape
/// checks without taking or creating `orgs.lock`. Both fail closed: only a
/// genuinely absent first-use path is "no registry" — a dangling symlink
/// (including one in the config root above the registry), a permission error
/// and a non-file all refuse. A declared but unusable config, home or sandbox
/// root is a broken selection, not an absent one. With no declared root at
/// all, a local read still answers.
fn read_selection_registry(mode: RegistryMode) -> Result<Option<Registry>> {
    let Some(path) = selection_registry_path()? else {
        return Ok(None);
    };
    // The presence gate is shared: a broken config root must refuse before a
    // read-only verb can treat it as "no registry" too.
    if !registry_present(&path)? {
        return Ok(None);
    }
    match mode {
        // Unchanged for every other verb: a genuinely absent registry creates
        // nothing — not the directory, not the lock — while a present one is
        // read under the exclusive write lock.
        RegistryMode::Locked => Ok(Some(present_registry(
            RegistryFile::open()?.read_snapshot()?,
        )?)),
        RegistryMode::ReadOnly => Ok(Some(read_present_registry(&path)?)),
    }
}

/// The registry path this process would use, or `None` when it declared no
/// home, config root or sandbox. A declared but unusable root is a broken
/// selection and refuses before any local state is materialized.
pub(super) fn selection_registry_path() -> Result<Option<PathBuf>> {
    match RegistryFile::path() {
        Ok(path) => Ok(Some(path)),
        Err(_) if !config_root_declared() => Ok(None),
        Err(e) => Err(Error::rejected(format!(
            "cannot locate the org registry: {e}"
        ))),
    }
}

/// Whether `orgs.json` is there, decided without following the registry
/// itself, without turning an I/O failure into "absent", and without writing
/// anything.
///
/// A single `symlink_metadata(path)` is not enough: it reports `NotFound` for
/// everything *below* a dangling symlink too, so a `XDG_CONFIG_HOME`, a
/// `HOME/.config` or a `cadence` directory that is a link to a missing target
/// would read as first use and let selection fall back to ambient local state.
/// When `path` itself is missing, the parent chain decides: the first ancestor
/// that exists must be a usable directory. A real directory — or a symlink to
/// one, which keeps a legitimately relocated config root working — means every
/// missing component below it is genuinely absent, so this is first use. A
/// dangling symlink, a non-directory or an unreadable component is a broken
/// selection and refuses. `read_registry_raw` then refuses a symlink at the
/// registry itself through `O_NOFOLLOW`.
pub(super) fn registry_present(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => return Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(inspect_refused(&e.to_string())),
    }
    for ancestor in path.ancestors().skip(1) {
        let metadata = match std::fs::symlink_metadata(ancestor) {
            Ok(metadata) => metadata,
            // This component does not exist; the next ancestor up decides
            // whether that is first use or a dangling link above it.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(inspect_refused(&e.to_string())),
        };
        let shown = ancestor.display();
        if metadata.is_dir() {
            return Ok(false);
        }
        if !metadata.file_type().is_symlink() {
            return Err(inspect_refused(&format!("{shown} is not a directory")));
        }
        // A symlinked config root is legitimate when it resolves to a
        // directory; a dangling, looping or non-directory target is broken.
        match std::fs::metadata(ancestor) {
            Ok(target) if target.is_dir() => return Ok(false),
            Ok(_) => return Err(inspect_refused(&format!("{shown} is not a directory"))),
            Err(e) => return Err(inspect_refused(&format!("{shown} cannot be followed: {e}"))),
        }
    }
    // Every ancestor was missing. The filesystem root always exists, so this
    // is reachable only for a relative path, which `RegistryFile::path`
    // never produces; a relative path cannot hold a registry this process
    // would trust either.
    Ok(false)
}

fn inspect_refused(detail: &str) -> Error {
    Error::rejected(format!("cannot inspect the org registry: {detail}"))
}

/// The registry [`registry_present`] just reported as there is gone. That is a
/// race with a concurrent removal, not first use, so it refuses instead of
/// answering "no registry" and quietly falling back to ambient local state.
fn vanished_registry() -> Error {
    Error::rejected(
        "org registry disappeared while selecting a destination; refusing destination selection",
    )
}

/// The registry behind a presence check that already passed.
pub(super) fn present_registry(snapshot: (Registry, Option<Vec<u8>>)) -> Result<Registry> {
    match snapshot {
        (registry, Some(_)) => Ok(registry),
        (_, None) => Err(vanished_registry()),
    }
}

pub(super) fn read_present_registry(path: &Path) -> Result<Registry> {
    present_registry(read_registry_raw(path)?)
}

/// Whether this process declared a home or config root, including a sandbox.
/// A declared root that cannot be resolved is broken, not an absent registry.
fn config_root_declared() -> bool {
    ["XDG_CONFIG_HOME", "HOME", "CADENCE_HOME"]
        .iter()
        .any(|name| std::env::var_os(name).is_some())
        || cadence_agent::sandbox::profile().is_some()
}

/// The local state dir a caller that needs one materializes: an explicit pin,
/// else the ambient `CADENCE_STATE_DIR`/home default. [`route`] never calls
/// this, so a local read never needs `HOME`.
fn local_root(root: Option<PathBuf>) -> Result<PathBuf> {
    root.map(Ok)
        .unwrap_or_else(cadence_agent::client::state_dir)
}

/// Resolve this invocation's destination once, materializing the local state
/// dir and exporting a local connection's state + tracker pair. Precedence,
/// pins and refusals are [`settle`]'s.
pub(in crate::cli) fn resolve(
    org: Option<&str>,
    state: Option<PathBuf>,
    tracker: Option<PathBuf>,
) -> Result<Resolved> {
    match settle(org, state, tracker, RegistryMode::Locked)? {
        Selected::Local { root } => local_root(root).map(Resolved::Local),
        Selected::LocalConnection {
            org,
            state_dir,
            tracker_dir,
        } => local_resolved(&org, state_dir, tracker_dir),
        Selected::Remote(target) => Ok(Resolved::Remote(target)),
    }
}

/// [`resolve`]'s destination only, for a verb whose local arm needs no state
/// dir: `audit verdicts` parses a notes directory and must answer with no
/// `HOME`, no daemon, and no write — the registry is read without taking or
/// creating `orgs.lock`, so the config directory is left untouched. An
/// explicit unknown org, a pin conflict and a managed override still refuse
/// exactly as [`resolve`] does, and a hosted selection is still the org's own
/// destination — never a local fallback.
pub(in crate::cli) fn route(
    org: Option<&str>,
    state: Option<PathBuf>,
    tracker: Option<PathBuf>,
) -> Result<Routed> {
    Ok(match settle(org, state, tracker, RegistryMode::ReadOnly)? {
        Selected::Local { .. } | Selected::LocalConnection { .. } => Routed::Local,
        Selected::Remote(target) => Routed::Remote(target),
    })
}

/// Shared `Destination::Local` routing: export the pair so state and
/// tracker land on the org's roots, then return the state dir.
fn local_resolved(org: &str, state_dir: PathBuf, tracker_dir: PathBuf) -> Result<Resolved> {
    std::env::set_var("CADENCE_STATE_DIR", &state_dir);
    std::env::set_var("CADENCE_PM_DIR", &tracker_dir);
    eprint_line(&format!("cadence org={org} local={}", state_dir.display()));
    Ok(Resolved::Local(state_dir))
}

/// Which local-maintenance command is resolving, so a remote selector can
/// name that command.
#[derive(Clone, Copy)]
enum LocalMaintenance {
    Update,
    Dev,
    Setup,
    SkillRead,
}

impl LocalMaintenance {
    fn remote_rejected(self, name: &str) -> Error {
        match self {
            // Kept byte-for-byte with the CAD-1355 update refusal.
            Self::Update => Error::rejected(format!(
                "`cadence update` maintains a local install only — org '{name}' \
                 is remote. Run it on the host whose install you mean to update \
                 (a local selection such as `CADENCE_ORG=local` works there)."
            )),
            Self::Dev => Error::rejected(format!(
                "`cadence dev` runs a local disposable Cadence only — org '{name}' \
                 is remote. A saved remote org does not select it. Omit the remote \
                 `--org`/`CADENCE_ORG`, or choose local (for example `CADENCE_ORG=local`)."
            )),
            Self::Setup => Error::rejected(format!(
                "`cadence setup` installs on this machine only — org '{name}' is \
                 remote. Its hosted routes are its own `--hosted`/`--register` flags; \
                 omit the remote `--org`/`CADENCE_ORG`, or choose local."
            )),
            Self::SkillRead => Error::rejected(format!(
                "`cadence skill status` and `cadence skill show` inspect this machine's \
                 guidance, not remote org '{name}'. Omit the remote `--org`/`CADENCE_ORG`."
            )),
        }
    }

    /// `update` keeps its pin arm: an explicit root wins and `CADENCE_ORG`
    /// is not consulted. For `dev`, `setup`, and skill reads, a remote
    /// `CADENCE_ORG` beside that root is deliberate and must not be discarded.
    fn refuse_remote_env_beside_pins(self) -> bool {
        matches!(self, Self::Dev | Self::Setup | Self::SkillRead)
    }
}

fn maintenance_pins(state: Option<&Path>, tracker: Option<&Path>) -> bool {
    state.is_some()
        || tracker.is_some()
        || [
            "CADENCE_STATE_DIR",
            "CADENCE_PM_DIR",
            "CADENCE_HOME",
            "CADENCE_PROFILE",
        ]
        .iter()
        .any(|name| std::env::var_os(name).is_some())
}

/// `Some(name)` when `CADENCE_ORG` names a stored remote connection.
/// `local`, a local connection, an unknown name, or a genuinely missing
/// registry are not remote. A present but unreadable registry, a dangling
/// symlink and an unusable config root fail closed: "cannot tell" is never
/// "not remote", which would quietly route local maintenance.
fn remote_org_env() -> Result<Option<String>> {
    let Some(name) = std::env::var("CADENCE_ORG").ok() else {
        return Ok(None);
    };
    if name == LOCAL_ORG {
        return Ok(None);
    }
    let Some(path) = selection_registry_path()? else {
        return Ok(None);
    };
    if !registry_present(&path)? {
        return Ok(None);
    }
    let registry = read_present_registry(&path)?;
    Ok(registry
        .connections
        .iter()
        .find(|c| c.selection.org == name)
        .and_then(|c| match c.destination {
            Destination::Remote { .. } => Some(name),
            Destination::Local { .. } => None,
        }))
}

/// CAD-1355: `cadence update` is local maintenance — a *saved* remote
/// default must never route it. This resolves only for the updater:
/// a managed caller keeps the pre-assignment rule (no `--org`, inherited
/// local state, no registry), pins behave exactly as [`resolve`], explicit
/// `--org`/`CADENCE_ORG` selectors stay deliberate (a remote one refuses
/// with local-only guidance before any transport, credential read or
/// container wake; a local one keeps the normal local routing), and a
/// bare invocation ignores the registry's `selected` row entirely — it
/// binds the canonical `local` connection when one exists, else the
/// ambient state dir. The registry is only ever read here: no row is
/// created, selected or switched to make updating work, and the tracker
/// pin precedence is unchanged. A live hosted assignment does not route
/// `update`.
pub(in crate::cli) fn resolve_update(
    org: Option<&str>,
    state: Option<PathBuf>,
    tracker: Option<PathBuf>,
) -> Result<Resolved> {
    let resolved = resolve_local_maintenance(LocalMaintenance::Update, org, state, tracker)?;
    eprint_line("scope: local Cadence installation; hosted workspaces are not updated");
    Ok(resolved)
}

/// `cadence setup` installs on this machine. It shares the local-maintenance
/// selector, so a saved *local* connection keeps its state and tracker, a
/// saved remote default never routes it over the allowlist, and a remote
/// `--org`/`CADENCE_ORG` is refused rather than silently ignored.
pub(in crate::cli) fn resolve_setup(
    org: Option<&str>,
    state: Option<PathBuf>,
    tracker: Option<PathBuf>,
) -> Result<Resolved> {
    resolve_local_maintenance(LocalMaintenance::Setup, org, state, tracker)
}

/// `cadence dev` (`sandbox` alias) is local maintenance of a disposable
/// Cadence. Same selector rules as [`resolve_update`], plus: a remote
/// `CADENCE_ORG` is refused even when a local pin or managed inherited
/// root is present, so that env is not silently discarded. `--org` on a
/// pin still conflicts exactly as [`resolve`]; `--org` on a managed caller
/// is still the managed-caller refusal, before any assignment lookup.
pub(in crate::cli) fn resolve_dev(
    org: Option<&str>,
    state: Option<PathBuf>,
    tracker: Option<PathBuf>,
) -> Result<Resolved> {
    resolve_local_maintenance(LocalMaintenance::Dev, org, state, tracker)
}

/// Read-only skill discovery is local to the installation. Like `dev`, a
/// saved remote default does not select it, but a deliberate remote
/// selector is refused rather than silently discarded.
pub(in crate::cli) fn resolve_skill_read(
    org: Option<&str>,
    state: Option<PathBuf>,
    tracker: Option<PathBuf>,
) -> Result<Resolved> {
    resolve_local_maintenance(LocalMaintenance::SkillRead, org, state, tracker)
}

fn resolve_local_maintenance(
    command: LocalMaintenance,
    org: Option<&str>,
    state: Option<PathBuf>,
    tracker: Option<PathBuf>,
) -> Result<Resolved> {
    // Local maintenance never follows a hosted assignment selector.
    if std::env::var_os("CADENCE_ALIAS").is_some() {
        if org.is_some() {
            return Err(managed_org_refused());
        }
        if command.refuse_remote_env_beside_pins() {
            if let Some(name) = remote_org_env()? {
                return Err(command.remote_rejected(&name));
            }
        }
        return state
            .map(Resolved::Local)
            .map(Ok)
            .unwrap_or_else(|| cadence_agent::client::state_dir().map(Resolved::Local));
    }
    if maintenance_pins(state.as_deref(), tracker.as_deref()) {
        // A remote env beside a local pin is deliberate. `--org` is left
        // to [`resolve`], which refuses the pin conflict before transport.
        if org.is_none() && command.refuse_remote_env_beside_pins() {
            if let Some(name) = remote_org_env()? {
                return Err(command.remote_rejected(&name));
            }
        }
        return resolve(org, state, tracker);
    }
    let org_env = std::env::var("CADENCE_ORG").ok();
    // Read-only: no write lock, no lock file, no created directory — the
    // updater never mutates the registry to reach its local install. Only a
    // genuinely missing registry means "no rows"; a broken one refuses before
    // any local state is chosen.
    let registry = match selection_registry_path()? {
        Some(path) => {
            if registry_present(&path)? {
                read_present_registry(&path)?
            } else {
                Registry::default()
            }
        }
        None => Registry::default(),
    };
    let resolved = match org.or(org_env.as_deref()) {
        // A deliberate selector is honored or refused — never ignored.
        Some(name) => {
            let conn = registry
                .connections
                .iter()
                .find(|c| c.selection.org == name)
                .cloned();
            match conn.map(|c| c.destination) {
                Some(Destination::Local {
                    state_dir,
                    tracker_dir,
                }) => local_resolved(name, state_dir, tracker_dir),
                // `local` is first-class even without a materialized row.
                None if name == LOCAL_ORG => {
                    cadence_agent::client::state_dir().map(Resolved::Local)
                }
                None => Err(Error::rejected("unknown org")),
                Some(Destination::Remote { .. }) => Err(command.remote_rejected(name)),
            }
        }
        // No explicit selector: the saved default is a preference for
        // remote verbs, not for local maintenance — ignore it. Bind the
        // canonical `local` row when it exists; otherwise the ambient
        // state dir. Nothing is created, written or switched.
        None => match registry
            .connections
            .iter()
            .find(|c| c.selection.org == LOCAL_ORG)
            .cloned()
        {
            Some(Connection {
                selection,
                destination:
                    Destination::Local {
                        state_dir,
                        tracker_dir,
                    },
            }) => local_resolved(&selection.org, state_dir, tracker_dir),
            _ => cadence_agent::client::state_dir().map(Resolved::Local),
        },
    }?;
    if let (LocalMaintenance::Update, Some(selected)) = (command, &registry.selected) {
        eprint_line(&format!(
            "saved default: {} (unchanged; not used for this update)",
            selected.org
        ));
    }
    Ok(resolved)
}
