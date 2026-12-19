//! Explicit operator release of one actual accepted app artifact.
use super::social_effect_id::social_effect_install;
use super::*;
use crate::issue::app_catalog::workspace;
use crate::platform::agenticos_external::publish::bare_digest;
use crate::store::app_bindings::BindingProof;

#[path = "app_effects_rpc/artifact.rs"]
mod artifact;
#[path = "app_effects_rpc/dispatch.rs"]
mod dispatch;

use self::artifact::frozen_image_digest;
pub(super) use self::artifact::{lock2_authority, lock2_cause, lock2_failure_reason};

/// How long Publish now waits for AgenticOS to settle a `processing` send.
/// Short on purpose: the board holds its global write lock for the whole
/// request, so a long wait would freeze every other board write. A longer
/// wait is a repeated confirm, which re-polls.
const MAX_SOCIAL_SCHEDULE_AHEAD_SECS: i64 = 366 * 24 * 3600;
const SETTLE_WINDOW: std::time::Duration = std::time::Duration::from_secs(10);
const SETTLE_STEP: std::time::Duration = std::time::Duration::from_secs(2);

/// Publish now returns while the provider may still be `processing`, and
/// nothing else polls a one-step effect. Poll the status door (reads only,
/// never a second send) until it is posted or refused; with no verdict
/// inside the window the effect stays `sending` with a plain reason.
fn settle_social_send(
    records: &crate::store::app_records::RecordStore,
    id: &str,
    sender: &dyn crate::platform::agenticos_external::publish::PublishSender,
    authority: &Value,
    clock: &dyn super::AppSettleClock,
    mut receipt: Value,
) -> Result<Value> {
    use crate::platform::agenticos_external::publish::PublishState;
    if receipt["effect"]["state"] != "sending" {
        return Ok(receipt);
    }
    let key = required_str(authority, "idempotency_key")?;
    let deadline = clock.now() + SETTLE_WINDOW;
    loop {
        match sender.status(key) {
            Ok(o) if o.state == PublishState::Posted => {
                return records.app_social_effect_finish(id, "posted", &o.evidence_json());
            }
            Ok(o)
                if matches!(
                    o.state,
                    PublishState::Refused | PublishState::ReconnectNeeded
                ) =>
            {
                return records.app_social_effect_finish(id, "refused", &o.evidence_json());
            }
            _ => {}
        }
        if clock.now() >= deadline {
            receipt["send_error"] =
                json!("not confirmed by AgenticOS yet; check the account before retrying");
            return Ok(receipt);
        }
        clock.wait(SETTLE_STEP);
    }
}

/// CAD-1291: the owner's standing publish grant for the approved
/// destination. Cadence never mints one and never takes a grant id from a
/// request or a binding: it asks the hosted door for the standing grants of
/// this destination and accepts a live one only for exactly this account.
/// The post itself is still gated by the operator's approval, the exact
/// effect digest and the draft, binding, destination and image checks.
fn owner_grant(
    sender: &dyn crate::platform::agenticos_external::publish::PublishSender,
    authority: &Value,
) -> std::result::Result<String, crate::platform::agenticos_external::publish::Refusal> {
    use crate::platform::agenticos_external::publish::{select_grant, GrantWant, Refusal};
    let text = |field: &str| {
        authority[field]
            .as_str()
            .ok_or_else(|| Refusal::new("bad_grant", "approved social effect is incomplete"))
    };
    let destination = text("destination_id")?;
    let found = sender.find_grant(destination)?;
    select_grant(
        &found,
        &GrantWant {
            connection_id: text("aos_connection_id")?,
            destination_id: destination,
            toolkit: text("toolkit")?,
        },
    )
}

/// CAD-1939: the bindings whose stored receipt publishes to this
/// destination (and toolkit, when named).
fn publishing_to(
    bindings: Vec<BindingProof>,
    toolkit: Option<&str>,
    destination_id: &str,
) -> Vec<BindingProof> {
    bindings
        .into_iter()
        .filter(|proof| {
            proof.config["publish"]["destination_id"].as_str() == Some(destination_id)
                && toolkit.is_none_or(|toolkit| {
                    proof.config["publish"]["toolkit"].as_str() == Some(toolkit)
                })
        })
        .collect()
}

fn social_effect_id(install: &str) -> String {
    format!(
        "sfx_{}_{}",
        install
            .as_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
        uuid::Uuid::new_v4().simple()
    )
}

impl Shared {
    /// CAD-1939: the live binding of one publish destination of this
    /// context's send slot. With no destination named, the slot must hold
    /// exactly one live binding (the single-destination case, unchanged).
    /// Only rows of this installation, this context's own scope, this slot
    /// and this bundle are candidates; the destination matches the stored
    /// receipt (`config.publish`), never a request field. The chosen row
    /// then passes the same live check as every other slot use.
    fn social_destination_binding(
        &self,
        install: &str,
        context: &str,
        slot: &str,
        destination: Option<(Option<&str>, &str)>,
        bundle: &Value,
        files: &std::collections::BTreeMap<String, String>,
    ) -> Result<Option<BindingProof>> {
        let all = self.store.app_bindings_for_slot_destinations(
            install,
            Some(context),
            slot,
            required_str(bundle, "digest")?,
        )?;
        if all.is_empty() {
            return Ok(None);
        }
        let mut matching: Vec<BindingProof> = match destination {
            None if all.len() == 1 => all,
            None => {
                return Err(Error::rejected(
                    "this context publishes to several destinations; name the destination_id",
                ))
            }
            Some((toolkit, id)) => publishing_to(all, toolkit, id),
        };
        match matching.len() {
            0 => Err(Error::rejected(
                "no live publication binding of this context publishes to that destination",
            )),
            1 => self
                .app_binding_live_proof(
                    install,
                    Some(context),
                    slot,
                    matching.remove(0),
                    bundle,
                    files,
                )
                .map(Some),
            _ => Err(Error::rejected(
                "several publication bindings of this context publish to that destination",
            )),
        }
    }

