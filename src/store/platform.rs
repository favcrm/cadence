//! CAD-366 / ADR 0006 §5.1, §5.3, §5.5: platform credential records,
//! per-agent scope grants and per-project default accounts.
//!
//! These tables hold HANDLES ONLY. Credential bytes live in
//! host custody (`platform::custody`), never in a row — the record a verb or
//! event returns is `{platform, account, scopes, fingerprint,
//! enrolled_at, by}` where `fingerprint` is the SHA-256 prefix
//! [`crate::secret`] puts on findings.

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::proto::identifier;

use super::events::{APPROVAL_STREAM, APP_APPROVED_EVENT};
use super::StoreConn;
use super::{now, Store};

/// The platform custody audit stream (§5.5). Like `audit:approvals`
/// the name is no valid agent identifier (it holds a `:`), so no
/// `agent rm` deletes it and no retention prune names it; the events
/// carry fingerprints and handles, never a credential.
pub const PLATFORM_STREAM: &str = "audit:platforms";

/// The committed credential/grants and exact generic closures retired together.
pub type EncryptedRevocation = (CredentialRecord, Vec<Grant>, Vec<String>);

/// §5.5 event names.
pub const PLATFORM_CONNECTED_EVENT: &str = "platform_connected";
pub const PLATFORM_DISCONNECTED_EVENT: &str = "platform_disconnected";
pub const SCOPE_GRANTED_EVENT: &str = "scope_granted";
pub const SCOPE_REVOKED_EVENT: &str = "scope_revoked";
pub const CREDENTIAL_REVOKED_EVENT: &str = "credential_revoked";
/// Not in §5.5's named set: the project default is metadata, recorded
/// for the same audit story.
pub const PLATFORM_DEFAULT_EVENT: &str = "platform_default_set";

/// CAD-577: the derived app grant events. An app's approval derives
/// exactly the scopes its workflow steps declare on their bound slots,
/// to the agents assigned to those steps; these events record the
/// derivation and its revocation on the same audit stream.
pub const APP_GRANTED_EVENT: &str = "app_granted";
pub const APP_GRANTS_REVOKED_EVENT: &str = "app_grants_revoked";

/// A custody record — what `platform_accounts` and every event carry.
/// No field holds credential bytes; `custody` names the backend the
/// bytes live in (ADR 0006 §5.3).
#[derive(Clone, Debug)]
pub struct CredentialRecord {
    pub connection_id: String,
    pub credential_revision: u64,
    pub platform: String,
    pub account: String,
    pub scopes: Vec<String>,
    pub fingerprint: String,
    /// The custody backend tag — `file`, or a keychain name.
    pub custody: String,
    /// The exchange shape that enrolled it — `token` or `consent`.
    pub exchange: String,
    pub enrolled_at: f64,
    pub by: String,
}

impl CredentialRecord {
    /// The ADR record plus the custody/exchange handles — the only
    /// shape an RPC result or audit event ever renders.
    pub fn to_json(&self) -> Value {
        json!({
            "platform": self.platform,
            "account": self.account,
            "connection_id": self.connection_id,
            "credential_revision": self.credential_revision,
            "scopes": self.scopes,
            "fingerprint": self.fingerprint,
            "custody": self.custody,
            "exchange": self.exchange,
            "enrolled_at": self.enrolled_at,
            "by": self.by,
        })
    }
}

/// A per-agent scope grant (§5.3): `(agent, platform, account,
/// scopes)` — what the grant check consults before any platform
/// traffic.
#[derive(Clone, Debug, PartialEq)]
pub struct Grant {
    pub agent: String,
    pub platform: String,
    pub account: String,
    pub scopes: Vec<String>,
    pub granted_at: f64,
    pub by: String,
}

impl Grant {
    pub fn to_json(&self) -> Value {
        json!({
            "agent": self.agent,
            "platform": self.platform,
            "account": self.account,
            "scopes": self.scopes,
            "granted_at": self.granted_at,
            "by": self.by,
        })
    }

    /// Does this grant cover `scope` — exact match, or `*` (the
    /// operator's whole-account grant).
    pub fn covers(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == "*" || s == scope)
    }
}

/// A project's default account for one platform (§5.1: "a project
/// names a default account").
#[derive(Clone, Debug)]
pub struct ProjectDefault {
    pub project: String,
    pub platform: String,
    pub account: String,
    pub set_at: f64,
    pub by: String,
}

/// The v17 schema objects. `IF NOT EXISTS` so a half-applied
/// migration converges on reopen.
pub(super) const SCHEMA_V17: &str = "CREATE TABLE IF NOT EXISTS platform_credentials(
        platform TEXT NOT NULL,
        account TEXT NOT NULL,
        scopes TEXT NOT NULL,
        fingerprint TEXT NOT NULL,
        custody TEXT NOT NULL,
        exchange TEXT NOT NULL,
        enrolled_at REAL NOT NULL,
        by TEXT NOT NULL,
        PRIMARY KEY(platform, account));
     CREATE TABLE IF NOT EXISTS platform_grants(
        agent TEXT NOT NULL,
        platform TEXT NOT NULL,
        account TEXT NOT NULL,
        scopes TEXT NOT NULL,
        granted_at REAL NOT NULL,
        by TEXT NOT NULL,
        PRIMARY KEY(agent, platform, account));
     CREATE TABLE IF NOT EXISTS platform_defaults(
        project TEXT NOT NULL,
        platform TEXT NOT NULL,
        account TEXT NOT NULL,
        set_at REAL NOT NULL,
        by TEXT NOT NULL,
        PRIMARY KEY(project, platform));";

