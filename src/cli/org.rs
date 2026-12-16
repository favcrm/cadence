//! CAD-1019 slice 1a: a slim org registry — user preference, never authority.
//!
//! `orgs.json` in the resolved consolidated or legacy config root holds the
//! operator's org/connection selection. It is a preference file:
//! nothing in it is a credential, and remote authority is enforced
//! server-side by the device grant's audience/org binding. Writes therefore
//! carry **no operator proof** — a preference can be set by any process the
//! user's own permissions allow; what it can never do is grant membership,
//! mint a session or redirect a daemon verb.
//!
//! - `local` is a first-class org: the standalone local Cadence this host's
//!   state dir + tracker already are, no cloud identity asserted.
//! - `--org` beats `CADENCE_ORG` beats the saved `selected`; absent all
//!   three the resolved org is `local`.
//! - A genuinely absent registry is standalone local use. A *broken* one —
//!   an unusable declared config root, a dangling symlink (at the registry
//!   or in a config-root directory above it), an unreadable parent or file,
//!   a malformed `orgs.json` — refuses selection before any local state is
//!   used; it never falls back to ambient local roots. A symlinked config
//!   root that resolves to a directory stays usable.
//! - A managed caller (`CADENCE_ALIAS`) keeps its inherited local daemon
//!   and never consults the registry. `--org` is accepted only when it
//!   matches the hosted org on that alias's single running kickoff
//!   binding; any other selector stays refused. `org switch` stays refused.
//! - A `switch` mid-command cannot move it: each invocation resolves its
//!   destination once at startup.
//! - `Remote` rows persist the issuer-verified endpoint and org id but are
//!   refused by `resolve` — no transport in this slice, no local fallback.
//!
//! Adapted from PR #415 (`5e5a4c6a26ecc68de1719a77320868c04c20219c`) — the
//! operator-proof writes, `add`/`remove` verbs and per-connection selection
//! are removed per the CAD-1019 PM direction; the on-disk `orgs.json` shape
//! is unchanged so a later CAD-657 merge does not fork the format.

