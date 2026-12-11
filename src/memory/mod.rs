//! Project memory — reviewed, scoped facts shared across agents.
//!
//! One fact per file at `<pm>/<project>/memory/<slug>.md`: YAML
//! frontmatter plus a body holding the fact (≤5 lines), a `**Why:**`
//! line and a `**How to apply:**` line.
//!
//! Authority-bearing writes go through daemon RPC and its native caller
//! verifier. No agent identity is not operator proof: operator actions need
//! their own positive connection evidence.
//!
//! New proposals use `policy::PolicyV2`; `policy::qualify` owns the approval
//! matrix and `v2` owns its locked transitions. Existing v1 records retain
//! their native two-reviewer/PM lifecycle. Incomplete historical receipts
//! remain readable but never become retrieval authority.
//!
//! Retrieval requires an accepted, policy-qualified and applicable claim.
//! Scope axes retain their union semantics; a write requires a nonempty
//! source and at least one axis. Role restrictions are an additional gate,
//! not an axis. `matching` withholds explicit staleness, unknown target
//! roles and v2 unused expiry, separately from verification-age labels.
//! Source attestation and policy review never invent mechanical freshness.
//!
//! Dispatch and briefing supply bounded claim/application text, not audit
//! histories or feedback counters. List/detail projections expose the
//! current policy and withholding reasons on demand.

mod body;
#[cfg(test)]
mod cad2224_evidence_refusal_acceptance;
pub mod cli;
pub mod evidence;
mod issue_matching;
mod lifecycle;
mod matching;
pub mod policy;
mod quorum;
mod rendering;
pub mod supply;
pub mod v2;

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::issue::{board, git, parse, project, time, write, Pm};
use crate::proc;

use body::body_parts;
#[cfg(test)]
use lifecycle::{AfterInitialFindHook, AFTER_INITIAL_FIND_HOOK, TEST_COORDINATION_TIMEOUT};
use matching::{current_verify, iso_epoch};

pub use body::{apply_line, fact_line};
pub use issue_matching::{issue_ctx, match_for_issue};
pub use lifecycle::{
    finalize_native, propose_native, reject_native, submit_review, supersede_native, ReviewRequest,
};
pub use matching::{
    evidence_json, evidence_label, glob_match, last_verified, match_memories, stale_reason,
    Freshness, MatchCtx, Matched, DEFAULT_STALE_DAYS,
};
pub use quorum::{quorum_status, retrieval_status, semantic_digest};
pub use rendering::{
    card_json, detail_json, detail_json_with_evidence, render_lessons,
    LESSON_DISCOVERY_INSTRUCTION, LESSON_MAX_BYTES, LESSON_MAX_ENTRIES, LESSON_USE_INSTRUCTION,
};

pub const TYPES: &[&str] = &["rule", "gotcha", "decision", "recipe"];
pub const STATUSES: &[&str] = &[
    "proposed",
    "accepted",
    "pending-revalidation",
    "invalidated",
    "quarantined",
    "rejected",
    "superseded",
];
pub const CONFIDENCES: &[&str] = &["low", "medium", "high"];

/// The small, daemon-issued identity proof that memory records retain.
///
/// `alias` is useful to a human reading a record, but it is not the
/// identity key.  The persisted registration discriminator stays stable
/// across a resume, while endpoint generation and process start are retained
/// as live provenance; a later registration of the alias cannot inherit its
/// reviews.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct IdentityProof {
    pub alias: String,
    /// Registration discriminator from the daemon's persisted Agent row.
    /// It survives endpoint resumes but changes when an alias is removed
    /// and registered again.
    pub registration: u64,
    pub generation: String,
    pub process_start: u64,
    pub role: String,
    /// Native participant uid for v2; omission preserves legacy digest bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
}

impl IdentityProof {
    pub fn stable_id(&self) -> String {
        format!("{}#{}", self.alias, self.registration)
    }
}

fn valid_identity_proof(proof: &IdentityProof) -> bool {
    !proof.alias.is_empty()
        && proof.registration != 0
        && !proof.generation.is_empty()
        && proof.process_start != 0
        && matches!(proof.role.as_str(), "pm" | "worker")
}

