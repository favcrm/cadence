//! CAD-1380/AOS-216: member personal-assistant bindings — the daemon-owned
//! record a verified `(org, sub)` member maps to. One row per
//! `(org, sub)`; `alias` names the daemon-registered assistant agent and
//! `conversation_id` the member's principal-scoped conversation. Rows are
//! written only by daemon-side provisioning (`assist_bind`), never by a
//! request field; the `member_as` relay param re-binds to these rows.

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

use super::*;

mod requests_and_scope;

/// The owner-facing id of one accepted member job request. Derived from
/// the same length-prefixed `(org, sub, request_key)` triple the canonical
/// job id uses, under a domain-separated digest: stable across a replay,
/// a promotion and a crash, and never reused for a distinct principal or
/// key. The `request-` prefix keeps it disjoint from every job id.
pub fn assist_request_id(org: &str, sub: &str, request_key: &str) -> String {
    let digest = crate::operator_auth::digest(&format!(
        "assist-request|{}:{}|{}:{}|{}:{}",
        org.len(),
        org,
        sub.len(),
        sub,
        request_key.len(),
        request_key
    ));
    format!("request-{}", &digest[..digest.len().min(24)])
}

/// The canonical job id one request mints. Derived once, at acceptance,
/// from the same length-prefixed principal+key digest the request id uses,
/// so: a replay returns the same id, a crash-adoption finds its own
/// partially-created job, and a delivery reader can prove provenance from
/// the durable queue row even before the `assist_requests` ledger lands.
fn assist_job_id(org: &str, sub: &str, request_key: &str) -> String {
    let key_digest = crate::operator_auth::digest(&format!(
        "{}:{}|{}:{}|{}:{}",
        org.len(),
        org,
        sub.len(),
        sub,
        request_key.len(),
        request_key
    ));
    format!("assist-{}", &key_digest[..key_digest.len().min(24)])
}

/// CAD-2215: a durable accepted member job request. One row per
/// `(org, sub, request_key)`, written BEFORE any job publication so an
/// occupied issue yields a pending request instead of an
/// occupancy-dependent refusal. `job` is derived from the canonical
/// `assist_requests` ledger at read time, so acceptance and promotion can
/// never disagree after a crash: a job row without its ledger is adopted
/// by the request's own deterministic job id, and a ledger row is one job.
#[derive(Debug, Clone)]
pub struct AssistRequestQueued {
    pub org: String,
    pub sub: String,
    pub request_key: String,
    pub request_id: String,
    /// The canonical job id this request WILL mint, persisted at
    /// acceptance before any job row exists. It is never exposed to the
    /// member (the receipt has only `request_id`); it is the crash-proof
    /// provenance a delivery reader can match.
    pub planned_job_id: String,
    pub issue: String,
    pub title: String,
    pub body: String,
    pub acceptance: String,
    /// The issuing credential the request was minted under — the ORIGINAL
    /// provenance a later promotion re-proves, never the member's latest.
    pub credential_id: String,
    pub created: f64,
    /// Last autonomous promotion visit; ordering this first bounds
    /// starvation by permanently refused older rows.
    pub last_attempt: f64,
    /// Last sweep outcome for a still-pending request:
    /// `pending` (issue held / tracker busy), `refused` (authority,
    /// original-credential or service-bearer refusal) or `failed`.
    /// Never names another job or its occupancy.
    pub last_outcome: Option<String>,
    /// Durable completion flag: `0` until the canonical job's ledger bind
    /// AND its idempotent subscription/notice have all succeeded. A crash
    /// between the bind and those effects leaves `0`, so the worker keeps
    /// selecting the bound row and finishes it after re-proving the
    /// original credential.
    pub completed: bool,
    /// `Some(job)` once promoted; `None` while the issue is occupied.
    pub job: Option<String>,
}

/// A stored member job request — the provenance a deferred commit
/// re-proves at effect time (SEC-002 / RISK-001).
#[derive(Debug, Clone)]
pub struct AssistRequest {
    pub org: String,
    pub sub: String,
    pub request_key: String,
    pub job: String,
    pub title: Option<String>,
    pub body: Option<String>,
    pub acceptance: Option<String>,
    /// The issuing credential the request was minted under — the
    /// revalidation names THIS credential, never a later mint's.
    pub credential_id: Option<String>,
    pub authority_rev: Option<String>,
    /// `requested` | `awaiting_approval` | `dispatched` | `done`.
    pub state: String,
    pub created: f64,
}

#[doc(hidden)]
pub enum PrivateJobReader<'a> {
    User { org: &'a str, sub: &'a str },
    Agent(&'a str),
    Unproven,
}

#[derive(Debug, Default, PartialEq, Eq)]
#[doc(hidden)]
pub struct PrivateJobDenials {
    pub jobs: std::collections::BTreeSet<String>,
    pub tasks: std::collections::BTreeSet<String>,
    /// Issue-only messages cannot prove they are unrelated to these jobs.
    pub issues: std::collections::BTreeSet<String>,
    /// A human/anonymous relay cannot borrow the board's cloud identity.
    pub exclude_cloud: bool,
}

