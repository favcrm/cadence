use std::sync::Arc;

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::store::schema::Take;
use crate::store::Store;

/// Durable settlement of one exact PTY turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PtyReportState {
    Awaiting,
    Accepted,
    Inactive,
}

/// The durable result marker written by a native PTY result report.
pub const PTY_REPORT_VIA: &str = "pty_report";

/// Proof of this Store's exact durable take, not merely a message id.
/// Only the actor's take can produce this value; ordinary reads cannot.
#[doc(hidden)]
pub struct NativeTurnClaim {
    pub(super) store: Arc<crate::store::seal::GuardState>,
    pub(super) agent_uid: String,
    pub(super) message_seq: i64,
    pub(super) submission_seq: i64,
}

impl NativeTurnClaim {
    pub(in crate::store) fn belongs_to(&self, store: &Store, uid: &str, message_seq: i64) -> bool {
        Arc::ptr_eq(&self.store, &store.seal_state)
            && self.agent_uid == uid
            && self.message_seq == message_seq
    }

    pub(in crate::store) fn submission_seq(&self) -> i64 {
        self.submission_seq
    }
}

#[doc(hidden)]
pub type ActorTake = (Take, Option<NativeTurnClaim>);

// Deterministic cost evidence for recurring read paths. Thread-local so
// unrelated parallel tests cannot add to a caller's measurement.
#[cfg(any(test, all(debug_assertions, feature = "test-seam")))]
thread_local! {
    pub(super) static DECODED_MESSAGES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(any(test, all(debug_assertions, feature = "test-seam")))]
#[cfg_attr(not(test), doc(hidden))]
pub fn take_decoded_messages() -> usize {
    DECODED_MESSAGES.with(|n| n.replace(0))
}

/// The correlated worker result needed by the delivery router, without
/// decoding a kickoff body on every pending-turn check.
#[derive(Debug)]
#[doc(hidden)]
pub struct WorkerTurn {
    pub id: String,
    pub state: String,
    pub sha: Option<String>,
}

/// CAD-1822: the context selection committed atomically with a dispatch
/// enqueue. Only an accepted NEW message row persists it; a duplicate or a
/// rejected envelope writes nothing, so a colliding request cannot retarget a
/// queued turn's context.
pub enum IssueSelection {
    /// The accepted kickoff's `context_pin` payload.
    Pin(Value),
    /// The accepted assignment carries no opted-in pin. A `context_disabled`
    /// marker is written only when the alias already has feature state at this
    /// transaction's commit.
    Disabled { task: String, reason: String },
}

#[derive(Debug, Clone)]
pub struct Message {
    pub seq: i64,
    pub id: String,
    pub alias: String,
    pub body: String,
    pub reply_to: Option<String>,
    pub source: String,
    pub state: String,
    pub turn_id: Option<String>,
    pub result: Option<Value>,
    pub error: Option<String>,
    /// The task this delivery carries (a dispatch kickoff or a
    /// `--task` follow-up). NULL = unattached delivery.
    pub task_id: Option<String>,
    /// The dispatch lane: which issue's kickoff this is, and the
    /// worktree it ran against (CAD-467). Written at send by the
    /// daemon — a tracker's `message` ref is forgeable, so the
    /// reported-duplicate check matches only these. NULL = not a
    /// dispatch's.
    pub issue: Option<String>,
    pub worktree: Option<String>,
    /// Delivery rank (CAD-158): `urgent` is claimed ahead of `normal`.
    pub priority: Priority,
    pub created: f64,
    pub started: Option<f64>,
    pub completed: Option<f64>,
    /// CAD-1353: the stall budget chosen for this dispatch. `None` falls
    /// back to the job default, then the agent's `stall_secs`.
    pub stall_secs: Option<i64>,
    /// CAD-819: the daemon-derived sender participant (uid, label). NULL
    /// on a legacy row, which reads as an unknown sender.
    pub sender_uid: Option<String>,
    pub sender: Option<String>,
    pub recipient_uid: Option<String>,
    pub recipient: Option<String>,
    /// The original message a routed copy answers (CAD-819).
    pub origin: Option<String>,
}

