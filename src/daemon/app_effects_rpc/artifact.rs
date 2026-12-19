use super::super::*;
use crate::issue::app_catalog::workspace;
use crate::platform::agenticos_external::publish::bare_digest;
use crate::store::{app_bindings::BindingProof, app_effects, app_runs, EffectRow};

// Only positively classified SMTP adds native JSON-content patterns. Opaque
// credentials retain the unchanged global raw whole/Unicode-window screen.
fn publication_refuse_leak(
    legacy_smtp: bool,
    what: &'static str,
    text: &str,
    secret: &[u8],
) -> Result<()> {
    crate::platform::refuse_leak(what, text, secret)?;
    if !legacy_smtp {
        return Ok(());
    }
    let secret = std::str::from_utf8(secret)
        .map_err(|_| Error::rejected("app release credential is invalid — withheld"))?;
    let characters: Vec<_> = secret.chars().collect();
    // Select each original eight-character window BEFORE encoding it.
    for pattern in std::iter::once(secret.to_string()).chain(
        characters
            .windows(8)
            .map(|window| window.iter().collect::<String>()),
    ) {
        let encoded = serde_json::to_string(&pattern)?;
        // Remove exactly the two quotes constructed by string serialization.
        let content = &encoded[1..encoded.len() - 1];
        if content != pattern && text.contains(content) {
            return Err(Error::internal(format!(
                "{what} would carry the enrolled credential — withheld"
            )));
        }
    }
    Ok(())
}

/// The frozen image digest in the canonical bare form. Effects staged before
/// CAD-1304 carry custody's `sha256:<hex>`; both forms read as the same digest.
pub(super) fn frozen_image_digest(authority: &Value) -> Option<&str> {
    authority["image_digest"].as_str().map(bare_digest)
}

// Callers classify the durable record while holding the custody lock.
fn publication_smtp_envelope(
    legacy_smtp: bool,
    bytes: &[u8],
) -> Result<Option<crate::platform::smtp::SmtpEnvelope>> {
    if !legacy_smtp {
        return Ok(None);
    }
    let (envelope, projection) = crate::platform::smtp::custody_decode(bytes)
        .map_err(|_| Error::rejected("app release credential is invalid — withheld"))?;
    publication_refuse_leak(
        true,
        "smtp publication projection",
        &projection.to_json().to_string(),
        envelope.secret(),
    )?;
    Ok(Some(envelope))
}