// Introduced after released v18: create it in v19, not in the historical
// v17 migration which existing custody databases have already applied.
pub(super) const SCHEMA_APP_GRANTS: &str = "CREATE TABLE IF NOT EXISTS app_grants(
        app TEXT NOT NULL,
        agent TEXT NOT NULL,
        platform TEXT NOT NULL,
        account TEXT NOT NULL,
        scopes TEXT NOT NULL,
        granted_at REAL NOT NULL,
        by TEXT NOT NULL,
        install_id TEXT NOT NULL DEFAULT '',
        PRIMARY KEY(app, agent, platform, account));";

fn scopes_json(scopes: &[String]) -> Result<String> {
    Ok(serde_json::to_string(scopes)?)
}

/// CAD-1085: the stable agent UID a grant belongs to, resolved from the
/// agent's durable identity inside the SAME authorizing transaction. A new
/// writer never leaves the column stale; an unknown/legacy alias stamps NULL,
/// and a NULL-UID grant never authorizes protected use.
fn stamp_agent_uid(tx: &impl super::StoreConn, agent: &str) -> Result<Option<String>> {
    let uid: Option<Option<String>> = tx
        .query_row(
            "SELECT uid FROM agents WHERE alias=?1",
            params![agent],
            |row| row.get(0),
        )
        .optional()?;
    Ok(uid.flatten())
}

fn scopes_of(raw: &str) -> Vec<String> {
    serde_json::from_str(raw).unwrap_or_default()
}

fn credential_row(row: &rusqlite::Row) -> rusqlite::Result<CredentialRecord> {
    let scopes: String = row.get("scopes")?;
    Ok(CredentialRecord {
        connection_id: row.get("connection_id")?,
        credential_revision: row.get("credential_revision")?,
        platform: row.get("platform")?,
        account: row.get("account")?,
        scopes: scopes_of(&scopes),
        fingerprint: row.get("fingerprint")?,
        custody: row.get("custody")?,
        exchange: row.get("exchange")?,
        enrolled_at: row.get("enrolled_at")?,
        by: row.get("by")?,
    })
}

/// CAD-577: subtract one app's derived scopes from `platform_grants`.
///
/// `rows` are the `(agent, platform, account, scopes)` triples the app
/// derived. A scope is removed from the agent's platform grant only
/// when no OTHER app's still-recorded derivation covers it — two apps
/// that derive the same scope for the same agent are independent, so
/// dropping one must not cut the other's grant. Scopes the operator
/// granted by hand are not in any `app_grants` row and survive because
/// only the derived set is ever subtracted. Answers the triples whose
/// platform grant actually changed, so the caller can drain the waiting
/// effects that lost coverage.
fn subtract_derived(
    tx: &impl super::StoreConn,
    app: &str,
    rows: &[(String, String, String, Vec<String>)],
    keep_install: Option<&str>,
) -> Result<Vec<(String, String, String)>> {
    let mut changed = Vec::new();
    for (agent, platform, account, derived) in rows {
        let Some(existing): Option<Grant> = tx
            .query_row(
                "SELECT * FROM platform_grants WHERE agent=?1 AND platform=?2 \
                 AND account=?3",
                params![agent, platform, account],
                grant_row,
            )
            .optional()?
        else {
            continue;
        };
        // What another approved app still derives for the same triple.
        // Another app's derivation still covers the scope. So does a
        // row of THIS app that belongs to `keep_install` — used when
        // dropping a previous install's rows without taking the current
        // install's scopes with them. `None` is the whole-app revoke:
        // no row of this app counts.
        let still: Vec<String> = tx
            .query_vec(
                "SELECT scopes FROM app_grants WHERE agent=?2 AND platform=?3 \
                 AND account=?4 AND (app<>?1 OR (?5 IS NOT NULL AND install_id=?5))",
                params![app, agent, platform, account, keep_install],
                |r| {
                    let raw: String = r.get(0)?;
                    Ok(scopes_of(&raw))
                },
            )?
            .into_iter()
            .flatten()
            .collect();
        let kept: Vec<String> = existing
            .scopes
            .iter()
            .filter(|s| !derived.contains(s) || still.contains(s))
            .cloned()
            .collect();
        if kept == existing.scopes {
            continue;
        }
        if kept.is_empty() {
            tx.execute(
                "DELETE FROM platform_grants WHERE agent=?1 AND platform=?2 \
                 AND account=?3",
                params![agent, platform, account],
            )?;
        } else {
            tx.execute(
                "UPDATE platform_grants SET scopes=?4 WHERE agent=?1 AND \
                 platform=?2 AND account=?3",
                params![agent, platform, account, scopes_json(&kept)?],
            )?;
        }
        changed.push((agent.clone(), platform.clone(), account.clone()));
    }
    Ok(changed)
}

/// The latest `app_approved` payload for `app` (`"<project>/<name>"`),
/// read on the caller's transaction so a revoke that committed under
/// the same write lock is visible (CAD-577 review 344, note 3).
fn latest_app_approval(tx: &impl super::StoreConn, app: &str) -> Result<Option<Value>> {
    let Some((project, name)) = app.split_once('/') else {
        return Ok(None);
    };
    let raw: Option<String> = tx
        .query_row(
            "SELECT payload FROM events WHERE alias=?1 AND kind=?2 \
             AND json_extract(payload,'$.project')=?3 \
             AND json_extract(payload,'$.name')=?4 \
             ORDER BY seq DESC LIMIT 1",
            params![APPROVAL_STREAM, APP_APPROVED_EVENT, project, name],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw.and_then(|s| serde_json::from_str(&s).ok()))
}

