use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::super::caller_rule::AgentCaller;
use super::super::{optional_str, Shared, DAEMON_ALIAS};
use super::{
    clip, now_epoch, preferred, resolve_provider, MASTER_IDENTITY_LOCK, QUESTION_GRACE_SECS,
};
use crate::client;
use crate::error::{Error, Result};
use crate::issue::{self, task_report};
use crate::master::{self, ALIAS};
use crate::store;

/// Most reports one router pass queues to the master; the rest wait for
/// the next pass and are counted as the routing backlog.
const ROUTES_PER_PASS: usize = 5;
/// Body bytes a routed report carries; the file keeps the rest.
const ROUTED_BODY_MAX: usize = 6_000;
/// Briefing bytes the bootstrap message inlines; a larger briefing is
/// referenced by path.
const BOOTSTRAP_INLINE_MAX: usize = 40_000;

fn short_hash(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl Shared {
    /// `master_start` — operator only. Installs any missing default agent
    /// file, refuses files changed around the writer, then registers the
    /// one `master` agent — managed Claude, in an empty working dir under
    /// the state dir — and queues its bootstrap: the briefing built from
    /// IDENTITY.md + SOUL.md + AGENT.md. Its thread starts here, so reports
    /// routed to it land in the chat.
    pub(in super::super) fn rpc_master_start(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection("master start", params, peer_pid)?;
        if let Some(agent) = self.store.agent_opt(ALIAS)? {
            return Err(Error::invalid(
                "master_exists",
                format!(
                    "the master is already registered ({} {}, {}) — one per install; \
                     `cadence agent resume master`, or stop and remove it first",
                    agent.provider, agent.endpoint_kind, agent.state
                ),
            ));
        }
        let pm = self.pm()?;
        // Files edited around the writer refuse BEFORE anything is
        // installed or registered — a refusal writes nothing.
        {
            let _guard = MASTER_IDENTITY_LOCK
                .lock()
                .map_err(|_| Error::internal("master identity lock poisoned"))?;
            master::verify(
                &self.state_dir,
                ALIAS,
                &master::read_files(&pm.dir, ALIAS, false)?,
            )?;
        }
        // `claude` and `pi` (CAD-322) — a Codex master still waits for a
        // read-only sandbox with its writes through daemon verbs.
        let requested = optional_str(params, "provider");
        if let Some(p) = requested.filter(|p| !master::PROVIDERS.contains(p)) {
            return Err(Error::invalid(
                "master_provider",
                format!(
                    "the master runs on {} only for now, not '{p}': a {p} master needs a \
                     read-only sandbox with its writes going through daemon verbs (follow-up)",
                    master::PROVIDERS.join(" or ")
                ),
            ));
        }
        // CAD-439: the master runs confined. On a host that cannot, it
        // starts only with the operator's explicit `--unconfined`; that
        // flag is refused where confinement works. Both refuse before
        // anything is installed or registered.
        let unconfined = params
            .get("unconfined")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let copy = params
            .get("copy_login")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if copy && unconfined {
            return Err(Error::invalid(
                "master_copy_login",
                "--copy-login is for a confined master's own config dir; an unconfined \
                 master uses the operator's Claude config as it is",
            ));
        }
        match (
            master::confinement_available(&self.provider_env),
            unconfined,
        ) {
            (Ok(()), false) | (Err(_), true) => {}
            (Ok(()), true) => {
                return Err(Error::invalid(
                    "master_unconfined",
                    "this host can confine the master (Landlock); --unconfined is only for \
                     hosts without it",
                ))
            }
            (Err(e), false) => {
                return Err(Error::invalid(
                    "master_unconfined",
                    format!(
                        "{e}. The master cannot be confined on this host, so it is not \
                         started. `cadence master start --unconfined` starts it without the \
                         sandbox — it can then read and write your files (ssh keys, forge \
                         logins, every repo)"
                    ),
                ))
            }
        }
        let (installed, files) = {
            let _guard = MASTER_IDENTITY_LOCK
                .lock()
                .map_err(|_| Error::internal("master identity lock poisoned"))?;
            let installed = master::install_defaults(&pm, "operator")?;
            let files = master::read_files(&pm.dir, ALIAS, true)?;
            master::verify(&self.state_dir, ALIAS, &files)?;
            (installed, files)
        };
        let agent_md = files
            .iter()
            .find(|(n, _)| n == "AGENT.md")
            .map(|(_, t)| t.as_str())
            .unwrap_or_default();
        // The provider launched: an explicit `--provider` wins; a bare
        // `master start` resolves AGENT.md's `preferred.provider` (then
        // its `fallbacks`), falling back to the first provider the
        // daemon accepts when none of the configured ones is usable
        // (CAD-322 round 2, I2).
        let prefs = preferred(agent_md);
        let provider = resolve_provider(requested, &prefs);
        let choice = prefs.iter().find(|c| c.0 == provider);
        let model = optional_str(params, "model")
            .map(str::to_string)
            .or_else(|| choice.as_ref().and_then(|c| c.1.clone()));
        // CAD-559: a pi master always launches on an explicit allowlisted
        // model — `--model`, then AGENT.md's `preferred`, then
        // `[pi].models.default.master`, else refuse; Pi's own fallback
        // is never used. Whatever wins must be on `[pi].models.allow`.
        let mut pi_selection = None;
        let model = if crate::adapter::registry::pi_family_provider(&provider) {
            let policy = self.stored_pi_policy()?;
            let chosen = model.as_deref();
            let (resolved, fallback) =
                crate::pi_policy::resolve_model_with_source(policy.as_ref(), "master", chosen)?;
            if chosen.is_none() {
                // pm.yaml's role default filled the slot — `register_agent`
                // will label it `explicit`, so restamp the real
                // provenance after the row lands.
                pi_selection = Some(if fallback {
                    crate::model_defaults::platform_default_selection("master", &resolved)
                } else {
                    crate::model_defaults::pi_policy_default_selection("master", &resolved)
                });
            }
            Some(resolved)
        } else {
            model
        };
        let effort = optional_str(params, "effort")
            .map(str::to_string)
            .or_else(|| choice.as_ref().and_then(|c| c.2.clone()));
        let mut launch = serde_json::Map::new();
        if let Some(m) = &model {
            launch.insert("model".into(), json!(m));
        }
        if let Some(e) = &effort {
            launch.insert("effort".into(), json!(e));
        }
        if unconfined {
            launch.insert("unconfined".into(), json!(true));
        }
        let launch = Value::Object(launch);
        crate::adapter::registry::validate_launch_params(&provider, "managed", &launch)?;
        let briefing = compose_master_briefing(&pm.dir, &files);
        let file = client::briefing_path(&self.state_dir, &Value::Null, ALIAS);
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&file, &briefing)?;
        // An empty working dir the daemon owns — never the tracker or a
        // repo, where any agent can plant CLAUDE.md, hooks or settings.
        let cwd = master::workdir(&self.state_dir);
        std::fs::create_dir_all(&cwd)?;
        // Confined, the master's CLI has its own config dir (CAD-439
        // review, I1) and, by default, its own separate login: nothing is
        // copied unless the operator asks (`--copy-login`). Unconfined,
        // it keeps the operator's config.
        let login = if unconfined {
            None
        } else if copy {
            let operator = master::operator_provider_config(
                &provider,
                self.provider_env
                    .var(crate::master::provider_config_env(&provider)),
                self.provider_env.var("HOME"),
            );
            Some(match operator {
                Some(dir) => master::copy_login_for(&provider, &self.state_dir, &dir)?,
                None => master::ensure_config_dir_for(&provider, &self.state_dir)?,
            })
        } else {
            Some(master::ensure_config_dir_for(&provider, &self.state_dir)?)
        };
        let login_command = (login == Some(master::Login::None))
            .then(|| master::login_command_for(&provider, &self.state_dir));
        self.store.register_agent(&store::NewAgent {
            alias: ALIAS,
            provider: &provider,
            endpoint_kind: "managed",
            role: "worker",
            cwd: &cwd.canonicalize()?.to_string_lossy(),
            sandbox: "read-only",
            instructions: Some(&briefing),
            params: Some(&launch.to_string()),
            team_role: None,
            model_policy: None,
        })?;
        // CAD-559: pm.yaml's `[pi].models.default.master` filled the
        // model — restamp the honest provenance (`register_agent`
        // derived `explicit` from the merged params).
        if let Some(selection) = &pi_selection {
            self.store.set_model_selection(ALIAS, selection)?;
        }
        let thread = self.store.ensure_thread(ALIAS)?;
        if let Err(e) = self.launch_actor(ALIAS) {
            // No half-started master: the row goes with its launch.
            let _ = self.store.remove_agent(
                ALIAS,
                true,
                &super::super::caller_audit(&AgentCaller::Operator),
            );
            return Err(e);
        }
        let body = if briefing.len() <= BOOTSTRAP_INLINE_MAX {
            format!(
                "Cadence bootstrap: you are 'master', the operator's company assistant. \
                 Your briefing follows (also on disk at {}). Reply to the operator in this \
                 thread; your reply text is what they read.\n\n{briefing}",
                file.display()
            )
        } else {
            format!(
                "Cadence bootstrap: you are 'master', the operator's company assistant. \
                 Your briefing is on disk at {} and too long to inline; ask the operator \
                 to shorten IDENTITY.md/SOUL.md/AGENT.md. Reply to the operator in this thread.",
                file.display()
            )
        };
        self.send_as(
            &json!({"alias": ALIAS, "text": body, "message": "bootstrap-master",
                    "source": "bootstrap"}),
            &|_| Ok(store::Sender::Unattributed),
        )?;
        let _ = self.store.event_public(
            DAEMON_ALIAS,
            "master_started",
            json!({"provider": &provider, "model": model, "installed": installed,
                   "confined": !unconfined,
                   "login": login.map(master::Login::as_str)}),
        );
        if login == Some(master::Login::Copied) {
            let _ = self.store.event_public(
                ALIAS,
                "master_login_copied",
                json!({"by": "operator", "provider": &provider,
                       "to": master::provider_config_dir(&provider, &self.state_dir)}),
            );
        }
        if unconfined {
            let _ = self.store.event_public(
                ALIAS,
                "master_started_unconfined",
                json!({"by": "operator", "reason": "no filesystem sandbox on this host"}),
            );
        }
        self.wake();
        Ok(json!({
            "confined": !unconfined,
            "login": login.map(master::Login::as_str),
            "login_command": login_command,
            "warning": unconfined.then_some(master::UNCONFINED_WARNING),
            "alias": ALIAS,
            "provider": provider,
            "endpoint_kind": "managed",
            "model": model,
            "effort": effort,
            "state": "starting",
            "installed": installed,
            "agent_dir": master::agent_dir(&pm.dir, ALIAS),
            "cwd": cwd,
            "briefing": file,
            "thread": thread.to_json(),
        }))
    }

    /// `master_summary` — the "since you left" summary (`since`: epoch,
    /// ISO or a look-back like `24h`). `post` appends it to the master's
    /// thread as a system entry: only the master or the proven operator
    /// posts.
    pub(in super::super) fn rpc_master_summary(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        let since = match params.get("since") {
            Some(Value::Number(n)) => n
                .as_i64()
                .ok_or_else(|| Error::rejected("'since' must be whole seconds"))?,
            Some(Value::String(s)) => issue::summary::parse_since(s, now_epoch())?,
            _ => return Err(Error::rejected("Missing 'since'")),
        };
        let post = params.get("post").and_then(Value::as_bool).unwrap_or(false);
        if post {
            if !self.master_exists() {
                return Err(Error::rejected(
                    "no master to post to — `cadence master start` first",
                ));
            }
            self.master_or_operator(params, peer_pid, "posting into the master's thread")?;
        }
        let pm = self.pm()?;
        let mut actor = self.policy_actor(peer_pid, "master_summary")?;
        if let Some(claim) = params.get("read_as") {
            if actor != "operator" {
                return Err(Error::rejected(
                    "master_summary refused: only the operator may relay a read identity",
                ));
            }
            let claim = claim
                .as_str()
                .filter(|claim| crate::project_policy::caller_of(claim).is_some())
                .ok_or_else(|| Error::rejected("master_summary refused: invalid read identity"))?;
            actor = claim.to_string();
        }
        let escalated = master::escalations(&self.state_dir);
        let readable = crate::project_policy::readable(&pm, &actor);
        let mut out = issue::summary::since(&pm, since, &escalated, Some(&readable))?;
        if crate::project_policy::reads_every_project(&pm, &actor) {
            out["routing_backlog"] = json!(self.router_backlog.load(Ordering::SeqCst));
        }
        if post {
            self.store.ensure_thread(ALIAS)?;
            let seq = self.store.thread_append(
                ALIAS,
                store::NewEntry {
                    role: store::ROLE_SYSTEM,
                    kind: store::KIND_MESSAGE,
                    text: out["text"].as_str().unwrap_or_default(),
                    payload: Some(json!({"event": "since_summary", "since": out["since"]})),
                    message_id: None,
                },
            )?;
            out["posted"] = json!(seq);
            self.wake();
        }
        Ok(out)
    }

    /// `reports_changed` — the operator's hint that a report was filed;
    /// the router scans at once instead of at its next period. Anyone
    /// else waits for the period.
    pub(in super::super) fn rpc_reports_changed(&self, peer_pid: u32) -> Result<Value> {
        self.proven_operator("reports changed", peer_pid)?;
        self.reports_dirty.store(true, Ordering::SeqCst);
        Ok(json!({"ok": true}))
    }

    /// The report router's thread: a scan every period, or at once after
    /// an operator's `reports_changed`.
    pub(in super::super) fn run_report_router(self: &Arc<Self>) {
        let Some(every) = self.router_every else {
            return;
        };
        let mut next = Instant::now();
        while !self.closing.load(Ordering::SeqCst) {
            if self.reports_dirty.swap(false, Ordering::SeqCst) || Instant::now() >= next {
                if let Err(e) = self.route_reports() {
                    tracing::debug!("report router: {e}");
                }
                if let Err(e) = self.route_delivery() {
                    tracing::debug!("delivery router: {e}");
                }
                if let Err(e) = self.route_wakes() {
                    tracing::debug!("master wakes: {e}");
                }
                if let Err(e) = self.route_ideas() {
                    tracing::debug!("idea pipeline: {e}");
                }
                next = Instant::now() + every;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }

    /// One router pass (CAD-339). With a master registered:
    ///
    /// - every `done` / `blocked` report filed after the master started
    ///   (and not by it) → one message to the master, so it lands in the
    ///   master's thread and the master can dispatch what is next;
    /// - every open, unescalated question older than `[host]
    ///   question_escalate_after_secs` (default 900 — the window a PM has
    ///   to answer), including questions open before the master started
    ///   → one message with the question and how to answer or escalate.
    ///
    /// Each routes once (the message id is derived from the report path).
    /// At most [`ROUTES_PER_PASS`] are queued per pass — one master turn
    /// each; the rest wait and are counted in `router_backlog`.
    pub(in super::super) fn route_reports(self: &Arc<Self>) -> Result<usize> {
        let Some(master_row) = self.store.agent_opt(ALIAS)? else {
            return Ok(0);
        };
        let pm_dir = self.pm_dir()?;
        if !pm_dir.join("pm.yaml").is_file() {
            return Ok(0);
        }
        let grace = crate::doctor::host::read_host_overrides(&pm_dir)
            .ok()
            .flatten()
            .and_then(|o| o.question_escalate_after_secs)
            .unwrap_or(QUESTION_GRACE_SECS) as i64;
        let baseline = master_row.created.floor() as i64;
        let escalated = master::escalations(&self.state_dir);
        let now = now_epoch();
        let mut due: Vec<(String, String, Value)> = Vec::new();
        for project in issue::project::list(&pm_dir)? {
            let Ok(entries) = std::fs::read_dir(pm_dir.join(&project.key)) else {
                continue;
            };
            for entry in entries.flatten() {
                let id = entry.file_name().to_string_lossy().to_string();
                let dir = entry.path();
                if !issue::model::valid_id(&id)
                    || !issue::board::is_real_dir(&dir)
                    || task_report::names(&dir).is_empty()
                {
                    continue;
                }
                for row in task_report::list(&dir, &id) {
                    if !row["error"].is_null() || row["agent"].as_str() == Some(ALIAS) {
                        continue;
                    }
                    let Some(at) = row["at"].as_str().and_then(issue::time::parse_iso) else {
                        continue;
                    };
                    let name = row["name"].as_str().unwrap_or_default();
                    let route = match row["kind"].as_str() {
                        // A verdict reaches the master only from
                        // `report_verdict` (CAD-431) — a planted file
                        // under reports/ routes nowhere.
                        Some("done" | "blocked") => at >= baseline,
                        Some("question") => {
                            row["open"] == true
                                && !escalated.contains_key(&format!("{id}/{name}"))
                                && now - at >= grace
                        }
                        _ => false,
                    };
                    if route
                        && self
                            .store
                            .message(&route_id(&project.key, &id, &row))?
                            .is_none()
                    {
                        due.push((project.key.clone(), id.clone(), row));
                    }
                }
            }
        }
        // Oldest first, then a bounded batch.
        due.sort_by(|a, b| a.2["at"].as_str().cmp(&b.2["at"].as_str()));
        let mut routed = 0;
        for (project, id, row) in due.iter().take(ROUTES_PER_PASS) {
            if self.route_one(project, id, row)? {
                routed += 1;
            }
        }
        self.router_backlog
            .store(due.len().saturating_sub(routed), Ordering::SeqCst);
        Ok(routed)
    }

    /// Queue one routed report to the master; `false` when it was
    /// already routed.
    fn route_one(self: &Arc<Self>, project: &str, id: &str, row: &Value) -> Result<bool> {
        let name = row["name"].as_str().unwrap_or_default();
        let kind = row["kind"].as_str().unwrap_or_default();
        let agent = row["agent"].as_str().unwrap_or_default();
        let at = row["at"].as_str().unwrap_or_default();
        let path = format!("{project}/{id}/{}/{name}", task_report::DIR);
        let mid = route_id(project, id, row);
        if self.store.message(&mid)?.is_some() {
            return Ok(false);
        }
        let body = clip(
            row["body"].as_str().unwrap_or_default().trim(),
            ROUTED_BODY_MAX,
        );
        let text = if kind == "question" {
            let options = row["options"]
                .as_array()
                .map(|o| {
                    o.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" | ")
                })
                .unwrap_or_default();
            format!(
                "[question] {id} from {agent}, open since {at} — no PM answered it.\n\
                 Report: {path}\nImpact: {}\nOptions: {options}\n\n{body}\n\n\
                 Answer it: `cadence report file --task {id} --kind answer` with frontmatter \
                 `answers: {name}`. If the ticket, the plan and the operator's words do not \
                 settle it: write a one-paragraph summary into master/tmp, then \
                 `cadence master escalate {id} {name} --file <that path>` — the operator \
                 then sees it in Needs-you.",
                row["impact"].as_str().unwrap_or_default()
            )
        } else {
            format!("[report] {id} {kind} by {agent} at {at}\nReport: {path}\n\n{body}")
        };
        self.send_as(
            &json!({"alias": ALIAS, "text": text, "message": mid, "source": "report"}),
            &|_| Ok(store::Sender::Unattributed),
        )?;
        let _ = self.store.event_public(
            ALIAS,
            "report_routed",
            json!({"issue": id, "report": name, "kind": kind, "message": mid}),
        );
        Ok(true)
    }
}

/// The message id a routed report is queued under — one per report file.
pub(in super::super) fn route_id(project: &str, id: &str, row: &Value) -> String {
    let name = row["name"].as_str().unwrap_or_default();
    let what = if row["kind"] == "question" {
        "question"
    } else {
        "report"
    };
    let path = format!("{project}/{id}/{}/{name}", task_report::DIR);
    format!("{what}-{}", short_hash(&path))
}

pub(super) fn compose_master_briefing(
    pm_dir: &std::path::Path,
    files: &[(String, String)],
) -> String {
    let company = crate::home::vault_for(pm_dir)
        .ok()
        .and_then(|vault| super::super::bootstrap_files::read_company_context(&vault).ok());
    master::compose_with_company(
        files,
        company.as_ref().and_then(|c| c.company_summary.as_deref()),
        company.as_ref().and_then(|c| c.company_soul.as_deref()),
    )
}