use super::{eprint_line, print_json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use cadence_agent::error::{Error, Result};

/// The always-present org: standalone local Cadence, materialized by
/// `ensure_local` on first `switch local` so a bare registry has an arm.
const LOCAL_ORG: &str = "local";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Selection {
    org: String,
}

/// `Local` carries the pair together so a selection never splits state and
/// tracker across roots (the CAD-657 finding). `Remote` is the forward-
/// compatible arm — `resolve` refuses it until the transport slice lands.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
enum Destination {
    Local {
        state_dir: PathBuf,
        tracker_dir: PathBuf,
    },
    Remote {
        endpoint: String,
        org_id: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Connection {
    selection: Selection,
    destination: Destination,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Registry {
    selected: Option<Selection>,
    connections: Vec<Connection>,
}

struct RegistryFile {
    path: PathBuf,
    _lock: File,
}

impl RegistryFile {
    fn path() -> Result<PathBuf> {
        // Use the same first-run or legacy config root as hosted credentials.
        let root = cadence_agent::home::config_dir()?;
        if !root.is_absolute()
            || root.components().any(|component| {
                matches!(
                    component,
                    std::path::Component::ParentDir | std::path::Component::CurDir
                )
            })
        {
            return Err(Error::rejected(
                "the config root must be absolute with no . or ..",
            ));
        }
        Ok(root.join("orgs.json"))
    }
    /// Exclusive flock: every read-modify-write is one locked snapshot, so a
    /// `login` racing a `switch` cannot interleave a stale default.
    fn open() -> Result<Self> {
        let path = Self::path()?;
        let dir = path.parent().expect("registry parent");
        cadence_agent::home::create_home_dir(dir)?;
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(dir.join("orgs.lock"))?;
        if !lock.metadata()?.is_file() {
            return Err(Error::rejected("org registry lock must be a regular file"));
        }
        cadence_agent::fd_fs::flock_exclusive(&lock)?;
        Ok(Self { path, _lock: lock })
    }
    fn read(&self) -> Result<Registry> {
        read_registry(&self.path)
    }
    fn read_snapshot(&self) -> Result<(Registry, Option<Vec<u8>>)> {
        read_registry_raw(&self.path)
    }
    fn write(&self, registry: &Registry) -> Result<()> {
        let raw =
            serde_json::to_vec_pretty(registry).map_err(|e| Error::internal(e.to_string()))?;
        self.write_raw(&raw)
    }
    fn write_raw(&self, raw: &[u8]) -> Result<()> {
        let dir = self.path.parent().expect("registry parent");
        if raw.len() > 65536 {
            return Err(Error::rejected(
                "org registry exceeds 64 KiB; no configuration changed",
            ));
        }
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(raw)?;
        temp.as_file().sync_all()?;
        // Once persist renames the registry, it is published. A directory
        // fsync is best-effort: reporting an error here would make login
        // skip the credential save with the new binding already installed.
        let dir_handle = File::open(dir).ok();
        temp.persist(&self.path)
            .map_err(|e| Error::internal(e.to_string()))?;
        if let Some(dir) = &dir_handle {
            let _ = dir.sync_all();
        }
        Ok(())
    }
    /// Put back the exact bytes read before a replacement, including a
    /// compact registry whose pretty form would exceed the write limit.
    /// `None` means the file did not exist.
    fn restore(&self, raw: Option<&[u8]>) -> Result<()> {
        let Some(raw) = raw else {
            match std::fs::remove_file(&self.path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            let dir = self.path.parent().expect("registry parent");
            if let Ok(dir) = File::open(dir) {
                let _ = dir.sync_all();
            }
            return Ok(());
        };
        self.write_raw(raw)
    }
}

/// The saved default org, if the registry is already there. A missing
/// registry is "no saved org"; a broken one — an unusable config root, a
/// dangling symlink, an unreadable or malformed file — refuses rather than
/// pretending nothing was ever selected. This does not create the
/// directory, the registry, or the lock, and it never changes the
/// selection.
pub(super) fn selected_org_readonly() -> Result<Option<String>> {
    let Some(path) = selection_registry_path()? else {
        return Ok(None);
    };
    if !registry_present(&path)? {
        return Ok(None);
    }
    Ok(read_present_registry(&path)?
        .selected
        .map(|selected| selected.org))
}

/// Every registered remote org name, in registry order. Read-only: a missing
/// registry is an empty list, a broken one refuses.
pub(super) fn remotes_readonly() -> Result<Vec<String>> {
    let Some(path) = selection_registry_path()? else {
        return Ok(Vec::new());
    };
    if !registry_present(&path)? {
        return Ok(Vec::new());
    }
    Ok(read_present_registry(&path)?
        .connections
        .into_iter()
        .filter(|connection| matches!(connection.destination, Destination::Remote { .. }))
        .map(|connection| connection.selection.org)
        .collect())
}

/// CAD-1988: `auth status` for a hosted workspace reads the saved session's
/// local state instead of the legacy single-file credential. Explicit
/// `--issuer` or `--auth-dir` keep the legacy path, and a saved selection or a
/// host with exactly one registered remote needs no `--org`.
pub(super) fn auth_status(
    auth_dir: Option<&Path>,
    issuer: Option<&str>,
    org: Option<&str>,
) -> Result<i32> {
    let (report, code) = auth_status_body(auth_dir, issuer, org)?;
    println!("{report}");
    Ok(code)
}

fn auth_status_body(
    auth_dir: Option<&Path>,
    issuer: Option<&str>,
    org: Option<&str>,
) -> Result<(Value, i32)> {
    use cadence_agent::remote_auth::status_report as legacy_status;
    // An explicit issuer or directory names the legacy single-file store, and
    // `CADENCE_TOKEN` takes documented precedence over every stored session.
    if issuer.is_some() || auth_dir.is_some() || std::env::var_os("CADENCE_TOKEN").is_some() {
        return legacy_status(auth_dir, issuer, org);
    }
    let name = match org {
        Some(name) => Some(name.to_owned()),
        None => match std::env::var("CADENCE_ORG")
            .ok()
            .filter(|name| !name.is_empty())
        {
            Some(from_env) => Some(from_env),
            None => match selected_org_readonly()? {
                Some(selected) => Some(selected),
                None => {
                    let remotes = remotes_readonly()?;
                    match remotes.as_slice() {
                        [] => None,
                        [only] => Some(only.clone()),
                        _ => {
                            return Err(Error::rejected(format!(
                                "several hosted workspaces are registered ({}); name one with `cadence auth status --org <name>`",
                                remotes.join(", ")
                            )))
                        }
                    }
                }
            },
        },
    };
    let Some(name) = name else {
        return legacy_status(None, None, None);
    };
    match resolve(Some(&name), None, None)? {
        Resolved::Remote(target) => {
            let dir = cadence_agent::remote_auth::auth_dir(None)?;
            Ok(cadence_agent::remote_cli::status_report(&dir, &target))
        }
        // A saved `local` selection is the standalone install; the legacy
        // credential is that install's only credential.
        Resolved::Local(_) => legacy_status(None, None, None),
    }
}

/// Read and validate `orgs.json` at `path` — the body of
/// `RegistryFile::read` split out so a read-only caller (`cadence
/// update` routing) shares the exact shape checks without taking the
/// write lock or creating the lock file.
fn read_registry(path: &Path) -> Result<Registry> {
    Ok(read_registry_raw(path)?.0)
}

/// Read the registry and keep the exact bytes read. The bytes let a failed
/// credential save restore a compact file that `to_vec_pretty` would refuse
/// at the write cap.
fn read_registry_raw(path: &Path) -> Result<(Registry, Option<Vec<u8>>)> {
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Registry::default(), None))
        }
        // `O_NOFOLLOW` refuses any symlink, dangling or not. Name that
        // plainly: a link is a registry this process will not read, never
        // "no registry".
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            return Err(Error::rejected(
                "org registry must not be a symbolic link; refusing destination selection",
            ))
        }
        Err(e) => return Err(e.into()),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > 65536 {
        return Err(Error::rejected(
            "org registry must be a regular file no larger than 64 KiB",
        ));
    }
    let mut raw = Vec::new();
    (&mut file).take(65537).read_to_end(&mut raw)?;
    if raw.len() > 65536 {
        return Err(Error::rejected("org registry exceeds 64 KiB"));
    }
    let registry: Registry = serde_json::from_slice(&raw)
        .map_err(|_| Error::rejected("invalid org registry; refusing destination selection"))?;
    for (i, c) in registry.connections.iter().enumerate() {
        cadence_agent::proto::identifier(&c.selection.org, "org")?;
        validate_destination(&c.destination)?;
        if registry.connections[..i]
            .iter()
            .any(|p| p.selection == c.selection)
        {
            return Err(Error::rejected("duplicate org in registry"));
        }
    }
    if let Some(selected) = &registry.selected {
        if !registry
            .connections
            .iter()
            .any(|c| &c.selection == selected)
        {
            return Err(Error::rejected("selected org is missing"));
        }
    }
    Ok((registry, Some(raw)))
}

fn absolute(path: &Path) -> Result<()> {
    if !path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
    {
        return Err(Error::rejected(
            "org connection paths must be absolute with no . or ..",
        ));
    }
    Ok(())
}

fn validate_destination(destination: &Destination) -> Result<()> {
    match destination {
        Destination::Local {
            state_dir,
            tracker_dir,
        } => {
            absolute(state_dir)?;
            absolute(tracker_dir)?;
        }
        Destination::Remote { endpoint, org_id } => {
            let rest = endpoint
                .strip_prefix("https://")
                .ok_or_else(|| Error::rejected("remote endpoint must use HTTPS"))?;
            let host = rest.split('/').next().unwrap_or_default();
            if host.is_empty()
                || !host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".:-".contains(&b))
                || endpoint
                    .bytes()
                    .any(|b| b.is_ascii_control() || b"?#@".contains(&b))
            {
                return Err(Error::rejected(
                    "remote endpoint must not contain credentials, query, fragment or control characters",
                ));
            }
            // The issuer's workspace id: `[A-Za-z0-9_-]`, ≤ 200 — the same
            // shape `remote_auth`/`device_login` accept; the org *name*
            // (`--org`) keeps the tighter `proto::identifier` grammar.
            if org_id.is_empty()
                || org_id.len() > 200
                || !org_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            {
                return Err(Error::rejected("org-id must be a workspace-style id"));
            }
        }
    }
    Ok(())
}