/// An approval still covers this install: not withdrawn, the digest is
/// the one the caller just computed, and `install_id` is that install's
/// id. A missing or empty id never covers — a pre-install-id approval
/// does not carry over to the record it was written against.
fn approval_covers(payload: &Value, digest: &str, install_id: &str) -> bool {
    if install_id.is_empty() {
        return false;
    }
    payload.get("revoked").and_then(Value::as_bool) != Some(true)
        && payload.get("digest").and_then(Value::as_str) == Some(digest)
        && payload.get("install_id").and_then(Value::as_str) == Some(install_id)
}

fn grant_row(row: &rusqlite::Row) -> rusqlite::Result<Grant> {
    let scopes: String = row.get("scopes")?;
    Ok(Grant {
        agent: row.get("agent")?,
        platform: row.get("platform")?,
        account: row.get("account")?,
        scopes: scopes_of(&scopes),
        granted_at: row.get("granted_at")?,
        by: row.get("by")?,
    })
}

/// A scope name: 1-128 chars of `[A-Za-z0-9._:*-]` — the shape a
/// platform's permission vocabulary takes (`workers:write`,
/// `dns:*`). Anything else is refused so a scope stays a token a
/// refusal can name.
pub fn scope_name(value: &str) -> Result<&str> {
    let valid = !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '*' | '-'));
    if valid {
        Ok(value)
    } else {
        Err(Error::rejected(
            "Scope must be 1-128 chars of [A-Za-z0-9._:*-]",
        ))
    }
}

/// Validate a params `"scopes"` array — a non-empty list of scope
/// names.
pub fn scope_list(params: &Value, field: &str) -> Result<Vec<String>> {
    let list = params
        .get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| Error::rejected(format!("Missing or non-array '{field}'")))?;
    if list.is_empty() {
        return Err(Error::rejected(format!(
            "'{field}' must name at least one scope"
        )));
    }
    let mut scopes = Vec::with_capacity(list.len());
    for s in list {
        let s = s
            .as_str()
            .ok_or_else(|| Error::rejected(format!("'{field}' holds a non-string scope")))?;
        scopes.push(scope_name(s)?.to_string());
    }
    scopes.sort();
    scopes.dedup();
    Ok(scopes)
}

pub(crate) type Derived = (String, String, String, Vec<String>);

/// Subtract this app's prior derivation and merge `grants`, on the
/// caller's transaction. The answer is every triple whose platform
/// grant shrank, including one the new set still covers with a
/// narrower scope — the caller drains a waiting effect only when the
/// surviving grant no longer covers that effect's scopes.
fn apply_derived(
    tx: &impl super::StoreConn,
    app: &str,
    install_id: &str,
    grants: &[Derived],
    by: &str,
) -> Result<Vec<(String, String, String)>> {
    let prior: Vec<Derived> = tx.query_vec(
        "SELECT agent, platform, account, scopes FROM app_grants WHERE app=?1",
        params![app],
        |r| {
            let raw: String = r.get(3)?;
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                scopes_of(&raw),
            ))
        },
    )?;
    tx.execute("DELETE FROM app_grants WHERE app=?1", params![app])?;
    let changed = subtract_derived(tx, app, &prior, None)?;
    if !prior.is_empty() {
        Store::event(
            tx,
            PLATFORM_STREAM,
            APP_GRANTS_REVOKED_EVENT,
            json!({"app": app, "rederived": true, "by": by,
                   "grants": prior.iter().map(|(agent, platform, account, scopes)| {
                       json!({"agent": agent, "platform": platform,
                              "account": account, "scopes": scopes})
                   }).collect::<Vec<_>>()}),
        )?;
    }
    let mut granted = 0usize;
    for (agent, platform, account, scopes) in grants {
        identifier(agent, "Agent")?;
        let mut scopes = scopes.clone();
        scopes.sort();
        scopes.dedup();
        if scopes.is_empty() {
            continue;
        }
        let agent_uid = stamp_agent_uid(tx, agent)?;
        tx.execute(
            "INSERT OR REPLACE INTO app_grants
             (app, agent, platform, account, scopes, granted_at, by, install_id, agent_uid)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                app,
                agent,
                platform,
                account,
                scopes_json(&scopes)?,
                now(),
                by,
                install_id,
                agent_uid,
            ],
        )?;
        let existing: Option<Grant> = tx
            .query_row(
                "SELECT * FROM platform_grants WHERE agent=?1 AND platform=?2 AND account=?3",
                params![agent, platform, account],
                grant_row,
            )
            .optional()?;
        let merged: Vec<String> = match &existing {
            Some(g) => {
                let mut all = g.scopes.clone();
                for s in &scopes {
                    if !all.contains(s) {
                        all.push(s.clone());
                    }
                }
                all.sort();
                all
            }
            None => scopes.clone(),
        };
        tx.execute(
            "INSERT OR REPLACE INTO platform_grants
             (agent, platform, account, scopes, granted_at, by, agent_uid)
             VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![
                agent,
                platform,
                account,
                scopes_json(&merged)?,
                now(),
                by,
                agent_uid
            ],
        )?;
        Store::event(
            tx,
            PLATFORM_STREAM,
            APP_GRANTED_EVENT,
            json!({"app": app, "agent": agent, "platform": platform,
                   "account": account, "scopes": scopes, "by": by}),
        )?;
        granted += 1;
    }
    if granted == 0 {
        Store::event(
            tx,
            PLATFORM_STREAM,
            APP_GRANTED_EVENT,
            json!({"app": app, "agents": 0, "by": by}),
        )?;
    }
    // A triple whose grant shrank stays on the list even when the new
    // derivation keeps another scope on that account. The caller drains
    // only a waiting effect whose frozen scopes the surviving grant
    // does not cover, so the kept scope is not closed with the one
    // that left. Dropping the triple here would leave the dropped
    // scope's effect queued until something else released it.
    Ok(changed)
}

