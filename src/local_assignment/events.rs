//! Daemon-owned outbound hosted events. HTTPS remains the assignment authority.
use super::http::BoardHttp;
use super::*;
use std::collections::BTreeMap;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use tungstenite::Message;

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

/// Each thread owns exactly one workspace socket. A stop flag is checked at
/// bounded socket deadlines; no inbound listener or session discovery exists.
pub fn run(
    state: PathBuf,
    binding: WorkspaceBinding,
    stop: Arc<AtomicBool>,
    runtime: EventRuntime,
) {
    let sessions: Vec<String> = binding
        .agents
        .iter()
        .map(|_| format!("las_{}", Uuid::new_v4()))
        .collect();
    let runtime = Arc::new(runtime);
    // A replacement configuration cannot overlap the old workspace socket.
    let _owner = loop {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        if let Ok(lock) = remote_cli::assignment_coordination_lock(
            &state,
            remote_cli::AssignmentCoordinationLock::WorkspaceOwner {
                organization: &binding.organization_id,
            },
            Instant::now() + Duration::from_millis(250),
        ) {
            break lock;
        }
    };
    let lifetime: Arc<dyn Fn() -> bool + Send + Sync> = {
        let state = state.clone();
        let binding = binding.clone();
        let stop = stop.clone();
        Arc::new(move || {
            !stop.load(Ordering::SeqCst)
                && private_read::<WorkspaceBinding>(&binding.path(&state))
                    .ok()
                    .flatten()
                    .as_ref()
                    == Some(&binding)
        })
    };
    let (pending, receive) = std::sync::mpsc::sync_channel::<()>(1);
    // One writer per binding. A recovery watermark must not overtake an
    // in-flight inbox claim, or a cancellation can be consumed unseen.
    // Never hold this while waiting for socket traffic or an inbox wake.
    let assignment_pass = Arc::new(std::sync::Mutex::new(()));
    let processor = {
        let assignment_pass = Arc::clone(&assignment_pass);
        let state = state.clone();
        let binding = binding.clone();
        let stop = stop.clone();
        let runtime = Arc::clone(&runtime);
        let lifetime = lifetime.clone();
        std::thread::spawn(move || {
            let mut retry = false;
            while !stop.load(Ordering::SeqCst) {
                let wake = if retry {
                    receive.recv_timeout(Duration::from_secs(5)).map_err(|_| ())
                } else {
                    receive.recv().map_err(|_| ())
                };
                if wake.is_err() && !retry {
                    break;
                }
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let result = (|| {
                    let target = binding.target();
                    let mut http = guarded_http(&target, &lifetime)?;
                    let mut coord = guarded_http(&target, &lifetime)?.into_coordinator()?;
                    coord.delivery_guard = Some(lifetime.clone());
                    let mut deliver = |kickoff: &Kickoff| {
                        deliver_event_kickoff(&state, &binding, &runtime, &lifetime, kickoff)
                    };
                    let _pass = assignment_pass.lock().unwrap_or_else(|e| e.into_inner());
                    process(
                        &state,
                        &binding,
                        &mut coord,
                        &mut http,
                        runtime.as_ref(),
                        &mut deliver,
                        &stop,
                    )
                })();
                (runtime.notify)();
                retry = result.is_err();
            }
        })
    };
    let mut retry = Duration::from_secs(1);
    while !stop.load(Ordering::SeqCst) {
        let result = session(
            &state,
            SessionRegistration {
                binding: &binding,
                sessions: &sessions,
                assignment_pass: &assignment_pass,
            },
            &stop,
            runtime.as_ref(),
            &pending,
            &lifetime,
        );
        if stop.load(Ordering::SeqCst) {
            break;
        }
        if result.is_ok() {
            retry = Duration::from_secs(1);
        }
        let deadline = Instant::now() + retry;
        while Instant::now() < deadline && !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(50));
        }
        retry = (retry * 2).min(Duration::from_secs(30));
    }
    drop(pending);
    // No network join on daemon shutdown. The stop-checked send closure fences
    // any context read still finishing; process exit bounds the detached read.
    drop(processor);
}

struct SessionRegistration<'a> {
    binding: &'a WorkspaceBinding,
    sessions: &'a [String],
    assignment_pass: &'a std::sync::Mutex<()>,
}

