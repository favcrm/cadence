use super::super::credential_entry_rpc::{
    BoundedSecretInputV1, SecretKind, VerifiedHumanAttemptV1,
};
use super::executors::ProviderMaterial;
use super::support::{
    default_scopes, digest, ident, smtp_enrollment_metadata, synthetic_record, verification_result,
};
use super::ManagementEvidence;
use crate::error::{Error, Result};
use cadence_core::connection_dispatch::dto::ResolvedDestinationV1;
use serde_json::{json, Value};

// ---------------------------------------------------------------------------
// Human credential mutation
// ---------------------------------------------------------------------------

impl super::ProtectedConnections {
    /// The single trusted mutation behind an authenticated human attempt.
    /// Enrollment/rotation writes the encrypted custody row and the credential
    /// record; verification runs the real AUTH-only provider check through the
    /// same authority path. A verification never mints send authority.
    pub(crate) fn apply_human_attempt(
        &self,
        attempt: &VerifiedHumanAttemptV1,
        input: &BoundedSecretInputV1,
    ) -> Result<Value> {
        // The native-model source is a broker-private purpose, not a business
        // Connection: it never creates a Connection/wallet/vault row here and
        // never uses business funding.
        if crate::store::credential_requests::is_native_model_shape(attempt.shape()) {
            let shared = self.shared()?;
            return shared.native_model()?.apply_human_attempt(attempt, input);
        }
        let evidence = self.management_evidence()?;
        attempt.require_management_context(
            &evidence.workspace_id,
            &evidence.custody_domain,
            evidence.database_epoch.get(),
            evidence.owner_epoch.get(),
            &evidence.supervisor_generation,
        )?;
        match attempt.verb() {
            "verify" => {
                let material = self.verify_material(attempt)?;
                let settlement = self.verify(attempt, material, evidence)?;
                verification_result(settlement)
            }
            "enroll" | "rotate" => self.enroll(attempt, input, evidence),
            _ => Err(Error::invalid(
                "invalid_request",
                "the credential request verb is unsupported",
            )),
        }
    }