impl Shared {
    pub(in super::super) fn stage_app_artifact(&self, params: &Value) -> Result<Value> {
        let run_id = required_str(params, "run_id")?;
        let run = self.store.app_run_show(run_id)?;
        let install = required_str(&run, "install_id")?;
        let request_id = required_str(params, "request_id")?;
        crate::proto::identifier(request_id, "app release request id")?;
        let request = format!(
            "app-release-{}",
            uuid::Uuid::new_v5(
                &uuid::Uuid::NAMESPACE_OID,
                format!("{install}:{request_id}").as_bytes()
            )
            .simple()
        );
        let pm = self.pm_at(&self.pm_dir()?)?;
        workspace::with_completed_bundle_snapshot(
            &pm,
            install,
            required_str(&run["snapshot"], "bundle_digest")?,
            |bundle, files| {
                let _custody = self.custody_operation()?;
                let _release = self
                    .app_screen
                    .app_release_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let slot = required_str(params, "slot")?;
                let material = self.store.app_publication_material(
                    run_id,
                    required_str(params, "artifact_id")?,
                    required_str(bundle, "digest")?,
                    slot,
                )?;
                let proof: BindingProof = serde_json::from_value(material["binding"].clone())
                    .map_err(|_| Error::rejected("frozen publication binding is invalid"))?;
                // Before prepare/preview, cached stage receipts or any
                // input-derived persistence; a binding is not a decrypt permit.
                self.refuse_encrypted_binding(&proof.config)?;
                self.app_binding_receipt_current(
                    install,
                    run["context_id"].as_str(),
                    slot,
                    &proof,
                    bundle,
                    files,
                )?;
                let effect_id = match self.store.effect_by_request(&request)? {
                    Some(row) => row.effect_id,
                    None => format!("effect-{}", uuid::Uuid::new_v4().simple()),
                };
                let artifact = &material["artifact"];
                let mut authority = json!({"schema":1,"install_id":install,"context":run["snapshot"]["context"],
                "run_id":run_id,"run_snapshot_digest":run["snapshot_digest"],"epoch":run["epoch"],
                "bundle_digest":bundle["digest"],"artifact_id":artifact["id"],"artifact_digest":artifact["digest"],
                "slot":slot,"binding":proof,"material_digest":app_runs::material_digest(&material),
                "producer_receipt_digest":app_runs::material_digest(&material["producer_receipt"]),
                "review_receipt_digest":app_runs::material_digest(&material["review_receipt"])});
                if let Some(asset) = material.get("asset") {
                    authority["asset"] = asset.clone();
                }
                let core_digest = app_effects::authority_digest(&authority);
                let mut provenance = json!({"schema":1,"authorization_kind":"app_artifact","effect_id":effect_id,"authority_digest":core_digest,
                "install_id":install,"context_id":run["context_id"],"context_revision":run["snapshot"]["context"]["revision"],
                "context_digest":run["snapshot"]["context"]["digest"],"run_id":run_id,"run_snapshot_digest":run["snapshot_digest"],
                "artifact_id":artifact["id"],"artifact_digest":artifact["digest"],"binding_id":proof.id,
                "binding_revision":proof.revision,"binding_digest":proof.digest,
                "connection_id":proof.config["connection_id"],"connection_kind":proof.config["connection_kind"],
                "connection_revision":proof.config["connection_revision"],"registration_digest":proof.config["registration_digest"],
                "sink_registration":proof.config["sink_registration"],"mapping":proof.config["mapping"],
                "review_receipt_digest":authority["review_receipt_digest"]});
                if let Some(asset) = material.get("asset") {
                    provenance["asset"] = asset.clone();
                }
                authority["provenance"] = provenance;
                let provider = required_str(&proof.config, "provider")?;
                let account = required_str(&proof.config, "account")?;
                let tool = required_str(&proof.config["mapping"], "tool")?;
                let adapter = self
                    .platforms
                    .get(provider)
                    .ok_or_else(|| Error::rejected("publication adapter unavailable"))?;
                let legacy_smtp = self.legacy_smtp_publication(provider, account)?;
                let input = adapter
                    .prepare_app_artifact(
                        required_str(params, "title")?,
                        required_str(artifact, "text")?,
                        &authority["provenance"],
                        material.get("asset"),
                    )
                    .map_err(|error| {
                        if legacy_smtp {
                            Error::rejected("app release preparation failed — withheld")
                        } else {
                            Error::rejected(error)
                        }
                    })?;
                let preview = adapter.preview(account, tool, &input);
                if serde_json::to_vec(&input)?.len() > 64 * 1024 || preview.len() > 16 * 1024 {
                    return Err(Error::rejected(
                        "publication input or complete preview exceeds its byte bound",
                    ));
                }
                let bytes = crate::platform::load_credential(
                    &self.store,
                    &self.platform_custody,
                    provider,
                    account,
                )?;
                let envelope = publication_smtp_envelope(legacy_smtp, &bytes)?;
                let secret = envelope.as_ref().map_or(
                    bytes.as_slice(),
                    crate::platform::smtp::SmtpEnvelope::secret,
                );
                publication_refuse_leak(
                    legacy_smtp,
                    "app release input",
                    &input.to_string(),
                    secret,
                )?;
                publication_refuse_leak(legacy_smtp, "app release preview", &preview, secret)?;
                let input_summary = required_str(params, "title")?;
                if legacy_smtp {
                    publication_refuse_leak(
                        legacy_smtp,
                        "app release input",
                        input_summary,
                        secret,
                    )?;
                    publication_refuse_leak(
                        legacy_smtp,
                        "app release input",
                        &serde_json::to_string(input_summary)?,
                        secret,
                    )?;
                }
                let row = EffectRow {
                    effect_id,
                    request,
                    agent: required_str(&run["snapshot"], "owner_pm")?.into(),
                    platform: provider.into(),
                    account: account.into(),
                    tool: tool.into(),
                    label: None,
                    input,
                    input_summary: input_summary.into(),
                    preview,
                    source_name: None,
                    source_hash: Some(required_str(artifact, "digest")?.into()),
                    scopes: serde_json::from_value(proof.config["mapping"]["scopes"].clone())?,
                    task: None,
                    state: "waiting".into(),
                    close_reason: None,
                    decision: None,
                    outcome: None,
                    needs_you: false,
                    staged_at: 0.0,
                    updated_at: 0.0,
                };
                self.store.app_effect_stage(&row, &authority)
            },
        )
    }