impl PrivateJobDenials {
    #[doc(hidden)]
    pub fn hides_message(&self, message: &super::Message) -> bool {
        match message.task_id.as_deref() {
            Some(task) => self.tasks.contains(task),
            None => message
                .issue
                .as_deref()
                .is_some_and(|issue| self.issues.contains(issue)),
        }
    }
}

/// A stored member-assistant binding.
#[derive(Debug, Clone)]
pub struct AssistantBinding {
    pub org: String,
    pub sub: String,
    pub assistant_id: String,
    pub alias: String,
    pub conversation_id: Option<String>,
    /// `active` | `archived` | `revoked`.
    pub state: String,
    /// The platform authority revision this binding last proved against —
    /// bumped on revalidation so effect-time checks see membership drift.
    pub authority_rev: Option<String>,
    pub created: f64,
    pub updated: f64,
    /// `pending` | `complete` | `skipped` | `deferred` (CAD-1420).
    pub bootstrap_state: String,
    pub bootstrap_template_version: i64,
    /// Compare-and-set counter: every accepted bootstrap write bumps it.
    pub bootstrap_revision: i64,
}

/// The lifecycle/profile mutation committed under one bootstrap revision fence.
pub struct AssistantBootstrapUpdate<'a> {
    pub action: &'a str,
    pub expected_revision: i64,
    pub look: Option<&'a str>,
}

/// The pin prefix of a stored `assist_requests.authority_rev` —
/// `"<pin>.<job_updated_ms>"`. The pin is the sequence the reconcile
/// bumps; the suffix is a watermark snapshot, not authority. A legacy
/// or hand-written value that does not parse yields pin `0`.
fn rev_pin(stored: Option<&str>) -> String {
    stored
        .and_then(|s| s.split('.').next().map(str::to_string))
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
        .unwrap_or_else(|| "0".to_string())
}

/// The next pin — a decimal counter, never reused.
fn pin_next(pin: &str) -> String {
    pin.parse::<u64>().map(|n| n + 1).unwrap_or(1).to_string()
}

/// The job watermark component — whole milliseconds, stable across the
/// float epoch boundary a stringified `f64` would wobble on.
fn rev_millis(updated: f64) -> i64 {
    (updated * 1000.0) as i64
}

/// The owner-facing accepted-request projection: the queue row plus the
/// canonical job (`NULL` while pending) derived from `assist_requests`.
const QUEUED_SELECT: &str = "SELECT q.org AS org, q.sub AS sub,
        q.request_key AS request_key, q.issue AS issue, q.title AS title,
        q.body AS body, q.acceptance AS acceptance,
        q.credential_id AS credential_id, q.created AS created,
        q.last_attempt AS last_attempt, q.last_outcome AS last_outcome,
        q.completed AS completed, q.job_id AS planned_job_id, r.job AS job
     FROM assist_request_queue q
     LEFT JOIN assist_requests r
       ON r.org=q.org AND r.sub=q.sub AND r.request_key=q.request_key";

fn row_queued(row: &rusqlite::Row) -> rusqlite::Result<AssistRequestQueued> {
    let org: String = row.get("org")?;
    let sub: String = row.get("sub")?;
    let request_key: String = row.get("request_key")?;
    Ok(AssistRequestQueued {
        request_id: assist_request_id(&org, &sub, &request_key),
        planned_job_id: row.get("planned_job_id")?,
        org,
        sub,
        request_key,
        issue: row.get("issue")?,
        title: row.get("title")?,
        body: row.get("body")?,
        acceptance: row.get("acceptance")?,
        credential_id: row.get("credential_id")?,
        created: row.get("created")?,
        last_attempt: row.get("last_attempt")?,
        last_outcome: row.get("last_outcome")?,
        completed: row.get::<_, i64>("completed")? != 0,
        job: row.get("job")?,
    })
}

fn row_binding(row: &rusqlite::Row) -> rusqlite::Result<AssistantBinding> {
    Ok(AssistantBinding {
        org: row.get("org")?,
        sub: row.get("sub")?,
        assistant_id: row.get("assistant_id")?,
        alias: row.get("alias")?,
        conversation_id: row.get("conversation_id")?,
        state: row.get("state")?,
        authority_rev: row.get("authority_rev")?,
        created: row.get("created")?,
        updated: row.get("updated")?,
        bootstrap_state: row.get("bootstrap_state")?,
        bootstrap_template_version: row.get("bootstrap_template_version")?,
        bootstrap_revision: row.get("bootstrap_revision")?,
    })
}

/// The local provenance a preflight captured for an assist-bound dispatch.
/// Carried into the fenced transaction so a revocation, removal or re-mint
/// between preflight and commit refuses, never silently kicks off.
#[derive(Debug, Clone)]
pub struct AssistDispatchExpect {
    pub org: String,
    pub sub: String,
    pub assistant_id: String,
    pub alias: String,
    /// The ORIGINAL ledger credential (`assist_requests.credential_id`).
    /// Never borrowed from the current binding.
    pub credential_id: Option<String>,
    pub job: String,
}

impl AssistantBinding {
    /// Live iff `active` — `archived`/`revoked` bindings refuse effects but
    /// keep history.
    pub fn is_active(&self) -> bool {
        self.state == "active"
    }

