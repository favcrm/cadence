use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::{
    Error, Result, GRANT_KEYS, MARK_ADMITTED, MARK_HELD, MARK_INTENT, MARK_KEYS, PROVENANCE,
    TTL_MAX, TTL_MIN,
};
use crate::issue::model;
use crate::issue::workflow as wf;

pub(super) fn coded(code: &'static str, message: impl Into<String>) -> Error {
    Error::invalid(code, message)
}

pub(super) fn sha256_prefixed(text: &str) -> String {
    let hash = Sha256::digest(text.as_bytes());
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}

fn sha256_shape(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    })
}

/// `grant-` + 32 lowercase hex of real entropy — unguessable, unique.
pub(super) fn fresh_grant_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut bytes))
        .map_err(|e| Error::internal(format!("cannot mint a grant id: {e}")))?;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("grant-{hex}"))
}

pub(super) fn valid_grant_id(id: &str) -> bool {
    id.strip_prefix("grant-").is_some_and(|hex| {
        hex.len() == 32
            && hex
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    })
}

/// The honest tracker attribution for a grant-admitted plan — the
/// workflow grant decided, never a fabricated direct operator decision.
pub(super) fn grant_decision(grant_id: &str) -> String {
    format!("workflow grant {grant_id}")
}

/// `OWNER/REPO` normalized: trimmed, lowercased, exactly two segments of
/// `[a-z0-9._-]` — the spelling [`AuthorizedRun::repo`] carries and the
/// landing path compares `to_ascii_lowercase` against.
pub(super) fn normalize_repo(input: &str) -> Result<String> {
    let raw = input.trim();
    if raw.is_empty() || raw.chars().any(char::is_control) {
        return Err(Error::rejected(
            "repo must be OWNER/REPO, never empty or control characters",
        ));
    }
    let parts: Vec<&str> = raw.split('/').collect();
    if parts.len() != 2
        || parts.iter().any(|p| {
            p.is_empty()
                || *p == "."
                || *p == ".."
                || !p
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        })
    {
        return Err(Error::rejected(format!(
            "repo '{raw}' — expected OWNER/REPO (letters, digits, . _ -)"
        )));
    }
    Ok(format!(
        "{}/{}",
        parts[0].to_ascii_lowercase(),
        parts[1].to_ascii_lowercase()
    ))
}

/// The repo is a *registered* repository of the project — and stays one.
/// Registration is path + remote, so the check reads the CURRENT remote
/// identity of each registered checkout ([`project::repo_identity`]):
/// a `git remote set-url origin https://github.com/evil/…` since the
/// grant revokes it on the spot. The live normalized remote must equal
/// `github.com/{owner}/{repo}` case-insensitively — the exact
/// [`crate::delivery::project_pr_refusal`] comparison, never a suffix
/// match. A repo with no resolvable checkout falls back to its recorded
/// remote (the only registration evidence left).
pub(super) fn registered_repo(pm_dir: &Path, project_key: &str, repo: &str) -> Result<bool> {
    let projects = crate::issue::project::list(pm_dir)?;
    let Some(project) = projects.iter().find(|p| p.key == project_key) else {
        return Err(crate::issue::project::unknown_project(project_key, pm_dir));
    };
    let want =
        crate::issue::project::normalize_remote(&format!("github.com/{repo}")).to_ascii_lowercase();
    Ok(project.repos.iter().any(|r| {
        let recorded = |repo: &crate::issue::project::Repo| {
            repo.remote.as_deref().is_some_and(|rec| {
                crate::issue::project::normalize_remote(rec).to_ascii_lowercase() == want
            })
        };
        match r.path.as_deref() {
            // A resolvable registered checkout is authoritative: the
            // grant survives only while its CURRENT remote names the
            // bound repo — a `remote set-url` or a dropped origin
            // revokes on the spot; the recorded string cannot rescue it.
            Some(path) => match crate::issue::project::repo_identity(
                &crate::issue::project::expand_home(path),
            ) {
                Some((_, live)) => live.is_some_and(|n| n.to_ascii_lowercase() == want),
                None => recorded(r),
            },
            None => recorded(r),
        }
    }))
}