    pub(super) fn app_release_current(
        &self,
        authority: &Value,
        bundle: &Value,
        files: &std::collections::BTreeMap<String, String>,
    ) -> Result<()> {
        let install = required_str(authority, "install_id")?;
        let proof: BindingProof = serde_json::from_value(authority["binding"].clone())
            .map_err(|_| Error::rejected("app effect binding receipt is invalid"))?;
        // Also covers accepting a historical waiting row, before deciding
        // it. Decline/reconciliation do not call this execution validation.
        self.refuse_encrypted_binding(&proof.config)?;
        let slot = required_str(authority, "slot")?;
        self.app_binding_receipt_current(
            install,
            authority["context"]["id"].as_str(),
            slot,
            &proof,
            bundle,
            files,
        )?;
        let material = self.store.app_publication_material(
            required_str(authority, "run_id")?,
            required_str(authority, "artifact_id")?,
            required_str(bundle, "digest")?,
            slot,
        )?;
        if app_runs::material_digest(&material) != authority["material_digest"] {
            return Err(Error::rejected(
                "accepted publication material receipt changed",
            ));
        }
        Ok(())
    }

    fn legacy_smtp_publication(&self, provider: &str, account: &str) -> Result<bool> {
        if provider != crate::platform::smtp::PLATFORM
            || crate::platform::is_builtin(provider, account)
        {
            return Ok(false);
        }
        Ok(self
            .store
            .platform_credential(provider, account)?
            .is_some_and(|record| {
                record.platform == crate::platform::smtp::PLATFORM
                    && record.exchange == crate::platform::smtp::ENROLLMENT_SHAPE
                    && matches!(
                        record.custody.as_str(),
                        crate::platform::custody::FILE_TAG
                            | crate::platform::custody::LIBSECRET_TAG
                    )
            }))
    }