/// Drop this app's derived rows and subtract their scopes, on the
/// caller's transaction. A scope another app still derives is kept.
fn revoke_derived(
    tx: &impl super::StoreConn,
    app: &str,
    by: &str,
) -> Result<Vec<(String, String, String)>> {
    let rows: Vec<Derived> = tx.query_vec(
        "SELECT agent, platform, account, scopes FROM app_grants WHERE app=?1",
        params![app],
        |r| {
            let scopes: String = r.get(3)?;
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                scopes_of(&scopes),
            ))
        },
    )?;
    tx.execute("DELETE FROM app_grants WHERE app=?1", params![app])?;
    let changed = subtract_derived(tx, app, &rows, None)?;
    for (agent, platform, account, derived) in &rows {
        Store::event(
            tx,
            PLATFORM_STREAM,
            APP_GRANTS_REVOKED_EVENT,
            json!({"app": app, "agent": agent, "platform": platform,
                   "account": account, "scopes": derived, "by": by}),
        )?;
    }
    Ok(changed)
}

impl Store {
    /// The enrolled record for `(platform, account)`, if any.
    pub fn platform_credential(
        &self,
        platform: &str,
        account: &str,
    ) -> Result<Option<CredentialRecord>> {
        self.read_tx(|conn| {
            conn.query_opt(
                "SELECT * FROM platform_credentials WHERE platform=?1 AND account=?2",
                params![platform, account],
                credential_row,
            )
            .map_err(Into::into)
        })
    }