#[allow(clippy::too_many_arguments)]
fn deliver_assignments<F: FnMut(&Kickoff) -> Result<Value>, H: CoordHttp>(
    state: &Path,
    binding: &WorkspaceBinding,
    coord: &mut Coordinator<H>,
    http: &mut impl CoordHttp,
    runtime: &EventRuntime,
    rows: Vec<Assignment>,
    resume_blocked: bool,
    deliver: &mut F,
) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let needs_default = rows
        .iter()
        .any(|row| row.target_agent_id.is_none() && row.spawn.is_none() && row.resume.is_none());
    let allow_default = if needs_default {
        is_assignment_default(http, binding)?
    } else {
        false
    };
    let stored_repo = coord.with_ledger(|ledger| Ok(ledger.repo.clone()))?;
    let seat_root = stored_repo
        .as_deref()
        .map(|raw| worktree::main_root(Path::new(raw)))
        .transpose()?;
    let seat_aliases: BTreeMap<String, String> = binding
        .agents
        .iter()
        .map(|agent| (agent.agent_id.clone(), agent.alias.clone()))
        .collect();
    let mut resolve = |row: &Assignment| -> Result<Option<PickupTarget>> {
        if row.action == "resume" || row.resume.is_some() {
            let Some(spec) = row.resume.as_ref() else {
                return Err(Error::invalid(
                    "resume_spec_missing",
                    "resume assignment is missing its resume target",
                ));
            };
            if spec.runner_id != binding.runner_id {
                return Ok(None);
            }
            return Ok(Some(PickupTarget::Resume {
                spec: spec.clone(),
                seat_aliases: seat_aliases.clone(),
            }));
        }
        if let Some(spec) = row.spawn.as_ref() {
            if spec.runner_id != binding.runner_id {
                return Ok(None);
            }
            if row.is_pinned_review() {
                let profile_id = spec.profile_id.as_deref().ok_or_else(|| {
                    Error::invalid(
                        "reviewer_profile_missing",
                        "local staged review spawn requires a profile_id",
                    )
                })?;
                if spec.review_role.is_none() {
                    optional_reviewer_auth_dir(state, &binding.org, profile_id)?;
                }
            }
            let active_lanes = (runtime.snapshot)(binding).active_spawn_lanes;
            let repo_root = authorize_spawn_locally(binding.spawn_policy(), spec, active_lanes)?;
            return Ok(Some(PickupTarget::Spawn {
                spec: spec.clone(),
                repo_root,
            }));
        }
        if let Some(target_agent_id) = row.target_agent_id.as_deref() {
            let Some(agent) = binding
                .agents
                .iter()
                .find(|candidate| candidate.agent_id == target_agent_id)
            else {
                return Ok(None);
            };
            let Some(repo_root) = seat_root.clone() else {
                return Err(Error::invalid(
                    "repo_required",
                    "connect this seat with --repo before claiming work",
                ));
            };
            return Ok(Some(PickupTarget::Seat {
                alias: agent.alias.clone(),
                repo_root,
            }));
        }
        if !allow_default {
            return Ok(None);
        }
        let Some(default_alias) = binding.default_alias() else {
            return Ok(None);
        };
        let Some(repo_root) = seat_root.clone() else {
            return Ok(None);
        };
        Ok(Some(PickupTarget::Seat {
            alias: default_alias.to_string(),
            repo_root,
        }))
    };
    let mut started_reviews = BTreeMap::new();
    let mut spawn_actor = |spec: &SpawnSpec, worktree: &Path, claim: &SpawnClaim<'_>| {
        let actor = (runtime.spawn_worker)(spec, worktree, claim)?;
        if let Some(review) = &claim.review {
            started_reviews.insert(claim.assignment_id.to_string(), review.clone());
        }
        Ok(actor)
    };
    let mut resume_actor =
        |spec: &ResumeSpec, alias: &str, worktree: &Path, assignment_id: &str, is_seat: bool| {
            (runtime.resume_worker)(spec, alias, worktree, assignment_id, is_seat)
        };
    let picked = coord.pickup_rows_routed(
        rows,
        binding.lane_name.as_deref(),
        resume_blocked,
        binding.default_alias.as_deref(),
        Some(&binding.runner_id),
        &mut resolve,
        &mut spawn_actor,
        &mut resume_actor,
        deliver,
    )?;
    if let Some(refused) = picked["refused"].as_array() {
        for item in refused {
            if let Some(id) = item["assignment_id"].as_str() {
                // Do not tear down somebody else's fenced claim. A reviewer
                // we just started but failed to deliver to is ours to stop.
                let started = started_reviews.get(id);
                if item["code"] != "fenced" || started.is_some() {
                    (runtime.on_terminal)(id, started);
                }
            }
        }
    }
    pickup_reconciled(coord, &picked)
}

/// Observe owners *before* the authoritative read. Only the observed claim
/// can be released: a concurrent handoff may already have replaced it.
/// A running replay needs neither a second slot nor another kickoff.
fn reconcile_reviews(
    rows: &mut Vec<Assignment>,
    mut observed: BTreeMap<String, ReviewClaim>,
    on_terminal: &dyn Fn(&str, Option<&ReviewClaim>),
) {
    if observed.is_empty() {
        return;
    }
    rows.retain(|row| {
        let Some(owner) = observed.remove(&row.assignment_id) else {
            return true;
        };
        if row.generation < owner.generation
            || (row.generation == owner.generation
                && row.state == "running"
                && row.claim_id.as_deref() == Some(owner.claim_id.as_str()))
        {
            return false;
        }
        on_terminal(&row.assignment_id, Some(&owner));
        true
    });
    // An exhausted snapshot that no longer contains our assignment also
    // ends custody. A one-row event read passes only that row's owner.
    for (id, owner) in observed {
        on_terminal(&id, Some(&owner));
    }
}

fn invalidates_claim(event: &Value, id: &str, generation: u64) -> bool {
    event["type"] == "assignment_changed"
        && event["assignment_id"] == id
        && event["generation"].as_u64().is_some_and(|new| {
            new > generation
                || (new == generation
                    && matches!(
                        event["state"].as_str(),
                        Some("result" | "failed" | "cancelled")
                    ))
        })
}

// The event is already sufficient to *remove* authority. A failed or stale GET
// must neither extend this claim nor revoke a replacement that superseded it.
fn revoke_invalidated_review(
    event: &Value,
    owners: &mut BTreeMap<String, ReviewClaim>,
    on_terminal: &dyn Fn(&str, Option<&ReviewClaim>),
) {
    if let Some(id) = event["assignment_id"].as_str() {
        if let Some(owner) = owners.get(id) {
            if invalidates_claim(event, id, owner.generation) {
                on_terminal(id, Some(owner));
                owners.remove(id);
            }
        }
    }
}

// Serialize only the final local enqueue with inbox persistence, not the
// network call or worker startup. The socket ACK follows that persistence.
fn send_if_current(
    state: &Path,
    binding: &WorkspaceBinding,
    kickoff: &Kickoff,
    send: impl FnOnce() -> Result<Value>,
) -> Result<Value> {
    let _lock = inbox_lock(state)?;
    let inbox = load_inbox(state, binding)?;
    if inbox
        .entries
        .iter()
        .any(|event| invalidates_claim(event, kickoff.assignment_id, kickoff.generation))
    {
        return Err(Error::invalid(
            "fenced",
            "review invalidated before delivery",
        ));
    }
    send()
}

