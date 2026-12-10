//! Durable local report relay and the small, non-model intake poller.
//!
//! The relay deliberately lives beside the tracker rather than inside a
//! provider adapter.  A report is first represented by a local intake issue;
//! the relay then publishes a bounded, redacted summary to an explicitly
//! configured GitHub repository.  The local state file is the source of
//! truth for publication attempts, cursors, deduplication and claims.
//!
//! CAD-136 supplies the `intake` issue/tag shape when its PR is merged.  This
//! module only consumes the stable issue-folder contract (`intake` tag and
//! title/body), so it can be compiled and tested independently of that PR.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::doctor::host::redact_argv;
use crate::error::{Error, Result};
use crate::issue::{board, model, time};
use crate::proc::run_bounded;

mod sync;

use sync::sync_project;
#[cfg(test)]
use sync::{
    actionable_comment, dispatch_pending, ingest_comments, publish_local_reports, quota_decision,
};

pub const CONFIG_FILE: &str = "intake-relay.yaml";
pub const STATE_FILE: &str = "intake-relay-state.json";
pub const DEFAULT_POLL_SECONDS: u64 = 300;
pub const RELAY_LABEL: &str = "cadence-report";
const STATE_SCHEMA: u32 = 1;
const CONFIG_SCHEMA: u32 = 1;
pub(super) const MAX_SUMMARY_CHARS: usize = 4_000;
const MAX_TITLE_CHARS: usize = 180;
const GH_TIMEOUT: Duration = Duration::from_secs(20);
pub(super) const CLAIM_SECONDS: i64 = 300;
/// GitHub `per_page` maximum. A full page means another page may exist.
const PAGE_SIZE: usize = 100;
/// Stop listing rather than silently treating a longer result as complete.
const MAX_LIST_PAGES: u32 = 10;
/// Newest event ids survive eviction. Older ids are dropped first.
const SEEN_EVENT_CAP: usize = 2_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RelayProjectConfig {
    #[serde(default)]
    pub enabled: bool,
    pub repo: String,
    #[serde(default = "default_poll_seconds")]
    pub poll_seconds: u64,
    /// Dispatch is a second, explicit gate after relay enablement.  A
    /// publish-only deployment never wakes a provider agent.
    #[serde(default)]
    pub dispatch: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pm_alias: Option<String>,
    /// GitHub login/name used to suppress the relay's own echoed comments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
}

