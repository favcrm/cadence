use super::super::{StoreConn, WriteTxn};
use crate::error::{Error, Result};
use cadence_core::connection_dispatch::canonical::material_digest_for_domain;
use cadence_core::connection_dispatch::dto::{
    AdmissionRequestV1, AdmissionSnapshotV1, AgentOperationV1, ConnectionFactsV1, DispatchCommitV1,
    DispatchReceiptV1, DispatchStateV1, ExistingDispatchStatusV1, FenceStateV1,
    HumanActionRecordV1, ModelQuoteV1, OperationKindV1, PlanOutcomeV1, PreparedDispatchV1,
    PrincipalBindingV1, ProviderKindV1, RequesterV1, ResolvedMaterialV1, RuntimeFactsV1,
    SettlementV1, ValidatedOutcomeV1,
};
use cadence_core::connection_dispatch::ledger::LedgerMutationKindV1;
use cadence_core::connection_dispatch::plan::{
    plan_connection_dispatch_v1, settle_connection_dispatch_v1,
};
use cadence_core::connection_dispatch::primitives::{Digest, EpochMs, Ident, Revision, UuidV1};
use serde_json::json;

use super::checkpoint::LoadedSnapshot;
use super::reads::{
    approval_row_in, approved_manifest_id_in, authority_in, config_limits_in, connection_row_in,
    existing_dispatch_in, exposure_in, grants_in, manifest_row_in, parse_state, policy_row_in,
    quote_row_in, role_model_policy_in, state_str,
};
use super::schema::{
    append_record_in, coded, int_refusal, ledger_head_in, now_ms, refused,
    require_clean_journal_in, seal_authority_changes_in, sql_error,
};
use super::store_api::{approval_material_in, effect_operation_binding};

// ---------------------------------------------------------------------------
// The one admission/commit transaction
// ---------------------------------------------------------------------------

/// Trusted-adapter admission facts: what only the daemon can observe. Every
/// other input is read from the actual rows inside the commit transaction.
#[doc(hidden)]
pub struct AdmissionFactsV1 {
    pub dispatch_id: UuidV1,
    pub request_id: UuidV1,
    pub now_ms: EpochMs,
    pub requester: RequesterV1,
    pub principal: PrincipalBindingV1,
    pub runtime: RuntimeFactsV1,
    pub resolved: ResolvedMaterialV1,
    /// The approved manifest the agent capability came from. `None` means
    /// "the one approved manifest bound to this Connection's reviewed policy"
    /// — the human-verification path, which has no agent capability.
    pub manifest_id: Option<Ident>,
    pub key_id: Ident,
    pub approval_id: Option<Ident>,
    /// The exact issued snapshot/receipt pair an agent request named. The
    /// final transaction loads these ids; it never mints a replacement.
    pub loaded_snapshot: Option<LoadedSnapshot>,
}

/// The result of the authoritative commit transaction. `commit` is data; the
/// caller's permission to execute comes only from its own in-memory permit.
#[allow(clippy::large_enum_variant)] // one commit outcome per dispatch, matched once
#[doc(hidden)]
pub enum CommitOutcome {
    Committed(DispatchCommitV1),
    Duplicate(ExistingDispatchStatusV1),
}

pub(super) fn provider_kind_of(platform: &str) -> Result<ProviderKindV1> {
    match platform {
        "smtp" => Ok(ProviderKindV1::Smtp),
        "openrouter" => Ok(ProviderKindV1::Openrouter),
        "agenticos-provider" => Ok(ProviderKindV1::AgenticosProvider),
        _ => Err(Error::invalid(
            "capability_unavailable",
            "the Connection does not use a reviewed protected provider",
        )),
    }
}

pub(super) fn ident(value: &str) -> Result<Ident> {
    Ident::try_from(value.to_string()).map_err(|_| int_refusal())
}

fn random_uuid() -> Result<UuidV1> {
    UuidV1::try_from(uuid::Uuid::new_v4().to_string()).map_err(|_| int_refusal())
}