fn deliver_event_kickoff(
    state: &Path,
    binding: &WorkspaceBinding,
    runtime: &EventRuntime,
    lifetime: &Arc<dyn Fn() -> bool + Send + Sync>,
    kickoff: &Kickoff,
) -> Result<Value> {
    let check_binding = || {
        if !lifetime() {
            return Err(Error::busy_coded(
                "binding_cancelled",
                "workspace binding stopped or changed",
            ));
        }
        Ok(())
    };
    check_binding()?;
    let sent = super::delivery::deliver_kickoff_with_adapter(
        &binding.target(),
        state,
        kickoff,
        30,
        &|| binding.adapter_for(kickoff.alias).map(str::to_string),
        &|params| {
            let send = || {
                check_binding()?;
                (runtime.send)(kickoff, params)
            };
            if kickoff.review.is_some() {
                send_if_current(state, binding, kickoff, send)
            } else {
                send()
            }
        },
    )?;
    (runtime.on_kickoff)(kickoff);
    Ok(sent)
}

fn session(
    state: &Path,
    registration: SessionRegistration<'_>,
    stop: &AtomicBool,
    runtime: &EventRuntime,
    pending: &std::sync::mpsc::SyncSender<()>,
    lifetime: &Arc<dyn Fn() -> bool + Send + Sync>,
) -> Result<()> {
    let SessionRegistration {
        binding,
        sessions,
        assignment_pass,
    } = registration;
    let target = binding.target();
    let mut http = guarded_http(&target, lifetime)?;
    let mut inbox = {
        let _lock = inbox_lock(state)?;
        load_inbox(state, binding)?
    };
    let mut coord = guarded_http(&target, lifetime)?.into_coordinator()?;
    coord.delivery_guard = Some(lifetime.clone());
    coord.ensure_active()?;
    let snap = (runtime.snapshot)(binding);
    // A new credential for this same pinned member must refresh the directory
    // credential fence while retaining stable IDs/session, spawn policy, and status.
    register(
        &mut http,
        binding,
        sessions,
        binding.resume_operation.is_some() && inbox.selected_operation != binding.resume_operation,
        &coord.client_agent_id()?,
        &snap,
    )?;
    {
        let _lock = inbox_lock(state)?;
        inbox = load_inbox(state, binding)?;
        inbox.selected_operation = binding.resume_operation.clone();
        atomic(&binding.inbox_path(state), &inbox)?;
    }
    let mut deliver =
        |kickoff: &Kickoff| deliver_event_kickoff(state, binding, runtime, lifetime, kickoff);
    if !inbox.initialized {
        let _pass = assignment_pass.lock().unwrap_or_else(|e| e.into_inner());
        if inbox.recovery_watermark.is_none() {
            let owners = (runtime.snapshot)(binding).reviews;
            let (watermark, mut rows) = coord.snapshot()?;
            if watermark < inbox.cursor {
                return Err(Error::rejected("snapshot watermark regressed"));
            }
            if !stop.load(Ordering::SeqCst) {
                reconcile_reviews(&mut rows, owners, runtime.on_terminal.as_ref());
                let resume = binding.resume_operation.is_some()
                    && inbox.resumed_operation != binding.resume_operation;
                deliver_assignments(
                    state,
                    binding,
                    &mut coord,
                    &mut http,
                    runtime,
                    rows,
                    resume,
                    &mut deliver,
                )?;
            }
            let _lock = inbox_lock(state)?;
            inbox = load_inbox(state, binding)?;
            inbox.recovery_watermark = Some(watermark);
            inbox.recovery_notice_after = None;
            atomic(&binding.inbox_path(state), &inbox)?;
        }
        inbox = recover_notices(state, binding, &mut http, stop, runtime.notify.as_ref())?;
    } else {
        let resume = binding.resume_operation.is_some()
            && inbox.resumed_operation != binding.resume_operation;
        if resume || inbox.reread_assignments {
            let _pass = assignment_pass.lock().unwrap_or_else(|e| e.into_inner());
            let owners = (runtime.snapshot)(binding).reviews;
            let (_, mut rows) = coord.snapshot()?;
            if !stop.load(Ordering::SeqCst) {
                reconcile_reviews(&mut rows, owners, runtime.on_terminal.as_ref());
                deliver_assignments(
                    state,
                    binding,
                    &mut coord,
                    &mut http,
                    runtime,
                    rows,
                    resume,
                    &mut deliver,
                )?;
            }
            let _lock = inbox_lock(state)?;
            inbox = load_inbox(state, binding)?;
            inbox.reread_assignments = false;
            if resume {
                inbox.resumed_operation = binding.resume_operation.clone();
            }
            atomic(&binding.inbox_path(state), &inbox)?;
        }
    }
    let mut socket = http.events_socket(inbox.cursor, &binding.runner_id)?;
    let _ = pending.try_send(());
    let renewed = Instant::now() + Duration::from_secs(60);
    while !stop.load(Ordering::SeqCst) && Instant::now() < renewed {
        let message = match socket.read() {
            Ok(message) => message,
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue
            }
            Err(_) => return Err(Error::rejected("hosted event stream disconnected")),
        };
        let text = match message {
            Message::Text(text) => text,
            Message::Ping(_) | Message::Pong(_) => {
                let _ = socket.flush();
                continue;
            }
            Message::Close(_) => break,
            _ => return Err(Error::rejected("hosted event frame is not text")),
        };
        let event: Value = serde_json::from_str(text.as_ref())
            .map_err(|_| Error::rejected("hosted event frame is invalid"))?;
        if event["version"] != VERSION {
            return Err(Error::rejected("hosted event version is invalid"));
        }
        let retain = match event["type"].as_str() {
            Some("ready") => continue,
            Some("error") => {
                if matches!(
                    event["code"].as_str(),
                    Some("replay_gap" | "resync_required")
                ) {
                    let _lock = inbox_lock(state)?;
                    inbox = load_inbox(state, binding)?;
                    inbox.initialized = false;
                    atomic(&binding.inbox_path(state), &inbox)?;
                }
                return Err(Error::rejected(
                    "hosted event stream requires reconnect or reconciliation",
                ));
            }
            Some("assignment_changed") => {
                if !event["assignment_id"]
                    .as_str()
                    .is_some_and(|id| prefixed_id(id, "hla_"))
                    || event["generation"]
                        .as_u64()
                        .is_none_or(|generation| generation == 0)
                    || !matches!(
                        event["state"].as_str(),
                        Some(
                            "waiting"
                                | "queued"
                                | "running"
                                | "blocked"
                                | "failed"
                                | "result"
                                | "cancelled"
                        )
                    )
                {
                    return Err(Error::rejected("assignment event is invalid"));
                }
                true
            }
            Some("agent_notified") => {
                if event["kind"] != "fyi"
                    || !event["notice_id"]
                        .as_str()
                        .is_some_and(|id| prefixed_id(id, "lan_"))
                    || !event["agent_id"]
                        .as_str()
                        .is_some_and(|id| prefixed_id(id, "lag_"))
                {
                    return Err(Error::rejected("agent notice event is invalid"));
                }
                true
            }
            // A newer board's event: acknowledged so the stream keeps moving,
            // never kept or acted on. It may be the only signal for a change,
            // so `record_event` asks for a snapshot on the next session.
            Some(_) => false,
            None => return Err(Error::rejected("hosted event type is invalid")),
        };
        let seq = event["seq"]
            .as_u64()
            .filter(|seq| *seq > 0)
            .ok_or_else(|| Error::rejected("event sequence is invalid"))?;
        {
            let _lock = inbox_lock(state)?;
            inbox = load_inbox(state, binding)?;
            if record_event(&mut inbox, event, seq, retain)? {
                atomic(&binding.inbox_path(state), &inbox)?;
            }
        }
        socket
            .send(Message::Text(
                json!({"version": VERSION, "type": "ack", "seq": seq})
                    .to_string()
                    .into(),
            ))
            .map_err(|_| Error::rejected("hosted event ACK failed"))?;
        let _ = pending.try_send(());
        (runtime.notify)();
    }
    let _ = socket.close(None);
    Ok(())
}