/// Pick the connection `org` names, else the saved default. `None` means
/// "no org selected" — the caller uses ambient local roots.
fn select(registry: &Registry, org: Option<&str>) -> Result<Option<Connection>> {
    let Some(org) = org.or_else(|| registry.selected.as_ref().map(|s| s.org.as_str())) else {
        return Ok(None);
    };
    registry
        .connections
        .iter()
        .find(|c| c.selection.org == org)
        .cloned()
        .map(Some)
        .ok_or_else(|| unknown_org(org, true))
}

fn unknown_org(org: &str, registered: bool) -> Error {
    let where_ = if registered {
        "is not in the org registry"
    } else {
        "has no org registry"
    };
    Error::rejected(format!(
        "org '{org}' {where_} — a remote org needs `cadence login` on this host; \
         run `cadence org list`, pass `--org local` for standalone use, or unset \
         CADENCE_ORG. An explicit destination never falls back to local state; nothing was sent"
    ))
}

/// `login_status` keeps its legacy values for existing consumers: `Local`
/// stays `local_peer_authority`; `Remote` is no longer always `not_connected`.
/// The honest, local-only detail is `credential` (see `remote_cli::local_status`):
/// its `state` says what this machine holds, and `live_verified` is always
/// `false` because `org list` makes no network call.
fn view(c: &Connection, selected: bool) -> Value {
    let (login_status, credential) = match &c.destination {
        Destination::Local { .. } => ("local_peer_authority", None),
        Destination::Remote { endpoint, org_id } => {
            let target = cadence_agent::remote_cli::RemoteTarget {
                identity: None,
                org: c.selection.org.clone(),
                endpoint: endpoint.clone(),
                org_id: org_id.clone(),
            };
            let status = cadence_agent::remote_cli::local_status(&target);
            // Only a proven absence keeps the legacy `not_connected`. An
            // unavailable or invalid local store is not "not connected".
            let legacy = if status["state"] == "no_credential" {
                "not_connected"
            } else {
                "credential_saved"
            };
            (legacy, Some(status))
        }
    };
    let mut out = json!({
        "org": c.selection.org,
        "selected": selected,
        "destination": c.destination,
        "login_status": login_status,
    });
    if let Some(credential) = credential {
        out["credential"] = credential;
    }
    out
}

