//! CAD-1586: `agent_settings_command` — the daemon end of
//! `cadence settings agents` — and `cli_settings_command`, its hosted
//! peer reached through the `/api/cli/settings_agents` relay.
//!
//! Every operation converges on the one settings authority: mutations
//! patch the presented snapshot config and run through
//! [`crate::agent_settings::save`] — the same CAS + reference + live-use
//! transaction the UI's `agent_settings_set` uses; `profile.sync` /
//! `profile.preview` delegate to [`crate::agent_settings::sync`] /
//! [`crate::agent_settings::preview`]. `expected_revision` is the
//! snapshot token; a stale one is a `conflict` before anything runs.
//!
//! Authority is the connection, never a field:
//!
//! - proven operator — every operation;
//! - a settings grant-holder — exactly the bound operation and payload.
//!   A designated agent requests a grant (`grant.request`), the operator
//!   approves the exact stored payload (`grant.allow`), and the agent
//!   reruns it with `grant_id` inside the payload. The grant binds the
//!   operation, the canonical payload bytes (a `--file` replaced after
//!   approval hashes differently and is refused before mutation), the
//!   expected revision, the requester's identity (alias + registration
//!   generation + peer uid), the org, a 15-minute expiry and a single
//!   use. Ordinary workers, member assistants, the master and unproven
//!   callers hold nothing: `grant.request` and `grant.list` are the only
//!   operations an agent connection may reach ungranted — a request is
//!   never authority.
//! - An approved-command child ([`Shared::grant_exec_matches`]) may read,
//!   but runs no mutation or grant verb: an approved argv is path-bound,
//!   not byte-bound.
//! - A remote caller arrives as `cli_envelope` (the container's proven
//!   relay), re-verified here against this daemon's board identity — a
//!   verified human owner is operator-class for this org's settings;
//!   `agents/<h>` principals need a hosted grant bound to their actor
//!   spelling and this org; service actors and members are refused. A
//!   local (pid-bound) grant never satisfies a remote subject.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::*;

#[path = "settings_rpc/reads_and_grants.rs"]
mod reads_and_grants;
use reads_and_grants::{remove_row, CatalogSelection};
/// The state-dir document that outlives master being down.
const GRANTS_FILE: &str = "settings-grants.json";
/// How long a request stays decidable and a grant stays usable.
const GRANT_TTL_SECS: i64 = 15 * 60;
/// A grant org value for this daemon's own (local) settings.
const LOCAL_ORG: &str = "local";

/// Operations that are read-only (no mutation, no export write).
/// `profile.preview` is read-only but revision-bound; `catalog.refresh`
/// is classed write — it spawns the provider catalog fetch.
pub(super) const READ_OPS: &[&str] = &[
    "snapshot",
    "history",
    "harness.list",
    "harness.show",
    "provider.list",
    "provider.show",
    "model.list",
    "model.show",
    "role.list",
    "profile.list",
    "profile.show",
    "pin.list",
    "profile.preview",
    "fleet.check",
];

/// Mutating, revision-bound operations (CAS on expected_revision).
pub(super) const WRITE_OPS: &[&str] = &[
    "apply",
    "harness.put",
    "harness.remove",
    "provider.put",
    "provider.remove",
    "model.put",
    "model.rename",
    "model.remove",
    "model.scope",
    "catalog.refresh",
    "catalog.import",
    "role.set",
    "role.clear",
    "profile.put",
    "profile.rename",
    "profile.remove",
    "profile.sync",
    "pin.put",
    "pin.remove",
];

/// Operator-only grant decisions — never agent-callable, never
/// grant_exec-callable.
pub(super) const GRANT_DECISION_OPS: &[&str] = &["grant.allow", "grant.reject", "grant.revoke"];
/// Agent-callable grant verbs — a petition and self-scoped listing.
pub(super) const GRANT_ASK_OPS: &[&str] = &["grant.request", "grant.list"];

pub(super) fn is_read_op(op: &str) -> bool {
    READ_OPS.contains(&op)
}
pub(super) fn is_write_op(op: &str) -> bool {
    WRITE_OPS.contains(&op)
}
pub(super) fn known_op(op: &str) -> bool {
    is_read_op(op)
        || is_write_op(op)
        || GRANT_DECISION_OPS.contains(&op)
        || GRANT_ASK_OPS.contains(&op)
        || op == "master.status"
        || op == "master.resume"
}
/// The `settings.write` envelope scope a remote op needs — mutations,
/// side-effecting fetches and grant decisions. Everything else is
/// `settings.read`.
pub(super) fn op_needs_write(op: &str) -> bool {
    is_write_op(op)
        || GRANT_DECISION_OPS.contains(&op)
        || op == "grant.request"
        || op == "master.resume"
}
/// Does `op` touch the settings document CAS (mutate or revision-bound
/// read)? `catalog.refresh` is a write-class side effect but does not
/// CAS the document — it takes no expected_revision.
pub(super) fn revision_bound(op: &str) -> bool {
    (is_write_op(op) && op != "catalog.refresh") || op == "profile.preview"
}
fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ---------- grant store (state_dir/settings-grants.json) ----------

/// Who a local request/grant binds: the connection-derived agent plus
/// its registration generation and the socket peer's kernel uid. Any of
/// the three changing (re-register, reopen, another uid) ends it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct AgentSubject {
    alias: String,
    generation: String,
    uid: u32,
}