/// Build the admission snapshot from actual durable rows plus the trusted
/// adapter facts. Runs inside the caller's transaction.
fn snapshot_in(
    tx: &WriteTxn<'_>,
    facts: &AdmissionFactsV1,
    request: &AdmissionRequestV1,
) -> Result<(AdmissionSnapshotV1, Option<ModelQuoteV1>)> {
    let authority = authority_in(tx)?;
    if !authority.enabled || !authority.ever_enabled || authority.fenced {
        return Err(Error::invalid(
            "runtime_unqualified",
            "protected Connections are not enabled on this store",
        ));
    }
    if facts.now_ms.get() < authority.clock_floor_ms.get() {
        return Err(Error::invalid(
            "clock_regression",
            "the durable admission clock floor is ahead of the request",
        ));
    }
    // The principal binding must describe THIS workspace and the native
    // custody domain. A trusted adapter cannot repoint it at a foreign store.
    if facts.principal.workspace_id.as_str() != authority.workspace_id.as_str()
        || facts.principal.custody_domain.as_str() != "local"
        || facts.requester.agent_uid != facts.principal.agent_uid
    {
        return Err(Error::invalid(
            "principal_required",
            "a positively identified caller is required",
        ));
    }
    let connection_id = request.connection_id().as_str();
    let connection = connection_row_in(tx, connection_id)?
        .ok_or_else(|| Error::invalid("not_found", "the selector is unavailable"))?;
    if connection.connection_id != connection_id {
        return Err(Error::invalid("not_found", "the selector is unavailable"));
    }
    let provider_kind = provider_kind_of(&connection.platform)?;
    let policy_row = policy_row_in(tx, connection_id)?.ok_or_else(|| {
        Error::invalid(
            "operation_not_granted",
            "the Connection has no reviewed protected policy",
        )
    })?;
    if policy_row.connection_id != connection_id
        || policy_row.credential_revision != connection.credential_revision
        || policy_row.policy.policy_revision.get() != policy_row.policy_revision as u64
    {
        return Err(Error::invalid(
            "stale_revision",
            "the credential, authorization or policy revision changed",
        ));
    }
    if policy_row.state != "active" || !policy_row.policy.active {
        return Err(Error::invalid(
            "operation_not_granted",
            "the Connection does not grant this operation",
        ));
    }
    // A final agent admission must load the exact issued selectors it named.
    // It may not mint a replacement snapshot id and then admit against it.
    let loaded = facts.loaded_snapshot.as_ref();
    if matches!(request, AdmissionRequestV1::Agent(_)) && loaded.is_none() {
        return Err(Error::invalid(
            "loaded_state_mismatch",
            "the operation did not name its issued snapshot and loaded receipt",
        ));
    }
    let mut runtime = facts.runtime.clone();
    let manifest_id = match loaded {
        Some(loaded) => {
            if facts.now_ms.get() >= loaded.snapshot.expires_at_ms.get() {
                return Err(Error::invalid(
                    "session_expired",
                    "the issued snapshot has expired",
                ));
            }
            if loaded.receipt.snapshot_id != loaded.snapshot.snapshot_id
                || loaded.receipt.manifest_digest != loaded.snapshot.manifest_digest
                || loaded.receipt.runtime_generation != loaded.snapshot.requester.runtime_generation
                || loaded.snapshot.requester.agent_uid != facts.requester.agent_uid
                || loaded.snapshot.requester.runtime_generation
                    != facts.requester.runtime_generation
                || loaded.receipt.observed_registry_digest != facts.runtime.observed_registry_digest
                || loaded.receipt.runtime_generation != facts.runtime.runtime_generation
                || loaded.receipt.enrollment_id != facts.runtime.enrollment_id
            {
                return Err(Error::invalid(
                    "loaded_state_mismatch",
                    "the loaded runtime does not match the issued receipt",
                ));
            }
            // A credential/grant/policy/manifest mutation after issuance
            // invalidates the snapshot: the authority revision must be the
            // one the snapshot was issued under.
            if loaded.authorization_revision != authority.authorization_revision
                || loaded.snapshot.policy_digest.as_str() != policy_row.policy_digest.as_str()
            {
                return Err(Error::invalid(
                    "stale_revision",
                    "the protected authorization changed after the snapshot was issued",
                ));
            }
            let Some(binding) = loaded
                .snapshot
                .connection_bindings
                .iter()
                .find(|binding| binding.connection_id.as_str() == connection_id)
            else {
                return Err(Error::invalid(
                    "loaded_state_mismatch",
                    "the Connection is not bound to the issued snapshot",
                ));
            };
            if binding.credential_revision.get() as i64 != connection.credential_revision
                || binding.authorization_revision != loaded.authorization_revision
            {
                return Err(Error::invalid(
                    "stale_revision",
                    "the credential revision changed after the snapshot was issued",
                ));
            }
            // Admission evidence windows come from the issued rows, never
            // from the caller or a freshly generated value.
            runtime.snapshot_issued_ms = loaded.snapshot.issued_at_ms;
            runtime.snapshot_expires_ms = loaded.snapshot.expires_at_ms;
            runtime.receipt_issued_ms = loaded.receipt.issued_at_ms;
            runtime.receipt_expires_ms = loaded.receipt.expires_at_ms;
            runtime.loaded_receipt_id = loaded.receipt.loaded_receipt_id.clone();
            runtime.runtime_generation = loaded.receipt.runtime_generation;
            runtime.enrollment_id = loaded.receipt.enrollment_id.clone();
            runtime.observed_registry_digest = loaded.receipt.observed_registry_digest.clone();
            if let Some(manifest_id) = facts.manifest_id.as_ref() {
                if *manifest_id != loaded.snapshot.manifest_id {
                    return Err(Error::invalid(
                        "loaded_state_mismatch",
                        "the manifest does not match the issued snapshot",
                    ));
                }
            }
            loaded.snapshot.manifest_id.clone()
        }
        None => match facts.manifest_id.as_ref() {
            Some(manifest_id) => manifest_id.clone(),
            None => approved_manifest_id_in(tx, &policy_row.policy_digest)?,
        },
    };
    let (manifest, manifest_state) =
        manifest_row_in(tx, manifest_id.as_str())?.ok_or_else(|| {
            Error::invalid("capability_unavailable", "the capability is not available")
        })?;
    if manifest_state != "approved"
        || manifest.policy_digest.as_str() != policy_row.policy_digest.as_str()
        || manifest.policy_digest != policy_row.policy.approved_document_digest
    {
        return Err(Error::invalid(
            "capability_unavailable",
            "the capability is not available",
        ));
    }
    if let Some(loaded) = loaded {
        if loaded.snapshot.manifest_digest != manifest.material_digest
            || loaded.snapshot.manifest_revision != manifest.revision
        {
            return Err(Error::invalid(
                "loaded_state_mismatch",
                "the approved manifest changed after the snapshot was issued",
            ));
        }
    }
    let grants = grants_in(
        tx,
        facts.requester.agent_uid.as_str(),
        &connection.platform,
        &connection.account,
    )?;
    let role_policy = role_model_policy_in(tx)?;
    let limits = config_limits_in(tx)?;
    let exposure = exposure_in(
        tx,
        facts.principal.principal_id.as_str(),
        &connection.connection_id,
        &authority.workspace_id,
        facts.now_ms.get(),
    )?;
    let existing = existing_dispatch_in(
        tx,
        &authority.workspace_id,
        facts.principal.custody_domain.as_str(),
        facts.principal.principal_id.as_str(),
        request.idempotency_key(),
    )?;

    // The approval is only read when the operation requires one; an absent
    // row leaves the planner's `ApprovalRequired` refusal intact.
    let approval = match facts.approval_id.as_ref() {
        Some(approval_id) => approval_row_in(tx, approval_id.as_str())?.map(|(row, _)| row),
        None => None,
    };
    let quote = match request {
        AdmissionRequestV1::Agent(invoke) => match &invoke.operation {
            AgentOperationV1::TextGenerate(operation) => {
                quote_row_in(tx, operation.quote_id.as_str())?
            }
            _ => None,
        },
        AdmissionRequestV1::HumanSmtpVerify(_) => None,
    };

    let connection_id_ident = ident(&connection.connection_id)?;
    let credential_revision =
        Revision::new(connection.credential_revision as u64).map_err(|_| int_refusal())?;
    let policy_revision =
        Revision::new(policy_row.policy_revision as u64).map_err(|_| int_refusal())?;
    let connection_facts = ConnectionFactsV1 {
        connection_id: connection_id_ident,
        provider_kind,
        workspace_id: ident(&authority.workspace_id)?,
        custody_domain: ident(facts.principal.custody_domain.as_str())?,
        account: ident(&connection.account)?,
        incarnation: ident(&format!(
            "{}@{}",
            connection.connection_id, connection.credential_revision
        ))?,
        credential_revision,
        authorization_revision: authority.authorization_revision,
        policy_revision,
        key_id: facts.key_id.clone(),
        exchange: if connection.exchange.is_empty() {
            None
        } else {
            Some(ident(&connection.exchange)?)
        },
        enabled: true,
        fence: FenceStateV1::Clear,
    };

    let verify_record = human_verify_record(
        tx,
        request,
        &connection_facts,
        policy_revision,
        &facts.resolved,
    )?;

    let snapshot = AdmissionSnapshotV1 {
        v: 1,
        snapshot_id: match loaded {
            Some(loaded) => loaded.snapshot.snapshot_id.clone(),
            None => random_uuid()?,
        },
        dispatch_id: facts.dispatch_id.clone(),
        request_id: facts.request_id.clone(),
        now_ms: facts.now_ms,
        clock_floor_ms: authority.clock_floor_ms,
        database_epoch: authority.database_epoch,
        ledger_head: authority.ledger_head.clone(),
        requester: facts.requester.clone(),
        principal: facts.principal.clone(),
        runtime: runtime.clone(),
        connection: connection_facts,
        policy: policy_row.policy.clone(),
        grants,
        role_policy,
        limits,
        exposure,
        manifest,
        observed_registry_digest: runtime.observed_registry_digest.clone(),
        policy_digest: Digest::try_from(policy_row.policy_digest.clone())
            .map_err(|_| int_refusal())?,
        resolved: facts.resolved.clone(),
        approval,
        test_send_record: None,
        verify_record,
        existing,
    };
    Ok((snapshot, quote))
}