/// Avoid accidental default changes in an inherited managed session.
/// Environment markers are not authentication or a security boundary.
pub(super) fn refuse_managed_default_change() -> Result<()> {
    if std::env::var_os("CADENCE_ALIAS").is_some()
        || std::env::var_os("CADENCE_GRANT_TOKEN").is_some()
    {
        return Err(Error::rejected(
            "a managed session must not change the saved workspace default; \
             use --org <workspace> for this command or ask the operator to change the default",
        ));
    }
    Ok(())
}

/// `cadence org …` — no operator proof: a preference, never authority.
pub(super) fn run(action: OrgAction) -> Result<i32> {
    if matches!(&action, OrgAction::Switch { .. }) {
        refuse_managed_default_change()?;
    }
    // `switch local` materializes the first-class connection before the
    // shared read, so `ensure_local`'s write lock never nests under this one.
    if matches!(&action, OrgAction::Switch { name } if name == LOCAL_ORG) {
        ensure_local(
            &cadence_agent::client::state_dir()?,
            &cadence_agent::issue::default_dir()?,
        )?;
    }
    let file = RegistryFile::open()?;
    let mut registry = file.read()?;
    let out = match action {
        OrgAction::List => json!({
            "connections": registry
                .connections
                .iter()
                .map(|c| view(c, registry.selected.as_ref() == Some(&c.selection)))
                .collect::<Vec<_>>()
        }),
        OrgAction::Inspect { name } => {
            let name = name
                .as_deref()
                .map(str::to_string)
                .or_else(|| std::env::var("CADENCE_ORG").ok());
            let c = select(&registry, name.as_deref())?
                .ok_or_else(|| Error::rejected("no org selected"))?;
            view(&c, registry.selected.as_ref() == Some(&c.selection))
        }
        OrgAction::Switch { name } => {
            let c = select(&registry, Some(&name))?.expect("explicit org");
            registry.selected = Some(c.selection.clone());
            file.write(&registry)?;
            view(&c, true)
        }
        OrgAction::Login { .. } => {
            unreachable!("org login dispatches before org::run");
        }
    };
    print_json(&out);
    Ok(0)
}