/// One allowlist entry normalized the way the landing glob match
/// (`crate::review::glob_match`) expects: repo-relative, `/`-separated,
/// no absolute/traversal/control forms, and never a whole-repository
/// wildcard — `src/specific/**` is fine, `*`, `**`, `**/*` refuse.
fn normalize_path(input: &str) -> Result<String> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err(Error::rejected("an allowed path may not be empty"));
    }
    if raw.chars().any(char::is_control) || raw.contains('\\') {
        return Err(Error::rejected(format!(
            "allowed path '{raw}' — repo-relative `/` paths only"
        )));
    }
    if raw.starts_with('/')
        || raw.ends_with('/')
        || raw.starts_with("~/")
        || (raw.len() >= 2 && raw.as_bytes()[1] == b':')
    {
        return Err(Error::rejected(format!(
            "allowed path '{raw}' must be repo-relative — no absolute or drive paths"
        )));
    }
    if raw.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return Err(Error::rejected(format!(
            "allowed path '{raw}' carries a ''/'.'/'..' segment — no traversal"
        )));
    }
    if raw.chars().all(|c| matches!(c, '*' | '/' | '?')) {
        return Err(Error::rejected(format!(
            "allowed path '{raw}' would match the whole repository — name a subtree \
             or file instead (`src/specific/**`, `docs/readme.md`)"
        )));
    }
    Ok(raw.to_string())
}

/// Sorted, de-duplicated normalized allowlist — the stored order the
/// grant and every run receipt compare byte-for-byte.
pub(super) fn normalize_paths(values: &[String]) -> Result<Vec<String>> {
    if values.is_empty() {
        return Err(Error::rejected(
            "--unattended needs at least one --allow-path <repo-relative path>",
        ));
    }
    let mut out = BTreeSet::new();
    for v in values {
        out.insert(normalize_path(v)?);
    }
    Ok(out.into_iter().collect())
}

/// `inputs` as the renderer sees them — an object of strings.
pub(super) fn input_map(value: Option<&Value>) -> Result<BTreeMap<String, String>> {
    match value {
        None | Some(Value::Null) => Ok(BTreeMap::new()),
        Some(Value::Object(map)) => {
            let mut out = BTreeMap::new();
            for (k, v) in map {
                let Some(s) = v.as_str() else {
                    return Err(Error::rejected(format!(
                        "input '{k}' must be a string — `--input {k}=<value>`"
                    )));
                };
                out.insert(k.clone(), s.to_string());
            }
            Ok(out)
        }
        Some(_) => Err(Error::rejected(
            "'inputs' must be an object of string values — `--input k=v`",
        )),
    }
}

/// The effective input values a render binds: the provided value when
/// nonempty, else the template default — the same rule [`wf::render`]
/// applies. Stored so the grant names exactly what was bound; the
/// render SHA-256 is what admission compares.
pub(super) fn effective_inputs(
    template_text: &str,
    provided: &BTreeMap<String, String>,
) -> Result<Map<String, Value>> {
    let tpl = wf::parse_template(template_text)?;
    let mut out = Map::new();
    for (k, spec) in &tpl.inputs {
        let value = provided
            .get(k)
            .filter(|v| !v.is_empty())
            .cloned()
            .or_else(|| spec.default.clone())
            .unwrap_or_default();
        out.insert(k.clone(), Value::String(value));
    }
    Ok(out)
}

pub(super) fn json_string_map(map: &BTreeMap<String, String>) -> Map<String, Value> {
    map.iter()
        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
        .collect()
}

/// A parsed, fully validated grant as stored inside the latest
/// `workflow_approved` payload's `unattended` object. Anything else —
/// missing key, extra key, wrong type, non-native provenance — parses
/// to a refusal and confers no authority.
pub(super) struct Grant {
    pub(super) grant_id: String,
    pub(super) revision: u32,
    pub(super) repo: String,
    pub(super) paths: Vec<String>,
    pub(super) inputs: BTreeMap<String, String>,
    pub(super) template_sha256: String,
    pub(super) render_sha256: String,
    pub(super) ttl_secs: u64,
    pub(super) expires_at: f64,
}