/// An immutable review receipt.  Receipts are retained in the memory file;
/// lifecycle status and timestamps do not enter the semantic revision digest.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReviewReceipt {
    pub reviewer: String,
    pub identity: String,
    pub generation: String,
    pub process_start: u64,
    pub role: String,
    pub operation: String,
    pub cycle: u64,
    pub digest: String,
    pub verdict: String,
    pub evidence: String,
    pub recorded_at: String,
}

/// Durable PM finalization receipt.  A review quorum is only eligible for
/// retrieval after the PM records this receipt; reviewer receipts alone are
/// never an acceptance or revalidation decision.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FinalizationReceipt {
    pub operation: String,
    pub cycle: u64,
    pub digest: String,
    pub finalizer: IdentityProof,
    pub finalized_at: String,
}

/// Identity resolved by the daemon from a Unix socket peer.  It is kept in
/// this module so every write path consumes the same proof shape and no CLI
/// or HTTP request can construct one from claimed fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeIdentity {
    pub proof: IdentityProof,
}

impl NativeIdentity {
    pub fn stable_id(&self) -> String {
        self.proof.stable_id()
    }
}

/// `scope:` — retrieval is the union of `project`, component, path, tag,
/// and provider. A write must set one of those axes. An empty scope
/// matches nothing. A role selector is not an axis.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<String>,
    /// Globs relative to a project repo root (`src/adapter/**`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Project-wide: matches every dispatch in the project.
    #[serde(default, skip_serializing_if = "is_false")]
    pub project: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Memory file frontmatter. `id` is the slug = filename stem.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Front {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub status: String,
    #[serde(default)]
    pub scope: Scope,
    /// Issue id, note path or commit this fact was learned from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub confidence: String,
    pub created: String,
    /// When a PM finalized the latest verify cycle. Only verify writes
    /// it; acceptance is a review, not a re-check. Retrieval reads the
    /// verify finalization receipt itself (`last_verified`), so a legacy
    /// accept-time stamp here does not make a lesson verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_at: Option<String>,
    /// Set when the lesson's evidence is known to have decayed (why, in
    /// one line). Retrieval withholds the lesson while it is set; a PM
    /// verify finalization clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale: Option<String>,
    /// Slug this memory replaces (set on the new file by `supersede`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<String>,
    /// CADENCE_ALIAS of the proposer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Daemon-authenticated proposer proof.  Legacy `author` strings are
    /// intentionally not upgraded into this field when they are loaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_proof: Option<IdentityProof>,
    /// Authenticated contributors included in the semantic revision.  The
    /// current CLI does not add contributors, but retaining the field makes
    /// imported records explicit rather than silently trusted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contributors: Vec<IdentityProof>,
    /// Current review cycle.  A new semantic revision starts a new cycle;
    /// verify/revalidation cycles are distinct from initial acceptance.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub review_cycle: u64,
    /// The review operation currently collecting receipts.  It is
    /// cleared only by an authenticated PM finalization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_operation: Option<String>,
    /// Immutable review history.  Empty on legacy records, which therefore
    /// remain visible but can never satisfy the quorum.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviews: Vec<ReviewReceipt>,
    /// Immutable PM finalization history.  This is separate from the active
    /// cycle so retrieval survives status transitions and a later verify can
    /// start a genuinely new cycle.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub finalizations: Vec<FinalizationReceipt>,
    /// Missing means the existing v1 lifecycle, never an automatic adoption.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<policy::PolicyV2>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// A loaded memory file.
#[derive(Clone, Debug)]
pub struct Memory {
    pub project: String,
    pub front: Front,
    pub body: String,
    pub path: PathBuf,
}

/// Slug grammar: `[a-z0-9][a-z0-9-]{0,47}`, no trailing `-`.
pub fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 48
        && slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !slug.starts_with('-')
        && !slug.ends_with('-')
        && !slug.contains("--")
}

pub fn check_slug(slug: &str) -> Result<String> {
    if valid_slug(slug) {
        Ok(slug.to_string())
    } else {
        Err(Error::rejected(format!(
            "Invalid memory slug '{slug}' — 1-48 lowercase letters, digits or single hyphens"
        )))
    }
}

/// `<pm>/<key>/memory/` — created lazily by `propose`.
pub fn memory_dir(pm: &Pm, key: &str) -> PathBuf {
    pm.dir.join(key).join("memory")
}