pub(in crate::store) fn row_message(row: &rusqlite::Row) -> rusqlite::Result<Message> {
    #[cfg(any(test, all(debug_assertions, feature = "test-seam")))]
    DECODED_MESSAGES.with(|n| n.set(n.get() + 1));
    let result: Option<String> = row.get("result")?;
    Ok(Message {
        seq: row.get("seq")?,
        id: row.get("id")?,
        alias: row.get("alias")?,
        body: row.get("body")?,
        reply_to: row.get("reply_to")?,
        source: row.get("source")?,
        state: row.get("state")?,
        turn_id: row.get("turn_id")?,
        result: result.and_then(|r| serde_json::from_str(&r).ok()),
        error: row.get("error")?,
        task_id: row.get("task_id")?,
        issue: row.get("issue")?,
        worktree: row.get("worktree")?,
        priority: Priority::from_rank(row.get("priority")?),
        created: row.get("created")?,
        started: row.get("started")?,
        completed: row.get("completed")?,
        stall_secs: row.get("stall_secs")?,
        sender_uid: row.get("sender_uid")?,
        sender: row.get("sender")?,
        recipient_uid: row.get("recipient_uid")?,
        recipient: row.get("recipient")?,
        origin: row.get("origin")?,
    })
}

impl Message {
    /// A daemon-routed delivery to a `reply_to` target — a worker's
    /// result (`worker_result`), an informational fence/closure
    /// notice (`worker_notice`), or a job notification (`job_event`).
    /// Routed copies carry no `reply_to`, are fire-and-forget on the
    /// recipient, and must never fence or become the recipient's own
    /// turn result.
    pub fn is_routed(&self) -> bool {
        matches!(
            self.source.as_str(),
            "worker_result" | "worker_notice" | "job_event"
        )
    }

    /// CAD-250: an operator/PM `send --nudge` — steering pasted into a
    /// live pty pane without owning a turn. Fire-and-forget like a routed
    /// notification: it passes the one-turn hold, never becomes `running`
    /// or `awaiting_report`, owes no report, and its `unknown` (an
    /// unconfirmed paste) never fences the agent.
    pub fn is_nudge(&self) -> bool {
        self.source == NUDGE_SOURCE
    }

    /// CAD-810: a daemon-origin topic notice. It never owns a turn and never
    /// reaches the provider: the claim consumes it in the store (see
    /// `take_queued_app_proven`), so `holds_turn` and `is_routed` stay false.
    pub fn is_topic_notice(&self) -> bool {
        self.source == crate::proto::TOPIC_NOTICE_SOURCE
    }

    /// CAD-250: a report-owing turn whose paste was delivered and that
    /// has no result report yet — `running` with the pty `submitted`
    /// marker (an ack keeps the marker). Derived, never stored: routed
    /// notifications complete at paste, and managed turns never carry
    /// the marker, so only a pty turn waiting on `message result` is
    /// ever `awaiting_report`.
    pub fn awaiting_report(&self) -> bool {
        self.state == "running"
            && !self.is_routed()
            && self
                .result
                .as_ref()
                .and_then(|r| r.get("status"))
                .and_then(Value::as_str)
                == Some("submitted")
    }

    /// CAD-250: the row holds its actor's one turn — `running` and not a
    /// turnless delivery (routed notice or nudge). Exactly what
    /// `take_queued`'s hold matches, and what the report bound covers, so
    /// no row can hold the queue without a bound — including a pty row
    /// adopted before its `submitted` marker landed.
    pub fn holds_turn(&self) -> bool {
        self.state == "running" && !self.is_routed() && !self.is_nudge()
    }

    /// When the report bound's clock started for a turn-holding row: the
    /// delivery (`started`, else `created`), restarted by the latest valid
    /// ack — an ack is the worker's own report that it holds the turn —
    /// and by an `agent recover-submit` Enter (CAD-152), which is when a
    /// lost submit's turn really reaches the worker. `None` for any other
    /// row.
    pub fn report_clock(&self) -> Option<f64> {
        if !self.holds_turn() {
            return None;
        }
        let delivered = self.started.unwrap_or(self.created);
        let stamp = |ptr: &str| {
            self.result
                .as_ref()
                .and_then(|r| r.pointer(ptr))
                .and_then(Value::as_f64)
        };
        Some(
            [stamp("/ack/at"), stamp("/recovered/at")]
                .into_iter()
                .flatten()
                .fold(delivered, f64::max),
        )
    }

    /// The report bound has run out at `now` — `bound == 0` disables it.
    pub fn report_overdue(&self, bound: u64, now: f64) -> bool {
        bound > 0
            && self
                .report_clock()
                .is_some_and(|clock| now - clock >= bound as f64)
    }