    pub fn to_json(&self) -> Value {
        json!({
            "org": self.org,
            "sub": self.sub,
            "assistant_id": self.assistant_id,
            "alias": self.alias,
            "conversation_id": self.conversation_id,
            "state": self.state,
            "authority_rev": self.authority_rev,
            "created": self.created,
            "updated": self.updated,
            "bootstrap_state": self.bootstrap_state,
            "bootstrap_template_version": self.bootstrap_template_version,
            "bootstrap_revision": self.bootstrap_revision,
        })
    }
}

impl Store {
    /// Re-read the ledger row and binding inside the caller's fenced
    /// transaction. Every field of the captured tuple must still match and the
    /// binding must be active; otherwise refuse without writing.
    pub(super) fn assist_expect_in(
        &self,
        conn: &impl StoreConn,
        expect: &AssistDispatchExpect,
    ) -> Result<()> {
        let refused = |why: &str| {
            Error::rejected(format!(
                "task dispatch refused: the assist-bound job's {why} changed or was revoked \
                 between preflight and commit (CAD-1380)"
            ))
        };
        let ledger = conn
            .query_opt(
                "SELECT org, sub, credential_id FROM assist_requests WHERE job=? \
                 ORDER BY created LIMIT 1",
                [&expect.job],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                },
            )?
            .ok_or_else(|| refused("ledger row"))?;
        if ledger.0 != expect.org || ledger.1 != expect.sub || ledger.2 != expect.credential_id {
            return Err(refused("ledger provenance"));
        }
        let binding = conn
            .query_opt(
                "SELECT * FROM assistants WHERE org=? AND sub=?",
                params![expect.org, expect.sub],
                row_binding,
            )?
            .ok_or_else(|| refused("binding"))?;
        if !binding.is_active()
            || binding.assistant_id != expect.assistant_id
            || binding.alias != expect.alias
        {
            return Err(refused("binding"));
        }
        Ok(())
    }

    /// The binding for `(org, sub)`, or `None`.
    pub fn assistant_binding(&self, org: &str, sub: &str) -> Result<Option<AssistantBinding>> {
        let conn = self.conn();
        match conn.query_row(
            "SELECT * FROM assistants WHERE org=? AND sub=?",
            params![org, sub],
            row_binding,
        ) {
            Ok(b) => Ok(Some(b)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// The binding for `(org, assistant_id)`, or `None` — used to refuse a
    /// member reaching another principal's assistant.
    pub fn assistant_by_id(
        &self,
        org: &str,
        assistant_id: &str,
    ) -> Result<Option<AssistantBinding>> {
        let conn = self.conn();
        match conn.query_row(
            "SELECT * FROM assistants WHERE org=? AND assistant_id=?",
            params![org, assistant_id],
            row_binding,
        ) {
            Ok(b) => Ok(Some(b)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// The binding by registered agent `alias` — the daemon's source-
    /// verified "is this alias a bound member assistant" check for the
    /// agent-class gate (`member_assist_policy`). One row, or `None`.
    pub fn assistant_for_alias(&self, alias: &str) -> Result<Option<AssistantBinding>> {
        let conn = self.conn();
        match conn.query_row(
            "SELECT * FROM assistants WHERE alias=?",
            params![alias],
            row_binding,
        ) {
            Ok(b) => Ok(Some(b)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// List all currently active member-assistant bindings.
    pub fn list_active_assistant_bindings(&self) -> Result<Vec<AssistantBinding>> {
        let conn = self.conn();
        Ok(conn.query_vec(
            "SELECT * FROM assistants WHERE state='active' ORDER BY created, assistant_id",
            [],
            row_binding,
        )?)
    }

    /// Provision or refresh the binding. Daemon-only (the `member_as` proof
    /// gates the caller). Idempotent per `(org, sub)`: re-provisioning a live
    /// binding returns the existing row; a `revoked`/`archived` one returns
    /// `Err` rather than silently reviving stale authority.
    pub fn assistant_bind(
        &self,
        org: &str,
        sub: &str,
        assistant_id: &str,
        alias: &str,
        authority_rev: Option<&str>,
    ) -> Result<AssistantBinding> {
        let now = crate::store::time::now_epoch() as f64;
        self.write_tx(|tx| {
            if let Ok(existing) = tx.query_row(
                "SELECT * FROM assistants WHERE org=? AND sub=?",
                params![org, sub],
                row_binding,
            ) {
                if !existing.is_active() {
                    return Err(Error::rejected(format!(
                        "assistant binding for this member is {}; it is not \
                         revived by a request — re-provision through the platform",
                        existing.state
                    )));
                }
                // CAD-1420 CAS: the stored tuple IS the member's canonical
                // identity — a caller naming a different assistant_id or
                // alias for the same (org, sub) is a conflict the
                // transaction refuses, never a silent adoption of a
                // divergent binding.
                if existing.assistant_id != assistant_id || existing.alias != alias {
                    return Err(Error::rejected(
                        "assistant binding for this member already exists under a \
                         different assistant/alias — a conflicting tuple is refused, \
                         never rewritten",
                    ));
                }
                // Refresh the proven authority revision; idempotent.
                tx.execute(
                    "UPDATE assistants SET authority_rev=COALESCE(?,authority_rev), \
                     updated=? WHERE org=? AND sub=?",
                    params![authority_rev, now, org, sub],
                )?;
                return Ok(existing);
            }
            // CAD-1420: a NEW binding's daemon-derived alias must not collide
            // with a row already registered as an ordinary agent — checked in
            // this same transaction so a racing registration or a squatting
            // worker is refused, never adopted as the member's assistant.
            let alias_taken: bool = tx
                .query_opt("SELECT 1 FROM agents WHERE alias=?", [alias], |_| Ok(()))?
                .is_some();
            if alias_taken {
                return Err(Error::rejected(format!(
                    "assistant alias '{alias}' is already registered — the binding \
                     refuses rather than adopt an ordinary agent"
                )));
            }
            tx.execute(
                "INSERT INTO assistants(org, sub, assistant_id, alias, state, \
                 authority_rev, created, updated) VALUES(?,?,?,?,'active',?,?,?)",
                params![org, sub, assistant_id, alias, authority_rev, now, now],
            )?;
            let binding = tx.query_row(
                "SELECT * FROM assistants WHERE org=? AND sub=?",
                params![org, sub],
                row_binding,
            )?;
            Ok(binding)
        })
    }

    /// CAD-1420: apply one bootstrap lifecycle transition as a compare-and-set
    /// inside one fenced write. Every guard reads the rows INSIDE the same
    /// transaction: the message still `running` under `turn_token` for this
    /// alias, its immutable member stamp equal to `expect` (org, sub,
    /// assistant, original credential), the generation-current agent, the
    /// binding active for the same tuple, and `bootstrap_revision` equal to
    /// `expected_revision`. Only then does `apply_files` run (local profile
    /// files, no network), the owning agent's `params.look` is pinned when
    /// `look` is given, and only after both succeed is the state written.
    /// Unknown actions or states refuse before any effect. Any refusal writes
    /// nothing and returns the error unchanged.
    pub fn assistant_bootstrap_apply(
        &self,
        expect: &AssistDispatchExpect,
        message_id: &str,
        turn_token: &str,
        update: AssistantBootstrapUpdate<'_>,
        apply_files: impl FnOnce() -> Result<()>,
    ) -> Result<AssistantBinding> {
        let AssistantBootstrapUpdate {
            action,
            expected_revision,
            look,
        } = update;
        let now = crate::store::time::now_epoch() as f64;
        self.write_tx(|tx| {
            let refused = |why: &str| Error::rejected(format!("bootstrap refused: {why}"));
            let (state, msg_alias, turn): (String, String, Option<String>) = tx
                .query_row(
                    "SELECT state, alias, turn_id FROM messages WHERE id=?",
                    [message_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .map_err(|_| refused("the message is unknown"))?;
            if state != "running"
                || turn.as_deref() != Some(turn_token)
                || msg_alias != expect.alias
            {
                return Err(refused("the message is no longer the running turn"));
            }
            let stamp: (String, String, String, String) = tx
                .query_row(
                    "SELECT e.payload FROM thread_entries e \
                     JOIN threads t ON t.id=e.thread_id \
                     JOIN messages m ON m.id=e.message_id AND m.alias=t.alias \
                     WHERE e.message_id=? AND e.role='member' AND e.kind='message' \
                     ORDER BY e.seq LIMIT 1",
                    [message_id],
                    |r| r.get::<_, Option<String>>(0),
                )
                .ok()
                .flatten()
                .and_then(|p| serde_json::from_str::<Value>(&p).ok())
                .and_then(|v| v.get("member_authority").cloned())
                .and_then(|a| {
                    let f = |k: &str| a.get(k).and_then(Value::as_str).map(str::to_string);
                    Some((
                        f("org")?,
                        f("sub")?,
                        f("assistant_id")?,
                        f("credential_id")?,
                    ))
                })
                .ok_or_else(|| refused("the message has no immutable member stamp"))?;
            if stamp.0 != expect.org
                || stamp.1 != expect.sub
                || stamp.2 != expect.assistant_id
                || Some(stamp.3.as_str()) != expect.credential_id.as_deref()
            {
                return Err(refused("the member stamp does not match this assistant"));
            }
            // The live runtime row, read in this same fenced transaction: the
            // token must still be current for the endpoint's own provider,
            // kind and generation, so a restarted or re-minted endpoint
            // refuses before any profile effect.
            let (provider, kind, generation): (String, String, Option<String>) = tx
                .query_row(
                    "SELECT provider, endpoint_kind, generation FROM agents WHERE alias=?",
                    [&expect.alias],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .map_err(|_| refused("the assistant runtime is not registered"))?;
            if !crate::adapter::registry::turn_token_current(
                &provider,
                &kind,
                generation.as_deref(),
                turn_token,
            ) {
                return Err(refused("the turn token is not current for this endpoint"));
            }
            let binding = tx
                .query_opt(
                    "SELECT * FROM assistants WHERE org=? AND sub=?",
                    params![expect.org, expect.sub],
                    row_binding,
                )?
                .ok_or_else(|| refused("no assistant binding"))?;
            if !binding.is_active()
                || binding.assistant_id != expect.assistant_id
                || binding.alias != expect.alias
            {
                return Err(refused("the assistant binding changed or is not active"));
            }
            if binding.bootstrap_revision != expected_revision {
                return Err(refused(&format!(
                    "stale revision (stored {}, expected {expected_revision})",
                    binding.bootstrap_revision
                )));
            }
            if !matches!(
                binding.bootstrap_state.as_str(),
                "pending" | "complete" | "skipped" | "deferred"
            ) || binding.bootstrap_template_version != 1
            {
                return Err(refused("the stored bootstrap state is unknown"));
            }
            let next_state = match (action, binding.bootstrap_state.as_str()) {
                ("update", state) => state,
                ("complete", "pending") => "complete",
                ("skip", "pending") => "skipped",
                ("defer", "pending") => "deferred",
                ("resume", "deferred") => "pending",
                _ => {
                    return Err(refused(&format!(
                        "'{action}' is not allowed from state '{}'",
                        binding.bootstrap_state
                    )))
                }
            }
            .to_string();
            // REQ-011: an explicit avatar pick is the owning assistant's
            // ordinary `params.look`, written in this same fenced transaction
            // so the projection, the pin and the committed revision move
            // together. No second look store exists.
            let stored_params = if let Some(look) = look {
                let stored: Option<String> = tx
                    .query_row(
                        "SELECT params FROM agents WHERE alias=?",
                        [&expect.alias],
                        |row| row.get::<_, Option<String>>(0),
                    )
                    .optional()?
                    .flatten();
                let mut params = stored
                    .as_deref()
                    .and_then(|text| serde_json::from_str::<Value>(text).ok())
                    .unwrap_or_else(|| json!({}));
                let object = params
                    .as_object_mut()
                    .ok_or_else(|| refused("the assistant runtime's params are not an object"))?;
                object.insert("look".to_string(), json!(look));
                let stored = params.to_string();
                if stored.len() > 4_000 {
                    return Err(refused("the avatar look does not fit the params cap"));
                }
                Some(stored)
            } else {
                None
            };
            // An invalid avatar merge must refuse before any profile file changes.
            apply_files()?;
            if let Some(stored) = stored_params {
                tx.execute(
                    "UPDATE agents SET params=?, updated=? WHERE alias=?",
                    params![stored, now, expect.alias],
                )?;
            }
            tx.execute(
                "UPDATE assistants SET bootstrap_state=?, \
                 bootstrap_revision=bootstrap_revision+1, updated=? \
                 WHERE org=? AND sub=? AND bootstrap_revision=?",
                params![next_state, now, expect.org, expect.sub, expected_revision],
            )?;
            tx.query_row(
                "SELECT * FROM assistants WHERE org=? AND sub=?",
                params![expect.org, expect.sub],
                row_binding,
            )
            .map_err(Into::into)
        })
    }

    /// Set the binding's conversation once the daemon created it.
    pub fn assistant_set_conversation(
        &self,
        org: &str,
        sub: &str,
        conversation_id: &str,
    ) -> Result<()> {
        let now = crate::store::time::now_epoch() as f64;
        self.write_tx(|tx| {
            tx.execute(
                "UPDATE assistants SET conversation_id=?, updated=? WHERE org=? AND sub=?",
                params![conversation_id, now, org, sub],
            )?;
            Ok(())
        })
    }

    /// Record a member's authority revocation — the row stays for history
    /// but `is_active` goes false so every member effect refuses.
    pub fn assistant_revoke(&self, org: &str, sub: &str) -> Result<bool> {
        let now = crate::store::time::now_epoch() as f64;
        self.write_tx(|tx| {
            let n = tx.execute(
                "UPDATE assistants SET state='revoked', updated=? WHERE org=? AND sub=? \
                 AND state='active'",
                params![now, org, sub],
            )?;
            Ok(n > 0)
        })
    }

    // ---- shared-job subscribers ---------------------------------------

    /// Subscribe `(org, sub)` to `job` through their assistant — idempotent.
    pub fn job_subscribe(&self, job: &str, org: &str, sub: &str, assistant_id: &str) -> Result<()> {
        let now = crate::store::time::now_epoch() as f64;
        self.write_tx(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO job_subscribers(job, org, sub, assistant_id, created) \
                 VALUES(?,?,?,?,?)",
                params![job, org, sub, assistant_id, now],
            )?;
            Ok(())
        })
    }

    /// Is `(org, sub)` a subscriber (or may they see this job) — the read ACL.
    pub fn job_is_subscriber(&self, job: &str, org: &str, sub: &str) -> Result<bool> {
        let conn = self.conn();
        match conn.query_row(
            "SELECT 1 FROM job_subscribers WHERE job=? AND org=? AND sub=?",
            params![job, org, sub],
            |_| Ok(()),
        ) {
            Ok(()) => Ok(true),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// CAD-1380 R4: the inert `awaiting_approval` notice for a fresh member
    /// request. Runs after the canonical ledger bind and the requester's
    /// auto-subscription are committed. Subject is the job's real initial task
    /// (`create_job` always creates one); with no task it writes nothing.
    /// Idempotent: the intent key is the same digest a replay recomputes, so a
    /// retry writes no duplicate. Writes intents only; never approves or
    /// dispatches, and never changes the spec, request provenance or CID.
    pub fn assist_request_notice(&self, job: &str) -> Result<()> {
        self.write_tx(|tx| {
            let initial: Option<String> = tx
                .query_row(
                    "SELECT id FROM tasks WHERE job_id=? ORDER BY created LIMIT 1",
                    [job],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(task_id) = initial else {
                return Ok(());
            };
            let job_row = self.job_in(tx, job)?;
            let task = self.task_in(tx, &task_id)?;
            self.assist_intents_for_transition(
                tx,
                &job_row,
                &task,
                "awaiting_approval",
                "request",
            )?;
            Ok(())
        })
    }

    /// CAD-1380 R4: the creation time of the kickoff (`dispatch` or
    /// `job_dispatch`) that delivered `task` to `alias`. `None` when no such
    /// delivery exists, so a missing birth proof fails closed.
    pub fn task_kickoff_created(&self, task: &str, alias: &str) -> Result<Option<f64>> {
        let conn = self.conn();
        match conn.query_row(
            "SELECT created FROM messages WHERE task_id=? AND alias=? \
             AND source IN ('dispatch','job_dispatch') ORDER BY created LIMIT 1",
            params![task, alias],
            |r| r.get(0),
        ) {
            Ok(v) => Ok(Some(v)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// CAD-1380 R4: the final commit for one assist intent. Runs in ONE
    /// short store transaction with NO HTTP inside it. It reloads the pending
    /// intent, requires its immutable tuple (`job`, `task`, `key`) to match the
    /// caller's proof-selected recipient, rechecks the active binding and the
    /// owner-org/owner-or-subscriber ACL, then enqueues through the existing
    /// `enqueue_tx` and sets the intent's terminal status in the same commit.
    /// Returns `Ok(Some(alias))` when a new notice was queued, `Ok(None)` when
    /// the local authority no longer holds (intent finished as `refused`), and
    /// `Ok(None)` for an identical replay that already exists (no new count).
    /// `Err` only for an unexpected store failure; nothing is then finished.
    pub fn commit_assist_intent(
        &self,
        seq: i64,
        recipient: &AssistRecipient,
        body: &str,
        message_id: &str,
        source: &str,
        task_id: &str,
    ) -> Result<Option<String>> {
        self.write_tx(|tx| {
            let payload: String = tx.query_row(
                "SELECT payload FROM events WHERE seq=? AND kind='assist_intent' \
                 AND json_extract(payload,'$.status')='pending'",
                [seq],
                |r| r.get(0),
            )?;
            let p: Value = serde_json::from_str(&payload)
                .map_err(|_| Error::internal("assist intent payload unreadable"))?;
            let field = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or_default();
            // The stored intent must still name this exact subscriber tuple,
            // job and task. Any drift is refused, never rerouted.
            if field("target") != "subscriber"
                || field("job") != recipient.job
                || field("task") != task_id
                || field("org") != recipient.org
                || field("sub") != recipient.sub
                || field("assistant_id") != recipient.assistant_id
            {
                return Err(Error::rejected("assist intent tuple changed"));
            }
            let owner_org: Option<String> = tx
                .query_row(
                    "SELECT org FROM assist_requests WHERE job=? LIMIT 1",
                    [recipient.job.as_str()],
                    |r| r.get(0),
                )
                .optional()?;
            let binding: Option<(String, String, String, String)> = tx
                .query_row(
                    "SELECT alias,org,sub,state FROM assistants WHERE org=? AND assistant_id=?",
                    params![recipient.org, recipient.assistant_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let member_ok = tx
                .query_row(
                    "SELECT 1 FROM job_subscribers WHERE job=? AND org=? AND sub=?",
                    params![recipient.job, recipient.org, recipient.sub],
                    |_| Ok(()),
                )
                .optional()?
                .is_some()
                || tx
                    .query_row(
                        "SELECT 1 FROM assist_requests WHERE job=? AND org=? AND sub=?",
                        params![recipient.job, recipient.org, recipient.sub],
                        |_| Ok(()),
                    )
                    .optional()?
                    .is_some();
            // The binding must still be the alias the proof and confinement
            // check selected: a replacement alias is refused, never routed.
            let authorized = owner_org.as_deref() == Some(recipient.org.as_str())
                && member_ok
                && binding.as_ref().is_some_and(|(alias, org, sub, state)| {
                    alias == &recipient.alias
                        && org == &recipient.org
                        && sub == &recipient.sub
                        && state == "active"
                });
            if !authorized {
                tx.execute(
                    "UPDATE events SET payload=json_set(payload,'$.status','refused') WHERE seq=?",
                    [seq],
                )?;
                return Ok(None);
            }
            let alias = recipient.alias.clone();
            let (duplicate, _) = self.enqueue_tx(
                tx,
                &alias,
                body,
                None,
                message_id,
                source,
                Some(task_id),
                None,
                None,
                &Sender::Unattributed,
                Priority::default(),
                None,
                None,
                None,
            )?;
            tx.execute(
                "UPDATE events SET payload=json_set(payload,'$.status','delivered') WHERE seq=?",
                [seq],
            )?;
            Ok((!duplicate).then_some(alias))
        })
    }

    /// CAD-1380 R4: pending assist-job intents, oldest first, bounded. Each
    /// entry is the intent `events.seq` and its metadata payload. Reads
    /// only; the caller runs the drain outside any connection lock.
    pub fn pending_assist_job_notifications(&self, limit: usize) -> Result<Vec<(i64, Value)>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT seq, payload FROM events \
             WHERE kind='assist_intent' AND json_extract(payload,'$.status')='pending' \
             ORDER BY seq LIMIT ?",
        )?;
        let rows = stmt
            .query_map([limit as i64], |r| {
                let text: String = r.get(1)?;
                let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                Ok((r.get(0)?, value))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// CAD-1380 R4: move one pending assist intent to a terminal status
    /// (`delivered`, `refused` or `unresolved`) in one atomic UPDATE. The
    /// rest of the payload is preserved; only the `status` field changes,
    /// and only while the intent is still `pending`.
    pub fn finish_assist_job_notification(&self, seq: i64, outcome: &str) -> Result<()> {
        if !matches!(outcome, "delivered" | "refused" | "unresolved") {
            return Err(Error::internal("unknown assist intent outcome"));
        }
        self.write_tx(|tx| {
            let n = tx.execute(
                "UPDATE events SET payload=json_set(payload,'$.status',?) \
                 WHERE seq=? AND kind='assist_intent' \
                 AND json_extract(payload,'$.status')='pending'",
                params![outcome, seq],
            )?;
            if n == 0 {
                return Err(Error::rejected(format!(
                    "assist intent {seq} is not pending"
                )));
            }
            Ok(())
        })
    }

    /// Subscribers of `job` — for delivery fan-out (metadata only).
    pub fn job_subscribers(&self, job: &str) -> Result<Vec<(String, String, String)>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT org, sub, assistant_id FROM job_subscribers WHERE job=? ORDER BY created",
        )?;
        let rows = stmt
            .query_map([job], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    // ---- owner-granted job sharing (the subscription entitlement) ------

    /// The owning member enables (or disables) sharing of their own
    /// assist-bound job inside their org — the ONLY way a job becomes
    /// subscribable by a second member. `enabled=false` clears the row;
    /// existing subscriber rows remain recorded but cannot read until sharing
    /// resumes and live member authority is re-proven.
    pub fn assist_job_share(
        &self,
        job: &str,
        org: &str,
        shared_by: &str,
        enabled: bool,
    ) -> Result<()> {
        let now = crate::store::time::now_epoch() as f64;
        self.write_tx(|tx| {
            if enabled {
                tx.execute(
                    "INSERT OR REPLACE INTO assist_job_shares(job, org, shared_by, created) \
                     VALUES(?,?,?,?)",
                    params![job, org, shared_by, now],
                )?;
            } else {
                tx.execute(
                    "DELETE FROM assist_job_shares WHERE job=? AND org=?",
                    params![job, org],
                )?;
            }
            Ok(())
        })
    }

    /// The member-visible authority revision of an assist-bound job —
    /// `"{pin}.{job_updated_ms}"`. `pin` is the monotonically increasing
    /// counter stored in `assist_requests.authority_rev`'s prefix
    /// (bumped by every reconcile); `job_updated_ms` is the job's
    /// CURRENT `updated` watermark in whole milliseconds, re-read live —
    /// so a revision a member observed before the job's queued effect
    /// moved (a new task, a dispatch, a state change) is stale and
    /// refuses, and only the exact current revision admits.
    /// `None` when the job is not assist-bound or has no job row.
    pub fn assist_job_authority_rev(&self, job: &str) -> Result<Option<String>> {
        let conn = self.conn();
        let stored: Option<Option<String>> = conn
            .query_row(
                "SELECT authority_rev FROM assist_requests WHERE job=? ORDER BY created LIMIT 1",
                [job],
                |r| r.get(0),
            )
            .optional()?;
        let Some(stored) = stored else {
            return Ok(None);
        };
        let updated: Option<f64> = conn
            .query_row("SELECT updated FROM jobs WHERE id=?", [job], |r| r.get(0))
            .optional()?;
        let Some(updated) = updated else {
            return Ok(None);
        };
        let pin = rev_pin(stored.as_deref());
        Ok(Some(format!("{pin}.{}", rev_millis(updated))))
    }

    /// The owning member's explicit job-specific reconciliation: re-pin
    /// a deferred assist job's recorded `assist_requests.credential_id`
    /// to the member's CURRENT live credential, bound to the exact
    /// `expected_authority_rev` the member named — the revision the
    /// queued op committed under, pinned to the canonical (org, sub,
    /// job) request AND the job's current `updated` watermark. The
    /// compare and the write run in ONE transaction: a stale/wrong rev,
    /// a non-owner tuple, or a missing row refuses with NO change
    /// (no TOCTOU, no blind re-pin, no silent adoption of a moved or
    /// replayed authority). Returns the NEW stored revision.
    pub fn assist_request_reconcile(
        &self,
        org: &str,
        sub: &str,
        job: &str,
        credential_id: &str,
        expected_authority_rev: &str,
    ) -> Result<String> {
        self.write_tx(|tx| {
            let row: Option<Option<String>> = tx
                .query_row(
                    "SELECT authority_rev FROM assist_requests \
                     WHERE org=? AND sub=? AND job=?",
                    params![org, sub, job],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(stored) = row else {
                return Err(Error::rejected(
                    "assist request reconcile refused: no such assist-bound job",
                ));
            };
            let updated: Option<f64> = tx
                .query_row("SELECT updated FROM jobs WHERE id=?", [job], |r| r.get(0))
                .optional()?;
            let Some(updated) = updated else {
                return Err(Error::rejected(
                    "assist request reconcile refused: the job record is unverifiable",
                ));
            };
            let pin = rev_pin(stored.as_deref());
            let current = format!("{pin}.{}", rev_millis(updated));
            if expected_authority_rev != current {
                return Err(Error::rejected(
                    "assist request reconcile refused: authority rev mismatch — the \
                     expected rev does not name the job's current committed revision",
                ));
            }
            let next = format!("{}.{}", pin_next(&pin), rev_millis(updated));
            tx.execute(
                "UPDATE assist_requests SET credential_id=?, authority_rev=? \
                 WHERE org=? AND sub=? AND job=?",
                params![credential_id, next, org, sub, job],
            )?;
            Ok(next)
        })
    }

    /// Is `job` shared inside `org` — the entitlement `member_job_subscribe`
    /// requires before a second member's `job_subscribers` row may exist.
    pub fn assist_job_is_shared(&self, job: &str, org: &str) -> Result<bool> {
        let conn = self.conn();
        match conn.query_row(
            "SELECT 1 FROM assist_job_shares WHERE job=? AND org=?",
            params![job, org],
            |_| Ok(()),
        ) {
            Ok(()) => Ok(true),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// The one admissibility rule for member-private job provenance, shared
    /// by the owner-facing `member_job_list` projection and
    /// `private_job_denials`, so the two can never disagree about which
    /// jobs are readable.
    ///
    /// `bound` yields one row per job named by either durable record, with
    /// `provenance=1` only when those records agree exactly:
    /// * one unique `assist_requests` row (the owner binding) AND exactly
    ///   one `assist_request_queue` row for its `(org, sub, request_key)`
    ///   that names this job, is durably `completed=1`, and records the
    ///   job's ACTUAL `issue_id` (so a moved or malformed job cannot be
    ///   made readable by stale queue provenance); or
    /// * the pre-queue LEGACY case: one unique ledger row, no queue row for
    ///   this job, and none for its triple.
    ///
    /// A queue-only job (crash after the job row but before the ledger
    /// bind), a bound-but-incomplete queue row (`completed=0`), a planned
    /// job id that disagrees with the ledger, a job whose issue moved away
    /// from the recorded request issue, and ambiguous ledger or queue
    /// candidates all yield `provenance=0` and are therefore readable by no
    /// non-operator reader.
    pub(super) const PRIVATE_PROVENANCE_CTE: &str = "owners AS (
        SELECT job, MIN(org) AS org, MIN(sub) AS sub,
          MIN(request_key) AS request_key, COUNT(*) AS n
        FROM assist_requests GROUP BY job
     ), queued AS (
        SELECT job_id AS job, COUNT(*) AS n
        FROM assist_request_queue GROUP BY job_id
     ), claims AS (
        SELECT o.job AS job,
          (SELECT COUNT(*) FROM assist_request_queue q
            WHERE q.org=o.org AND q.sub=o.sub
              AND q.request_key=o.request_key) AS claimed,
          (SELECT COUNT(*) FROM assist_request_queue q
            WHERE q.org=o.org AND q.sub=o.sub
              AND q.request_key=o.request_key
              AND q.job_id=o.job AND q.completed=1
              AND q.issue=j.issue_id) AS accepted
        FROM owners o JOIN jobs j ON j.id=o.job
     ), scoped AS (
        SELECT job FROM owners
        UNION
        SELECT job FROM queued
     ), bound AS (
        SELECT j.id AS job, j.issue_id AS issue, j.pm_alias AS pm_alias,
          o.org AS org, o.sub AS sub, COALESCE(o.n, 0) AS owners,
          CASE
            WHEN o.job IS NULL THEN 0
            WHEN o.n<>1 THEN 0
            WHEN COALESCE(c.claimed, 0)=1
                 AND COALESCE(c.accepted, 0)=1
                 AND COALESCE(q.n, 0)=1 THEN 1
            WHEN COALESCE(c.claimed, 0)=0
                 AND COALESCE(q.n, 0)=0 THEN 1
            ELSE 0
          END AS provenance
        FROM scoped s
        JOIN jobs j ON j.id=s.job
        LEFT JOIN owners o ON o.job=s.job
        LEFT JOIN queued q ON q.job=s.job
        LEFT JOIN claims c ON c.job=s.job
     )";
}

/// The proof-selected recipient of one assist intent, checked again inside
/// the final commit.
pub struct AssistRecipient {
    pub alias: String,
    pub job: String,
    pub org: String,
    pub sub: String,
    pub assistant_id: String,
}
