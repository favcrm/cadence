use super::*;

impl Store {
    /// Explicit removal of a dead agent: the registry row plus the
    /// history no job needs drop in one transaction (see
    /// [`Store::prune_agent_history`]). A live endpoint refuses — `agent
    /// stop` first — as does any state that could still own or start a
    /// turn. Open work also refuses, naming it: a message not yet
    /// completed/failed/interrupted/cancelled, or a non-terminal task
    /// assigned to the alias (CAD-284). `force` overrides that check
    /// only, through the normal finish paths (CAD-304 S2): a
    /// queued/submitting message is cancelled like `message cancel`
    /// (a `cancelled` notice to its `reply_to`), a running one finishes
    /// `interrupted` like any interrupted turn (`turn_finished`, the
    /// result routed to its `reply_to`). The removed alias's own stream
    /// is then pruned with the rest of its unscoped history, so the
    /// durable trace is the `reply_to` delivery plus one
    /// `agent_remove_forced` event on the daemon stream naming what was
    /// overridden and who was notified. An `unknown` message refuses
    /// even `force` until it is reconciled (CAD-304 S1), so removal
    /// never deletes an unknown row and never leaves one behind to fence
    /// a re-registered alias. `by` (`{"by", "by_kind"}`, the daemon's
    /// derived caller) stamps the `agent_removed` event every removal
    /// records on the daemon stream. Callers must hold the lifecycle
    /// check (the daemon rejects removal of an owned alias before
    /// reaching here). Returns the `reply_to` aliases a forced finish
    /// notified — the caller wakes them.
    pub fn remove_agent(&self, alias: &str, force: bool, by: &Value) -> Result<Vec<String>> {
        self.remove_agent_with(alias, force, by, false)
    }

    /// CAD-804: a gc sweep's removal. Same row/history removal and caller
    /// audit as [`Store::remove_agent`], but the shared gc predicate is
    /// re-checked inside the same transaction, so an agent resumed, kept
    /// or given work after the candidate snapshot is never deleted.
    pub fn gc_remove_agent(&self, alias: &str, by: &Value) -> Result<Vec<String>> {
        self.remove_agent_with(alias, false, by, true)
    }