/// Write the `local` connection once, bound to this host's resolved roots.
/// `switch local` calls it so a bare registry still has the arm.
fn ensure_local(state_dir: &Path, tracker_dir: &Path) -> Result<()> {
    let file = RegistryFile::open()?;
    let mut registry = file.read()?;
    if registry
        .connections
        .iter()
        .any(|c| c.selection.org == LOCAL_ORG)
    {
        return Ok(());
    }
    let destination = Destination::Local {
        state_dir: state_dir.to_path_buf(),
        tracker_dir: tracker_dir.to_path_buf(),
    };
    validate_destination(&destination)?;
    registry.connections.push(Connection {
        selection: Selection {
            org: LOCAL_ORG.to_string(),
        },
        destination,
    });
    file.write(&registry)
}

/// Pure registry mutation for `cadence login` (CAD-1019 slice 1b), unit-tested
/// without the registry file. `org_name` is the issuer-verified slug and
/// `endpoint`/`org_id` come only from the verified grant. A newer verified
/// grant replaces a stale remote binding for the same slug (a workspace can
/// be recreated or its id rotated); a `local` row is never overwritten. The
/// new org is selected only when `use_default` (`--use`) is passed — a bare
/// first login leaves `selected` unset so ambient local stays the default
/// (CAD-1125).
fn apply_record_remote(
    registry: &mut Registry,
    org_name: &str,
    endpoint: &str,
    org_id: &str,
    use_default: bool,
) -> Result<(Connection, bool)> {
    let org = cadence_agent::proto::identifier(org_name, "org")?;
    let destination = Destination::Remote {
        endpoint: endpoint.to_string(),
        org_id: org_id.to_string(),
    };
    validate_destination(&destination)?;
    let selection = Selection { org: org.clone() };
    if let Some(existing) = registry
        .connections
        .iter_mut()
        .find(|c| c.selection == selection)
    {
        match &existing.destination {
            Destination::Remote { .. } => {
                // The grant is issuer-verified and already validated above;
                // re-login is the operator's replacement intent.
                existing.destination = destination.clone();
            }
            Destination::Local { .. } => {
                return Err(Error::rejected(
                    "an org with this name exists as a local connection; pick another name",
                ));
            }
        }
    } else {
        registry.connections.push(Connection {
            selection: selection.clone(),
            destination: destination.clone(),
        });
    }
    // CAD-1125: only `--use` moves the saved default. A first login on a
    // registry with no selection leaves `selected` unset — ambient local
    // stays the default; a bare remote login must not silently retarget
    // unmanaged commands at the cloud.
    let selected = if use_default {
        registry.selected = Some(selection.clone());
        true
    } else {
        registry.selected.as_ref() == Some(&selection)
    };
    Ok((
        Connection {
            selection,
            destination,
        },
        selected,
    ))
}

/// File-locked wrapper over `apply_record_remote`. The registry is written
/// first and `commit` (the credential save) runs while the registry lock is
/// still held; a failed commit restores the previous binding. Returns the
/// stored view.
pub(super) fn record_remote<F>(
    org_name: &str,
    endpoint: &str,
    org_id: &str,
    use_default: bool,
    commit: F,
) -> Result<Value>
where
    F: FnOnce() -> Result<()>,
{
    let file = RegistryFile::open()?;
    let (mut registry, previous_raw) = file.read_snapshot()?;
    let (connection, selected) =
        apply_record_remote(&mut registry, org_name, endpoint, org_id, use_default)?;
    file.write(&registry)?;
    if let Err(error) = commit() {
        if let Err(rollback) = file.restore(previous_raw.as_deref()) {
            return Err(Error::internal(format!(
                "credential write failed ({error}); restoring the previous org registry also failed ({rollback})"
            )));
        }
        return Err(error);
    }
    Ok(view(&connection, selected))
}

/// What `resolve` settled for this invocation: a local daemon state dir,
/// or a pinned remote destination (CAD-1019 slice 2). `Remote` carries the
/// issuer-verified endpoint + workspace — never a credential, and never
/// re-derived after this call.
#[derive(Debug)]
pub(super) enum Resolved {
    Local(PathBuf),
    Remote(cadence_agent::remote_cli::RemoteTarget),
}

