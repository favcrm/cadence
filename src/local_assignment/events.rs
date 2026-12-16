//! Daemon-owned outbound hosted events. HTTPS remains the assignment authority.
use super::http::BoardHttp;
use super::*;
#[cfg(test)]
#[path = "events/tests.rs"]
mod record_event_tests;
#[path = "events/runner.rs"]
mod runner;

pub use runner::run;
#[cfg(test)]
use runner::{
    process, reconcile_reviews, record_event, revoke_invalidated_review, send_if_current,
};
use std::collections::BTreeMap;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

fn reviewer_auth_dir_candidate(
    state_dir: &Path,
    org_slug: &str,
    profile_id: &str,
) -> Result<(PathBuf, bool)> {
    if !prefixed_id(profile_id, "ap_") {
        return Err(Error::invalid(
            "reviewer_auth_missing",
            "local staged review spawn requires a valid ap_ profile_id",
        ));
    }
    if org_slug.is_empty()
        || org_slug.len() > 64
        || org_slug.contains(['/', '\\', '\0'])
        || org_slug == "."
        || org_slug == ".."
    {
        return Err(Error::invalid(
            "reviewer_auth_missing",
            "local staged review spawn requires a valid workspace slug",
        ));
    }
    let normalized: String = profile_id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    let per_profile_var = format!("CADENCE_REVIEWER_AUTH_DIR_{normalized}");
    if let Some(dir) = std::env::var_os(&per_profile_var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    {
        return Ok((dir, true));
    }
    Ok((
        state_dir.join("reviewers").join(profile_id).join("auth"),
        false,
    ))
}

/// CAD-3030: return an enrolled per-profile credential directory when present on
/// disk (failing closed if an explicit override or existing directory is invalid),
/// or `Ok(None)` when operating in zero-enrollment `review-scoped-credential` mode.
pub fn optional_reviewer_auth_dir(
    state_dir: &Path,
    org_slug: &str,
    profile_id: &str,
) -> Result<Option<PathBuf>> {
    let (dir, explicit_override) = reviewer_auth_dir_candidate(state_dir, org_slug, profile_id)?;
    if !explicit_override
        && matches!(
            std::fs::symlink_metadata(&dir),
            Err(ref err) if err.kind() == std::io::ErrorKind::NotFound
        )
    {
        return Ok(None);
    }
    resolve_reviewer_auth_dir(state_dir, org_slug, profile_id).map(Some)
}

/// Resolve and validate the isolated credential directory for an enrolled reviewer
/// profile before claiming a hosted review assignment.
pub fn resolve_reviewer_auth_dir(
    state_dir: &Path,
    org_slug: &str,
    profile_id: &str,
) -> Result<PathBuf> {
    let (dir, _) = reviewer_auth_dir_candidate(state_dir, org_slug, profile_id)?;
    if !dir.is_absolute() {
        return Err(Error::invalid(
            "reviewer_auth_missing",
            format!("reviewer credential directory for profile '{profile_id}' must be absolute"),
        ));
    }
    let euid = cadence_agent::fd_fs::geteuid();
    let dir_meta = std::fs::symlink_metadata(&dir).map_err(|_| {
        Error::invalid(
            "reviewer_auth_missing",
            format!(
                "enrolled reviewer credential directory missing for profile '{profile_id}': {}",
                dir.display()
            ),
        )
    })?;
    if !dir_meta.is_dir()
        || dir_meta.file_type().is_symlink()
        || std::os::unix::fs::MetadataExt::uid(&dir_meta) != euid
        || std::os::unix::fs::MetadataExt::mode(&dir_meta) & 0o077 != 0
    {
        return Err(Error::invalid(
            "reviewer_auth_missing",
            format!(
                "reviewer credential directory for profile '{profile_id}' must be a private owned directory"
            ),
        ));
    }
    let cred_path = dir.join(format!("cli-{org_slug}.json"));
    let cred_file = std::os::unix::fs::OpenOptionsExt::custom_flags(
        std::fs::OpenOptions::new().read(true),
        libc::O_NOFOLLOW,
    )
    .open(&cred_path)
    .map_err(|_| {
        Error::invalid(
            "reviewer_auth_missing",
            format!(
                "enrolled reviewer credential missing for profile '{profile_id}' (org '{org_slug}')"
            ),
        )
    })?;
    let cred_meta = cred_file.metadata().map_err(|_| {
        Error::invalid(
            "reviewer_auth_missing",
            format!("reviewer credential file for profile '{profile_id}' cannot be inspected"),
        )
    })?;
    if !cred_meta.is_file()
        || std::os::unix::fs::MetadataExt::uid(&cred_meta) != euid
        || std::os::unix::fs::MetadataExt::mode(&cred_meta) & 0o077 != 0
        || cred_meta.len() > 8192
    {
        return Err(Error::invalid(
            "reviewer_auth_missing",
            format!(
                "reviewer credential file for profile '{profile_id}' must be a small private owned regular file"
            ),
        ));
    }
    Ok(dir)
}

pub const VERSION: &str = "hosted-cadence-local-events.v1";
const DIRECTORY_VERSION: &str = "hosted-cadence-agent-directory.v1";
const INBOX_LIMIT: usize = 512;
const FILE_LIMIT: u64 = 4 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SpawnRepoBinding {
    pub name: String,
    pub path: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SpawnPolicy {
    pub spawn_allowed: bool,
    pub repos: Vec<SpawnRepoBinding>,
    pub harnesses: Vec<String>,
    pub max_concurrent: u32,
}

#[derive(Clone, Debug, Default)]
pub struct AgentActivitySnapshot {
    pub status: String,
    pub summary: Option<String>,
    pub issue_id: Option<String>,
    pub updated_at: Option<String>,
}

pub struct SpawnClaim<'a> {
    pub assignment_id: &'a str,
    pub review: Option<ReviewClaim>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewClaim {
    pub generation: u64,
    pub claim_id: String,
}

#[derive(Clone, Debug, Default)]
pub struct RunnerRuntimeSnapshot {
    pub agents: BTreeMap<String, AgentActivitySnapshot>,
    pub active_spawn_lanes: u32,
    /// Local custody only, never part of the runner manifest.
    pub reviews: BTreeMap<String, ReviewClaim>,
}

pub type SpawnWorkerFn =
    Arc<dyn Fn(&SpawnSpec, &Path, &SpawnClaim<'_>) -> Result<(String, String)> + Send + Sync>;
pub type ResumeWorkerFn =
    Arc<dyn Fn(&ResumeSpec, &str, &Path, &str, bool) -> Result<String> + Send + Sync>;
pub type SendKickoffFn = Arc<dyn Fn(&Kickoff<'_>, Value) -> Result<Value> + Send + Sync>;
pub type KickoffFn = Arc<dyn Fn(&Kickoff<'_>) + Send + Sync>;
pub type TerminalFn = Arc<dyn Fn(&str, Option<&ReviewClaim>) + Send + Sync>;

pub struct EventRuntime {
    pub send: SendKickoffFn,
    pub snapshot: Arc<dyn Fn(&WorkspaceBinding) -> RunnerRuntimeSnapshot + Send + Sync>,
    pub spawn_worker: SpawnWorkerFn,
    pub resume_worker: ResumeWorkerFn,
    pub on_kickoff: KickoffFn,
    pub on_terminal: TerminalFn,
    pub notify: Arc<dyn Fn() + Send + Sync>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AgentBinding {
    pub alias: String,
    pub agent_id: String,
    adapter: String,
    delivery: String,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceBinding {
    version: u32,
    org: String,
    organization_id: String,
    endpoint: String,
    subject_id: String,
    issuer: String,
    runner_id: String,
    agents: Vec<AgentBinding>,
    connected: bool,
    lane_name: Option<String>,
    default_alias: Option<String>,
    /// Explicit connect may resume blocked work once; background reconnect may not.
    resume_operation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    spawn_policy: Option<SpawnPolicy>,
}

impl WorkspaceBinding {
    pub fn org(&self) -> &str {
        &self.org
    }
    pub fn organization_id(&self) -> &str {
        &self.organization_id
    }
    pub fn default_alias(&self) -> Option<&str> {
        self.default_alias.as_deref()
    }
    pub fn agents(&self) -> &[AgentBinding] {
        &self.agents
    }
    pub fn spawn_policy(&self) -> Option<&SpawnPolicy> {
        self.spawn_policy.as_ref()
    }
    pub(super) fn adapter_for(&self, alias: &str) -> Option<&str> {
        self.agents
            .iter()
            .find(|agent| agent.alias == alias)
            .map(|agent| agent.adapter.as_str())
    }
    fn target(&self) -> RemoteTarget {
        RemoteTarget {
            org: self.org.clone(),
            org_id: self.organization_id.clone(),
            endpoint: self.endpoint.clone(),
            identity: Some(remote_cli::CliIdentityPin {
                subject_id: self.subject_id.clone(),
                issuer: self.issuer.clone(),
            }),
        }
    }
    fn path(&self, state: &Path) -> PathBuf {
        folder(state).join(format!("{}.workspace", self.organization_id))
    }
    fn inbox_path(&self, state: &Path) -> PathBuf {
        folder(state).join(format!("{}.inbox", self.organization_id))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Inbox {
    version: u32,
    organization_id: String,
    endpoint: String,
    subject_id: String,
    issuer: String,
    cursor: u64,
    initialized: bool,
    resumed_operation: Option<String>,
    selected_operation: Option<String>,
    recovery_watermark: Option<u64>,
    recovery_notice_after: Option<String>,
    entries: Vec<Value>,
    /// A skipped event may be the only signal for a change, so the next session
    /// re-reads assignments. Omitted when unset: this struct refuses unknown
    /// fields, and an older client must still be able to read the file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    reread_assignments: bool,
}

fn folder(state: &Path) -> PathBuf {
    state.join("hosted-events")
}

fn private_read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !meta.is_file()
        || meta.file_type().is_symlink()
        || meta.mode() & 0o077 != 0
        || meta.uid() != cadence_agent::fd_fs::geteuid()
        || meta.len() > FILE_LIMIT
    {
        return Err(Error::rejected(
            "hosted event state must be a bounded private owned file",
        ));
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    let mut bytes = Vec::new();
    file.take(FILE_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > FILE_LIMIT {
        return Err(Error::rejected("hosted event state is too large"));
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| Error::rejected("hosted event state is unreadable"))
}

fn atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| Error::rejected("event state directory is missing"))?;
    let existed = match fs::symlink_metadata(parent) {
        Ok(meta)
            if meta.is_dir()
                && !meta.file_type().is_symlink()
                && meta.uid() == cadence_agent::fd_fs::geteuid() =>
        {
            true
        }
        Ok(_) => {
            return Err(Error::rejected(
                "event state directory must be owned and not a symlink",
            ))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.into()),
    };
    fs::create_dir_all(parent)?;
    fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
    if !existed {
        if let Some(grandparent) = parent.parent() {
            File::open(grandparent)?.sync_all()?;
        }
    }
    let bytes = serde_json::to_vec(value).map_err(|error| Error::internal(error.to_string()))?;
    if bytes.len() as u64 > FILE_LIMIT {
        return Err(Error::rejected("hosted event inbox is full"));
    }
    let tmp = parent.join(format!(".{}.tmp", Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

fn config_lock(state: &Path) -> Result<impl Sized> {
    remote_cli::assignment_coordination_lock(
        state,
        remote_cli::AssignmentCoordinationLock::EventConfig,
        Instant::now() + Duration::from_secs(5),
    )
}

fn inbox_lock(state: &Path) -> Result<impl Sized> {
    remote_cli::assignment_coordination_lock(
        state,
        remote_cli::AssignmentCoordinationLock::EventInbox,
        Instant::now() + Duration::from_secs(5),
    )
}

pub(crate) fn validate_spawn_policy(policy: &SpawnPolicy) -> Result<SpawnPolicy> {
    if !policy.spawn_allowed {
        return Ok(SpawnPolicy {
            spawn_allowed: false,
            repos: Vec::new(),
            harnesses: Vec::new(),
            max_concurrent: 0,
        });
    }
    if policy.max_concurrent == 0 || policy.max_concurrent > 32 {
        return Err(Error::rejected(
            "spawn --max-concurrent must be between 1 and 32",
        ));
    }
    let mut harnesses = Vec::new();
    for raw in &policy.harnesses {
        let trimmed = raw.trim();
        if !super::contract::VALID_SPAWN_HARNESSES.contains(&trimmed) {
            return Err(Error::rejected(format!(
                "unsupported spawn harness '{trimmed}'"
            )));
        }
        if !harnesses.iter().any(|h| h == trimmed) {
            harnesses.push(trimmed.to_string());
        }
    }
    if harnesses.is_empty() {
        return Err(Error::rejected(
            "--allow-spawn requires at least one allowed harness",
        ));
    }
    let mut repos = Vec::new();
    for binding in &policy.repos {
        let name = binding.name.trim();
        if !super::contract::logical_repo_name(name) {
            return Err(Error::rejected(format!(
                "invalid logical spawn repo name '{name}'"
            )));
        }
        if repos.iter().any(|r: &SpawnRepoBinding| r.name == name) {
            return Err(Error::rejected(format!(
                "duplicate spawn repo logical name '{name}'"
            )));
        }
        let root = worktree::main_root(Path::new(&binding.path))?;
        repos.push(SpawnRepoBinding {
            name: name.to_string(),
            path: root.to_string_lossy().into_owned(),
        });
    }
    if repos.is_empty() {
        return Err(Error::rejected(
            "--allow-spawn requires at least one allowlisted repository",
        ));
    }
    Ok(SpawnPolicy {
        spawn_allowed: true,
        repos,
        harnesses,
        max_concurrent: policy.max_concurrent,
    })
}

pub(crate) fn authorize_spawn_locally(
    policy: Option<&SpawnPolicy>,
    spec: &SpawnSpec,
    active_spawn_lanes: u32,
) -> Result<PathBuf> {
    let Some(policy) = policy.filter(|p| p.spawn_allowed) else {
        return Err(Error::invalid(
            "spawn_not_allowed",
            "host daemon has not enabled opt-in spawn (--allow-spawn)",
        ));
    };
    if !policy.harnesses.iter().any(|h| h == &spec.provider) {
        return Err(Error::invalid(
            "spawn_target_not_allowed",
            format!(
                "harness '{}' is outside host daemon allowlist",
                spec.provider
            ),
        ));
    }
    let Some(repo) = policy.repos.iter().find(|r| r.name == spec.repo) else {
        return Err(Error::invalid(
            "spawn_target_not_allowed",
            format!("repo '{}' is outside host daemon allowlist", spec.repo),
        ));
    };
    if active_spawn_lanes >= policy.max_concurrent {
        return Err(Error::invalid(
            "runner_at_capacity",
            format!(
                "host daemon is at {}/{} concurrent spawned lanes",
                active_spawn_lanes, policy.max_concurrent
            ),
        ));
    }
    worktree::main_root(Path::new(&repo.path))
}

/// The daemon resolves real endpoint capabilities. Caller declarations do not
/// grant push, an actor, or another member's identity.
pub fn connect(
    state: &Path,
    target: &RemoteTarget,
    agent: &crate::store::Agent,
    fyi_only: bool,
    lane_name: Option<&str>,
    repo: Option<&Path>,
    spawn_policy: Option<SpawnPolicy>,
) -> Result<Value> {
    let validated_policy = spawn_policy
        .as_ref()
        .map(validate_spawn_policy)
        .transpose()?;
    let alias = agent.alias.as_str();
    let provider = agent.provider.as_str();
    let endpoint_kind = agent.endpoint_kind.as_str();
    alias_name(alias)?;
    let http = BoardHttp::open(target)?;
    let pinned = http.pinned_target()?;
    let identity = pinned
        .identity
        .as_ref()
        .ok_or_else(|| Error::rejected("member pin is missing"))?;
    let _lock = config_lock(state)?;
    let path = folder(state).join(format!("{}.workspace", pinned.org_id));
    let mut binding = if let Some(saved) = private_read::<WorkspaceBinding>(&path)? {
        if saved.endpoint != pinned.endpoint
            || saved.subject_id != identity.subject_id
            || saved.issuer != identity.issuer
        {
            return Err(Error::rejected("workspace identity is pinned; use a separate private native state for another member or issuer"));
        }
        saved
    } else {
        let runner_path = folder(state).join("runner.json");
        let runner_id = match private_read::<String>(&runner_path)? {
            Some(id) if prefixed_id(&id, "lri_") => id,
            Some(_) => return Err(Error::rejected("installed runner identity is invalid")),
            None => {
                let id = format!("lri_{}", Uuid::new_v4());
                atomic(&runner_path, &id)?;
                id
            }
        };
        WorkspaceBinding {
            version: 1,
            org: pinned.org.clone(),
            organization_id: pinned.org_id.clone(),
            endpoint: pinned.endpoint.clone(),
            subject_id: identity.subject_id.clone(),
            issuer: identity.issuer.clone(),
            runner_id,
            agents: Vec::new(),
            connected: true,
            lane_name: None,
            default_alias: None,
            resume_operation: None,
            spawn_policy: None,
        }
    };
    if let Some(policy) = validated_policy {
        binding.spawn_policy = if policy.spawn_allowed {
            Some(policy)
        } else {
            None
        };
    }
    let capabilities = crate::adapter::registry::capabilities_json(provider, endpoint_kind);
    let delivery = if capabilities["has_actor"] == true {
        "turn"
    } else if capabilities["has_actor"] == false {
        "pull"
    } else {
        return Err(Error::rejected(
            "endpoint has no declared delivery capability",
        ));
    };
    let adapter = format!("{provider}/{endpoint_kind}");
    if adapter.len() > 80 {
        return Err(Error::rejected("adapter name is too long"));
    }
    if let Some(agent) = binding.agents.iter_mut().find(|agent| agent.alias == alias) {
        agent.adapter = adapter;
        agent.delivery = delivery.to_string();
    } else {
        if binding.agents.len() >= 32 {
            return Err(Error::rejected(
                "at most 32 explicit agents may share a workspace runner",
            ));
        }
        binding.agents.push(AgentBinding {
            alias: alias.to_string(),
            agent_id: format!("lag_{}", Uuid::new_v4()),
            adapter,
            delivery: delivery.to_string(),
        });
    }
    if !fyi_only {
        http.into_coordinator()?
            .configure(repo, lane_name, Some(alias))?;
        binding.lane_name = lane_name.map(str::to_string);
        binding.default_alias = Some(alias.to_string());
        binding.resume_operation = Some(operation_id());
    }
    binding.connected = true;
    atomic(&path, &binding)?;
    Ok(
        json!({"configured": true, "organization_id": binding.organization_id, "runner_id": binding.runner_id, "alias": alias, "default_alias": binding.default_alias, "agents": binding.agents}),
    )
}

pub fn disconnect(state: &Path, org: &str) -> Result<Value> {
    if !hosted_id(org) {
        return Err(Error::rejected("invalid workspace id"));
    }
    let _lock = config_lock(state)?;
    let path = folder(state).join(format!("{org}.workspace"));
    if let Some(mut binding) = private_read::<WorkspaceBinding>(&path)? {
        binding.connected = false;
        binding.default_alias = None;
        atomic(&path, &binding)?;
        // Stable workspace agent IDs are retained across disconnect/reconnect.
        // A failed hosted unregister never re-enables local delivery.
        let unregister: Result<()> = (|| {
            let mut http = BoardHttp::open(&binding.target())?;
            let body = json!({"version": DIRECTORY_VERSION, "runner_id": binding.runner_id, "agents": [], "default_agent_id": null});
            let reply = http.send(
                "POST",
                &format!("/__platform/hosted-cadence/{org}/local-agents"),
                Some(&body),
            )?;
            if !(200..300).contains(&reply.status) {
                return Err(Error::rejected("directory unregister was refused"));
            }
            Ok(())
        })();
        return Ok(
            json!({"configured": false, "stopped": false, "reported": false, "directory_unregistered": unregister.is_ok()}),
        );
    }
    Ok(json!({"configured": false, "stopped": false, "reported": false}))
}

pub fn bindings(state: &Path) -> Result<Vec<WorkspaceBinding>> {
    let entries = match fs::read_dir(folder(state)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut result = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry
            .path()
            .extension()
            .is_some_and(|ext| ext == "workspace")
        {
            let binding = private_read::<WorkspaceBinding>(&entry.path())?
                .ok_or_else(|| Error::rejected("workspace binding disappeared"))?;
            if binding.version != 1
                || !hosted_id(&binding.organization_id)
                || binding.agents.len() > 32
                || entry.path() != binding.path(state)
            {
                return Err(Error::rejected("workspace event binding is invalid"));
            }
            if binding.connected {
                result.push(binding);
            }
        }
    }
    Ok(result)
}

fn load_inbox(state: &Path, binding: &WorkspaceBinding) -> Result<Inbox> {
    let inbox = private_read::<Inbox>(&binding.inbox_path(state))?.unwrap_or_else(|| Inbox {
        version: 1,
        organization_id: binding.organization_id.clone(),
        endpoint: binding.endpoint.clone(),
        subject_id: binding.subject_id.clone(),
        issuer: binding.issuer.clone(),
        cursor: 0,
        initialized: false,
        resumed_operation: None,
        selected_operation: None,
        recovery_watermark: None,
        recovery_notice_after: None,
        entries: Vec::new(),
        reread_assignments: false,
    });
    if inbox.version != 1
        || inbox.organization_id != binding.organization_id
        || inbox.endpoint != binding.endpoint
        || inbox.subject_id != binding.subject_id
        || inbox.issuer != binding.issuer
        || inbox.entries.len() > INBOX_LIMIT
    {
        return Err(Error::rejected(
            "event inbox belongs to another workspace member or issuer",
        ));
    }
    Ok(inbox)
}

pub fn observe(state: &Path, org: &str, clear: bool) -> Result<Value> {
    if !hosted_id(org) {
        return Err(Error::rejected("invalid workspace id"));
    }
    let _lock = inbox_lock(state)?;
    let path = folder(state).join(format!("{org}.inbox"));
    let Some(mut inbox) = private_read::<Inbox>(&path)? else {
        return Ok(json!({"cursor": 0, "entries": []}));
    };
    let value = json!({"cursor": inbox.cursor, "entries": inbox.entries, "recovering": !inbox.initialized, "recovery_watermark": inbox.recovery_watermark, "recovery_notice_after": inbox.recovery_notice_after, "capacity": INBOX_LIMIT});
    if clear {
        // Pending invalidations must survive observation/clear and restart.
        inbox
            .entries
            .retain(|entry| entry["type"] != "agent_notified" || entry.get("notice").is_none());
        atomic(&path, &inbox)?;
    }
    Ok(value)
}

/// Notice recovery shares the assignment snapshot's watermark. Progress is
/// durable per page: a full private inbox backpressures without skipping cloud
/// history, and an explicit inbox --clear lets recovery continue from that page.
fn recover_notices(
    state: &Path,
    binding: &WorkspaceBinding,
    http: &mut BoardHttp,
    stop: &AtomicBool,
    notify: &dyn Fn(),
) -> Result<Inbox> {
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err(Error::rejected("workspace recovery stopped"));
        }
        let prior = {
            let _lock = inbox_lock(state)?;
            load_inbox(state, binding)?
        };
        let watermark = prior
            .recovery_watermark
            .ok_or_else(|| Error::rejected("notice recovery watermark is missing"))?;
        let mut path = format!(
            "/__platform/hosted-cadence/{}/local-agents/notices?watermark={watermark}",
            binding.organization_id
        );
        if let Some(after) = &prior.recovery_notice_after {
            path.push_str(&format!("&after_id={after}"));
        }
        let reply = http.send("GET", &path, None)?;
        if reply.status != 200
            || reply.body["version"] != DIRECTORY_VERSION
            || reply.body["watermark"].as_u64() != Some(watermark)
        {
            return Err(Error::rejected("notice recovery contract changed"));
        }
        let notices = reply.body["notices"]
            .as_array()
            .filter(|rows| rows.len() <= 50)
            .ok_or_else(|| Error::rejected("notice recovery page is invalid"))?;
        let mut after = prior.recovery_notice_after.clone();
        let mut recovered = Vec::new();
        for notice in notices {
            let id = notice["notice_id"]
                .as_str()
                .filter(|id| prefixed_id(id, "lan_"))
                .ok_or_else(|| Error::rejected("notice recovery identity is invalid"))?;
            let seq = notice["created_seq"]
                .as_u64()
                .filter(|seq| *seq > 0 && *seq <= watermark)
                .ok_or_else(|| Error::rejected("notice recovery sequence is invalid"))?;
            if after.as_ref().is_some_and(|after| id <= after.as_str())
                || notice["version"] != DIRECTORY_VERSION
                || notice["kind"] != "fyi"
                || !notice["agent_id"]
                    .as_str()
                    .is_some_and(|id| prefixed_id(id, "lag_"))
                || notice["text"]
                    .as_str()
                    .is_none_or(|text| text.len() > 16000)
            {
                return Err(Error::rejected("notice recovery did not advance safely"));
            }
            after = Some(id.to_string());
            recovered.push(
                json!({"version": VERSION, "type": "agent_notified", "seq": seq,
                "agent_id": notice["agent_id"], "notice_id": id, "kind": "fyi", "notice": notice}),
            );
        }
        let complete = match &reply.body["after_id"] {
            Value::Null => true,
            Value::String(next)
                if after.as_ref() == Some(next)
                    && prior.recovery_notice_after.as_ref() != Some(next) =>
            {
                false
            }
            _ => return Err(Error::rejected("notice recovery continuation is invalid")),
        };
        let _lock = inbox_lock(state)?;
        let mut inbox = load_inbox(state, binding)?;
        for event in recovered {
            if inbox
                .entries
                .iter()
                .any(|prior| prior["notice_id"] == event["notice_id"])
            {
                continue;
            }
            if inbox.entries.len() >= INBOX_LIMIT {
                return Err(Error::rejected(
                    "hosted inbox is full; display and clear FYIs to continue recovery",
                ));
            }
            inbox.entries.push(event);
        }
        inbox.recovery_notice_after = after;
        if complete {
            inbox.cursor = watermark;
            inbox.initialized = true;
            inbox.recovery_watermark = None;
            inbox.recovery_notice_after = None;
            inbox.resumed_operation = binding.resume_operation.clone();
        }
        atomic(&binding.inbox_path(state), &inbox)?;
        drop(_lock);
        notify();
        if complete {
            return Ok(inbox);
        }
    }
}

fn hostname_label() -> Option<String> {
    let raw = std::fs::read_to_string("/etc/hostname")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())?;
    let trimmed: String = raw.trim().chars().take(120).collect();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn spawn_manifest_json(policy: Option<&SpawnPolicy>, active_lanes: u32) -> Value {
    match policy {
        Some(policy) if policy.spawn_allowed => json!({
            "spawn_allowed": true,
            "repos": policy.repos.iter().map(|r| r.name.clone()).collect::<Vec<_>>(),
            "harnesses": policy.harnesses,
            "max_concurrent": policy.max_concurrent,
            "active_lanes": active_lanes.min(32),
        }),
        _ => json!({
            "spawn_allowed": false,
            "repos": [],
            "harnesses": [],
            "max_concurrent": 0,
            "active_lanes": 0,
        }),
    }
}

fn register(
    http: &mut BoardHttp,
    binding: &WorkspaceBinding,
    sessions: &[String],
    select_default: bool,
    client_agent_id: &str,
    snapshot: &RunnerRuntimeSnapshot,
) -> Result<()> {
    let agents: Vec<Value> = binding
        .agents
        .iter()
        .zip(sessions)
        .map(|(agent, session)| {
            let mut item = json!({
                "agent_id": agent.agent_id,
                "label": agent.alias,
                "adapter": agent.adapter,
                "delivery": agent.delivery,
                "session_id": session,
                "client_agent_id": client_agent_id,
            });
            if let Some(act) = snapshot.agents.get(&agent.alias) {
                let mut activity = json!({ "status": act.status });
                if let Some(summary) = act.summary.as_deref().filter(|s| !s.is_empty()) {
                    activity["summary"] = json!(summary.chars().take(240).collect::<String>());
                }
                if let Some(issue_id) = act.issue_id.as_deref().filter(|s| !s.is_empty()) {
                    activity["issue_id"] = json!(issue_id);
                }
                if let Some(updated_at) = act.updated_at.as_deref() {
                    activity["updated_at"] = json!(updated_at);
                }
                item["activity"] = activity;
            }
            item
        })
        .collect();
    let mut body = json!({
        "version": DIRECTORY_VERSION,
        "runner_id": binding.runner_id,
        "platform": std::env::consts::OS,
        "spawn_manifest": spawn_manifest_json(binding.spawn_policy(), snapshot.active_spawn_lanes),
        "agents": agents,
    });
    if let Some(host_label) = hostname_label() {
        body["host_label"] = json!(host_label);
    }
    if select_default {
        body["default_agent_id"] = json!(binding
            .default_alias
            .as_ref()
            .and_then(|alias| binding.agents.iter().find(|agent| &agent.alias == alias))
            .map(|agent| &agent.agent_id));
    }
    let reply = http.send(
        "POST",
        &format!(
            "/__platform/hosted-cadence/{}/local-agents",
            binding.organization_id
        ),
        Some(&body),
    )?;
    if !(200..300).contains(&reply.status) || reply.body["version"] != DIRECTORY_VERSION {
        return Err(Error::rejected(
            "workspace refused explicit local agent registration",
        ));
    }
    Ok(())
}

fn is_assignment_default(http: &mut impl CoordHttp, binding: &WorkspaceBinding) -> Result<bool> {
    let Some(default) = binding
        .default_alias
        .as_ref()
        .and_then(|alias| binding.agents.iter().find(|agent| &agent.alias == alias))
    else {
        return Ok(false);
    };
    let mut after: Option<String> = None;
    loop {
        let mut path = format!(
            "/__platform/hosted-cadence/{}/local-agents",
            binding.organization_id
        );
        if let Some(after) = &after {
            path.push_str(&format!("?after_id={after}"));
        }
        let reply = http.send("GET", &path, None)?;
        if reply.status != 200 || reply.body["version"] != DIRECTORY_VERSION {
            return Err(Error::rejected("workspace directory is unavailable"));
        }
        let agents = reply.body["agents"]
            .as_array()
            .filter(|agents| agents.len() <= 50)
            .ok_or_else(|| Error::rejected("workspace directory page is invalid"))?;
        for agent in agents {
            if agent["owner_subject_id"] == binding.subject_id
                && agent["default_assignment_alias"] == true
            {
                if agent["agent_id"] != default.agent_id || agent["runner_id"] != binding.runner_id
                {
                    return Ok(false);
                }
                if agent["registration_state"] != "current" {
                    return Err(Error::busy_coded("registration_pending", "the selected local agent needs its current credential registration refreshed"));
                }
                return Ok(true);
            }
        }
        match &reply.body["after_id"] {
            Value::Null => return Ok(false),
            Value::String(next)
                if prefixed_id(next, "lag_") && after.as_ref().is_none_or(|prior| next > prior) =>
            {
                after = Some(next.clone())
            }
            _ => return Err(Error::rejected("workspace directory did not advance")),
        }
    }
}

fn guarded_http(
    target: &RemoteTarget,
    lifetime: &Arc<dyn Fn() -> bool + Send + Sync>,
) -> Result<BoardHttp> {
    if !lifetime() {
        return Err(Error::busy_coded(
            "binding_cancelled",
            "workspace binding stopped or changed",
        ));
    }
    let mut http = BoardHttp::open(target)?;
    http.set_request_guard(lifetime.clone());
    Ok(http)
}

/// An activation can return Ok with per-row refusals. Only an authoritative
/// terminal/block or transfer to another claimant settles such an obligation;
/// a queued/running row after a transient failure remains durable pending work.
fn pickup_reconciled<H: CoordHttp>(coord: &mut Coordinator<H>, value: &Value) -> Result<()> {
    coord.ensure_active()?;
    let refused = value["refused"].as_array();
    let Some(refused) = refused.filter(|rows| !rows.is_empty()) else {
        return Ok(());
    };
    let client = coord.client_agent_id()?;
    for refusal in refused {
        // This client will never settle a kind it cannot run, so waiting for
        // one would hold back every later event.
        if refusal["code"] == "unsupported_work_kind" {
            continue;
        }
        let id = refusal["assignment_id"]
            .as_str()
            .filter(|id| prefixed_id(id, "hla_"))
            .ok_or_else(|| Error::rejected("pickup refusal has no assignment identity"))?;
        let path = format!("{}/{id}", coord.base());
        let reply = coord.http.send("GET", &path, None)?;
        coord.ensure_active()?;
        match reply.status {
            403 | 404 => continue,
            200 => {
                let row = coord.parse_owned(&reply.body)?;
                if row.assignment_id != id {
                    return Err(Error::rejected(
                        "pickup reconciliation named another assignment",
                    ));
                }
                coord.remember_discovered(&row)?;
                if attempt_ended(&row.state)
                    || row.target.as_ref() != coord.subject_id.as_ref()
                    || row.state == "blocked" && refusal["code"] == "assignment_blocked"
                    || matches!(row.state.as_str(), "running" | "blocked")
                        && row
                            .client_agent_id
                            .as_ref()
                            .is_some_and(|owner| owner != &client)
                {
                    continue;
                }
            }
            _ => {
                return Err(Error::busy_coded(
                    "pickup_pending",
                    "the assignment pickup is awaiting authoritative reconciliation",
                ))
            }
        }
        return Err(Error::busy_coded(
            "pickup_pending",
            "the assignment remains queued or running after an unsuccessful local pickup",
        ));
    }
    Ok(())
}