/// Who a grant was minted for. `kind` is `agent` (a connection-derived
/// local subject) or `cli-agent` (a hosted `agents/<h>` principal bound
/// to an org) — a local pid-bound grant can never satisfy a remote
/// subject because the kinds differ.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind")]
enum GrantSubject {
    #[serde(rename = "agent")]
    Agent {
        alias: String,
        generation: String,
        uid: u32,
    },
    #[serde(rename = "cli-agent")]
    CliAgent { actor: String, sub: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SettingsRequest {
    id: String,
    /// The derived requester — connection identity or a re-verified
    /// hosted principal; recorded, never supplied by the request.
    subject: GrantSubject,
    /// The settings org the request was filed under — "local" for a
    /// socket caller, the verified company for a hosted principal.
    org: String,
    operation: String,
    /// The observed revision the requester bound (CAS ops must carry
    /// one; reads and refresh leave it absent).
    expected_revision: Option<String>,
    /// The exact payload the requester wants to run — the daemon
    /// digests it; the requester never supplies the digest.
    payload: Value,
    /// sha256 of canonical(payload), computed by the daemon — the
    payload_sha256: String,
    reason: String,
    created: i64,
    expires_at: i64,
    /// pending | allowed | rejected | expired
    status: String,
    decision_at: Option<i64>,
    grant_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SettingsGrant {
    id: String,
    request_id: String,
    subject: GrantSubject,
    operation: String,
    expected_revision: Option<String>,
    payload: Value,
    payload_sha256: String,
    org: String,
    issued_at: i64,
    expires_at: i64,
    revoked: bool,
    used_at: Option<i64>,
    /// How the grant was minted — "operator" or a verified remote
    /// provenance label; recorded, never a request field.
    issuer: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct GrantDoc {
    #[serde(default)]
    requests: Vec<SettingsRequest>,
    #[serde(default)]
    grants: Vec<SettingsGrant>,
}

/// Per-state-dir lock — the load/modify/save critical section.
fn grants_lock(state_dir: &Path) -> Arc<Mutex<()>> {
    static LOCKS: Mutex<Option<HashMap<String, Arc<Mutex<()>>>>> = Mutex::new(None);
    let key = state_dir.display().to_string();
    let mut map = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    let map = map.get_or_insert_with(HashMap::new);
    map.entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

fn grants_path(state_dir: &Path) -> std::path::PathBuf {
    state_dir.join(GRANTS_FILE)
}

fn grants_load(state_dir: &Path) -> Result<GrantDoc> {
    let path = grants_path(state_dir);
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(GrantDoc::default()),
        Err(e) => return Err(Error::rejected(format!("settings grants unreadable: {e}"))),
    };
    serde_json::from_str(&text)
        .map_err(|e| Error::rejected(format!("settings grants file is not valid JSON: {e}")))
}

fn grants_save(state_dir: &Path, doc: &GrantDoc) -> Result<()> {
    let path = grants_path(state_dir);
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(doc)
        .map_err(|e| Error::rejected(format!("settings grants encode failed: {e}")))?;
    fs::write(&tmp, &text)
        .map_err(|e| Error::rejected(format!("settings grants write failed: {e}")))?;
    fs::rename(&tmp, &path)
        .map_err(|e| Error::rejected(format!("settings grants commit failed: {e}")))
}

fn payload_digest(payload: &Value) -> String {
    let hash = Sha256::digest(crate::agent_settings::canonical(payload).as_bytes());
    hash.iter().map(|b| format!("{b:02x}")).collect()
}
fn request_json(r: &SettingsRequest) -> Value {
    json!({
        "id": r.id,
        "subject": r.subject,
        "org": r.org,
        "operation": r.operation,
        "expected_revision": r.expected_revision,
        "payload": r.payload,
        "payload_sha256": r.payload_sha256,
        "reason": r.reason,
        "created": r.created,
        "expires_at": r.expires_at,
        "status": r.status,
        "decision_at": r.decision_at,
        "grant_id": r.grant_id,
    })
}

fn grant_json(g: &SettingsGrant) -> Value {
    json!({
        "id": g.id,
        "request_id": g.request_id,
        "subject": g.subject,
        "operation": g.operation,
        "expected_revision": g.expected_revision,
        "payload": g.payload,
        "payload_sha256": g.payload_sha256,
        "org": g.org,
        "issued_at": g.issued_at,
        "expires_at": g.expires_at,
        "revoked": g.revoked,
        "used_at": g.used_at,
        "issuer": g.issuer,
    })
}

// ---------- caller classification ----------

/// The settings authority a connection carries, derived — never read
/// from the request.
pub(super) enum SettingsCaller {
    /// Proven operator shell.
    Operator,
    /// A daemon-spawned approved-command child (`CADENCE_GRANT_TOKEN`
    /// bound pid+argv): reads only; mutations need a settings grant the
    /// approved argv can never mint.
    GrantExec,
    /// A connection-derived agent (slot/enrollment identity).
    Agent(AgentSubject),
    /// A re-verified hosted human owner — operator-class for this org's
    /// settings; grant issuances are recorded under its provenance.
    RemoteOwner,
    /// A re-verified hosted `agents/<h>` principal — petition verbs and
    /// grant-bound operations only.
    RemoteAgent {
        actor: String,
        sub: String,
        org: String,
    },
    /// No agent identity and no operator proof.
    Unproven(String),
}

fn agent_registration_generation(agent: &crate::store::Agent) -> String {
    super::identity::owner_generation(agent)
        .unwrap_or_else(|| format!("{:016x}:no-endpoint", agent.created.to_bits()))
}

impl Shared {
    /// Classify the socket caller for settings verbs. Order matters:
    /// an approved-command child outranks the seam (its token is
    /// production authority); the seam answers before slot derivation
    /// so a pane run and a CI run decide identically; then the real
    /// slot/enrollment identity; then operator proof.
    fn settings_caller(&self, peer_pid: u32) -> Result<SettingsCaller> {
        if self.grant_exec_matches(peer_pid) {
            return Ok(SettingsCaller::GrantExec);
        }
        if let Some(asserted) = crate::test_seam::asserted() {
            return Ok(match asserted {
                crate::test_seam::Asserted::Operator => SettingsCaller::Operator,
                crate::test_seam::Asserted::Agent(alias) => {
                    match self.settings_agent_subject(&alias, peer_pid)? {
                        Some(s) => SettingsCaller::Agent(s),
                        None => SettingsCaller::Unproven(format!(
                            "test-seam agent '{alias}' has no registered row"
                        )),
                    }
                }
                crate::test_seam::Asserted::Unproven => SettingsCaller::Unproven(
                    "caller carries a test-seam 'unproven' assertion".to_string(),
                ),
            });
        }
        if self.agent_uid.is_some() {
            // In a split-uid daemon only the operator uid may carry
            // operator-class settings authority; the agent uid must
            // prove an alias.
            let uid = super::serve::frame_peer_uid(self.agent_uid)?;
            if let Some(agent_uid) = self.agent_uid {
                if uid == agent_uid {
                    self.revalidate_enrollments()?;
                    let lane = self
                        .slot_identity(peer_pid)?
                        .map(|who| who.lane().to_string());
                    return Ok(match lane {
                        Some(alias) if !alias.is_empty() => {
                            match self.settings_agent_subject(&alias, peer_pid)? {
                                Some(s) => SettingsCaller::Agent(s),
                                None => SettingsCaller::Unproven(format!(
                                    "pane agent '{alias}' has no registered row"
                                )),
                            }
                        }
                        _ => SettingsCaller::Unproven(format!(
                            "socket peer uid {uid} is agent-family but has no proved alias"
                        )),
                    });
                }
            }
        }
        self.revalidate_enrollments()?;
        if let Some(who) = self.slot_identity(peer_pid)? {
            let alias = who.lane();
            if alias.is_empty() {
                return Ok(SettingsCaller::Unproven(format!(
                    "caller pid {peer_pid} descends from a pane whose agent cannot be named"
                )));
            }
            // The master is a connection-derived agent like any other
            // (CAD-1586): it petitions and runs grant-bound operations
            // under its own subject — never a free pass and never a
            // blanket refusal.
            return Ok(match self.settings_agent_subject(alias, peer_pid)? {
                Some(s) => SettingsCaller::Agent(s),
                None => {
                    SettingsCaller::Unproven(format!("pane agent '{alias}' has no registered row"))
                }
            });
        }
        match self.operator_evidence(peer_pid) {
            Ok(()) => Ok(SettingsCaller::Operator),
            Err(why) => Ok(SettingsCaller::Unproven(why)),
        }
    }

    /// The subject a grant binds for a locally-registered agent: its
    /// alias, its registration generation (reopen/re-register ends it)
    /// and the socket peer's kernel uid. `None` when the alias names no
    /// registered agent.
    fn settings_agent_subject(&self, alias: &str, peer_pid: u32) -> Result<Option<AgentSubject>> {
        let Some(agent) = self.store.agent_opt(alias)? else {
            return Ok(None);
        };
        let generation = agent_registration_generation(&agent);
        let uid = super::serve::frame_peer_uid(self.agent_uid).unwrap_or_else(|_| {
            if cfg!(target_os = "linux") {
                peer_so_uid(peer_pid).unwrap_or_else(|| unsafe { libc::geteuid() })
            } else {
                unsafe { libc::geteuid() }
            }
        });
        let _ = peer_pid;
        Ok(Some(AgentSubject {
            alias: alias.to_string(),
            generation,
            uid,
        }))
    }
}

#[cfg(target_os = "linux")]
fn peer_so_uid(pid: u32) -> Option<u32> {
    // SO_PEERCRED equivalent read for diagnostics-free binding: the
    // process's real uid from /proc status.
    let text = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            return rest.split_whitespace().next()?.parse().ok();
        }
    }
    None
}

#[cfg(not(target_os = "linux"))]
fn peer_so_uid(_pid: u32) -> Option<u32> {
    None
}

// ---------- params hygiene ----------

/// Fields that must never appear on the local command: identity-shaped
/// names (`by`, `as`, `actor`, `caller`, `operator`, `reviewer`, `pane`,
/// `lane`, `pid`, `owner` — refused by `reject_identity_fields`), the
/// `agent` field (requester identity is connection-derived) and the
/// relay's `cli_envelope` (a local caller never presents one — its
/// presence on this socket means a caller is trying to ride the remote
/// authority channel).
fn reject_command_fields(params: &Value) -> Result<()> {
    reject_identity_fields(params, "agent settings command")?;
    for field in ["agent", "cli_envelope"] {
        if params.get(field).is_some() {
            return Err(Error::rejected(format!(
                "agent settings command: request field '{field}' is not accepted"
            )));
        }
    }
    Ok(())
}

fn payload_of(params: &Value) -> Result<&Value> {
    match params.get("payload") {
        None | Some(Value::Null) => Ok(&Value::Null),
        Some(p) => Ok(p),
    }
}

/// Every payload key must be in `allowed`; `grant_id` and
/// `payload_sha256` are always legal on op payloads.
fn check_payload(payload: &Value, allowed: &[&str], op: &str) -> Result<()> {
    let object = payload
        .as_object()
        .ok_or_else(|| Error::rejected(format!("{op} payload must be an object")))?;
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) && key != "grant_id" && key != "payload_sha256" {
            return Err(Error::rejected(format!(
                "{op} payload field '{key}' is not accepted"
            )));
        }
    }
    Ok(())
}