/// The destination alone, for a verb whose local arm needs no state dir:
/// `audit verdicts` parses a notes directory and must answer with no `HOME`,
/// no daemon and no registry write. Precedence, pins, the managed binding and
/// every refusal are [`settle`]'s, so this never disagrees with [`resolve`].
#[derive(Debug)]
pub(super) enum Routed {
    Local,
    Remote(cadence_agent::remote_cli::RemoteTarget),
}

/// [`settle`]'s answer before projection. `Local` carries only an explicit
/// pin — the ambient state dir is materialized by [`resolve`], never by a
/// caller that does not need one.
enum Selected {
    Local {
        root: Option<PathBuf>,
    },
    /// A registry `local` connection: its pair is already explicit, and
    /// selecting it exports state + tracker (CAD-657).
    LocalConnection {
        org: String,
        state_dir: PathBuf,
        tracker_dir: PathBuf,
    },
    Remote(cadence_agent::remote_cli::RemoteTarget),
}

/// How a settlement reads the org registry. `Locked` takes the exclusive lock
/// (creating the directory and `orgs.lock` when the registry is there), which
/// is what a verb that may write, or that must serialize against one, has
/// always done. `ReadOnly` shares the same shape checks through
/// [`read_registry_raw`] and creates nothing, so a pure read works on a
/// read-only config directory and leaves no lock file behind.
enum RegistryMode {
    Locked,
    ReadOnly,
}

fn managed_org_refused() -> Error {
    Error::rejected("managed callers cannot override their destination with --org")
}

fn pin_conflict() -> Error {
    Error::rejected(
        "--org conflicts with an explicit or inherited local instance binding; \
         use a clean operator shell",
    )
}

/// `action_dispatch` forwards inherited `CADENCE_PM_DIR` as `tracker`.
/// That is the local daemon's tracker, not a second explicit pin. A
/// different path still conflicts with `--org`.
fn tracker_pin_conflicts(tracker: Option<&Path>) -> bool {
    let Some(tracker) = tracker else {
        return false;
    };
    !matches!(
        std::env::var_os("CADENCE_PM_DIR"),
        Some(inherited) if Path::new(&inherited) == tracker
    )
}

/// The one running hosted turn on `agent_identity`: exactly one
/// `running` row with a non-empty `id`. Zero or multiple running rows
/// do not qualify.
fn single_running_identity_message(identity: &Value) -> Option<String> {
    let running = identity.get("running")?.as_array()?;
    if running.len() != 1 {
        return None;
    }
    running[0]
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(ToString::to_string)
}