    /// CAD-1939: re-check a frozen social effect against ITS OWN destination
    /// binding: the live binding of the effect's context, slot, toolkit and
    /// destination must still be send authority at the frozen digest,
    /// revision and binding id.
    /// Another destination's binding never stands in for it, and a change
    /// to another destination's binding never touches it.
    fn social_effect_binding_current(
        &self,
        install: &str,
        authority: &Value,
        bundle: &Value,
        files: &std::collections::BTreeMap<String, String>,
        changed: &'static str,
    ) -> Result<()> {
        let context = required_str(authority, "context_id")?;
        let slot = required_str(&authority["binding"], "slot")?;
        // An effect staged before CAD-1939 froze no binding id: it keeps
        // today's check against the slot's one plain-scope binding.
        if authority["binding"].get("id").is_none() {
            let current = self
                .app_binding_live(install, Some(context), slot, bundle, files)?
                .ok_or_else(|| Error::rejected("social publish binding is unavailable"))?;
            if current.config["mapping"]["effect"] != "send"
                || current.digest != authority["binding"]["digest"]
                || current.revision != authority["binding"]["revision"]
            {
                return Err(Error::rejected(changed));
            }
            return Ok(());
        }
        let destination = (
            Some(required_str(authority, "toolkit")?),
            required_str(authority, "destination_id")?,
        );
        let all = self.store.app_bindings_for_slot_destinations(
            install,
            Some(context),
            slot,
            required_str(bundle, "digest")?,
        )?;
        if all.is_empty() {
            return Err(Error::rejected("social publish binding is unavailable"));
        }
        // No row publishing to the frozen destination means its binding
        // moved or was retired; two would be ambiguous. Both refuse.
        let mut matching = publishing_to(all, destination.0, destination.1);
        if matching.len() != 1 {
            return Err(Error::rejected(changed));
        }
        let current = self.app_binding_live_proof(
            install,
            Some(context),
            slot,
            matching.remove(0),
            bundle,
            files,
        )?;
        if current.config["mapping"]["effect"] != "send"
            || current.digest != authority["binding"]["digest"]
            || current.revision != authority["binding"]["revision"]
            || authority["binding"]["id"] != current.id.as_str()
        {
            return Err(Error::rejected(changed));
        }
        Ok(())
    }

    /// Screen-driven publish/schedule/reschedule/cancel (CAD-1876). The screen
    /// names only an effect; the live session, mount and context are proven as
    /// for staging, the effect must belong to that install and context, and the
    /// frozen digest and current due epoch come from the stored effect, never
    /// the request. The existing handlers then run their own checks unchanged.
    fn screen_social_effect(
        self: &Arc<Self>,
        method: &str,
        params: &Value,
        pid: u32,
    ) -> Result<Value> {
        let (ctx, context) = self.social_draft_action(params, pid, true)?;
        let id = required_str(params, "effect_id")?;
        if social_effect_install(id).as_deref() != Some(ctx.install_id.as_str()) {
            return Err(Error::rejected(
                "social draft effect is outside this installation",
            ));
        }
        let records =
            crate::store::app_records::RecordStore::open(&self.state_dir, &ctx.install_id)?;
        let shown = records.app_social_effect_show(id)?;
        let effect = &shown["effect"];
        if effect["install_id"].as_str() != Some(ctx.install_id.as_str())
            || effect["context_id"].as_str() != Some(context.as_str())
        {
            return Err(Error::rejected(
                "social draft effect is outside this screen context",
            ));
        }
        let digest = effect["digest"]
            .as_str()
            .ok_or_else(|| Error::rejected("social draft effect has no frozen digest"))?;
        let requested_due = || {
            params
                .get("due_epoch")
                .and_then(Value::as_i64)
                .ok_or_else(|| Error::rejected("due_epoch must be an integer"))
        };
        let current_due = || {
            effect["due_epoch"]
                .as_i64()
                .ok_or_else(|| Error::rejected("social draft effect is not scheduled"))
        };
        match method {
            "app_social_effect_confirm" => self.confirm_social_publish(id, digest),
            "app_social_effect_schedule" => {
                self.schedule_social_draft(id, digest, requested_due()?)
            }
            "app_social_effect_reschedule" => {
                self.reschedule_social_draft(id, digest, current_due()?, requested_due()?)
            }
            _ => self.cancel_social_draft(id, digest, current_due()?),
        }
    }