fn need_str<'a>(payload: &'a Value, field: &str, op: &str) -> Result<&'a str> {
    payload
        .get(field)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            Error::invalid(
                "invalid_request",
                format!("{op} requires payload field '{field}'"),
            )
        })
}

fn opt_bool(payload: &Value, field: &str, op: &str) -> Result<Option<bool>> {
    match payload.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        _ => Err(Error::invalid(
            "invalid_request",
            format!("{op} payload field '{field}' must be a boolean or null"),
        )),
    }
}

// ---------- config access ----------

/// One authoritative read: the presented config, the revision token
/// and the live observations — a single `agent_settings_get` snapshot
/// so rows and observations can never mix revisions.
fn current_view(shared: &Arc<Shared>) -> Result<(String, Value, Value)> {
    let snapshot = shared.rpc_agent_settings_get()?;
    let token = snapshot["revision"]
        .as_str()
        .ok_or_else(|| Error::internal("settings snapshot has no revision token"))?
        .to_string();
    let config = snapshot["config"].clone();
    let observations = snapshot["observations"].clone();
    Ok((token, config, observations))
}

/// Mutations need only the token + config from the one snapshot.
fn current_config(shared: &Arc<Shared>) -> Result<(String, Value)> {
    let (token, config, _) = current_view(shared)?;
    Ok((token, config))
}

