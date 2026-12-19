use super::*;

impl Shared {
    /// Re-pin immutable image material before taking runtime snapshot locks.
    /// The consumer must prove the producing authority under its own guards.
    pub(in crate::daemon) fn library_reference_pin(
        &self,
        inputs: &Value,
    ) -> Result<crate::store::app_media::MediaOriginalProof> {
        let asset_id = inputs["library_asset_id"]
            .as_str()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| Error::rejected("library image id is not pinned"))?;
        let revision = inputs["library_revision"]
            .as_str()
            .and_then(|raw| raw.parse::<i64>().ok())
            .filter(|revision| *revision >= 1)
            .ok_or_else(|| Error::rejected("library image revision is not pinned"))?;
        let sha256 = inputs["library_sha256"]
            .as_str()
            .filter(|value| {
                value.len() == 71
                    && value.starts_with("sha256:")
                    && value[7..]
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            })
            .ok_or_else(|| Error::rejected("library image digest is not pinned"))?;
        if inputs["instructions"]
            .as_str()
            .is_none_or(|value| value.trim().is_empty())
        {
            return Err(Error::rejected("reference instructions are blank"));
        }
        let original = self.store.app_media_pin(asset_id, revision, sha256)?;
        let hex = &sha256[7..];
        let reference_ok = original
            .reference
            .split_once('.')
            .is_some_and(|(job, digest)| {
                digest == hex && job.starts_with("med_") && !original.reference().contains("://")
            });
        if original.sha256() != sha256 || !reference_ok {
            return Err(Error::rejected(
                "producer reference is not the retained original artifact",
            ));
        }
        Ok(original)
    }

    /// Producer plus original pin, for a caller already inside the paired
    /// runtime snapshot with custody then release held. No remote I/O.
    pub(in crate::daemon) fn library_reference_under(
        &self,
        inputs: &Value,
        expected: &crate::store::app_media::MediaOriginalProof,
        producer_bundle: &Value,
        producer_files: &BTreeMap<String, String>,
    ) -> Result<Value> {
        self.app_binding_receipt_library_source(
            expected.install_id(),
            expected.context_id(),
            expected.slot(),
            expected.proof(),
            producer_bundle,
            producer_files,
        )?;
        if self.store.app_capability_status(
            expected.install_id(),
            required_str(producer_bundle, "digest")?,
        )?["state"]
            != "approved"
        {
            return Err(Error::rejected(
                "reference producing installation is not approved",
            ));
        }
        let pinned = self.library_reference_pin(inputs)?;
        if pinned.sha256() != expected.sha256()
            || pinned.reference() != expected.reference()
            || pinned.install_id() != expected.install_id()
            || pinned.slot() != expected.slot()
        {
            return Err(Error::rejected(
                "producer reference changed before the reference edit",
            ));
        }
        Ok(json!({
            "asset_id": inputs["library_asset_id"],
            "sha256": pinned.sha256(),
            "ref": pinned.reference(),
        }))
    }

    /// CAD-1171: run a host-execution run's capability slots in-process.
    /// Mirrors the worker path (`app_run_capability_call`) minus the
    /// message/turn proof: the approved, dispatched step is the proof,
    /// each slot is re-quoted (the fresh quote is the ceiling), and the
    /// provider response is retained through the same claim/record store
    /// calls.
    pub(super) fn execute_host_run(&self, run: &Value) -> Result<()> {
        use crate::contract_fixture::{classify_call, Effect};
        let install = required_str(run, "install_id")?;
        let run_id = required_str(run, "id")?;
        let step_id = required_str(&run["snapshot"]["workflow"]["steps"][0], "id")?.to_string();
        let slots: Vec<String> = run["snapshot"]["workflow"]["capability_slots"]
            .as_array()
            .map(|rows| {
                rows.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let quotes = self
            .prepare_app_run_quotes(run)?
            .into_iter()
            .map(|(slot, request)| Ok((slot, request?.fetch()?)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let account_slots: Vec<_> = slots
            .iter()
            .filter(|slot| {
                run["snapshot"]["capabilities"][*slot]["config"]["provider"]
                    == crate::platform::account_media::PLATFORM
            })
            .collect();
        let reference_original = if account_slots.len() != slots.len()
            && library_reference_inputs_value(&run["snapshot"]["inputs"])
        {
            Some(self.library_reference_pin(&run["snapshot"]["inputs"])?)
        } else {
            None
        };
        let pm = self.pm_at(&self.pm_dir()?)?;
        // CAD-1258: per legacy slot, lock 1 verifies and claims, the provider
        // call runs with NO PM lock, and lock 2 re-verifies the same authority
        // before the result is retained.
        type Files = std::collections::BTreeMap<String, String>;
        type Held<'a> = Option<(&'a Value, &'a Files)>;
        let snap = |f: &mut dyn FnMut(&Value, &Files, Held<'_>) -> Result<()>| -> Result<()> {
            if let Some(original) = &reference_original {
                workspace::with_runtime_snapshot_pair(
                    &pm,
                    install,
                    original.install_id(),
                    |(bundle, files), producer| f(bundle, files, Some(producer)),
                )
            } else {
                workspace::with_runtime_snapshot(&pm, install, |bundle, files| {
                    f(bundle, files, None)
                })
            }
        };
        // Called with the custody and release guards held.
        let current =
            |bundle: &Value, files: &Files, producer: Option<(&Value, &Files)>| -> Result<()> {
                if let Some(original) = &reference_original {
                    let (producer_bundle, producer_files) = producer.ok_or_else(|| {
                        Error::rejected("reference producer snapshot is unavailable")
                    })?;
                    self.app_binding_receipt_library_source(
                        original.install_id(),
                        original.context_id(),
                        original.slot(),
                        original.proof(),
                        producer_bundle,
                        producer_files,
                    )?;
                    if self.store.app_capability_status(
                        original.install_id(),
                        required_str(producer_bundle, "digest")?,
                    )?["state"]
                        != "approved"
                    {
                        return Err(Error::rejected(
                            "reference producing installation is not approved",
                        ));
                    }
                }
                self.app_run_binding_current(run, bundle, files)
            };
        let execute_legacy_slot = |slot: &str| -> Result<()> {
            let input = json!({});
            let input_digest = app_runs::material_digest(&input);
            let request = format!("host-{run_id}-{slot}");
            let call_id = format!(
                "app-call-{}",
                uuid::Uuid::new_v5(
                    &uuid::Uuid::NAMESPACE_OID,
                    format!("{run_id}:{slot}").as_bytes(),
                )
                .simple()
            );
            let mut prepared = None;
            snap(&mut |bundle, files, producer| {
                let _custody = self.custody_operation()?;
                let _release = self
                    .app_screen
                    .app_release_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                current(bundle, files, producer)?;
                let proof = self
                    .app_binding_live(install, run["context_id"].as_str(), slot, bundle, files)?
                    .ok_or_else(|| Error::rejected("run capability binding is absent"))?;
                let quote = quotes
                    .get(slot)
                    .ok_or_else(|| Error::rejected("run capability quote is absent"))?;
                // CAD-1141: price drift is accepted; the fresh quote is
                // the call's `max_charge_minor` ceiling (authority below).
                self.recheck_app_capability_quote(&proof, quote)?;
                let config = &proof.config;
                let provider = required_str(config, "provider")?;
                let tool = required_str(&config["mapping"], "tool")?;
                let effect = required_str(&config["mapping"], "effect")?;
                let adapter = self
                    .platforms
                    .get(provider)
                    .ok_or_else(|| Error::rejected("bound capability adapter unavailable"))?;
                if !matches!(effect, "read" | "draft")
                    || classify_call(
                        adapter.table(),
                        adapter.reported_manifest_version().as_deref(),
                        tool,
                    ) != if effect == "read" {
                        Effect::Read
                    } else {
                        Effect::Draft
                    }
                {
                    return Err(Error::rejected(
                        "bound app capability is not a current read/draft action",
                    ));
                }
                let mut authority = json!({
                    "schema":1,"run_id":run_id,"run_snapshot_digest":run["snapshot_digest"],
                    "install_id":install,"context_id":run["context_id"],
                    "step_id":step_id,"slot":slot,"binding":proof,
                    "inputs":run["snapshot"]["inputs"],"source":run["snapshot"]["source"],
                    "quote":quote,
                    "call_id":call_id,
                });
                if effect == "draft"
                    && config["mapping"]["capability"] == "media.generate"
                    && library_reference_inputs_value(&run["snapshot"]["inputs"])
                {
                    let asset_id = run["snapshot"]["inputs"]["library_asset_id"]
                        .as_str()
                        .unwrap_or("");
                    let revision = run["snapshot"]["inputs"]["library_revision"]
                        .as_str()
                        .and_then(|raw| raw.parse::<i64>().ok())
                        .filter(|n| *n >= 1)
                        .ok_or_else(|| Error::rejected("library image revision is not pinned"))?;
                    let sha256 = run["snapshot"]["inputs"]["library_sha256"]
                        .as_str()
                        .ok_or_else(|| Error::rejected("library image digest is not pinned"))?;
                    // The paired snapshot and these held custody/release guards
                    // prove the producer as well as the consuming run.
                    let original = self.store.app_media_pin(asset_id, revision, sha256)?;
                    if original.sha256() != sha256
                        || reference_original
                            .as_ref()
                            .is_none_or(|expected| original.reference() != expected.reference())
                    {
                        return Err(Error::rejected(
                            "producer reference changed before the reference edit",
                        ));
                    }
                    authority["reference_edit"] = json!({
                        "asset_id": asset_id,
                        "sha256": sha256,
                        "ref": original.reference(),
                    });
                    authority["frozen_prompt"] = run["snapshot"]["inputs"]["instructions"].clone();
                }
                if self
                    .store
                    .app_capability_result_for_slot(run_id, slot)?
                    .is_some()
                {
                    return Ok(());
                }
                let credential = self.app_capability_credential(config)?;
                let newly_claimed = self.store.app_capability_claim(
                    crate::store::app_capabilities::AppCapabilityClaim {
                        run: run_id,
                        step: &step_id,
                        message: "",
                        turn: "",
                        slot,
                        request: &request,
                        binding_digest: &proof.digest,
                        input_digest: &input_digest,
                        call_id: &call_id,
                    },
                )?;
                if !newly_claimed {
                    let reason = "A prior provider call has no retained receipt; its outcome is uncertain and no automatic retry was made.";
                    self.store
                        .app_run_host_step_failed(run_id, &step_id, "uncertain", reason)?;
                    return Err(Error::unknown(reason));
                }
                // CAD-1374: re-prove the sealed approver after the claim shows
                // a NEW call and before any provider bytes leave. A revoked or
                // demoted approver refuses this step; the claim stays for an
                // honest, non-retried outcome.
                if let Some(sealed) = run["approval"]["human"]
                    .as_object()
                    .map(|_| &run["approval"]["human"])
                {
                    self.fresh_run_human(sealed)?;
                }
                prepared = Some((std::sync::Arc::clone(adapter), credential, authority, proof));
                Ok(())
            })?;
            let Some((adapter, credential, authority, proof)) = prepared else {
                return Ok(());
            };
            crate::issue::lockseam::outside_lock("app-host-provider-call");
            let output = match adapter.execute_app_capability_outcome(
                &credential,
                &authority,
                &input,
                &call_id,
            ) {
                Ok(output) => output,
                Err(error) => {
                    let message = if crate::platform::refuse_leak(
                        "app capability failure",
                        error.reason(),
                        &credential,
                    )
                    .is_ok()
                    {
                        error.reason().chars().take(250).collect::<String>()
                    } else {
                        "Provider failure details were withheld because they matched credential custody.".into()
                    };
                    self.store.app_run_host_step_failed(
                        run_id,
                        &step_id,
                        error.kind(),
                        &message,
                    )?;
                    return Err(super::app_capabilities_rpc::run_capability_error(
                        &error, message,
                    ));
                }
            };
            // CAD-1258 interleaving point: a revoke or upgrade may land here.
            crate::issue::lockseam::outside_lock("app-host-before-record");
            let failed = std::cell::Cell::new(false);
            let uncertain = |reason: &str| -> Error {
                failed.set(true);
                // The normal record reads the run's snapshot; if that read
                // is what failed, fall back to raw columns. If both
                // writes fail, say so rather than claim a record.
                let recorded = self
                    .store
                    .app_run_host_step_failed(run_id, &step_id, "uncertain", reason)
                    .map(|_| ())
                    .or_else(|_| {
                        self.store.app_run_host_step_failed_unreadable(
                            run_id,
                            &step_id,
                            "uncertain",
                            reason,
                        )
                    });
                match recorded {
                    Ok(()) => Error::unknown(reason),
                    Err(error) => Error::unknown(format!(
                        "{reason} (the failure could not be recorded: {})",
                        super::app_effects_rpc::lock2_cause(&error, &[credential.as_slice()])
                    )),
                }
            };
            let recorded = snap(&mut |bundle, files, producer| {
                let _custody = self.custody_operation()?;
                let _release = self
                    .app_screen
                    .app_release_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let live = self.store.app_run_show(run_id)?;
                let unchanged = current(bundle, files, producer).is_ok()
                    && self
                        .app_binding_live(install, run["context_id"].as_str(), slot, bundle, files)
                        .ok()
                        .flatten()
                        .is_some_and(|now| now.digest == proof.digest)
                    && live["snapshot_digest"] == run["snapshot_digest"]
                    && live["approval"]["human"] == run["approval"]["human"]
                    && self
                        .store
                        .app_capability_status(install, required_str(bundle, "digest")?)
                        .is_ok_and(|status| {
                            status["state"] == "approved" && status["epoch"] == live["epoch"]
                        });
                if !unchanged {
                    return Err(uncertain(
                        "App authority changed while the provider call ran; the result was not retained and no automatic retry was made.",
                    ));
                }
                if crate::platform::refuse_leak(
                    "app capability result",
                    &output.result.to_string(),
                    &credential,
                )
                .is_err()
                    || output.asset.as_ref().is_some_and(|asset| {
                        crate::platform::refuse_leak(
                            "app capability asset",
                            &String::from_utf8_lossy(&asset.bytes),
                            &credential,
                        )
                        .is_err()
                    })
                {
                    return Err(uncertain(
                        "Provider output could not be safely retained; the outcome is uncertain and no automatic retry was made.",
                    ));
                }
                if let Err(error) = self.store.app_capability_record(
                    crate::store::app_capabilities::AppCapabilityRecord {
                        id: &call_id,
                        run: run_id,
                        step: &step_id,
                        message: "",
                        turn: "",
                        slot,
                        request: &request,
                        binding_digest: &proof.digest,
                        input_digest: &input_digest,
                        result: &output.result,
                        asset: output
                            .asset
                            .as_ref()
                            .map(|asset| (asset.media_type.as_str(), asset.bytes.as_slice())),
                    },
                ) {
                    let cause =
                        super::app_effects_rpc::lock2_cause(&error, &[credential.as_slice()]);
                    return Err(uncertain(&format!(
                        "Provider returned a result that could not be durably retained ({cause}); the outcome is uncertain and no automatic retry was made."
                    )));
                }
                Ok(())
            });
            // Any lock-2 error not already recorded (snapshot refused,
            // PM busy, `app_run_show` or digest read failed) still
            // leaves the step failed uncertain, naming its cause.
            if let Err(error) = recorded {
                if failed.get() {
                    return Err(error);
                }
                return Err(uncertain(&super::app_effects_rpc::lock2_failure_reason(
                    &error,
                    &[credential.as_slice()],
                )));
            }
            Ok(())
        };
        for slot in &slots {
            if !account_slots.contains(&slot) {
                execute_legacy_slot(slot)?;
                continue;
            }
            let quote = quotes
                .get(slot)
                .ok_or_else(|| Error::rejected("run capability quote is absent"))?;
            if let Err(error) = self.execute_account_run_capability(
                run,
                slot,
                quote,
                (&json!({}), &format!("host-{run_id}-{slot}")),
                None,
            ) {
                let kind = if error.kind() == "unknown" {
                    "uncertain"
                } else {
                    "refused"
                };
                // Revocation may already have ended the run. Preserve the
                // actual call outcome even if marking the step now refuses.
                let _ =
                    self.store
                        .app_run_host_step_failed(run_id, &step_id, kind, &error.to_string());
                return Err(error);
            }
        }
        if account_slots.is_empty() {
            return snap(&mut |bundle, files, producer| {
                let _custody = self.custody_operation()?;
                let _release = self
                    .app_screen
                    .app_release_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                current(bundle, files, producer)?;
                self.store.app_run_host_step_succeeded(run_id, &step_id)?;
                Ok(())
            });
        }
        if run["approval"]["human"].is_object() {
            self.fresh_run_human(&run["approval"]["human"])?;
        }
        workspace::with_runtime_snapshot(&pm, install, |bundle, files| {
            let _custody = self.custody_operation()?;
            let _release = self
                .app_screen
                .app_release_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.app_run_binding_current(run, bundle, files)?;
            let current = self.store.app_run_show(run_id)?;
            let status = self
                .store
                .app_capability_status(install, required_str(bundle, "digest")?)?;
            if current["snapshot"] != run["snapshot"]
                || current["snapshot_digest"] != run["snapshot_digest"]
                || current["approval"]["human"] != run["approval"]["human"]
                || status["state"] != "approved"
                || status["epoch"] != current["epoch"]
            {
                return Err(Error::rejected(
                    "account host authority changed before step completion",
                ));
            }
            for slot in &account_slots {
                let proof = serde_json::from_value(run["snapshot"]["capabilities"][*slot].clone())
                    .map_err(|_| Error::rejected("account host binding is absent"))?;
                self.recheck_app_capability_quote(&proof, &quotes[*slot])?;
            }
            self.store.app_run_host_step_succeeded(run_id, &step_id)?;
            Ok(())
        })
    }
    pub(in crate::daemon) fn advance_app_runs(&self) {
        if self.draining() {
            return;
        }
        if let Ok(runs) = self.store.app_run_pending() {
            for (id, _, _) in runs {
                // CAD-1142: only a rejection — proved authority/assignment
                // loss — invalidates, and the rejection text becomes the
                // steps' persisted reason. A transient probe failure never
                // reaches here as `rejected` (see `app_run_binding_current`).
                if let Err(e) = self.dispatch_app_run(&id) {
                    if e.kind() == "rejected" {
                        let _ = self.store.app_run_invalidate(&id, &e.to_string());
                    }
                }
            }
            #[cfg(feature = "test-seam")]
            super::test_events::completed(
                &self.state_dir,
                super::test_events::Event::AppRunsAdvanced,
            );
        }
    }
    pub(super) fn app_artifact_current(
        &self,
        id: &str,
        turn: Option<(&str, &str)>,
    ) -> Result<Value> {
        let install = self.store.app_artifact_installation(id)?;
        let run_id = self.store.app_artifact_run_id(id)?;
        self.probe_app_run_prices(&self.store.app_run_show(&run_id)?)?;
        let pm = self.pm_at(&self.pm_dir()?)?;
        workspace::with_runtime_snapshot(&pm, &install, |row, files| {
            let _custody = self.custody_operation()?;
            let _release = self
                .app_screen
                .app_release_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.app_run_binding_current(&self.store.app_run_show(&run_id)?, row, files)?;
            self.store
                .app_artifact_with_digest(id, turn, row["digest"].as_str().unwrap())
        })
    }
}
