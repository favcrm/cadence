#![cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64")),
    allow(dead_code, unused_imports)
)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use serde_json::{json, Value};
use zeroize::Zeroizing;

use cadence_core::connection_dispatch::{Digest, Revision};

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
use crate::daemon::credential_entry_rpc::{
    BoundedSecretInputV1, SecretKind, VerifiedHumanAttemptV1,
};
use crate::daemon::Shared;
use crate::error::{Error, Result};
use crate::platform::encrypted_sqlite::ExpectedIdentity;
use crate::protected_runtime::ops::RuntimeCaller;
use crate::store::native_model_turn as durable;

use super::authorization::{
    material_digest_for_runtime, model_uid_map, parse_devin_credentials, require_source_account,
};
use super::catalog::DEVIN;
use super::{now_ms, refused, NativeModelBroker, SOURCE_EXCHANGE};

impl NativeModelBroker {
    // -- durable task binding ----------------------------------------------

    pub(crate) fn bind_task(
        &self,
        caller: &RuntimeCaller,
        client_message_id: &str,
        claim: &crate::store::NativeTurnClaim,
        turn_token: &str,
    ) -> Result<NativeModelTaskGuard> {
        for (value, what) in [
            (client_message_id, "client message"),
            (turn_token, "turn token"),
        ] {
            if value.is_empty() || value.len() > 200 || value.bytes().any(|b| b.is_ascii_control())
            {
                return Err(refused(
                    "invalid_request",
                    &format!("the {what} binding is malformed"),
                ));
            }
        }
        let evidence = self.measured(caller)?;
        let shared = self.shared()?;
        // Both IDs name the same message on the owned console protocol.
        // The Store checks the exact actor attempt in the task's write.
        let candidate = durable::TaskRow {
            durable_task_id: uuid::Uuid::new_v4().to_string(),
            workspace_id: evidence.workspace_id.clone(),
            agent_uid: evidence.agent_uid.clone(),
            session_binding: evidence.session_binding.clone(),
            client_message_id: client_message_id.to_owned(),
            server_message_id: client_message_id.to_owned(),
            turn_token: turn_token.to_owned(),
            state: durable::TASK_ACTIVE.to_string(),
            created_ms: now_ms(),
        };
        let (task, lease) = shared.store.bind_claimed_native_task(claim, &candidate)?;
        let key = Self::runtime_key(&evidence.runtime_id, &evidence.session_binding);
        {
            let mut active = self
                .active
                .lock()
                .map_err(|_| Error::internal("native model task lock poisoned"))?;
            if let Some(existing) = active.get(&key) {
                if existing.durable_task_id != task.durable_task_id {
                    return Err(refused(
                        "concurrency_limit",
                        "another model turn is already active on this runtime",
                    ));
                }
            }
            active.insert(key.clone(), task);
        }
        Ok(NativeModelTaskGuard {
            shared: Arc::downgrade(&shared),
            active: Arc::clone(&self.active),
            lease,
            runtime_key: key,
            fenced: Mutex::new(false),
        })
    }