/// Apply one validated frame to the inbox. A skipped event still moves the
/// cursor and needs no inbox room, and it asks the next session to re-read
/// assignments over HTTPS. It keeps the cursor, so no retained event is dropped
/// and no notice recovery runs. True when the inbox changed and must be saved.
fn record_event(inbox: &mut Inbox, event: Value, seq: u64, retain: bool) -> Result<bool> {
    if seq <= inbox.cursor {
        return Ok(false);
    }
    if retain {
        if inbox.entries.len() >= INBOX_LIMIT {
            return Err(Error::rejected(
                "hosted event inbox is full; observe and clear FYI notices",
            ));
        }
        inbox.entries.push(event);
    } else {
        inbox.reread_assignments = true;
    }
    inbox.cursor = seq; // Recipient sequences are sparse, not contiguous.
    Ok(true)
}

fn process<F: FnMut(&Kickoff) -> Result<Value>, H: CoordHttp>(
    state: &Path,
    binding: &WorkspaceBinding,
    coord: &mut Coordinator<H>,
    http: &mut impl CoordHttp,
    runtime: &EventRuntime,
    deliver: &mut F,
    stop: &AtomicBool,
) -> Result<()> {
    let entries = {
        let _lock = inbox_lock(state)?;
        load_inbox(state, binding)?.entries
    };
    // Apply every persisted removal of authority before any fallible read or
    // pickup. A retained earlier event must not hold a later cancellation
    // behind a capacity refusal or a failed board request.
    for event in &entries {
        if event["type"] == "assignment_changed" {
            let id = event["assignment_id"]
                .as_str()
                .ok_or_else(|| Error::rejected("stored assignment event is invalid"))?;
            // A stale old-recipient invalidation still fences local custody,
            // even when its row is no longer visible over HTTPS.
            let generation = event["generation"].as_u64().unwrap_or(0);
            if matches!(
                event["state"].as_str(),
                Some("result" | "failed" | "cancelled" | "blocked" | "queued" | "waiting")
            ) {
                (runtime.on_terminal)(id, None);
            }
            let mut owners = (runtime.snapshot)(binding).reviews;
            owners.retain(|key, _| key == id);
            revoke_invalidated_review(event, &mut owners, runtime.on_terminal.as_ref());
            coord.with_ledger(|ledger| {
                for attempt in ledger
                    .attempts
                    .values_mut()
                    .filter(|attempt| attempt.assignment_id.as_deref() == Some(id))
                {
                    if attempt.generation.is_none_or(|prior| generation > prior) {
                        preserve_retry_lane_if_eligible(
                            attempt,
                            event["state"].as_str().unwrap_or(""),
                        );
                        retire_current_claim(attempt);
                        attempt.generation = Some(generation);
                        attempt.fenced = true;
                    }
                    if attempt.generation == Some(generation)
                        && matches!(
                            event["state"].as_str(),
                            Some("result" | "failed" | "cancelled")
                        )
                    {
                        attempt.state = event["state"].as_str().unwrap_or("cancelled").to_string();
                        attempt.fenced = true;
                    }
                }
                Ok(())
            })?;
        }
    }
    for event in entries {
        if stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        let seq = event["seq"].as_u64();
        if event["type"] == "assignment_changed" {
            let id = event["assignment_id"]
                .as_str()
                .ok_or_else(|| Error::rejected("stored assignment event is invalid"))?;
            let mut owners = (runtime.snapshot)(binding).reviews;
            owners.retain(|key, _| key == id);
            let path = format!("{}/{id}", coord.base());
            let reply = coord.http.send("GET", &path, None)?;
            let mut invalidated_read = false;
            let mut awaiting_current_event = false;
            let mut rows = match reply.status {
                200 => {
                    let row = coord.parse_owned(&reply.body)?;
                    if row.assignment_id != id {
                        return Err(Error::rejected("event read named another assignment"));
                    }
                    // A delayed read cannot recreate authority revoked by a
                    // later persisted event, even when no ledger row existed
                    // when the invalidations were applied.
                    let invalidated = if attempt_ended(&row.state) {
                        false
                    } else {
                        let _lock = inbox_lock(state)?;
                        load_inbox(state, binding)?.entries.iter().any(|pending| {
                            invalidates_claim(pending, &row.assignment_id, row.generation)
                        })
                    };
                    if invalidated {
                        invalidated_read = true;
                        awaiting_current_event =
                            invalidates_claim(&event, &row.assignment_id, row.generation);
                        Vec::new()
                    } else {
                        coord.remember_discovered(&row)?;
                        vec![row]
                    }
                }
                403 | 404 => Vec::new(),
                _ => return Err(Error::rejected("event assignment read was refused")),
            };
            // Keep the invalidation itself until readback catches up; otherwise
            // a stale nonterminal response could erase the durable fence.
            if awaiting_current_event {
                return Err(Error::busy_coded(
                    "pickup_pending",
                    "the assignment read has not caught up with its event",
                ));
            }
            // An invalidated stale read is not an authoritative absence.
            // The pre-pass already released the exact invalidated owner.
            if !invalidated_read {
                reconcile_reviews(&mut rows, owners, runtime.on_terminal.as_ref());
            }
            deliver_assignments(state, binding, coord, http, runtime, rows, false, deliver)?;
            let _lock = inbox_lock(state)?;
            let mut inbox = load_inbox(state, binding)?;
            inbox.entries.retain(|entry| entry["seq"].as_u64() != seq);
            atomic(&binding.inbox_path(state), &inbox)?;
        } else if event["type"] == "agent_notified" && event.get("notice").is_none() {
            let agent = event["agent_id"]
                .as_str()
                .ok_or_else(|| Error::rejected("stored agent notice is invalid"))?;
            let notice = event["notice_id"]
                .as_str()
                .ok_or_else(|| Error::rejected("stored notice identity is invalid"))?;
            let reply = http.send(
                "GET",
                &format!(
                    "/__platform/hosted-cadence/{}/local-agents/{agent}/notices/{notice}",
                    binding.organization_id
                ),
                None,
            )?;
            if reply.status != 200
                || reply.body["version"] != DIRECTORY_VERSION
                || reply.body["kind"] != "fyi"
                || reply.body["agent_id"] != agent
                || reply.body["notice_id"] != notice
                || reply.body["text"]
                    .as_str()
                    .is_none_or(|text| text.len() > 16000)
            {
                return Err(Error::rejected(
                    "workspace refused the informational notice",
                ));
            }
            let _lock = inbox_lock(state)?;
            let mut inbox = load_inbox(state, binding)?;
            if let Some(entry) = inbox
                .entries
                .iter_mut()
                .find(|entry| entry["seq"].as_u64() == seq)
            {
                entry["notice"] = reply.body;
            }
            atomic(&binding.inbox_path(state), &inbox)?;
            // Deliberately no agent_send, actor wake, or model call for FYI.
        }
    }
    Ok(())
}

