use super::http::BoardHttp;
use super::*;
use crate::private_app_update::{
    valid_generation, valid_install_id, valid_package_ref, valid_sha256_prefixed,
    valid_zip_file_name,
};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::os::unix::io::AsRawFd;
use std::sync::Mutex;
use std::time::Instant;

/// Dispatcher-pinned private app ZIP custody attached to one running claim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrivateAppPackageCustody {
    pub artifact_ref: String,
    pub zip_sha256: String,
    pub file_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_generation: Option<String>,
}

pub const MAX_PRIVATE_APP_ZIP_BYTES: usize = 8 * 1024 * 1024;

/// Per-turn tool and app restrictions carried from `task_bundle.tools`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleToolsPolicy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_apps: Option<Vec<String>>,
    #[serde(default)]
    pub enabled_tools: Vec<String>,
    #[serde(default)]
    pub disabled_tools: Vec<String>,
}

const ALL_MCP_TOOL_GROUPS: &[&str] = &[
    "wiki",
    "apps",
    "board",
    "artifacts",
    "catalog",
    "private_app",
];

fn normalized_string_list(value: &Value) -> Vec<String> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(raw) = item.as_str() else {
            continue;
        };
        let norm = raw.trim().to_ascii_lowercase();
        if !norm.is_empty() && !out.contains(&norm) {
            out.push(norm);
        }
    }
    out
}

impl BundleToolsPolicy {
    /// Fail-closed policy denying all app calls, opt-in groups, and gated MCP tool groups.
    pub fn deny_all_mcp() -> Self {
        Self {
            allowed_apps: Some(Vec::new()),
            enabled_tools: Vec::new(),
            disabled_tools: ALL_MCP_TOOL_GROUPS
                .iter()
                .map(|g| (*g).to_string())
                .collect(),
        }
    }

    /// Extract tool/app restrictions from `task_bundle.tools` when present.
    /// Malformed non-object `tools`, non-array `allowed_apps`, non-array `enabled_tools`,
    /// or non-array `disabled_tools` fail closed rather than widening access.
    pub fn from_task_bundle(task_bundle: Option<&Value>) -> Option<Self> {
        let tools_val = task_bundle?.get("tools")?;
        if tools_val.is_null() {
            return None;
        }
        let Some(tools) = tools_val.as_object() else {
            return Some(Self::deny_all_mcp());
        };
        let allowed_apps = match tools.get("allowed_apps") {
            None | Some(Value::Null) => None,
            Some(Value::Array(_)) => Some(normalized_string_list(&tools["allowed_apps"])),
            Some(_) => Some(Vec::new()),
        };
        let enabled_tools = match tools.get("enabled_tools") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(_)) => normalized_string_list(&tools["enabled_tools"]),
            Some(_) => Vec::new(),
        };
        let disabled_tools = match tools.get("disabled_tools") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(_)) => normalized_string_list(&tools["disabled_tools"]),
            Some(_) => ALL_MCP_TOOL_GROUPS
                .iter()
                .map(|g| (*g).to_string())
                .collect(),
        };
        Some(Self {
            allowed_apps,
            enabled_tools,
            disabled_tools,
        })
    }

    /// Merge multiple active turn policies conservatively: union `disabled_tools`
    /// and intersect `allowed_apps` and `enabled_tools`.
    pub fn merge_restrictive(policies: &[Self]) -> Self {
        let mut disabled_tools = Vec::new();
        let mut allowed_apps: Option<Vec<String>> = None;
        let mut enabled_tools: Option<Vec<String>> = None;
        for policy in policies {
            for tool in &policy.disabled_tools {
                let norm = tool.trim().to_ascii_lowercase();
                if !norm.is_empty() && !disabled_tools.contains(&norm) {
                    disabled_tools.push(norm);
                }
            }
            if let Some(apps) = policy.allowed_apps.as_ref() {
                let norm_apps: Vec<String> = apps
                    .iter()
                    .map(|a| a.trim().to_ascii_lowercase())
                    .filter(|a| !a.is_empty())
                    .collect();
                match &mut allowed_apps {
                    None => allowed_apps = Some(norm_apps),
                    Some(current) => {
                        current.retain(|existing| norm_apps.iter().any(|cand| cand == existing));
                    }
                }
            }
            let norm_enabled: Vec<String> = policy
                .enabled_tools
                .iter()
                .map(|t| t.trim().to_ascii_lowercase())
                .filter(|t| !t.is_empty())
                .collect();
            match &mut enabled_tools {
                None => enabled_tools = Some(norm_enabled),
                Some(current) => {
                    current.retain(|existing| norm_enabled.iter().any(|cand| cand == existing));
                }
            }
        }
        Self {
            allowed_apps,
            enabled_tools: enabled_tools.unwrap_or_default(),
            disabled_tools,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KickoffFile {
    version: u32,
    message_id: String,
    organization_id: String,
    org: String,
    endpoint: String,
    assignment_id: String,
    claim_id: String,
    generation: u64,
    worktree: String,
    text: String,
    #[serde(default)]
    pending_state: Option<String>,
    #[serde(default)]
    pending_text: Option<String>,
    #[serde(default)]
    pending_head: Option<String>,
    #[serde(default)]
    reported_state: Option<String>,
    /// A fence or an already-terminal board settled this kickoff without
    /// accepting the report. Distinct from `reported_state`.
    #[serde(default)]
    settled: bool,
    /// Original directory member. Absent on bindings claimed before the pin.
    #[serde(default)]
    subject_id: Option<String>,
    /// Issuer captured with `subject_id`. Absent means the same as a missing
    /// member: the managed route cannot use this file.
    #[serde(default)]
    issuer: Option<String>,
    /// Dispatcher-pinned private app update package bound to this turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    private_app_package: Option<PrivateAppPackageCustody>,
    /// Hosted assignment `work_kind` when not `dev` (e.g. `"review"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    work_kind: Option<String>,
    /// Tool and app restrictions from `task_bundle.tools`, persisted at claim time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bundle_tools: Option<BundleToolsPolicy>,
}

/// Pinned `work_kind: "review"` kickoff metadata passed in-memory on [`Kickoff`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewKickoffMeta {
    pub review_id: String,
    pub harness: String,
    pub slot: Option<String>,
    pub target: Option<String>,
    pub brief: Option<String>,
    pub profile_id: Option<String>,
}

fn pinned_issuer(value: &str) -> bool {
    (1..=300).contains(&value.len())
        && value.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
        && !value.contains('\\')
}

/// Original identity only. Missing or malformed pins never become authority.
fn pinned_member<'a>(kickoff: &Kickoff<'a>) -> Option<(&'a str, &'a str)> {
    match (kickoff.subject_id, kickoff.issuer) {
        (Some(subject), Some(issuer)) if hosted_id(subject) && pinned_issuer(issuer) => {
            Some((subject, issuer))
        }
        _ => None,
    }
}

fn binding_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("hosted-assignments")
}

fn binding_path(state_dir: &Path, message_id: &str) -> Result<PathBuf> {
    crate::proto::identifier(message_id, "actor message")?;
    Ok(binding_dir(state_dir).join(format!("{message_id}.bind")))
}

fn safe_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 64
        && !slug.contains(['/', '\\', '\0'])
        && slug != "."
        && slug != ".."
}