/// `---\n<yaml>\n---\n<body>` — same fence grammar as issue files.
pub fn parse_memory(text: &str) -> Result<(Front, String)> {
    let (yaml, body) =
        parse::split_front(text).map_err(|e| Error::rejected(format!("memory {e}")))?;
    let front: Front = serde_yaml::from_str(yaml)
        .map_err(|e| Error::rejected(format!("memory frontmatter is not valid YAML: {e}")))?;
    Ok((front, body.to_string()))
}

/// Body-contract errors — shared by `propose`/`accept --edit` and lint.
/// One fact stays a fact — bounded in lines AND bytes so a stuffed
/// paragraph can't slip past the line cap.
pub const FACT_MAX_BYTES: usize = 512;

fn lint_body(slug: &str, body: &str, err: &mut dyn FnMut(String)) {
    let (fact, why, how) = body_parts(body);
    let fact_lines = fact.iter().filter(|l| !l.trim().is_empty()).count();
    if fact_lines == 0 {
        err(format!("{slug}: missing fact (the lines before **Why:**)"));
    } else if fact_lines > 5 {
        err(format!("{slug}: fact is {fact_lines} lines — the cap is 5"));
    }
    let fact_bytes: usize = fact.iter().map(|l| l.len()).sum();
    if fact_bytes > FACT_MAX_BYTES {
        err(format!(
            "{slug}: fact is {fact_bytes} bytes — the cap is {FACT_MAX_BYTES}"
        ));
    }
    if why.trim().is_empty() {
        err(format!("{slug}: missing '**Why:**' section"));
    }
    if how.trim().is_empty() {
        err(format!("{slug}: missing '**How to apply:**' section"));
    }
}

/// Read one memory file; skips (returns None) anything not a real file.
fn load_file(path: &Path, key: &str) -> Result<Option<Memory>> {
    if !board::is_real_file(path) {
        return Ok(None);
    }
    let text = std::fs::read_to_string(path)?;
    let (front, body) = parse_memory(&text)?;
    Ok(Some(Memory {
        project: key.to_string(),
        front,
        body,
        path: path.to_path_buf(),
    }))
}

/// Every memory in one project, sorted by slug. Strict: the first
/// load error fails the whole call — see `load_project_report` for
/// the keep-going variant.
pub fn load_project(pm_dir: &Path, key: &str) -> Result<Vec<Memory>> {
    let (out, errors) = load_project_report(pm_dir, key);
    match errors.into_iter().next() {
        Some(e) => Err(Error::rejected(format!("memory: {e}"))),
        None => Ok(out),
    }
}

/// Every memory across every project.
pub fn load_all(pm_dir: &Path) -> Result<Vec<Memory>> {
    let mut out = Vec::new();
    for p in project::list(pm_dir)? {
        out.extend(load_project(pm_dir, &p.key)?);
    }
    Ok(out)
}

/// `load_project` that keeps going past a broken file — returns the
/// good memories plus one `<project>/<file>: <error>` string per
/// failure, so callers can surface instead of swallowing them. An
/// absent memory dir is a valid empty store; a directory that cannot
/// be enumerated (permissions, a file in its place, …) is an error.
pub fn load_project_report(pm_dir: &Path, key: &str) -> (Vec<Memory>, Vec<String>) {
    let dir = pm_dir.join(key).join("memory");
    let (mut out, mut errors) = (Vec::new(), Vec::new());
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (out, errors),
        Err(e) => {
            errors.push(format!("{key}/memory: cannot list directory: {e}"));
            return (out, errors);
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                errors.push(format!("{key}/memory: directory entry unreadable: {e}"));
                continue;
            }
        };
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.ends_with(".md") || name.starts_with('.') {
            continue;
        }
        match load_file(&entry.path(), key) {
            // Hand-edited scope globs skip write-time validation —
            // quarantine over-complex patterns here, before matching
            // could ever see them.
            Ok(Some(m)) => match m.front.scope.paths.iter().find(|p| glob_over_budget(p)) {
                Some(pat) => errors.push(format!(
                    "{key}/{name}: path scope '{pat}' is too complex — quarantined at load"
                )),
                None => out.push(m),
            },
            Ok(None) => {}
            Err(e) => errors.push(format!("{key}/{name}: {e}")),
        }
    }
    out.sort_by(|a, b| a.front.id.cmp(&b.front.id));
    (out, errors)
}

