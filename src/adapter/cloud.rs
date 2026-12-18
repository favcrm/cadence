//! Devin Cloud adapter: one hosted session over the v3 REST API.
//!
//! `open` creates or adopts a session, `run_turn` posts a message and
//! polls `status_detail` inline, `close` archives (resumable), and
//! `interrupt` terminates. A 429, 5xx, timeout, or transport error
//! during a poll is retried inside the turn budget. Only an exhausted
//! budget returns [`Error::OutcomeUnknown`], and the session stays in
//! place — the actor holds the last status instead of treating the
//! provider as dead. A 429 at create or preflight means nothing was
//! created and is retried, then reported as a provider error rather
//! than an unknown outcome. A create timeout looks up the per-create
//! agent tag (`cadence-agent:<alias>:<nonce>`) before a retry or an
//! unknown report, and will not adopt another agent's session.
//!
//! When `max_acu_limit` is unset, create sends **10**. That is one
//! focused task, not an open-ended session; operators override it with
//! the launch param. No test here talks to `api.devin.ai`.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use super::{
    AdapterHooks, Identity, ProviderAdapter, ProviderEnv, ProviderRequest, SettledPoll, TurnResult,
};
use crate::error::{Error, Result};
use crate::store::Agent;

mod helpers;

pub(crate) use self::helpers::valid_session_id;
use self::helpers::{
    acu_json, acu_limit, api_base, bool_param, bounded, call_text, configured, create_claim,
    encode, existing_session, failure_terminal, is_devin, message_text, millis, mismatch,
    open_prompt, phase_of, pull_request_urls, repo_enabled, require_session_id, scrub, scrub_path,
    session_url, split_repo, status_of, str_param, string_param, transient_call,
};

/// Applied at session create when the launch param is absent.
pub const DEFAULT_MAX_ACU_LIMIT: u64 = 10;

const DEFAULT_API_BASE: &str = "https://api.devin.ai";
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
const LOG_LIMIT: usize = 8192;
const DEFAULT_POLL_INTERVAL_MS: u64 = 1000;
const DEFAULT_POLL_BUDGET_MS: u64 = 30 * 60 * 1000;
const DEFAULT_RECOVER_BUDGET_MS: u64 = 30 * 60 * 1000;
const MESSAGES_PAGE: usize = 100;
/// Pages read per poll after a post. The pre-post catch-up has no cap:
/// it pages until `has_next_page` is false.
const MESSAGES_PAGES_PER_POLL: usize = 8;
const MESSAGES_PAGE_GUARD: usize = 500;

/// Messages read for one session. `known` is complete up to `cursor`
/// only when `complete` is set, which happens after a walk sees
/// `has_next_page == false`. A live last page omits `end_cursor`, so
/// `cursor` stays the last non-empty one and the next read re-fetches
/// that tail.
#[derive(Default)]
struct SessionLog {
    cursor: Option<String>,
    known: HashSet<String>,
    complete: bool,
}

/// One in-flight turn. `baseline` is `known` at post time and is only
/// taken when the log is complete. `devin_msgs` accumulates Devin text
/// that was not in that baseline, across polls, in read order.
struct TurnState {
    baseline: HashSet<String>,
    devin_msgs: Vec<(String, String)>,
    devin_ids: HashSet<String>,
    posted: bool,
    post_status: String,
    post_detail: String,
}

#[derive(Default)]
struct Session {
    id: Option<String>,
    org: String,
    endpoint: Option<String>,
    status: String,
    detail: String,
    acus: Option<f64>,
    limit: Option<f64>,
    wait_sent: bool,
    terminated: bool,
    pr_urls: Vec<String>,
    log: SessionLog,
    turn: Option<TurnState>,
}

enum CallErr {
    Status(u16, String),
    Transport(String),
}

enum Phase {
    Running,
    Wait,
    Done,
    Failed,
    Interrupted,
}

/// Blocking client for one Devin Cloud session.
pub struct DevinCloudAdapter {
    hooks: AdapterHooks,
    env: ProviderEnv,
    http: ureq::Agent,
    base: String,
    interval: Duration,
    budget: Duration,
    recover_budget: Duration,
    /// Exact `cadence-agent:<alias>:<nonce>` tag for the create in flight.
    claim: Mutex<Option<String>>,
    /// Set by stop/interrupt/close so a poll returns instead of blocking.
    release: AtomicBool,
    /// Host checkout path, replaced in prompts so a cloud session is not
    /// told to read a machine-local directory.
    cwd: Mutex<String>,
    session: Mutex<Session>,
    /// Last scrubbed poll failure, included when the budget runs out.
    hold_detail: Mutex<String>,
    log: Mutex<String>,
}