/// `.put` merge: only the payload's supplied fields land in the row —
/// a mutation grant stays usable without an approved snapshot read,
/// and the digest binds exactly the requested patch. On an existing
/// row absent fields preserve; on a new row `defaults` supplies them
/// or the create refuses.
fn merge_row(
    config: &mut Value,
    table: &str,
    payload: &Value,
    op: &str,
    defaults: impl FnOnce(&Value, Option<&Value>) -> Result<Value>,
) -> Result<()> {
    let id = need_str(payload, "id", op)?;
    let rows = config
        .get_mut(table)
        .and_then(Value::as_array_mut)
        .ok_or_else(|| Error::invalid("invalid_config", format!("config.{table} is missing")))?;
    let position = rows
        .iter()
        .position(|row| row.get("id").and_then(Value::as_str) == Some(id));
    let existing = position.map(|i| rows[i].clone());
    let merged = defaults(payload, existing.as_ref())?;
    match position {
        Some(i) => rows[i] = merged,
        None => rows.push(merged),
    }
    Ok(())
}

/// Required-on-create string: supplied wins, then the stored row, else
/// a refusal that names the field.
fn merge_str(payload: &Value, existing: Option<&Value>, field: &str, op: &str) -> Result<String> {
    if let Some(v) = payload.get(field) {
        return match v.as_str() {
            Some(s) if !s.is_empty() => Ok(s.to_string()),
            _ => Err(Error::invalid(
                "invalid_request",
                format!("{op} payload field '{field}' must be a non-empty string"),
            )),
        };
    }
    existing
        .and_then(|row| row.get(field))
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| {
            Error::invalid(
                "invalid_request",
                format!("{op} requires payload field '{field}' (no stored value)"),
            )
        })
}

/// Optional string: supplied wins, then stored, then `default`.
fn merge_str_opt(
    payload: &Value,
    existing: Option<&Value>,
    field: &str,
    default: &str,
) -> Result<String> {
    if let Some(v) = payload.get(field) {
        return match v.as_str() {
            Some(s) => Ok(s.to_string()),
            _ => Err(Error::invalid(
                "invalid_request",
                format!("payload field '{field}' must be a string"),
            )),
        };
    }
    Ok(existing
        .and_then(|row| row.get(field))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| default.to_string()))
}

/// Optional bool: supplied wins, then stored, else `None` for the
/// caller to default.
fn merge_bool(
    payload: &Value,
    existing: Option<&Value>,
    field: &str,
    op: &str,
) -> Result<Option<bool>> {
    if let Some(v) = payload.get(field) {
        return match v.as_bool() {
            Some(b) => Ok(Some(b)),
            _ => Err(Error::invalid(
                "invalid_request",
                format!("{op} payload field '{field}' must be a boolean"),
            )),
        };
    }
    Ok(existing
        .and_then(|row| row.get(field))
        .and_then(Value::as_bool))
}

/// Refuse a stale or absent expected revision. `expected` is what the
/// caller observed; `current` is the live token.
fn expect_revision(expected: Option<&str>, current: &str) -> Result<()> {
    match expected {
        Some(token) if token == current => Ok(()),
        Some(token) => Err(Error::conflict(
            0,
            format!("settings revision is {current} (expected {token})"),
        )),
        None => Err(Error::invalid(
            "invalid_request",
            format!("expected_revision is required (current revision is {current})"),
        )),
    }
}

/// What role `role` actually launches with, resolved the way launch
/// resolution resolves it: a stored claim wins only while the target
/// provider's role selector still records that exact model (a reset
/// or native replacement makes the claim stale, not effective); an
/// empty claim inherits — the provider role selector when one exists,
/// then the provider baseline, then provider_default. `claim` is the
/// raw `roleDefaults` string.
fn role_resolution(
    config: &Value,
    defaults: &crate::model_defaults::ModelDefaults,
    pi: Option<&crate::pi_policy::PiPolicy>,
    role: &str,
    claim: &str,
) -> Result<Value> {
    let mut rows = serde_json::Map::new();
    // The launch providers a claim or an inherit can land on: the pi
    // policy when a Pi-family provider exists, plus every native
    // provider id.
    let wants_pi = has_pi_provider(config)
        || !claim.is_empty()
            && launch_provider_of(config, claim)
                .is_some_and(|provider| crate::adapter::registry::pi_family_provider(&provider));
    if wants_pi {
        // Pi defaults are runtime-role shaped; the final resolver also
        // supplies the platform fallback when no policy default is set.
        rows.insert(
            "pi".to_string(),
            provider_role_row(defaults, "pi", role, pi)?,
        );
    }
    for provider in crate::adapter::registry::model_provider_ids() {
        if provider == "pi" {
            continue;
        }
        let policy = if crate::adapter::registry::pi_family_provider(provider) {
            pi
        } else {
            None
        };
        rows.insert(
            provider.to_string(),
            provider_role_row(defaults, provider, role, policy)?,
        );
    }
    Ok(json!({
        "requested": claim,
        "providers": Value::Object(rows),
    }))
}

/// The selector state for one (provider, role), in launch order: the
/// role's own selector wins, else the provider baseline - the same
/// precedence `inherit` applies at launch. A concrete model there is the
/// answer. With no concrete team model, Pi uses its stored runtime-role
/// default, then the existing final resolver's platform fallback.
fn provider_role_row(
    defaults: &crate::model_defaults::ModelDefaults,
    provider: &str,
    role: &str,
    pi: Option<&crate::pi_policy::PiPolicy>,
) -> Result<Value> {
    let team = defaults.providers.get(provider).map(|entry| {
        if let Some(selector) = entry.roles.get(role) {
            (selector, crate::model_defaults::SOURCE_ROLE_DEFAULT)
        } else {
            (
                &entry.default,
                crate::model_defaults::SOURCE_PROVIDER_BASELINE,
            )
        }
    });
    match team {
        Some((crate::model_defaults::ModelSelector::Model { model }, source)) => {
            Ok(json!({"model": model, "source": source}))
        }
        _ if crate::adapter::registry::pi_family_provider(provider) => {
            let runtime_role = if role == "master" { "master" } else { "worker" };
            let configured = pi.and_then(|policy| {
                if runtime_role == "master" {
                    policy.models.default.master.as_deref()
                } else {
                    policy.models.default.worker.as_deref()
                }
            });
            if let Some(model) = configured {
                return Ok(json!({
                    "model": model,
                    "source": crate::model_defaults::SOURCE_PI_POLICY_DEFAULT,
                }));
            }
            let (model, platform) =
                crate::pi_policy::resolve_model_with_source(pi, runtime_role, None)?;
            Ok(json!({
                "model": model,
                "source": if platform {
                    crate::model_defaults::SOURCE_PLATFORM_DEFAULT
                } else {
                    crate::model_defaults::SOURCE_PI_POLICY_DEFAULT
                },
            }))
        }
        _ => Ok(json!({
            "model": Value::Null,
            "source": crate::model_defaults::SOURCE_PROVIDER_DEFAULT,
        })),
    }
}