/// `load_all` in the same error-collecting shape.
pub fn load_all_report(pm_dir: &Path) -> (Vec<Memory>, Vec<String>) {
    let (mut out, mut errors) = (Vec::new(), Vec::new());
    match project::list(pm_dir) {
        Ok(projects) => {
            for p in projects {
                let (mems, errs) = load_project_report(pm_dir, &p.key);
                out.extend(mems);
                errors.extend(errs);
            }
        }
        Err(e) => errors.push(e.to_string()),
    }
    (out, errors)
}

/// One-line summary of load errors for stderr: `N memory file(s)
/// failed to load; first: <msg>` — None when clean.
pub fn load_errors_line(errors: &[String]) -> Option<String> {
    if errors.is_empty() {
        return None;
    }
    Some(format!(
        "memory: {} file(s) failed to load; first: {}",
        errors.len(),
        errors[0]
    ))
}

/// Resolve `<slug>` to `(project, memory)`. `--project` pins the
/// project; without it every project's memory dir is scanned and an
/// ambiguous or missing slug is an error.
pub fn find(pm: &Pm, flag: Option<&str>, slug: &str) -> Result<(project::Project, Memory)> {
    check_slug(slug)?;
    let projects = project::list(&pm.dir)?;
    let candidates: Vec<&project::Project> = match flag {
        Some(key) => vec![projects
            .iter()
            .find(|p| p.key == key)
            .ok_or_else(|| project::unknown_project(key, &pm.dir))?],
        None => projects.iter().collect(),
    };
    let mut hits = Vec::new();
    for p in candidates {
        if let Some(m) = load_file(&memory_dir(pm, &p.key).join(format!("{slug}.md")), &p.key)? {
            hits.push((p.clone(), m));
        }
    }
    match hits.len() {
        0 => Err(Error::rejected(format!(
            "Unknown memory '{slug}' — `cadence memory ls` lists what exists"
        ))),
        1 => Ok(hits.pop().unwrap()),
        _ => Err(Error::rejected(format!(
            "'{slug}' exists in several projects — pass --project"
        ))),
    }
}

/// One tracker commit for a memory write: subject plus `Memory:` and
/// `Actor:` trailers — deliberately no `Issue:` trailer, memory writes
/// are not issue writes. Returns whether a commit object was actually
/// created — `Pm::commit` no-ops on an empty staged diff (e.g. a
/// verify that re-stamps the same second), which callers report
/// honestly as `committed: false`. Only `mem.path` is staged: a
/// tracker write never sweeps foreign files (CAD-454).
fn commit_mem(
    pm: &Pm,
    lock: &crate::issue::PmLock,
    mem: &Memory,
    subject: &str,
    actor: &str,
) -> Result<bool> {
    let who = write::actor_who(actor, None);
    let before = git(&pm.dir, &["rev-parse", "HEAD"]).unwrap_or_default();
    pm.commit_scoped(
        lock,
        std::slice::from_ref(&mem.path),
        &format!("{subject}\n\nMemory: {}\nActor: {who}\n", mem.front.id),
    )?;
    let after = git(&pm.dir, &["rev-parse", "HEAD"]).unwrap_or_default();
    Ok(before != after)
}

/// `save_mem` + `commit_mem` — a refused commit restores the prior
/// file (or removes a new one), so a failure leaves neither an index
/// entry nor a half-written memory behind (CAD-454).
fn save_and_commit_mem(
    pm: &Pm,
    lock: &crate::issue::PmLock,
    mem: &Memory,
    subject: &str,
    actor: &str,
) -> Result<bool> {
    let prev = std::fs::read(&mem.path).ok();
    save_mem(mem)?;
    match commit_mem(pm, lock, mem, subject, actor) {
        Ok(committed) => Ok(committed),
        Err(e) => {
            match &prev {
                Some(bytes) => {
                    let _ = std::fs::write(&mem.path, bytes);
                }
                None => {
                    let _ = std::fs::remove_file(&mem.path);
                }
            }
            Err(e)
        }
    }
}

fn save_mem(mem: &Memory) -> Result<()> {
    let tmp = mem.path.with_extension("md.tmp");
    std::fs::write(&tmp, render_memory(&mem.front, &mem.body)?)?;
    std::fs::rename(&tmp, &mem.path)?;
    Ok(())
}