    fn stage_social_draft_effect(self: &Arc<Self>, params: &Value, pid: u32) -> Result<Value> {
        let expected = [
            "action_token",
            "tool_alias",
            "key",
            "origin",
            "proof",
            "request_id",
            "token",
        ];
        // CAD-1939: `destination_id` is the one optional field.
        let destination = match params.get("destination_id") {
            None => None,
            Some(Value::String(id)) if !id.is_empty() => Some(id.as_str()),
            Some(_) => {
                return Err(Error::rejected(
                    "social draft effect destination_id must be a non-empty string",
                ))
            }
        };
        if !params.as_object().is_some_and(|o| {
            o.len() == expected.len() + usize::from(destination.is_some())
                && o.keys()
                    .all(|k| expected.contains(&k.as_str()) || k == "destination_id")
        }) {
            return Err(Error::rejected(
                "social draft effect request fields are invalid",
            ));
        }
        let proof = params
            .get("proof")
            .and_then(Value::as_object)
            .ok_or_else(|| Error::rejected("social draft effect needs typed draft proof"))?;
        if proof.len() != 3 || proof.get("kind").and_then(Value::as_str) != Some("social_draft") {
            return Err(Error::rejected("social draft proof fields are invalid"));
        }
        let draft_id = proof
            .get("draft_id")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::rejected("social draft proof needs a draft ID"))?;
        let revision = proof
            .get("revision")
            .and_then(Value::as_i64)
            .filter(|r| *r > 0)
            .ok_or_else(|| Error::rejected("social draft proof needs a positive revision"))?;
        let request = required_str(params, "request_id")?;
        crate::proto::identifier(request, "social draft effect request ID")?;
        let (ctx, context) = self.social_draft_action(params, pid, true)?;
        let pm = self.pm_at(&self.pm_dir()?)?;
        workspace::with_completed_bundle_snapshot(
            &pm,
            &ctx.install_id,
            &ctx.digest,
            |bundle, files| {
                let _release = self
                    .app_screen
                    .app_release_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let records =
                    crate::store::app_records::RecordStore::open(&self.state_dir, &ctx.install_id)?;
                let latest = records.app_social_draft_show(&context, draft_id)?;
                if latest["revision"].as_i64() != Some(revision) {
                    return Err(Error::rejected(
                        "social draft changed; review the latest revision",
                    ));
                }
                let frozen_draft =
                    records.app_social_draft_revision(&context, draft_id, revision)?;
                let manifest = crate::issue::app::parse_manifest(
                    files
                        .get("app.md")
                        .ok_or_else(|| Error::rejected("installation manifest unavailable"))?,
                )?;
                let mut send_slots = manifest
                    .capabilities
                    .iter()
                    .filter(|(_, need)| need.effect == "send");
                let (slot, need) = send_slots
                    .next()
                    .ok_or_else(|| Error::rejected("installation declares no send capability"))?;
                if send_slots.next().is_some() {
                    return Err(Error::rejected(
                        "social publish requires exactly one declared send slot",
                    ));
                }
                need.validate()?;
                let binding = self
                    .social_destination_binding(
                        &ctx.install_id,
                        &context,
                        slot,
                        destination.map(|id| (None, id)),
                        bundle,
                        files,
                    )?
                    .ok_or_else(|| Error::rejected("social publish binding is absent"))?;
                if binding.config["mapping"]["effect"] != "send" {
                    return Err(Error::rejected(
                        "social publish binding is not send authority",
                    ));
                }
                let target = super::social_publish_start::PublishTarget::from_binding_config(
                    &binding.config,
                )?;
                let resolver = self.social.social_media_resolver.clone().ok_or_else(|| {
                    Error::rejected("capability_unavailable: no media resolver configured")
                })?;
                let resolved = resolver
                    .resolve(&target.toolkit, &target.destination_id)
                    .into_result()
                    .map_err(|e| Error::rejected(e.to_string()))?;
                let asset_id = frozen_draft["asset_id"].as_str();
                if target.toolkit == "instagram" && asset_id.is_none() {
                    return Err(Error::rejected(
                        "Instagram publish needs a retained JPEG or PNG image",
                    ));
                }
                let (asset_digest, mime, size) = if let Some(asset) = asset_id {
                    let (header, digest, bytes) =
                        self.store.app_tool_asset_bytes(&ctx.install_id, asset)?;
                    if bytes.len() > 2 * 1024 * 1024 {
                        return Err(Error::rejected(
                            "publish image exceeds the 2 MiB retained-media limit",
                        ));
                    }
                    let mime = crate::platform::agenticos_external::image::uploaded_image_mime(
                        &bytes, &header,
                    )
                    .map_err(|(_, message)| Error::rejected(message))?;
                    if !matches!(mime, "image/jpeg" | "image/png") {
                        return Err(Error::rejected("publish image must be JPEG or PNG"));
                    }
                    if crate::store::app_runs::artifact_digest(&bytes) != digest {
                        return Err(Error::rejected("retained publish image digest changed"));
                    }
                    (
                        Some(bare_digest(&digest).to_owned()),
                        Some(mime.to_string()),
                        Some(bytes.len()),
                    )
                } else {
                    (None, None, None)
                };
                let id = social_effect_id(&ctx.install_id);
                let approval = format!("social-approval-{}", uuid::Uuid::new_v4().simple());
                let key = format!("social_{}", uuid::Uuid::new_v4().simple());
                let frozen = json!({"source":{"kind":"social_draft","draft_id":draft_id,"revision":revision},"install_id":ctx.install_id,"context_id":context,"bundle_digest":ctx.digest,"draft_id":draft_id,"revision":revision,"caption":frozen_draft["caption"],"caption_digest":crate::platform::agenticos_external::publish::caption_digest_of(frozen_draft["caption"].as_str().unwrap_or("")),"asset_id":asset_id,"image_digest":asset_digest,"mime":mime,"size_bytes":size,"toolkit":target.toolkit,"destination_id":target.destination_id,"destination_label":target.destination_label,"timezone":target.timezone,"aos_connection_id":resolved.aos_connection_id,"binding":{"id":binding.id,"slot":slot,"revision":binding.revision,"digest":binding.digest,"config":binding.config},"effect_id":id,"idempotency_key":key,"approval_id":approval});
                records.app_social_effect_stage(
                    &context,
                    &crate::store::app_social_drafts::EffectStage {
                        draft: draft_id,
                        revision,
                        request,
                        effect_id: &id,
                        frozen: &frozen,
                        approval: &approval,
                    },
                )
            },
        )
    }

    fn schedule_social_draft(&self, id: &str, digest: &str, due_epoch: i64) -> Result<Value> {
        let now = crate::issue::time::now_epoch();
        if due_epoch <= now || due_epoch > now + MAX_SOCIAL_SCHEDULE_AHEAD_SECS {
            return Err(Error::rejected(
                "due_epoch must be in the future and within 366 days",
            ));
        }
        let install = social_effect_install(id)
            .ok_or_else(|| Error::rejected("not a social draft effect"))?;
        let records = crate::store::app_records::RecordStore::open(&self.state_dir, &install)?;
        let shown = records.app_social_effect_show(id)?;
        if shown["effect"]["digest"] != digest
            || !matches!(
                shown["effect"]["state"].as_str(),
                Some("waiting" | "approved")
            )
        {
            return Err(Error::rejected(
                "schedule requires the exact waiting or approved social draft effect",
            ));
        }
        let authority = shown["effect"]["authority"].clone();
        let pm = self.pm_at(&self.pm_dir()?)?;
        workspace::with_completed_bundle_snapshot(
            &pm,
            &install,
            required_str(&authority, "bundle_digest")?,
            |bundle, files| {
                let context = required_str(&authority, "context_id")?;
                self.social_effect_binding_current(
                    &install,
                    &authority,
                    bundle,
                    files,
                    "social publish binding changed since staging",
                )?;
                let draft = records
                    .app_social_draft_show(context, required_str(&authority, "draft_id")?)?;
                if draft["revision"].as_i64() != authority["revision"].as_i64()
                    || draft["caption"] != authority["caption"]
                    || crate::platform::agenticos_external::publish::caption_digest_of(
                        authority["caption"].as_str().unwrap_or(""),
                    ) != authority["caption_digest"].as_str().unwrap_or("")
                {
                    return Err(Error::rejected("social draft changed since staging"));
                }
                if let Some(asset) = authority["asset_id"].as_str() {
                    let (header, digest, bytes) =
                        self.store.app_tool_asset_bytes(&install, asset)?;
                    let mime = crate::platform::agenticos_external::image::uploaded_image_mime(
                        &bytes, &header,
                    )
                    .map_err(|(_, message)| Error::rejected(message))?;
                    if bytes.len() > 2 * 1024 * 1024
                        || Some(bare_digest(&digest)) != frozen_image_digest(&authority)
                        || Some(bytes.len() as u64) != authority["size_bytes"].as_u64()
                        || Some(mime) != authority["mime"].as_str()
                    {
                        return Err(Error::rejected("social draft image changed since staging"));
                    }
                }
                Ok(())
            },
        )?;
        let resolver = self.social.social_media_resolver.clone().ok_or_else(|| {
            Error::rejected("capability_unavailable: no media resolver configured")
        })?;
        let resolved = resolver
            .resolve(
                required_str(&authority, "toolkit")?,
                required_str(&authority, "destination_id")?,
            )
            .into_result()
            .map_err(|e| Error::rejected(e.to_string()))?;
        if resolved.aos_connection_id != authority["aos_connection_id"] {
            return Err(Error::rejected("social destination changed since staging"));
        }
        let approval = format!("social-approval-{}", uuid::Uuid::new_v4().simple());
        records.app_social_effect_schedule(id, digest, due_epoch, &approval)
    }

    fn verify_social_effect_workspace(&self, id: &str, shown: &Value) -> Result<()> {
        let install = social_effect_install(id)
            .ok_or_else(|| Error::rejected("not a social draft effect"))?;
        if shown["effect"]["install_id"].as_str() != Some(&install)
            || shown["effect"]["context_id"].as_str().is_none()
        {
            return Err(Error::rejected(
                "social draft effect is outside its installation scope",
            ));
        }
        let pm = self.pm_at(&self.pm_dir()?)?;
        let inventory = workspace::list(&pm)?;
        let live = inventory.as_array().into_iter().flatten().any(|row| {
            row["install_id"].as_str() == Some(&install)
                && row["storage_kind"] == "workspace"
                && row["removed"].is_null()
                && row["project"].is_null()
        });
        if !live {
            return Err(Error::rejected(
                "social draft installation is no longer active",
            ));
        }
        Ok(())
    }

    fn reschedule_social_draft(
        &self,
        id: &str,
        digest: &str,
        expected_due_epoch: i64,
        due_epoch: i64,
    ) -> Result<Value> {
        let now = crate::issue::time::now_epoch();
        if due_epoch <= now || due_epoch > now + MAX_SOCIAL_SCHEDULE_AHEAD_SECS {
            return Err(Error::rejected(
                "due_epoch must be in the future and within 366 days",
            ));
        }
        let install = social_effect_install(id)
            .ok_or_else(|| Error::rejected("not a social draft effect"))?;
        let records = crate::store::app_records::RecordStore::open(&self.state_dir, &install)?;
        self.verify_social_effect_workspace(id, &records.app_social_effect_show(id)?)?;
        let approval = format!("social-approval-{}", uuid::Uuid::new_v4().simple());
        records.app_social_effect_reschedule(id, digest, expected_due_epoch, due_epoch, &approval)
    }

    fn cancel_social_draft(
        &self,
        id: &str,
        digest: &str,
        expected_due_epoch: i64,
    ) -> Result<Value> {
        let install = social_effect_install(id)
            .ok_or_else(|| Error::rejected("not a social draft effect"))?;
        let records = crate::store::app_records::RecordStore::open(&self.state_dir, &install)?;
        self.verify_social_effect_workspace(id, &records.app_social_effect_show(id)?)?;
        records.app_social_effect_cancel(id, digest, expected_due_epoch)
    }

    pub(super) fn drive_scheduled_social_drafts(
        self: &Arc<Self>,
        now_epoch: i64,
        cap: usize,
    ) -> Result<()> {
        let pm = self.pm_at(&self.pm_dir()?)?;
        let installs = workspace::list(&pm)?;
        let mut left = cap;
        for install_row in installs.as_array().into_iter().flatten() {
            if left == 0 {
                break;
            }
            if install_row["storage_kind"] != "workspace"
                || !install_row["removed"].is_null()
                || !install_row["project"].is_null()
            {
                continue;
            }
            let Some(install) = install_row["install_id"].as_str() else {
                continue;
            };
            let records =
                match crate::store::app_records::RecordStore::open(&self.state_dir, install) {
                    Ok(records) => records,
                    Err(_) => continue,
                };
            for effect in records.app_social_effect_due(now_epoch, left)? {
                left -= 1;
                let id = effect["effect_id"].as_str().unwrap_or("");
                let digest = effect["digest"].as_str().unwrap_or("");
                let due = effect["due_epoch"].as_i64().unwrap_or(i64::MAX);
                if self.publish_due_social_draft(id, digest, due).is_err() {
                    let _ = records.app_social_effect_hold_scheduled(
                        id,
                        digest,
                        due,
                        "scheduled publish revalidation failed",
                    );
                }
                if left == 0 {
                    break;
                }
            }
            if left == 0 {
                break;
            }
            for effect in records.app_social_effect_sending(left)? {
                left -= 1;
                let id = effect["effect_id"].as_str().unwrap_or("");
                let key = effect["authority"]["idempotency_key"]
                    .as_str()
                    .unwrap_or("");
                let Some(sender) = self.social.social_publish_sender.as_ref() else {
                    break;
                };
                match sender.status(key) {
                    Ok(outcome) if outcome.state == crate::platform::agenticos_external::publish::PublishState::Posted => {
                        let _ = records.app_social_effect_finish(id, "posted", &outcome.evidence_json());
                    }
                    Ok(outcome) if matches!(outcome.state, crate::platform::agenticos_external::publish::PublishState::Refused | crate::platform::agenticos_external::publish::PublishState::ReconnectNeeded) => {
                        let _ = records.app_social_effect_finish(id, "refused", &outcome.evidence_json());
                    }
                    _ => {}
                }
                if left == 0 {
                    break;
                }
            }
        }
        Ok(())
    }

    fn publish_social_draft_now(&self, id: &str, digest: &str) -> Result<Value> {
        self.publish_social_draft(id, digest, None)
    }

    fn publish_due_social_draft(&self, id: &str, digest: &str, due_epoch: i64) -> Result<Value> {
        self.publish_social_draft(id, digest, Some(due_epoch))
    }

    fn publish_social_draft(
        &self,
        id: &str,
        digest: &str,
        scheduled_due: Option<i64>,
    ) -> Result<Value> {
        use crate::platform::agenticos_external::publish::{Preflight, PublishState};
        let install = social_effect_install(id)
            .ok_or_else(|| Error::rejected("not a social draft effect"))?;
        let records = crate::store::app_records::RecordStore::open(&self.state_dir, &install)?;
        let shown = records.app_social_effect_show(id)?;
        let sending = shown["effect"]["state"] == "sending";
        let approval_id = shown["effect"]["approval_id"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        let scheduled = scheduled_due.is_some_and(|due| {
            shown["effect"]["state"] == "scheduled"
                && shown["effect"]["due_epoch"].as_i64() == Some(due)
                && due <= crate::issue::time::now_epoch()
                && crate::issue::time::now_epoch() - due
                    <= super::social_publish_rpc::SEND_NOW_MAX_LATENESS_SECS
        });
        if shown["effect"]["digest"] != digest
            || !(sending || shown["effect"]["state"] == "approved" || scheduled)
        {
            return Err(Error::rejected(
                "Publish now requires the exact approved social draft effect",
            ));
        }
        let authority = shown["effect"]["authority"].clone();
        let sender = self.social.social_publish_sender.clone().ok_or_else(|| {
            Error::rejected("capability_unavailable: publish sender is not registered")
        })?;
        if sending {
            // A repeated confirm re-checks the provider; it never sends again.
            return settle_social_send(
                &records,
                id,
                sender.as_ref(),
                &authority,
                self.social.app_social_settle_clock.as_ref(),
                shown,
            );
        }
        let pm = self.pm_at(&self.pm_dir()?)?;
        let id_owned = id.to_owned();
        let digest_owned = digest.to_owned();
        workspace::with_completed_bundle_snapshot(
            &pm,
            &install,
            required_str(&authority, "bundle_digest")?,
            |bundle, files| {
                let _release = self
                    .app_screen
                    .app_release_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let context = required_str(&authority, "context_id")?;
                self.social_effect_binding_current(
                    &install,
                    &authority,
                    bundle,
                    files,
                    "social publish binding changed since approval",
                )?;
                let current_draft = records
                    .app_social_draft_show(context, required_str(&authority, "draft_id")?)?;
                if current_draft["revision"].as_i64() != authority["revision"].as_i64()
                    || current_draft["caption"] != authority["caption"]
                    || crate::platform::agenticos_external::publish::caption_digest_of(
                        authority["caption"].as_str().unwrap_or(""),
                    ) != authority["caption_digest"].as_str().unwrap_or("")
                {
                    return Err(Error::rejected("social draft changed since approval"));
                }
                Ok(())
            },
        )?;
        let resolver = self.social.social_media_resolver.clone().ok_or_else(|| {
            Error::rejected("capability_unavailable: no media resolver configured")
        })?;
        let resolved = resolver
            .resolve(
                required_str(&authority, "toolkit")?,
                required_str(&authority, "destination_id")?,
            )
            .into_result()
            .map_err(|e| Error::rejected(e.to_string()))?;
        if resolved.aos_connection_id != authority["aos_connection_id"] {
            return Err(Error::rejected("social destination changed since approval"));
        }
        let grant_id = owner_grant(sender.as_ref(), &authority)
            .map_err(|refusal| Error::rejected(refusal.to_string()))?;
        let media_key = if let Some(asset) = authority["asset_id"].as_str() {
            let (header, asset_digest, bytes) = self.store.app_tool_asset_bytes(&install, asset)?;
            if bytes.len() > 2 * 1024 * 1024
                || Some(bare_digest(&asset_digest)) != frozen_image_digest(&authority)
                || Some(bytes.len() as u64) != authority["size_bytes"].as_u64()
            {
                return Err(Error::rejected("social draft image changed since approval"));
            }
            let mime =
                crate::platform::agenticos_external::image::uploaded_image_mime(&bytes, &header)
                    .map_err(|(_, message)| Error::rejected(message))?;
            if Some(mime) != authority["mime"].as_str() {
                return Err(Error::rejected(
                    "social draft image type changed since approval",
                ));
            }
            let importer = self.social.social_media_importer.clone().ok_or_else(|| {
                Error::rejected("capability_unavailable: no media importer configured")
            })?;
            let receipt = importer
                .import(&resolved.aos_connection_id, mime, &bytes)
                .map_err(|e| Error::rejected(e.to_string()))?;
            if receipt.digest != bare_digest(&asset_digest)
                || receipt.mime != mime
                || receipt.size_bytes != bytes.len()
                || receipt.connection_id != resolved.aos_connection_id
            {
                return Err(Error::rejected(
                    "media import receipt does not match approved image",
                ));
            }
            Some(receipt.media_key)
        } else {
            None
        };
        records.app_social_effect_media_key(&id_owned, media_key.as_deref())?;
        let key = required_str(&authority, "idempotency_key")?;
        let mut bound = authority.clone();
        bound["grant_id"] = json!(grant_id);
        bound["image_digest"] = json!(frozen_image_digest(&authority));
        let binding = super::social_publish_rpc::sender_binding(&bound, &json!(key))
            .ok_or_else(|| Error::rejected("approved social publish binding is invalid"))?;
        // Reopen the completed bundle immediately before the claim. No DB/PM/
        // release lock is held across resolver, import, or provider operations.
        let pm = self.pm_at(&self.pm_dir()?)?;
        let claim_guarded = || -> Result<Option<Value>> {
            workspace::with_completed_bundle_snapshot(
                &pm,
                &install,
                required_str(&authority, "bundle_digest")?,
                |bundle, files| {
                    let _release = self
                        .app_screen
                        .app_release_lock
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let context = required_str(&authority, "context_id")?;
                    self.social_effect_binding_current(
                        &install,
                        &authority,
                        bundle,
                        files,
                        "social publish binding changed since approval",
                    )?;
                    let draft_id = required_str(&authority, "draft_id")?;
                    let current_draft = records.app_social_draft_show(context, draft_id)?;
                    if current_draft["revision"] != authority["revision"]
                        || current_draft["caption"] != authority["caption"]
                        || current_draft["asset_id"] != authority["asset_id"]
                        || crate::platform::agenticos_external::publish::caption_digest_of(
                            authority["caption"].as_str().unwrap_or(""),
                        ) != authority["caption_digest"].as_str().unwrap_or("")
                    {
                        return Err(Error::rejected("social draft changed since approval"));
                    }
                    if let Some(asset) = authority["asset_id"].as_str() {
                        let (_, asset_digest, bytes) =
                            self.store.app_tool_asset_bytes(&install, asset)?;
                        if bytes.len() > 2 * 1024 * 1024
                            || Some(bare_digest(&asset_digest)) != frozen_image_digest(&authority)
                            || Some(bytes.len() as u64) != authority["size_bytes"].as_u64()
                        {
                            return Err(Error::rejected(
                                "social draft image changed since approval",
                            ));
                        }
                    }
                    match scheduled_due {
                        Some(due) => records.app_social_effect_claim_scheduled_send(
                            &id_owned,
                            &digest_owned,
                            due,
                            &approval_id,
                        ),
                        None => records.app_social_effect_claim_send(&id_owned, &digest_owned),
                    }
                },
            )
        };
        // Scheduled work remains non-cancellable before provider preflight.
        // Ambiguous sends stay `sending`; repeat passes reconcile, never resend.
        let scheduled_claim = if scheduled_due.is_some() {
            let claimed = claim_guarded()?.ok_or_else(|| {
                Error::rejected("social effect is no longer scheduled for this due time")
            })?;
            Some(claimed)
        } else {
            None
        };
        match sender.preflight(&binding) {
            Preflight::Approved => {}
            Preflight::Refused(r) => {
                if scheduled_claim.is_some() {
                    return records.app_social_effect_finish(
                        &id_owned,
                        "refused",
                        &json!({"stage": "preflight", "reason": "publish preflight refused"}),
                    );
                }
                return Err(Error::rejected(r.to_string()));
            }
            Preflight::Uncertain(r) => {
                return Err(Error::rejected(format!("publish preflight uncertain: {r}")));
            }
        }
        // Manual Publish now claims after preflight; the same guarded check
        // prevents a stale approval from crossing its in-flight boundary.
        let claimed = match scheduled_claim {
            Some(claimed) => Some(claimed),
            None => claim_guarded()?,
        };
        let Some(_claimed) = claimed else {
            return Err(Error::rejected(
                "social effect is no longer approved for Publish now",
            ));
        };
        if self
            .lease
            .as_ref()
            .and_then(|lease| lease.fence().check())
            .is_some()
        {
            return Err(Error::rejected(
                "social publish stopped by the hosted lease fence",
            ));
        }
        let receipt = match sender.execute(&binding) {
            Ok(outcome) if outcome.state == PublishState::Posted => {
                records.app_social_effect_finish(&id_owned, "posted", &outcome.evidence_json())
            }
            Ok(outcome) if outcome.state == PublishState::Refused => {
                records.app_social_effect_finish(&id_owned, "refused", &outcome.evidence_json())
            }
            Ok(_) => records.app_social_effect_show(&id_owned),
            Err(refusal) => records
                .app_social_effect_show(&id_owned)
                .map(|mut receipt| {
                    receipt["send_error"] = json!(refusal.to_string());
                    receipt
                }),
        }?;
        // The send call may return while AgenticOS is still `processing`;
        // the locks are released, so poll the status door for the verdict.
        settle_social_send(
            &records,
            id,
            sender.as_ref(),
            &authority,
            self.social.app_social_settle_clock.as_ref(),
            receipt,
        )
    }

    /// Accept or decline one waiting social draft effect: the bound-contract
    /// checks, then the durable decision (shared by the Outbox decide and the
    /// one-step confirm).
    fn decide_social_effect(&self, id: &str, digest: &str, accept: bool) -> Result<Value> {
        let install = social_effect_install(id)
            .ok_or_else(|| Error::rejected("not a social draft effect"))?;
        let records = crate::store::app_records::RecordStore::open(&self.state_dir, &install)?;
        let frozen = records.app_social_effect_show(id)?;
        if frozen["effect"]["digest"] != digest || frozen["effect"]["state"] != "waiting" {
            return Err(Error::rejected(
                "social effect digest is stale or effect is no longer waiting",
            ));
        }
        let authority = &frozen["effect"]["authority"];
        let pm = self.pm_at(&self.pm_dir()?)?;
        workspace::with_completed_bundle_snapshot(
            &pm,
            &install,
            required_str(authority, "bundle_digest")?,
            |bundle, files| {
                if accept {
                    let _release = self
                        .app_screen
                        .app_release_lock
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let context = required_str(authority, "context_id")?;
                    self.social_effect_binding_current(
                        &install,
                        authority,
                        bundle,
                        files,
                        "social publish binding changed since staging",
                    )?;
                    let draft = required_str(authority, "draft_id")?;
                    let revision = authority["revision"].as_i64().unwrap_or(0);
                    let current = records.app_social_draft_show(context, draft)?;
                    if current["revision"].as_i64() != Some(revision) {
                        return Err(Error::rejected("social draft changed since effect staging"));
                    }
                    let asset = authority["asset_id"].as_str();
                    if let Some(asset) = asset {
                        let (_, digest, bytes) =
                            self.store.app_tool_asset_bytes(&install, asset)?;
                        if Some(bare_digest(&digest)) != frozen_image_digest(authority)
                            || bytes.len() != authority["size_bytes"].as_u64().unwrap_or(0) as usize
                        {
                            return Err(Error::rejected(
                                "social draft image changed since staging",
                            ));
                        }
                    }
                }
                records
                    .app_social_effect_decide(id, digest, accept)?
                    .ok_or_else(|| Error::rejected("social effect has already been decided"))
            },
        )
    }

    /// CAD-1328: the operator's one tap on the board's confirm card for a
    /// screen-staged social draft effect. The card shows the frozen effect
    /// material; this approves and sends it in one call. Same operator gate
    /// and the same send path as Outbox decide + Publish now (frozen digest,
    /// bound-contract checks, the owner's standing grant and daily cap,
    /// preflight, the send claim), so a refusal there refuses here and the
    /// effect is left approved for a retry. Only social draft effects, only
    /// at the digest the card showed; any other effect stays in the Outbox.
    /// A replay of a sent effect returns its receipt and sends nothing.
    fn confirm_social_publish(&self, id: &str, digest: &str) -> Result<Value> {
        let install = social_effect_install(id).ok_or_else(|| {
            Error::rejected("only a social draft effect can be confirmed in one step")
        })?;
        let records = crate::store::app_records::RecordStore::open(&self.state_dir, &install)?;
        let shown = records.app_social_effect_show(id)?;
        if shown["effect"]["digest"] != digest {
            return Err(Error::rejected("social effect digest is stale"));
        }
        match shown["effect"]["state"].as_str() {
            Some("waiting") => {
                self.decide_social_effect(id, digest, true)?;
            }
            // A `sending` effect re-polls the provider; it never sends again.
            Some("approved" | "sending") => {}
            Some("posted" | "refused") => return Ok(shown),
            _ => {
                return Err(Error::rejected(
                    "social effect is no longer waiting for confirmation",
                ));
            }
        }
        self.publish_social_draft_now(id, digest)
    }
}