fn read_kickoff_file(path: &Path) -> Result<Option<KickoffFile>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !meta.is_file() || meta.file_type().is_symlink() || meta.mode() & 0o077 != 0 {
        return Err(Error::rejected(
            "hosted kickoff binding must be a private regular file",
        ));
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| Error::rejected("hosted kickoff binding is unreadable"))
}

fn unique_temp(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("binding");
    let nonce = Uuid::new_v4().simple();
    path.with_file_name(format!(".{name}.{nonce}.tmp"))
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

/// Replace `path` from a private temp in the same directory. The temp name is
/// unique so two updates cannot truncate one shared `bind.tmp`.
fn write_kickoff_file(path: &Path, binding: &KickoffFile) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
    }
    let bytes =
        serde_json::to_vec_pretty(binding).map_err(|error| Error::internal(error.to_string()))?;
    let tmp = unique_temp(path);
    write_private(&tmp, &bytes)?;
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    // A fresh binding clears the tombstone a finished assignment left, so the
    // next cache write for this message is allowed again.
    let _ = fs::remove_file(path.with_extension("agent.dropped"));
    if let Some(parent) = path.parent() {
        File::open(parent)?.sync_all()?;
    }
    Ok(())
}

/// First binding only. `Ok(false)` means some other handoff already created it.
fn create_kickoff_file(path: &Path, binding: &KickoffFile) -> Result<bool> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
    }
    let bytes =
        serde_json::to_vec_pretty(binding).map_err(|error| Error::internal(error.to_string()))?;
    let tmp = unique_temp(path);
    write_private(&tmp, &bytes)?;
    match fs::hard_link(&tmp, path) {
        Ok(()) => {
            let _ = fs::remove_file(&tmp);
            if let Some(parent) = path.parent() {
                File::open(parent)?.sync_all()?;
            }
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = fs::remove_file(&tmp);
            Ok(false)
        }
        Err(error) => {
            let _ = fs::remove_file(&tmp);
            Err(error.into())
        }
    }
}

fn kickoff_matches(file: &KickoffFile, kickoff: &Kickoff) -> bool {
    let Some((subject_id, issuer)) = pinned_member(kickoff) else {
        return false;
    };
    file.version == 1
        && file.message_id == kickoff.message_id
        && file.assignment_id == kickoff.assignment_id
        && file.claim_id == kickoff.claim_id
        && file.generation == kickoff.generation
        && file.organization_id == kickoff.organization_id
        && file.subject_id.as_deref() == Some(subject_id)
        && file.issuer.as_deref() == Some(issuer)
}

/// Text already bound to this kickoff id, if a previous attempt stored it.
/// A changed claim does not reuse the body.
pub fn stored_kickoff_text(state_dir: &Path, kickoff: &Kickoff) -> Result<Option<String>> {
    let path = binding_path(state_dir, kickoff.message_id)?;
    let Some(file) = read_kickoff_file(&path)? else {
        return Ok(None);
    };
    if !kickoff_matches(&file, kickoff) {
        return Err(Error::rejected(
            "reserved kickoff identity does not match this claim; the actor was not messaged",
        ));
    }
    Ok(Some(file.text))
}

/// Hosted destination pinned by one immutable kickoff binding.
/// `org`, `endpoint`, and `organization_id` are that file's fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostedBindingTarget {
    pub org: String,
    pub endpoint: String,
    pub organization_id: String,
    /// Member and issuer written at claim time. Never filled from a later login.
    pub subject_id: String,
    pub issuer: String,
    /// The claim this binding serves; the agent credential is minted for it.
    pub assignment_id: String,
    pub claim_id: String,
    pub generation: u64,
    /// Turn-assigned private app package custody when attached at dispatch.
    pub private_app_package: Option<PrivateAppPackageCustody>,
    /// Hosted assignment `work_kind` when not `dev` (e.g. `"review"`).
    pub work_kind: Option<String>,
    /// Tool and app restrictions persisted from `task_bundle.tools`.
    pub bundle_tools: Option<BundleToolsPolicy>,
}

/// Where a session's own credential for this kickoff is cached, beside its
/// `.bind` file (CAD-2149). Private, short-lived, and gone with the binding.
pub fn agent_credential_path(state_dir: &Path, message_id: &str) -> Result<PathBuf> {
    Ok(binding_path(state_dir, message_id)?.with_extension("agent"))
}

/// Where a turn-assigned private app ZIP is stored beside its `.bind` file.
pub fn private_app_package_path(state_dir: &Path, message_id: &str) -> Result<PathBuf> {
    Ok(binding_path(state_dir, message_id)?.with_extension("zip"))
}