/// The human verification record is the durable `credential_requests` row the
/// trusted entry path turned into this operation. It binds the exact
/// Connection, revisions and one-use request id; an absent or mismatched row
/// refuses. The body/destination digests are the actual resolved material, so
/// the planner's field-by-field comparison is meaningful.
fn human_verify_record(
    tx: &WriteTxn<'_>,
    request: &AdmissionRequestV1,
    connection: &ConnectionFactsV1,
    policy_revision: Revision,
    resolved: &ResolvedMaterialV1,
) -> Result<Option<HumanActionRecordV1>> {
    let AdmissionRequestV1::HumanSmtpVerify(verify) = request else {
        return Ok(None);
    };
    let row: Option<(String, Option<i64>, String)> = tx
        .query_opt(
            "SELECT connection_id,expected_credential_revision,status FROM credential_requests \
             WHERE verification_request_id=?1 AND verb='verify'",
            [verify.verification_request_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(sql_error)?;
    let Some((connection_id, credential_revision, status)) = row else {
        return Ok(None);
    };
    if connection_id != verify.connection_id.as_str()
        || credential_revision != Some(verify.expected_credential_revision.get() as i64)
        || !matches!(status.as_str(), "submitting" | "unknown")
    {
        return Ok(None);
    }
    Ok(Some(HumanActionRecordV1 {
        record_id: ident(verify.verification_request_id.as_str())?,
        kind: OperationKindV1::SmtpVerify,
        connection_id: connection.connection_id.clone(),
        credential_revision: connection.credential_revision,
        authorization_revision: connection.authorization_revision,
        policy_revision,
        body_digest: resolved.provider_body_digest.clone(),
        destination_digest: cadence_core::connection_dispatch::destination_digest_for(
            &resolved.destination,
        ),
        human_decision_ref: ident(verify.verification_request_id.as_str())?,
    }))
}

/// Insert the immutable dispatch row.
fn insert_dispatch_in(
    tx: &WriteTxn<'_>,
    commit: &DispatchCommitV1,
    principal_key: &str,
    agent_uid: &str,
) -> Result<()> {
    let commit_json = serde_json::to_string(commit).map_err(|_| refused())?;
    tx.execute_raw(
        "INSERT INTO connection_dispatches(
           dispatch_id,request_id,workspace_id,custody_domain,principal_key,agent_uid,
           connection_id,credential_revision,authorization_revision,idempotency_key,
           idempotency_digest,payload_digest,body_digest,destination_digest,commitment_digest,
           commit_json,committed_ms,reserved_micros,state)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,'committed')",
        rusqlite::params![
            commit.dispatch_id.as_str(),
            commit.request_id.as_str(),
            commit.workspace_id.as_str(),
            commit.custody_domain.as_str(),
            principal_key,
            agent_uid,
            commit.connection_id.as_str(),
            commit.credential_revision.get() as i64,
            commit.authorization_revision.get() as i64,
            commit.idempotency_key.as_str(),
            commit.idempotency_digest.as_str(),
            commit.payload_digest.as_str(),
            commit.body_digest.as_str(),
            commit.destination_digest.as_str(),
            commit.commitment_digest.as_str(),
            commit_json,
            commit.request_timestamp_ms.get() as i64,
            commit.reserved_micros.get() as i64,
        ],
    )
    .map_err(sql_error)?;
    Ok(())
}