// ACCEPTANCE-CHECK SLOT (CAD-1291). Reserved for the independent acceptance
// check, written by the reviewer or the ticket author, not the implementer,
// in a new `tests/cad1291_acceptance.rs` (feature `test-seam`). It must prove
// against the real guards that these are refused: an agent or container
// caller on `app_effect_publish_now`, over RPC and HTTP; an agent or
// container minting a grant (AgenticOS side); a non-owner member and a standing grant sent to another destination
// or company, or past its cap or revoked (AgenticOS side); and an unapproved
// or changed draft, with no provider call.

// ACCEPTANCE-CHECK SLOT (CAD-1328). Reserved for the independent acceptance
// check, written by the reviewer or the ticket author, not the implementer,
// in a new `tests/cad1328_acceptance.rs` (feature `test-seam`). It must prove
// against the real guards that these are refused: an agent, container or
// unproven caller on `app_context_update`, `app_binding_use_destination` and
// `app_effect_confirm_publish` (RPC and HTTP), with no re-pin and no send; a
// changed connection, bundle digest, descriptor or sink after a re-pin; a
// replayed confirm that would post twice; a confirm past the daily cap; and
// an effect that is not a screen-staged social draft staying in the Outbox.

#[cfg(test)]
mod grant_tests {
    use super::*;
    use crate::platform::agenticos_external::publish::{
        FoundGrant, LedgerOutcome, PublishSender, Refusal, SendBinding,
    };

