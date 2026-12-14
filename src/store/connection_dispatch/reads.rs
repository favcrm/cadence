use super::super::StoreConn;
use crate::error::{Error, Result};
use cadence_core::connection_dispatch::dto::{
    DispatchStateV1, ExistingDispatchV1, ExposureFactsV1, ExposureScopeV1, ManifestV1,
    ModelQuoteV1, OperationPolicyV1, OwnerLimitsV1, SendApprovalV1, UidGrantV1,
};
use cadence_core::connection_dispatch::ledger::LedgerHeadV1;
use cadence_core::connection_dispatch::primitives::{
    AgentUid, Counter, Digest, EpochMs, Ident, ModelId, Revision, UsdMicros, UuidV1,
};
use cadence_core::connection_dispatch::{GrantStateV1, RoleV1};

use rusqlite::OptionalExtension;

use super::commit::ident;
use super::schema::{int_refusal, sql_error};

// ---------------------------------------------------------------------------
// Durable read helpers (actual rows only)
// ---------------------------------------------------------------------------

/// The single authoritative protected state row.
#[derive(Clone, Debug)]
#[doc(hidden)]
pub struct Authority {
    pub workspace_id: String,
    pub database_epoch: Revision,
    pub ledger_head: LedgerHeadV1,
    pub authorization_revision: Revision,
    pub clock_floor_ms: EpochMs,
    pub enabled: bool,
    pub ever_enabled: bool,
    pub fenced: bool,
}

pub(super) fn flag(value: i64) -> Result<bool> {
    match value {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(int_refusal()),
    }
}