/// Does any provider row carry the "Pi extension" kind — the
/// launch-provider gate for the pi row in the role report.
fn has_pi_provider(config: &Value) -> bool {
    config
        .get("providers")
        .and_then(Value::as_array)
        .map(|providers| {
            providers
                .iter()
                .any(|row| row.get("kind").and_then(Value::as_str) == Some("Pi extension"))
        })
        .unwrap_or(false)
}
/// One provider row's `kind` from the presented config.
fn provider_kind_of<'a>(config: &'a Value, provider: &str) -> Option<&'a str> {
    config
        .get("providers")
        .and_then(Value::as_array)?
        .iter()
        .find(|row| row.get("id").and_then(Value::as_str) == Some(provider))?
        .get("kind")
        .and_then(Value::as_str)
}

/// The launch provider for model id `model` — the `launch_target`
/// mapping read off the presented config: a Pi extension provider's
/// models launch on "pi"; a registered native provider's on itself.
/// `None` when the model or its provider is unknown or the kind can
/// not launch — the claim then cannot resolve anywhere.
fn launch_provider_of(config: &Value, model: &str) -> Option<String> {
    let provider = config
        .get("models")
        .and_then(Value::as_array)?
        .iter()
        .find(|row| row.get("id").and_then(Value::as_str) == Some(model))?
        .get("provider")
        .and_then(Value::as_str)?
        .to_string();
    let kind = config
        .get("providers")
        .and_then(Value::as_array)?
        .iter()
        .find(|row| row.get("id").and_then(Value::as_str) == Some(provider.as_str()))?
        .get("kind")
        .and_then(Value::as_str)?;
    match kind {
        "Pi extension" => Some("pi".to_string()),
        "native CLI"
            if crate::adapter::registry::model_provider_ids().contains(&provider.as_str()) =>
        {
            Some(provider)
        }
        _ => None,
    }
}

// ---------- operations ----------

impl Shared {
    /// `agent_settings_command` — the one resource-command entry.
    /// Caller authority is derived before any op runs; a refusal leaves
    /// no write.
    pub(super) fn rpc_agent_settings_command(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_command_fields(params)?;
        let op = required_str(params, "operation")?;
        if !known_op(op) {
            return Err(Error::invalid(
                "invalid_request",
                format!("unknown settings operation '{op}'"),
            ));
        }
        let expected = optional_str(params, "expected_revision");
        let payload = payload_of(params)?;
        self.settings_op(op, expected, payload, peer_pid)
    }

    /// Run `op` for a classified caller — shared by the local and the
    /// hosted (`cli_settings_command`) path: the caller differs, the
    /// operation + transaction do not.
    fn settings_op(
        self: &Arc<Self>,
        op: &str,
        expected: Option<&str>,
        payload: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        let caller = self.settings_caller(peer_pid)?;
        self.settings_op_caller(op, expected, payload, caller, "operator")
    }