/// Render memory files without normalizing their Markdown body. The generic
/// issue renderer intentionally removes one leading newline for issue-file
/// ergonomics, but memory bodies are part of the semantic digest and must
/// round-trip byte-for-byte through a review write.
fn render_memory(front: &impl Serialize, body: &str) -> Result<String> {
    let yaml = serde_yaml::to_string(front)
        .map_err(|e| Error::internal(format!("cannot serialise memory frontmatter: {e}")))?;
    Ok(format!("---\n{yaml}---\n\n{body}"))
}

/// `**` recursion in glob_match is exponential on adversarial
/// patterns (`**a**a**a**`) — the bound a path scope may carry,
/// enforced at write time (`check_front`) and re-applied at load
/// (`load_project_report`) so a hand-edited file never reaches
/// matching with an unbounded pattern.
fn glob_over_budget(pat: &str) -> bool {
    pat.len() > 200 || pat.matches("**").count() > 2
}

fn axis_value(values: &[String]) -> bool {
    values.iter().any(|value| !value.trim().is_empty())
}

/// `project`, or one nonempty component, path, tag, or provider.
fn scope_has_retrieval_axis(scope: &Scope) -> bool {
    scope.project
        || axis_value(&scope.components)
        || axis_value(&scope.paths)
        || axis_value(&scope.tags)
        || axis_value(&scope.providers)
}

/// Refuse a write whose source is blank or whose scope has no retrieval
/// axis. `matching::applies` would otherwise never select it. Name every
/// missing gap in the one refusal.
fn require_retrievable(mem: &Memory) -> Result<()> {
    let source_ok = mem
        .front
        .source
        .as_deref()
        .is_some_and(|source| !source.trim().is_empty());
    let scope_ok = scope_has_retrieval_axis(&mem.front.scope);
    if source_ok && scope_ok {
        return Ok(());
    }
    let mut gaps = Vec::new();
    if !source_ok {
        gaps.push("source is empty");
    }
    if !scope_ok {
        gaps.push(
            "scope has no retrieval axis — set project or at least one component, path, tag, or provider; a role selector is not a scope axis",
        );
    }
    Err(Error::rejected(format!(
        "memory is not retrievable: {}",
        gaps.join("; ")
    )))
}

/// The component and path checks a stored lesson still owns after its
/// retrieval gap has been downgraded to a warning. An unknown component or
/// an over-complex glob is a defect in this file whether or not it is
/// retrievable, so a historical record cannot hide it from a commit.
fn check_declared_scope(mem: &Memory, components: &[String]) -> Result<()> {
    let f = &mem.front;
    for c in &f.scope.components {
        if !components.is_empty() && !components.iter().any(|d| d == c) {
            return Err(Error::rejected(format!(
                "Unknown component '{c}' — {} declares: {}",
                mem.project,
                components.join(", ")
            )));
        }
    }
    for pat in &f.scope.paths {
        if glob_over_budget(pat) {
            return Err(Error::rejected(format!(
                "path scope '{pat}' is too complex — ≤200 chars, ≤2 `**` segments"
            )));
        }
    }
    Ok(())
}

/// Frontmatter + body validation used by every write and by lint.
/// `components` is the project's declared list (empty = anything goes).
fn check_front(mem: &Memory, components: &[String]) -> Result<()> {
    let f = &mem.front;
    if let Some(policy) = &f.policy {
        policy::validate_policy(policy).map_err(Error::rejected)?;
    }
    if f.id != mem.path.file_stem().unwrap_or_default().to_string_lossy() {
        return Err(Error::rejected(format!(
            "memory id '{}' must match its filename",
            f.id
        )));
    }
    check_slug(&f.id)?;
    if !TYPES.contains(&f.kind.as_str()) {
        return Err(Error::rejected(format!(
            "Unknown memory type '{}' — one of {}",
            f.kind,
            TYPES.join(" ")
        )));
    }
    if !STATUSES.contains(&f.status.as_str()) {
        return Err(Error::rejected(format!(
            "Unknown memory status '{}' — one of {}",
            f.status,
            STATUSES.join(" ")
        )));
    }
    if !CONFIDENCES.contains(&f.confidence.as_str()) {
        return Err(Error::rejected(format!(
            "Unknown confidence '{}' — one of {}",
            f.confidence,
            CONFIDENCES.join(" ")
        )));
    }
    // Before component and path checks. A whitespace component is not a
    // declared component, and reporting that first would hide the source
    // and retrieval gaps this refusal exists to name together.
    require_retrievable(mem)?;
    check_declared_scope(mem, components)?;
    let mut errs = Vec::new();
    lint_body(&f.id, &mem.body, &mut |e| errs.push(e));
    if let Some(first) = errs.into_iter().next() {
        return Err(Error::rejected(first));
    }
    Ok(())
}