    fn enroll(
        &self,
        attempt: &VerifiedHumanAttemptV1,
        input: &BoundedSecretInputV1,
        profile_evidence: ManagementEvidence,
    ) -> Result<Value> {
        let shared = self.shared()?;
        // Bind this authorizing mutation to the actual authenticated
        // profile/owner evidence, re-read for this attempt. A revoked,
        // missing or forked owner refuses before any ciphertext or core row
        // lands, and no live agent runtime is needed for a first enrollment.
        let vault = shared.platform_custody.encrypted().ok_or_else(|| {
            Error::invalid(
                "custody_locked",
                "this daemon has no protected encrypted custody profile — an \
                 operator must provision the isolated custody key and unlock it \
                 before a protected credential can be saved",
            )
        })?;
        let key_id = vault.key_id().ok_or_else(|| {
            Error::invalid(
                "custody_locked",
                "protected custody is locked — unlock it before a credential can be saved",
            )
        })?;
        let rotated = attempt.verb() == "rotate";
        let existing = match attempt.connection_id() {
            Some(connection_id) => Some(
                shared
                    .store
                    .connection_credential(connection_id)?
                    .ok_or_else(|| Error::invalid("request_changed", "the connection changed"))?,
            ),
            None => None,
        };
        let (base, revision) = match (&existing, rotated) {
            (Some(record), true) => {
                if let Some(expected) = attempt.expected_credential_revision() {
                    if record.credential_revision != expected as u64 {
                        return Err(Error::invalid("stale_revision", "the credential changed"));
                    }
                }
                let next = record
                    .credential_revision
                    .checked_add(1)
                    .ok_or_else(|| Error::invalid("state_conflict", "the revision is exhausted"))?;
                (record.clone(), next)
            }
            (Some(_), false) => {
                return Err(Error::invalid(
                    "request_changed",
                    "the connection is already enrolled",
                ))
            }
            (None, true) => {
                return Err(Error::invalid("request_changed", "the connection changed"))
            }
            (None, false) => {
                if attempt.expected_credential_revision().is_some() {
                    return Err(Error::invalid("stale_revision", "the credential changed"));
                }
                (synthetic_record(attempt), 1)
            }
        };
        if base.platform != attempt.provider() {
            return Err(Error::invalid("request_changed", "the provider changed"));
        }
        let (bytes, exchange, screen) = match input.kind() {
            SecretKind::SmtpPassword => {
                // A fresh enrollment is the only path where the human typed a
                // transport. Rotation inherits the pinned, already-admitted
                // transport: the current ciphertext is opened under its own
                // credential revision/key id/AAD and only the password is
                // replaced. No model, caller or browser can repoint it.
                let enrollment = match (input.transport(), rotated) {
                    (Some(transport), false) => crate::platform::smtp::SmtpEnrollment {
                        host: transport.host().to_string(),
                        port: transport.port(),
                        tls_mode: transport.tls_mode().to_string(),
                        username: transport.username().to_string(),
                        secret: input.expose().to_vec(),
                        sender: transport.sender().to_string(),
                        sender_name: transport.sender_name().to_string(),
                    },
                    (Some(_), true) => {
                        return Err(Error::invalid(
                            "invalid_request",
                            "SMTP rotation inherits the pinned transport",
                        ))
                    }
                    (None, true) => {
                        let current = self.decode_smtp_projection(&base)?;
                        let secret = std::str::from_utf8(input.expose()).map_err(|_| {
                            Error::invalid("invalid_request", "the credential is unusable")
                        })?;
                        crate::platform::smtp::overlay_rotate(
                            &current,
                            &json!({ "secret": secret }),
                        )?
                    }
                    (None, false) => {
                        return Err(Error::invalid(
                            "invalid_request",
                            "the SMTP transport is missing",
                        ))
                    }
                };
                let bytes = crate::platform::smtp::custody_bytes(&enrollment)?;
                crate::platform::refuse_leak(
                    "protected SMTP enrollment",
                    &smtp_enrollment_metadata(&enrollment),
                    &enrollment.secret,
                )?;
                (bytes, "smtp".to_string(), enrollment.secret)
            }
            SecretKind::OpenRouterApiKey => {
                let text = std::str::from_utf8(input.expose())
                    .map_err(|_| Error::invalid("invalid_request", "the credential is unusable"))?;
                if text.trim() != text {
                    return Err(Error::invalid(
                        "invalid_request",
                        "the credential is unusable",
                    ));
                }
                (
                    input.expose().to_vec(),
                    "token".to_string(),
                    input.expose().to_vec(),
                )
            }
            SecretKind::NativeProviderApiKey | SecretKind::NativeProviderDevinCredentials => {
                return Err(Error::invalid(
                    "invalid_request",
                    "native provider sources cannot become business Connections",
                ))
            }
            SecretKind::None => {
                return Err(Error::invalid(
                    "invalid_request",
                    "the credential is missing",
                ))
            }
        };
        if base.platform == crate::platform::agenticos_provider::PLATFORM
            && input.kind() != SecretKind::OpenRouterApiKey
        {
            return Err(Error::invalid(
                "invalid_request",
                "agenticos-provider credentials require the token shape",
            ));
        }
        let workspace_id = shared.store.connection_workspace_id()?;
        // The secret is screened against every piece of metadata that will be
        // persisted BEFORE any of it lands.
        crate::platform::refuse_leak(
            "protected credential record",
            &format!(
                "{} {} {} {}",
                base.connection_id, base.platform, base.account, exchange
            ),
            &screen,
        )?;
        let scopes = if attempt.scopes().is_empty() {
            default_scopes(attempt.provider())
        } else {
            attempt.scopes().to_vec()
        };
        if base.platform == crate::platform::agenticos_provider::PLATFORM
            && scopes != [crate::platform::agenticos_provider::SCOPE_DEDICATED_READ]
        {
            return Err(Error::invalid(
                "invalid_request",
                "agenticos-provider credentials require the provider.read.dedicated scope",
            ));
        }
        let identity = crate::platform::encrypted_sqlite::ExpectedIdentity {
            workspace_id,
            connection_id: base.connection_id.clone(),
            provider: base.platform.clone(),
            account: base.account.clone(),
            credential_revision: revision,
            exchange: exchange.clone(),
            key_id,
        };
        let reference = vault.write_row(&identity, &bytes)?;
        let record = crate::store::CredentialRecord {
            connection_id: base.connection_id,
            credential_revision: revision,
            platform: base.platform,
            account: base.account,
            scopes,
            fingerprint: crate::secret::fingerprint(&screen),
            custody: reference,
            exchange,
            enrolled_at: crate::store::now_public(),
            by: if rotated {
                "human:rotate".to_string()
            } else {
                "human:enroll".to_string()
            },
        };
        shared
            .store
            .platform_enroll(&record, rotated, Some("protected-encrypted"))?;
        // The credential revision change is authorizing: its journaled head
        // must be acknowledged by the external floor before this reports
        // success. A lost acknowledgement is outcome_unknown, never a retried
        // mutation. The checkpoint carries the real authenticated owner epoch
        // (not the database epoch) so an owner restart still acknowledges.
        let workspace_id = shared.store.connection_workspace_id()?;
        if workspace_id != profile_evidence.workspace_id {
            return Err(Error::invalid(
                "placement_changed",
                "the protected workspace changed",
            ));
        }
        shared.store.protected_commit_checkpoint(
            &workspace_id,
            profile_evidence.owner_epoch,
            digest(
                "cadence-protected-credential-mutation-v1",
                &json!({
                    "connection_id": record.connection_id,
                    "credential_revision": record.credential_revision,
                    "provider": record.platform,
                    "verb": if rotated { "rotate" } else { "enroll" },
                }),
            )?,
        )?;
        Ok(json!({
            "connection_id": record.connection_id,
            "credential_revision": record.credential_revision,
            "provider": record.platform,
            "status": if rotated { "rotated" } else { "saved" },
            "custody": "protected-encrypted",
        }))
    }