    /// CAD-1258: lock 1 (PM → custody → release) verifies the frozen release
    /// and takes the exactly-once claim; the credential-bearing provider call
    /// and read-back run with NO lock held; lock 2 re-verifies the same
    /// authority and only then records the outcome. A release whose authority
    /// changed meanwhile is recorded as uncertain (reconcile), never as
    /// released, and the claim keeps the provider from being called twice.
    pub(super) fn execute_app_artifact(&self, id: &str, digest: &str) -> Result<Value> {
        let frozen = self.store.app_effect_show(id)?;
        let authority = &frozen["effect"]["authority"];
        let pm = self.pm_at(&self.pm_dir()?)?;
        let install = required_str(authority, "install_id")?;
        let bundle_digest = required_str(authority, "bundle_digest")?;
        let claimed = workspace::with_completed_bundle_snapshot(
            &pm,
            install,
            bundle_digest,
            |bundle, files| {
                let _custody = self.custody_operation()?;
                let _release = self
                    .app_screen
                    .app_release_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                self.app_release_current(authority, bundle, files)?;
                let config = &authority["binding"]["config"];
                let provider = required_str(config, "provider")?;
                let account = required_str(config, "account")?;
                let legacy_smtp = self.legacy_smtp_publication(provider, account)?;
                let bytes = crate::platform::load_credential(
                    &self.store,
                    &self.platform_custody,
                    provider,
                    account,
                )?;
                let envelope = publication_smtp_envelope(legacy_smtp, &bytes)?;
                let row = self
                    .store
                    .app_effect_claim(id, digest, |conn, current| {
                        let material = crate::store::Store::app_publication_material_tx(
                            conn,
                            required_str(current, "run_id")?,
                            required_str(current, "artifact_id")?,
                            required_str(bundle, "digest")?,
                            required_str(current, "slot")?,
                        )?;
                        Ok(app_runs::material_digest(&material) == current["material_digest"])
                    })?
                    .ok_or_else(|| {
                        Error::rejected("app effect execution claim was not acquired")
                    })?;
                // No SQLite guard survives the checked claim. The trusted barrier
                // exposes precisely the Local commit/revoke ordering in tests.
                if self
                    .app_screen
                    .app_release_claim_gate
                    .as_ref()
                    .is_some_and(|gate| !gate(&row))
                {
                    return Ok(None);
                }
                let adapter = self
                    .platforms
                    .get(provider)
                    .ok_or_else(|| Error::rejected("publication adapter unavailable"))?;
                Ok(Some((
                    row,
                    Arc::clone(adapter),
                    bytes,
                    envelope,
                    legacy_smtp,
                )))
            },
        )?;
        let Some((row, adapter, bytes, envelope, legacy_smtp)) = claimed else {
            return self.store.app_effect_show(id);
        };
        let secret = envelope.as_ref().map_or(
            bytes.as_slice(),
            crate::platform::smtp::SmtpEnvelope::secret,
        );
        crate::issue::lockseam::outside_lock("app-release-provider-call");
        let result = adapter.execute_app_artifact(
            &bytes,
            &row.tool,
            &row.input,
            id,
            row.source_hash.as_deref(),
        );
        let verified = adapter.read_back(&row.tool, &row.input);
        let (ok, uncertain, outcome) = match result {
            Ok(value) => {
                let outcome = json!({"kind":"released","result":value,"verified":verified});
                if publication_refuse_leak(
                    legacy_smtp,
                    "app release outcome",
                    &outcome["result"].to_string(),
                    secret,
                )
                .is_err()
                {
                    let verified = if legacy_smtp {
                        crate::contract_fixture::Verified::Unknown
                    } else {
                        verified
                    };
                    (
                        false,
                        true,
                        json!({"kind":"uncertain","error":"provider outcome withheld","verified":verified}),
                    )
                } else {
                    (true, false, outcome)
                }
            }
            Err(error) if legacy_smtp => {
                let (uncertain, error) = match error {
                    crate::platform::AppArtifactError::Refused(error) => (false, error),
                    crate::platform::AppArtifactError::Uncertain(error) => (true, error),
                };
                let outcome = json!({"kind":if uncertain { "uncertain" } else { "refused" },"error":error,"verified":verified});
                if publication_refuse_leak(
                    legacy_smtp,
                    "app release error",
                    outcome["error"].as_str().unwrap(),
                    secret,
                )
                .is_err()
                    || publication_refuse_leak(
                        legacy_smtp,
                        "app release error",
                        &outcome["error"].to_string(),
                        secret,
                    )
                    .is_err()
                {
                    (
                        false,
                        true,
                        json!({"kind":"uncertain","error":"provider error withheld","verified":crate::contract_fixture::Verified::Unknown}),
                    )
                } else {
                    (false, uncertain, outcome)
                }
            }
            Err(error) => {
                let (uncertain, error) = match error {
                    crate::platform::AppArtifactError::Refused(error) => (false, error),
                    crate::platform::AppArtifactError::Uncertain(error) => (true, error),
                };
                let error =
                    if crate::platform::refuse_leak("app release error", &error, &bytes).is_err() {
                        "provider error withheld".to_string()
                    } else {
                        error
                    };
                (
                    false,
                    uncertain,
                    json!({"kind":if uncertain { "uncertain" } else { "refused" },"error":error,"verified":verified}),
                )
            }
        };
        // CAD-1258 interleaving point: a revoke or upgrade may land here.
        crate::issue::lockseam::outside_lock("app-release-before-record");
        let recorded = workspace::with_completed_bundle_snapshot(
            &pm,
            install,
            bundle_digest,
            |bundle, files| {
                let _custody = self
                    .platform_custody_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let _release = self
                    .app_screen
                    .app_release_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if self.app_release_current(authority, bundle, files).is_err() {
                    return Ok(None);
                }
                if uncertain {
                    let effect = self.store.app_effect_uncertain(id, &outcome)?;
                    self.wake();
                    return Ok(Some(effect));
                }
                self.store.effect_outcome(
                    id,
                    ok,
                    &outcome,
                    if ok {
                        "app artifact released"
                    } else {
                        "app artifact release failed"
                    },
                )?;
                self.wake();
                Ok(Some(self.store.app_effect_show(id)?))
            },
        );
        let reason = match recorded {
            Ok(Some(effect)) => return Ok(effect),
            // The re-check refused: the call already happened, so leave an
            // honest reconcile record, never a release or a silent drop.
            Ok(None) => "App authority changed while the provider call ran; the release outcome was not recorded as released and no automatic retry was made.".to_string(),
            Err(error) => lock2_failure_reason(&error, &[secret, bytes.as_slice()]),
        };
        let outcome = json!({"kind":"uncertain","error":reason,"verified":crate::contract_fixture::Verified::Unknown});
        let effect = self
            .store
            .app_effect_uncertain(id, &outcome)
            .map_err(|error| {
                Error::unknown(format!(
                    "{} (the failure could not be recorded: {})",
                    outcome["error"].as_str().unwrap_or_default(),
                    lock2_cause(&error, &[secret, bytes.as_slice()])
                ))
            })?;
        self.wake();
        Ok(effect)
    }
}

