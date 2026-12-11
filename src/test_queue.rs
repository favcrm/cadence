//! CAD-129: a daemon-side test queue. Agents submit a worktree and get a
//! job id back; the daemon runs `cargo test` itself (not an LLM), one
//! FIFO at a time up to the CAD-113 build-slot cap, and reuses a
//! successful result when the cache key matches.
//!
//! The key is a canonical record — git tree (not branch, not commit),
//! filter, toolchain, feature set, Cargo.lock / manifest hashes, the
//! cargo argv, `RUSTFLAGS`, and an allowlisted `CADENCE_*` env. That
//! env and `RUSTFLAGS` are the environment the child actually receives;
//! a hit is a previous run of that same contract. A failed, interrupted
//! or cancelled run is never a hit. `--no-cache` skips the hit and still
//! joins an in-flight run of the same key, so a rerun is never hidden by
//! a stale success and two concurrent submits still share one execution.
//! Review jobs start before dev jobs; within one priority the queue is FIFO.
//!
//! Each run gets its own state dir, temp, target dir and port. The child
//! environment is built from a pass-list, never copied from the daemon
//! process, so the job cannot see the daemon's `CADENCE_STATE_DIR`.

#![cfg_attr(not(test), deny(clippy::wildcard_imports, clippy::unwrap_used))]

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{Error, Result};

#[path = "test_queue/env.rs"]
mod env;

use env::{
    allocate_port, append_ledger, cache_hit, cache_key, cargo_argv, finish_job, git,
    inflight_with_key, job_view, millis, now_secs, pass_env, test_threads, KeyParts,
};
pub use env::{child_env, IsoSpec};

/// How many jobs may run at once, and the `CARGO_BUILD_JOBS` each one
/// receives. Taken from the CAD-113 slot config at daemon start.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Limits {
    pub build_slots: usize,
    pub jobs_per_lane: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            build_slots: 3,
            jobs_per_lane: 2,
        }
    }
}

impl Limits {
    pub fn from_slot_config(config: &crate::slots::SlotConfig) -> Self {
        Self {
            build_slots: config.build_slots.max(1),
            jobs_per_lane: config.jobs_per_lane.max(1),
        }
    }
}

/// What the daemon executes. `Shell` exists so tests can hold a job
/// open without invoking cargo; a production daemon uses it only when
/// the CAD-482 seam is armed and `<state>/test-queue/runner.sh` is
/// present.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Runner {
    Cargo,
    Shell(String),
}

impl Runner {
    fn label(&self) -> &'static str {
        match self {
            Runner::Cargo => "cargo",
            Runner::Shell(_) => "shell",
        }
    }
}

