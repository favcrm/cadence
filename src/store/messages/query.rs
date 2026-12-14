use std::collections::{HashMap, HashSet};

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

use super::types::*;
use crate::error::{Error, Result};
use crate::store::{Store, StoreConn};

impl Store {
    /// CAD-1752: the agent page's figures, one bounded query each.
    /// `tasks_done` counts its verified/done tasks, `reports` the
    /// `task_reported` events on its stream, and `avg_turn_secs` the mean
    /// of its last 100 completed turns (nudges excluded). `hired_at` is the
    /// registration time. Figures the store cannot attribute to an agent
    /// (merged PRs, drafts sent) stay null rather than being invented.
    pub fn agent_stats(&self, alias: &str) -> Result<Value> {
        let conn = self.conn();
        let hired_at: Option<f64> = conn
            .query_row("SELECT created FROM agents WHERE alias=?", [alias], |r| {
                r.get(0)
            })
            .ok();
        let tasks_done: i64 = conn.query_row(
            "SELECT COUNT(*) FROM tasks WHERE assignee=? AND state IN ('verified','done')",
            [alias],
            |r| r.get(0),
        )?;
        let reports: i64 = conn.query_row(
            "SELECT COUNT(*) FROM events WHERE alias=? AND kind='task_reported'",
            [alias],
            |r| r.get(0),
        )?;
        let avg_turn_secs: Option<f64> = conn.query_row(
            "SELECT AVG(completed-started) FROM (
                 SELECT started, completed FROM messages
                 WHERE alias=? AND state='completed' AND source != 'nudge'
                   AND started IS NOT NULL AND completed IS NOT NULL
                 ORDER BY seq DESC LIMIT 100)",
            [alias],
            |r| r.get(0),
        )?;
        Ok(json!({
            "hired_at": hired_at, "tasks_done": tasks_done, "reports": reports,
            "avg_turn_secs": avg_turn_secs,
            "prs_merged": Value::Null, "drafts_sent": Value::Null,
        }))
    }

    /// Count an agent's queued inbound messages (`cadence self` for an
    /// inbox reports this instead of a running turn).
    pub fn queued_count(&self, alias: &str) -> Result<i64> {
        let conn = self.conn();
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE alias=? AND state='queued'",
            [alias],
            |r| r.get(0),
        )?)
    }

    /// The alias's messages as `agent show` lists them — this
    /// registration's only (CAD-304 S4). `agent remove` keeps the rows
    /// job history still resolves under the old alias (CAD-284); a later
    /// agent registered under the same alias must not list them as its
    /// own. Kept rows are always terminal (removal refuses `unknown` and
    /// finishes everything else), so a terminal row older than the
    /// current registration is a previous agent's and is left out;
    /// every non-terminal row is listed whatever its timestamp, so a
    /// clock step can never hide live work. `job show`/`task show` read
    /// the kept rows by id, unchanged.
    pub fn messages(&self, alias: &str) -> Result<Vec<Message>> {
        let conn = self.conn();
        let agent = self.agent_in(&conn, alias)?;
        let mut stmt = conn.prepare(&format!(
            "SELECT * FROM messages WHERE alias=?1
             AND (created >= ?2 OR (state NOT IN
                  ('completed','failed','interrupted','cancelled') AND NOT {NOTICE_ENDED_SQL}))
             ORDER BY seq"
        ))?;
        let rows = stmt.query_map(params![alias, agent.created], row_message)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// A bounded view of [`Self::messages`] (CAD-879): every non-terminal
    /// row — live work is never hidden — plus the newest `limit` terminal
    /// rows at or after `since`. `since` is a message id (rows after it)
    /// or a unix timestamp (rows created at or after it); an id wins when
    /// a message of that alias carries it. Returns the rows in `seq`
    /// order and how many of this registration's rows were left out.
    #[allow(clippy::too_many_arguments)]
    pub fn messages_window(
        &self,
        alias: &str,
        limit: Option<usize>,
        since: Option<&str>,
        allowed_issues: Option<&[&str]>,
        denied_tasks: Option<&std::collections::BTreeSet<String>>,
        denied_issues: Option<&std::collections::BTreeSet<String>>,
        exclude_cloud: bool,
    ) -> Result<(Vec<Message>, usize)> {
        let conn = self.conn();
        let allowed_issues = allowed_issues
            .map(|issues| project_filter_json(issues, denied_tasks, denied_issues, exclude_cloud))
            .transpose()?;
        let filter = if allowed_issues.is_some() {
            INDEX_PROJECT_FILTER
        } else {
            ""
        };
        let agent = self.agent_in(&conn, alias)?;
        let (mut after_seq, mut after_ts) = (0i64, f64::MIN);
        if let Some(since) = since {
            let by_id = scoped_message_seq(&conn, alias, since, allowed_issues.as_deref())?;
            match (by_id, since.parse::<f64>()) {
                (Some(seq), _) => after_seq = seq,
                (None, Ok(ts)) if ts.is_finite() => after_ts = ts,
                _ => {
                    return Err(Error::rejected(format!(
                        "since '{since}' is neither a message id of '{alias}' nor a timestamp"
                    )));
                }
            }
        }
        let live = format!(
            "state NOT IN ('completed','failed','interrupted','cancelled') AND NOT {NOTICE_ENDED_SQL}"
        );
        let mut rows = {
            let mut stmt = conn.prepare(&format!(
                "SELECT * FROM messages WHERE alias=? AND {live}{filter}"
            ))?;
            let rows = match &allowed_issues {
                Some(issues) => stmt.query_map(params![alias, issues], row_message)?,
                None => stmt.query_map(params![alias], row_message)?,
            };
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut stmt = conn.prepare(&format!(
            "SELECT * FROM messages WHERE alias=? AND NOT ({live})
             AND created >= ? AND created >= ? AND seq > ?{filter}
             ORDER BY seq DESC LIMIT ?"
        ))?;
        let cap = limit.map_or(-1, |n| n.min(i64::MAX as usize) as i64);
        let recent = match &allowed_issues {
            Some(issues) => stmt.query_map(
                params![alias, agent.created, after_ts, after_seq, issues, cap],
                row_message,
            )?,
            None => stmt.query_map(
                params![alias, agent.created, after_ts, after_seq, cap],
                row_message,
            )?,
        };
        rows.extend(recent.collect::<rusqlite::Result<Vec<_>>>()?);
        rows.sort_by_key(|m| m.seq);
        let sql = format!(
            "SELECT COUNT(*) FROM messages WHERE alias=? AND (created >= ? OR ({live})){filter}"
        );
        let total: i64 = match &allowed_issues {
            Some(issues) => {
                conn.query_row(&sql, params![alias, agent.created, issues], |r| r.get(0))?
            }
            None => conn.query_row(&sql, params![alias, agent.created], |r| r.get(0))?,
        };
        let omitted = (total as usize).saturating_sub(rows.len());
        Ok((rows, omitted))
    }

    /// Bounded index of one alias's messages. Rows carry no body, result,
    /// error, or turn token — those stay on `message read` and the
    /// owner's own report path. Same registration window as
    /// [`Self::messages_window`]: every matching non-terminal row, plus
    /// the newest `limit` matching terminal rows. `since` is a message
    /// id of this alias (rows after it) or a unix timestamp.
    pub fn message_index(
        &self,
        alias: &str,
        query: &MessageIndexQuery<'_>,
    ) -> Result<MessageIndexPage> {
        let MessageIndexQuery {
            states,
            from,
            source,
            since,
            limit,
            include_app,
            allowed_issues,
            denied_tasks,
            denied_issues,
            exclude_cloud,
        } = *query;
        let conn = self.conn();
        let allowed_issues = allowed_issues
            .map(|issues| project_filter_json(issues, denied_tasks, denied_issues, exclude_cloud))
            .transpose()?;
        let agent = self.agent_in(&conn, alias)?;
        let (mut after_seq, mut after_ts) = (0i64, f64::MIN);
        if let Some(since) = since {
            let by_id = scoped_message_seq(&conn, alias, since, allowed_issues.as_deref())?;
            match (by_id, since.parse::<f64>()) {
                (Some(seq), _) => after_seq = seq,
                (None, Ok(ts)) if ts.is_finite() => after_ts = ts,
                _ => {
                    return Err(Error::rejected(format!(
                        "since '{since}' is neither a message id of '{alias}' nor a timestamp"
                    )));
                }
            }
        }
        let mut filter = String::new();
        let mut filter_binds: Vec<Bind> = Vec::new();
        if let Some(from) = from {
            filter.push_str(" AND sender=?");
            filter_binds.push(Bind::Text(from.to_string()));
        }
        if let Some(source) = source {
            filter.push_str(" AND source=?");
            filter_binds.push(Bind::Text(source.to_string()));
        }
        if !states.is_empty() {
            filter.push_str(" AND state IN (");
            for (i, state) in states.iter().enumerate() {
                if i > 0 {
                    filter.push(',');
                }
                filter.push('?');
                filter_binds.push(Bind::Text(state.clone()));
            }
            filter.push(')');
        }
        if !include_app {
            filter.push_str(" AND source!='app_run_dispatch'");
        }
        if let Some(issues) = allowed_issues {
            filter.push_str(INDEX_PROJECT_FILTER);
            filter_binds.push(Bind::Text(issues));
        }
        let live = format!(
            "state NOT IN ('completed','failed','interrupted','cancelled') AND NOT {NOTICE_ENDED_SQL}"
        );
        let cols = INDEX_COLS;
        let mut live_binds = vec![Bind::Text(alias.to_string())];
        live_binds.extend(filter_binds.iter().cloned());
        let live_rows = index_query(
            &conn,
            &format!("SELECT {cols} FROM messages WHERE alias=? AND ({live}){filter} ORDER BY seq"),
            &live_binds,
        )?;
        let mut terminal_binds = vec![
            Bind::Text(alias.to_string()),
            Bind::Real(agent.created),
            Bind::Real(after_ts),
            Bind::Int(after_seq),
        ];
        terminal_binds.extend(filter_binds.iter().cloned());
        terminal_binds.push(Bind::Int(limit as i64));
        let mut rows = live_rows;
        rows.extend(index_query(
            &conn,
            &format!(
                "SELECT {cols} FROM messages WHERE alias=? AND NOT ({live})
                 AND created >= ? AND created >= ? AND seq > ?{filter}
                 ORDER BY seq DESC LIMIT ?"
            ),
            &terminal_binds,
        )?);
        rows.sort_by_key(|row| row.seq);
        // Count the same set the two queries can return: every matching
        // live row, plus terminal rows after the cursor. Older terminal
        // mail is not "omitted" from a cursor page.
        let mut count_binds = vec![
            Bind::Text(alias.to_string()),
            Bind::Real(agent.created),
            Bind::Real(after_ts),
            Bind::Int(after_seq),
        ];
        count_binds.extend(filter_binds);
        let total: i64 = count_query(
            &conn,
            &format!(
                "SELECT COUNT(*) FROM messages WHERE alias=? AND (({live})
                 OR (NOT ({live}) AND created >= ? AND created >= ? AND seq > ?)){filter}"
            ),
            &count_binds,
        )?;
        let omitted = (total as usize).saturating_sub(rows.len());
        Ok(MessageIndexPage { rows, omitted })
    }

    /// Current work and unresolved outcomes for overview probes. Terminal
    /// history stays available through `messages`; unknowns remain visible
    /// even after a clock step or alias re-registration, as there too.
    #[doc(hidden)]
    pub fn active_messages(&self, alias: &str) -> Result<Vec<Message>> {
        let conn = self.conn();
        self.agent_in(&conn, alias)?;
        let mut stmt = conn.prepare(
            "SELECT * FROM messages WHERE alias=?1
             AND state IN ('queued','submitting','running','unknown')
             AND source != 'topic_notice' ORDER BY seq",
        )?;
        let rows = stmt.query_map([alias], row_message)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Running message IDs admitted to one scoped board reader, grouped in
    /// one query so cached fleet rows never inherit operator-only IDs.
    #[doc(hidden)]
    pub fn scoped_running_message_ids(
        &self,
        issues: &[&str],
        denied: &crate::store::PrivateJobDenials,
    ) -> Result<std::collections::HashMap<String, std::collections::BTreeSet<String>>> {
        let conn = self.conn();
        let filter = project_filter_json(
            issues,
            Some(&denied.tasks),
            Some(&denied.issues),
            denied.exclude_cloud,
        )?;
        let sql = format!(
            "SELECT alias,id FROM messages WHERE state='running' AND source<>'topic_notice' {INDEX_PROJECT_FILTER}"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([filter], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut grouped = std::collections::HashMap::new();
        for row in rows {
            let (alias, id) = row?;
            grouped
                .entry(alias)
                .or_insert_with(std::collections::BTreeSet::new)
                .insert(id);
        }
        Ok(grouped)
    }

    /// CAD-1353: one grouped read for the fleet status view — how many
    /// deliveries each alias is waiting to start and how long the oldest
    /// has waited. A running turn is already delivering, so it is not
    /// counted as queued; the stall view reports it separately.
    pub fn open_delivery_summary(&self) -> Result<HashMap<String, (i64, Option<f64>)>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT alias, COUNT(*), MIN(created) FROM messages
             WHERE alias != '' AND state IN ('queued','submitting','unknown')
             AND source != 'topic_notice' GROUP BY alias",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (row.get::<_, i64>(1)?, row.get::<_, Option<f64>>(2)?),
            ))
        })?;
        let mut summary = HashMap::new();
        for row in rows {
            let (alias, counts) = row?;
            summary.insert(alias, counts);
        }
        Ok(summary)
    }

    /// Running rows only, via the queue index: recurring summaries must
    /// not deserialize completed bodies and results on every board tick.
    #[doc(hidden)]
    pub fn running_messages(&self, alias: &str) -> Result<Vec<Message>> {
        let conn = self.conn();
        let mut stmt =
            conn.prepare("SELECT * FROM messages WHERE alias=?1 AND state='running' ORDER BY seq")?;
        let rows = stmt.query_map([alias], row_message)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The board's historical render-miss count, without fetching message
    /// bodies. Retain `messages`' registration boundary and non-terminal
    /// clock-step behavior. Old malformed result JSON counts as no result,
    /// as it does in `row_message`, rather than failing the whole snapshot.
    #[doc(hidden)]
    pub fn parked_message_count(&self, alias: &str) -> Result<i64> {
        let conn = self.conn();
        let agent = self.agent_in(&conn, alias)?;
        Ok(conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM messages WHERE alias=?1 AND state!='running'
             AND (created >= ?2 OR (state NOT IN
                  ('completed','failed','interrupted','cancelled') AND NOT {NOTICE_ENDED_SQL}))
             AND CASE WHEN json_valid(result)
                      THEN json_extract(result,'$.via') = 'pty_render_miss'
                      ELSE 0 END"
            ),
            params![alias, agent.created],
            |row| row.get(0),
        )?)
    }

    pub fn message(&self, id: &str) -> Result<Option<Message>> {
        let conn = self.conn();
        self.message_in(&conn, id)
    }

    /// CAD-1353: the recorded budget for a dispatch, falling back to the
    /// job default. The agent's own `stall_secs` remains the final
    /// fallback in the watcher.
    pub fn message_stall_budget(&self, message: &Message) -> Option<i64> {
        if let Some(secs) = message.stall_secs {
            return Some(secs);
        }
        let task_id = message.task_id.as_deref()?;
        let task = self.task(task_id).ok()?;
        self.job(&task.job_id).ok()?.stall_secs
    }

    /// Whether a message row with this id exists. A bare existence probe
    /// for send paths that must not decode the full row.
    pub fn message_exists(&self, id: &str) -> Result<bool> {
        let conn = self.conn();
        match conn.query_row(
            "SELECT 1 FROM messages WHERE id=? LIMIT 1",
            [id],
            |_| Ok(()),
        ) {
            Ok(()) => Ok(true),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// Whether an agent caller may read this message body. The row must
    /// name the alias, and a known recipient UID must be the alias's
    /// CURRENT UID; a legacy NULL UID counts only from the current
    /// registration on (`created >= agent.created`). Unknown alias: no.
    pub fn agent_reads_message(&self, msg: &Message, alias: &str) -> Result<bool> {
        let Some(agent) = self.agent_opt(alias)? else {
            return Ok(false);
        };
        if msg.alias != agent.alias {
            return Ok(false);
        }
        Ok(match &msg.recipient_uid {
            Some(uid) => *uid == agent.uid,
            None => msg.created >= agent.created,
        })
    }

    /// CAD-880: message ids starting with `prefix`, ordered — the pool a
    /// unique id prefix resolves against. The prefix is matched literally
    /// (`%`, `_` and `\` are escaped, never wildcards); at most 11 rows
    /// are read — enough to tell unique from ambiguous.
    pub fn message_id_prefix(&self, prefix: &str) -> Result<Vec<String>> {
        let conn = self.conn();
        let mut pattern = String::with_capacity(prefix.len() + 1);
        for c in prefix.chars() {
            if matches!(c, '\\' | '%' | '_') {
                pattern.push('\\');
            }
            pattern.push(c);
        }
        pattern.push('%');
        let mut stmt = conn
            .prepare("SELECT id FROM messages WHERE id LIKE ?1 ESCAPE '\\' ORDER BY id LIMIT 11")?;
        let rows = stmt.query_map([pattern], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<String>>>()?)
    }

    /// CAD-880 (F1): `message_id_prefix` scoped to one alias — an agent
    /// caller's prefix enumeration never names another agent's ids. The
    /// operator's explicit path uses the global pool above.
    pub fn message_id_prefix_for(&self, prefix: &str, alias: &str) -> Result<Vec<String>> {
        let conn = self.conn();
        let mut pattern = String::with_capacity(prefix.len() + 1);
        for c in prefix.chars() {
            if matches!(c, '\\' | '%' | '_') {
                pattern.push('\\');
            }
            pattern.push(c);
        }
        pattern.push('%');
        // The same predicate as `agent_reads_message`: a known recipient
        // UID must be the alias's current UID; a NULL (legacy) UID counts
        // only from the current registration on. An unknown alias matches
        // nothing (NULL comparisons are false).
        let mut stmt = conn.prepare(
            "SELECT id FROM messages WHERE id LIKE ?1 ESCAPE '\\' AND alias = ?2 AND \
             (recipient_uid = (SELECT uid FROM agents WHERE alias = ?2) OR \
              (recipient_uid IS NULL AND created >= (SELECT created FROM agents WHERE alias = ?2))) \
             ORDER BY id LIMIT 11",
        )?;
        let rows = stmt.query_map((pattern, alias), |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<String>>>()?)
    }

    /// The agent's in-flight turn, if any — the actor loop is serial and
    /// holds one report-owing turn at a time (CAD-250); a routed
    /// notification is `running` only for its paste. The newest row wins
    /// when legacy rows overlap. The stall watch and the view surfaces
    /// both read this.
    pub fn running_message(&self, alias: &str) -> Result<Option<Message>> {
        let conn = self.conn();
        match conn.query_row(
            "SELECT * FROM messages WHERE alias=? AND state='running'
             ORDER BY seq DESC LIMIT 1",
            [alias],
            row_message,
        ) {
            Ok(m) => Ok(Some(m)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// The lane's latest owned turn on this issue: the original
    /// dispatch kickoff or a daemon-issued native review follow-up
    /// (a `source='review'` row with no caller-derived sender — only
    /// `send_issue_followup` writes one, tagged server-side). Only rows
    /// carrying the lane's `issue`/`worktree` tags count: an untagged
    /// `review` row is ordinary mail, never this worker's turn.
    #[doc(hidden)]
    pub fn worker_issue_turn(&self, issue: &str, worker: &str) -> Result<Option<WorkerTurn>> {
        self.read_worker_turn(
            "SELECT id,state,CASE WHEN state='completed' THEN result END \
             FROM messages WHERE alias=?1 AND issue=?2 AND worktree IS NOT NULL \
             AND (source='dispatch' OR (source='review' AND sender_uid IS NULL)) \
             ORDER BY seq DESC LIMIT 1",
            params![worker, issue],
        )
    }

    /// The worktree the lane's latest dispatch kickoff was tagged
    /// with — the current authorized lane after a manual retry or
    /// worktree repair re-sent it. Follow-ups re-derive the lane tag
    /// from that native queue record; they never take a caller's or a
    /// follow-up's own claim, so `source='dispatch'` rows only — never
    /// a `source='review'` row a follow-up itself wrote.
    #[doc(hidden)]
    pub fn worker_issue_lane(&self, issue: &str, worker: &str) -> Result<Option<String>> {
        let conn = self.conn();
        conn.query_row(
            "SELECT worktree FROM messages WHERE alias=?1 AND issue=?2 \
             AND source='dispatch' AND worktree IS NOT NULL \
             ORDER BY seq DESC LIMIT 1",
            params![worker, issue],
            |row| row.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    fn read_worker_turn(
        &self,
        query: &str,
        parameters: impl rusqlite::Params,
    ) -> Result<Option<WorkerTurn>> {
        let row: Option<(String, String, Option<String>)> = {
            let conn = self.conn();
            conn.query_row(query, parameters, |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()?
        };
        let Some((id, state, raw)) = row else {
            return Ok(None);
        };
        let sha = if let Some(raw) = raw {
            let result: Value = serde_json::from_str(&raw)
                .map_err(|_| Error::rejected("the worker's durable result is malformed"))?;
            match result.get("sha") {
                Some(Value::String(sha)) => Some(crate::store::check_commit_sha(sha)?),
                Some(Value::Null) | None => ["text", "note"].iter().find_map(|field| {
                    result
                        .get(field)
                        .and_then(Value::as_str)
                        .and_then(crate::store::last_sha_line)
                }),
                Some(_) => {
                    return Err(Error::rejected(
                        "the worker's durable result revision is not a string",
                    ))
                }
            }
        } else {
            None
        };
        Ok(Some(WorkerTurn { id, state, sha }))
    }

    /// CAD-250: the agent's delivered, unreported pty turns, oldest
    /// first. One at most once `take_queued` holds the line; more only
    /// for rows that accumulated before it did (adopted on a hot
    /// restart), which the report bound then retires.
    pub fn awaiting_reports(&self, alias: &str) -> Result<Vec<Message>> {
        Ok(self
            .running_messages(alias)?
            .into_iter()
            .filter(Message::awaiting_report)
            .collect())
    }

    /// CAD-250: every row holding the alias's turn ([`Message::holds_turn`]),
    /// oldest first — marked `awaiting_report` or not. The report bound
    /// walks these.
    pub fn held_turns(&self, alias: &str) -> Result<Vec<Message>> {
        Ok(self
            .running_messages(alias)?
            .into_iter()
            .filter(Message::holds_turn)
            .collect())
    }

    /// CAD-1266: every in-flight message (`running` or `submitted`) as
    /// `(alias, id, state, since)` in one query, `since` being `started`
    /// else `created`. Replaces loading each agent's whole history to
    /// filter it in memory; the terminal history is never read.
    pub fn inflight_messages(&self) -> Result<Vec<(String, String, String, f64)>> {
        self.read_tx(|conn| {
            Ok(conn.query_vec(
                "SELECT alias, id, state, COALESCE(started, created) FROM messages
                 WHERE state IN ('running','submitted')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?)
        })
    }

    /// CAD-375: every running message's turn token and its agent —
    /// `(alias, turn_id)`. The daemon withholds each from every
    /// connection but the owner's, current or not. Driven from `agents`
    /// so each probe is an index seek on `msg_queue(alias,state,…)`,
    /// never a scan of the history.
    pub fn running_turn_tokens(&self) -> Result<Vec<(String, String)>> {
        self.read_tx(|conn| {
            let stmt_sql = "SELECT a.alias, m.turn_id
                         FROM agents a JOIN messages m ON m.alias = a.alias AND m.state = 'running'
                         WHERE m.turn_id IS NOT NULL AND m.turn_id != ''";
            let rows = conn
                .query_vec(stmt_sql, [], |r| Ok((r.get(0)?, r.get(1)?)))
                .map(|rows| rows.into_iter().map(Ok::<_, rusqlite::Error>))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// Queued deliveries that are turns of their own — what an
    /// unreported turn holds back (routed notifications still pass).
    pub fn queued_turns(&self, alias: &str) -> Result<i64> {
        self.read_tx(|conn| {
            Ok(conn.query_row(
                &format!(
                    "SELECT COUNT(*) FROM messages WHERE alias=? AND state='queued'
                             AND source NOT IN {TURNLESS_SOURCES_SQL}"
                ),
                [alias],
                |r| r.get(0),
            )?)
        })
    }

    /// Providers with at least one *live* in-flight turn — the WAL
    /// watcher refuses to checkpoint a store whose provider is mid-turn.
    /// Live (CAD-250) means the alias has an actor (`live`, the daemon's
    /// owned set) and, for a delivered pty turn awaiting its report, the
    /// report bound has not run out at `now`: a stale row on a dead actor
    /// or an overdue one never defers a checkpoint.
    pub fn busy_providers(&self, live: &HashSet<String>, now: f64) -> Result<HashSet<String>> {
        self.read_tx(|conn| {
            let stmt_sql = "SELECT a.provider AS agent_provider, a.params AS agent_params,
                                a.endpoint_kind AS agent_kind, m.*
                         FROM agents a JOIN messages m ON m.alias = a.alias
                         WHERE m.state IN ('submitting','running')";
            let rows = conn
                .query_vec(stmt_sql, [], |r| {
                    let params: Option<String> = r.get("agent_params")?;
                    Ok((
                        r.get::<_, String>("agent_provider")?,
                        params.and_then(|p| serde_json::from_str::<Value>(&p).ok()),
                        r.get::<_, String>("agent_kind")? == "pty",
                        row_message(r)?,
                    ))
                })
                .map(|rows| rows.into_iter().map(Ok::<_, rusqlite::Error>))?;
            let mut busy = HashSet::new();
            for row in rows {
                let (provider, params, pty, message) = row?;
                if !live.contains(&message.alias) {
                    continue;
                }
                // The report bound is a pty rule: a managed turn is live
                // while its provider call runs, however long.
                if pty && message.report_overdue(report_timeout_secs(params.as_ref()), now) {
                    continue;
                }
                busy.insert(provider);
            }
            Ok(busy)
        })
    }

    /// Bound a non-agent event stream to its newest `keep` rows — the
    /// daemon's `wal_checkpointed` stream has no agents row, so the
    /// agent-removal `DELETE` never reaches it.
    ///
    /// Daemon `assist_intent` rows sit outside the `keep` window and are
    /// dropped only when terminal (`delivered`/`refused`/`unresolved`), with a
    /// `job_id` whose canonical `jobs` row is gone; pending, NULL, unknown or
    /// malformed status and a missing job association are kept. On the daemon
    /// stream an open mutation intent is not pruned: a `prepared` row survives
    /// until its matching `finished` row exists (same request, correlation,
    /// company, action and resource, schema 1, a valid outcome for its kind).
    /// A `pm_mutation_prepared` row has no SQLite finish, so it is always kept.
    /// Malformed or unmatched identity keeps the row. Protected rows are kept
    /// in addition to the newest `keep`; ordinary rows follow the cap as before.
    pub fn prune_stream(&self, alias: &str, keep: i64) -> Result<()> {
        self.write_tx(|conn| {
            conn.execute(
                "DELETE FROM events WHERE alias=?1 AND (
                   (kind='assist_intent' AND alias='daemon' AND job_id IS NOT NULL
                    AND CASE WHEN json_valid(payload)
                          THEN json_extract(payload,'$.status') END
                        IN ('delivered','refused','unresolved')
                    AND NOT EXISTS (SELECT 1 FROM jobs WHERE jobs.id=events.job_id))
                   OR (NOT (kind='assist_intent' AND alias='daemon') AND seq NOT IN (
                        SELECT seq FROM events
                        WHERE alias=?1 AND NOT (kind='assist_intent' AND alias='daemon')
                        ORDER BY seq DESC LIMIT ?2)
                 AND NOT (alias=?3 AND (
                     kind='pm_mutation_prepared'
                     OR (kind IN ('app_workspace_mutation_prepared','board_session_mutation_prepared')
                         AND NOT EXISTS (SELECT 1 FROM events f
                             WHERE f.alias=events.alias
                             AND f.kind=CASE events.kind
                                 WHEN 'app_workspace_mutation_prepared'
                                 THEN 'app_workspace_mutation_finished'
                                 ELSE 'board_session_mutation_finished' END
                             AND CASE f.kind
                                 WHEN 'app_workspace_mutation_finished'
                                 THEN json_extract(f.payload,'$.outcome') IN
                                     ('installed','removed','already_removed','restored',
                                      'already_live_consent_recorded','already_live','refused','uncertain')
                                 ELSE json_extract(f.payload,'$.outcome') IN ('completed','uncertain') END
                             AND json_extract(f.payload,'$.schema_version')=1
                             AND json_extract(events.payload,'$.schema_version')=1
                             AND json_extract(f.payload,'$.request_id')=json_extract(events.payload,'$.request_id')
                             AND json_extract(f.payload,'$.correlation_id')=json_extract(events.payload,'$.correlation_id')
                             AND json_extract(f.payload,'$.company') IS json_extract(events.payload,'$.company')
                             AND json_extract(f.payload,'$.action')=json_extract(events.payload,'$.action')
                             AND json_extract(f.payload,'$.resource')=json_extract(events.payload,'$.resource'))))))
                 )",
                params![alias, keep, Self::DAEMON_STREAM],
            )?;
            Ok(())
        })
    }

    /// The next still-waiting message for the agent — `queued` or
    /// mid-gate `submitting` — in `take_queued`'s order. The stall watch
    /// tracks it so a pane menu blocking delivery is visible before any
    /// turn starts.
    pub fn queued_head(&self, alias: &str) -> Result<Option<Message>> {
        let conn = self.conn();
        // A mid-gate `submitting` row is the one being delivered, so it
        // leads whatever its rank.
        match conn.query_row(
            "SELECT * FROM messages WHERE alias=? AND state IN
             ('queued','submitting')
             ORDER BY state='submitting' DESC, priority DESC, seq LIMIT 1",
            [alias],
            row_message,
        ) {
            Ok(m) => Ok(Some(m)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// CAD-1700: the complete queue's routing metadata in delivery order
    /// (`submitting` leads, then priority, then arrival): each message id
    /// and the conversation its enqueue note landed in. One narrow
    /// projection — no message bodies, no per-row lookup — so a pane can
    /// find its own message and its predecessor at any queue position.
    /// The first entry per message is the grouped `MIN(e.seq)`: `seq` is a
    /// global AUTOINCREMENT key, so SQLite's bare-column-with-min rule
    /// makes the row's bare `thread_id` exactly that entry — no window
    /// function, which the store's authorizer does not allow.
    pub fn queued_metadata(&self, alias: &str) -> Result<Vec<(String, Option<String>)>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "WITH queue AS (
                 SELECT id, state, priority, seq FROM messages
                 WHERE alias=?1 AND state IN ('queued','submitting')
             ), first_entry AS (
                 SELECT e.message_id, e.thread_id, MIN(e.seq) AS first_seq
                 FROM thread_entries e JOIN threads t ON t.id=e.thread_id
                 WHERE e.message_id IN (SELECT id FROM queue)
                   AND (t.alias=?1 OR t.archived_alias=?1)
                 GROUP BY e.message_id
             )
             SELECT q.id, f.thread_id
             FROM queue q
             LEFT JOIN first_entry f ON f.message_id=q.id
             ORDER BY q.state='submitting' DESC, q.priority DESC, q.seq",
        )?;
        let rows = stmt.query_map([alias], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// CAD-413: per `stopped` agent with work waiting, its oldest queued
    /// message id and the queued count — the candidates an auto-resume
    /// sweep considers. Nudges are never queued for a stopped agent and
    /// are not work to resume for. One grouped pass on the queue index.
    pub fn queued_for_stopped(&self) -> Result<Vec<(String, String, i64)>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT m.alias, m.id FROM messages m JOIN agents a ON a.alias = m.alias
             WHERE a.state = 'stopped' AND a.archived_at IS NULL
               AND m.state = 'queued' AND m.source NOT IN (?, ?)
             ORDER BY m.alias, m.seq",
        )?;
        let rows = stmt.query_map([NUDGE_SOURCE, crate::proto::TOPIC_NOTICE_SOURCE], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out: Vec<(String, String, i64)> = Vec::new();
        for row in rows {
            let (alias, id) = row?;
            match out.last_mut() {
                Some(last) if last.0 == alias => last.2 += 1,
                _ => out.push((alias, id, 1)),
            }
        }
        Ok(out)
    }
}