    fn remove_agent_with(
        &self,
        alias: &str,
        force: bool,
        by: &Value,
        gc: bool,
    ) -> Result<Vec<String>> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let agent = self.agent_in(&tx, alias)?;
            // P-DEL-a: an archived row refuses every delete, `force`
            // included. This check runs before any prune.
            if agent.archived_at.is_some() {
                return Err(Error::rejected("archived"));
            }
            if gc {
                let open_messages: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM messages WHERE alias=? AND source != 'topic_notice'
                         AND state NOT IN ('completed','failed','interrupted','cancelled')",
                    [alias],
                    |r| r.get(0),
                )?;
                if !Self::gc_eligible(&agent, open_messages) {
                    return Err(Error::rejected(format!(
                        "Agent '{alias}' is no longer a gc candidate — it was resumed, \
                         kept or given work"
                    )));
                }
            }
            // Inbox rows own no process or pane — their pseudo-endpoint is
            // permanent, so neither gate applies to them.
            if registry::has_actor(&agent.provider, &agent.endpoint_kind) {
                if agent.endpoint.is_some() {
                    return Err(Error::rejected(format!(
                        "Agent '{alias}' still has a live endpoint — \
                                 run `cadence agent stop {alias}` first"
                    )));
                }
                if !matches!(agent.state.as_str(), "stopped" | "attention" | "offline") {
                    return Err(Error::rejected(format!(
                        "Agent '{alias}' is {} — only stopped, attention or offline \
                                 agents without an endpoint can be removed",
                        agent.state
                    )));
                }
            }
            // A topic notice is turnless: it is never execution debt, so it
            // neither blocks removal nor counts as open work (CAD-818).
            let open: Vec<Message> = tx
                .query_vec(
                    "SELECT * FROM messages WHERE alias=? AND source != 'topic_notice' AND state NOT IN
                             ('completed','failed','interrupted','cancelled') ORDER BY seq",
                    [alias],
                    row_message,
                )
                .map(|rows| rows.into_iter().map(Ok::<_, rusqlite::Error>))?
                .collect::<rusqlite::Result<_>>()?;
            let open_messages: Vec<(String, String)> = open
                .iter()
                .map(|m| (m.id.clone(), m.state.clone()))
                .collect();
            let open_tasks: Vec<(String, String)> = tx
                .query_vec(
                    "SELECT id,state FROM tasks WHERE assignee=? AND state NOT IN
                             ('verified','done','cancelled','failed') ORDER BY created",
                    [alias],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map(|rows| rows.into_iter().map(Ok::<_, rusqlite::Error>))?
                .collect::<rusqlite::Result<_>>()?;
            let agent = self.agent_in(&tx, alias)?;
            if agent.provider == "sandbox" && agent.endpoint_kind == "sandbox" {
                let active: Vec<&Message> = open
                    .iter()
                    .filter(|m| {
                        m.source == "job_dispatch"
                            && matches!(m.state.as_str(), "queued" | "running" | "unknown")
                    })
                    .collect();
                if !active.is_empty() {
                    return Err(Error::rejected(format!(
                        "Agent '{alias}' has an active cloud dispatch ({}) — run \
                         `cadence agent stop {alias}` and reconcile the remote before \
                         removing the agent, even with --force",
                        active
                            .iter()
                            .map(|m| format!("{} ({})", m.id, m.state))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )));
                }
            }
            let mut notify: Vec<String> = Vec::new();
            if !open_messages.is_empty() || !open_tasks.is_empty() {
                let named = |kind: &str, rows: &[(String, String)]| {
                    rows.iter()
                        .map(|(id, state)| format!("{kind} {id} ({state})"))
                        .collect::<Vec<_>>()
                };
                let work = [named("message", &open_messages), named("task", &open_tasks)].concat();
                if !force {
                    return Err(Error::rejected(format!(
                        "Agent '{alias}' still has open work: {} — finish, cancel \
                                 or reassign it, or pass --force to remove anyway",
                        work.join(", ")
                    )));
                }
                // An `unknown` outcome is never decided or discarded here:
                // closing it would claim an outcome nobody learned, keeping
                // it would fence a re-registered alias, deleting it would
                // lose the evidence (CAD-284/CAD-304 S1). Reconcile first.
                let unknown: Vec<&Message> = open.iter().filter(|m| m.state == "unknown").collect();
                if let Some(first) = unknown.first() {
                    // `agent unfence` reconciles only fencing unknowns — an
                    // unconfirmed nudge is closed by `message reconcile` alone.
                    let unfence = if unknown.iter().any(|m| m.source != "nudge") {
                        format!(" or `cadence agent unfence {alias} --no-resume`")
                    } else {
                        String::new()
                    };
                    return Err(Error::rejected(format!(
                        "--force cannot remove '{alias}' while message(s) {} are \
                                 unknown — reconcile the outcome first: `cadence message \
                                 reconcile {} --status interrupted|completed|failed`{unfence}",
                        unknown
                            .iter()
                            .map(|m| m.id.as_str())
                            .collect::<Vec<_>>()
                            .join(", "),
                        first.id
                    )));
                }
                let error = format!("agent '{alias}' removed with --force");
                // Non-terminal tasks are unassigned — state, revision,
                // kickoff and history kept — so a later agent registered
                // under this alias never inherits them (CAD-304 S4), and the
                // job's PM hears which to reassign (review round-2 ruling).
                let mut unassigned: Vec<String> = Vec::new();
                for (task_id, _) in &open_tasks {
                    let task = self.task_in(&tx, task_id)?;
                    let job = self.job_in(&tx, &task.job_id)?;
                    tx.execute(
                        "UPDATE tasks SET assignee=NULL,updated=? WHERE id=?",
                        params![now(), task.id],
                    )?;
                    Self::event_scoped(
                        &tx,
                        &job.pm_alias,
                        "task_unassigned",
                        json!({"task": task.id, "job": job.id, "state": task.state,
                                       "revision": task.revision, "from": alias,
                                       "reason": error, "by": by["by"]}),
                        Some(&job.id),
                        Some(&task.id),
                    )?;
                    let told = self.route_job_event(
                        &tx,
                        &job,
                        &task,
                        &task.state,
                        &format!("unassigned:{alias}"),
                        &format!(
                            "task {} ({}) is unassigned: its assignee '{alias}' was \
                                     removed with --force. Reassign it with `cadence job \
                                     dispatch {} --to <worker>`.",
                            task.id, task.state, task.id
                        ),
                    )?;
                    if told && !notify.contains(&job.pm_alias) {
                        notify.push(job.pm_alias.clone());
                    }
                    unassigned.push(task.id.clone());
                }
                for message in &open {
                    let told = if message.state == "running" {
                        let result = json!({"status": "interrupted", "text": "",
                                                    "error": error, "via": "agent_remove_forced",
                                                    "by": by["by"]});
                        self.finish_in(&tx, message, "interrupted", &result, Some(&error))?
                    } else {
                        // queued / submitting: never delivered to a live
                        // actor (the endpoint is gone), so cancelled —
                        // `message cancel`'s write, event and notice.
                        let result = json!({"status": "cancelled", "via": "agent_remove_forced",
                                                    "by": by["by"], "reason": error});
                        tx.execute(
                            "UPDATE messages SET state='cancelled',result=?,error=?,completed=?
                                     WHERE id=?",
                            params![result.to_string(), error, now(), message.id],
                        )?;
                        Self::event(
                            &tx,
                            alias,
                            "cancelled",
                            json!({"message": message.id, "by": by["by"], "reason": error}),
                        )?;
                        self.route_notice(&tx, message, "cancelled", &result)?
                    };
                    // Only recipients a notice actually reached — a
                    // dedupe hit or a `handoff_unresolved` is not notified.
                    if let (true, Some(reply_to)) = (told, &message.reply_to) {
                        if !notify.contains(reply_to) {
                            notify.push(reply_to.clone());
                        }
                    }
                }
                Self::event(
                    &tx,
                    Self::DAEMON_STREAM,
                    "agent_remove_forced",
                    json!({"alias": alias, "messages": open_messages, "tasks": open_tasks,
                                   "unassigned": unassigned, "notified": notify,
                                   "by": by["by"], "by_kind": by["by_kind"]}),
                )?;
            }
            Self::cancel_queued_topic_notices(&tx, alias)?;
            Self::prune_agent_history(&tx, alias)?;
            tx.execute("DELETE FROM agents WHERE alias=?", [alias])?;
            Self::event(
                &tx,
                Self::DAEMON_STREAM,
                "agent_removed",
                json!({"alias": alias, "force": force,
                               "by": by["by"], "by_kind": by["by_kind"]}),
            )?;
            Ok(notify)
        })
    }

    /// CAD-818: a removed alias's still-queued topic notices are cancelled
    /// in the removal transaction. They were never made available, and a
    /// re-registered alias (a new uid) must never claim its predecessor's
    /// notice. Available and refused notices are history and stay as-is.
    fn cancel_queued_topic_notices(tx: &impl StoreConn, alias: &str) -> Result<()> {
        tx.execute(
            "UPDATE messages SET state='cancelled',result=?,completed=?
                     WHERE alias=? AND source='topic_notice' AND state='queued'",
            params![
                json!({"status": "cancelled", "via": "topic_notice", "reason": "agent_removed"})
                    .to_string(),
                now(),
                alias
            ],
        )?;
        Ok(())
    }

    /// Drops a removed alias's event history except job-scoped events
    /// (CAD-284). CAD-819: message rows are KEPT. The participant is keyed
    /// by its uid, so the conversation survives `agent rm` and renders as
    /// "<alias> (removed)"; a re-registered alias gets a new uid and starts
    /// with no history.
    fn prune_agent_history(tx: &impl StoreConn, alias: &str) -> Result<()> {
        tx.execute(
            "DELETE FROM events WHERE alias=? AND job_id IS NULL",
            [alias],
        )?;
        // CAD-319: the chat is archived, not deleted, and never inherited.
        Self::thread_detach_in(tx, alias)?;
        Ok(())
    }

    /// CAD-804: the one row rule every agent-gc path applies — no live
    /// endpoint, a terminal lifecycle state, not enabled, not explicitly
    /// kept, and no open or unknown message. The caller's `older_than`
    /// window is applied by the query/removal, not here.
    pub fn gc_eligible(agent: &Agent, open_messages: i64) -> bool {
        agent.endpoint.is_none()
            && matches!(agent.state.as_str(), "attention" | "stopped")
            && !agent.enabled
            && !agent.gc_keep
            && agent.archived_at.is_none()
            && open_messages == 0
    }

    /// CAD-804: every dead row inside the caller's age window, with the
    /// open-message count and age the shared predicate and the plan need.
    /// Disabled/enabled and `gc_keep` rows are included; callers classify
    /// them through [`Store::gc_eligible`] so the manual sweep, the plan
    /// and the timer can never drift.
    pub fn gc_rows(&self, older_than: Option<f64>) -> Result<Vec<GcRow>> {
        let cutoff = older_than.map(|age| now() - age).unwrap_or(f64::MAX);
        self.read_tx(|conn| {
            let stmt_sql = "SELECT a.*,
                (SELECT COUNT(*) FROM messages m WHERE m.alias=a.alias
                   AND m.source != 'topic_notice'
                   AND m.state NOT IN ('completed','failed','interrupted','cancelled'))
                  AS open_messages
                FROM agents a WHERE a.endpoint IS NULL
                  AND a.state IN ('attention','stopped') AND a.updated < ?";
            let at = now();
            let rows = conn
                .query_vec(stmt_sql, params![cutoff], |row| {
                    let agent = row_agent(row)?;
                    Ok(GcRow {
                        age_secs: at - agent.updated,
                        open_messages: row.get("open_messages")?,
                        agent,
                    })
                })
                .map(|rows| rows.into_iter().map(Ok::<_, rusqlite::Error>))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// Agents eligible for an explicit `agent gc` sweep, through the one
    /// shared predicate. `agent gc` and the daemon's agent-gc timer
    /// (CAD-199, off unless `[host] agent_gc_older_than_secs` is set)
    /// both start here; the timer additionally skips a live pty pane.
    pub fn gc_candidates(&self, older_than: Option<f64>) -> Result<Vec<Agent>> {
        Ok(self
            .gc_rows(older_than)?
            .into_iter()
            .filter(GcRow::eligible)
            .map(|row| row.agent)
            .collect())
    }

    fn archive_plan_in(&self, conn: &impl StoreConn, alias: &str) -> Result<ArchivePlan> {
        let agent = self.agent_in(conn, alias)?;
        let open_messages: Vec<(String, String)> = conn.query_vec(
            "SELECT id,state FROM messages WHERE alias=? AND source != 'topic_notice'
               AND state NOT IN ('completed','failed','interrupted','cancelled')
             ORDER BY id",
            [alias],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let open_tasks: Vec<String> = conn.query_vec(
            "SELECT id FROM tasks WHERE assignee=? AND state NOT IN
               ('verified','done','cancelled','failed') ORDER BY id",
            [alias],
            |r| r.get(0),
        )?;
        let mut reasons = Vec::new();
        if agent.archived_at.is_some() {
            reasons.push("already_archived".to_string());
        }
        if agent.state != "stopped" {
            reasons.push(format!("not_stopped:{}", agent.state));
        }
        if agent.endpoint.is_some() {
            reasons.push("has_endpoint".to_string());
        }
        if agent.enabled {
            reasons.push("enabled".to_string());
        }
        if agent.gc_keep {
            reasons.push("gc_keep".to_string());
        }
        if crate::master::is_master(alias) {
            reasons.push("master".to_string());
        }
        if agent.role == "pm" {
            reasons.push("standing_pm".to_string());
        }
        if agent.endpoint_kind == "inbox" {
            reasons.push("inbox".to_string());
        }
        let upstream: i64 = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM agents WHERE alias != ?1
               AND json_extract(params,'$.upstream') = ?1)",
            [alias],
            |r| r.get(0),
        )?;
        if upstream != 0 {
            reasons.push("group_root".to_string());
        }
        for (id, state) in &open_messages {
            reasons.push(format!("open_message:{id}:{state}"));
        }
        for id in &open_tasks {
            reasons.push(format!("open_task:{id}"));
        }
        let digest = archive_digest(&agent, &open_messages, &open_tasks);
        Ok(ArchivePlan {
            agent,
            reasons,
            open_messages,
            open_tasks,
            digest,
        })
    }

    /// Read-only preview for an explicit alias. Apply re-proves every rule
    /// inside its write transaction; this value is never authority.
    pub fn archive_plan(&self, alias: &str) -> Result<ArchivePlan> {
        self.read_tx(|conn| self.archive_plan_in(conn, alias))
    }

    /// Archive each `(alias, expected_digest)` in one transaction. Any
    /// stale digest, eligibility failure or changed row refuses the whole
    /// batch with no write and no event. Only the marker columns change;
    /// the schema trigger bumps `lifecycle_rev`.
    pub fn archive_agents(
        &self,
        expected: &[(String, String)],
        reason: &str,
        by: &Value,
    ) -> Result<Vec<ArchivePlan>> {
        let by_name = by.get("by").and_then(Value::as_str).unwrap_or("operator");
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let mut plans = Vec::new();
            for (alias, digest) in expected {
                let plan = self.archive_plan_in(&tx, alias)?;
                if !plan.reasons.is_empty() {
                    return Err(Error::rejected(format!(
                        "{alias}: {}",
                        plan.reasons.join(", ")
                    )));
                }
                if plan.digest != *digest {
                    return Err(Error::rejected(format!("stale_preview: {alias}")));
                }
                plans.push(plan);
            }
            for plan in &plans {
                let changed = tx.execute(
                    "UPDATE agents SET archived_at=?, archived_by=?, archive_reason=?
                     WHERE alias=? AND lifecycle_rev=? AND archived_at IS NULL",
                    params![
                        now(),
                        by_name,
                        reason,
                        plan.agent.alias,
                        plan.agent.lifecycle_rev
                    ],
                )?;
                if changed != 1 {
                    return Err(Error::rejected(format!(
                        "stale_revision: {}",
                        plan.agent.alias
                    )));
                }
                let rev: i64 = tx.query_row(
                    "SELECT lifecycle_rev FROM agents WHERE alias=?",
                    [&plan.agent.alias],
                    |r| r.get(0),
                )?;
                Self::event(
                    tx,
                    Self::DAEMON_STREAM,
                    "agent_archived",
                    json!({
                        "alias": plan.agent.alias,
                        "by": by,
                        "reason": reason,
                        "lifecycle_rev": rev,
                    }),
                )?;
            }
            Ok(plans)
        })
    }

    /// Restore each `(alias, expected_lifecycle_rev)` in one transaction.
    /// Restore requires the same stopped/disabled/no-endpoint state and
    /// `gc_keep=0`; it never writes `gc_keep`, `enabled` or `state`.
    pub fn restore_agents(&self, expected: &[(String, i64)], by: &Value) -> Result<Vec<Agent>> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            for (alias, rev) in expected {
                let plan = self.archive_plan_in(&tx, alias)?;
                if plan.agent.archived_at.is_none() {
                    return Err(Error::rejected(format!("not_archived: {alias}")));
                }
                if plan.agent.lifecycle_rev != *rev {
                    return Err(Error::rejected(format!("stale_revision: {alias}")));
                }
                let mut reasons = Vec::new();
                if plan.agent.state != "stopped" {
                    reasons.push(format!("not_stopped:{}", plan.agent.state));
                }
                if plan.agent.endpoint.is_some() {
                    reasons.push("has_endpoint".to_string());
                }
                if plan.agent.enabled {
                    reasons.push("enabled".to_string());
                }
                if plan.agent.gc_keep {
                    reasons.push("gc_keep".to_string());
                }
                if !reasons.is_empty() {
                    return Err(Error::rejected(format!("{alias}: {}", reasons.join(", "))));
                }
            }
            let mut restored = Vec::new();
            for (alias, rev) in expected {
                let changed = tx.execute(
                    "UPDATE agents SET archived_at=NULL, archived_by=NULL, archive_reason=NULL
                     WHERE alias=? AND lifecycle_rev=? AND archived_at IS NOT NULL",
                    params![alias, rev],
                )?;
                if changed != 1 {
                    return Err(Error::rejected(format!("stale_revision: {alias}")));
                }
                Self::event(
                    tx,
                    Self::DAEMON_STREAM,
                    "agent_restored",
                    json!({"alias": alias, "by": by}),
                )?;
                restored.push(self.agent_in(&tx, alias)?);
            }
            Ok(restored)
        })
    }

    pub(in crate::store) fn agent_opt_in(
        &self,
        conn: &impl StoreConn,
        alias: &str,
    ) -> Result<Option<Agent>> {
        match conn.query_row("SELECT * FROM agents WHERE alias=?", [alias], row_agent) {
            Ok(a) => Ok(Some(a)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// CAD-199: the opt-in agent-gc timer's removal of one
    /// [`Store::gc_candidates`] row. Inside one transaction it re-checks
    /// everything the timer requires — endpoint NULL, state `attention`
    /// or `stopped`, not updated within `older_than` seconds, not
    /// enabled, and no message in any state but completed, failed,
    /// interrupted or cancelled (so queued, submitting, running,
    /// `unknown` and any state added later all keep the row) — then
    /// deletes the row, prunes its history as `remove_agent` does (job
    /// history stays, CAD-284) and records one
    /// `agent_gc_removed` event on the daemon stream in the same commit.
    /// `Ok(None)`: no longer eligible (resumed, messaged or touched since
    /// it was listed). Records only — frees no memory and no disk, and
    /// the removed agent can no longer be resumed.
    pub fn timer_gc_remove(&self, alias: &str, older_than: f64) -> Result<Option<Agent>> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let Some(agent) =
                tx.query_opt("SELECT * FROM agents WHERE alias=?", [alias], row_agent)?
            else {
                return Ok(None);
            };
            if agent.archived_at.is_some() {
                return Ok(None);
            }
            let at = now();
            let age = at - agent.updated;
            let open_messages: i64 = tx.query_row(
                "SELECT COUNT(*) FROM messages WHERE alias=? AND source != 'topic_notice'
                         AND state NOT IN ('completed','failed','interrupted','cancelled')",
                [alias],
                |r| r.get(0),
            )?;
            // D-j: the timer also keeps a row with non-terminal assigned
            // work, matching `agent remove`'s task refusal.
            let open_tasks: i64 = tx.query_row(
                "SELECT COUNT(*) FROM tasks WHERE assignee=? AND state NOT IN
                     ('verified','done','cancelled','failed')",
                [alias],
                |r| r.get(0),
            )?;
            let eligible =
                Self::gc_eligible(&agent, open_messages) && open_tasks == 0 && age > older_than;
            if !eligible {
                return Ok(None);
            }
            Self::cancel_queued_topic_notices(&tx, alias)?;
            Self::prune_agent_history(&tx, alias)?;
            tx.execute("DELETE FROM agents WHERE alias=?", [alias])?;
            Self::event(
                &tx,
                Self::DAEMON_STREAM,
                "agent_gc_removed",
                json!({
                    "alias": agent.alias,
                    "provider": agent.provider,
                    "endpoint_kind": agent.endpoint_kind,
                    "state": agent.state,
                    "reason": format!(
                        "agent-gc timer: no endpoint, state {}, no open or unknown \
                         messages, idle {:.0}s > older_than {:.0}s",
                        agent.state, age, older_than
                    ),
                    "age_secs": age.floor(),
                    "older_than_secs": older_than,
                    "thread_id": agent.thread_id,
                    "session_id": agent.session_id,
                    "records_only": true,
                    "note": AGENT_GC_RECORDS_ONLY,
                }),
            )?;
            Ok(Some(agent))
        })
    }

    /// CAD-96: per alias, the newest durable activity and the count of
    /// messages in any state but completed, failed, interrupted or
    /// cancelled (queued, submitting, running, awaiting a report,
    /// `unknown`, and any state added later all count as busy).
    /// Activity is the newest of: a message's created/started/completed
    /// stamp, and any event on the alias's stream whose kind is not in
    /// `passive` (bookkeeping that is not delivery, report or turn work).
    /// One grouped pass over each table — the idle auto-stop timer calls
    /// this once per check, never per agent.
    pub fn auto_stop_activity(
        &self,
        passive: &[&str],
    ) -> Result<std::collections::HashMap<String, (Option<f64>, i64)>> {
        let conn = self.conn();
        let placeholders = passive.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        let sql = format!(
            "SELECT alias, MAX(at) FROM (
                SELECT alias, at FROM events WHERE kind NOT IN ({placeholders})
                UNION ALL
                SELECT alias, MAX(created, COALESCE(started, 0), COALESCE(completed, 0))
                  FROM messages
             ) GROUP BY alias"
        );
        let args: Vec<&dyn rusqlite::ToSql> =
            passive.iter().map(|k| k as &dyn rusqlite::ToSql).collect();
        let mut out: std::collections::HashMap<String, (Option<f64>, i64)> =
            std::collections::HashMap::new();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(args.as_slice(), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<f64>>(1)?))
        })?;
        for row in rows {
            let (alias, at) = row?;
            out.entry(alias).or_default().0 = at;
        }
        let mut stmt = conn.prepare(
            "SELECT alias, COUNT(*) FROM messages WHERE source != 'topic_notice' AND state NOT IN
             ('completed','failed','interrupted','cancelled') GROUP BY alias",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        for row in rows {
            let (alias, open) = row?;
            out.entry(alias).or_default().1 = open;
        }
        Ok(out)
    }
}