    // -- trusted human source link -----------------------------------------

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub(crate) fn apply_human_attempt(
        &self,
        attempt: &VerifiedHumanAttemptV1,
        input: &BoundedSecretInputV1,
    ) -> Result<Value> {
        let route = self.route()?;
        if attempt.provider() != route.provider || attempt.connection_id().is_some() {
            return Err(refused(
                "unsupported_transport",
                "the native model source request is not a supported provider link",
            ));
        }
        let shared = self.shared()?;
        let workspace = shared.store.connection_workspace_id()?;
        let vault = shared
            .platform_custody
            .encrypted()
            .cloned()
            .ok_or_else(|| {
                refused(
                    "auth_unavailable",
                    "the daemon has no protected encrypted custody",
                )
            })?;
        let kind = match attempt.shape() {
            Some("native-model-api-key") => "api_key",
            Some("native-model-devin-credentials") if route.provider == DEVIN => "credentials",
            _ => {
                return Err(refused(
                    "unsupported_content",
                    "the native model source submission is not supported",
                ))
            }
        };
        match attempt.verb() {
            "verify" if input.kind() != SecretKind::None => {
                return Err(refused(
                    "invalid_request",
                    "a verification request carries no credential",
                ));
            }
            "enroll" | "rotate" => {
                let expected = if kind == "api_key" {
                    SecretKind::NativeProviderApiKey
                } else {
                    SecretKind::NativeProviderDevinCredentials
                };
                if input.kind() != expected {
                    return Err(refused(
                        "invalid_request",
                        "the submitted credential does not match the requested shape",
                    ));
                }
            }
            "verify" => {
                // The initial qualified profile has no reviewed human
                // authentication-only adapter for this provider. Decrypting
                // custody proves the material exists, not that the provider
                // accepted the sign-in, so a presence check must never complete
                // a verification attempt as verified. Refusing here changes no
                // source or verification state.
                return Err(refused(
                    "unsupported_verification",
                    "this profile has no reviewed sign-in verification for the native model source",
                ));
            }
            _ => {
                return Err(refused(
                    "invalid_request",
                    "the credential request verb is unsupported",
                ))
            }
        }

        let (bytes, origin_hint) = match kind {
            "api_key" => {
                let text = std::str::from_utf8(input.expose())
                    .map_err(|_| refused("invalid_request", "the native model key is unusable"))?;
                let trimmed = text.trim();
                if trimmed.is_empty()
                    || trimmed.len() > 8192
                    || trimmed
                        .bytes()
                        .any(|b| b.is_ascii_control() || b == b' ' || b == b'\t')
                {
                    return Err(refused(
                        "invalid_request",
                        "the native model key is unusable",
                    ));
                }
                (Zeroizing::new(trimmed.as_bytes().to_vec()), None)
            }
            "credentials" => {
                let text = std::str::from_utf8(input.expose()).map_err(|_| {
                    refused("unsupported_content", "the credential file is not UTF-8")
                })?;
                if text.len() > 65_536 {
                    return Err(refused(
                        "payload_too_large",
                        "the credential file exceeds its bound",
                    ));
                }
                let parsed = parse_devin_credentials(text)?;
                (Zeroizing::new(parsed.0), parsed.1)
            }
            _ => unreachable!(),
        };

        let key_id = vault
            .key_id()
            .ok_or_else(|| refused("auth_unavailable", "protected custody is locked"))?;
        let rotated = attempt.verb() == "rotate";
        let existing =
            if rotated {
                Some(shared.store.native_model_rotation_source(
                    attempt.target_id(),
                    &route.provider,
                    attempt.expected_credential_revision().ok_or_else(|| {
                        refused("invalid_request", "the source revision is required")
                    })?,
                )?)
            } else {
                None
            };
        let account = match existing.as_ref() {
            Some(source) => source.account.clone(),
            None => route
                .backend
                .agenticos_workspace()
                .map_or_else(|| uuid::Uuid::new_v4().to_string(), str::to_owned),
        };
        require_source_account(route, &account)?;
        let origin = match &origin_hint {
            Some(origin) => route.require_origin(origin)?,
            None => existing
                .as_ref()
                .map(|source| source.origin.clone())
                .unwrap_or_else(|| route.default_origin.clone()),
        };
        let source_id = existing
            .as_ref()
            .map(|source| source.source_id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let revision = existing
            .as_ref()
            .map(|source| source.revision + 1)
            .unwrap_or(1);
        let catalog_revision = i64::try_from(route.catalog_revision)
            .map_err(|_| Error::internal("catalog revision out of range"))?;
        let model_uid_map = model_uid_map(route)?;
        crate::platform::refuse_leak(
            "native model source",
            &format!(
                "{source_id} {account} {origin} {} {model_uid_map}",
                revision
            ),
            &bytes,
        )
        .map_err(|_| {
            refused(
                "invalid_request",
                "the native model source would disclose its own key",
            )
        })?;
        // Authenticated evidence first: no custody or metadata write happens
        // unless the live owner/profile chain answers with its real epoch. The
        // ledger's `database_epoch` is never the checkpoint's owner epoch — an
        // owner restart advances the owner epoch without restoring or
        // incrementing the database.
        let (evidence, owner_epoch) = self.management_owner_evidence(&workspace)?;
        attempt.require_management_context(
            &evidence.workspace_id,
            evidence.custody_domain,
            evidence.database_epoch,
            evidence.owner_epoch,
            &evidence.supervisor_generation,
        )?;
        let identity = ExpectedIdentity {
            workspace_id: workspace.clone(),
            connection_id: source_id.clone(),
            provider: route.provider.clone(),
            account: account.clone(),
            credential_revision: u64::try_from(revision)
                .map_err(|_| Error::internal("the source revision is out of range"))?,
            exchange: SOURCE_EXCHANGE.to_string(),
            key_id,
        };
        let reference = vault.write_row(&identity, bytes.as_slice())?;
        let now = now_ms();
        let action = if rotated { "rotated" } else { "linked" };
        let actor = format!("human:{}", attempt.request_id());
        let existing_revision = existing.as_ref().map(|source| source.revision);
        // The exact row this commit produces. The checkpoint binds this
        // binding, so it is derived before the mutation and verified against
        // the row that actually commits.
        let next = durable::SourceRow {
            source_id,
            workspace_id: workspace.clone(),
            provider: route.provider.clone(),
            account,
            revision,
            origin,
            origin_kind: if kind == "credentials" {
                durable::ORIGIN_CREDENTIALS.to_string()
            } else {
                durable::ORIGIN_PINNED.to_string()
            },
            catalog_revision,
            model_uid_map,
            vault_reference: reference,
            key_id: key_id.to_vec(),
            state: durable::SOURCE_ACTIVE.to_string(),
            created_ms: existing
                .as_ref()
                .map(|source| source.created_ms)
                .unwrap_or(now),
            updated_ms: now,
        };
        let binding = material_digest_for_runtime(&next, &workspace)?;
        let digest = Digest::try_from(binding.clone())
            .map_err(|_| Error::internal("source binding digest is malformed"))?;
        let workspace_for_verify = workspace.clone();
        // One commit and one external acknowledgement. A lost acknowledgement
        // fences protected admission and answers `outcome_unknown`; the
        // mutation is never re-run.
        let stored = shared.store.protected_save_native_model_source(
            &workspace,
            owner_epoch,
            digest,
            existing_revision,
            next,
            action,
            &actor,
            now,
            move |stored| {
                if material_digest_for_runtime(stored, &workspace_for_verify)? != binding {
                    return Err(Error::internal(
                        "the native model source binding changed under its commit",
                    ));
                }
                Ok(())
            },
        )?;
        Ok(json!({
            "source_id": stored.source_id,
            "revision": stored.revision.to_string(),
            "state": stored.state,
            "verification": "saved",
        }))
    }

    /// The trusted owner hook that fences a source for new preparation and
    /// admission. The private child is per-turn, so no cached key survives.
    pub(crate) fn fence_source(
        &self,
        workspace_id: &str,
        source_id: &str,
        owner_epoch: Revision,
        state: &str,
    ) -> Result<()> {
        let state = match state {
            "locked" => durable::SOURCE_LOCKED,
            "revoked" => durable::SOURCE_REVOKED,
            _ => {
                return Err(refused(
                    "invalid_request",
                    "the source state is unsupported",
                ))
            }
        };
        let shared = self.shared()?;
        let workspace = workspace_id.to_string();
        let id = source_id.to_string();
        let action = if state == durable::SOURCE_REVOKED {
            "revoked"
        } else {
            "locked"
        };
        let now = now_ms();
        let state = state.to_string();
        // Preserve the management nonce's already-checked owner epoch. A later
        // owner change may leave an unknown fenced commitment, never success
        // under a freshly rebound epoch.
        let mut expected = shared
            .store
            .native_model_source(&workspace, &id)?
            .ok_or_else(|| refused("auth_unavailable", "the model source is unknown"))?;
        expected.state = state.clone();
        let binding = material_digest_for_runtime(&expected, &workspace)?;
        let digest = Digest::try_from(binding.clone())
            .map_err(|_| Error::internal("source binding digest is malformed"))?;
        let workspace_for_verify = workspace.clone();
        shared.store.protected_fence_native_model_source(
            &workspace,
            &id,
            owner_epoch,
            digest,
            &state,
            action,
            now,
            move |fenced| {
                if material_digest_for_runtime(fenced, &workspace_for_verify)? != binding {
                    // Never commit a fence that a concurrent rotation made
                    // stale; the transaction rolls back, nothing was applied.
                    return Err(refused(
                        "stale_configuration",
                        "the native model source changed under its commit",
                    ));
                }
                Ok(())
            },
        )
    }
}

/// A held turn binding. Dropping it fences the task for new preparation; the
/// adapter may also call [`Self::fence`] explicitly on settle/interrupt.
pub(crate) struct NativeModelTaskGuard {
    shared: Weak<Shared>,
    active: Arc<Mutex<HashMap<String, durable::TaskRow>>>,
    lease: durable::NativeTaskLease,
    runtime_key: String,
    fenced: Mutex<bool>,
}

impl NativeModelTaskGuard {
    pub(crate) fn fence(&self, reason: &str) {
        let mut fenced = match self.fenced.lock() {
            Ok(fenced) => fenced,
            Err(_) => return,
        };
        if *fenced {
            return;
        }
        *fenced = true;
        if let Some(shared) = self.shared.upgrade() {
            let _ = shared
                .store
                .fence_claimed_native_task(&self.lease, reason, now_ms());
        }
        if let Ok(mut active) = self.active.lock() {
            if active
                .get(&self.runtime_key)
                .map(|task| task.durable_task_id == self.lease.id())
                .unwrap_or(false)
            {
                active.remove(&self.runtime_key);
            }
        }
    }
}

impl Drop for NativeModelTaskGuard {
    fn drop(&mut self) {
        self.fence("the native model turn ended");
    }
}