fn default_poll_seconds() -> u64 {
    DEFAULT_POLL_SECONDS
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RelayConfig {
    #[serde(default = "default_schema")]
    pub schema: u32,
    #[serde(default)]
    pub projects: BTreeMap<String, RelayProjectConfig>,
}

fn default_schema() -> u32 {
    CONFIG_SCHEMA
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            schema: CONFIG_SCHEMA,
            projects: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RelayState {
    #[serde(default = "default_schema")]
    pub schema: u32,
    #[serde(default)]
    pub projects: BTreeMap<String, RelayProjectState>,
}

impl Default for RelayState {
    fn default() -> Self {
        Self {
            schema: STATE_SCHEMA,
            projects: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RelayProjectState {
    /// Highest GitHub `updated_at` observed.  It is an overlap watermark:
    /// event IDs below remain deduplicated when GitHub reorders rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// The last poll attempt that completed its local state update.  This is
    /// a heartbeat for the relay process, not a claim that GitHub or PM
    /// delivery succeeded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_check_at: Option<String>,
    /// Only set after the GitHub read/publish/comment pass completed without
    /// a transport error.  A stale value remains visible when auth/network
    /// failures prevent a fresh confirmation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_success_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default)]
    pub reports: BTreeMap<String, ReportReceipt>,
    #[serde(default)]
    pub actions: BTreeMap<String, PendingAction>,
    /// Oldest first. A string entry is a pre-stamp id (array order is its
    /// age); a new event stores `{id, at}` so eviction drops the oldest
    /// rather than the lexicographically first id.
    #[serde(default, deserialize_with = "deserialize_seen_events")]
    pub seen_events: Vec<SeenEvent>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SeenEvent {
    pub id: String,
    #[serde(default)]
    pub at: i64,
}

fn deserialize_seen_events<'de, D>(deserializer: D) -> std::result::Result<Vec<SeenEvent>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let values = Vec::<Value>::deserialize(deserializer)?;
    let mut out = Vec::with_capacity(values.len());
    for (index, value) in values.into_iter().enumerate() {
        if let Some(id) = value.as_str() {
            out.push(SeenEvent {
                id: id.to_string(),
                at: i64::try_from(index).unwrap_or(i64::MAX),
            });
            continue;
        }
        let event: SeenEvent = serde_json::from_value(value).map_err(serde::de::Error::custom)?;
        out.push(event);
    }
    Ok(out)
}

impl RelayProjectState {
    pub(super) fn has_seen(&self, id: &str) -> bool {
        self.seen_events.iter().any(|event| event.id == id)
    }

    /// Record `id` once. When the cap is exceeded, drop the oldest stamp
    /// (then the smallest id), never the newest event.
    pub(super) fn remember(&mut self, id: String) {
        if self.has_seen(&id) {
            return;
        }
        self.seen_events.push(SeenEvent { id, at: now() });
        if self.seen_events.len() <= SEEN_EVENT_CAP {
            return;
        }
        self.seen_events
            .sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
        let overflow = self.seen_events.len() - SEEN_EVENT_CAP;
        self.seen_events.drain(0..overflow);
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReportReceipt {
    pub report_id: String,
    pub state: String,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_rev: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_retry_at: Option<i64>,
    pub updated_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PendingAction {
    pub event_id: String,
    pub report_id: String,
    pub issue_number: u64,
    pub summary: String,
    pub state: String,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim_owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim_until: Option<i64>,
    pub updated_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct GithubLabel {
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct GithubUser {
    #[serde(default)]
    pub login: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct GithubIssue {
    pub number: u64,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub labels: Vec<GithubLabel>,
    #[serde(default)]
    pub pull_request: Option<Value>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct GithubComment {
    pub id: u64,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub user: Option<GithubUser>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// The production transport is a bounded `gh api` call.  Tests use this
/// trait to prove retry and deduplication without reaching GitHub.
pub trait GithubApi {
    fn list_issues(
        &mut self,
        repo: &str,
        page: u32,
        since: Option<&str>,
    ) -> std::result::Result<Vec<GithubIssue>, String>;
    fn list_comments(
        &mut self,
        repo: &str,
        issue: u64,
        page: u32,
    ) -> std::result::Result<Vec<GithubComment>, String>;
    fn create_issue(
        &mut self,
        repo: &str,
        title: &str,
        body: &str,
    ) -> std::result::Result<GithubIssue, String>;
}

#[derive(Default)]
pub struct GhApi;

fn gh_json(args: &[String]) -> std::result::Result<Value, String> {
    let mut cmd = Command::new("gh");
    cmd.args(args);
    let out = run_bounded(&mut cmd, GH_TIMEOUT).map_err(|e| format!("GitHub request: {e}"))?;
    if !out.status.success() {
        let err = safe_text(&String::from_utf8_lossy(&out.stderr), 600);
        return Err(if err.is_empty() {
            "GitHub request failed".to_string()
        } else {
            err
        });
    }
    serde_json::from_slice(&out.stdout).map_err(|_| "GitHub returned invalid JSON".to_string())
}

fn gh_resource(repo: &str, suffix: &str) -> String {
    format!("repos/{repo}/{suffix}")
}

fn issues_query(repo: &str, page: u32, since: Option<&str>) -> String {
    let mut path = format!(
        "{}?state=all&per_page={PAGE_SIZE}&page={page}",
        gh_resource(repo, "issues")
    );
    // Cursor values are GitHub `updated_at` timestamps. Anything else is
    // ignored so a corrupt cursor cannot change the request target.
    if let Some(since) = since.filter(|value| {
        !value.is_empty()
            && value.len() <= 40
            && value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | ':' | '.' | '+'))
    }) {
        path.push_str("&since=");
        path.push_str(since);
    }
    path
}

impl GithubApi for GhApi {
    fn list_issues(
        &mut self,
        repo: &str,
        page: u32,
        since: Option<&str>,
    ) -> std::result::Result<Vec<GithubIssue>, String> {
        let path = issues_query(repo, page, since);
        let value = gh_json(&["api".into(), path])?;
        serde_json::from_value(value)
            .map_err(|_| "GitHub issues response had an unexpected shape".to_string())
    }

    fn list_comments(
        &mut self,
        repo: &str,
        issue: u64,
        page: u32,
    ) -> std::result::Result<Vec<GithubComment>, String> {
        let path = format!(
            "{}?per_page={PAGE_SIZE}&page={page}",
            gh_resource(repo, &format!("issues/{issue}/comments"))
        );
        let value = gh_json(&["api".into(), path])?;
        serde_json::from_value(value)
            .map_err(|_| "GitHub comments response had an unexpected shape".to_string())
    }

    fn create_issue(
        &mut self,
        repo: &str,
        title: &str,
        body: &str,
    ) -> std::result::Result<GithubIssue, String> {
        let args = vec![
            "api".to_string(),
            "--method".to_string(),
            "POST".to_string(),
            gh_resource(repo, "issues"),
            "-f".to_string(),
            format!("title={title}"),
            "-f".to_string(),
            format!("body={body}"),
            "-f".to_string(),
            format!("labels[]={RELAY_LABEL}"),
        ];
        let value = gh_json(&args)?;
        serde_json::from_value(value)
            .map_err(|_| "GitHub create response had an unexpected shape".to_string())
    }
}

/// Exclusive `flock` held for the life of this value. The kernel drops it
/// when the process dies, so a crashed sync cannot leave a stale file that
/// blocks the next poll. The file itself may remain; ownership is the lock.
#[derive(Debug)]
pub struct RelayLock {
    _file: crate::issue::pmlock::Unlock,
}

pub fn acquire_lock(state_dir: &Path) -> Result<RelayLock> {
    fs::create_dir_all(state_dir)?;
    let path = state_dir.join("intake-relay.lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)?;
    if crate::fd_fs::flock_exclusive_nonblocking(&file).is_err() {
        return Err(Error::rejected(
            "intake relay is already running; wait for the existing sync or inspect its state",
        ));
    }
    Ok(RelayLock {
        _file: crate::issue::pmlock::Unlock(file),
    })
}

fn atomic_write(path: &Path, text: &str) -> Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text)?;
    fs::rename(tmp, path)?;
    Ok(())
}

pub fn load_config(state_dir: &Path) -> Result<RelayConfig> {
    let path = state_dir.join(CONFIG_FILE);
    if !path.is_file() {
        return Ok(RelayConfig::default());
    }
    let text = fs::read_to_string(&path)?;
    let config: RelayConfig = serde_yaml::from_str(&text)
        .map_err(|e| Error::rejected(format!("{} is invalid: {e}", path.display())))?;
    if config.schema != CONFIG_SCHEMA {
        return Err(Error::rejected(format!(
            "unsupported relay config schema {} (expected {})",
            config.schema, CONFIG_SCHEMA
        )));
    }
    for (project, item) in &config.projects {
        validate_project_key(project)?;
        validate_repo(&item.repo)?;
        if item.poll_seconds == 0 {
            return Err(Error::rejected(format!(
                "relay poll_seconds for {project} must be positive"
            )));
        }
    }
    Ok(config)
}

pub fn save_config(state_dir: &Path, config: &RelayConfig) -> Result<()> {
    fs::create_dir_all(state_dir)?;
    let text =
        serde_yaml::to_string(config).map_err(|e| Error::internal(format!("relay config: {e}")))?;
    atomic_write(&state_dir.join(CONFIG_FILE), &text)
}

pub fn load_state(state_dir: &Path) -> Result<RelayState> {
    let path = state_dir.join(STATE_FILE);
    if !path.is_file() {
        return Ok(RelayState {
            schema: STATE_SCHEMA,
            ..RelayState::default()
        });
    }
    let text = fs::read_to_string(&path)?;
    let state: RelayState = serde_json::from_str(&text)
        .map_err(|e| Error::rejected(format!("{} is invalid: {e}", path.display())))?;
    if state.schema != STATE_SCHEMA {
        return Err(Error::rejected(format!(
            "unsupported relay state schema {} (expected {})",
            state.schema, STATE_SCHEMA
        )));
    }
    Ok(state)
}

pub fn save_state(state_dir: &Path, state: &RelayState) -> Result<()> {
    fs::create_dir_all(state_dir)?;
    let text = serde_json::to_string_pretty(state)?;
    atomic_write(&state_dir.join(STATE_FILE), &text)
}

pub(super) fn now() -> i64 {
    time::now_epoch()
}

pub(super) fn iso_now() -> String {
    time::iso(now())
}

pub(super) fn validate_project_key(key: &str) -> Result<()> {
    Ok(model::check_key(key).map(|_| ())?)
}

pub fn validate_repo(repo: &str) -> Result<()> {
    let Some((owner, name)) = repo.split_once('/') else {
        return Err(Error::rejected(
            "relay repo must be owner/name; credentials and URLs are not accepted",
        ));
    };
    let valid = |part: &str| {
        !part.is_empty()
            && part.len() <= 100
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    };
    if !valid(owner) || !valid(name) || name.contains("..") {
        return Err(Error::rejected(
            "relay repo must be owner/name; credentials and URLs are not accepted",
        ));
    }
    Ok(())
}

pub(super) fn cap_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push_str("… [truncated]");
    out
}

/// Redact credential-shaped tokens and obvious key/value secret lines before
/// anything can cross the GitHub boundary.  The local report remains intact.
pub fn safe_text(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut pem = false;
    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        let trim = line.trim_start();
        if trim.starts_with("-----BEGIN ") {
            pem = true;
        }
        if pem {
            out.push_str("[REDACTED]\n");
            if trim.starts_with("-----END ") {
                pem = false;
            }
            continue;
        }
        let lower = line.to_ascii_lowercase();
        let sensitive = [
            "password",
            "passwd",
            "token",
            "api_key",
            "apikey",
            "secret",
            "authorization",
            "private_key",
            "access_key",
        ]
        .iter()
        .any(|word| lower.contains(word));
        if sensitive {
            let mut cut = None;
            for needle in [":", "=", " is "] {
                if let Some(i) = lower.find(needle) {
                    cut = Some(i + needle.len());
                    break;
                }
            }
            if let Some(i) = cut {
                out.push_str(&line[..i]);
                out.push_str("[REDACTED]\n");
                continue;
            }
        }
        let tokens: Vec<String> = line.split_whitespace().map(str::to_string).collect();
        if tokens.is_empty() {
            out.push('\n');
        } else {
            out.push_str(&redact_argv(&tokens));
            out.push('\n');
        }
    }
    cap_chars(out.trim_end_matches('\n'), max)
}

fn report_kind(issue: &board::Issue) -> String {
    // CAD-136 stores the intake kind as frontmatter.  Reading that optional
    // field from disk keeps this branch buildable against the current board
    // model while accepting the post-PR73 shape.
    let frontmatter_kind = fs::read_to_string(issue.dir.join("issue.md"))
        .ok()
        .and_then(|text| {
            let mut parts = text.splitn(3, "---");
            let _ = parts.next()?;
            let yaml = parts.next()?;
            let value: serde_yaml::Value = serde_yaml::from_str(yaml).ok()?;
            value.get("kind")?.as_str().map(str::to_string)
        })
        .filter(|kind| {
            !kind.is_empty()
                && kind.len() <= 32
                && kind
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        });
    frontmatter_kind
        .or_else(|| {
            issue
                .front
                .tags
                .iter()
                .find(|tag| tag.as_str() != "intake")
                .cloned()
        })
        .unwrap_or_else(|| "report".to_string())
}

pub(super) fn report_summary(issue: &board::Issue) -> (String, String) {
    let title = cap_chars(
        &safe_text(&issue.front.title, MAX_TITLE_CHARS),
        MAX_TITLE_CHARS,
    );
    let body = issue
        .body
        .split_once("## Report context")
        .map(|(body, _)| body)
        .unwrap_or(&issue.body);
    let body = body
        .lines()
        .skip_while(|line| line.trim() == issue.front.title.trim())
        .collect::<Vec<_>>()
        .join("\n");
    let kind = report_kind(issue);
    let summary = safe_text(&body, MAX_SUMMARY_CHARS);
    let summary = if summary.trim().is_empty() {
        format!("kind: {kind}")
    } else {
        format!("kind: {kind}\n\n{summary}")
    };
    (title, summary)
}

fn project_marker(project_key: &str) -> String {
    format!("<!-- cadence-relay:project={project_key} -->")
}

pub(super) fn marker(project_key: &str, report_id: &str) -> String {
    format!(
        "{}\n<!-- cadence-relay:report={report_id} -->",
        project_marker(project_key)
    )
}

pub(super) fn event_marker(event_id: &str) -> String {
    format!("<!-- cadence-relay:event={event_id} -->")
}

pub(super) fn report_id_from_body(body: &str) -> Option<String> {
    let prefix = "<!-- cadence-relay:report=";
    let start = body.find(prefix)? + prefix.len();
    let rest = &body[start..];
    let end = rest.find(" -->")?;
    let id = &rest[..end];
    model_id(id).then(|| id.to_string())
}

fn project_key_from_body(body: &str) -> Option<&str> {
    let prefix = "<!-- cadence-relay:project=";
    let start = body.find(prefix)? + prefix.len();
    let rest = &body[start..];
    let end = rest.find(" -->")?;
    let key = &rest[..end];
    model::valid_key(key).then_some(key)
}

fn model_id(id: &str) -> bool {
    crate::issue::model::valid_id(id)
}

fn managed_issue(issue: &GithubIssue) -> bool {
    issue.pull_request.is_none()
        && (issue.labels.iter().any(|label| label.name == RELAY_LABEL)
            || issue
                .body
                .as_deref()
                .and_then(report_id_from_body)
                .is_some())
}

pub(super) fn managed_issue_for_project(issue: &GithubIssue, project_key: &str) -> bool {
    managed_issue(issue)
        && issue.body.as_deref().is_some_and(|body| {
            project_key_from_body(body) == Some(project_key) && report_id_from_body(body).is_some()
        })
}

pub(super) fn issue_marker_map(
    issues: &[GithubIssue],
    project_key: &str,
) -> BTreeMap<String, GithubIssue> {
    issues
        .iter()
        .filter(|issue| managed_issue_for_project(issue, project_key))
        .filter_map(|issue| {
            let body = issue.body.as_deref()?;
            report_id_from_body(body).map(|id| (id, issue.clone()))
        })
        .collect()
}

fn list_paged<T>(
    mut fetch: impl FnMut(u32) -> std::result::Result<Vec<T>, String>,
    what: &str,
) -> std::result::Result<Vec<T>, String> {
    let mut all = Vec::new();
    for page in 1..=MAX_LIST_PAGES {
        let rows = fetch(page)?;
        let full = rows.len() >= PAGE_SIZE;
        all.extend(rows);
        if !full {
            return Ok(all);
        }
        if page == MAX_LIST_PAGES {
            return Err(format!(
                "GitHub {what} list truncated at {} rows; refusing a partial read",
                MAX_LIST_PAGES as usize * PAGE_SIZE
            ));
        }
    }
    Err(format!("GitHub {what} list truncated"))
}

pub(super) fn list_all_issues<T: GithubApi>(
    api: &mut T,
    repo: &str,
    since: Option<&str>,
) -> std::result::Result<Vec<GithubIssue>, String> {
    list_paged(|page| api.list_issues(repo, page, since), "issue")
}

pub(super) fn list_all_comments<T: GithubApi>(
    api: &mut T,
    repo: &str,
    issue: u64,
) -> std::result::Result<Vec<GithubComment>, String> {
    list_paged(|page| api.list_comments(repo, issue, page), "comment")
}

pub(super) fn receipt<'a>(state: &'a mut RelayProjectState, id: &str) -> &'a mut ReportReceipt {
    state
        .reports
        .entry(id.to_string())
        .or_insert_with(|| ReportReceipt {
            report_id: id.to_string(),
            state: "pending".to_string(),
            attempts: 0,
            github_number: None,
            github_url: None,
            source_rev: None,
            reason: Some("captured locally; relay has not published it".to_string()),
            last_error: None,
            next_retry_at: None,
            updated_at: iso_now(),
        })
}

pub(super) fn mark_published(
    receipt: &mut ReportReceipt,
    issue: &GithubIssue,
    source_rev: Option<String>,
) {
    receipt.state = "published".to_string();
    receipt.github_number = Some(issue.number);
    receipt.github_url = (!issue.html_url.is_empty()).then(|| issue.html_url.clone());
    receipt.source_rev = source_rev;
    receipt.reason = None;
    receipt.last_error = None;
    receipt.next_retry_at = None;
    receipt.updated_at = iso_now();
}

pub(super) fn mark_retry(receipt: &mut ReportReceipt, error: &str) {
    receipt.attempts = receipt.attempts.saturating_add(1);
    receipt.state = "retrying".to_string();
    receipt.last_error = Some(safe_text(error, 600));
    receipt.reason = Some("publication is pending; no blind duplicate was created".to_string());
    let backoff = 30_i64.saturating_mul(1_i64 << receipt.attempts.min(7));
    receipt.next_retry_at = Some(now().saturating_add(backoff.min(3600)));
    receipt.updated_at = iso_now();
}

pub(super) fn retry_due(receipt: &ReportReceipt) -> bool {
    receipt.next_retry_at.map(|at| at <= now()).unwrap_or(true)
}

pub(super) fn recover_claims(state: &mut RelayProjectState) {
    let current = now();
    for action in state.actions.values_mut() {
        if action.state == "claimed" && action.claim_until.unwrap_or(0) <= current {
            action.state = "queued".to_string();
            action.reason =
                Some("previous consumer claim expired; queued for reconciliation".to_string());
            action.claim_owner = None;
            action.claim_until = None;
            action.updated_at = iso_now();
        }
    }
}

/// One Needs-you row for relay work the consumer could not finish:
/// a publication that is retrying or blocked, or a comment still queued
/// because quota, a stopped PM, or an explicit dispatch gate held it.
/// A missing or unreadable state file yields no rows — overview must not
/// fail closed on the relay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayAttention {
    pub project: String,
    pub subject_id: String,
    pub title: String,
    pub command: String,
    pub age_secs: i64,
    pub owner: Option<String>,
}

fn age_since(updated_at: &str, now_epoch: i64) -> i64 {
    time::parse_iso(updated_at)
        .map(|at| (now_epoch - at).max(0))
        .unwrap_or(0)
}

pub fn attention(state_dir: &Path, now_epoch: i64) -> Vec<RelayAttention> {
    let config = load_config(state_dir).unwrap_or_default();
    let Ok(state) = load_state(state_dir) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for (project, project_state) in &state.projects {
        let owner = config
            .projects
            .get(project)
            .and_then(|item| item.pm_alias.clone())
            .filter(|alias| !alias.is_empty());
        let command = format!("cadence intake status {project}");
        for receipt in project_state.reports.values() {
            if receipt.state != "retrying" && receipt.state != "blocked" {
                continue;
            }
            let reason = receipt
                .reason
                .as_deref()
                .or(receipt.last_error.as_deref())
                .unwrap_or("publication needs attention");
            rows.push(RelayAttention {
                project: project.clone(),
                subject_id: receipt.report_id.clone(),
                title: format!(
                    "{} relay {} — {}",
                    receipt.report_id,
                    receipt.state,
                    safe_text(reason, 180)
                ),
                command: command.clone(),
                age_secs: age_since(&receipt.updated_at, now_epoch),
                owner: owner.clone(),
            });
        }
        for action in project_state.actions.values() {
            if action.state != "queued" && action.state != "retrying" {
                continue;
            }
            let reason = action
                .reason
                .as_deref()
                .unwrap_or("unclaimed; waiting for a quota-aware dispatch");
            rows.push(RelayAttention {
                project: project.clone(),
                subject_id: action.event_id.clone(),
                title: format!(
                    "{} comment {} — {}",
                    action.report_id,
                    action.state,
                    safe_text(reason, 180)
                ),
                command: command.clone(),
                age_secs: age_since(&action.updated_at, now_epoch),
                owner: owner.clone(),
            });
        }
    }
    rows.sort_by(|a, b| {
        b.age_secs
            .cmp(&a.age_secs)
            .then(a.subject_id.cmp(&b.subject_id))
    });
    let cap = crate::issue::report::NEEDS_ME_CAP;
    if let Some(extra) = rows.len().checked_sub(cap).filter(|n| *n > 0) {
        rows.truncate(cap);
        rows.push(RelayAttention {
            project: String::new(),
            subject_id: "intake-relay-overflow".to_string(),
            title: format!("… {extra} more intake relay items"),
            command: "cadence intake status".to_string(),
            age_secs: 0,
            owner: None,
        });
    }
    rows
}

pub fn sync_once(
    pm_dir: &Path,
    state_dir: &Path,
    project_filter: Option<&str>,
    dispatch: bool,
) -> Result<Value> {
    let _lock = acquire_lock(state_dir)?;
    let config = load_config(state_dir)?;
    let mut state = load_state(state_dir)?;
    let selected: Vec<_> = config
        .projects
        .iter()
        .filter(|(key, item)| {
            item.enabled
                && project_filter
                    .map(|wanted| wanted == key.as_str())
                    .unwrap_or(true)
        })
        .collect();
    if selected.is_empty() {
        return Ok(json!({
            "state": "disabled",
            "reason": if project_filter.is_some() { "project is not configured and enabled" } else { "no relay project is explicitly enabled" },
            "projects": [],
        }));
    }
    let mut rows = Vec::new();
    for (key, item) in selected {
        let mut api = GhApi;
        rows.push(sync_project(
            pm_dir, state_dir, key, item, &mut state, &mut api, dispatch,
        )?);
        save_state(state_dir, &state)?;
    }
    Ok(json!({"state": "ok", "projects": rows}))
}

pub fn status(state_dir: &Path, project_filter: Option<&str>) -> Result<Value> {
    let config = load_config(state_dir)?;
    let state = load_state(state_dir)?;
    let mut projects = Vec::new();
    for (key, item) in &config.projects {
        if project_filter
            .map(|wanted| wanted != key.as_str())
            .unwrap_or(false)
        {
            continue;
        }
        let current = state.projects.get(key).cloned().unwrap_or_default();
        projects.push(json!({
            "project": key,
            "repo": item.repo,
            "enabled": item.enabled,
            "dispatch": item.dispatch,
            "poll_seconds": item.poll_seconds,
            "cursor": current.cursor,
            "last_check_at": current.last_check_at,
            "last_success_at": current.last_success_at,
            "last_error": current.last_error,
            "reports": current.reports.values().collect::<Vec<_>>(),
            "actions": current.actions.values().collect::<Vec<_>>(),
        }));
    }
    let any_enabled = projects.iter().any(|item| {
        item.get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    });
    Ok(json!({
        "state": if any_enabled { "configured" } else { "disabled" },
        "config": CONFIG_FILE,
        "state_file": STATE_FILE,
        "projects": projects,
    }))
}

#[allow(clippy::too_many_arguments)]
pub fn configure(
    state_dir: &Path,
    project_key: &str,
    repo: &str,
    enabled: bool,
    poll_seconds: u64,
    dispatch: bool,
    pm_alias: Option<String>,
    actor: Option<String>,
) -> Result<Value> {
    validate_project_key(project_key)?;
    validate_repo(repo)?;
    if poll_seconds == 0 {
        return Err(Error::rejected("poll interval must be positive"));
    }
    let _lock = acquire_lock(state_dir)?;
    let mut config = load_config(state_dir)?;
    config.projects.insert(
        project_key.to_string(),
        RelayProjectConfig {
            enabled,
            repo: repo.to_string(),
            poll_seconds,
            dispatch,
            pm_alias,
            actor,
        },
    );
    save_config(state_dir, &config)?;
    Ok(json!({
        "project": project_key,
        "repo": repo,
        "enabled": enabled,
        "dispatch": dispatch,
        "poll_seconds": poll_seconds,
    }))
}

pub fn retry(state_dir: &Path, project_key: &str, report_id: &str) -> Result<Value> {
    validate_project_key(project_key)?;
    crate::issue::model::check_id(report_id)?;
    let _lock = acquire_lock(state_dir)?;
    let mut state = load_state(state_dir)?;
    let project_state = state.projects.entry(project_key.to_string()).or_default();
    let item = project_state
        .reports
        .entry(report_id.to_string())
        .or_insert_with(|| ReportReceipt {
            report_id: report_id.to_string(),
            state: "pending".to_string(),
            attempts: 0,
            github_number: None,
            github_url: None,
            source_rev: None,
            reason: Some("explicit retry requested".to_string()),
            last_error: None,
            next_retry_at: None,
            updated_at: iso_now(),
        });
    item.state = "pending".to_string();
    item.reason = Some("explicit retry requested".to_string());
    item.last_error = None;
    item.next_retry_at = None;
    item.updated_at = iso_now();
    save_state(state_dir, &state)?;
    Ok(json!({"project": project_key, "report_id": report_id, "state": "pending"}))
}

pub fn run_loop(
    pm_dir: &Path,
    state_dir: &Path,
    project_filter: Option<&str>,
    dispatch: bool,
    once: bool,
) -> Result<Value> {
    let mut last = json!({"state": "disabled", "projects": []});
    loop {
        last = sync_once(pm_dir, state_dir, project_filter, dispatch)?;
        if once {
            return Ok(last);
        }
        let config = load_config(state_dir)?;
        let seconds = config
            .projects
            .iter()
            .filter(|(key, item)| {
                item.enabled
                    && project_filter
                        .map(|wanted| wanted == key.as_str())
                        .unwrap_or(true)
            })
            .map(|(_, item)| item.poll_seconds)
            .min()
            .unwrap_or(DEFAULT_POLL_SECONDS)
            .max(1);
        std::thread::sleep(Duration::from_secs(seconds));
    }
}

#[cfg(test)]
mod tests;