/// A submit from the CLI. `env` is filtered through [`allowlisted_env`]
/// again inside the daemon — a caller cannot put `CADENCE_ALIAS` or
/// `CADENCE_STATE_DIR` into the key.
#[derive(Clone, Debug)]
pub struct Submit {
    pub worktree: PathBuf,
    pub filter: String,
    pub full: bool,
    pub no_cache: bool,
    pub env: BTreeMap<String, String>,
    pub rustflags: String,
    pub features: String,
    /// `dev` or `review`. Review starts first; FIFO within a priority.
    pub priority: String,
    pub by: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Job {
    pub(super) id: String,
    pub(super) seq: u64,
    pub(super) state: String,
    pub(super) key: String,
    pub(super) worktree: String,
    pub(super) filter: String,
    pub(super) full: bool,
    pub(super) tree: String,
    pub(super) commit: String,
    pub(super) repo: String,
    pub(super) by: String,
    pub(super) no_cache: bool,
    #[serde(default)]
    pub(super) features: String,
    #[serde(default = "default_priority")]
    pub(super) priority: String,
    /// Allowlisted env the cache key hashed and the child received.
    #[serde(default)]
    pub(super) env: BTreeMap<String, String>,
    #[serde(default)]
    pub(super) rustflags: String,
    pub(super) runner: String,
    pub(super) argv: Vec<String>,
    pub(super) created_at: f64,
    #[serde(default)]
    pub(super) started_at: Option<f64>,
    #[serde(default)]
    pub(super) finished_at: Option<f64>,
    #[serde(default)]
    pub(super) exit_code: Option<i32>,
    #[serde(default)]
    pub(super) outcome: Option<String>,
    #[serde(default)]
    pub(super) pid: Option<u32>,
    #[serde(default)]
    pub(super) port: Option<u16>,
    pub(super) cargo_build_jobs: usize,
    pub(super) isolation_dir: String,
    pub(super) log_path: String,
    #[serde(default)]
    pub(super) queued_ms: Option<u64>,
    #[serde(default)]
    pub(super) execute_ms: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Meta {
    next_seq: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct CacheEntry {
    pub(super) job_id: String,
    pub(super) finished_at: f64,
}

/// Env keys that change what a test run means. Identity and transport
/// (`CADENCE_ALIAS`, `CADENCE_STATE_DIR`, seam vars) are excluded so two
/// agents submitting the same tree share a hit.
const ENV_ALLOW: &[&str] = &[
    "CADENCE_SUITE_LOCK",
    "CADENCE_TEST_THREADS",
    "CADENCE_PM_DIR",
    "CADENCE_HOME",
    "CADENCE_REVIEW_CONFIG",
];

/// Process env copied into a job for the toolchain only. Everything
/// else — including any `CADENCE_*` — is dropped.
pub(super) const PASS_KEYS: &[&str] = &["PATH", "RUSTUP_HOME", "CARGO_HOME", "RUSTC_WRAPPER"];

pub(super) const PORT_BASE: u16 = 3110;
pub(super) const PORT_SPAN: u16 = 80;

fn default_priority() -> String {
    "dev".to_string()
}

/// Job ids the daemon mints: `tq-` plus 8 lowercase hex digits. Anything
/// else — an absolute path, `..`, a separator — is refused before it is
/// joined onto the state dir.
pub fn require_job_id(id: &str) -> Result<()> {
    let valid = id.len() == 11
        && id.starts_with("tq-")
        && id.as_bytes()[3..]
            .iter()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase());
    if valid {
        return Ok(());
    }
    let shown: String = id.chars().take(80).collect();
    Err(Error::rejected(format!(
        "test job id must look like tq- followed by 8 lowercase hex digits — refusing '{shown}'"
    )))
}

fn normalize_priority(priority: &str) -> Result<String> {
    match priority {
        "" | "dev" => Ok("dev".to_string()),
        "review" => Ok("review".to_string()),
        other => Err(Error::rejected(format!(
            "priority must be dev or review — got '{other}'"
        ))),
    }
}

fn valid_features(features: &str) -> bool {
    features
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ',' | '_' | '-' | '+'))
}

pub fn allowlisted_env<I, K, V>(vars: I) -> BTreeMap<String, String>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    let mut out = BTreeMap::new();
    for (k, v) in vars {
        let k = k.as_ref();
        if ENV_ALLOW.contains(&k) {
            out.insert(k.to_string(), v.as_ref().to_string());
        }
    }
    out
}

/// The runner a daemon tick should use. Production is always cargo.
pub fn runner_for(state_dir: &Path) -> Runner {
    if crate::test_seam::armed(state_dir) {
        let path = state_dir.join("test-queue/runner.sh");
        if let Ok(script) = fs::read_to_string(&path) {
            if !script.is_empty() {
                return Runner::Shell(script);
            }
        }
    }
    Runner::Cargo
}

pub fn publish_limits(state_dir: &Path, limits: &Limits) -> Result<()> {
    let _lock = lock(state_dir)?;
    write_json(&limits_path(state_dir), &serde_json::to_value(limits)?)?;
    Ok(())
}

pub fn submit(state_dir: &Path, req: &Submit) -> Result<Value> {
    let limits = load_limits(state_dir);
    submit_with(state_dir, req, &limits, &runner_for(state_dir))
}