/// The authoritative commit: re-read every authorizing row inside one writer
/// transaction, plan, append the reservation to the real ledger head, bind the
/// commit to it, CAS the approval, and insert the immutable row.
pub(crate) fn commit_dispatch_in(
    tx: &WriteTxn<'_>,
    facts: &AdmissionFactsV1,
    request: AdmissionRequestV1,
) -> Result<CommitOutcome> {
    require_clean_journal_in(tx)?;
    // Seal any authorization changes an earlier writer queued in this same
    // transaction before a new head is bound.
    let _ = seal_authority_changes_in(tx)?;
    let (snapshot, quote) = snapshot_in(tx, facts, &request)?;
    let planned = plan_connection_dispatch_v1(&snapshot, request, quote.as_ref()).map_err(coded)?;
    let prepared = match planned {
        PlanOutcomeV1::Duplicate(status) => return Ok(CommitOutcome::Duplicate(status)),
        PlanOutcomeV1::Prepared(prepared) => prepared,
    };
    let bound = finish_prepared_in(tx, &prepared, facts)?;
    Ok(CommitOutcome::Committed(bound))
}

fn finish_prepared_in(
    tx: &WriteTxn<'_>,
    prepared: &PreparedDispatchV1,
    facts: &AdmissionFactsV1,
) -> Result<DispatchCommitV1> {
    // The reservation is appended with the immutable binding refs — never the
    // final head or commitment digest — so no hash cycle can exist.
    let head = append_record_in(
        tx,
        prepared.previous_head(),
        LedgerMutationKindV1::Reservation,
        prepared.binding_refs(),
    )?;
    let commit = prepared.finalize(&head).map_err(coded)?;
    if commit.dispatch_id != facts.dispatch_id {
        return Err(Error::invalid(
            "digest_mismatch",
            "the dispatch identity does not match the planned commitment",
        ));
    }
    insert_dispatch_in(
        tx,
        &commit,
        facts.principal.principal_id.as_str(),
        facts.requester.agent_uid.as_str(),
    )?;
    if let Some(approval_id) = commit.approval_id.as_ref() {
        // One approval, one dispatch. The trigger refuses a second consume even
        // if a future writer forgets the predicate.
        let consumed = tx
            .execute_raw(
                "UPDATE connection_send_approvals SET consumed_dispatch_id=?1 \
                 WHERE approval_id=?2 AND consumed_dispatch_id IS NULL",
                rusqlite::params![commit.dispatch_id.as_str(), approval_id.as_str()],
            )
            .map_err(sql_error)?;
        if consumed != 1 {
            return Err(Error::invalid(
                "approval_required",
                "a current human approval is required",
            ));
        }
        // A protected SMTP send executes one human-decided staged effect. Its
        // state change commits with the dispatch row and the approval CAS, so
        // no second transaction can claim the same decision.
        if commit.operation_kind == OperationKindV1::SmtpSend {
            let (approval, already, _recipient, _body) =
                approval_material_in(tx, approval_id.as_str())?.ok_or_else(|| {
                    Error::invalid("approval_required", "a current human approval is required")
                })?;
            if already.is_some() {
                return Err(Error::invalid(
                    "approval_required",
                    "a current human approval is required",
                ));
            }
            let effect = crate::store::effects::effect_row_in(tx, approval.source_id.as_str())?
                .ok_or_else(|| {
                    Error::invalid("approval_required", "a current human approval is required")
                })?;
            let binding = effect_operation_binding(
                commit.workspace_id.as_str(),
                &commit.principal_binding_digest,
                commit.connection_id.as_str(),
                commit.credential_revision,
                commit.authorization_revision,
                commit.policy_revision,
                approval.source_id.as_str(),
                &approval.source_digest,
                &approval.body_digest,
            );
            crate::store::effects::effect_executing_in(
                tx,
                approval.source_id.as_str(),
                &effect,
                Some(binding.as_str()),
            )?;
        }
    }
    // The durable clock floor is monotonic; the commit time is the request
    // time the planner accepted.
    tx.execute_raw(
        "UPDATE connection_metadata SET admission_clock_ms=?1 \
         WHERE singleton=1 AND admission_clock_ms<?1",
        rusqlite::params![facts.now_ms.get() as i64],
    )
    .map_err(sql_error)?;
    Ok(commit)
}