/// The durable selection of protected authority journaling, independent of
/// execution enablement. Only the authenticated protected boot path writes it
/// (`install_protected_checkpoint`); it is monotone. A missing table/row means
/// the ordinary unprotected store.
pub(in crate::store) fn protection_required_in(conn: &impl StoreConn) -> Result<bool> {
    let value: Option<i64> = conn
        .query_opt(
            "SELECT protection_required FROM connection_dispatch_config WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .map_err(sql_error)?;
    match value {
        None => Ok(false),
        Some(value) => flag(value),
    }
}

#[cfg(all(debug_assertions, feature = "test-seam"))]
#[doc(hidden)]
pub fn authority_in(conn: &impl StoreConn) -> Result<Authority> {
    authority_in_impl(conn)
}

#[cfg(not(all(debug_assertions, feature = "test-seam")))]
pub(crate) fn authority_in(conn: &impl StoreConn) -> Result<Authority> {
    authority_in_impl(conn)
}

fn authority_in_impl(conn: &impl StoreConn) -> Result<Authority> {
    let (
        workspace_id,
        authorization_revision,
        clock_floor_ms,
        database_epoch,
        ledger_sequence,
        ledger_digest,
    ): (String, i64, i64, i64, i64, String) = conn
        .query_row(
            "SELECT workspace_id,authorization_revision,admission_clock_ms,\
             database_epoch,ledger_sequence,ledger_digest FROM connection_metadata WHERE singleton=1",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .map_err(sql_error)?;
    let (enabled, ever_enabled, fenced): (i64, i64, i64) = conn
        .query_row(
            "SELECT enabled,ever_enabled,fenced FROM connection_dispatch_config WHERE singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(sql_error)?;
    if workspace_id.is_empty()
        || authorization_revision <= 0
        || clock_floor_ms < 0
        || database_epoch <= 0
        || ledger_sequence < 0
    {
        return Err(int_refusal());
    }
    Ok(Authority {
        workspace_id,
        database_epoch: Revision::new(database_epoch as u64).map_err(|_| int_refusal())?,
        ledger_head: LedgerHeadV1 {
            sequence: if ledger_sequence == 0 {
                Counter::zero()
            } else {
                Counter::new(ledger_sequence as u64).map_err(|_| int_refusal())?
            },
            database_epoch: Revision::new(database_epoch as u64).map_err(|_| int_refusal())?,
            digest: Digest::try_from(ledger_digest).map_err(|_| int_refusal())?,
        },
        authorization_revision: Revision::new(authorization_revision as u64)
            .map_err(|_| int_refusal())?,
        clock_floor_ms: EpochMs::new(clock_floor_ms as u64).map_err(|_| int_refusal())?,
        enabled: flag(enabled)?,
        ever_enabled: flag(ever_enabled)?,
        fenced: flag(fenced)?,
    })
}

pub(crate) fn config_limits_in(conn: &impl StoreConn) -> Result<OwnerLimitsV1> {
    let raw: String = conn
        .query_row(
            "SELECT limits_json FROM connection_dispatch_config WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .map_err(sql_error)?;
    serde_json::from_str::<OwnerLimitsV1>(&raw).map_err(|_| {
        Error::invalid(
            "protected_limits_invalid",
            "the protected owner limits are absent or not finite",
        )
    })
}

#[doc(hidden)]
pub struct ConnectionRow {
    pub connection_id: String,
    pub account: String,
    pub platform: String,
    pub credential_revision: i64,
    pub custody: String,
    pub exchange: String,
    pub scopes: Vec<String>,
}

pub(crate) fn connection_row_in(
    conn: &impl StoreConn,
    connection_id: &str,
) -> Result<Option<ConnectionRow>> {
    conn.query_opt(
        "SELECT connection_id,account,platform,credential_revision,custody,exchange,scopes \
         FROM platform_credentials WHERE connection_id=?1",
        [connection_id],
        |row| {
            let scopes_raw: String = row.get(6)?;
            let scopes = serde_json::from_str::<Vec<String>>(&scopes_raw).unwrap_or_default();
            Ok(ConnectionRow {
                connection_id: row.get(0)?,
                account: row.get(1)?,
                platform: row.get(2)?,
                credential_revision: row.get(3)?,
                custody: row.get(4)?,
                exchange: row.get(5)?,
                scopes,
            })
        },
    )
    .map_err(sql_error)
}

#[doc(hidden)]
pub struct PolicyRow {
    pub connection_id: String,
    pub credential_revision: i64,
    pub policy_revision: i64,
    pub policy_digest: String,
    pub policy: OperationPolicyV1,
    pub state: String,
}

pub(crate) fn policy_row_in(
    conn: &impl StoreConn,
    connection_id: &str,
) -> Result<Option<PolicyRow>> {
    let raw: Option<(String, i64, i64, String, String, String)> = conn
        .query_opt(
            "SELECT connection_id,credential_revision,policy_revision,policy_digest,policy_json,state \
             FROM connection_operation_policies WHERE connection_id=?1",
            [connection_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .map_err(sql_error)?;
    let Some((connection_id, credential_revision, policy_revision, policy_digest, raw, state)) =
        raw
    else {
        return Ok(None);
    };
    let policy = serde_json::from_str::<OperationPolicyV1>(&raw).map_err(|_| int_refusal())?;
    Ok(Some(PolicyRow {
        connection_id,
        credential_revision,
        policy_revision,
        policy_digest,
        policy,
        state,
    }))
}

/// Stamped grants for exactly one stable agent UID bound to this exact
/// Connection account. An alias, a legacy NULL-UID row or another account's
/// grant is never returned, so it can never authorize protected use.
pub(crate) fn grants_in(
    conn: &impl StoreConn,
    agent_uid: &str,
    platform: &str,
    account: &str,
) -> Result<Vec<UidGrantV1>> {
    let parsed_uid = AgentUid::try_from(agent_uid.to_string()).map_err(|_| int_refusal())?;
    let rows: Vec<(String, String)> = conn
        .query_vec(
            "SELECT g.agent_uid,COALESCE(a.role,'worker') FROM platform_grants g \
             LEFT JOIN agents a ON a.alias=g.agent \
             WHERE g.agent_uid=?1 AND g.platform=?2 AND g.account=?3 \
             ORDER BY g.agent",
            rusqlite::params![agent_uid, platform, account],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(sql_error)?;
    let mut grants = Vec::with_capacity(rows.len());
    for (uid, role) in rows {
        if uid != agent_uid {
            continue;
        }
        grants.push(UidGrantV1 {
            agent_uid: parsed_uid.clone(),
            role: if role == "master" {
                RoleV1::Master
            } else {
                RoleV1::Worker
            },
            state: GrantStateV1::Active,
            allowed_subject_ids: Vec::new(),
        });
    }
    Ok(grants)
}

/// The current Pi role/model allowlist read from the durable settings
/// authority, converted to the shared policy shape. Absent policy stays
/// absent (nothing allowed).
pub(crate) fn role_model_policy_in(
    conn: &impl StoreConn,
) -> Result<Option<cadence_core::connection_dispatch::RoleModelPolicyV1>> {
    let raw: Option<Option<String>> = conn
        .query_row("SELECT pi FROM settings_authority WHERE id=1", [], |row| {
            row.get(0)
        })
        .optional()
        .map_err(sql_error)?;
    let Some(Some(raw)) = raw else {
        return Ok(None);
    };
    let policy =
        serde_json::from_str::<crate::pi_policy::PiPolicy>(&raw).map_err(|_| int_refusal())?;
    let models = |values: &[String]| -> Result<Vec<ModelId>> {
        values
            .iter()
            .map(|value| ModelId::try_from(value.clone()).map_err(|_| int_refusal()))
            .collect()
    };
    let master_allow = match &policy.models.master_allow {
        Some(values) => Some(models(values)?),
        None => None,
    };
    let worker_allow = match &policy.models.worker_allow {
        Some(values) => Some(models(values)?),
        None => None,
    };
    let agentic_providers = policy
        .agentic_providers
        .iter()
        .map(|value| Ident::try_from(value.clone()).map_err(|_| int_refusal()))
        .collect::<Result<Vec<_>>>()?;
    Ok(Some(cadence_core::connection_dispatch::RoleModelPolicyV1 {
        allow: models(&policy.models.allow)?,
        master_allow,
        worker_allow,
        agentic_providers,
    }))
}

/// An ID allowlist cannot prove its configured provider: settings may reassign
/// the same ID without changing scope. Missing/ambiguous metadata is not
/// permission to select a native route.
#[cfg(test)]
pub(crate) fn require_model_provider_in(
    conn: &impl StoreConn,
    model_id: &str,
    expected_provider: &str,
) -> Result<()> {
    require_native_model_provider_in(conn, model_id, model_id, expected_provider)
}

/// Match either the configured model ID (`provider/id`) or its stripped catalog
/// ID (`id`) uniquely for `expected_provider`. Settings > Agents stores
/// `agenticos/<vendor>/<model>`, while native turn checks pass both forms.
pub(crate) fn require_native_model_provider_in(
    conn: &impl StoreConn,
    model_id: &str,
    bare_model_id: &str,
    expected_provider: &str,
) -> Result<()> {
    let (count, min_provider, max_provider): (i64, Option<String>, Option<String>) = if model_id
        == bare_model_id
    {
        conn.query_row(
            "SELECT count(*),min(json_extract(m.value,'$.provider')),max(json_extract(m.value,'$.provider')) \
             FROM model_defaults d,json_each(d.document,'$.agent_settings.models') m \
             WHERE d.id=1 AND json_extract(m.value,'$.id')=?1",
            [model_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(sql_error)?
    } else {
        conn.query_row(
            "SELECT count(*),min(json_extract(m.value,'$.provider')),max(json_extract(m.value,'$.provider')) \
             FROM model_defaults d,json_each(d.document,'$.agent_settings.models') m \
             WHERE d.id=1 AND json_extract(m.value,'$.id') IN (?1,?2)",
            rusqlite::params![model_id, bare_model_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(sql_error)?
    };
    if count != 1
        || min_provider.as_deref() != Some(expected_provider)
        || max_provider.as_deref() != Some(expected_provider)
    {
        return Err(Error::invalid(
            "operation_not_granted",
            "the configured model provider does not match the native route",
        ));
    }
    Ok(())
}

fn exposure_scope(
    conn: &impl StoreConn,
    filter: &str,
    key: &str,
    now_ms: u64,
) -> Result<ExposureScopeV1> {
    let lower = now_ms.saturating_sub(60_000) as i64;
    let daily_lower = now_ms.saturating_sub(86_400_000) as i64;
    let now = now_ms as i64;
    let recent: Vec<i64> = conn
        .query_vec(
            &format!(
                "SELECT committed_ms FROM connection_dispatches WHERE {filter}=?1 \
                 AND committed_ms>?2 AND committed_ms<=?3 ORDER BY committed_ms LIMIT 4096"
            ),
            rusqlite::params![key, lower, now],
            |row| row.get(0),
        )
        .map_err(sql_error)?;
    let (unresolved, daily, held, lifetime): (i64, i64, i64, i64) = conn
        .query_row(
            &format!(
                "SELECT \
                   (SELECT COUNT(*) FROM connection_dispatches WHERE {filter}=?1 \
                      AND state IN('committed','unknown')),\
                   (SELECT COALESCE(SUM(actual_micros),0) FROM connection_dispatches WHERE {filter}=?1 \
                      AND state IN('done','refused','overrun') AND settled_ms>?2),\
                   (SELECT COALESCE(SUM(reserved_micros),0) FROM connection_dispatches WHERE {filter}=?1 \
                      AND state IN('committed','unknown')),\
                   (SELECT COALESCE(SUM(actual_micros),0) FROM connection_dispatches WHERE {filter}=?1 \
                      AND state IN('done','refused','overrun'))"
            ),
            rusqlite::params![key, daily_lower],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .map_err(sql_error)?;
    if unresolved < 0 || daily < 0 || held < 0 || lifetime < 0 {
        return Err(int_refusal());
    }
    let mut recent_request_ms = Vec::with_capacity(recent.len());
    for value in recent {
        if value < 0 {
            return Err(int_refusal());
        }
        recent_request_ms.push(EpochMs::new(value as u64).map_err(|_| int_refusal())?);
    }
    Ok(ExposureScopeV1 {
        recent_request_ms,
        unresolved: Counter::new(unresolved as u64).map_err(|_| int_refusal())?,
        daily_settled_micros: UsdMicros::new(daily as u64).map_err(|_| int_refusal())?,
        unresolved_reserved_micros: UsdMicros::new(held as u64).map_err(|_| int_refusal())?,
        lifetime_settled_micros: UsdMicros::new(lifetime as u64).map_err(|_| int_refusal())?,
    })
}

pub(crate) fn exposure_in(
    conn: &impl StoreConn,
    principal_key: &str,
    account_key: &str,
    workspace_id: &str,
    now_ms: u64,
) -> Result<ExposureFactsV1> {
    Ok(ExposureFactsV1 {
        principal: exposure_scope(conn, "principal_key", principal_key, now_ms)?,
        account: exposure_scope(conn, "connection_id", account_key, now_ms)?,
        workspace: exposure_scope(conn, "workspace_id", workspace_id, now_ms)?,
    })
}

pub(crate) fn manifest_row_in(
    conn: &impl StoreConn,
    manifest_id: &str,
) -> Result<Option<(ManifestV1, String)>> {
    let row: Option<(String, String)> = conn
        .query_opt(
            "SELECT manifest_json,state FROM connection_manifests WHERE manifest_id=?1",
            [manifest_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(sql_error)?;
    let Some((raw, state)) = row else {
        return Ok(None);
    };
    let manifest = serde_json::from_str::<ManifestV1>(&raw).map_err(|_| int_refusal())?;
    Ok(Some((manifest, state)))
}

/// The single approved manifest bound to a reviewed policy digest. Used by
/// the human-verification path, which names no agent capability: the
/// Connection's own approved manifest is discovered from the policy, never
/// chosen by the caller.
pub(super) fn approved_manifest_id_in(conn: &impl StoreConn, policy_digest: &str) -> Result<Ident> {
    let rows: Vec<String> = conn
        .query_vec(
            "SELECT manifest_id FROM connection_manifests \
             WHERE state='approved' AND policy_digest=?1 ORDER BY manifest_id",
            [policy_digest],
            |row| row.get(0),
        )
        .map_err(sql_error)?;
    match rows.as_slice() {
        [only] => ident(only),
        _ => Err(Error::invalid(
            "capability_unavailable",
            "the capability is not available",
        )),
    }
}

pub(crate) fn approval_row_in(
    conn: &impl StoreConn,
    approval_id: &str,
) -> Result<Option<(SendApprovalV1, Option<String>)>> {
    let row: Option<(String, Option<String>)> = conn
        .query_opt(
            "SELECT approval_json,consumed_dispatch_id FROM connection_send_approvals WHERE approval_id=?1",
            [approval_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(sql_error)?;
    let Some((raw, consumed)) = row else {
        return Ok(None);
    };
    let approval = serde_json::from_str::<SendApprovalV1>(&raw).map_err(|_| int_refusal())?;
    Ok(Some((approval, consumed)))
}

pub(crate) fn quote_row_in(conn: &impl StoreConn, quote_id: &str) -> Result<Option<ModelQuoteV1>> {
    let raw: Option<String> = conn
        .query_opt(
            "SELECT quote_json FROM connection_model_quotes WHERE quote_id=?1",
            [quote_id],
            |row| row.get(0),
        )
        .map_err(sql_error)?;
    match raw {
        None => Ok(None),
        Some(raw) => serde_json::from_str::<ModelQuoteV1>(&raw)
            .map(Some)
            .map_err(|_| int_refusal()),
    }
}

pub(crate) fn existing_dispatch_in(
    conn: &impl StoreConn,
    workspace_id: &str,
    custody_domain: &str,
    principal_key: &str,
    idempotency_key: &str,
) -> Result<Option<ExistingDispatchV1>> {
    let raw: Option<(String, String, String, String, String, String, i64)> = conn
        .query_opt(
            "SELECT dispatch_id,request_id,state,idempotency_digest,commitment_digest,\
             payload_digest,reserved_micros FROM connection_dispatches \
             WHERE workspace_id=?1 AND custody_domain=?2 AND principal_key=?3 AND idempotency_key=?4",
            rusqlite::params![workspace_id, custody_domain, principal_key, idempotency_key],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .map_err(sql_error)?;
    let Some((dispatch, request, state, idempotency, commitment, payload, reserved)) = raw else {
        return Ok(None);
    };
    if reserved < 0 {
        return Err(int_refusal());
    }
    Ok(Some(ExistingDispatchV1 {
        v: 1,
        dispatch_id: UuidV1::try_from(dispatch).map_err(|_| int_refusal())?,
        request_id: UuidV1::try_from(request).map_err(|_| int_refusal())?,
        state: parse_state(&state)?,
        idempotency_digest: Digest::try_from(idempotency).map_err(|_| int_refusal())?,
        commitment_digest: Digest::try_from(commitment).map_err(|_| int_refusal())?,
        payload_digest: Digest::try_from(payload).map_err(|_| int_refusal())?,
        reserved_micros: UsdMicros::new(reserved as u64).map_err(|_| int_refusal())?,
    }))
}

pub(super) fn parse_state(value: &str) -> Result<DispatchStateV1> {
    match value {
        "committed" => Ok(DispatchStateV1::Committed),
        "done" => Ok(DispatchStateV1::Done),
        "refused" => Ok(DispatchStateV1::Refused),
        "unknown" => Ok(DispatchStateV1::Unknown),
        "overrun" => Ok(DispatchStateV1::Overrun),
        _ => Err(int_refusal()),
    }
}

pub(super) fn state_str(state: DispatchStateV1) -> &'static str {
    match state {
        DispatchStateV1::Committed => "committed",
        DispatchStateV1::Done => "done",
        DispatchStateV1::Refused => "refused",
        DispatchStateV1::Unknown => "unknown",
        DispatchStateV1::Overrun => "overrun",
    }
}