pub fn submit_with(
    state_dir: &Path,
    req: &Submit,
    limits: &Limits,
    runner: &Runner,
) -> Result<Value> {
    let _lock = lock(state_dir)?;
    let worktree = fs::canonicalize(&req.worktree).map_err(|_| {
        Error::rejected(format!(
            "worktree {} is not a directory",
            req.worktree.display()
        ))
    })?;
    let state_canon = fs::canonicalize(state_dir).unwrap_or_else(|_| state_dir.to_path_buf());
    if worktree.starts_with(&state_canon) {
        return Err(Error::rejected(
            "worktree must not sit inside the daemon state dir — a test job \
             cannot read or write the daemon's own state",
        ));
    }
    let tree = git(&worktree, &["rev-parse", "HEAD^{tree}"])?;
    let commit = git(&worktree, &["rev-parse", "HEAD"])?;
    let repo = match crate::origin::read(&worktree) {
        crate::origin::OriginUrl::Complete(url) => url,
        crate::origin::OriginUrl::Blank => String::new(),
        crate::origin::OriginUrl::OverLimit | crate::origin::OriginUrl::Missing => {
            format!("path:{}", worktree.display())
        }
    };
    if !valid_features(&req.features) {
        return Err(Error::rejected(
            "features must be a comma-separated cargo feature list",
        ));
    }
    let priority = normalize_priority(&req.priority)?;
    let env = allowlisted_env(req.env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let threads = test_threads(&env)?;
    let argv = cargo_argv(&req.filter, req.full, &req.features, &threads);
    let record = KeyParts {
        repo: &repo,
        tree: &tree,
        filter: &req.filter,
        full: req.full,
        features: &req.features,
        env: &env,
        rustflags: &req.rustflags,
        jobs: limits.jobs_per_lane,
        worktree: &worktree,
        argv: &argv,
        runner: runner.label(),
    }
    .record()?;
    let key = cache_key(&record);
    let now = now_secs();
    if !req.no_cache {
        if let Some(hit) = cache_hit(state_dir, &key, now)? {
            return Ok(hit);
        }
    }
    if let Some(existing) = inflight_with_key(state_dir, &key)? {
        let mut view = job_view(&existing, now);
        view["joined"] = json!(true);
        view["cache"] = json!("miss");
        return Ok(view);
    }
    let seq = next_seq(state_dir)?;
    let id = format!("tq-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let isolation = state_dir.join("test-queue/run").join(&id);
    let log_path = isolation.join("log");
    let job = Job {
        id: id.clone(),
        seq,
        state: "queued".into(),
        key,
        worktree: worktree.display().to_string(),
        filter: req.filter.clone(),
        full: req.full,
        tree,
        commit,
        repo,
        by: req.by.clone(),
        no_cache: req.no_cache,
        features: req.features.clone(),
        priority,
        env: env.clone(),
        rustflags: req.rustflags.clone(),
        runner: runner.label().into(),
        argv,
        created_at: now,
        started_at: None,
        finished_at: None,
        exit_code: None,
        outcome: None,
        pid: None,
        port: None,
        cargo_build_jobs: limits.jobs_per_lane,
        isolation_dir: isolation.display().to_string(),
        log_path: log_path.display().to_string(),
        queued_ms: None,
        execute_ms: None,
    };
    write_job(state_dir, &job)?;
    let mut view = job_view(&job, now);
    view["joined"] = json!(false);
    view["cache"] = json!("miss");
    Ok(view)
}

pub fn status(state_dir: &Path, id: &str) -> Result<Value> {
    require_job_id(id)?;
    let _lock = lock(state_dir)?;
    let job = read_job(&job_path(state_dir, id))?;
    Ok(job_view(&job, now_secs()))
}

pub fn log(state_dir: &Path, id: &str) -> Result<Value> {
    require_job_id(id)?;
    let _lock = lock(state_dir)?;
    let job = read_job(&job_path(state_dir, id))?;
    // The log path is derived from the checked id, never from the job
    // record. A forged `log_path` field cannot redirect the read.
    let log_path = state_dir.join("test-queue/run").join(id).join("log");
    let bytes = fs::read(&log_path).unwrap_or_default();
    const CAP: usize = 256 * 1024;
    let truncated = bytes.len() > CAP;
    let slice = if truncated {
        &bytes[bytes.len() - CAP..]
    } else {
        &bytes[..]
    };
    Ok(json!({
        "id": job.id,
        "state": job.state,
        "truncated": truncated,
        "log": String::from_utf8_lossy(slice),
    }))
}

pub fn queue_view(state_dir: &Path) -> Result<Value> {
    let _lock = lock(state_dir)?;
    let limits = load_limits_locked(state_dir);
    let jobs = list_jobs(state_dir)?;
    let mut running: Vec<&Job> = jobs.iter().filter(|j| j.state == "running").collect();
    running.sort_by_key(|j| j.seq);
    let queued = jobs.iter().filter(|j| j.state == "queued").count();
    Ok(json!({
        "capacity": limits.build_slots,
        "jobs_per_lane": limits.jobs_per_lane,
        "running": running.iter().map(|j| json!({"id": j.id, "full": j.full})).collect::<Vec<_>>(),
        "queued": queued,
        "holder": running.first().map(|j| j.id.as_str()),
    }))
}

/// Owns the live children. One daemon thread ticks it; tests tick it
/// directly. Dropping a child without waiting would leak a zombie the
/// subreaper will not collect (the child is owned), so [`Worker::shutdown`]
/// kills and waits.
pub struct Worker {
    state_dir: PathBuf,
    limits: Limits,
    runner: Runner,
    children: BTreeMap<String, Child>,
}

impl Worker {
    pub fn new(state_dir: &Path, limits: Limits, runner: Runner) -> Result<Self> {
        publish_limits(state_dir, &limits)?;
        Ok(Self {
            state_dir: state_dir.to_path_buf(),
            limits,
            runner,
            children: BTreeMap::new(),
        })
    }

    pub fn tick(&mut self) -> Result<()> {
        self.reap()?;
        self.launch()?;
        Ok(())
    }

    pub fn shutdown(&mut self) {
        let ids: Vec<String> = self.children.keys().cloned().collect();
        for id in ids {
            if let Some(mut child) = self.children.remove(&id) {
                let _ = child.kill();
                let _ = child.wait();
            }
            if let Ok(guard) = lock(&self.state_dir) {
                if let Ok(mut job) = read_job(&job_path(&self.state_dir, &id)) {
                    if job.state == "running" {
                        finish_job(&self.state_dir, &mut job, None, "interrupted");
                        let _ = write_job(&self.state_dir, &job);
                    }
                }
                drop(guard);
            }
        }
    }

    fn reap(&mut self) -> Result<()> {
        let _lock = lock(&self.state_dir)?;
        let mut done = Vec::new();
        for (id, child) in &mut self.children {
            match child.try_wait() {
                Ok(Some(status)) => done.push((id.clone(), status.code())),
                Ok(None) => {}
                Err(_) => done.push((id.clone(), None)),
            }
        }
        for (id, code) in &done {
            self.children.remove(id);
            if let Ok(mut job) = read_job(&job_path(&self.state_dir, id)) {
                if job.state == "running" {
                    let outcome = match code {
                        Some(0) => "passed",
                        Some(_) => "failed",
                        None => "interrupted",
                    };
                    finish_job(&self.state_dir, &mut job, *code, outcome);
                    write_job(&self.state_dir, &job)?;
                }
            }
        }
        // A restart has no Child handle. A pid that is gone did not
        // finish in this process, so the result is inconclusive.
        for job in list_jobs(&self.state_dir)? {
            if job.state != "running" || self.children.contains_key(&job.id) {
                continue;
            }
            let alive = job
                .pid
                .is_some_and(|pid| Path::new(&format!("/proc/{pid}")).exists());
            if !alive {
                let mut job = job;
                finish_job(&self.state_dir, &mut job, None, "interrupted");
                write_job(&self.state_dir, &job)?;
            }
        }
        Ok(())
    }

    fn launch(&mut self) -> Result<()> {
        let _lock = lock(&self.state_dir)?;
        let mut jobs = list_jobs(&self.state_dir)?;
        jobs.sort_by_key(|j| j.seq);
        let running: Vec<Job> = jobs
            .iter()
            .filter(|j| j.state == "running")
            .cloned()
            .collect();
        let queued: Vec<Job> = jobs
            .iter()
            .filter(|j| j.state == "queued")
            .cloned()
            .collect();
        let starting = select_next(&running, &queued, self.limits.build_slots);
        let pass = pass_env();
        let mut used_ports: Vec<u16> = running.iter().filter_map(|j| j.port).collect();
        for mut job in starting {
            let isolation = PathBuf::from(&job.isolation_dir);
            for sub in ["state", "tmp", "home", "target"] {
                fs::create_dir_all(isolation.join(sub))?;
            }
            let port = allocate_port(&used_ports)?;
            used_ports.push(port);
            let env = child_env(&IsoSpec {
                daemon_state: &self.state_dir,
                isolation: &isolation,
                jobs: job.cargo_build_jobs,
                port,
                pass: &pass,
                bound: &job.env,
                rustflags: &job.rustflags,
            })?;
            let log_file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&job.log_path)?;
            let log_err = log_file.try_clone()?;
            let mut cmd = match &self.runner {
                Runner::Cargo => {
                    let mut c = Command::new("cargo");
                    c.args(&job.argv);
                    c
                }
                Runner::Shell(script) => {
                    let mut c = Command::new("sh");
                    c.arg("-c").arg(script);
                    c
                }
            };
            cmd.current_dir(&job.worktree)
                .env_clear()
                .envs(&env)
                .stdin(Stdio::null())
                .stdout(Stdio::from(log_file))
                .stderr(Stdio::from(log_err));
            let now = now_secs();
            match crate::reaper::spawn(&mut cmd) {
                Ok(child) => {
                    job.pid = Some(child.id());
                    job.port = Some(port);
                    job.state = "running".into();
                    job.started_at = Some(now);
                    job.queued_ms = Some(millis(now - job.created_at));
                    write_job(&self.state_dir, &job)?;
                    self.children.insert(job.id.clone(), child);
                }
                Err(e) => {
                    job.state = "failed".into();
                    job.outcome = Some("failed".into());
                    job.started_at = Some(now);
                    job.finished_at = Some(now);
                    job.exit_code = Some(127);
                    job.queued_ms = Some(millis(now - job.created_at));
                    job.execute_ms = Some(0);
                    write_job(&self.state_dir, &job)?;
                    let _ = fs::write(&job.log_path, format!("failed to spawn test runner: {e}\n"));
                    append_ledger(&self.state_dir, &job)?;
                }
            }
        }
        Ok(())
    }
}

/// Review jobs outrank dev jobs. Within one priority the order is FIFO
/// (submit sequence). A `--full` run holds the queue alone. A job that
/// cannot start yet is not skipped in favour of one behind it.
fn select_next(running: &[Job], queued: &[Job], capacity: usize) -> Vec<Job> {
    let mut ordered: Vec<Job> = queued.to_vec();
    ordered.sort_by(|a, b| {
        priority_rank(&a.priority)
            .cmp(&priority_rank(&b.priority))
            .then(a.seq.cmp(&b.seq))
    });
    let mut start = Vec::new();
    if running.iter().any(|j| j.full) {
        return start;
    }
    for job in &ordered {
        if job.full {
            if running.is_empty() && start.is_empty() {
                start.push(job.clone());
            }
            break;
        }
        if running.len() + start.len() >= capacity.max(1) {
            break;
        }
        start.push(job.clone());
    }
    start
}

fn priority_rank(priority: &str) -> u8 {
    if priority == "review" {
        0
    } else {
        1
    }
}

struct QueueLock {
    file: File,
}

impl Drop for QueueLock {
    fn drop(&mut self) {
        unsafe {
            libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

fn lock(state_dir: &Path) -> Result<QueueLock> {
    let dir = state_dir.join("test-queue");
    fs::create_dir_all(&dir)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("lock"))?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(QueueLock { file })
}

fn limits_path(state_dir: &Path) -> PathBuf {
    state_dir.join("test-queue/limits.json")
}

fn load_limits(state_dir: &Path) -> Limits {
    let _lock = lock(state_dir);
    load_limits_locked(state_dir)
}

fn load_limits_locked(state_dir: &Path) -> Limits {
    fs::read(limits_path(state_dir))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn next_seq(state_dir: &Path) -> Result<u64> {
    let path = state_dir.join("test-queue/meta.json");
    let mut meta: Meta = fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Meta { next_seq: 1 });
    let seq = meta.next_seq;
    meta.next_seq = meta.next_seq.saturating_add(1);
    write_json(&path, &serde_json::to_value(&meta)?)?;
    Ok(seq)
}

pub(super) fn job_path(state_dir: &Path, id: &str) -> PathBuf {
    state_dir.join("test-queue/jobs").join(format!("{id}.json"))
}

pub(super) fn cache_path(state_dir: &Path, key: &str) -> PathBuf {
    state_dir
        .join("test-queue/cache")
        .join(format!("{key}.json"))
}

fn write_job(state_dir: &Path, job: &Job) -> Result<()> {
    write_json(&job_path(state_dir, &job.id), &serde_json::to_value(job)?)
}

pub(super) fn read_job(path: &Path) -> Result<Job> {
    if !path.exists() {
        let id = path.file_stem().and_then(|s| s.to_str()).unwrap_or("?");
        return Err(Error::rejected(format!("unknown test job {id}")));
    }
    serde_json::from_slice(&fs::read(path)?)
        .map_err(|e| Error::internal(format!("test job {}: {e}", path.display())))
}

pub(super) fn list_jobs(state_dir: &Path) -> Result<Vec<Job>> {
    let dir = state_dir.join("test-queue/jobs");
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut jobs = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        jobs.push(read_job(&path)?);
    }
    Ok(jobs)
}

pub(super) fn write_json(path: &Path, value: &Value) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let mut file = File::create(&tmp)?;
    file.write_all(serde_json::to_string_pretty(value)?.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
#[path = "test_queue/tests.rs"]
mod tests;