fn hosted_assignment_target(
    state_dir: &Path,
    alias: &str,
    selector: &str,
) -> Result<cadence_agent::remote_cli::RemoteTarget> {
    let identity = cadence_agent::client::rpc(state_dir, "agent_identity", json!({}))?;
    if identity.get("alias").and_then(Value::as_str) != Some(alias) {
        return Err(managed_org_refused());
    }
    let Some(message_id) = single_running_identity_message(&identity) else {
        return Err(managed_org_refused());
    };
    if identity.get("hosted_review_role").and_then(Value::as_bool) == Some(true) {
        let turn = identity
            .pointer("/running/0/turn_id")
            .and_then(Value::as_str)
            .filter(|turn| !turn.is_empty())
            .ok_or_else(managed_org_refused)?;
        let response = cadence_agent::client::rpc(
            state_dir,
            "hosted_review_refresh",
            json!({ "org": selector, "turn_id": turn }),
        )?;
        let (target, slot) =
            cadence_agent::remote_cli::review_response(state_dir, turn, selector, &response)?;
        cadence_agent::remote_cli::bind_managed_session(slot);
        return Ok(target);
    }
    let bound =
        cadence_ops::local_assignment::reporting::hosted_binding_target(state_dir, &message_id)?;
    let Some(bound) = bound else {
        return Err(managed_org_refused());
    };
    if bound.org != selector {
        return Err(managed_org_refused());
    }
    if bound.work_kind.as_deref() == Some("review") && bound.omp_review_role.is_some() {
        return Err(managed_org_refused());
    }
    if bound.work_kind.as_deref() == Some("review") {
        if let Some(env_dir) = std::env::var_os("CADENCE_AUTH_DIR").filter(|v| !v.is_empty()) {
            let env_path = PathBuf::from(env_dir);
            let enrolled_file = env_path.join(format!("cli-{}.json", bound.org));
            if std::fs::symlink_metadata(&enrolled_file).is_ok() {
                let target = cadence_agent::remote_cli::RemoteTarget {
                    identity: None,
                    org: bound.org,
                    endpoint: bound.endpoint,
                    org_id: bound.organization_id,
                };
                let dir = cadence_agent::remote_auth::auth_dir(None).map_err(|_| {
                    Error::rejected(
                        "remote credential directory is unavailable — set HOME or XDG_CONFIG_HOME",
                    )
                })?;
                cadence_agent::remote_cli::cli_material(&dir, &target)?;
                return Ok(target);
            }
        }
        let credential_path = cadence_ops::local_assignment::reporting::agent_credential_path(
            state_dir,
            &message_id,
        )?;
        let target = cadence_agent::remote_cli::RemoteTarget {
            identity: Some(cadence_agent::remote_cli::CliIdentityPin {
                subject_id: bound.subject_id,
                issuer: bound.issuer,
            }),
            org: bound.org,
            endpoint: bound.endpoint,
            org_id: bound.organization_id,
        };
        let mint_dir = cadence_agent::home::config_dir()
            .map(|c| c.join("remote-auth"))
            .map_err(|_| {
                Error::rejected(
                    "remote credential directory is unavailable — set HOME or XDG_CONFIG_HOME",
                )
            })?;
        cadence_agent::remote_cli::cli_material(&mint_dir, &target)?;
        cadence_agent::remote_cli::bind_managed_session(
            cadence_agent::remote_cli::AgentSlot::new(
                credential_path,
                &target,
                bound.assignment_id,
                bound.claim_id,
                bound.generation,
            )
            .with_require_agent(Some(mint_dir)),
        );
        return Ok(target);
    }
    let credential_path =
        cadence_ops::local_assignment::reporting::agent_credential_path(state_dir, &message_id)?;
    let (assignment_id, claim_id, generation) =
        (bound.assignment_id, bound.claim_id, bound.generation);
    let target = cadence_agent::remote_cli::RemoteTarget {
        identity: Some(cadence_agent::remote_cli::CliIdentityPin {
            subject_id: bound.subject_id,
            issuer: bound.issuer,
        }),
        org: bound.org,
        endpoint: bound.endpoint,
        org_id: bound.organization_id,
    };
    let dir = cadence_agent::remote_auth::auth_dir(None).map_err(|_| {
        Error::rejected("remote credential directory is unavailable — set HOME or XDG_CONFIG_HOME")
    })?;
    cadence_agent::remote_cli::cli_material(&dir, &target)?;
    // CAD-2149: this session's hosted verbs use a credential of its own.
    cadence_agent::remote_cli::bind_managed_session(cadence_agent::remote_cli::AgentSlot::new(
        credential_path,
        &target,
        assignment_id,
        claim_id,
        generation,
    ));
    Ok(target)
}

fn settle_managed(
    org: Option<&str>,
    state: Option<PathBuf>,
    tracker: Option<PathBuf>,
) -> Result<Selected> {
    let Some(selector) = org else {
        return Ok(Selected::Local { root: state });
    };
    if state.is_some() || tracker_pin_conflicts(tracker.as_deref()) {
        return Err(pin_conflict());
    }
    let alias = std::env::var("CADENCE_ALIAS").map_err(|_| managed_org_refused())?;
    if alias.is_empty() {
        return Err(managed_org_refused());
    }
    let state_dir = cadence_agent::client::state_dir()?;
    let target = hosted_assignment_target(&state_dir, &alias, selector)?;
    eprint_line(&format!(
        "cadence org={} remote={}",
        target.org, target.endpoint
    ));
    Ok(Selected::Remote(target))
}