    /// The classified-caller half: `issuer` is the recorded provenance
    /// for grant decisions ("operator" locally, "cli:<org>|<sub>" for a
    /// re-verified hosted owner).
    pub(super) fn settings_op_caller(
        self: &Arc<Self>,
        op: &str,
        expected: Option<&str>,
        payload: &Value,
        caller: SettingsCaller,
        issuer: &str,
    ) -> Result<Value> {
        match &caller {
            SettingsCaller::Operator | SettingsCaller::RemoteOwner => {}
            SettingsCaller::Unproven(why) => {
                return Err(Error::rejected(format!(
                    "settings command '{op}' refused: this connection derives no \
                     agent identity and is not provably the operator: {why}"
                )));
            }
            SettingsCaller::GrantExec => {
                // An approved-argv child keeps read visibility — the
                // path it was approved for — but argv never bound the
                // bytes, so mutations and grant verbs need a real
                // settings grant, which is bound to an agent subject.
                // `master.status` is a settings.read-class op: an
                // approved `cadence master status` child may run it —
                // a smuggled grant_id in argv binds a different subject
                // and fails the grant check anyway.
                if !is_read_op(op) && op != "master.status" {
                    return Err(Error::rejected(format!(
                        "settings command '{op}' refused: an approved-command \
                         connection may read settings but never mutate them or \
                         decide grants — the approval bound argv, not payload \
                         bytes (CAD-1586)"
                    )));
                }
            }
            SettingsCaller::Agent(subject) => {
                if GRANT_ASK_OPS.contains(&op) {
                    // handled below — petition and self-scoped list
                } else if GRANT_DECISION_OPS.contains(&op) {
                    return Err(Error::rejected(format!(
                        "settings command '{op}' refused: grant decisions are \
                         the operator's — agent '{}' may request a grant, never \
                         issue one",
                        subject.alias
                    )));
                } else {
                    // Any other op for an agent connection needs a
                    // grant bound to this exact subject + payload +
                    // revision. `grant_id` travels inside the payload.
                    let bound = GrantSubject::Agent {
                        alias: subject.alias.clone(),
                        generation: subject.generation.clone(),
                        uid: subject.uid,
                    };
                    self.settings_use_grant(
                        &bound,
                        &subject.alias,
                        LOCAL_ORG,
                        op,
                        expected,
                        payload,
                    )?;
                }
            }
            SettingsCaller::RemoteAgent { actor, sub, org } => {
                if GRANT_ASK_OPS.contains(&op) {
                    // petition and self-scoped list — bound cli-agent
                } else if GRANT_DECISION_OPS.contains(&op) {
                    return Err(Error::rejected(format!(
                        "settings command '{op}' refused: grant decisions are \
                         the operator's — a hosted agent principal may request \
                         a grant, never issue one"
                    )));
                } else {
                    let bound = GrantSubject::CliAgent {
                        actor: actor.clone(),
                        sub: sub.clone(),
                    };
                    self.settings_use_grant(&bound, actor, org, op, expected, payload)?;
                }
            }
        }
        match op {
            // ---- petitions and decisions ----
            // Decision ops take the caller's observed revision when one
            // is supplied: the operator approving against a stale view
            // is a conflict, not a silent write (an absent token stays
            // unbound — the CLI sends one, tests send none).
            "grant.request" => self.settings_grant_request(&caller, payload),
            "grant.list" => self.settings_grant_list(&caller),
            "grant.allow" | "grant.reject" | "grant.revoke" => {
                if expected.is_some() {
                    let (token, _) = current_config(self)?;
                    expect_revision(expected, &token)?;
                }
                match op {
                    "grant.allow" => self.settings_grant_allow(payload, issuer),
                    "grant.reject" => self.settings_grant_reject(payload),
                    _ => self.settings_grant_revoke(payload),
                }
            }
            // ---- reads ----
            "snapshot" => self.rpc_agent_settings_get(),
            // CAD-1624: read-only visibility into the launch gate — every
            // registered agent evaluated against the stored Pi policy, so a
            // policy edit is inspectable before it strands the fleet.
            "fleet.check" => {
                let policy = self.stored_pi_policy()?;
                let agents = self.store.agents()?;
                Ok(crate::agent_settings::fleet_check(policy.as_ref(), &agents))
            }
            "history" => {
                let snapshot = self.rpc_agent_settings_get()?;
                Ok(json!({
                    "history": snapshot["history"].clone(),
                    "revision": snapshot["revision"].clone(),
                }))
            }
            "harness.list" => self.read_list("harnesses"),
            "harness.show" => self.read_show("harnesses", "harness", payload),
            "provider.list" => self.read_list("providers"),
            "provider.show" => self.read_show("providers", "provider", payload),
            "model.list" => self.read_models(),
            "model.show" => self.read_model_show(payload),
            "role.list" => self.read_roles(),
            "profile.list" => self.read_profiles(),
            "profile.show" => self.read_profile_show(payload),
            "pin.list" => self.read_list("pins"),
            "profile.preview" => {
                check_payload(payload, &["profile", "harness"], op)?;
                let (token, _) = current_config(self)?;
                expect_revision(expected, &token)?;
                let pm = self.pm()?;
                crate::agent_settings::preview(
                    &pm.dir,
                    &self.store,
                    &token,
                    need_str(payload, "profile", op)?,
                    need_str(payload, "harness", op)?,
                )
            }
            // CAD-1586: master launch diagnosis — a settings-scoped
            // operation (settings.read envelope). It is deliberately
            // NOT in READ_OPS: ordinary agents need a grant to read
            // master internals; the operator reads it free. Not
            // revision-bound and takes no payload fields beyond
            // grant_id/payload_sha256.
            "master.status" => {
                check_payload(payload, &[], op)?;
                self.master_status_document()
            }
            // CAD-1586: registered-but-unlaunchable master recovery —
            // the bounded lifecycle op (try_resume verbatim). A write-class
            // op (settings.write scope for a remote peer) that is not
            // revision-bound; agents reach it only through a bound
            // settings grant; a grant_exec argv can never run it —
            // `master resume` is never-listed AND refused here.
            "master.resume" => {
                check_payload(payload, &[], op)?;
                if expected.is_some() {
                    return Err(Error::invalid(
                        "invalid_request",
                        "master.resume takes no expected_revision",
                    ));
                }
                self.master_resume()
            }
            "catalog.refresh" => {
                check_payload(payload, &["provider"], op)?;
                let pm = self.pm()?;
                crate::agent_settings::catalog(&pm.dir, need_str(payload, "provider", op)?)
            }
            // ---- mutations ----
            "apply" => {
                check_payload(payload, &["config"], op)?;
                let config = payload.get("config").cloned().ok_or_else(|| {
                    Error::invalid("invalid_request", "apply requires payload field 'config'")
                })?;
                self.settings_apply(expected, config, payload)
            }
            "harness.put" => {
                check_payload(payload, &["id", "label", "cli", "note"], op)?;
                self.settings_patch(expected, payload, |config, p| {
                    merge_row(config, "harnesses", p, op, |p, existing| {
                        Ok(json!({
                            "id": need_str(p, "id", op)?,
                            "label": merge_str(p, existing, "label", op)?,
                            "cli": merge_str(p, existing, "cli", op)?,
                            "note": merge_str_opt(p, existing, "note", "")?,
                        }))
                    })
                })
            }
            "harness.remove" => {
                check_payload(payload, &["id"], op)?;
                self.settings_patch(expected, payload, |config, p| {
                    remove_row(config, "harnesses", need_str(p, "id", op)?)
                })
            }
            "provider.put" => {
                check_payload(
                    payload,
                    &["id", "label", "kind", "pin", "gate", "paid", "note"],
                    op,
                )?;
                self.settings_patch(expected, payload, |config, p| {
                    merge_row(config, "providers", p, op, |p, existing| {
                        let kind = merge_str(p, existing, "kind", op)?;
                        // A create defaults gate to the kind's Pi
                        // extension shape and paid to false — an
                        // absent flag preserves the stored value.
                        let gate_default = kind == "Pi extension";
                        Ok(json!({
                            "id": need_str(p, "id", op)?,
                            "label": merge_str(p, existing, "label", op)?,
                            "kind": kind,
                            "pin": merge_str_opt(p, existing, "pin", "")?,
                            "gate": merge_bool(p, existing, "gate", op)?.unwrap_or(gate_default),
                            "paid": merge_bool(p, existing, "paid", op)?.unwrap_or(false),
                            "note": merge_str_opt(p, existing, "note", "")?,
                        }))
                    })
                })
            }
            "provider.remove" => {
                check_payload(payload, &["id"], op)?;
                self.settings_patch(expected, payload, |config, p| {
                    let id = need_str(p, "id", op)?;
                    let referenced = config
                        .get("models")
                        .and_then(Value::as_array)
                        .map(|rows| {
                            rows.iter()
                                .filter(|m| m.get("provider").and_then(Value::as_str) == Some(id))
                                .filter_map(|m| m.get("id").and_then(Value::as_str))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    if !referenced.is_empty() {
                        return Err(Error::rejected(format!(
                            "provider '{id}' still has models {} — remove them first",
                            referenced.join(", ")
                        )));
                    }
                    remove_row(config, "providers", id)
                })
            }
            "model.put" => {
                check_payload(
                    payload,
                    &[
                        "id", "provider", "ctx", "out", "thinking", "images", "scope",
                    ],
                    op,
                )?;
                self.settings_patch(expected, payload, |config, p| {
                    let id = need_str(p, "id", op)?.to_string();
                    merge_row(config, "models", p, op, |p, existing| {
                        // Catalog facts merge as tri-state: an absent
                        // field preserves the stored value (unknown
                        // stays unknown, never coerced false); a new
                        // row defaults to null.
                        let thinking = match opt_bool(p, "thinking", op)? {
                            Some(v) => json!(v),
                            None => existing
                                .and_then(|row| row.get("thinking").cloned())
                                .unwrap_or(Value::Null),
                        };
                        let images = match opt_bool(p, "images", op)? {
                            Some(v) => json!(v),
                            None => existing
                                .and_then(|row| row.get("images").cloned())
                                .unwrap_or(Value::Null),
                        };
                        Ok(json!({
                            "id": id.clone(),
                            "provider": merge_str(p, existing, "provider", op)?,
                            "ctx": merge_str_opt(p, existing, "ctx", "")?,
                            "out": merge_str_opt(p, existing, "out", "")?,
                            "thinking": thinking,
                            "images": images,
                        }))
                    })?;
                    let gated = config["models"]
                        .as_array()
                        .and_then(|rows| rows.iter().find(|row| row["id"].as_str() == Some(&id)))
                        .and_then(|row| row["provider"].as_str())
                        .and_then(|provider| provider_kind_of(config, provider))
                        == Some("Pi extension");
                    let explicit_scope = if p.get("scope").is_some() {
                        if !gated {
                            return Err(Error::rejected(
                                "Pi launch scope does not apply to native-CLI models",
                            ));
                        }
                        Some(need_str(p, "scope", op)?)
                    } else {
                        None
                    };
                    if gated {
                        let scopes = config
                            .get_mut("scope")
                            .and_then(Value::as_object_mut)
                            .ok_or_else(|| {
                                Error::invalid("invalid_config", "config.scope is missing")
                            })?;
                        if let Some(scope) = explicit_scope {
                            scopes.insert(id, json!(scope));
                        } else {
                            scopes.entry(id).or_insert_with(|| json!("off"));
                        }
                    }
                    Ok(())
                })
            }
            "model.rename" => {
                check_payload(payload, &["id", "to"], op)?;
                self.settings_patch(expected, payload, |config, p| {
                    let id = need_str(p, "id", op)?;
                    let to = need_str(p, "to", op)?;
                    let models = config
                        .get_mut("models")
                        .and_then(Value::as_array_mut)
                        .ok_or_else(|| {
                            Error::invalid("invalid_config", "config.models is missing")
                        })?;
                    if models
                        .iter()
                        .any(|row| row.get("id").and_then(Value::as_str) == Some(to))
                    {
                        return Err(Error::rejected(format!(
                            "model rename refused: '{to}' already exists"
                        )));
                    }
                    let row = models
                        .iter_mut()
                        .find(|row| row.get("id").and_then(Value::as_str) == Some(id))
                        .ok_or_else(|| {
                            Error::invalid("invalid_request", format!("unknown model '{id}'"))
                        })?;
                    row["id"] = json!(to);
                    // Every reference moves with the id in the same
                    // transaction: launch scope, role defaults, and
                    // explicit profile models.
                    if let Some(scope) = config.get_mut("scope").and_then(Value::as_object_mut) {
                        if let Some(mode) = scope.remove(id) {
                            scope.insert(to.to_string(), mode);
                        }
                    }
                    if let Some(roles) = config
                        .get_mut("roleDefaults")
                        .and_then(Value::as_object_mut)
                    {
                        for (_, value) in roles.iter_mut() {
                            if value.as_str() == Some(id) {
                                *value = json!(to);
                            }
                        }
                    }
                    if let Some(profiles) = config.get_mut("profiles").and_then(Value::as_array_mut)
                    {
                        for profile in profiles.iter_mut() {
                            if profile.get("model").and_then(Value::as_str) == Some(id) {
                                profile["model"] = json!(to);
                            }
                        }
                    }
                    Ok(())
                })
            }
            "model.remove" => {
                check_payload(payload, &["id"], op)?;
                self.settings_patch(expected, payload, |config, p| {
                    let id = need_str(p, "id", op)?;
                    if let Some(scope) = config.get_mut("scope").and_then(Value::as_object_mut) {
                        scope.remove(id);
                    }
                    remove_row(config, "models", id)
                })
            }
            "model.scope" => {
                check_payload(payload, &["id", "scope"], op)?;
                self.settings_patch(expected, payload, |config, p| {
                    let id = need_str(p, "id", op)?;
                    let mode = need_str(p, "scope", op)?;
                    if !matches!(mode, "off" | "allow" | "master" | "worker") {
                        return Err(Error::invalid(
                            "invalid_request",
                            "scope must be off, allow, master, or worker",
                        ));
                    }
                    let provider = config
                        .get("models")
                        .and_then(Value::as_array)
                        .and_then(|rows| {
                            rows.iter()
                                .find(|row| row.get("id").and_then(Value::as_str) == Some(id))
                                .and_then(|row| row.get("provider").and_then(Value::as_str))
                                .map(str::to_string)
                        })
                        .ok_or_else(|| {
                            Error::invalid("invalid_request", format!("unknown model '{id}'"))
                        })?;
                    let kind = config
                        .get("providers")
                        .and_then(Value::as_array)
                        .and_then(|rows| {
                            rows.iter()
                                .find(|row| {
                                    row.get("id").and_then(Value::as_str) == Some(provider.as_str())
                                })
                                .and_then(|row| row.get("kind").and_then(Value::as_str))
                                .map(str::to_string)
                        })
                        .unwrap_or_default();
                    if kind == "native CLI" {
                        return Err(Error::rejected(format!(
                            "model '{id}' is a native-CLI provider model — the Pi \
                             launch scope does not apply to it"
                        )));
                    }
                    config
                        .get_mut("scope")
                        .and_then(Value::as_object_mut)
                        .ok_or_else(|| Error::invalid("invalid_config", "config.scope is missing"))?
                        .insert(id.to_string(), json!(mode));
                    Ok(())
                })
            }
            "catalog.import" => {
                check_payload(payload, &["provider", "models"], op)?;
                let provider = need_str(payload, "provider", op)?.to_string();
                let selection = match payload.get("models") {
                    Some(Value::String(s)) if s == "all-new" => CatalogSelection::AllNew,
                    Some(Value::Array(items)) => CatalogSelection::Ids(
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect(),
                    ),
                    _ => {
                        return Err(Error::invalid(
                            "invalid_request",
                            "catalog.import requires payload 'models': an array of \
                             ids or \"all-new\"",
                        ))
                    }
                };
                self.settings_catalog_import(expected, payload, &provider, selection)
            }
            "role.set" => {
                check_payload(payload, &["role", "model"], op)?;
                self.settings_patch(expected, payload, |config, p| {
                    let role = need_str(p, "role", op)?;
                    let roles = config
                        .get_mut("roleDefaults")
                        .and_then(Value::as_object_mut)
                        .ok_or_else(|| {
                            Error::invalid("invalid_config", "config.roleDefaults is missing")
                        })?;
                    if !roles.contains_key(role) {
                        return Err(Error::invalid(
                            "invalid_request",
                            format!("unknown team role '{role}'"),
                        ));
                    }
                    roles.insert(role.to_string(), json!(need_str(p, "model", op)?));
                    Ok(())
                })
            }
            "role.clear" => {
                check_payload(payload, &["role"], op)?;
                self.settings_patch(expected, payload, |config, p| {
                    let role = need_str(p, "role", op)?;
                    let roles = config
                        .get_mut("roleDefaults")
                        .and_then(Value::as_object_mut)
                        .ok_or_else(|| {
                            Error::invalid("invalid_config", "config.roleDefaults is missing")
                        })?;
                    if !roles.contains_key(role) {
                        return Err(Error::invalid(
                            "invalid_request",
                            format!("unknown team role '{role}'"),
                        ));
                    }
                    roles.insert(role.to_string(), json!(""));
                    Ok(())
                })
            }
            "profile.put" => {
                check_payload(payload, &["id", "role", "model", "job"], op)?;
                self.settings_patch(expected, payload, |config, p| {
                    merge_row(config, "profiles", p, op, |p, existing| {
                        Ok(json!({
                            "id": need_str(p, "id", op)?,
                            "role": merge_str(p, existing, "role", op)?,
                            "model": merge_str_opt(p, existing, "model", "inherit")?,
                            "job": merge_str(p, existing, "job", op)?,
                        }))
                    })
                })
            }
            "profile.rename" => {
                check_payload(payload, &["id", "to"], op)?;
                self.settings_patch(expected, payload, |config, p| {
                    let id = need_str(p, "id", op)?;
                    let to = need_str(p, "to", op)?;
                    let profiles = config
                        .get_mut("profiles")
                        .and_then(Value::as_array_mut)
                        .ok_or_else(|| {
                            Error::invalid("invalid_config", "config.profiles is missing")
                        })?;
                    if profiles
                        .iter()
                        .any(|row| row.get("id").and_then(Value::as_str) == Some(to))
                    {
                        return Err(Error::rejected(format!(
                            "profile rename refused: '{to}' already exists"
                        )));
                    }
                    let row = profiles
                        .iter_mut()
                        .find(|row| row.get("id").and_then(Value::as_str) == Some(id))
                        .ok_or_else(|| {
                            Error::invalid("invalid_request", format!("unknown profile '{id}'"))
                        })?;
                    row["id"] = json!(to);
                    Ok(())
                })
            }
            "profile.remove" => {
                check_payload(payload, &["id"], op)?;
                self.settings_patch(expected, payload, |config, p| {
                    remove_row(config, "profiles", need_str(p, "id", op)?)
                })
            }
            "profile.sync" => {
                check_payload(payload, &["profile"], op)?;
                let (token, _) = current_config(self)?;
                expect_revision(expected, &token)?;
                let profile = match payload.get("profile") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(id)) => Some(id.as_str()),
                    Some(_) => {
                        return Err(Error::invalid(
                            "invalid_request",
                            "'profile' must be a string or null",
                        ))
                    }
                };
                let agents = self.store.agents()?;
                let pm = self.pm()?;
                crate::agent_settings::sync(&pm, &self.store, &agents, &token, profile)
            }
            "pin.put" => {
                check_payload(payload, &["pkg", "pinned"], op)?;
                self.settings_patch(expected, payload, |config, p| {
                    let pkg = need_str(p, "pkg", op)?;
                    let pins = config
                        .get_mut("pins")
                        .and_then(Value::as_array_mut)
                        .ok_or_else(|| {
                            Error::invalid("invalid_config", "config.pins is missing")
                        })?;
                    let row = json!({"pkg": pkg, "pinned": need_str(p, "pinned", op)?});
                    match pins
                        .iter()
                        .position(|pin| pin.get("pkg").and_then(Value::as_str) == Some(pkg))
                    {
                        Some(i) => pins[i] = row,
                        None => pins.push(row),
                    }
                    Ok(())
                })
            }
            "pin.remove" => {
                check_payload(payload, &["pkg"], op)?;
                self.settings_patch(expected, payload, |config, p| {
                    let pkg = need_str(p, "pkg", op)?;
                    let pins = config
                        .get_mut("pins")
                        .and_then(Value::as_array_mut)
                        .ok_or_else(|| {
                            Error::invalid("invalid_config", "config.pins is missing")
                        })?;
                    let before = pins.len();
                    pins.retain(|pin| pin.get("pkg").and_then(Value::as_str) != Some(pkg));
                    if pins.len() == before {
                        return Err(Error::invalid(
                            "invalid_request",
                            format!("unknown pin '{pkg}'"),
                        ));
                    }
                    Ok(())
                })
            }
            _ => Err(Error::internal(format!(
                "settings operation '{op}' is not implemented"
            ))),
        }
    }
}