    /// A door that lists fixed grants and never sends.
    struct Door(Vec<FoundGrant>);
    impl PublishSender for Door {
        fn execute(&self, _: &SendBinding) -> std::result::Result<LedgerOutcome, Refusal> {
            unreachable!("a grant lookup never sends")
        }
        fn status(&self, _: &str) -> std::result::Result<LedgerOutcome, Refusal> {
            unreachable!("a grant lookup never reconciles")
        }
        fn find_grant(&self, destination: &str) -> std::result::Result<Vec<FoundGrant>, Refusal> {
            Ok(self
                .0
                .iter()
                .filter(|g| g.destination_id == destination)
                .cloned()
                .collect())
        }
    }

    fn authority(destination: &str) -> Value {
        json!({"aos_connection_id":"con_ig","destination_id":destination,"toolkit":"instagram"})
    }

    fn standing() -> FoundGrant {
        FoundGrant {
            id: "dpq_standing_001".into(),
            connection_id: "con_ig".into(),
            destination_id: "1784".into(),
            toolkit: "instagram".into(),
            revoked: false,
        }
    }

    #[test]
    fn publish_needs_the_owners_standing_grant_for_the_approved_account() {
        let door = Door(vec![standing()]);
        assert_eq!(
            owner_grant(&door, &authority("1784")).unwrap(),
            "dpq_standing_001"
        );
        assert_eq!(
            owner_grant(&Door(vec![]), &authority("1784"))
                .unwrap_err()
                .code,
            "grant_required"
        );
        // The approved destination differs from the granted one.
        assert_eq!(
            owner_grant(&door, &authority("9999")).unwrap_err().code,
            "grant_required"
        );
    }