    pub fn to_json(&self) -> Value {
        let mut j = json!({
            "seq": self.seq, "id": self.id, "alias": self.alias,
            "body": self.body, "reply_to": self.reply_to, "source": self.source,
            "state": self.state, "turn_id": self.turn_id,
            "result": self.result, "error": self.error,
            "task_id": self.task_id,
            "issue": self.issue, "worktree": self.worktree,
            "created": self.created, "started": self.started,
            "completed": self.completed,
        });
        if self.source == "app_run_dispatch" {
            j["body"] = json!("[app-owned material: use authorized run surfaces]");
            j["result"] = Value::Null;
            j["error"] = self
                .error
                .as_ref()
                .map(|_| json!("app turn failed; inspect authorized run surfaces"))
                .unwrap_or(Value::Null);
        }
        // Derived and additive: present only on a delivered, unreported
        // pty turn, so every existing reader of `state` is unchanged.
        if self.awaiting_report() {
            j["awaiting_report"] = json!(true);
        }
        if self.is_nudge() {
            j["nudge"] = json!(true);
        }
        // Additive like `nudge`: only a non-default rank is shown.
        if self.priority != Priority::Normal {
            j["priority"] = json!(self.priority.as_str());
        }
        j
    }
}

/// CAD-250: how long a delivered pty turn may wait on its report before
/// it goes `unknown` (agent param `report_timeout_secs`; `0` disables).
pub const DEFAULT_REPORT_TIMEOUT_SECS: u64 = 7200;

/// The agent's report bound: `params.report_timeout_secs` (an integer or
/// a digit string, as `agent set` stores it), else the default.
pub fn report_timeout_secs(params: Option<&Value>) -> u64 {
    params
        .and_then(|p| p.get("report_timeout_secs"))
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
        .unwrap_or(DEFAULT_REPORT_TIMEOUT_SECS)
}

/// The `source` of a `send --nudge` delivery ([`Message::is_nudge`]).
pub const NUDGE_SOURCE: &str = "nudge";

/// CAD-158: a queued message's delivery rank, stored as the
/// `messages.priority` integer. `take_queued` claims `urgent` ahead of
/// every `normal` row — FIFO within a rank — but only at a safe
/// boundary: the one-running-turn hold (CAD-250) and the pty submission
/// gate apply to it unchanged, so it never interrupts a running turn
/// or an open approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Priority {
    #[default]
    Normal,
    Urgent,
}

impl Priority {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "normal" => Ok(Priority::Normal),
            "urgent" => Ok(Priority::Urgent),
            other => Err(Error::rejected(format!(
                "priority must be normal or urgent, not '{other}'"
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Priority::Normal => "normal",
            Priority::Urgent => "urgent",
        }
    }

    pub(super) fn rank(self) -> i64 {
        match self {
            Priority::Normal => 0,
            Priority::Urgent => 1,
        }
    }

    pub(super) fn from_rank(rank: i64) -> Self {
        if rank > 0 {
            Priority::Urgent
        } else {
            Priority::Normal
        }
    }
}

/// The one delivery order of an agent's queue — rank, then arrival.
/// `take_queued` claims by it and `queued_head` (the stall watch) reads
/// the same head.
pub(super) const QUEUE_ORDER_SQL: &str = "ORDER BY priority DESC, seq";

/// CAD-158: how a send steers the recipient's queue — its rank, and the
/// still-queued messages it atomically replaces. `by`/`by_kind` is the
/// daemon-derived caller, stamped on every superseded row.
#[derive(Debug, Clone, Copy)]
pub struct Steer<'a> {
    pub priority: Priority,
    pub supersedes: &'a [String],
    pub by: &'a str,
    pub by_kind: &'a str,
}

impl Steer<'_> {
    /// A plain send: normal rank, replaces nothing.
    pub const NONE: Steer<'static> = Steer {
        priority: Priority::Normal,
        supersedes: &[],
        by: "",
        by_kind: "",
    };

    pub fn is_steering(&self) -> bool {
        self.priority != Priority::Normal || !self.supersedes.is_empty()
    }
}

/// Sources that never own a turn — [`Message::is_routed`] plus
/// [`Message::is_nudge`]; they pass the one-turn hold and never hold it.
pub(super) const TURNLESS_SOURCES_SQL: &str =
    "('worker_result','worker_notice','job_event','nudge','topic_notice')";

/// The `unknown` rows that fence an agent: every one except a nudge's,
/// whose unconfirmed paste belongs to no turn (CAD-250).
pub(in crate::store) const FENCING_UNKNOWN_SQL: &str = "state='unknown' AND source != 'nudge'";

