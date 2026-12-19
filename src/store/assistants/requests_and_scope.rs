use rusqlite::{params, OptionalExtension};
use serde_json::json;

use super::*;

impl Store {
    /// Member job IDs whose project binding and current share are readable.
    /// Only a job with trusted provenance (see `PRIVATE_PROVENANCE_CTE`) is
    /// listed: a request that crashed before its ledger bind or before
    /// `completed=1` never appears in the owner's job list while it is
    /// still pending, so this projection agrees with the read denials.
    #[doc(hidden)]
    pub fn assist_member_jobs_scoped(
        &self,
        org: &str,
        sub: &str,
        issues: &[&str],
    ) -> Result<Vec<String>> {
        let conn = self.conn();
        let issues = serde_json::to_string(issues)?;
        let provenance = Self::PRIVATE_PROVENANCE_CTE;
        let mut stmt = conn.prepare(&format!(
            "WITH {provenance}
             SELECT b.job FROM bound b
             WHERE b.provenance=1 AND b.org=?1
               AND b.issue IN (SELECT value FROM json_each(?3))
               AND ((b.sub=?2) OR (EXISTS (
                    SELECT 1 FROM job_subscribers s
                    WHERE s.job=b.job AND s.org=?1 AND s.sub=?2
               ) AND EXISTS (
                    SELECT 1 FROM assist_job_shares h WHERE h.job=b.job AND h.org=?1
               )))
             ORDER BY b.job"
        ))?;
        let rows = stmt.query_map(params![org, sub, issues], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// A job has a usable owner only when its request provenance is unique
    /// AND settled: one ledger row whose queue row (when one exists) names
    /// this job, agrees on `(org, sub, request_key)` and is durably
    /// `completed=1`. A queue-only job, an interrupted bind (`completed=0`),
    /// a mismatched planned job id and ambiguous candidates all answer
    /// `None`, so a guessed job id cannot read or mutate a half-promoted
    /// job. A pre-queue legacy job without any queue row keeps its unique
    /// ledger owner. `assist_request_owns` stays raw provenance for the
    /// promotion/recovery path.
    #[doc(hidden)]
    pub fn assist_job_owner(&self, job: &str) -> Result<Option<(String, String)>> {
        let conn = self.conn();
        let provenance = Self::PRIVATE_PROVENANCE_CTE;
        let mut stmt = conn.prepare(&format!(
            "WITH {provenance}
             SELECT b.org, b.sub FROM bound b
             WHERE b.job=?1 AND b.provenance=1"
        ))?;
        let mut owners = stmt.query_map([job], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let first = owners.next().transpose()?;
        if owners.next().transpose()?.is_some() {
            return Ok(None);
        }
        Ok(first)
    }

    /// Snapshot private jobs and tasks this already-verified reader cannot
    /// read. Task assignment grants only that task, never the whole job.
    ///
    /// A job carries a TRUSTED provenance only when both durable records
    /// agree exactly: one `assist_requests` row, one `assist_request_queue`
    /// row naming the same `(org, sub, request_key)`, that queue row's
    /// planned canonical job id equal to the ledger job, and that queue row
    /// durably `completed=1` (the bind AND its idempotent subscription /
    /// notice effects all landed). A job with no queue row at all keeps the
    /// pre-queue legacy rule: one unique ledger owner is trusted.
    ///
    /// Everything else is untrusted and therefore denied to every
    /// non-operator reader — a queue-only job (a crash after the job row but
    /// before the ledger bind), a bound-but-incomplete queue row
    /// (`completed=0`), a queue row whose planned job disagrees with the
    /// ledger, ambiguous ledger or queue candidates for the same job, and
    /// (via `owners`) any job without one exact owner. Untrusted provenance
    /// revokes the task-assignee exception too: a half-promoted job must not
    /// reveal its tasks. The operator never reaches this query, so it stays
    /// recoverable.
    #[doc(hidden)]
    pub fn private_job_denials(&self, reader: PrivateJobReader<'_>) -> Result<PrivateJobDenials> {
        let conn = self.conn();
        self.private_job_denials_in(&conn, reader)
    }

    /// [`Self::private_job_denials`] on an already-open connection or write
    /// transaction, so an acknowledgement re-evaluates the grant/share state
    /// in the transaction that mutates the alert rather than against a
    /// snapshot captured before it.
    pub(crate) fn private_job_denials_in(
        &self,
        conn: &impl StoreConn,
        reader: PrivateJobReader<'_>,
    ) -> Result<PrivateJobDenials> {
        let (kind, principal, subject) = match reader {
            PrivateJobReader::User { org, sub } => ("user", org, sub),
            PrivateJobReader::Agent(alias) => ("agent", alias, ""),
            PrivateJobReader::Unproven => ("none", "", ""),
        };
        let provenance = Self::PRIVATE_PROVENANCE_CTE;
        #[allow(clippy::type_complexity)] // one query, one row shape
        let rows: Vec<(
            String,
            i64,
            Option<String>,
            Option<String>,
            Option<String>,
            i64,
        )> = conn.query_vec(
            &format!(
                "WITH {provenance}, decisions AS (
                SELECT b.job AS job, b.owners AS owners, b.issue AS issue,
                  b.provenance AS provenance,
                  CASE WHEN b.provenance=1 AND (
                    (?1='user' AND b.org=?2 AND (
                      (b.sub=?3 AND EXISTS (
                         SELECT 1 FROM assistants a
                         WHERE a.org=b.org AND a.sub=b.sub AND a.state='active'
                      )) OR EXISTS (
                         SELECT 1 FROM job_subscribers s
                         JOIN assistants a ON a.org=s.org AND a.sub=s.sub AND a.state='active'
                         JOIN assist_job_shares h ON h.job=s.job AND h.org=s.org
                         WHERE s.job=b.job AND s.org=?2 AND s.sub=?3
                      )
                    )) OR (?1='agent' AND (
                      b.pm_alias=?2 OR EXISTS (
                         SELECT 1 FROM assistants a
                         WHERE a.org=b.org AND a.sub=b.sub AND a.alias=?2 AND a.state='active'
                      ) OR EXISTS (
                         SELECT 1 FROM job_subscribers s
                         JOIN assistants a ON a.org=s.org AND a.sub=s.sub AND a.state='active'
                         JOIN assist_job_shares h ON h.job=s.job AND h.org=s.org
                         WHERE s.job=b.job AND s.org=b.org AND a.alias=?2
                      )
                    ))
                  ) THEN 1 ELSE 0 END AS readable
                FROM bound b
             )
             SELECT d.job, d.owners, t.id, t.assignee, d.issue, d.provenance
             FROM decisions d LEFT JOIN tasks t ON t.job_id=d.job
             WHERE d.readable=0"
            ),
            params![kind, principal, subject],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, i64>(5)?,
                ))
            },
        )?;
        let mut denied = PrivateJobDenials::default();
        for (job, owners, task, assignee, issue, provenance) in rows {
            denied.jobs.insert(job);
            if let Some(issue) = issue {
                denied.issues.insert(issue);
            }
            if let Some(task) = task {
                // The assignee exception needs a trusted, exactly-matched
                // provenance: an interrupted promotion reveals no task.
                if provenance != 1
                    || owners != 1
                    || kind != "agent"
                    || assignee.as_deref() != Some(principal)
                {
                    denied.tasks.insert(task);
                }
            }
        }
        Ok(denied)
    }

    /// Did `(org, sub)` create `job` through a recorded request — the owner
    /// side of the read ACL (with `job_is_subscriber`).
    pub fn assist_request_owns(&self, org: &str, sub: &str, job: &str) -> Result<bool> {
        let conn = self.conn();
        let mut stmt =
            conn.prepare("SELECT 1 FROM assist_requests WHERE job=? AND org=? AND sub=? LIMIT 1")?;
        stmt.exists(params![job, org, sub]).map_err(Into::into)
    }

    /// Does `job` have ANY member-request provenance — a canonical
    /// `assist_requests` ledger row OR the durable accepted queue row whose
    /// planned canonical job id names it (including incomplete and completed
    /// requests)? Exact indexed `EXISTS` over both, so duplicate/ambiguous
    /// ledger rows still answer `true`, and a crash after job creation but
    /// before the ledger bind is still provably member-owned. A delivery
    /// reader must treat `true` as member-private and fail closed; this API
    /// never infers provenance from an id prefix. DB errors propagate.
    #[doc(hidden)]
    pub fn assist_job_has_request(&self, job: &str) -> Result<bool> {
        let conn = self.conn();
        conn.query_row(
            "SELECT EXISTS(
                 SELECT 1 FROM assist_requests WHERE job=?1
                 UNION ALL
                 SELECT 1 FROM assist_request_queue WHERE job_id=?1
             )",
            params![job],
            |row| row.get::<_, i64>(0),
        )
        .map(|found| found != 0)
        .map_err(Into::into)
    }

    // ---- idempotent job request ledger --------------------------------

    /// The canonical job a `(org, sub, request_key)` maps to, or `None`.
    pub fn assist_request_job(
        &self,
        org: &str,
        sub: &str,
        request_key: &str,
    ) -> Result<Option<String>> {
        let conn = self.conn();
        match conn.query_row(
            "SELECT job FROM assist_requests WHERE org=? AND sub=? AND request_key=?",
            params![org, sub, request_key],
            |r| r.get(0),
        ) {
            Ok(job) => Ok(Some(job)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    // ---- durable accepted request queue (CAD-2215) --------------------

    /// Accept one member job request durably, before any job publication.
    /// `INSERT OR IGNORE` makes the `(org, sub, request_key)` triple the
    /// single acceptance point: a replay never rewrites the winner's text
    /// and never retargets its issue — a replay naming a different issue
    /// refuses inside this transaction, with no write. Returns the stored
    /// record (the acceptance winner), whose `job` is derived from the
    /// canonical ledger.
    #[allow(clippy::too_many_arguments)]
    pub fn assist_request_enqueue(
        &self,
        org: &str,
        sub: &str,
        request_key: &str,
        issue: &str,
        title: &str,
        body: &str,
        acceptance: &str,
        credential_id: &str,
    ) -> Result<AssistRequestQueued> {
        let now = crate::store::time::now_epoch() as f64;
        // Derive the canonical job id ONCE, at acceptance, so the queue row
        // names the job before any job row exists. A crash after creation
        // but before the ledger bind therefore remains provably this
        // member's, and promotion adopts exactly this id.
        let planned_job_id = assist_job_id(org, sub, request_key);
        self.write_tx(|tx| {
            // `INSERT OR IGNORE` is the cross-process single-acceptance
            // point: a concurrent equivalent (same triple) is a no-op, and
            // the read-back below is the committed winner. A retry with a
            // different issue refuses without rewriting the winner.
            tx.execute(
                "INSERT OR IGNORE INTO assist_request_queue(
                     org, sub, request_key, issue, title, body, acceptance,
                     credential_id, created, last_attempt, job_id)
                 VALUES(?,?,?,?,?,?,?,?,?,?,?)",
                params![
                    org,
                    sub,
                    request_key,
                    issue,
                    title,
                    body,
                    acceptance,
                    credential_id,
                    now,
                    now,
                    planned_job_id
                ],
            )?;
            let stored = Self::queued_in(&*tx, org, sub, request_key)?;
            if stored.issue != issue {
                return Err(Error::rejected(
                    "member job request replay refused: this request_key is already \
                     recorded against a different issue",
                ));
            }
            Ok(stored)
        })
    }

    /// Record one autonomous promotion visit (and its truthful outcome) so
    /// the bounded sweep rotates instead of retrying the same oldest
    /// refused rows forever, and so the owner can observe why a pending
    /// request is not progressing.
    pub fn assist_request_attempted(
        &self,
        org: &str,
        sub: &str,
        request_key: &str,
        outcome: &str,
    ) -> Result<()> {
        let now = crate::store::time::now_epoch() as f64;
        self.write_tx(|tx| {
            tx.execute(
                "UPDATE assist_request_queue SET last_attempt=?, last_outcome=? \
                 WHERE org=? AND sub=? AND request_key=?",
                params![now, outcome, org, sub, request_key],
            )?;
            Ok(())
        })
    }

    /// Mark a bound request fully finished: the canonical ledger, the
    /// requester's subscription and the inert notice are all durable.
    /// Idempotent, so a crash after the effects but before this update
    /// converges on the next sweep.
    pub fn assist_request_complete(&self, org: &str, sub: &str, request_key: &str) -> Result<()> {
        self.write_tx(|tx| {
            tx.execute(
                "UPDATE assist_request_queue SET completed=1 \
                 WHERE org=? AND sub=? AND request_key=?",
                params![org, sub, request_key],
            )?;
            Ok(())
        })
    }

    /// Is `record` still the single unambiguous promotion target for its
    /// planned canonical job? Read-only — it writes nothing — and the
    /// caller runs it under `member_job_lock` before ANY promotion effect
    /// and again before final completion.
    ///
    /// It re-reads the durable queue row and requires it to be exactly the
    /// recorded one (same identity, issue, planned job id and original
    /// credential) and still incomplete (`completed=0`). It requires
    /// exactly one queued request to claim the planned job id, and the
    /// ownership ledger for either this identity or this planned job id to
    /// be absent (a queue-only promotion) or exactly one row naming the
    /// same identity AND the same planned job (an interrupted already-bound
    /// recovery). A retargeted or duplicated ledger row, a second request
    /// claiming the planned id, a rewritten queue row, or a row another
    /// promotion already completed all answer `false`, so no effect is
    /// committed against a different request. `completed=1` is not
    /// required for admission; only the effects of a still-unfinished
    /// request may proceed.
    #[doc(hidden)]
    pub fn assist_queue_promotion_unambiguous(&self, record: &AssistRequestQueued) -> Result<bool> {
        if record.planned_job_id.is_empty() {
            return Ok(false);
        }
        let conn = self.conn();
        let (identity, claims, ledger_rows, bound): (i64, i64, i64, i64) = conn.query_row(
            "SELECT
               (SELECT COUNT(*) FROM assist_request_queue q
                 WHERE q.org=?1 AND q.sub=?2 AND q.request_key=?3
                   AND q.issue=?4 AND q.job_id=?5 AND q.credential_id=?6
                   AND q.completed=0),
               (SELECT COUNT(*) FROM assist_request_queue q WHERE q.job_id=?5),
               (SELECT COUNT(*) FROM assist_requests r
                 WHERE r.job=?5 OR (r.org=?1 AND r.sub=?2 AND r.request_key=?3)),
               (SELECT COUNT(*) FROM assist_requests r
                 WHERE r.job=?5 AND r.org=?1 AND r.sub=?2 AND r.request_key=?3)",
            params![
                record.org.as_str(),
                record.sub.as_str(),
                record.request_key.as_str(),
                record.issue.as_str(),
                record.planned_job_id.as_str(),
                record.credential_id.as_str()
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        Ok(identity == 1 && claims == 1 && (ledger_rows == 0 || (ledger_rows == 1 && bound == 1)))
    }

    /// The accepted request for `(org, sub, request_key)`, or `None`.
    pub fn assist_request_queued(
        &self,
        org: &str,
        sub: &str,
        request_key: &str,
    ) -> Result<Option<AssistRequestQueued>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "{QUEUED_SELECT} WHERE q.org=? AND q.sub=? AND q.request_key=?"
        ))?;
        let mut rows = stmt.query_map(params![org, sub, request_key], row_queued)?;
        let first = rows.next().transpose()?;
        if rows.next().transpose()?.is_some() {
            return Err(Error::internal("duplicate accepted member job request"));
        }
        Ok(first)
    }

    /// Every accepted request this owner holds, oldest first. Owner-only:
    /// the caller has already proved the signed member and filters the
    /// rows by its current project scope.
    pub fn assist_requests_queued(&self, org: &str, sub: &str) -> Result<Vec<AssistRequestQueued>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "{QUEUED_SELECT} WHERE q.org=? AND q.sub=? ORDER BY q.created, q.request_key"
        ))?;
        let rows = stmt.query_map(params![org, sub], row_queued)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Pending accepted requests — those not yet fully finished — oldest
    /// attempt first, bounded. Includes a bound row whose subscription/notice
    /// effects did not complete before a crash (`completed=0`), so the
    /// worker's already-bound recovery branch is reachable. A fully finished
    /// request is `completed=1` and no longer selected.
    pub fn assist_requests_pending(&self, limit: usize) -> Result<Vec<AssistRequestQueued>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "{QUEUED_SELECT} WHERE q.completed=0 \
             ORDER BY q.last_attempt, q.created, q.request_key LIMIT ?"
        ))?;
        let rows = stmt.query_map([limit as i64], row_queued)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    fn queued_in(
        conn: &impl StoreConn,
        org: &str,
        sub: &str,
        request_key: &str,
    ) -> Result<AssistRequestQueued> {
        conn.query_opt(
            &format!("{QUEUED_SELECT} WHERE q.org=? AND q.sub=? AND q.request_key=?"),
            params![org, sub, request_key],
            row_queued,
        )?
        .ok_or_else(|| Error::internal("accepted member job request vanished"))
    }

    /// Bind `(org, sub, request_key)` → `job` — the request's canonical
    /// identity, persisted WITH its title/body/acceptance and the
    /// authorization provenance (issuing credential + the pinned
    /// authority revision `1.<job_updated_ms>`) a deferred commit
    /// re-proves and a `member_job_reconcile` must name. `INSERT OR
    /// IGNORE` so a concurrent or replayed request returns the existing
    /// mapping (read back) instead of double-creating; the deferred
    /// consumer never adopts a later mint's credential.
    #[allow(clippy::too_many_arguments)]
    pub fn assist_request_bind(
        &self,
        org: &str,
        sub: &str,
        request_key: &str,
        job: &str,
        title: &str,
        body: &str,
        acceptance: &str,
        credential_id: &str,
    ) -> Result<String> {
        let now = crate::store::time::now_epoch() as f64;
        self.write_tx(|tx| {
            // The initial pinned revision binds the request to the job's
            // `updated` watermark at bind — `1.<ms>`. A moved job bumps
            // the member-visible rev (`assist_job_authority_rev`), so a
            // reconcile must pin the CURRENT one.
            let updated: Option<f64> = tx
                .query_row("SELECT updated FROM jobs WHERE id=?", [job], |r| r.get(0))
                .optional()?;
            let authority_rev = format!("1.{}", rev_millis(updated.unwrap_or(0.0)));
            tx.execute(
                "INSERT OR IGNORE INTO assist_requests(
                    org, sub, request_key, job, title, body, acceptance,
                    credential_id, authority_rev, state, created)
                 VALUES(?,?,?,?,?,?,?,?,?,'requested',?)",
                params![
                    org,
                    sub,
                    request_key,
                    job,
                    title,
                    body,
                    acceptance,
                    credential_id,
                    authority_rev,
                    now
                ],
            )?;
            // The committed winner — this request's canonical job.
            let winner = tx.query_row(
                "SELECT job FROM assist_requests WHERE org=? AND sub=? AND request_key=?",
                params![org, sub, request_key],
                |r| r.get(0),
            )?;
            Ok(winner)
        })
    }

    /// The stored request a deferred commit re-proves — its recorded
    /// provenance (issuing credential + authority revision) is what the
    /// revalidation names, never a caller-supplied value.
    pub fn assist_request_record(
        &self,
        org: &str,
        sub: &str,
        request_key: &str,
    ) -> Result<Option<AssistRequest>> {
        let conn = self.conn();
        match conn.query_row(
            "SELECT org, sub, request_key, job, title, body, acceptance,
                    credential_id, authority_rev, state, created
             FROM assist_requests WHERE org=? AND sub=? AND request_key=?",
            params![org, sub, request_key],
            |r| {
                Ok(AssistRequest {
                    org: r.get("org")?,
                    sub: r.get("sub")?,
                    request_key: r.get("request_key")?,
                    job: r.get("job")?,
                    title: r.get("title")?,
                    body: r.get("body")?,
                    acceptance: r.get("acceptance")?,
                    credential_id: r.get("credential_id")?,
                    authority_rev: r.get("authority_rev")?,
                    state: r.get("state")?,
                    created: r.get("created")?,
                })
            },
        ) {
            Ok(rec) => Ok(Some(rec)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// The request record bound to `job` (the deferred-commit lookup by
    /// job id, for the commit-time revalidation). `None` when the job was
    /// not created through the member request path.
    pub fn assist_request_for_job(&self, job: &str) -> Result<Option<AssistRequest>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT org, sub, request_key, job, title, body, acceptance,
                    credential_id, authority_rev, state, created
             FROM assist_requests WHERE job=? LIMIT 2",
        )?;
        let mut rows = stmt.query_map([job], |r| {
            Ok(AssistRequest {
                org: r.get("org")?,
                sub: r.get("sub")?,
                request_key: r.get("request_key")?,
                job: r.get("job")?,
                title: r.get("title")?,
                body: r.get("body")?,
                acceptance: r.get("acceptance")?,
                credential_id: r.get("credential_id")?,
                authority_rev: r.get("authority_rev")?,
                state: r.get("state")?,
                created: r.get("created")?,
            })
        })?;
        let first = rows.next().transpose()?;
        if rows.next().transpose()?.is_some() {
            return Err(crate::error::Error::rejected(
                "ambiguous member job ownership",
            ));
        }
        Ok(first)
    }

    // ---- deduplicated stall checks ------------------------------------

    /// At most one OPEN stall check per (job, revision): `INSERT OR
    /// IGNORE` — the check exists or is created. `Ok(true)` when this
    /// call created the open check (the supervisor should act on it);
    /// `Ok(false)` when an unresolved check already stands (dedup).
    pub fn assist_stall_mark(&self, job: &str, revision: i64) -> Result<bool> {
        let now = crate::store::time::now_epoch() as f64;
        self.write_tx(|tx| {
            // Resolve any prior (older-revision) open checks for this job;
            // a check is bound to the revision it observed.
            tx.execute(
                "UPDATE assist_stall_checks SET state='resolved', resolved=? \
                 WHERE job=? AND revision<>? AND state='open'",
                params![now, job, revision],
            )?;
            let n = tx.execute(
                "INSERT OR IGNORE INTO assist_stall_checks(job, revision, state, created) \
                 VALUES(?,?,'open',?)",
                params![job, revision, now],
            )?;
            Ok(n > 0)
        })
    }

    /// Jobs an assistant-requested lane is still responsible for —
    /// the supervisor scans these (non-terminal job, member-requested).
    pub fn assist_active_jobs(&self) -> Result<Vec<(String, String, String)>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT DISTINCT r.job, r.org, r.sub FROM assist_requests r \
             JOIN jobs j ON j.id = r.job \
             WHERE j.state NOT IN ('done','cancelled','failed')",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// One supervisor sweep over `assist_active_jobs`: for every
    /// non-terminal assist-bound job whose progress watermark (the
    /// job's own `updated`, which every task transition touches) is
    /// older than `stall_secs` — the job's budget, else the daemon
    /// default the PM checkup uses — one `assist_stall` event on the
    /// job's stream, dedup'd per watermark by `assist_stall_mark`.
    /// Revision keys the dedup: a job that moves resets the check, so
    /// the same stall never re-fires while a NEW stall does. Never
    /// dispatches, never widens — read + mark + one event.
    pub fn assist_stall_sweep(&self, default_stall_secs: i64, now: f64) -> Result<u32> {
        let jobs = self.assist_active_jobs()?;
        let mut stalled = 0u32;
        for (job_id, _org, _sub) in jobs {
            // The watermark is the job's `updated` — advanced by every
            // task/verdict/accept that touches the job. Read the job
            // for its bound + watermark in one tx, then mark + event.
            let flagged = self.write_tx(|tx| {
                let row = tx.query_row(
                    "SELECT updated, stall_secs, pm_alias, state FROM jobs WHERE id=?",
                    [job_id.as_str()],
                    |r| {
                        Ok((
                            r.get::<_, f64>(0)?,
                            r.get::<_, Option<i64>>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                        ))
                    },
                );
                let (updated, stall_secs, pm_alias, state) = match row {
                    Ok(v) => v,
                    Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(false),
                    Err(e) => return Err(e.into()),
                };
                if matches!(state.as_str(), "done" | "cancelled" | "failed") {
                    return Ok(false);
                }
                let budget = stall_secs.unwrap_or(default_stall_secs).max(60);
                if now - updated < budget as f64 {
                    return Ok(false);
                }
                let revision = updated as i64;
                // Resolve older-revision checks; open one for this
                // watermark (INSERT OR IGNORE dedups a re-fire).
                tx.execute(
                    "UPDATE assist_stall_checks SET state='resolved', resolved=? \
                     WHERE job=? AND revision<>? AND state='open'",
                    params![now, job_id.as_str(), revision],
                )?;
                let n = tx.execute(
                    "INSERT OR IGNORE INTO assist_stall_checks(job, revision, state, created) \
                     VALUES(?,?,'open',?)",
                    params![job_id.as_str(), revision, now],
                )?;
                if n == 0 {
                    return Ok(false); // already flagged at this watermark
                }
                // CAD-1380 R4: a newly flagged stall also writes inert
                // `assist_intent` rows, keyed by this job's stall revision. The
                // guarded drain queues any private notice. No task fabricated:
                // the job's own initial task is the subject, else the stall
                // stays audit-only (the raw `assist_stall` event above).
                let initial: Option<String> = tx
                    .query_row(
                        "SELECT id FROM tasks WHERE job_id=? ORDER BY created LIMIT 1",
                        [job_id.as_str()],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(task_id) = initial {
                    let job = self.job_in(tx, &job_id)?;
                    let task = self.task_in(tx, &task_id)?;
                    self.assist_intents_for_transition(
                        tx,
                        &job,
                        &task,
                        "stalled",
                        &format!("stall:{revision}"),
                    )?;
                }
                Self::event_scoped(
                    tx,
                    &pm_alias,
                    "assist_stall",
                    json!({
                        "job": job_id,
                        "revision": revision,
                        "stalled_secs": (now - updated) as i64,
                        "budget_secs": budget,
                        "by": "assist-supervisor",
                    }),
                    Some(&job_id),
                    None,
                )?;
                // Route the escalation to every authorized subscriber's
                // OWN assistant alias — the member-facing feed is the
                // subscriber's private conversation stream, never the
                // owner's PM lane alone. The owner's (org,sub) is the
                // `assist_requests` row that minted the job; a
                // subscriber whose binding is not active holds no live
                // alias to escalate to and is skipped.
                let owner: Option<(String, String)> = tx
                    .query_row(
                        "SELECT org, sub FROM assist_requests WHERE job=? LIMIT 1",
                        [job_id.as_str()],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let subs: Vec<(String, String)> = tx.query_vec(
                    "SELECT org, sub FROM job_subscribers WHERE job=?",
                    [job_id.as_str()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                for (sorg, ssub) in subs {
                    if owner
                        .as_ref()
                        .is_some_and(|(o, s)| *o == sorg && *s == ssub)
                    {
                        continue; // the owner is pm_alias — already written
                    }
                    let alias: Option<String> = tx
                        .query_row(
                            "SELECT alias FROM assistants WHERE org=? AND sub=? AND state='active'",
                            params![sorg, ssub],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let Some(sub_alias) = alias {
                        Self::event_scoped(
                            tx,
                            &sub_alias,
                            "assist_stall",
                            json!({
                                "job": job_id,
                                "revision": revision,
                                "stalled_secs": (now - updated) as i64,
                                "budget_secs": budget,
                                "by": "assist-supervisor",
                            }),
                            Some(&job_id),
                            None,
                        )?;
                    }
                }
                Ok(true)
            })?;
            // `Ok(true)` is the tx's report that THIS job newly flagged —
            // the sweep counts only newly-marked checks, so a dedup'd
            // re-fire and an in-budget job never count.
            if flagged {
                stalled += 1;
            }
        }
        Ok(stalled)
    }
}