    #[test]
    fn a_draft_effect_never_freezes_a_standing_grant() {
        // The authority built at staging carries no grant id, so a grant
        // configured on the binding (or forged into a request) can never be
        // the one presented; only the owner's per-post grant is.
        let source = include_str!("app_effects_rpc.rs");
        let stage = source
            .split("fn stage_social_draft_effect")
            .nth(1)
            .and_then(|rest| rest.split("fn publish_social_draft_now").next())
            .expect("stage function present");
        assert!(!stage.contains("\"grant_id\""), "staging froze a grant id");
    }
}

#[cfg(test)]
mod cad1778_screen_tests {
    use super::*;

    /// A secret with a quote and a backslash is escaped in its serialized
    /// custody document, so screening against the document alone misses it.
    #[test]
    fn lock2_reason_screens_the_decoded_secret_not_only_its_document() {
        let secret = b"a\"b\\c\"d\\e\"f\\g\"h\\i".as_slice();
        let document =
            serde_json::to_vec(&json!({"password": String::from_utf8_lossy(secret)})).unwrap();
        assert!(!String::from_utf8_lossy(&document).contains("a\"b\\c"));
        let error = Error::internal("storage said a\"b\\c\"d\\e\"f\\g\"h\\i");
        let leaked = lock2_failure_reason(&error, &[document.as_slice()]);
        assert!(
            leaked.contains("a\"b"),
            "premise: document-only screening misses it"
        );
        let screened = lock2_failure_reason(&error, &[secret, document.as_slice()]);
        assert!(!screened.contains("a\"b"), "{screened}");
        assert!(screened.contains("details withheld"), "{screened}");
    }
}

#[cfg(all(test, unix, feature = "test-seam"))]
#[path = "app_effects_rpc/cad1128_boundaries_tests.rs"]
mod cad1128_boundaries_tests;