/// CAD-818: a topic notice that the claim has made `available` or `refused`
/// is history, not work — it never owns a turn and cannot be dispatched.
/// Only the `topic_notice` source ends this way; every other row keeps its
/// `state NOT IN (terminal)` classification.
pub(super) const NOTICE_ENDED_SQL: &str =
    "(source = 'topic_notice' AND state IN ('available','refused'))";

/// Columns for [`Store::message_index`]. Body, result, error, and
/// `turn_id` are not selected.
pub(super) const INDEX_COLS: &str =
    "seq, id, alias, state, source, sender, reply_to, task_id, issue, \
     priority, created, started, completed, length(body), \
     CASE WHEN state='running' \
          AND source NOT IN ('worker_result','worker_notice','job_event','nudge','topic_notice') \
          AND json_valid(result) AND json_extract(result,'$.status')='submitted' \
          THEN 1 ELSE 0 END";

// A message is in scope only when its own issue and its task's job issue,
// when both exist, agree. An unbound or missing task never supplies a scope.
pub(in crate::store) const INDEX_PROJECT_FILTER: &str = " AND EXISTS (
    SELECT 1 FROM (SELECT ? AS scope) visible
    WHERE COALESCE(messages.issue, (
        SELECT jobs.issue_id FROM tasks JOIN jobs ON jobs.id=tasks.job_id
        WHERE tasks.id=messages.task_id
    )) IN (SELECT value FROM json_each(visible.scope, '$.issues'))
    AND (messages.task_id IS NULL OR NOT EXISTS (
        SELECT 1 FROM json_each(visible.scope, '$.denied_tasks')
        WHERE value=messages.task_id
    ))
    AND (messages.task_id IS NOT NULL OR NOT EXISTS (
        SELECT 1 FROM json_each(visible.scope, '$.denied_issues')
        WHERE value=messages.issue
    ))
    AND (COALESCE(json_extract(visible.scope, '$.exclude_cloud'), 0)=0 OR (
        NOT EXISTS (SELECT 1 FROM cloud_agents WHERE alias=messages.alias)
        AND NOT EXISTS (
            WITH RECURSIVE ancestry(id, origin, source) AS (
                SELECT messages.id, messages.origin, messages.source
                UNION
                SELECT parent.id, parent.origin, parent.source
                FROM ancestry JOIN messages parent ON parent.id=ancestry.origin
                WHERE ancestry.source<>'cloud_agent'
            )
            SELECT 1 FROM ancestry
            WHERE source='cloud_agent'
               OR (origin IS NOT NULL AND NOT EXISTS (
                   SELECT 1 FROM messages parent WHERE parent.id=ancestry.origin
               ))
            UNION ALL
            SELECT 1 WHERE NOT EXISTS (
                SELECT 1 FROM ancestry WHERE origin IS NULL
            )
        )
    ))
    AND (messages.issue IS NULL OR messages.task_id IS NULL OR messages.issue = (
        SELECT jobs.issue_id FROM tasks JOIN jobs ON jobs.id=tasks.job_id
        WHERE tasks.id=messages.task_id
    )))";

#[derive(serde::Serialize)]
pub(super) struct ProjectFilter<'a> {
    issues: &'a [&'a str],
    denied_tasks: Option<&'a std::collections::BTreeSet<String>>,
    denied_issues: Option<&'a std::collections::BTreeSet<String>>,
    exclude_cloud: bool,
}

pub(in crate::store) fn project_filter_json(
    issues: &[&str],
    denied_tasks: Option<&std::collections::BTreeSet<String>>,
    denied_issues: Option<&std::collections::BTreeSet<String>>,
    exclude_cloud: bool,
) -> Result<String> {
    Ok(serde_json::to_string(&ProjectFilter {
        issues,
        denied_tasks,
        denied_issues,
        exclude_cloud,
    })?)
}

/// One index row. `body_chars` is SQLite's character length of the stored
/// body; the text itself is not loaded.
#[derive(Debug, Clone, PartialEq)]
pub struct MessageIndex {
    pub seq: i64,
    pub id: String,
    pub alias: String,
    pub state: String,
    pub source: String,
    pub sender: Option<String>,
    pub reply_to: Option<String>,
    pub task_id: Option<String>,
    pub issue: Option<String>,
    pub priority: Priority,
    pub created: f64,
    pub started: Option<f64>,
    pub completed: Option<f64>,
    pub body_chars: i64,
    pub awaiting_report: bool,
}