impl DevinCloudAdapter {
    pub fn new(hooks: AdapterHooks, env: &ProviderEnv) -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(HTTP_TIMEOUT))
            .http_status_as_error(false)
            .build();
        let interval = Duration::from_millis(millis(
            env,
            "CADENCE_DEVIN_POLL_INTERVAL_MS",
            DEFAULT_POLL_INTERVAL_MS,
        ));
        let budget = Duration::from_millis(millis(
            env,
            "CADENCE_DEVIN_POLL_BUDGET_MS",
            DEFAULT_POLL_BUDGET_MS,
        ));
        let recover_budget = Duration::from_millis(millis(
            env,
            "CADENCE_DEVIN_RECOVER_BUDGET_MS",
            DEFAULT_RECOVER_BUDGET_MS,
        ));
        Self {
            hooks,
            env: env.clone(),
            http: ureq::Agent::new_with_config(config),
            base: api_base(env),
            interval,
            budget,
            recover_budget,
            claim: Mutex::new(None),
            release: AtomicBool::new(false),
            cwd: Mutex::new(String::new()),
            session: Mutex::new(Session::default()),
            hold_detail: Mutex::new(String::new()),
            log: Mutex::new(String::new()),
        }
    }

    fn creds(&self) -> Result<(String, String)> {
        let key = configured(&self.env, "CADENCE_DEVIN_API_KEY", "DEVIN_API_KEY");
        let org = configured(&self.env, "CADENCE_DEVIN_ORG_ID", "DEVIN_ORG_ID");
        match (key, org) {
            (Some(key), Some(org)) => Ok((key, org)),
            _ => Err(Error::rejected(
                "devin cloud launch refused: DEVIN_API_KEY and DEVIN_ORG_ID are required",
            )),
        }
    }

    fn turn_text(&self) -> String {
        let st = self.session.lock().unwrap();
        let mut lines = Vec::new();
        if let Some(turn) = &st.turn {
            for (_, text) in &turn.devin_msgs {
                lines.push(text.clone());
            }
        }
        lines.extend(st.pr_urls.iter().cloned());
        lines.join("\n")
    }

    fn note(&self, text: &str) {
        let key =
            configured(&self.env, "CADENCE_DEVIN_API_KEY", "DEVIN_API_KEY").unwrap_or_default();
        let mut log = self.log.lock().unwrap();
        log.push_str(&scrub(&key, text.to_string()));
        log.push('\n');
        if log.len() > LOG_LIMIT {
            let mut drop_to = log.len() - LOG_LIMIT;
            while drop_to < log.len() && !log.is_char_boundary(drop_to) {
                drop_to += 1;
            }
            log.drain(..drop_to);
        }
    }

    /// Sleep in short slices so stop can set the release flag without
    /// waiting out a full poll interval. Returns true when released.
    fn pause(&self, delay: Duration) -> bool {
        let step = Duration::from_millis(20);
        let mut left = delay;
        while !left.is_zero() {
            if self.released() {
                return true;
            }
            let slice = left.min(step);
            thread::sleep(slice);
            left = left.saturating_sub(slice);
        }
        self.released()
    }

    fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> std::result::Result<Value, CallErr> {
        let (key, _) = match self.creds() {
            Ok(c) => c,
            Err(e) => return Err(CallErr::Transport(e.to_string())),
        };
        let url = format!("{}{path}", self.base);
        let auth = format!("Bearer {key}");
        let result = match method {
            "GET" => self.http.get(&url).header("Authorization", &auth).call(),
            "DELETE" => self.http.delete(&url).header("Authorization", &auth).call(),
            "POST" => self
                .http
                .post(&url)
                .header("Authorization", &auth)
                .header("Content-Type", "application/json")
                .send_json(body.cloned().unwrap_or_else(|| json!({}))),
            other => {
                return Err(CallErr::Transport(format!("unsupported method {other}")));
            }
        };
        match result {
            Ok(mut resp) => {
                let status = resp.status().as_u16();
                let raw = match resp.body_mut().read_to_string() {
                    Ok(text) => scrub(&key, text),
                    Err(e) => return Err(CallErr::Transport(scrub(&key, e.to_string()))),
                };
                if !(200..300).contains(&status) {
                    return Err(CallErr::Status(status, bounded(&raw)));
                }
                if raw.trim().is_empty() {
                    return Ok(Value::Null);
                }
                match serde_json::from_str(&raw) {
                    Ok(value) => Ok(value),
                    Err(_) => Ok(json!({"text": bounded(&raw)})),
                }
            }
            Err(e) => Err(CallErr::Transport(scrub(&key, e.to_string()))),
        }
    }

    fn org_path(&self, org: &str, rest: &str) -> String {
        format!("/v3/organizations/{}/sessions{rest}", encode(org))
    }

    fn preflight(&self, org: &str, repos: &[String]) -> Result<()> {
        for repo in repos {
            let (owner, name) = split_repo(repo)?;
            let path = format!(
                "/v3beta1/organizations/{}/repositories?filter_name={}",
                encode(org),
                encode(name)
            );
            match self.get_retry_429(&path) {
                Ok(body) => {
                    if !repo_enabled(&body, owner, name) {
                        return Err(Error::rejected(format!(
                            "repo {repo} not enabled in Devin git connection"
                        )));
                    }
                }
                Err(CallErr::Status(404, _)) => {
                    return Err(Error::rejected(format!(
                        "repo {repo} not enabled in Devin git connection"
                    )));
                }
                Err(CallErr::Status(429, detail)) => {
                    self.note(&detail);
                    return Err(Error::provider(format!(
                        "devin cloud git connection check rate limited for {repo}, nothing created: {detail}"
                    )));
                }
                Err(err) => {
                    let msg = call_text(&err);
                    self.note(&msg);
                    return Err(Error::rejected(format!(
                        "devin cloud could not check git connection for {repo}: {msg}"
                    )));
                }
            }
        }
        Ok(())
    }

    fn create(&self, org: &str, agent: &Agent, repos: &[String]) -> Result<Identity> {
        let limit = acu_limit(agent);
        let mut tags = string_param(agent, "tags");
        if let Some(id) = configured(&self.env, "CADENCE_DAEMON_ID", "CADENCE_DAEMON_ID") {
            let owner = format!("cadence:{id}");
            if !tags.iter().any(|t| t == &owner) {
                tags.push(owner);
            }
        }
        let claim = create_claim(&agent.alias);
        if !tags.iter().any(|tag| tag == &claim) {
            tags.push(claim.clone());
        }
        *self.claim.lock().unwrap() = Some(claim);
        let mut body = Map::new();
        body.insert("prompt".into(), json!(open_prompt(agent)));
        body.insert("max_acu_limit".into(), acu_json(limit));
        body.insert("resumable".into(), json!(true));
        if !repos.is_empty() {
            body.insert("repos".into(), json!(repos));
        }
        if !tags.is_empty() {
            body.insert("tags".into(), json!(tags));
        }
        if let Some(mode) = str_param(agent, "devin_mode") {
            body.insert("devin_mode".into(), json!(mode));
        }
        if let Some(id) = str_param(agent, "playbook_id") {
            body.insert("playbook_id".into(), json!(id));
        }
        if let Some(platform) = str_param(agent, "platform") {
            body.insert("platform".into(), json!(platform));
        }
        for (key, field) in [
            ("knowledge_ids", "knowledge_ids"),
            ("secret_ids", "secret_ids"),
            ("attachment_urls", "attachment_urls"),
        ] {
            let values = string_param(agent, key);
            if !values.is_empty() {
                body.insert(field.into(), json!(values));
            }
        }
        if bool_param(agent, "bypass_approval") {
            body.insert("bypass_approval".into(), json!(true));
        }
        let path = self.org_path(org, "");
        let payload = Value::Object(body);
        let mut delay = Duration::from_millis(40);
        for attempt in 0..4 {
            match self.call("POST", &path, Some(&payload)) {
                Ok(reply) => return self.bind_created(&reply),
                Err(CallErr::Status(429, detail)) => {
                    self.note(&detail);
                    if attempt == 3 {
                        return Err(Error::provider(format!(
                            "devin cloud create rate limited, nothing created: {detail}"
                        )));
                    }
                    if self.pause(delay) {
                        return Err(Error::rejected("devin cloud create interrupted"));
                    }
                    delay = (delay * 2).min(Duration::from_secs(2));
                }
                Err(CallErr::Transport(detail)) => {
                    self.note(&detail);
                    match self.find_owned(org) {
                        Ok(Some(id)) => return self.bind_existing(org, &id),
                        Ok(None) if attempt < 3 => {
                            if self.pause(delay) {
                                return Err(Error::rejected("devin cloud create interrupted"));
                            }
                            delay = (delay * 2).min(Duration::from_secs(2));
                        }
                        Ok(None) => {
                            return Err(Error::provider(
                                "devin cloud create timed out and no owned session was found",
                            ));
                        }
                        Err(err) => return Err(err),
                    }
                }
                Err(CallErr::Status(code, detail)) => {
                    self.note(&detail);
                    return Err(Error::provider(format!(
                        "devin cloud create failed: HTTP {code} {detail}"
                    )));
                }
            }
        }
        Err(Error::provider(
            "devin cloud create rate limited, nothing created",
        ))
    }

    /// GET, retrying 429 inside a short budget. A 429 means the request
    /// did not create a session.
    fn get_retry_429(&self, path: &str) -> std::result::Result<Value, CallErr> {
        let mut delay = Duration::from_millis(40);
        for attempt in 0..4 {
            match self.call("GET", path, None) {
                Err(CallErr::Status(429, detail)) if attempt < 3 => {
                    self.note(&detail);
                    if self.pause(delay) {
                        return Err(CallErr::Transport("interrupted".into()));
                    }
                    delay = (delay * 2).min(Duration::from_secs(2));
                }
                other => return other,
            }
        }
        Err(CallErr::Status(429, "rate limited".into()))
    }

    /// The session created by this attempt, after a timeout that may
    /// still have landed. Matches the per-create agent tag only — a
    /// sibling agent's session on the same daemon is not ours.
    fn find_owned(&self, org: &str) -> Result<Option<String>> {
        let Some(tag) = self.claim.lock().unwrap().clone() else {
            return Ok(None);
        };
        let path = format!(
            "/v3/organizations/{}/sessions?filter_tag={}",
            encode(org),
            encode(&tag)
        );
        match self.call("GET", &path, None) {
            Ok(body) => {
                let sessions = body
                    .get("sessions")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                for item in sessions {
                    let id = item.get("session_id").and_then(Value::as_str).unwrap_or("");
                    let tagged = item
                        .get("tags")
                        .and_then(Value::as_array)
                        .map(|tags| tags.iter().any(|t| t.as_str() == Some(tag.as_str())))
                        .unwrap_or(false);
                    if tagged && valid_session_id(id) {
                        return Ok(Some(id.to_string()));
                    }
                }
                Ok(None)
            }
            Err(err) => {
                let msg = call_text(&err);
                self.note(&msg);
                Err(Error::unknown(format!(
                    "devin cloud create timed out and the owner-tag lookup failed: {msg}"
                )))
            }
        }
    }

    fn bind_created(&self, reply: &Value) -> Result<Identity> {
        let id = reply
            .get("session_id")
            .and_then(Value::as_str)
            .filter(|s| valid_session_id(s))
            .ok_or_else(|| {
                Error::unknown("devin cloud create outcome unknown: response had no session id")
            })?
            .to_string();
        let url = session_url(reply, &id);
        self.remember(reply, Some(id.clone()), Some(url.clone()));
        (self.hooks.on_event)(
            "cadence/cloud_session",
            json!({"session_id": id, "endpoint": url, "status": reply.get("status")}),
        );
        Ok(self.identity(&id, url, id.clone()))
    }

    fn bind_existing(&self, org: &str, id: &str) -> Result<Identity> {
        require_session_id(id)?;
        let path = self.org_path(org, &format!("/{}", encode(id)));
        match self.call("GET", &path, None) {
            Ok(reply) => {
                let got = reply
                    .get("session_id")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if got != id {
                    return Err(mismatch(id, got));
                }
                let url = session_url(&reply, id);
                self.remember(&reply, Some(id.to_string()), Some(url.clone()));
                (self.hooks.on_event)(
                    "cadence/cloud_session",
                    json!({"session_id": id, "endpoint": url, "adopted": true}),
                );
                Ok(self.identity(id, url, id.to_string()))
            }
            Err(CallErr::Status(404, _)) => Err(mismatch(id, "absent")),
            Err(err) => {
                let msg = call_text(&err);
                self.note(&msg);
                Err(Error::unknown(format!(
                    "devin cloud adopt held last state (unknown): {msg}"
                )))
            }
        }
    }

    fn identity(&self, id: &str, url: String, generation: String) -> Identity {
        Identity {
            thread_id: id.to_string(),
            session_id: id.to_string(),
            model: None,
            effort: None,
            pid: 0,
            endpoint: Some(url),
            generation: Some(generation),
            attach: None,
        }
    }

    fn remember(&self, body: &Value, id: Option<String>, url: Option<String>) {
        let mut st = self.session.lock().unwrap();
        if let Some(id) = id {
            st.id = Some(id);
        }
        if let Some(url) = url {
            st.endpoint = Some(url);
        }
        if let Some(status) = body.get("status").and_then(Value::as_str) {
            st.status = status.to_string();
        }
        if let Some(detail) = body.get("status_detail").and_then(Value::as_str) {
            st.detail = detail.to_string();
        }
        if let Some(n) = body.get("acus_consumed").and_then(Value::as_f64) {
            st.acus = Some(n);
        }
        if let Some(n) = body.get("max_acu_limit").and_then(Value::as_f64) {
            st.limit = Some(n);
        }
        st.pr_urls = pull_request_urls(body);
    }

    /// Read messages into [`SessionLog`]. Items are oldest-first. A live
    /// read on 2026-09-23 showed `end_cursor` only while `has_next_page`
    /// is true; the last page omits it. The stored cursor is the last
    /// non-empty one, and the next call re-reads that tail. `until_complete`
    /// pages with no per-poll cap until `has_next_page` is false. A poll
    /// stops after [`MESSAGES_PAGES_PER_POLL`] and keeps the cursor.
    fn sync_messages(
        &self,
        org: &str,
        id: &str,
        until_complete: bool,
    ) -> std::result::Result<(), CallErr> {
        let mut pages = 0usize;
        loop {
            if !until_complete && pages >= MESSAGES_PAGES_PER_POLL {
                break;
            }
            if pages >= MESSAGES_PAGE_GUARD {
                return Err(CallErr::Transport(
                    "devin messages walk exceeded its page guard".into(),
                ));
            }
            pages += 1;
            let after = self.session.lock().unwrap().log.cursor.clone();
            let mut rest = format!("/{}/messages?first={MESSAGES_PAGE}", encode(id));
            if let Some(cursor) = &after {
                rest.push_str("&after=");
                rest.push_str(&encode(cursor));
            }
            let body = self.call("GET", &self.org_path(org, &rest), None)?;
            let page = body
                .get("items")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let more = body
                .get("has_next_page")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let cursor = body
                .get("end_cursor")
                .and_then(Value::as_str)
                .filter(|cursor| !cursor.is_empty())
                .map(str::to_string);
            let persist = cursor.clone().or_else(|| after.clone());
            self.absorb_page(&page, persist, more);
            if !more {
                break;
            }
            let Some(cursor) = cursor else {
                return Err(CallErr::Transport(
                    "devin messages page had no end_cursor before the end".into(),
                ));
            };
            if after.as_ref() == Some(&cursor) {
                return Err(CallErr::Transport(
                    "devin messages cursor did not advance".into(),
                ));
            }
        }
        Ok(())
    }

    fn absorb_page(&self, page: &[Value], cursor: Option<String>, more: bool) {
        let mut st = self.session.lock().unwrap();
        for item in page {
            let Some(id) = item.get("event_id").and_then(Value::as_str) else {
                continue;
            };
            let id = id.to_string();
            st.log.known.insert(id.clone());
            if let Some(turn) = st.turn.as_mut() {
                if turn.posted && !turn.baseline.contains(&id) && is_devin(item) {
                    if let Some(text) = message_text(item) {
                        if turn.devin_ids.insert(id.clone()) {
                            turn.devin_msgs.push((id, text.to_string()));
                        }
                    }
                }
            }
        }
        if let Some(cursor) = cursor.filter(|cursor| !cursor.is_empty()) {
            st.log.cursor = Some(cursor);
        }
        st.log.complete = !more;
    }

    fn snapshot_baseline(&self, status: String, detail: String) {
        let mut st = self.session.lock().unwrap();
        st.status = status.clone();
        st.detail = detail.clone();
        let baseline = st.log.known.clone();
        st.turn = Some(TurnState {
            baseline,
            devin_msgs: Vec::new(),
            devin_ids: HashSet::new(),
            posted: false,
            post_status: status,
            post_detail: detail,
        });
    }

    /// Refresh the session and page the log until `has_next_page` is
    /// false, then snapshot that set as the turn baseline. Every post
    /// needs this refresh to succeed right before it, retried within
    /// the poll budget. A log that was complete at an earlier read is
    /// not enough: a Devin message written since would count as fresh.
    /// Any failure is [`Error::PreWrite`] and nothing is posted.
    fn prepare_baseline(&self, org: &str, id: &str) -> Result<()> {
        let deadline = Instant::now() + self.budget;
        let mut backoff = self.interval;
        loop {
            let path = self.org_path(org, &format!("/{}", encode(id)));
            let refreshed = self.call("GET", &path, None).and_then(|body| {
                self.sync_messages(org, id, true)?;
                Ok(body)
            });
            let err = match refreshed {
                Ok(body) if self.session.lock().unwrap().log.complete => {
                    let (status, detail) = status_of(&body);
                    self.snapshot_baseline(status, detail);
                    return Ok(());
                }
                Ok(_) => CallErr::Transport(
                    "devin messages walk stopped before has_next_page was false".into(),
                ),
                Err(err) => err,
            };
            if self.released() {
                return Err(Error::rejected("devin cloud post interrupted"));
            }
            if !transient_call(&err) || Instant::now() >= deadline || self.pause(backoff) {
                if self.released() {
                    return Err(Error::rejected("devin cloud post interrupted"));
                }
                let msg = call_text(&err);
                self.note(&msg);
                return Err(Error::pre_write(format!(
                    "devin cloud message refused before post, nothing posted: {msg}"
                )));
            }
            backoff = (backoff * 2).min(Duration::from_secs(5));
        }
    }

    fn post_message(&self, text: &str) -> Result<()> {
        let (org, id) = {
            let st = self.session.lock().unwrap();
            let id = st
                .id
                .clone()
                .ok_or_else(|| Error::rejected("devin cloud has no session to message"))?;
            (st.org.clone(), id)
        };
        self.prepare_baseline(&org, &id)?;
        {
            let mut st = self.session.lock().unwrap();
            if let Some(turn) = st.turn.as_mut() {
                turn.posted = true;
            }
        }
        let path = self.org_path(&org, &format!("/{}/messages", encode(&id)));
        let body = json!({"message": text});
        match self.call("POST", &path, Some(&body)) {
            Ok(_) => Ok(()),
            Err(CallErr::Status(429, detail)) | Err(CallErr::Transport(detail)) => {
                self.note(&detail);
                Err(Error::unknown(format!(
                    "devin cloud poll held last state ({}): {detail}",
                    self.last_state()
                )))
            }
            Err(CallErr::Status(code, detail)) => {
                self.note(&detail);
                Err(Error::provider(format!(
                    "devin cloud message failed: HTTP {code} {detail}"
                )))
            }
        }
    }

    fn poll_once(&self) -> Result<Phase> {
        let (org, id) = {
            let st = self.session.lock().unwrap();
            let id = st
                .id
                .clone()
                .ok_or_else(|| Error::rejected("devin cloud has no session to poll"))?;
            (st.org.clone(), id)
        };
        let path = self.org_path(&org, &format!("/{}", encode(&id)));
        let body = match self.call("GET", &path, None) {
            Ok(body) => body,
            Err(err) => return self.hold_poll(err),
        };
        if let Err(err) = self.sync_messages(&org, &id, false) {
            return self.hold_poll(err);
        }
        let (status, detail) = status_of(&body);
        let (posted, complete, fresh_text, stale, failure) = {
            let mut st = self.session.lock().unwrap();
            st.status = status.clone();
            st.detail = detail.clone();
            if let Some(n) = body.get("acus_consumed").and_then(Value::as_f64) {
                st.acus = Some(n);
            }
            if let Some(n) = body.get("max_acu_limit").and_then(Value::as_f64) {
                st.limit = Some(n);
            }
            st.pr_urls = pull_request_urls(&body);
            let posted = st.turn.as_ref().is_some_and(|turn| turn.posted);
            let complete = st.log.complete;
            let fresh_text = st
                .turn
                .as_ref()
                .map(|turn| {
                    turn.devin_msgs
                        .iter()
                        .map(|(_, text)| text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default();
            let stale = st.turn.as_ref().is_some_and(|turn| {
                turn.posted
                    && turn.devin_msgs.is_empty()
                    && status == turn.post_status
                    && detail == turn.post_detail
            });
            let failure = failure_terminal(&status, &detail);
            (posted, complete, fresh_text, stale, failure)
        };
        // A turn that was never posted has no baseline and never
        // settles, so an old Devin message cannot complete it.
        // An incomplete walk also waits, unless the session has already
        // failed and there is nothing new to read for.
        if !posted || (!complete && !failure) {
            return Ok(Phase::Running);
        }
        let phase = phase_of(&body, stale, &fresh_text);
        if !matches!(phase, Phase::Wait) {
            self.session.lock().unwrap().wait_sent = false;
        }
        if matches!(phase, Phase::Wait) {
            self.emit_wait(&fresh_text);
        }
        Ok(phase)
    }

    fn hold_poll(&self, err: CallErr) -> Result<Phase> {
        if self.released() {
            return Ok(Phase::Interrupted);
        }
        let msg = call_text(&err);
        self.note(&msg);
        *self.hold_detail.lock().unwrap() = msg.clone();
        let held = self.last_state();
        match err {
            CallErr::Status(429, _) | CallErr::Transport(_) => Err(Error::unknown(format!(
                "devin cloud poll held last state ({held}): {msg}"
            ))),
            CallErr::Status(code, _) if code >= 500 => Err(Error::unknown(format!(
                "devin cloud poll held last state ({held}): {msg}"
            ))),
            CallErr::Status(code, _) => Err(Error::provider(format!(
                "devin cloud poll failed: HTTP {code} {msg}"
            ))),
        }
    }

    fn emit_wait(&self, text: &str) {
        let id = {
            let mut st = self.session.lock().unwrap();
            if st.wait_sent {
                return;
            }
            st.wait_sent = true;
            st.id.clone().unwrap_or_default()
        };
        (self.hooks.on_request)(ProviderRequest {
            id: json!(id),
            method: "devin/user_input".into(),
            params: json!({
                "session_id": id,
                "text": text,
            }),
        });
    }

    fn last_state(&self) -> String {
        let st = self.session.lock().unwrap();
        if st.detail.is_empty() {
            if st.status.is_empty() {
                "unknown".into()
            } else {
                st.status.clone()
            }
        } else {
            st.detail.clone()
        }
    }

    fn released(&self) -> bool {
        self.release.load(Ordering::SeqCst)
    }

    fn wait_interval(&self) -> bool {
        let step = Duration::from_millis(20);
        let start = Instant::now();
        while start.elapsed() < self.interval {
            if self.released() {
                return true;
            }
            let left = self.interval.saturating_sub(start.elapsed());
            thread::sleep(step.min(left));
        }
        self.released()
    }

    fn failed_turn(&self, turn_id: &str, msg: String) -> TurnResult {
        TurnResult {
            turn_id: turn_id.to_string(),
            status: "failed".into(),
            text: String::new(),
            stop_reason: Some("error".into()),
            error: Some(msg),
        }
    }

    fn interrupted(&self, turn_id: &str) -> TurnResult {
        TurnResult {
            turn_id: turn_id.to_string(),
            status: "interrupted".into(),
            text: String::new(),
            stop_reason: Some("interrupted".into()),
            error: None,
        }
    }

    fn delete_session(&self) {
        let (org, id) = {
            let st = self.session.lock().unwrap();
            match st.id.clone() {
                Some(id) if !st.terminated => (st.org.clone(), id),
                _ => return,
            }
        };
        let path = self.org_path(&org, &format!("/{}", encode(&id)));
        match self.call("DELETE", &path, None) {
            Ok(_) => {
                self.session.lock().unwrap().terminated = true;
            }
            Err(err) => self.note(&call_text(&err)),
        }
    }

    fn archive_session(&self) {
        let (org, id, terminated) = {
            let st = self.session.lock().unwrap();
            (st.org.clone(), st.id.clone(), st.terminated)
        };
        if terminated {
            return;
        }
        let Some(id) = id else {
            return;
        };
        let path = self.org_path(&org, &format!("/{}/archive", encode(&id)));
        if let Err(err) = self.call("POST", &path, Some(&json!({}))) {
            self.note(&call_text(&err));
        }
    }
}

impl ProviderAdapter for DevinCloudAdapter {
    fn open(&self, agent: &Agent) -> Result<Identity> {
        let (_key, org) = self.creds()?;
        *self.cwd.lock().unwrap() = agent.cwd.clone();
        self.session.lock().unwrap().org = org.clone();
        if let Some(id) = existing_session(agent)? {
            return self.bind_existing(&org, &id);
        }
        let repos = string_param(agent, "repos");
        self.preflight(&org, &repos)?;
        self.create(&org, agent, &repos)
    }

    fn open_adopted(
        &self,
        _agent: &Agent,
        adoption: &crate::store::AdoptEntry,
    ) -> Result<Identity> {
        let (_key, org) = self.creds()?;
        self.session.lock().unwrap().org = org.clone();
        let id = if adoption.native_session.is_empty() {
            adoption.generation.as_str()
        } else {
            adoption.native_session.as_str()
        };
        if !adoption.generation.is_empty()
            && !adoption.native_session.is_empty()
            && adoption.generation != adoption.native_session
        {
            return Err(mismatch(&adoption.generation, &adoption.native_session));
        }
        let ident = self.bind_existing(&org, id)?;
        if !adoption.generation.is_empty()
            && ident.generation.as_deref() != Some(adoption.generation.as_str())
        {
            return Err(mismatch(&adoption.generation, id));
        }
        Ok(ident)
    }

    fn run_turn(
        &self,
        prompt: &str,
        client_message_id: &str,
        on_started: &dyn Fn(&str),
    ) -> Result<TurnResult> {
        if self.released() {
            return Ok(self.interrupted(client_message_id));
        }
        let cwd = self.cwd.lock().unwrap().clone();
        let prompt = scrub_path(&cwd, prompt.to_string());
        match self.post_message(&prompt) {
            Ok(()) => {}
            Err(Error::Provider(msg)) => {
                return Ok(self.failed_turn(client_message_id, msg));
            }
            Err(err) => {
                // Stop flipped the flag while the post was in flight.
                // Ending the turn interrupted lets close archive; it does
                // not retry a message that may already have landed.
                if self.released() {
                    return Ok(self.interrupted(client_message_id));
                }
                return Err(err);
            }
        }
        on_started(client_message_id);
        let deadline = Instant::now() + self.budget;
        let mut backoff = self.interval;
        loop {
            if self.released() {
                return Ok(self.interrupted(client_message_id));
            }
            if Instant::now() >= deadline {
                let detail = self.hold_detail.lock().unwrap().clone();
                let detail = if detail.is_empty() {
                    "poll budget exhausted".to_string()
                } else {
                    detail
                };
                return Err(Error::unknown(format!(
                    "devin cloud poll held last state ({}): {detail}",
                    self.last_state()
                )));
            }
            match self.poll_once() {
                Ok(Phase::Running) | Ok(Phase::Wait) => {
                    backoff = self.interval;
                }
                Ok(Phase::Done) => {
                    return Ok(TurnResult {
                        turn_id: client_message_id.to_string(),
                        status: "completed".into(),
                        text: self.turn_text(),
                        stop_reason: Some("finished".into()),
                        error: None,
                    });
                }
                Ok(Phase::Failed) => {
                    let text = self.turn_text();
                    return Ok(TurnResult {
                        turn_id: client_message_id.to_string(),
                        status: "failed".into(),
                        text,
                        stop_reason: Some("error".into()),
                        error: Some(self.last_state()),
                    });
                }
                Ok(Phase::Interrupted) => return Ok(self.interrupted(client_message_id)),
                Err(Error::Provider(msg)) => return Ok(self.failed_turn(client_message_id, msg)),
                Err(Error::OutcomeUnknown(_)) => {
                    let delay = backoff;
                    backoff = (backoff * 2).min(Duration::from_secs(5));
                    if self.pause(delay) {
                        return Ok(self.interrupted(client_message_id));
                    }
                    continue;
                }
                Err(err) => return Err(err),
            }
            if self.wait_interval() {
                return Ok(self.interrupted(client_message_id));
            }
        }
    }

    fn poll_interval(&self) -> Duration {
        self.interval
    }

    fn recover_budget(&self) -> Duration {
        self.recover_budget
    }

    fn poll_settled(&self) -> Result<SettledPoll> {
        if self.released() {
            return Ok(SettledPoll::Ready(self.interrupted("cloud-recover")));
        }
        match self.poll_once() {
            Ok(Phase::Done) => Ok(SettledPoll::Ready(TurnResult {
                turn_id: "cloud-recover".into(),
                status: "completed".into(),
                text: self.turn_text(),
                stop_reason: Some("finished".into()),
                error: None,
            })),
            Ok(Phase::Failed) => Ok(SettledPoll::Ready(TurnResult {
                turn_id: "cloud-recover".into(),
                status: "failed".into(),
                text: self.turn_text(),
                stop_reason: Some("error".into()),
                error: Some(self.last_state()),
            })),
            Ok(Phase::Interrupted) => Ok(SettledPoll::Ready(self.interrupted("cloud-recover"))),
            Ok(Phase::Running) | Ok(Phase::Wait) => Ok(SettledPoll::Pending { transient: false }),
            Err(Error::OutcomeUnknown(_)) => Ok(SettledPoll::Pending { transient: true }),
            Err(Error::Provider(msg)) => {
                Ok(SettledPoll::Ready(self.failed_turn("cloud-recover", msg)))
            }
            Err(err) => Err(err),
        }
    }

    fn respond(&self, _request_id: &Value, result: Value) -> Result<()> {
        let text = result
            .get("message")
            .and_then(Value::as_str)
            .or_else(|| result.get("text").and_then(Value::as_str))
            .or_else(|| result.as_str())
            .filter(|t| !t.trim().is_empty())
            .ok_or_else(|| Error::rejected("devin cloud respond needs a message string"))?;
        self.post_message(text)
    }

    fn interrupt(&self) {
        self.release.store(true, Ordering::SeqCst);
        self.delete_session();
    }

    fn release_for_stop(&self) {
        self.release.store(true, Ordering::SeqCst);
    }

    fn disconnected(&self) -> bool {
        false
    }

    fn close(&self) {
        self.release.store(true, Ordering::SeqCst);
        self.archive_session();
    }

    fn detach(&self) {
        // Daemon shutdown must not archive or delete: the session id
        // stays on the agent row and the next open adopts it.
        self.release.store(true, Ordering::SeqCst);
    }

    fn quota_snapshot(&self) -> Option<Value> {
        let st = self.session.lock().unwrap();
        st.id.as_ref()?;
        let mut data = Map::new();
        if !st.org.is_empty() {
            data.insert("accountId".into(), json!(st.org));
        }
        if let Some(n) = st.acus {
            data.insert("acus_consumed".into(), json!(n));
        }
        if let Some(n) = st.limit {
            data.insert("max_acu_limit".into(), json!(n));
        }
        Some(json!({
            "source": "devin/session",
            "state": "available",
            "data": Value::Object(data),
        }))
    }
}

#[cfg(test)]
mod tests;