    /// Every enrolled credential record, sorted by platform/account.
    pub fn platform_credentials(&self) -> Result<Vec<CredentialRecord>> {
        self.read_tx(|conn| {
            let stmt_sql = "SELECT * FROM platform_credentials ORDER BY platform, account";
            let rows = conn
                .query_vec(stmt_sql, [], credential_row)
                .map(|rows| rows.into_iter().map(Ok::<_, rusqlite::Error>))?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    /// Insert the custody record for `(platform, account)` and its
    /// `platform_connected` audit event in one transaction — a record
    /// never lands without its audit. `rotated` marks the
    /// re-enrollment [`Self::platform_rotate`] performs. `risk` names
    /// the custody exposure the operator explicitly accepted
    /// (`"same-uid"` — see `custody_unprotected`); it lands on the
    /// event as `custody_risk_accepted`. Refuses a plain re-enroll:
    /// rotation is the verb that replaces bytes.
    pub fn platform_enroll(
        &self,
        record: &CredentialRecord,
        rotated: bool,
        risk: Option<&str>,
    ) -> Result<()> {
        crate::store::platform_contract::provider_identifier(&record.platform, "Platform")?;
        crate::store::platform_contract::provider_account_identifier(
            &record.platform,
            &record.account,
        )?;
        identifier(&record.connection_id, "Connection id")?;
        if record.credential_revision > i64::MAX as u64 {
            return Err(Error::rejected("connection revision exceeds storage bound"));
        }
        self.write_tx(|conn| {

                    let tx = &mut *conn;
                    let existing: Option<(String, String, u64)> = tx
                        .query_opt(
                            "SELECT fingerprint,connection_id,credential_revision FROM platform_credentials \
                             WHERE platform=?1 AND account=?2",
                            params![record.platform, record.account],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )?;
                    match (existing, rotated) {
                        (Some(_), false) => {
                            return Err(Error::rejected(format!(
                                "platform '{}' account '{}' is already enrolled — \
                                 `platform rotate` replaces its credential",
                                record.platform, record.account
                            )))
                        }
                        // A revoke landing between the caller's check and this
                        // transaction must not resurrect the account — rotate into
                        // a missing record refuses; enroll is the verb.
                        (None, true) => {
                            return Err(Error::rejected(format!(
                                "no credential is enrolled for {}/{} — `platform enroll` it first",
                                record.platform, record.account
                            )))
                        }
                        (Some((old, id, revision)), true) => {
                            if record.connection_id != id
                                || revision.checked_add(1) != Some(record.credential_revision)
                            {
                                return Err(Error::rejected(
                                    "connection rotation receipt is stale or inconsistent",
                                ));
                            }
                            Self::event(
                                &tx,
                                PLATFORM_STREAM,
                                CREDENTIAL_REVOKED_EVENT,
                                json!({"platform": record.platform, "account": record.account,
                                       "fingerprint": old, "reason": "rotated",
                                       "by": record.by}),
                            )?;
                        }
                        (None, _) => {
                            if record.credential_revision != 1 {
                                return Err(Error::rejected("new connection revision must be one"));
                            }
                        }
                    }
                    tx.execute(
                        "INSERT INTO platform_credentials
                         (platform, account, scopes, fingerprint, custody, exchange, enrolled_at, by, connection_id, credential_revision)
                         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) ON CONFLICT(platform,account) DO UPDATE SET scopes=excluded.scopes,fingerprint=excluded.fingerprint,custody=excluded.custody,exchange=excluded.exchange,enrolled_at=excluded.enrolled_at,by=excluded.by,connection_id=excluded.connection_id,credential_revision=excluded.credential_revision",
                        params![
                            record.platform,
                            record.account,
                            scopes_json(&record.scopes)?,
                            record.fingerprint,
                            record.custody,
                            record.exchange,
                            record.enrolled_at,
                            record.by,
                            record.connection_id,
                            record.credential_revision,
                        ],
                    )?;
                    let mut payload = record.to_json();
                    if rotated {
                        payload["rotated"] = json!(true);
                        // CAD-796: the revision bump stales every binding on this
                        // credential — withdraw affected approvals with the record.
                        Self::app_binding_approvals_withdraw_for_credential_in(
                            &tx,
                            &record.platform,
                            &record.account,
                        )?;
                    }
                    if let Some(risk) = risk {
                        payload["custody_risk_accepted"] = json!(risk);
                    }
                    Self::event(&tx, PLATFORM_STREAM, PLATFORM_CONNECTED_EVENT, payload)?;
                    Ok(())
        })
    }

    /// Revoke `(platform, account)`'s credential: custody row gone,
    /// every grant bound to the account revoked (a grant outliving
    /// its credential silently reactivates on re-enroll — the closed
    /// default), and the §5.5 events in the same transaction. Answers
    /// the record and the revoked grants for the caller to report and
    /// for the pending-effects hook to close against; `None` when no
    /// record exists.
    pub fn platform_revoke(
        &self,
        platform: &str,
        account: &str,
        by: &str,
        reason: Option<&str>,
        effects_closed: &[String],
    ) -> Result<Option<(CredentialRecord, Vec<Grant>)>> {
        self.platform_revoke_inner(platform, account, by, reason, effects_closed, None, false)
            .map(|opt| opt.map(|(record, grants, _)| (record, grants)))
    }

    /// CAD-1128: the encrypted revoke — same one-transaction authority
    /// retirement as [`Self::platform_revoke`], plus an in-tx CAS on
    /// the caller's exact `expected_connection_id`/`expected_revision`
    /// and closure of only `waiting`/`decided` generic rows
    /// (`executing`/`reconcile` stay uncertain; the ciphertext is
    /// retained by the caller separately).
    pub fn platform_revoke_encrypted(
        &self,
        platform: &str,
        account: &str,
        by: &str,
        expected_id: &str,
        expected_revision: u64,
    ) -> Result<Option<EncryptedRevocation>> {
        self.platform_revoke_inner(
            platform,
            account,
            by,
            None,
            &[],
            Some((expected_id, expected_revision)),
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn platform_revoke_inner(
        &self,
        platform: &str,
        account: &str,
        by: &str,
        reason: Option<&str>,
        effects_closed: &[String],
        expected: Option<(&str, u64)>,
        close_waiting_decided: bool,
    ) -> Result<Option<EncryptedRevocation>> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let record: Option<CredentialRecord> = tx.query_opt(
                "SELECT * FROM platform_credentials WHERE platform=?1 AND account=?2",
                params![platform, account],
                credential_row,
            )?;
            let Some(record) = record else {
                return Ok(None);
            };
            if let Some((id, revision)) = expected {
                if record.connection_id != id || record.credential_revision != revision {
                    return Err(Error::invalid(
                        "stale_revision",
                        "connection incarnation or revision changed under claim",
                    ));
                }
            }
            let grants: Vec<Grant> = tx.query_vec(
                "SELECT * FROM platform_grants WHERE platform=?1 AND account=?2 \
                         ORDER BY agent",
                params![platform, account],
                grant_row,
            )?;
            tx.execute(
                "DELETE FROM platform_grants WHERE platform=?1 AND account=?2",
                params![platform, account],
            )?;
            tx.execute(
                "DELETE FROM platform_credentials WHERE platform=?1 AND account=?2",
                params![platform, account],
            )?;
            // A revoked default stops resolving — the operator re-picks.
            tx.execute(
                "DELETE FROM platform_defaults WHERE platform=?1 AND account=?2",
                params![platform, account],
            )?;
            // CAD-796: every configured binding on this credential goes stale
            // with the record — withdraw each affected installation's approval
            // and close its waiting effects in the same transaction.
            Self::app_binding_approvals_withdraw_for_credential_in(&tx, platform, account)?;
            let mut closed = effects_closed.to_vec();
            if close_waiting_decided {
                // Encrypted only: the generic pending-effect rows bound
                // to this credential that provably never executed. A
                // `decided` row is one the press accepted but the
                // executor never claimed; `executing`/`reconcile` rows
                // are retained uncertain — the ciphertext cleanup never
                // cancels a possibly transmitted effect.
                let rows: Vec<String> = tx.query_vec(
                    "SELECT effect_id FROM platform_effects WHERE platform=?1 AND account=?2 \
                     AND state IN ('waiting','decided') AND authorization_kind='agent_grant'",
                    params![platform, account],
                    |r| r.get(0),
                )?;
                for effect_id in rows {
                    let changed = tx.execute(
                        "UPDATE platform_effects SET state='closed', close_reason='credential_revoked',
                         decision=NULL, outcome=NULL, needs_you=0, updated_at=?2
                         WHERE effect_id=?1 AND state IN ('waiting','decided')",
                        params![effect_id, now()],
                    )?;
                    if changed != 1 { continue; }
                    Self::event(
                        &tx,
                        PLATFORM_STREAM,
                        super::EFFECT_CANCELLED_EVENT,
                        json!({"effect_id": effect_id, "reason": "credential_revoked"}),
                    )?;
                    closed.push(effect_id);
                }
            }
            for grant in &grants {
                let mut payload = grant.to_json();
                payload["reason"] = json!(reason.unwrap_or("credential revoked"));
                Self::event(&tx, PLATFORM_STREAM, SCOPE_REVOKED_EVENT, payload)?;
            }
            Self::event(
                &tx,
                PLATFORM_STREAM,
                CREDENTIAL_REVOKED_EVENT,
                json!({"platform": platform, "account": account,
                               "fingerprint": record.fingerprint,
                               "reason": reason, "by": by}),
            )?;
            Self::event(
                &tx,
                PLATFORM_STREAM,
                PLATFORM_DISCONNECTED_EVENT,
                json!({"platform": platform, "account": account,
                               "fingerprint": record.fingerprint,
                               "effects_closed": closed, "by": by}),
            )?;
            Ok(Some((record, grants, closed)))
        })
    }

    /// The grant `(agent, platform, account)` currently holds.
    pub fn platform_grant(
        &self,
        agent: &str,
        platform: &str,
        account: &str,
    ) -> Result<Option<Grant>> {
        self.read_tx(|conn| {
            conn.query_opt(
                "SELECT * FROM platform_grants WHERE agent=?1 AND platform=?2 AND account=?3",
                params![agent, platform, account],
                grant_row,
            )
            .map_err(Into::into)
        })
    }

    /// Grants — all of them, or one agent's.
    pub fn platform_grants(&self, agent: Option<&str>) -> Result<Vec<Grant>> {
        self.read_tx(|conn| {
            let mut out = Vec::new();
            match agent {
                Some(agent) => {
                    let stmt_sql = "SELECT * FROM platform_grants WHERE agent=?1 \
                                 ORDER BY platform, account";
                    for r in conn
                        .query_vec(stmt_sql, params![agent], grant_row)
                        .map(|rows| rows.into_iter().map(Ok::<_, rusqlite::Error>))?
                    {
                        out.push(r?);
                    }
                }
                None => {
                    let stmt_sql =
                        "SELECT * FROM platform_grants ORDER BY agent, platform, account";
                    for r in conn
                        .query_vec(stmt_sql, [], grant_row)
                        .map(|rows| rows.into_iter().map(Ok::<_, rusqlite::Error>))?
                    {
                        out.push(r?);
                    }
                }
            }
            Ok(out)
        })
    }

    /// Record `(agent, platform, account, scopes)` — the operator's
    /// act. An existing grant on the same triple is widened to the
    /// union of scopes; a new grant lands with its `scope_granted`
    /// event in one transaction.
    ///
    /// `verified_saved_login` is `true` only when the caller has already
    /// verified a live saved login source for `(platform, account)`.
    pub fn platform_grant_add(
        &self,
        agent: &str,
        platform: &str,
        account: &str,
        scopes: &[String],
        by: &str,
        verified_saved_login: bool,
    ) -> Result<Grant> {
        identifier(agent, "Agent")?;
        self.write_tx(|conn| {
            let tx = &mut *conn;
            // The credential must exist — a grant on nothing is a latent
            // privilege the next enroll would silently arm. The built-in
            // `local/local` account is the exception (CAD-577): it is always
            // available with no enrollment, so a grant on it is recordable.
            let enrolled: Option<i64> = tx.query_opt(
                "SELECT 1 FROM platform_credentials WHERE platform=?1 AND account=?2",
                params![platform, account],
                |r| r.get(0),
            )?;
            if enrolled.is_none()
                && !crate::store::platform_contract::is_builtin(platform, account)
                && !verified_saved_login
            {
                return Err(Error::rejected(format!(
                    "platform '{platform}' account '{account}' is not enrolled — \
                             `platform enroll` first"
                )));
            }
            let existing: Option<Grant> = tx.query_opt(
                "SELECT * FROM platform_grants WHERE agent=?1 AND platform=?2 AND account=?3",
                params![agent, platform, account],
                grant_row,
            )?;
            let merged: Vec<String> = match &existing {
                Some(g) => {
                    let mut all = g.scopes.clone();
                    for s in scopes {
                        if !all.contains(s) {
                            all.push(s.clone());
                        }
                    }
                    all.sort();
                    all
                }
                None => {
                    let mut s = scopes.to_vec();
                    s.sort();
                    s
                }
            };
            let grant = Grant {
                agent: agent.to_string(),
                platform: platform.to_string(),
                account: account.to_string(),
                scopes: merged,
                granted_at: existing.as_ref().map_or(now(), |g| g.granted_at),
                by: by.to_string(),
            };
            let agent_uid = stamp_agent_uid(tx, agent)?;
            tx.execute(
                "INSERT OR REPLACE INTO platform_grants
                         (agent, platform, account, scopes, granted_at, by, agent_uid)
                         VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![
                    grant.agent,
                    grant.platform,
                    grant.account,
                    scopes_json(&grant.scopes)?,
                    grant.granted_at,
                    grant.by,
                    agent_uid,
                ],
            )?;
            // Audit names the scopes this call added, not the merged set.
            let added: Vec<&String> = match &existing {
                Some(g) => grant
                    .scopes
                    .iter()
                    .filter(|s| !g.scopes.contains(s))
                    .collect(),
                None => grant.scopes.iter().collect(),
            };
            Self::event(
                &tx,
                PLATFORM_STREAM,
                SCOPE_GRANTED_EVENT,
                json!({"agent": agent, "platform": platform, "account": account,
                               "scopes": added, "by": by}),
            )?;
            Ok(grant)
        })
    }

    /// Revoke `scopes` from `(agent, platform, account)`'s grant —
    /// `None` drops the grant whole. Answers `(existed, surviving)`:
    /// whether a grant was there at all, and the grant that remains
    /// (`None` when the revoke took it whole).
    pub fn platform_grant_revoke(
        &self,
        agent: &str,
        platform: &str,
        account: &str,
        scopes: Option<&[String]>,
        by: &str,
    ) -> Result<(bool, Option<Grant>)> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let existing: Option<Grant> = tx.query_opt(
                "SELECT * FROM platform_grants WHERE agent=?1 AND platform=?2 AND account=?3",
                params![agent, platform, account],
                grant_row,
            )?;
            let Some(grant) = existing else {
                return Ok((false, None));
            };
            let (kept, revoked): (Vec<String>, Vec<String>) = match scopes {
                None => (Vec::new(), grant.scopes.clone()),
                Some(drop) => grant
                    .scopes
                    .iter()
                    .cloned()
                    .partition(|s| !drop.contains(s)),
            };
            if kept.is_empty() {
                tx.execute(
                    "DELETE FROM platform_grants WHERE agent=?1 AND platform=?2 AND account=?3",
                    params![agent, platform, account],
                )?;
            } else {
                tx.execute(
                    "UPDATE platform_grants SET scopes=?4 \
                             WHERE agent=?1 AND platform=?2 AND account=?3",
                    params![agent, platform, account, scopes_json(&kept)?],
                )?;
            }
            if !revoked.is_empty() {
                Self::event(
                    &tx,
                    PLATFORM_STREAM,
                    SCOPE_REVOKED_EVENT,
                    json!({"agent": agent, "platform": platform, "account": account,
                                   "scopes": revoked, "by": by}),
                )?;
            }
            Ok((
                true,
                if kept.is_empty() {
                    None
                } else {
                    Some(Grant {
                        scopes: kept,
                        ..grant
                    })
                },
            ))
        })
    }

    /// Record `project`'s default account for `platform`. The account
    /// must be enrolled — a default that names nothing resolves to a
    /// confusing refusal downstream.
    ///
    /// `verified_saved_login` is `true` only when the caller has already
    /// verified a live saved login source for `(platform, account)`.
    pub fn platform_default_set(
        &self,
        project: &str,
        platform: &str,
        account: &str,
        by: &str,
        verified_saved_login: bool,
    ) -> Result<ProjectDefault> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let enrolled: Option<i64> = tx.query_opt(
                "SELECT 1 FROM platform_credentials WHERE platform=?1 AND account=?2",
                params![platform, account],
                |r| r.get(0),
            )?;
            if enrolled.is_none()
                && !crate::store::platform_contract::is_builtin(platform, account)
                && !verified_saved_login
            {
                return Err(Error::rejected(format!(
                    "platform '{platform}' account '{account}' is not enrolled — \
                             `platform enroll` first"
                )));
            }
            tx.execute(
                "INSERT OR REPLACE INTO platform_defaults
                         (project, platform, account, set_at, by) VALUES(?1,?2,?3,?4,?5)",
                params![project, platform, account, now(), by],
            )?;
            Self::event(
                &tx,
                PLATFORM_STREAM,
                PLATFORM_DEFAULT_EVENT,
                json!({"project": project, "platform": platform,
                               "account": account, "by": by}),
            )?;
            Ok(ProjectDefault {
                project: project.to_string(),
                platform: platform.to_string(),
                account: account.to_string(),
                set_at: now(),
                by: by.to_string(),
            })
        })
    }

    /// `project`'s default account for `platform`, if one is set.
    pub fn platform_default(
        &self,
        project: &str,
        platform: &str,
    ) -> Result<Option<ProjectDefault>> {
        self.read_tx(|conn| {
            conn.query_opt(
                "SELECT * FROM platform_defaults WHERE project=?1 AND platform=?2",
                params![project, platform],
                |row| {
                    Ok(ProjectDefault {
                        project: row.get("project")?,
                        platform: row.get("platform")?,
                        account: row.get("account")?,
                        set_at: row.get("set_at")?,
                        by: row.get("by")?,
                    })
                },
            )
            .map_err(Into::into)
        })
    }

    /// Every project default — `platform_defaults` lists them.
    pub fn platform_defaults(&self) -> Result<Vec<ProjectDefault>> {
        self.read_tx(|conn| {
            let stmt_sql = "SELECT * FROM platform_defaults ORDER BY project, platform";
            let rows = conn
                .query_vec(stmt_sql, [], |row| {
                    Ok(ProjectDefault {
                        project: row.get("project")?,
                        platform: row.get("platform")?,
                        account: row.get("account")?,
                        set_at: row.get("set_at")?,
                        by: row.get("by")?,
                    })
                })
                .map(|rows| rows.into_iter().map(Ok::<_, rusqlite::Error>))?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    // ---------- CAD-577: app-derived grants ----------

    /// Record the grants an app's approval derives: for each `(agent,
    /// platform, account, scopes)` the app's workflow steps declare on
    /// their bound slots, add a grant row and an `app_granted` audit
    /// event in one transaction. The grants are the app's own —
    /// `app_grants` records which app derived each, so revoking the
    /// app's approval revokes exactly these and never a hand-made
    /// grant. A re-approval re-derives: the previous derivation is
    /// SUBTRACTED from `platform_grants` first, so an agent the team
    /// dropped, or a scope the new structure no longer declares, loses
    /// it — then the new set is merged in. Answers the `(agent,
    /// platform, account)` triples whose platform grant shrank, so the
    /// caller can drain the waiting effects that lost coverage.
    pub fn app_grants_set(
        &self,
        app: &str,
        install_id: &str,
        grants: &[(String, String, String, Vec<String>)],
        by: &str,
    ) -> Result<Vec<(String, String, String)>> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let changed = apply_derived(&tx, app, install_id, grants, by)?;
            Ok(changed)
        })
    }

    /// Re-derive or revoke under one write lock, re-reading the approval
    /// on that lock (CAD-577 review 344, note 3). A proposer that observed
    /// the pre-revoke approval still passes the old digest here; the
    /// re-read sees the revoke and subtracts instead of merging.
    #[doc(hidden)]
    pub fn app_grants_reconcile(
        &self,
        app: &str,
        digest: Option<&str>,
        install_id: &str,
        grants: &[Derived],
        by: &str,
    ) -> Result<Vec<(String, String, String)>> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let approval = latest_app_approval(&tx, app)?;
            let live = digest.is_some_and(|d| {
                approval
                    .as_ref()
                    .is_some_and(|p| approval_covers(p, d, install_id))
            });
            let changed = if live {
                apply_derived(&tx, app, install_id, grants, by)?
            } else {
                revoke_derived(&tx, app, by)?
            };
            Ok(changed)
        })
    }

    /// Record an approval and derive its grants in one transaction, so a
    /// concurrent reconcile cannot observe the grants without the
    /// approval that justifies them.
    #[doc(hidden)]
    pub fn app_approve_with_grants(
        &self,
        approval: Value,
        app: &str,
        grants: &[Derived],
        by: &str,
    ) -> Result<Vec<(String, String, String)>> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let install_id = approval
                .get("install_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Self::event(&tx, APPROVAL_STREAM, APP_APPROVED_EVENT, approval)?;
            let changed = apply_derived(&tx, app, &install_id, grants, by)?;
            Ok(changed)
        })
    }

    /// Record a withdrawn approval and subtract its derived grants in
    /// one transaction (CAD-577). The approval write and the grant
    /// write cannot land apart.
    #[doc(hidden)]
    pub fn app_revoke_with_record(
        &self,
        approval: Value,
        app: &str,
        by: &str,
    ) -> Result<Vec<(String, String, String)>> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            Self::event(&tx, APPROVAL_STREAM, APP_APPROVED_EVENT, approval)?;
            let changed = revoke_derived(&tx, app, by)?;
            Ok(changed)
        })
    }

    /// Every app key that still holds derived grant rows (CAD-577) —
    /// the daemon's sweep uses it to find the rows of an app that was
    /// removed from the tracker, so a removal can never leave a
    /// standing grant behind.
    pub fn app_grants_apps(&self) -> Result<Vec<String>> {
        self.read_tx(|conn| {
            let stmt_sql = "SELECT DISTINCT app FROM app_grants ORDER BY app";
            let rows = conn
                .query_vec(stmt_sql, [], |r| r.get::<_, String>(0))
                .map(|rows| rows.into_iter().map(Ok::<_, rusqlite::Error>))?;
            Ok(rows.flatten().collect())
        })
    }

    /// Drop grant rows for `app` whose install id is not `install_id`,
    /// subtracting only scopes the kept install (or another app) does
    /// not still derive. The approval event is left alone — the caller
    /// uses this when that approval already binds to `install_id`.
    #[doc(hidden)]
    pub fn app_grants_drop_other_installs(
        &self,
        app: &str,
        install_id: &str,
        by: &str,
    ) -> Result<Vec<(String, String, String)>> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let rows: Vec<Derived> = tx.query_vec(
                "SELECT agent, platform, account, scopes FROM app_grants \
                         WHERE app=?1 AND install_id<>?2",
                params![app, install_id],
                |r| {
                    let scopes: String = r.get(3)?;
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, scopes_of(&scopes)))
                },
            )?;
            if rows.is_empty() {
                return Ok(Vec::new());
            }
            tx.execute(
                "DELETE FROM app_grants WHERE app=?1 AND install_id<>?2",
                params![app, install_id],
            )?;
            let changed = subtract_derived(&tx, app, &rows, Some(install_id))?;
            for (agent, platform, account, derived) in &rows {
                Store::event(
                    &tx,
                    PLATFORM_STREAM,
                    APP_GRANTS_REVOKED_EVENT,
                    json!({"app": app, "agent": agent, "platform": platform,
                                   "account": account, "scopes": derived, "by": by,
                                   "install_id": install_id}),
                )?;
            }
            Ok(changed)
        })
    }

    /// Every derived-grant row's `(app, install_id)`. The sweep uses
    /// this to find a grant whose install is no longer the current one,
    /// including a row whose approval derived nothing else to list.
    pub fn app_grant_installs(&self) -> Result<Vec<(String, String)>> {
        self.read_tx(|conn| {
            let stmt_sql = "SELECT DISTINCT app, install_id FROM app_grants ORDER BY app";
            let rows = conn
                .query_vec(stmt_sql, [], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .map(|rows| rows.into_iter().map(Ok::<_, rusqlite::Error>))?;
            Ok(rows.flatten().collect())
        })
    }
}

impl Store {
    pub fn connection_workspace_id(&self) -> Result<String> {
        Ok(self.conn().query_row(
            "SELECT workspace_id FROM connection_metadata WHERE singleton=1",
            [],
            |r| r.get(0),
        )?)
    }
    pub fn connection_credential(&self, id: &str) -> Result<Option<CredentialRecord>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT * FROM platform_credentials WHERE connection_id=?",
                [id],
                credential_row,
            )
            .optional()?)
    }

    pub fn connection_workspace_id_strict(&self) -> Result<String> {
        Ok(self.try_conn()?.query_row(
            "SELECT workspace_id FROM connection_metadata WHERE singleton=1",
            [],
            |r| r.get(0),
        )?)
    }

    pub fn connection_credential_strict(&self, id: &str) -> Result<Option<CredentialRecord>> {
        Ok(self
            .try_conn()?
            .query_row(
                "SELECT * FROM platform_credentials WHERE connection_id=?",
                [id],
                credential_row,
            )
            .optional()?)
    }
}