#[doc(hidden)]
pub struct DispatchRow {
    pub commit: DispatchCommitV1,
    pub receipt: Option<DispatchReceiptV1>,
    pub state: DispatchStateV1,
}

pub(crate) fn dispatch_row_in(
    conn: &impl StoreConn,
    dispatch_id: &str,
    request_id: &str,
    principal_key: &str,
) -> Result<Option<DispatchRow>> {
    let row: Option<(String, String, Option<String>)> = conn
        .query_opt(
            "SELECT commit_json,state,receipt_json FROM connection_dispatches \
             WHERE dispatch_id=?1 AND request_id=?2 AND principal_key=?3",
            rusqlite::params![dispatch_id, request_id, principal_key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(sql_error)?;
    let Some((raw, state, receipt)) = row else {
        return Ok(None);
    };
    let commit = serde_json::from_str::<DispatchCommitV1>(&raw).map_err(|_| int_refusal())?;
    let receipt = match receipt {
        None => None,
        Some(raw) => {
            Some(serde_json::from_str::<DispatchReceiptV1>(&raw).map_err(|_| int_refusal())?)
        }
    };
    Ok(Some(DispatchRow {
        commit,
        receipt,
        state: parse_state(&state)?,
    }))
}

/// Settle the one claimed dispatch. A CAS from `committed` makes the
/// settlement win exactly once; an uncertain outcome stays reserved.
pub(crate) fn settle_dispatch_in(
    tx: &WriteTxn<'_>,
    commit: &DispatchCommitV1,
    outcome: ValidatedOutcomeV1,
) -> Result<SettlementV1> {
    let settlement = settle_connection_dispatch_v1(commit, outcome).map_err(coded)?;
    let receipt = &settlement.receipt;
    let state = state_str(receipt.state);
    let usage_json = match &receipt.usage {
        Some(usage) => Some(serde_json::to_string(usage).map_err(|_| refused())?),
        None => None,
    };
    let result_json = match &receipt.result {
        Some(result) => Some(serde_json::to_string(result).map_err(|_| refused())?),
        None => None,
    };
    let updated = tx
        .execute_raw(
            "UPDATE connection_dispatches SET state=?2,actual_micros=?3,usage_json=?4,\
             result_json=?5,error_code=?6,receipt_json=?7,settled_ms=?8 \
             WHERE dispatch_id=?1 AND state='committed'",
            rusqlite::params![
                commit.dispatch_id.as_str(),
                state,
                receipt.cost.actual_micros.map(|value| value.get() as i64),
                usage_json,
                result_json,
                receipt.error.as_ref().map(|error| error.code.as_str()),
                serde_json::to_string(receipt).map_err(|_| refused())?,
                now_ms()?,
            ],
        )
        .map_err(sql_error)?;
    if updated != 1 {
        return Err(Error::invalid(
            "state_conflict",
            "the dispatch state does not permit this transition",
        ));
    }
    let head = ledger_head_in(tx)?;
    let refs = vec![Digest::try_from(material_digest_for_domain(
        "cadence-protected-settlement-v1",
        &json!({
            "dispatch_id": commit.dispatch_id.as_str(),
            "commitment_digest": commit.commitment_digest.as_str(),
            "state": state,
            "actual_micros": receipt.cost.actual_micros.map(|value| value.get()),
        }),
    ))
    .map_err(|_| refused())?];
    let _ = append_record_in(tx, &head, LedgerMutationKindV1::Settlement, refs)?;
    if settlement.fence {
        // An overrun fences new protected admission; the history and the
        // actual validated cost stay readable for reconciliation.
        tx.execute_raw(
            "UPDATE connection_dispatch_config SET fenced=1 WHERE singleton=1",
            [],
        )
        .map_err(sql_error)?;
    }
    Ok(settlement)
}