/// The saved login's bearer for the selected remote org, or `None` when this
/// machine is on a local org or holds no usable credential.
///
/// `None` keeps the GitHub device flow anonymous — the owner then chooses the
/// workspace explicitly — so a missing or unrenewable login never blocks the
/// flow and never invents a workspace. A broken registry (unusable config
/// root, dangling symlink, unreadable or malformed file) is not "no saved
/// login" and refuses instead.
pub(super) fn saved_login_token(auth_dir: Option<&Path>) -> Result<Option<String>> {
    let Some(org) = selected_org_readonly()? else {
        return Ok(None);
    };
    if org == LOCAL_ORG {
        return Ok(None);
    }
    let Some(path) = selection_registry_path()? else {
        return Ok(None);
    };
    if !registry_present(&path)? {
        return Ok(None);
    }
    let file = RegistryFile::open()?;
    let registry = present_registry(file.read_snapshot()?)?;
    let Some(conn) = select(&registry, Some(org.as_str()))? else {
        return Ok(None);
    };
    let Destination::Remote { endpoint, org_id } = conn.destination else {
        return Ok(None);
    };
    let target = cadence_agent::remote_cli::RemoteTarget {
        identity: None,
        org: conn.selection.org,
        endpoint,
        org_id,
    };
    let dir = cadence_agent::remote_auth::auth_dir(auth_dir)?;
    Ok(cadence_agent::remote_cli::cli_material(&dir, &target)
        .ok()
        .map(|material| material.access_token))
}

/// Whether this shell is bound to a local Cadence installation. The login
/// handover uses the same pin check as routing for its next command.
pub(super) fn inherited_local_pin() -> bool {
    [
        "CADENCE_STATE_DIR",
        "CADENCE_PM_DIR",
        "CADENCE_HOME",
        "CADENCE_PROFILE",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some())
}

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
fn selection_registry_path() -> Result<Option<PathBuf>> {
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
fn registry_present(path: &Path) -> Result<bool> {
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
fn present_registry(snapshot: (Registry, Option<Vec<u8>>)) -> Result<Registry> {
    match snapshot {
        (registry, Some(_)) => Ok(registry),
        (_, None) => Err(vanished_registry()),
    }
}

fn read_present_registry(path: &Path) -> Result<Registry> {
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
pub(super) fn resolve(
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
pub(super) fn route(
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
pub(super) fn resolve_update(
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
pub(super) fn resolve_setup(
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
pub(super) fn resolve_dev(
    org: Option<&str>,
    state: Option<PathBuf>,
    tracker: Option<PathBuf>,
) -> Result<Resolved> {
    resolve_local_maintenance(LocalMaintenance::Dev, org, state, tracker)
}

/// Read-only skill discovery is local to the installation. Like `dev`, a
/// saved remote default does not select it, but a deliberate remote
/// selector is refused rather than silently discarded.
pub(super) fn resolve_skill_read(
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

/// `cadence org` subcommands (see `run`).
#[derive(clap::Subcommand)]
pub(crate) enum OrgAction {
    /// Show registered orgs — destination and selection, never a credential.
    #[command(alias = "ls")]
    List,
    /// Change the saved default org. Refused under a managed caller.
    Switch {
        /// Org name — `local` selects standalone local Cadence.
        name: String,
    },
    /// Show one org, or the resolved default.
    Inspect {
        /// Org name; default is the saved/`CADENCE_ORG` selection.
        name: Option<String>,
    },
    /// Sign in to a hosted org (`cadence org login [--as-assistant]`).
    Login {
        /// Workspace slug hint.
        #[arg(value_name = "SLUG", conflicts_with = "slug")]
        hint: Option<String>,
        /// Override hosted issuer URL.
        #[arg(long)]
        issuer: Option<String>,
        /// Workspace slug hint (`--slug <org>`).
        #[arg(long)]
        slug: Option<String>,
        /// Switch default org to this workspace after login.
        #[arg(long = "use")]
        use_: bool,
        /// Do not print browser launch links automatically.
        #[arg(long)]
        no_open: bool,
        /// Override credential directory.
        #[arg(long)]
        auth_dir: Option<PathBuf>,
        /// CAD-2747: request an assistant-scoped session (`actor_mode: "assistant"`).
        #[arg(long)]
        as_assistant: bool,
    },
}

#[cfg(test)]
pub(super) mod tests;