    fn verify_material(&self, attempt: &VerifiedHumanAttemptV1) -> Result<ProviderMaterial> {
        let shared = self.shared()?;
        let connection_id = attempt
            .connection_id()
            .ok_or_else(|| Error::invalid("request_changed", "the verification target changed"))?;
        let record = shared
            .store
            .connection_credential(connection_id)?
            .ok_or_else(|| Error::invalid("request_changed", "the connection changed"))?;
        if record.platform != "smtp" {
            return Err(Error::invalid(
                "unsupported_verification",
                "the provider has no reviewed verification adapter",
            ));
        }
        let projection = {
            let operation = shared.custody_operation()?;
            let witness =
                operation.witness(super::super::custody_rpc::CustodyUse::Connections, &record)?;
            let bytes = shared.platform_custody.load_encrypted(&witness)?;
            let (_, projection) = crate::platform::smtp::custody_decode(&bytes)?;
            projection
        };
        let verification_request_id = attempt
            .verification_request_id()
            .ok_or_else(|| Error::invalid("request_changed", "the verification record changed"))?;
        let body = serde_json::to_vec(&json!({
            "kind": "smtp.verify@1",
            "verification_request_id": verification_request_id,
        }))
        .map_err(|e| Error::internal(e.to_string()))?;
        Ok(ProviderMaterial {
            destination: ResolvedDestinationV1 {
                kind: cadence_core::connection_dispatch::DestinationKindV1::Smtp,
                host: ident(&projection.host)?,
                port: Some(projection.port),
                path: None,
            },
            body,
            recipient: None,
            approval_id: None,
            key_id: ident(&record.custody)?,
            smtp_test_ca: shared.smtp_test_ca.clone(),
        })
    }
}