fn valid_zip_bytes(bytes: &[u8]) -> bool {
    !bytes.is_empty()
        && bytes.len() <= MAX_PRIVATE_APP_ZIP_BYTES
        && (bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06"))
}

fn sha256_prefixed(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(7 + 64);
    out.push_str("sha256:");
    for byte in Sha256::digest(bytes) {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn write_zip_private(zip_path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = zip_path.parent() {
        fs::create_dir_all(parent)?;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
    }
    let tmp = unique_temp(zip_path);
    write_private(&tmp, bytes).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    fs::rename(&tmp, zip_path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    if let Some(parent) = zip_path.parent() {
        File::open(parent)?.sync_all()?;
    }
    Ok(())
}

fn read_zip_verified(zip_path: &Path, expected_sha256: &str) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(zip_path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            Error::rejected("assigned private app package file is missing")
        } else {
            error.into()
        }
    })?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.mode() & 0o077 != 0 {
        return Err(Error::rejected(
            "assigned private app package must be a private regular file",
        ));
    }
    if meta.len() == 0 || meta.len() > MAX_PRIVATE_APP_ZIP_BYTES as u64 {
        return Err(Error::rejected(
            "assigned private app package exceeds size bounds",
        ));
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(zip_path)?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take((MAX_PRIVATE_APP_ZIP_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if !valid_zip_bytes(&bytes) {
        return Err(Error::rejected(
            "assigned file is not a valid private app ZIP",
        ));
    }
    if sha256_prefixed(&bytes) != expected_sha256 {
        return Err(Error::rejected(
            "assigned private app package digest does not match kickoff custody pin",
        ));
    }
    Ok(bytes)
}

/// Bind a turn-assigned private app ZIP archive beside `<message_id>.bind`.
/// Computes and pins `zip_sha256`; idempotent only for an exact matching repeat.
#[allow(clippy::too_many_arguments)]
pub fn store_private_app_package(
    state_dir: &Path,
    message_id: &str,
    artifact_ref: &str,
    file_name: &str,
    bytes: &[u8],
    install_id: Option<&str>,
    expected_digest: Option<&str>,
    expected_generation: Option<&str>,
) -> Result<PrivateAppPackageCustody> {
    if !valid_package_ref(artifact_ref) {
        return Err(Error::rejected("invalid private app package reference"));
    }
    if !valid_zip_file_name(file_name) {
        return Err(Error::rejected("invalid private app ZIP filename"));
    }
    if !valid_zip_bytes(bytes) {
        return Err(Error::rejected(
            "private app package must be a non-empty ZIP of at most 8 MiB",
        ));
    }
    if let Some(id) = install_id {
        if !valid_install_id(id) {
            return Err(Error::rejected("invalid private app install_id"));
        }
    }
    if let Some(digest) = expected_digest {
        if !valid_sha256_prefixed(digest) {
            return Err(Error::rejected("invalid private app expected_digest"));
        }
    }
    if let Some(generation) = expected_generation {
        if !valid_generation(generation) {
            return Err(Error::rejected("invalid private app expected_generation"));
        }
    }
    if (expected_digest.is_some() || expected_generation.is_some()) && install_id.is_none() {
        return Err(Error::rejected("target CAS pins require install_id"));
    }

    let custody = PrivateAppPackageCustody {
        artifact_ref: artifact_ref.to_string(),
        zip_sha256: sha256_prefixed(bytes),
        file_name: file_name.to_string(),
        install_id: install_id.map(str::to_string),
        expected_digest: expected_digest.map(str::to_string),
        expected_generation: expected_generation.map(str::to_string),
    };
    let bind_path = binding_path(state_dir, message_id)?;
    let _lock = acquire_lock(&bind_path)?;
    let mut binding = read_kickoff_file(&bind_path)?
        .ok_or_else(|| Error::rejected("hosted kickoff binding does not exist"))?;
    if binding.version != 1
        || binding.message_id != message_id
        || binding.settled
        || binding.reported_state.is_some()
    {
        return Err(Error::rejected(
            "hosted kickoff binding is closed or does not match this message",
        ));
    }
    let zip_path = private_app_package_path(state_dir, message_id)?;
    if let Some(existing) = &binding.private_app_package {
        if existing != &custody {
            return Err(Error::rejected(
                "hosted kickoff already binds a different private app package",
            ));
        }
        if read_zip_verified(&zip_path, &custody.zip_sha256).is_ok() {
            return Ok(custody);
        }
        return Err(Error::rejected(
            "existing private app package custody could not be verified",
        ));
    }
    write_zip_private(&zip_path, bytes)?;
    binding.private_app_package = Some(custody.clone());
    write_kickoff_file(&bind_path, &binding)?;
    Ok(custody)
}

/// Read and digest-verify the turn-assigned private app ZIP for `expected_ref`.
pub fn read_private_app_package(
    state_dir: &Path,
    message_id: &str,
    expected_ref: &str,
) -> Result<(PrivateAppPackageCustody, Vec<u8>)> {
    if !valid_package_ref(expected_ref) {
        return Err(Error::rejected("invalid private app package reference"));
    }
    let bind_path = binding_path(state_dir, message_id)?;
    let _lock = acquire_lock(&bind_path)?;
    let binding = read_kickoff_file(&bind_path)?
        .ok_or_else(|| Error::rejected("hosted kickoff binding does not exist"))?;
    if binding.version != 1
        || binding.message_id != message_id
        || binding.settled
        || binding.reported_state.is_some()
    {
        return Err(Error::rejected(
            "hosted kickoff binding is closed or does not match this message",
        ));
    }
    let custody = binding
        .private_app_package
        .ok_or_else(|| Error::rejected("this turn has no assigned private app package"))?;
    if custody.artifact_ref != expected_ref
        || !valid_sha256_prefixed(&custody.zip_sha256)
        || !valid_zip_file_name(&custody.file_name)
    {
        return Err(Error::rejected(
            "package_ref does not match the turn-assigned private app package",
        ));
    }
    let zip_path = private_app_package_path(state_dir, message_id)?;
    let bytes = read_zip_verified(&zip_path, &custody.zip_sha256)?;
    Ok((custody, bytes))
}

/// Read the live hosted target for `message_id`.
///
/// `Ok(None)` when the binding file is absent, when that binding is
/// already settled or reported, or when it has no original member and
/// issuer. A missing pin is not inferred from the current login. A file
/// that is not a private regular binding, or whose message id does not
/// match, is an error. This does not consult the org registry and does
/// not rewrite the file.
pub fn hosted_binding_target(
    state_dir: &Path,
    message_id: &str,
) -> Result<Option<HostedBindingTarget>> {
    let path = binding_path(state_dir, message_id)?;
    let Some(file) = read_kickoff_file(&path)? else {
        return Ok(None);
    };
    if file.version != 1 || file.message_id != message_id {
        return Err(Error::rejected(
            "hosted kickoff binding does not match this message",
        ));
    }
    if file.settled || file.reported_state.is_some() {
        return Ok(None);
    }
    if file.org.is_empty() || file.endpoint.is_empty() || file.organization_id.is_empty() {
        return Err(Error::rejected("hosted kickoff binding has no destination"));
    }
    let (Some(subject_id), Some(issuer)) = (file.subject_id, file.issuer) else {
        return Ok(None);
    };
    if !hosted_id(&subject_id) || !pinned_issuer(&issuer) {
        return Ok(None);
    }
    Ok(Some(HostedBindingTarget {
        org: file.org,
        endpoint: file.endpoint,
        organization_id: file.organization_id,
        subject_id,
        issuer,
        assignment_id: file.assignment_id,
        claim_id: file.claim_id,
        generation: file.generation,
        private_app_package: file.private_app_package,
        work_kind: file.work_kind,
        bundle_tools: file.bundle_tools,
    }))
}

/// Durably bind the reserved message to its originating claim before send.
/// A concurrent handoff of the same claim keeps the first file. A different
/// claim for that message id is refused and does not overwrite it.
pub fn store_kickoff_binding(
    state_dir: &Path,
    org_slug: &str,
    endpoint: &str,
    kickoff: &Kickoff,
    text: &str,
) -> Result<()> {
    if !safe_slug(org_slug)
        || !(endpoint.starts_with("https://") || endpoint.starts_with("http://"))
        || endpoint.chars().any(char::is_control)
        || !prefixed_id(kickoff.assignment_id, "hla_")
        || !prefixed_id(kickoff.claim_id, "hlc_")
        || !hosted_id(kickoff.organization_id)
    {
        return Err(Error::rejected(
            "hosted kickoff binding was refused; the actor was not messaged",
        ));
    }
    let (subject_id, issuer) = pinned_member(kickoff).ok_or_else(|| {
        Error::rejected("hosted kickoff has no original member and issuer; nothing was delivered")
    })?;
    let path = binding_path(state_dir, kickoff.message_id)?;
    if let Some(existing) = read_kickoff_file(&path)? {
        return same_binding(&existing, kickoff, text);
    }
    let created = create_kickoff_file(
        &path,
        &KickoffFile {
            version: 1,
            message_id: kickoff.message_id.to_string(),
            organization_id: kickoff.organization_id.to_string(),
            org: org_slug.to_string(),
            endpoint: endpoint.to_string(),
            assignment_id: kickoff.assignment_id.to_string(),
            claim_id: kickoff.claim_id.to_string(),
            generation: kickoff.generation,
            worktree: kickoff.worktree.to_string(),
            text: text.to_string(),
            pending_state: None,
            pending_text: None,
            pending_head: None,
            reported_state: None,
            settled: false,
            subject_id: Some(subject_id.to_string()),
            issuer: Some(issuer.to_string()),
            private_app_package: None,
            work_kind: kickoff.review.as_ref().map(|_| "review".to_string()),
            bundle_tools: BundleToolsPolicy::from_task_bundle(kickoff.task_bundle.as_ref()),
        },
    )?;
    if created {
        return Ok(());
    }
    let Some(existing) = read_kickoff_file(&path)? else {
        return Err(Error::rejected(
            "hosted kickoff binding disappeared during create; the actor was not messaged",
        ));
    };
    same_binding(&existing, kickoff, text)
}

fn same_binding(existing: &KickoffFile, kickoff: &Kickoff, text: &str) -> Result<()> {
    let expected_tools = BundleToolsPolicy::from_task_bundle(kickoff.task_bundle.as_ref());
    if !kickoff_matches(existing, kickoff)
        || existing.text != text
        || existing.bundle_tools != expected_tools
    {
        return Err(Error::rejected(
            "reserved kickoff identity does not match this claim; the actor was not messaged",
        ));
    }
    Ok(())
}

/// Hosted state owed by a local terminal row.
/// `unknown` and anything still in flight return `None`: unresolved never
/// becomes a result. An explicit accepted SHA is kept; a missing or illegal
/// SHA on completion is a failure, not a guessed commit.
fn completion_outcome<'a>(
    status: &str,
    text: &'a str,
    sha: Option<String>,
) -> Option<(&'static str, Cow<'a, str>, Option<String>)> {
    let explicit = sha.filter(|value| head_sha(value));
    match status {
        "completed" | "result" => {
            let Some(head) = explicit else {
                return Some((
                    "failed",
                    if text.trim().is_empty() {
                        Cow::Borrowed("local actor completed without a reported revision")
                    } else {
                        Cow::Borrowed(text)
                    },
                    None,
                ));
            };
            Some((
                "result",
                if text.trim().is_empty() {
                    Cow::Borrowed("local actor completed")
                } else {
                    Cow::Borrowed(text)
                },
                Some(head),
            ))
        }
        "failed" | "interrupted" | "cancelled" => Some((
            "failed",
            if text.trim().is_empty() {
                Cow::Owned(format!("local actor {status}"))
            } else {
                Cow::Borrowed(text)
            },
            None,
        )),
        _ => None,
    }
}

fn message_text(message: &crate::store::Message) -> &str {
    if let Some(result) = message.result.as_ref() {
        for key in ["text", "note", "reason"] {
            if let Some(text) = result.get(key).and_then(Value::as_str) {
                if !text.is_empty() {
                    return text;
                }
            }
        }
    }
    if let Some(error) = message.error.as_deref() {
        if !error.is_empty() {
            return error;
        }
    }
    message.body.as_str()
}

fn message_sha(message: &crate::store::Message) -> Option<String> {
    let result = message.result.as_ref()?;
    if let Some(sha) = result.get("sha").filter(|value| !value.is_null()) {
        return sha.as_str().filter(|sha| head_sha(sha)).map(str::to_string);
    }
    ["text", "note"].iter().find_map(|key| {
        result
            .get(key)
            .and_then(Value::as_str)
            .and_then(crate::store::last_sha_line)
    })
}

const ATTEMPT_BUDGET: Duration = Duration::from_secs(5);

/// One background reporter for every hosted kickoff in a state dir.
/// Obligations come from the immutable binding plus the durable message row.
pub struct ReportDriver {
    state_dir: PathBuf,
    cursor: Mutex<String>,
    deferred: std::sync::atomic::AtomicBool,
}

impl ReportDriver {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            state_dir: state_dir.to_path_buf(),
            cursor: Mutex::new(String::new()),
            deferred: std::sync::atomic::AtomicBool::new(false),
        }
    }
    /// Retry timers exist only for actual durable terminal report obligations.
    pub fn has_pending(&self) -> Result<bool> {
        if self.deferred.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(true);
        }
        for path in self.pass_paths()? {
            if let Some(binding) = read_kickoff_file(&path)? {
                if binding.pending_state.is_some()
                    && binding.reported_state.is_none()
                    && !binding.settled
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// One fair pass. Local pending state is derived before any request.
    /// Each request's renewal and HTTP share one deadline, and that deadline
    /// is also clipped to `deadline`. Local recovery continues after the HTTP
    /// budget is gone; the fair cursor advances only for actual HTTP attempts.
    pub fn tick(&self, store: &crate::store::Store, deadline: Instant) -> Result<()> {
        self.deferred
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let paths = self.pass_paths()?;
        for path in paths {
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let Some(message_id) = name.strip_suffix(".bind") else {
                continue;
            };
            if self.attempt(store, &path, message_id, deadline)? {
                *self.cursor.lock().unwrap_or_else(|err| err.into_inner()) = name.to_string();
            }
        }
        Ok(())
    }

    /// Native outcome/config notifications trigger a complete local recovery
    /// pass. Only pending reports schedule another timer.
    fn pass_paths(&self) -> Result<Vec<PathBuf>> {
        let dir = binding_dir(&self.state_dir);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_str()?.to_string();
                name.strip_suffix(".bind")?;
                Some(name)
            })
            .collect();
        names.sort();
        let start = self
            .cursor
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone();
        let rotate = names
            .iter()
            .position(|name| name.as_str() > start.as_str())
            .unwrap_or(0);
        names.rotate_left(rotate);
        Ok(names.into_iter().map(|name| dir.join(name)).collect())
    }

    fn attempt(
        &self,
        store: &crate::store::Store,
        path: &Path,
        message_id: &str,
        deadline: Instant,
    ) -> Result<bool> {
        let (visited, prepared) = prepare_pending(path, store, message_id)?;
        if !visited {
            self.deferred
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let Some(prepared) = prepared else {
            return Ok(false);
        };
        let attempt = Instant::now() + ATTEMPT_BUDGET;
        let attempt = if attempt < deadline {
            attempt
        } else {
            deadline
        };
        if Instant::now() >= attempt {
            return Ok(false);
        }
        match post_report(&prepared, attempt) {
            Ok(ReportAck::Accepted) => mark_accepted(path, &prepared.pending_state)?,
            Ok(ReportAck::Fenced) => mark_fenced(path)?,
            Err(_) => {}
        }
        Ok(true)
    }
}

enum ReportAck {
    Accepted,
    Fenced,
}

struct Prepared {
    org: String,
    endpoint: String,
    organization_id: String,
    assignment_id: String,
    claim_id: String,
    generation: u64,
    pending_state: String,
    pending_head: Option<String>,
    body: Value,
    work_kind: Option<String>,
    /// Original member, when the binding recorded both pins.
    subject_id: Option<String>,
    issuer: Option<String>,
}

/// Derive pending hosted state from the message row when the binding has
/// none. Return whether the file was visited and its ready report, if any.
/// Already reported or fenced rows are idle. The lock never spans a request.
fn prepare_pending(
    path: &Path,
    store: &crate::store::Store,
    message_id: &str,
) -> Result<(bool, Option<Prepared>)> {
    let _lock = match try_lock(path)? {
        Some(lock) => lock,
        None => return Ok((false, None)),
    };
    let Some(mut binding) = read_kickoff_file(path)? else {
        return Ok((true, None));
    };
    if binding.reported_state.is_some() || binding.settled {
        return Ok((true, None));
    }
    if binding.pending_state.is_none() {
        let Some(message) = store.message(message_id)? else {
            return Ok((true, None));
        };
        let is_review = binding.work_kind.as_deref() == Some("review");
        let outcome = if is_review {
            let txt = message_text(&message);
            match message.state.as_str() {
                "completed" | "result" => Some((
                    "result",
                    if txt.trim().is_empty() {
                        Cow::Borrowed("staged review completed")
                    } else {
                        Cow::Borrowed(txt)
                    },
                    None,
                )),
                "failed" | "interrupted" | "cancelled" => Some((
                    "failed",
                    if txt.trim().is_empty() {
                        Cow::Owned(format!("local reviewer {}", message.state))
                    } else {
                        Cow::Borrowed(txt)
                    },
                    None,
                )),
                _ => None,
            }
        } else {
            completion_outcome(
                &message.state,
                message_text(&message),
                message_sha(&message),
            )
        };
        let Some((state, text, head)) = outcome else {
            return Ok((true, None));
        };
        let identity = super::wire::ReportIdentity {
            organization_id: &binding.organization_id,
            claim_id: &binding.claim_id,
            generation: binding.generation,
        };
        let bounded = super::wire::bounded_report_text_kind(
            &identity,
            state,
            head.as_deref(),
            binding.work_kind.as_deref(),
            message_id,
            text.as_ref(),
        )?;
        binding.pending_state = Some(state.to_string());
        binding.pending_text = Some(bounded);
        binding.pending_head = head;
        write_kickoff_file(path, &binding)?;
    }
    let state = binding
        .pending_state
        .clone()
        .ok_or_else(|| Error::rejected("hosted completion has no pending report"))?;
    let identity = super::wire::ReportIdentity {
        organization_id: &binding.organization_id,
        claim_id: &binding.claim_id,
        generation: binding.generation,
    };
    let body = super::wire::report_body_kind(
        &identity,
        &state,
        binding.pending_text.as_deref(),
        binding.pending_head.as_deref(),
        binding.work_kind.as_deref(),
    )?;
    Ok((
        true,
        Some(Prepared {
            org: binding.org,
            endpoint: binding.endpoint,
            organization_id: binding.organization_id,
            assignment_id: binding.assignment_id,
            claim_id: binding.claim_id,
            generation: binding.generation,
            pending_state: state,
            pending_head: binding.pending_head.clone(),
            body,
            work_kind: binding.work_kind.clone(),
            subject_id: binding.subject_id,
            issuer: binding.issuer,
        }),
    ))
}

fn post_report(prepared: &Prepared, deadline: Instant) -> Result<ReportAck> {
    let (Some(subject_id), Some(issuer)) =
        (prepared.subject_id.as_deref(), prepared.issuer.as_deref())
    else {
        return Err(Error::rejected(
            "hosted kickoff binding has no original member and issuer; nothing was sent",
        ));
    };
    if !hosted_id(subject_id) || !pinned_issuer(issuer) {
        return Err(Error::rejected(
            "hosted kickoff identity is invalid; nothing was sent",
        ));
    }
    let target = RemoteTarget {
        identity: Some(remote_cli::CliIdentityPin {
            subject_id: subject_id.to_string(),
            issuer: issuer.to_string(),
        }),
        org: prepared.org.clone(),
        endpoint: prepared.endpoint.clone(),
        org_id: prepared.organization_id.clone(),
    };
    let mut http = BoardHttp::open_until(&target, deadline)?;
    let path = format!(
        "{}/{}/report",
        assignment_prefix(&prepared.organization_id),
        prepared.assignment_id
    );
    let reply = http.send_until("POST", &path, Some(&prepared.body), deadline)?;
    classify_reply(prepared, reply.status, &reply.body)
}

/// `200`/`201` count only when the assignment receipt names this claim,
/// generation, and hosted state, and a result carries the same SHA.
/// `409 fenced`/`terminal` settles without becoming an accepted report.
fn classify_reply(prepared: &Prepared, status: u16, body: &Value) -> Result<ReportAck> {
    if matches!(status, 200 | 201) {
        let assignment = parse_assignment(body)?;
        let claim = assignment.claim_id.as_deref().unwrap_or("");
        if assignment.organization_id != prepared.organization_id
            || assignment.assignment_id != prepared.assignment_id
            || claim != prepared.claim_id
            || assignment.generation != prepared.generation
            || assignment.state != prepared.pending_state
        {
            return Err(Error::rejected(
                "hosted report receipt did not match this claim",
            ));
        }
        if prepared.work_kind.as_deref() == Some("review") {
            if assignment.reported_head_sha.is_some() {
                return Err(Error::rejected("hosted review receipt carried a commit"));
            }
        } else {
            if prepared.pending_state == "result"
                && assignment.reported_head_sha.as_deref() != prepared.pending_head.as_deref()
            {
                return Err(Error::rejected(
                    "hosted report receipt did not carry the reported commit",
                ));
            }
            if prepared.pending_state != "result" && assignment.reported_head_sha.is_some() {
                return Err(Error::rejected("hosted failure receipt carried a commit"));
            }
        }
        return Ok(ReportAck::Accepted);
    }
    if status == 409 {
        let code = body.get("code").and_then(Value::as_str);
        if matches!(code, Some("fenced" | "terminal")) {
            return Ok(ReportAck::Fenced);
        }
    }
    Err(Error::invalid(
        "unavailable",
        "hosted assignment report was not accepted",
    ))
}

fn mark_accepted(path: &Path, state: &str) -> Result<()> {
    let _lock = match try_lock(path)? {
        Some(lock) => lock,
        None => return Ok(()),
    };
    let Some(mut binding) = read_kickoff_file(path)? else {
        return Ok(());
    };
    if binding.reported_state.is_some() {
        return Ok(());
    }
    binding.reported_state = Some(state.to_string());
    write_kickoff_file(path, &binding)?;
    drop_agent_credential(path);
    Ok(())
}

/// The assignment is over: its cached credential goes with it. The board ends
/// it on its own; this only keeps a dead token off the disk.
///
/// CAD-2165: a tombstone is written first, so a `write_cache` that races this
/// drop sees it and refuses (or removes what it just published). A writer that
/// died between create and rename also strands a token in a `.tmp` beside the
/// cache, so those are removed here too.
fn drop_agent_credential(binding: &Path) {
    let cache = binding.with_extension("agent");
    let _ = write_private(&binding.with_extension("agent.dropped"), b"1\n");
    let _ = fs::remove_file(&cache);
    let zip = binding.with_extension("zip");
    let _ = fs::remove_file(&zip);
    for stale_base in [&cache, &zip] {
        if let (Some(dir), Some(name)) = (
            stale_base.parent(),
            stale_base.file_name().and_then(|name| name.to_str()),
        ) {
            let prefix = format!(".{name}.");
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let file = entry.file_name();
                    let Some(file) = file.to_str() else { continue };
                    if file.starts_with(&prefix) && file.ends_with(".tmp") {
                        let _ = fs::remove_file(entry.path());
                    }
                }
            }
        }
    }
}