// ── Matching ─────────────────────────────────────────────────────

// Matching and freshness labelling live in `matching`; issue-scoped
// context and dispatch live in `issue_matching`. The parent reexports
// their public names so `crate::memory::…` callers are unchanged.

/// `git` bounded through `proc::run_bounded` — returns trimmed stdout.
fn git_bounded(dir: &Path, args: &[&str], timeout: Duration) -> Result<String> {
    let out = proc::run_bounded(
        std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args),
        timeout,
    )
    .map_err(|e| Error::rejected(format!("git {} in {}: {e}", args.join(" "), dir.display())))?;
    if !out.status.success() {
        return Err(Error::rejected(format!(
            "git {} failed in {}: {}",
            args.join(" "),
            dir.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Accepted project-wide `rule`s — the briefing's memory section.
/// Explicitly stale ones are withheld with their reason, as at dispatch.
/// Broken files are skipped, not fatal; callers surface the errors.
pub fn project_rules(pm: &Pm, key: &str, role: Option<&str>) -> (Matched, Vec<String>) {
    let (mems, errors) = load_project_report(&pm.dir, key);
    let mut out = Matched {
        lessons: Vec::new(),
        withheld: Vec::new(),
        fresh: Freshness::for_key(&pm.dir, key),
    };
    for m in mems {
        if m.front.status != "accepted"
            || !retrieval_status(&m).0
            || !m.front.scope.project
            || m.front.kind != "rule"
        {
            continue;
        }
        if !v2::role_matches(&m, role.into_iter()) {
            if role.is_none() {
                out.withheld.push((
                    m,
                    "native target role is unavailable for role-scoped guidance".to_owned(),
                ));
            }
            continue;
        }
        match matching::withhold_reason(&m, &out.fresh) {
            Some(reason) => out.withheld.push((m, reason)),
            None => out.lessons.push(m),
        }
    }
    out.lessons.sort_by(|a, b| a.front.id.cmp(&b.front.id));
    out.withheld.sort_by(|a, b| a.0.front.id.cmp(&b.0.front.id));
    (out, errors)
}

// ── Staleness ────────────────────────────────────────────────────

/// Stale accepted memories, read through the same `Freshness` retrieval
/// uses: explicitly marked stale (withheld, with its reason), no verify
/// finalization inside the window (decayed to unverified — the raw
/// `verified_at` field is never trusted), or path globs matching files
/// changed in a project repo since the last verify. The window is the
/// project's (`memory.stale_days`) unless `days` overrides it.
/// Informational — `verify` is the refresh. Broken files are skipped
/// and returned as the second tuple element.
pub fn stale(pm: &Pm, days: Option<u64>) -> (Vec<Value>, Vec<String>) {
    let mut out = Vec::new();
    let (mems, errors) = load_all_report(&pm.dir);
    let projects = project::list(&pm.dir).unwrap_or_default();
    for m in mems {
        if m.front.status != "accepted" {
            continue;
        }
        let mut fresh = Freshness::among(&projects, &m.project);
        if let Some(days) = days {
            fresh.window_days = days;
        }
        let hit = |reason: &str| {
            json!({
                "project": m.project, "slug": m.front.id,
                "type": m.front.kind,
                "verified_at": last_verified(&m),
                "evidence": evidence_json(&m, &fresh),
                "reason": reason,
                "changed": [],
            })
        };
        if let Some(reason) = stale_reason(&m) {
            out.push(hit(&reason));
            continue;
        }
        let Some(verified) = current_verify(&m, &fresh).and_then(iso_epoch) else {
            out.push(hit("not verified within the window"));
            continue;
        };
        if m.front.scope.paths.is_empty() {
            continue;
        }
        // A current verify is inside the window: changes count after it.
        let since = time::iso(verified.max(0));
        let Some(proj) = projects.iter().find(|p| p.key == m.project) else {
            continue;
        };
        for repo in &proj.repos {
            let Some(path) = &repo.path else { continue };
            let dir = project::expand_home(path);
            if !dir.is_dir() {
                continue;
            }
            let mut args: Vec<String> = vec![
                "log".into(),
                format!("--since={since}"),
                "--format=".into(),
                "--name-only".into(),
                "--".into(),
            ];
            args.extend(m.front.scope.paths.iter().cloned());
            let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let Ok(log) = git_bounded(&dir, &arg_refs, Duration::from_secs(10)) else {
                continue;
            };
            let changed: Vec<&str> = log.lines().filter(|l| !l.is_empty()).collect();
            if !changed.is_empty() {
                let mut h = hit("paths changed after verified_at");
                h["repo"] = json!(path);
                h["changed"] = json!(changed.iter().take(10).collect::<Vec<_>>());
                out.push(h);
                break;
            }
        }
    }
    (out, errors)
}

// ── Lint ─────────────────────────────────────────────────────────

/// Validate every memory file in one project's `memory/` dir —
/// invoked from `issue lint` (which owns the PM-wide report) and by
/// `memory lint`. `err`/`warn` feed the caller's accumulators.
pub fn lint_dir(
    dir: &Path,
    proj: &project::Project,
    err: &mut dyn FnMut(String),
    warn: &mut dyn FnMut(String),
) {
    lint_dir_scoped(dir, proj, err, warn, None);
}

/// Like [`lint_dir`], but a missing source or retrieval axis is a commit
/// error only for `retrievable_strict` (repo-relative `memory/*.md` paths).
/// The same gap in any other file is a warning, so one untouched historical
/// lesson cannot refuse a later commit. `None` reports every such gap as an
/// error, which is what full `issue lint` and `memory lint` do.
pub(crate) fn lint_dir_scoped(
    dir: &Path,
    proj: &project::Project,
    err: &mut dyn FnMut(String),
    warn: &mut dyn FnMut(String),
    retrievable_strict: Option<&std::collections::HashSet<String>>,
) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        // An absent dir lints clean — nothing to check.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => {
            err(format!("{}/memory: cannot list directory: {e}", proj.key));
            return;
        }
    };
    let mut slugs = Vec::new();
    let mut mems = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                err(format!(
                    "{}/memory: directory entry unreadable: {e}",
                    proj.key
                ));
                continue;
            }
        };
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.ends_with(".md") || name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
            err(format!(
                "{}/memory/{name}: symlink — the board never follows links",
                proj.key
            ));
            continue;
        }
        let slug = name.trim_end_matches(".md");
        if !valid_slug(slug) {
            err(format!("{}/memory/{name}: bad slug grammar", proj.key));
            continue;
        }
        match load_file(&path, &proj.key) {
            Ok(Some(m)) => {
                if m.front.id != slug {
                    err(format!(
                        "{}/memory/{name}: frontmatter id '{}' does not match filename",
                        proj.key, m.front.id
                    ));
                }
                slugs.push(slug.to_string());
                mems.push(m);
            }
            Ok(None) => {}
            // A file that cannot even be parsed is a warning, not a
            // commit-blocking error: every read path already skips and
            // reports it (load_errors/memory_errors/lessons_error), so
            // erroring here would let one stray file brick every
            // tracker commit — including `issue start` mid-dispatch.
            Err(e) => warn(format!("{}/memory/{name}: {e}", proj.key)),
        }
    }
    for m in &mems {
        for e in check_front(m, &proj.components).err().into_iter() {
            let msg = format!("{}/memory/{}.md: {e}", m.project, m.front.id);
            let rel = format!("{}/memory/{}.md", m.project, m.front.id);
            let historical = e.to_string().contains("memory is not retrievable")
                && retrievable_strict.is_some_and(|strict| !strict.contains(&rel));
            if historical {
                warn(msg);
                // The downgrade covers the retrieval gap alone. The same
                // file's unknown component or unsafe path glob still
                // refuses the commit, exactly as it did before this
                // downgrade existed.
                if let Err(e) = check_declared_scope(m, &proj.components) {
                    err(format!("{}/memory/{}.md: {e}", m.project, m.front.id));
                }
            } else {
                err(msg);
            }
        }
        let mut body_errs = Vec::new();
        lint_body(&m.front.id, &m.body, &mut |e| body_errs.push(e));
        for e in body_errs {
            err(format!("{}/memory/{}.md: {e}", m.project, m.front.id));
        }
        if let Some(target) = &m.front.supersedes {
            if !slugs.contains(target) {
                err(format!(
                    "{}/memory/{}.md: supersedes '{target}' which does not exist",
                    m.project, m.front.id
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests;