/// CAD-1778: the positive marker a lock-2 closure puts on a refused
/// authority re-check. Nothing else is called an authority change: a
/// `Rejected` error may equally be the tracker's interrupted-write fence.
pub(in super::super) const LOCK2_AUTHORITY_CHANGED: &str = "app_lock2_authority_changed";

/// CAD-1778: mark a refused re-check as an authority change; any error that
/// is not a plain refusal (a busy PM, a read failure) keeps its own class.
pub(in super::super) fn lock2_authority(error: Error) -> Error {
    match error {
        Error::Rejected(message) => Error::invalid(LOCK2_AUTHORITY_CHANGED, message),
        other => other,
    }
}

/// CAD-1778: the screened, capped text of a lock-2 error.
/// Every form of the credential the caller holds is screened (for SMTP: the
/// decoded secret AND the serialized custody document).
pub(in super::super) fn lock2_cause(error: &Error, secrets: &[&[u8]]) -> String {
    let cause = error.to_string();
    if secrets
        .iter()
        .all(|secret| crate::platform::refuse_leak("app lock-2 failure", &cause, secret).is_ok())
    {
        cause.chars().take(200).collect()
    } else {
        "details withheld".into()
    }
}

/// CAD-1778: the reason recorded when lock 2 could not retain a provider
/// outcome. Only an install that changed during admission, or a re-check
/// refusal marked by `lock2_authority`, says "App authority changed". Every
/// other error (PM busy, the interrupted-write fence, which is also
/// `Rejected`, a leak, an occupied receipt slot, a storage error) names its
/// own cause. The outcome is uncertain either way and the claim blocks a
/// resend.
pub(in super::super) fn lock2_failure_reason(error: &Error, secrets: &[&[u8]]) -> String {
    const TAIL: &str = "the result was not retained and no automatic retry was made.";
    let authority = matches!(error, Error::Structured(s)
        if s.code == crate::issue::app_catalog::ADMISSION_CHANGED
            || s.code == LOCK2_AUTHORITY_CHANGED);
    if authority {
        return format!("App authority changed while the provider call ran; {TAIL}");
    }
    let cause = lock2_cause(error, secrets);
    format!("The provider call finished but its outcome could not be re-checked under current authority ({cause}); {TAIL}")
}