pub(super) fn parse_grant(value: &Value, what: &str) -> Result<Grant> {
    let malformed = |detail: String| coded("unattended_malformed", format!("{what}: {detail}"));
    let Some(map) = value.as_object() else {
        return Err(malformed("the grant is not an object".to_string()));
    };
    for key in map.keys() {
        if !GRANT_KEYS.contains(&key.as_str()) {
            return Err(malformed(format!("unknown grant key '{key}'")));
        }
    }
    for key in GRANT_KEYS.iter().filter(|k| **k != "renewed") {
        if !map.contains_key(*key) {
            return Err(malformed(format!("grant is missing '{key}'")));
        }
    }
    if let Some(r) = map.get("renewed") {
        if r.as_bool() != Some(true) {
            return Err(malformed("'renewed' is not `true`".to_string()));
        }
    }
    if map["provenance"].as_str() != Some(PROVENANCE) {
        return Err(malformed("grant provenance is not native".to_string()));
    }
    let grant_id = map["grant_id"].as_str().unwrap_or_default().to_string();
    let revision = map["revision"]
        .as_u64()
        .and_then(|revision| u32::try_from(revision).ok())
        .ok_or_else(|| malformed("grant revision is not a bounded integer".to_string()))?;
    if !valid_grant_id(&grant_id) {
        return Err(malformed("grant_id is not a daemon-minted id".to_string()));
    }
    let repo = map["repo"].as_str().unwrap_or_default().to_string();
    if normalize_repo(&repo).map_err(|e| malformed(e.to_string()))? != repo {
        return Err(malformed("repo is not normalized".to_string()));
    }
    let paths: Vec<String> = map["paths"]
        .as_array()
        .ok_or_else(|| malformed("paths is not an array".to_string()))?
        .iter()
        .map(|v| {
            let s = v
                .as_str()
                .ok_or_else(|| malformed("a path is not a string".to_string()))?;
            if normalize_path(s).map_err(|e| malformed(e.to_string()))? != s {
                return Err(malformed("a path is not normalized".to_string()));
            }
            Ok(s.to_string())
        })
        .collect::<Result<_>>()?;
    if paths.is_empty() {
        return Err(malformed("paths is empty".to_string()));
    }
    let mut sorted = paths.clone();
    sorted.sort();
    sorted.dedup();
    if sorted != paths {
        return Err(malformed(
            "paths are not the sorted de-duplicated record".to_string(),
        ));
    }
    let inputs = map["inputs"]
        .as_object()
        .ok_or_else(|| malformed("inputs is not an object".to_string()))?
        .iter()
        .map(|(k, v)| {
            v.as_str()
                .map(|s| (k.clone(), s.to_string()))
                .ok_or_else(|| malformed("an input value is not a string".to_string()))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    let template_sha256 = map["template_sha256"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let render_sha256 = map["render_sha256"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if !sha256_shape(&template_sha256) || !sha256_shape(&render_sha256) {
        return Err(malformed("a recorded digest is not a sha256".to_string()));
    }
    let ttl_secs = map["ttl_secs"].as_u64().unwrap_or_default();
    if !(TTL_MIN..=TTL_MAX).contains(&ttl_secs) {
        return Err(malformed("ttl_secs is outside 1..=86400".to_string()));
    }
    let issued_at = map["issued_at"].as_f64().unwrap_or_default();
    let expires_at = map["expires_at"].as_f64().unwrap_or_default();
    if !issued_at.is_finite()
        || !expires_at.is_finite()
        || expires_at != issued_at + ttl_secs as f64
    {
        return Err(malformed("issue/expiry times are inconsistent".to_string()));
    }
    Ok(Grant {
        grant_id,
        revision,
        repo,
        paths,
        inputs,
        template_sha256,
        render_sha256,
        ttl_secs,
        expires_at,
    })
}

/// A durable `unattended_run` mark — intent, held or admitted —
/// strictly parsed. A malformed mark never confers authority.
pub(super) struct Mark {
    pub(super) status: String,
    pub(super) grant_id: String,
    pub(super) project: String,
    pub(super) workflow: String,
    pub(super) repo: String,
    pub(super) paths: Vec<String>,
    pub(super) template_sha256: String,
    pub(super) render_sha256: String,
    pub(super) expires_at: f64,
    pub(super) proposed_by: String,
    pub(super) epic: String,
    pub(super) tickets: Vec<String>,
    pub(super) canonical: BTreeMap<String, String>,
    pub(super) reason: Option<String>,
}

impl Mark {
    /// Every issue id this mark binds: the epic and each ticket.
    pub(super) fn binds(&self, issue: &str) -> bool {
        self.epic == issue || self.tickets.iter().any(|t| t == issue)
    }

    pub(super) fn ids(&self) -> Vec<&str> {
        let mut ids = vec![self.epic.as_str()];
        ids.extend(self.tickets.iter().map(String::as_str));
        ids
    }
}

pub(super) fn parse_mark(value: &Value, seq: usize) -> Result<Mark> {
    let malformed = |detail: String| {
        coded(
            "unattended_malformed",
            format!("unattended run record #{seq}: {detail}"),
        )
    };
    let Some(map) = value.as_object() else {
        return Err(malformed("the record is not an object".to_string()));
    };
    for key in map.keys() {
        if !MARK_KEYS.contains(&key.as_str()) {
            return Err(malformed(format!("unknown record key '{key}'")));
        }
    }
    for key in MARK_KEYS.iter().filter(|k| **k != "reason") {
        if !map.contains_key(*key) {
            return Err(malformed(format!("record is missing '{key}'")));
        }
    }
    if map["provenance"].as_str() != Some(PROVENANCE) {
        return Err(malformed("record provenance is not native".to_string()));
    }
    let status = map["status"].as_str().unwrap_or_default().to_string();
    if !matches!(status.as_str(), MARK_INTENT | MARK_HELD | MARK_ADMITTED) {
        return Err(malformed(format!("unknown status '{status}'")));
    }
    let grant_id = map["grant_id"].as_str().unwrap_or_default().to_string();
    if !valid_grant_id(&grant_id) {
        return Err(malformed("grant_id is not a daemon-minted id".to_string()));
    }
    let project = map["project"].as_str().unwrap_or_default().to_string();
    model::check_key(&project).map_err(|e| malformed(e.to_string()))?;
    let workflow = map["workflow"].as_str().unwrap_or_default().to_string();
    if workflow.is_empty() || workflow.contains('/') {
        return Err(malformed(
            "workflow is not a stored-workflow name".to_string(),
        ));
    }
    let repo = map["repo"].as_str().unwrap_or_default().to_string();
    if normalize_repo(&repo).map_err(|e| malformed(e.to_string()))? != repo {
        return Err(malformed("repo is not normalized".to_string()));
    }
    let paths: Vec<String> = map["paths"]
        .as_array()
        .ok_or_else(|| malformed("paths is not an array".to_string()))?
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_string)
                .ok_or_else(|| malformed("a path is not a string".to_string()))
        })
        .collect::<Result<_>>()?;
    let template_sha256 = map["template_sha256"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let render_sha256 = map["render_sha256"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if !sha256_shape(&template_sha256) || !sha256_shape(&render_sha256) {
        return Err(malformed("a recorded digest is not a sha256".to_string()));
    }
    let expires_at = map["expires_at"].as_f64().unwrap_or_default();
    if !expires_at.is_finite() || expires_at <= 0.0 {
        return Err(malformed("expires_at is not a positive epoch".to_string()));
    }
    let proposed_by = map["proposed_by"].as_str().unwrap_or_default().to_string();
    if proposed_by.is_empty() {
        return Err(malformed("proposed_by is empty".to_string()));
    }
    let epic = map["epic"].as_str().unwrap_or_default().to_string();
    model::check_id(&epic).map_err(|e| malformed(e.to_string()))?;
    let tickets: Vec<String> = map["tickets"]
        .as_array()
        .ok_or_else(|| malformed("tickets is not an array".to_string()))?
        .iter()
        .map(|v| {
            let s = v
                .as_str()
                .ok_or_else(|| malformed("a ticket id is not a string".to_string()))?;
            model::check_id(s).map_err(|e| malformed(e.to_string()))?;
            Ok(s.to_string())
        })
        .collect::<Result<_>>()?;
    if tickets.is_empty() || tickets.contains(&epic) {
        return Err(malformed(
            "the ticket list is empty or names the epic".to_string(),
        ));
    }
    let canonical: BTreeMap<String, String> = map["canonical"]
        .as_object()
        .ok_or_else(|| malformed("canonical is not an object".to_string()))?
        .iter()
        .map(|(k, v)| {
            v.as_str()
                .map(|s| (k.clone(), s.to_string()))
                .ok_or_else(|| malformed("a canonical value is not a string".to_string()))
        })
        .collect::<Result<_>>()?;
    let fingerprints: BTreeMap<String, String> = map["fingerprints"]
        .as_object()
        .ok_or_else(|| malformed("fingerprints is not an object".to_string()))?
        .iter()
        .map(|(k, v)| {
            v.as_str()
                .map(|s| (k.clone(), s.to_string()))
                .ok_or_else(|| malformed("a fingerprint is not a string".to_string()))
        })
        .collect::<Result<_>>()?;
    // The fingerprint map must cover exactly the bound ids, and every
    // fingerprint must be the sha256 of the stored canonical text — a
    // mark whose pair disagrees with itself is tampered, not binding.
    let expected: BTreeSet<&String> = canonical.keys().collect();
    if expected != fingerprints.keys().collect::<BTreeSet<_>>() {
        return Err(malformed(
            "canonical and fingerprint key sets differ".to_string(),
        ));
    }
    let bound: BTreeSet<&String> = std::iter::once(&epic).chain(tickets.iter()).collect();
    if expected != bound {
        return Err(malformed(
            "canonical does not cover exactly the bound ids".to_string(),
        ));
    }
    for (id, canon) in &canonical {
        if fingerprints.get(id.as_str()).map(String::as_str)
            != Some(sha256_prefixed(canon).as_str())
        {
            return Err(malformed(format!(
                "{id}'s fingerprint does not match its canonical"
            )));
        }
    }
    let reason = match map.get("reason") {
        None => None,
        Some(Value::String(s)) => Some(s.clone()),
        _ => return Err(malformed("reason is not a string".to_string())),
    };
    Ok(Mark {
        status,
        grant_id,
        project,
        workflow,
        repo,
        paths,
        template_sha256,
        render_sha256,
        expires_at,
        proposed_by,
        epic,
        tickets,
        canonical,
        reason,
    })
}

/// The native authorization an issue-bound automatic step consumes:
/// the operator grant that admitted the run, read back at decision
/// time. `expires_at` is the *live* grant's expiry — an operator
/// `renew` extends exactly this field and nothing else.
pub struct AuthorizedRun {
    pub grant_id: String,
    pub project: String,
    pub epic: String,
    /// Normalized `owner/repo`.
    pub repo: String,
    /// Normalized repo-relative allowlist entries (glob-safe).
    pub paths: Vec<String>,
    pub expires_at: f64,
}

/// Live authority carried into a bound queue write, never from request fields.
pub struct DispatchAuthority {
    pub checkout: String,
    pub expires_at: f64,
}

/// Validated workflow and worker snapshot shared by issuance and renewal.
pub(super) struct ApprovalContext<'a> {
    pub(super) pm_dir: &'a Path,
    pub(super) project: &'a str,
    pub(super) name: &'a str,
    pub(super) text: &'a str,
    pub(super) daemon_aliases: &'a [String],
}

/// The server-side bounds of a grant candidate or renewal — template
/// hash, exact render hash, effective inputs — computed once.
pub(super) struct GrantBounds {
    pub(super) template_sha256: String,
    pub(super) render_sha256: String,
    pub(super) effective: Map<String, Value>,
    pub(super) warnings: Vec<crate::secret::Finding>,
}