impl MessageIndex {
    pub fn to_json(&self) -> Value {
        let mut row = json!({
            "seq": self.seq,
            "id": self.id,
            "alias": self.alias,
            "state": self.state,
            "source": self.source,
            "reply_to": self.reply_to,
            "task_id": self.task_id,
            "issue": self.issue,
            "created": self.created,
            "started": self.started,
            "completed": self.completed,
            "body_chars": self.body_chars,
        });
        if let Some(sender) = &self.sender {
            row["from"] = json!(sender);
        }
        if self.priority != Priority::Normal {
            row["priority"] = json!(self.priority.as_str());
        }
        if self.awaiting_report {
            row["awaiting_report"] = json!(true);
        }
        if self.source == NUDGE_SOURCE {
            row["nudge"] = json!(true);
        }
        row
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MessageIndexPage {
    pub rows: Vec<MessageIndex>,
    pub omitted: usize,
}

/// Filters for [`Store::message_index`]. An empty `states` list matches
/// every state. `since` is a message id of this alias or a unix timestamp.
#[derive(Debug, Clone, Copy)]
pub struct MessageIndexQuery<'a> {
    pub states: &'a [String],
    pub from: Option<&'a str>,
    pub source: Option<&'a str>,
    pub since: Option<&'a str>,
    pub limit: usize,
    /// Operator listings include app-dispatch rows. Agent listings do not.
    pub include_app: bool,
    /// None is an operator view; otherwise only these issue bindings are readable.
    pub allowed_issues: Option<&'a [&'a str]>,
    /// Tasks withheld by the member-owned job boundary, when scoped.
    pub denied_tasks: Option<&'a std::collections::BTreeSet<String>>,
    /// Issue-only messages cannot be attributed when these issues include
    /// private jobs outside the reader's authority.
    pub denied_issues: Option<&'a std::collections::BTreeSet<String>>,
    pub exclude_cloud: bool,
}

#[derive(Clone)]
pub(super) enum Bind {
    Text(String),
    Real(f64),
    Int(i64),
}

impl rusqlite::types::ToSql for Bind {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        match self {
            Bind::Text(value) => value.to_sql(),
            Bind::Real(value) => value.to_sql(),
            Bind::Int(value) => value.to_sql(),
        }
    }
}

pub(super) fn scoped_message_seq(
    conn: &rusqlite::Connection,
    alias: &str,
    id: &str,
    allowed_issues: Option<&str>,
) -> Result<Option<i64>> {
    let seq = match allowed_issues {
        Some(issues) => conn
            .query_row(
                &format!("SELECT seq FROM messages WHERE alias=?1 AND id=?2{INDEX_PROJECT_FILTER}"),
                params![alias, id, issues],
                |row| row.get(0),
            )
            .optional()?,
        None => conn
            .query_row(
                "SELECT seq FROM messages WHERE alias=?1 AND id=?2",
                params![alias, id],
                |row| row.get(0),
            )
            .optional()?,
    };
    Ok(seq)
}

pub(super) fn index_query(
    conn: &rusqlite::Connection,
    sql: &str,
    binds: &[Bind],
) -> Result<Vec<MessageIndex>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(binds), row_index)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub(super) fn count_query(conn: &rusqlite::Connection, sql: &str, binds: &[Bind]) -> Result<i64> {
    Ok(conn.query_row(sql, rusqlite::params_from_iter(binds), |row| row.get(0))?)
}

pub(super) fn row_index(row: &rusqlite::Row) -> rusqlite::Result<MessageIndex> {
    let rank: i64 = row.get(9)?;
    let awaiting: i64 = row.get(14)?;
    Ok(MessageIndex {
        seq: row.get(0)?,
        id: row.get(1)?,
        alias: row.get(2)?,
        state: row.get(3)?,
        source: row.get(4)?,
        sender: row.get(5)?,
        reply_to: row.get(6)?,
        task_id: row.get(7)?,
        issue: row.get(8)?,
        priority: Priority::from_rank(rank),
        created: row.get(10)?,
        started: row.get(11)?,
        completed: row.get(12)?,
        body_chars: row.get(13)?,
        awaiting_report: awaiting == 1,
    })
}

/// Enqueue rejects a body over 48_000 bytes. The inlined spec is cut in
/// bytes, on a char boundary, so a multibyte spec cannot blow that limit.
pub const ENQUEUE_BYTES: usize = 48_000;