#[cfg(test)]
mod record_event_tests {
    use super::*;

    fn inbox(cursor: u64) -> Inbox {
        Inbox {
            version: 1,
            organization_id: "ws_1".into(),
            endpoint: "https://example.test".into(),
            subject_id: "usr_1".into(),
            issuer: "https://issuer.test".into(),
            cursor,
            initialized: true,
            resumed_operation: None,
            selected_operation: None,
            recovery_watermark: None,
            recovery_notice_after: None,
            entries: Vec::new(),
            reread_assignments: false,
        }
    }

    #[test]
    fn review_snapshot_deduplicates_active_claims_and_revokes_obsolete_owners() {
        use std::cell::RefCell;

        let fixture: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/agenticos/omp-review-role.json"
        ))
        .unwrap();
        let assignment_id = |n: u32| format!("hla_00000000-0000-4000-8000-{n:012}");
        let claim_id = |n: u32| format!("hlc_00000000-0000-4000-8000-{n:012}");
        let row = |id, generation, claim, state: &str| {
            let mut value = fixture.clone();
            value["assignment_id"] = json!(assignment_id(id));
            value["generation"] = json!(generation);
            value["claim_id"] = json!(claim_id(claim));
            value["client_agent_id"] = json!("worker");
            value["state"] = json!(state);
            parse_assignment(&value).unwrap()
        };
        let owner = |generation, claim| ReviewClaim {
            generation,
            claim_id: claim_id(claim),
        };
        let observed = BTreeMap::from([
            (assignment_id(1), owner(2, 1)),
            (assignment_id(2), owner(2, 2)),
            (assignment_id(3), owner(2, 3)),
            (assignment_id(4), owner(2, 4)),
            (assignment_id(5), owner(2, 5)),
            (assignment_id(6), owner(2, 6)),
        ]);
        let mut rows = vec![
            row(1, 2, 1, "running"),
            row(2, 1, 2, "running"),
            row(3, 2, 3, "result"),
            row(4, 3, 7, "running"),
            row(5, 2, 8, "running"),
            row(7, 1, 9, "running"),
        ];
        let revoked = RefCell::new(Vec::new());
        reconcile_reviews(&mut rows, observed, &|id, claim| {
            revoked.borrow_mut().push((
                id.to_string(),
                claim.map(|claim| (claim.generation, claim.claim_id.clone())),
            ));
        });

        // The only occupied slot is already running: it must not be offered
        // to pickup again, and a stale observation cannot evict its successor.
        assert!(!rows.iter().any(|row| row.assignment_id == assignment_id(1)));
        assert!(!rows.iter().any(|row| row.assignment_id == assignment_id(2)));
        assert!(rows.iter().any(|row| row.assignment_id == assignment_id(7)));
        let mut revoked = revoked.into_inner();
        revoked.sort();
        assert_eq!(
            revoked,
            vec![
                (assignment_id(3), Some((2, claim_id(3)))),
                (assignment_id(4), Some((2, claim_id(4)))),
                (assignment_id(5), Some((2, claim_id(5)))),
                (assignment_id(6), Some((2, claim_id(6)))),
            ]
        );
    }

    #[test]
    fn an_unset_reread_flag_leaves_the_file_readable_by_an_older_client() {
        let text = serde_json::to_string(&inbox(1)).unwrap();
        assert!(!text.contains("reread_assignments"), "{text}");
        assert!(
            !serde_json::from_str::<Inbox>(&text)
                .unwrap()
                .reread_assignments
        );
    }

    /// Fails on any call: a refused row must settle without the board.
    struct NoCalls;

    impl CoordHttp for NoCalls {
        fn send(&mut self, _: &str, _: &str, _: Option<&Value>) -> Result<Reply> {
            panic!("a non-dev row reached the board");
        }
    }

    #[test]
    fn a_non_dev_row_settles_through_pickup_and_holds_nothing_back() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(
            dir.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let repo = tempfile::tempdir().unwrap();
        let init = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(repo.path())
            .status()
            .unwrap();
        assert!(init.success());
        let mut coord = Coordinator::open(
            NoCalls,
            "ws_1".into(),
            dir.path().into(),
            Some("usr_1".into()),
            Some("https://issuer.test".into()),
            String::new(),
        )
        .ok()
        .unwrap();
        let stored = repo.path().display().to_string();
        coord
            .with_ledger(|ledger| {
                ledger.repo = Some(stored.clone());
                Ok(())
            })
            .unwrap();
        let row = parse_assignment(&json!({
            "version": super::super::VERSION,
            "assignment_id": "hla_00000000-0000-4000-8000-000000000001",
            "organization_id": "ws_1",
            "issue_id": "CAD-1",
            "action": "start",
            "execution": "local",
            "state": "queued",
            "generation": 1,
            "claim_id": null,
            "target": "usr_1",
            "created_by_subject_id": "usr_2",
            "client_agent_id": null,
            "guidance": null,
            "reported_head_sha": null,
            "text": null,
            "kind": "review",
        }))
        .ok()
        .unwrap();
        let mut deliver = |_: &Kickoff| -> Result<Value> { panic!("work was delivered") };
        let picked = coord
            .pickup_rows(vec![row], None, false, Some("worker"), &mut deliver)
            .ok()
            .unwrap();
        assert_eq!(picked["refused"][0]["code"], "unsupported_work_kind");
        assert!(pickup_reconciled(&mut coord, &picked).is_ok());
    }

    #[test]
    fn a_skipped_event_moves_the_cursor_and_keeps_nothing() {
        let mut inbox = inbox(4);
        assert!(record_event(&mut inbox, json!({"type": "new"}), 9, false).unwrap());
        assert_eq!(inbox.cursor, 9);
        assert!(inbox.entries.is_empty());
        assert!(inbox.reread_assignments, "a skip must force a re-read");
        assert!(inbox.initialized, "a skip must not run notice recovery");
    }

    #[test]
    fn a_skipped_event_needs_no_inbox_room() {
        let mut inbox = inbox(4);
        inbox.entries = vec![json!({}); INBOX_LIMIT];
        assert!(record_event(&mut inbox, json!({"type": "new"}), 5, false).unwrap());
        assert_eq!(inbox.cursor, 5);
        assert_eq!(inbox.entries.len(), INBOX_LIMIT);
    }

    #[test]
    fn a_retained_event_is_kept_and_still_refused_when_full() {
        let mut roomy = inbox(4);
        assert!(record_event(&mut roomy, json!({"type": "x"}), 5, true).unwrap());
        assert_eq!(roomy.entries.len(), 1);
        assert!(!roomy.reread_assignments, "a known event needs no re-read");
        let mut full = inbox(4);
        full.entries = vec![json!({}); INBOX_LIMIT];
        assert!(record_event(&mut full, json!({"type": "x"}), 5, true).is_err());
        assert_eq!(full.cursor, 4);
    }

    // Independent acceptance for the persisted event fence and claim custody.
    #[test]
    fn cad3199_persisted_cancellation_fences_kickoff_but_stale_event_does_not() {
        use std::cell::Cell;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(
            dir.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let binding: WorkspaceBinding = serde_json::from_value(json!({
            "version": 1, "org": "example", "organization_id": "ws_1",
            "endpoint": "https://example.test", "subject_id": "usr_1",
            "issuer": "https://issuer.test",
            "runner_id": "lri_00000000-0000-4000-8000-000000000001",
            "agents": [], "connected": true, "lane_name": null,
            "default_alias": null, "resume_operation": null
        }))
        .unwrap();
        let kickoff = Kickoff {
            alias: "worker",
            issue_id: "CAD-1",
            assignment_id: "hla_test",
            worktree: "/absent",
            message_id: "message",
            claim_id: "claim",
            generation: 3,
            organization_id: "ws_1",
            audience: "https://example.test",
            subject_id: Some("usr_1"),
            issuer: Some("https://issuer.test"),
            profile_id: None,
            action: "dispatch",
            note: None,
            review: None,
            task_bundle: None,
        };
        for (generation, state, allowed) in [
            (2, "cancelled", true),
            (3, "cancelled", false),
            (4, "running", false),
        ] {
            let mut saved = inbox(0);
            let event = json!({
                "seq": 1, "type": "assignment_changed", "assignment_id": "hla_test",
                "generation": generation, "state": state
            });
            assert!(record_event(&mut saved, event, 1, true).unwrap());
            atomic(&binding.inbox_path(dir.path()), &saved).unwrap();
            let called = Cell::new(false);
            let result = send_if_current(dir.path(), &binding, &kickoff, || {
                called.set(true);
                Ok(json!({"delivered": true}))
            });
            assert_eq!(
                called.get(),
                allowed,
                "generation={generation} state={state} result={result:?}"
            );
            assert_eq!(
                result.is_ok(),
                allowed,
                "generation={generation} state={state} result={result:?}"
            );
        }
    }

    #[test]
    fn cad3199_queue_revokes_behind_capacity_refusal_and_failed_read() {
        use std::sync::Mutex;

        struct ScriptedHttp {
            replies: std::collections::VecDeque<Option<Value>>,
            lanes: Arc<Mutex<BTreeMap<String, ReviewClaim>>>,
            expected_lanes: Vec<usize>,
            calls: usize,
        }
        impl CoordHttp for ScriptedHttp {
            fn send(&mut self, method: &str, _: &str, _: Option<&Value>) -> Result<Reply> {
                assert_eq!(method, "GET");
                assert_eq!(
                    self.lanes.lock().unwrap().len(),
                    self.expected_lanes[self.calls]
                );
                self.calls += 1;
                match self.replies.pop_front().unwrap() {
                    Some(body) => Ok(Reply { status: 200, body }),
                    None => Err(Error::rejected("synthetic read failure")),
                }
            }
        }

        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(
            dir.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let binding: WorkspaceBinding = serde_json::from_value(json!({
            "version": 1, "org": "example", "organization_id": "ws_fixture",
            "endpoint": "https://example.test", "subject_id": "usr_fixture",
            "issuer": "https://issuer.test",
            "runner_id": "lri_00000000-0000-4000-8000-000000003199",
            "agents": [], "connected": true, "lane_name": null,
            "default_alias": null, "resume_operation": null,
            "spawn_policy": {
                "spawn_allowed": true,
                "repos": [{"name": "example/widget", "path": "/absent"}],
                "harnesses": ["omp"], "max_concurrent": 1
            }
        }))
        .unwrap();
        let b: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/agenticos/omp-review-role.json"
        ))
        .unwrap();
        let a_id = "hla_00000000-0000-4000-8000-000000003198";
        let b_id = b["assignment_id"].as_str().unwrap().to_string();
        let mut a = b.clone();
        a["assignment_id"] = json!(a_id);
        a["state"] = json!("running");
        a["claim_id"] = json!("hlc_00000000-0000-4000-8000-000000003198");
        a["client_agent_id"] = json!("worker");
        let owner = ReviewClaim {
            generation: 1,
            claim_id: "hlc_00000000-0000-4000-8000-000000003198".into(),
        };
        let lanes = Arc::new(Mutex::new(BTreeMap::from([(
            a_id.to_string(),
            owner.clone(),
        )])));
        let snapshot_lanes = Arc::clone(&lanes);
        let terminal_lanes = Arc::clone(&lanes);
        let runtime = EventRuntime {
            send: Arc::new(|_, _| panic!("unexpected delivery")),
            snapshot: Arc::new(move |_| {
                let reviews = snapshot_lanes.lock().unwrap().clone();
                RunnerRuntimeSnapshot {
                    active_spawn_lanes: reviews.len() as u32,
                    reviews,
                    ..Default::default()
                }
            }),
            spawn_worker: Arc::new(|_, _, _| panic!("unexpected spawn")),
            resume_worker: Arc::new(|_, _, _, _, _| panic!("unexpected resume")),
            on_kickoff: Arc::new(|_| panic!("unexpected kickoff")),
            on_terminal: Arc::new(move |id, expected| {
                let mut lanes = terminal_lanes.lock().unwrap();
                if lanes.get(id) == expected {
                    lanes.remove(id);
                }
            }),
            notify: Arc::new(|| {}),
        };
        let fake = ScriptedHttp {
            replies: [Some(b.clone()), Some(b.clone()), None, None].into(),
            lanes: Arc::clone(&lanes),
            expected_lanes: vec![1, 1, 0, 1],
            calls: 0,
        };
        let mut coord = Coordinator::open(
            fake,
            "ws_fixture".into(),
            dir.path().into(),
            Some("usr_fixture".into()),
            Some("https://issuer.test".into()),
            String::new(),
        )
        .unwrap();
        coord
            .remember_discovered(&parse_assignment(&a).unwrap())
            .unwrap();
        let mut queue = load_inbox(dir.path(), &binding).unwrap();
        assert!(record_event(
            &mut queue,
            json!({
                "seq": 1, "type": "assignment_changed", "assignment_id": b_id,
                "generation": 1, "state": "queued"
            }),
            1,
            true
        )
        .unwrap());
        atomic(&binding.inbox_path(dir.path()), &queue).unwrap();
        let mut deliver = |_: &Kickoff| -> Result<Value> { panic!("unexpected delivery") };
        let stop = AtomicBool::new(false);
        assert!(process(
            dir.path(),
            &binding,
            &mut coord,
            &mut NoCalls,
            &runtime,
            &mut deliver,
            &stop
        )
        .is_err());
        assert_eq!(load_inbox(dir.path(), &binding).unwrap().entries.len(), 1);
        assert_eq!(lanes.lock().unwrap().get(a_id), Some(&owner));

        let mut queue = load_inbox(dir.path(), &binding).unwrap();
        assert!(record_event(
            &mut queue,
            json!({
                "seq": 2, "type": "assignment_changed", "assignment_id": a_id,
                "generation": 1, "state": "cancelled"
            }),
            2,
            true
        )
        .unwrap());
        atomic(&binding.inbox_path(dir.path()), &queue).unwrap();
        assert!(process(
            dir.path(),
            &binding,
            &mut coord,
            &mut NoCalls,
            &runtime,
            &mut deliver,
            &stop
        )
        .is_err());
        assert!(lanes.lock().unwrap().is_empty());
        assert_eq!(load_inbox(dir.path(), &binding).unwrap().entries.len(), 2);
        coord
            .with_ledger(|ledger| {
                let attempt = ledger
                    .attempts
                    .values()
                    .find(|attempt| attempt.assignment_id.as_deref() == Some(a_id))
                    .unwrap();
                assert_eq!(attempt.state, "cancelled");
                assert!(attempt.fenced);
                Ok(())
            })
            .unwrap();

        // Replaying the retained cancellation must not evict a newer owner.
        let replacement = ReviewClaim {
            generation: 2,
            claim_id: "replacement".into(),
        };
        lanes
            .lock()
            .unwrap()
            .insert(a_id.into(), replacement.clone());
        assert!(process(
            dir.path(),
            &binding,
            &mut coord,
            &mut NoCalls,
            &runtime,
            &mut deliver,
            &stop
        )
        .is_err());
        assert_eq!(lanes.lock().unwrap().get(a_id), Some(&replacement));

        // No ledger row exists for C. A stale queued GET must not recreate
        // it when a later cancellation is already durably in the inbox.
        let c_id = "hla_00000000-0000-4000-8000-000000003197";
        let mut c = b.clone();
        c["assignment_id"] = json!(c_id);
        coord.http.replies.extend([Some(c), None]);
        coord.http.expected_lanes.extend([1, 1]);
        let mut queue = load_inbox(dir.path(), &binding).unwrap();
        queue.entries.clear();
        assert!(record_event(
            &mut queue,
            json!({
                "seq": 3, "type": "assignment_changed", "assignment_id": c_id,
                "generation": 1, "state": "queued"
            }),
            3,
            true
        )
        .unwrap());
        assert!(record_event(
            &mut queue,
            json!({
                "seq": 4, "type": "assignment_changed", "assignment_id": c_id,
                "generation": 1, "state": "cancelled"
            }),
            4,
            true
        )
        .unwrap());
        atomic(&binding.inbox_path(dir.path()), &queue).unwrap();
        assert!(process(
            dir.path(),
            &binding,
            &mut coord,
            &mut NoCalls,
            &runtime,
            &mut deliver,
            &stop
        )
        .is_err());
        assert_eq!(load_inbox(dir.path(), &binding).unwrap().entries.len(), 1);
        coord
            .with_ledger(|ledger| {
                assert!(!ledger
                    .attempts
                    .values()
                    .any(|attempt| attempt.assignment_id.as_deref() == Some(c_id)));
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn cad3199_terminal_events_revoke_exact_claim_without_readback() {
        use std::cell::RefCell;
        let id = "hla_test";
        let successor = ReviewClaim {
            generation: 3,
            claim_id: "claim-3".into(),
        };
        for (generation, state, should_revoke) in [
            (2, "cancelled", false),
            (3, "cancelled", true),
            (3, "result", true),
            (4, "running", true),
        ] {
            let mut owners = BTreeMap::from([(id.to_string(), successor.clone())]);
            let released = RefCell::new(Vec::new());
            revoke_invalidated_review(
                &json!({
                    "type": "assignment_changed", "assignment_id": id,
                    "generation": generation, "state": state
                }),
                &mut owners,
                &|released_id, claim| {
                    released
                        .borrow_mut()
                        .push((released_id.to_string(), claim.cloned()));
                },
            );
            if should_revoke {
                assert_eq!(
                    *released.borrow(),
                    vec![(id.to_string(), Some(successor.clone()))]
                );
                assert!(!owners.contains_key(id));
            } else {
                assert!(released.borrow().is_empty());
                assert_eq!(owners.get(id), Some(&successor));
            }
        }
    }

    #[test]
    fn a_replayed_event_changes_nothing() {
        let mut inbox = inbox(9);
        assert!(!record_event(&mut inbox, json!({"type": "x"}), 9, true).unwrap());
        assert!(inbox.entries.is_empty());
    }

    #[test]
    fn cad2746_legacy_workspace_binding_without_spawn_policy_deserializes() {
        let raw = json!({
            "version": 1,
            "org": "fav-limited",
            "organization_id": "ws_1",
            "endpoint": "https://example.test",
            "subject_id": "usr_1",
            "issuer": "https://issuer.test",
            "runner_id": "lri_00000000-0000-4000-8000-000000000001",
            "agents": [],
            "connected": true,
            "lane_name": null,
            "default_alias": null,
            "resume_operation": null
        });
        let parsed: WorkspaceBinding = serde_json::from_value(raw).unwrap();
        assert!(parsed.spawn_policy().is_none());
    }

    #[test]
    fn cad2746_authorize_spawn_locally_enforces_allowlist_and_capacity() {
        let repo_dir = tempfile::tempdir().unwrap();
        let init = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(repo_dir.path())
            .status()
            .unwrap();
        assert!(init.success());

        let policy = validate_spawn_policy(&SpawnPolicy {
            spawn_allowed: true,
            repos: vec![SpawnRepoBinding {
                name: "fav-limited/cadence".into(),
                path: repo_dir.path().to_string_lossy().into_owned(),
            }],
            harnesses: vec!["omp".into()],
            max_concurrent: 1,
        })
        .unwrap();

        let spec = SpawnSpec {
            runner_id: "lri_00000000-0000-4000-8000-000000000001".into(),
            provider: "omp".into(),
            model: None,
            effort: None,
            review_role: None,
            repo: "fav-limited/cadence".into(),
            profile_id: None,
            review_id: None,
            slot: None,
            target: None,
            brief: None,
        };

        // Disabled host fails closed
        let disabled = authorize_spawn_locally(None, &spec, 0).unwrap_err();
        assert_eq!(disabled.code(), Some("spawn_not_allowed"));

        // Bad harness fails closed
        let mut bad_harness = spec.clone();
        bad_harness.provider = "codex".into();
        let refused_h = authorize_spawn_locally(Some(&policy), &bad_harness, 0).unwrap_err();
        assert_eq!(refused_h.code(), Some("spawn_target_not_allowed"));

        // Bad repo fails closed
        let mut bad_repo = spec.clone();
        bad_repo.repo = "other/repo".into();
        let refused_r = authorize_spawn_locally(Some(&policy), &bad_repo, 0).unwrap_err();
        assert_eq!(refused_r.code(), Some("spawn_target_not_allowed"));

        // At capacity fails closed
        let at_cap = authorize_spawn_locally(Some(&policy), &spec, 1).unwrap_err();
        assert_eq!(at_cap.code(), Some("runner_at_capacity"));

        // Within policy + capacity succeeds
        assert!(authorize_spawn_locally(Some(&policy), &spec, 0).is_ok());
    }
}