fn mark_fenced(path: &Path) -> Result<()> {
    let _lock = match try_lock(path)? {
        Some(lock) => lock,
        None => return Ok(()),
    };
    let Some(mut binding) = read_kickoff_file(path)? else {
        return Ok(());
    };
    if binding.reported_state.is_some() {
        return Ok(());
    }
    binding.settled = true;
    write_kickoff_file(path, &binding)?;
    drop_agent_credential(path);
    Ok(())
}

struct FileLock {
    _file: File,
}

fn open_lock(binding: &Path, flags: libc::c_int) -> Result<Option<FileLock>> {
    let lock_path = binding.with_extension("lock");
    if let Some(parent) = lock_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&lock_path)?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), flags) };
    if rc != 0 {
        return Ok(None);
    }
    Ok(Some(FileLock { _file: file }))
}

fn try_lock(binding: &Path) -> Result<Option<FileLock>> {
    open_lock(binding, libc::LOCK_EX | libc::LOCK_NB)
}

fn acquire_lock(binding: &Path) -> Result<FileLock> {
    open_lock(binding, libc::LOCK_EX)?
        .ok_or_else(|| Error::busy("hosted kickoff binding lock could not be acquired"))
}

#[cfg(test)]
pub(super) fn settle_binding_for_test(state_dir: &Path, message_id: &str) -> Result<()> {
    mark_fenced(&binding_path(state_dir, message_id)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{NewAgent, Store};
    use serde_json::json;
    use std::thread;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    fn kickoff<'a>(message: &'a str, claim: &'a str) -> Kickoff<'a> {
        Kickoff {
            alias: "worker",
            issue_id: "CAD1460",
            assignment_id: "hla_00000000000000000000000000000001",
            worktree: "/absent",
            message_id: message,
            claim_id: claim,
            generation: 3,
            organization_id: "ws_report_driver",
            audience: "https://hosted-report.invalid",
            subject_id: Some("user_member"),
            issuer: Some("https://hosted-report.invalid"),
            profile_id: None,
            action: "dispatch",
            note: None,
            review: None,
            task_bundle: None,
        }
    }

    fn store_message(dir: &Path) -> Store {
        Store::open(&dir.join("cadence.sqlite3")).unwrap()
    }

    fn register(store: &Store, dir: &Path) {
        store
            .register_agent(&NewAgent {
                alias: "worker",
                provider: "fake",
                endpoint_kind: "managed",
                role: "worker",
                cwd: dir.to_str().unwrap(),
                sandbox: "read-only",
                instructions: None,
                params: None,
                team_role: None,
                model_policy: None,
            })
            .unwrap();
    }

    fn bind(dir: &Path, message: &str) {
        store_kickoff_binding(
            dir,
            "acme",
            "https://hosted-report.invalid",
            &kickoff(message, "hlc_00000000000000000000000000000001"),
            "do the work",
        )
        .unwrap();
    }

    fn file(dir: &Path, message: &str) -> Value {
        let bytes = fs::read(binding_path(dir, message).unwrap()).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[test]
    fn kickoff_without_original_identity_is_not_persisted() {
        let dir = tempfile::tempdir().unwrap();
        for (subject, issuer) in [
            (None, None),
            (Some("user_member"), None),
            (None, Some("https://hosted-report.invalid")),
            (
                Some("invalid/subject"),
                Some("https://hosted-report.invalid"),
            ),
            (Some("user_member"), Some("invalid\nissuer")),
        ] {
            let mut binding = kickoff("missing-1", "hlc_00000000000000000000000000000001");
            binding.subject_id = subject;
            binding.issuer = issuer;
            assert!(store_kickoff_binding(
                dir.path(),
                "acme",
                "https://hosted-report.invalid",
                &binding,
                "do the work",
            )
            .is_err());
            assert!(!binding_path(dir.path(), "missing-1").unwrap().exists());
        }
    }

    #[test]
    fn crash_gap_recovers_from_the_message_row_without_transport() {
        let dir = tempfile::tempdir().unwrap();
        bind(dir.path(), "gap-1");
        let store = store_message(dir.path());
        register(&store, dir.path());
        store
            .enqueue("worker", "do the work", None, "gap-1", "user")
            .unwrap();
        let message = match store.take_queued("worker").unwrap() {
            crate::store::Take::Message(message) => message,
            _ => panic!("expected a claimed message"),
        };
        store.mark_running("gap-1", "turn-1").unwrap();
        store
            .finish(
                &message,
                "completed",
                &json!({"status": "completed", "text": "landed", "sha": SHA}),
                None,
            )
            .unwrap();
        assert!(file(dir.path(), "gap-1")["pending_state"].is_null());
        let started = Instant::now();
        ReportDriver::new(dir.path())
            .tick(&store, Instant::now())
            .unwrap();
        assert!(started.elapsed() < Duration::from_millis(500));
        let saved = file(dir.path(), "gap-1");
        assert_eq!(saved["pending_state"], "result");
        assert_eq!(saved["pending_head"], SHA);
        assert!(saved["reported_state"].is_null());
        assert_eq!(saved["text"], "do the work");
        assert_eq!(store.message("gap-1").unwrap().unwrap().state, "completed");
    }

    #[test]
    fn recovery_uses_the_durable_reported_revision_not_checkout_head() {
        for mode in ["missing", "invalid", "trailer", "explicit"] {
            let dir = tempfile::tempdir().unwrap();
            let repo = dir.path().join("checkout");
            fs::create_dir(&repo).unwrap();
            let git = |args: &[&str]| {
                let output = Command::new("git")
                    .arg("-C")
                    .arg(&repo)
                    .args([
                        "-c",
                        "user.name=Synthetic revision proof",
                        "-c",
                        "user.email=revision@example.test",
                        "-c",
                        "commit.gpgsign=false",
                    ])
                    .args(args)
                    .env("GIT_CONFIG_GLOBAL", "/dev/null")
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .output()
                    .unwrap();
                assert!(output.status.success(), "{:?}", output.stderr);
                String::from_utf8(output.stdout).unwrap().trim().to_string()
            };
            git(&["init", "--initial-branch=revision-proof"]);
            git(&["commit", "--allow-empty", "-m", "Original revision"]);
            let original = git(&["rev-parse", "HEAD"]);
            let mut binding = kickoff("revision-1", "hlc_00000000000000000000000000000001");
            binding.worktree = repo.to_str().unwrap();
            store_kickoff_binding(
                dir.path(),
                "acme",
                "https://hosted-report.invalid",
                &binding,
                "do the work",
            )
            .unwrap();
            let store = store_message(dir.path());
            register(&store, &repo);
            store
                .enqueue("worker", "do the work", None, "revision-1", "user")
                .unwrap();
            let message = match store.take_queued("worker").unwrap() {
                crate::store::Take::Message(message) => message,
                _ => panic!("expected a claimed message"),
            };
            store.mark_running("revision-1", "turn-1").unwrap();
            let result = match mode {
                "missing" => json!({"text": "Completed without reporting a revision"}),
                "invalid" => json!({"sha": "not-a-revision", "text": format!("SHA: {original}")}),
                "trailer" => json!({"text": format!("Completed\nSHA: {original}")}),
                "explicit" => json!({"sha": original, "text": format!("SHA: {}", "f".repeat(40))}),
                _ => unreachable!(),
            };
            store.finish(&message, "completed", &result, None).unwrap();
            git(&["commit", "--allow-empty", "-m", "Later unrelated revision"]);
            assert_ne!(git(&["rev-parse", "HEAD"]), original);
            ReportDriver::new(dir.path())
                .tick(&store, Instant::now())
                .unwrap();
            let pending = file(dir.path(), "revision-1");
            if matches!(mode, "missing" | "invalid") {
                assert_eq!(pending["pending_state"], "failed", "{mode}");
                assert!(pending["pending_head"].is_null(), "{mode}");
            } else {
                assert_eq!(pending["pending_state"], "result", "{mode}");
                assert_eq!(pending["pending_head"], original, "{mode}");
            }
            assert_eq!(
                store.message("revision-1").unwrap().unwrap().result,
                Some(result)
            );
        }
    }

    #[test]
    fn cancelled_and_reconciled_rows_report_and_unknown_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_message(dir.path());
        register(&store, dir.path());
        bind(dir.path(), "cancel-1");
        store
            .enqueue("worker", "queued work", None, "cancel-1", "user")
            .unwrap();
        store
            .cancel("cancel-1", "operator", Some("dropped"))
            .unwrap();
        bind(dir.path(), "unknown-1");
        store
            .enqueue("worker", "lost", None, "unknown-1", "user")
            .unwrap();
        let lost = match store.take_queued("worker").unwrap() {
            crate::store::Take::Message(message) => message,
            _ => panic!("expected a claimed message"),
        };
        store.mark_running("unknown-1", "turn-2").unwrap();
        store
            .finish(
                &lost,
                "unknown",
                &json!({"status": "unknown", "text": ""}),
                Some("lost"),
            )
            .unwrap();
        ReportDriver::new(dir.path())
            .tick(&store, Instant::now())
            .unwrap();
        assert_eq!(file(dir.path(), "cancel-1")["pending_state"], "failed");
        assert!(file(dir.path(), "cancel-1")["pending_head"].is_null());
        assert!(file(dir.path(), "unknown-1")["pending_state"].is_null());
        store
            .reconcile(
                "unknown-1",
                "completed",
                Some("checked"),
                "operator",
                Some(SHA),
            )
            .unwrap();
        ReportDriver::new(dir.path())
            .tick(&store, Instant::now())
            .unwrap();
        let reconciled = file(dir.path(), "unknown-1");
        assert_eq!(reconciled["pending_state"], "result");
        assert_eq!(reconciled["pending_head"], SHA);
        let row = store.message("unknown-1").unwrap().unwrap();
        assert_eq!(row.state, "completed");
        assert_eq!(row.result.as_ref().unwrap()["sha"], SHA);
    }

    #[test]
    fn a_matching_receipt_is_accepted_and_a_fence_is_not() {
        let prepared = Prepared {
            org: "acme".to_string(),
            endpoint: "https://hosted-report.invalid".to_string(),
            organization_id: "ws_report_driver".to_string(),
            assignment_id: "hla_00000000000000000000000000000001".to_string(),
            claim_id: "hlc_00000000000000000000000000000001".to_string(),
            generation: 3,
            pending_state: "result".to_string(),
            pending_head: Some(SHA.to_string()),
            body: json!({}),
            work_kind: None,
            subject_id: Some("user_member".to_string()),
            issuer: Some("https://hosted-report.invalid".to_string()),
        };
        let receipt = |sha: Value, state: &str| {
            json!({
                "version": VERSION,
                "assignment_id": "hla_00000000000000000000000000000001",
                "organization_id": "ws_report_driver",
                "issue_id": "CAD1460",
                "action": "dispatch",
                "execution": "local",
                "state": state,
                "generation": 3,
                "claim_id": "hlc_00000000000000000000000000000001",
                "target": Value::Null,
                "created_by_subject_id": "user_member",
                "client_agent_id": Value::Null,
                "guidance": Value::Null,
                "reported_head_sha": sha,
                "text": Value::Null,
            })
        };
        assert!(matches!(
            classify_reply(&prepared, 200, &receipt(json!(SHA), "result")).unwrap(),
            ReportAck::Accepted
        ));
        assert!(classify_reply(
            &prepared,
            200,
            &receipt(json!("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"), "result")
        )
        .is_err());
        assert!(matches!(
            classify_reply(&prepared, 409, &json!({"code": "fenced"})).unwrap(),
            ReportAck::Fenced
        ));
        let dir = tempfile::tempdir().unwrap();
        bind(dir.path(), "fence-1");
        let path = binding_path(dir.path(), "fence-1").unwrap();
        let mut binding = read_kickoff_file(&path).unwrap().unwrap();
        binding.pending_state = Some("result".to_string());
        binding.pending_head = Some(SHA.to_string());
        write_kickoff_file(&path, &binding).unwrap();
        mark_fenced(&path).unwrap();
        let saved = file(dir.path(), "fence-1");
        assert!(saved["reported_state"].is_null());
        assert_eq!(saved["settled"], true);
        assert_eq!(saved["pending_head"], SHA);
    }

    #[test]
    fn concurrent_different_claims_cannot_overwrite_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().to_path_buf();
        let left = "hlc_00000000000000000000000000000001";
        let right = "hlc_00000000000000000000000000000002";
        let left_ok = std::sync::atomic::AtomicUsize::new(0);
        let right_ok = std::sync::atomic::AtomicUsize::new(0);
        thread::scope(|scope| {
            for index in 0..8 {
                let state = state.clone();
                let left_ok = &left_ok;
                let right_ok = &right_ok;
                scope.spawn(move || {
                    let claim = if index % 2 == 0 { left } else { right };
                    let saved = store_kickoff_binding(
                        &state,
                        "acme",
                        "https://hosted-report.invalid",
                        &kickoff("race-1", claim),
                        "do the work",
                    );
                    if saved.is_ok() {
                        let counter = if claim == left { left_ok } else { right_ok };
                        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                });
            }
        });
        let saved = file(dir.path(), "race-1");
        let claim = saved["claim_id"].as_str().unwrap();
        assert!(claim == left || claim == right);
        assert_eq!(saved["text"], "do the work");
        assert_eq!(saved["generation"], 3);
        if claim == left {
            assert!(left_ok.load(std::sync::atomic::Ordering::SeqCst) > 0);
            assert_eq!(right_ok.load(std::sync::atomic::Ordering::SeqCst), 0);
        } else {
            assert!(right_ok.load(std::sync::atomic::Ordering::SeqCst) > 0);
            assert_eq!(left_ok.load(std::sync::atomic::Ordering::SeqCst), 0);
        }
    }

    #[test]
    fn hosted_binding_target_reads_only_a_live_file() {
        let dir = tempfile::tempdir().unwrap();
        assert!(hosted_binding_target(dir.path(), "target-1")
            .unwrap()
            .is_none());
        bind(dir.path(), "target-1");
        let target = hosted_binding_target(dir.path(), "target-1")
            .unwrap()
            .unwrap();
        assert_eq!(target.org, "acme");
        assert_eq!(target.endpoint, "https://hosted-report.invalid");
        assert_eq!(target.organization_id, "ws_report_driver");
        let path = binding_path(dir.path(), "target-1").unwrap();
        let mut value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        value["reported_state"] = json!("result");
        fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
        assert!(hosted_binding_target(dir.path(), "target-1")
            .unwrap()
            .is_none());
        value["reported_state"] = Value::Null;
        value["settled"] = json!(true);
        fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
        assert!(hosted_binding_target(dir.path(), "target-1")
            .unwrap()
            .is_none());
    }

    // CAD-2149, independent acceptance: the assignment ending removes ITS
    // credential file and only that one, whichever way it ends.
    #[test]
    fn ending_an_assignment_removes_only_its_own_agent_credential_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let plant = |message: &str| {
            bind(dir.path(), message);
            let path = agent_credential_path(dir.path(), message).unwrap();
            fs::write(&path, b"{}").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            path
        };
        let (fenced, accepted, live) = (
            plant("end-fenced"),
            plant("end-accepted"),
            plant("end-live"),
        );
        mark_fenced(&binding_path(dir.path(), "end-fenced").unwrap()).unwrap();
        assert!(!fenced.exists() && accepted.exists() && live.exists());
        mark_accepted(&binding_path(dir.path(), "end-accepted").unwrap(), "result").unwrap();
        assert!(
            !accepted.exists(),
            "an accepted final report left its credential"
        );
        assert!(live.exists(), "another assignment's credential was removed");
        assert!(hosted_binding_target(dir.path(), "end-fenced")
            .unwrap()
            .is_none());
        assert!(hosted_binding_target(dir.path(), "end-accepted")
            .unwrap()
            .is_none());
        assert!(hosted_binding_target(dir.path(), "end-live")
            .unwrap()
            .is_some());
    }

    #[test]
    fn cad2584_private_app_package_custody_pins_digest_and_cleans_up_on_settle() {
        let dir = tempfile::tempdir().unwrap();
        bind(dir.path(), "pkg-1");
        let zip_bytes = b"PK\x03\x04synthetic-private-app-zip";
        let install_id = "install_demo123";
        let expected_digest = format!("sha256:{}", "a".repeat(64));

        // Target pins require install_id and reject malformed filenames or non-ZIP bytes.
        assert!(store_private_app_package(
            dir.path(),
            "pkg-1",
            "pkg_ref_1",
            "../evil.zip",
            zip_bytes,
            None,
            None,
            None,
        )
        .is_err());
        assert!(store_private_app_package(
            dir.path(),
            "pkg-1",
            "pkg_ref_1",
            "app.zip",
            b"not-a-zip",
            None,
            None,
            None,
        )
        .is_err());
        assert!(store_private_app_package(
            dir.path(),
            "pkg-1",
            "pkg_ref_1",
            "app.zip",
            zip_bytes,
            None,
            Some(&expected_digest),
            None,
        )
        .is_err());

        let custody = store_private_app_package(
            dir.path(),
            "pkg-1",
            "pkg_ref_1",
            "app-v1.zip",
            zip_bytes,
            Some(install_id),
            Some(&expected_digest),
            Some("c1:gen1"),
        )
        .unwrap();
        assert_eq!(custody.artifact_ref, "pkg_ref_1");
        assert_eq!(custody.zip_sha256, sha256_prefixed(zip_bytes));

        // Exact repeat is idempotent; conflicting repeat refuses.
        assert_eq!(
            store_private_app_package(
                dir.path(),
                "pkg-1",
                "pkg_ref_1",
                "app-v1.zip",
                zip_bytes,
                Some(install_id),
                Some(&expected_digest),
                Some("c1:gen1"),
            )
            .unwrap(),
            custody
        );
        assert!(store_private_app_package(
            dir.path(),
            "pkg-1",
            "pkg_ref_2",
            "app-v1.zip",
            zip_bytes,
            Some(install_id),
            Some(&expected_digest),
            Some("c1:gen1"),
        )
        .is_err());

        // Wrong ref refused; matching ref returns verified bytes.
        assert!(read_private_app_package(dir.path(), "pkg-1", "wrong_ref").is_err());
        let (read_custody, read_bytes) =
            read_private_app_package(dir.path(), "pkg-1", "pkg_ref_1").unwrap();
        assert_eq!(read_custody, custody);
        assert_eq!(read_bytes, zip_bytes);

        // Tampered .zip fails SHA-256 verification.
        let zip_path = private_app_package_path(dir.path(), "pkg-1").unwrap();
        fs::write(&zip_path, b"PK\x03\x04tampered").unwrap();
        assert!(read_private_app_package(dir.path(), "pkg-1", "pkg_ref_1").is_err());

        // Restore good bytes, then settle: both .agent and .zip disappear.
        fs::write(&zip_path, zip_bytes).unwrap();
        assert!(read_private_app_package(dir.path(), "pkg-1", "pkg_ref_1").is_ok());
        mark_fenced(&binding_path(dir.path(), "pkg-1").unwrap()).unwrap();
        assert!(!zip_path.exists());
        assert!(read_private_app_package(dir.path(), "pkg-1", "pkg_ref_1").is_err());
    }

    #[test]
    fn bundle_tools_policy_persists_validates_replay_and_merges_conservatively() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = json!({
            "schema_version": "cadence-task-bundle.v1",
            "tools": {
                "allowed_apps": ["GitHub", "waba"],
                "enabled_tools": ["cadence_writes"],
                "disabled_tools": ["wiki", "memory_propose"]
            }
        });
        let mut ko = kickoff("msg-tools-1", "hlc_tools1");
        ko.task_bundle = Some(bundle);
        store_kickoff_binding(dir.path(), "acme", "https://acme.example", &ko, "go").unwrap();

        // Exact repeat passes idempotently; mismatched tools policy is refused.
        store_kickoff_binding(dir.path(), "acme", "https://acme.example", &ko, "go").unwrap();
        let mut altered = kickoff("msg-tools-1", "hlc_tools1");
        altered.task_bundle = Some(json!({
            "schema_version": "cadence-task-bundle.v1",
            "tools": { "allowed_apps": null, "enabled_tools": [], "disabled_tools": [] }
        }));
        assert!(
            store_kickoff_binding(dir.path(), "acme", "https://acme.example", &altered, "go")
                .is_err()
        );

        let target = hosted_binding_target(dir.path(), "msg-tools-1")
            .unwrap()
            .unwrap();
        assert_eq!(
            target.bundle_tools,
            Some(BundleToolsPolicy {
                allowed_apps: Some(vec!["github".into(), "waba".into()]),
                enabled_tools: vec!["cadence_writes".into()],
                disabled_tools: vec!["wiki".into(), "memory_propose".into()],
            })
        );

        // Malformed non-object `tools`, non-array `disabled_tools`/`enabled_tools`, and non-array `allowed_apps` fail closed.
        assert_eq!(
            BundleToolsPolicy::from_task_bundle(Some(&json!({ "tools": "bad" }))),
            Some(BundleToolsPolicy::deny_all_mcp())
        );
        assert_eq!(
            BundleToolsPolicy::from_task_bundle(Some(&json!({
                "tools": { "allowed_apps": "github", "enabled_tools": "cadence_writes", "disabled_tools": "wiki" }
            }))),
            Some(BundleToolsPolicy::deny_all_mcp())
        );
        assert_eq!(
            BundleToolsPolicy::from_task_bundle(Some(&json!({ "tools": null }))),
            None
        );

        // Legacy `.bind` files without `bundle_tools` remain valid and yield `None`.
        bind(dir.path(), "msg-legacy-1");
        let legacy = hosted_binding_target(dir.path(), "msg-legacy-1")
            .unwrap()
            .unwrap();
        assert_eq!(legacy.bundle_tools, None);

        // Multi-turn merge intersects `allowed_apps` & `enabled_tools` and unions `disabled_tools`.
        let merged = BundleToolsPolicy::merge_restrictive(&[
            BundleToolsPolicy {
                allowed_apps: Some(vec!["github".into(), "waba".into()]),
                enabled_tools: vec!["cadence_writes".into(), "channels_post".into()],
                disabled_tools: vec!["wiki".into()],
            },
            BundleToolsPolicy {
                allowed_apps: Some(vec!["waba".into(), "crm".into()]),
                enabled_tools: vec!["cadence_writes".into()],
                disabled_tools: vec!["mail".into()],
            },
        ]);
        assert_eq!(merged.allowed_apps, Some(vec!["waba".to_string()]));
        assert_eq!(merged.enabled_tools, vec!["cadence_writes".to_string()]);
        assert_eq!(
            merged.disabled_tools,
            vec!["wiki".to_string(), "mail".to_string()]
        );
    }
}
