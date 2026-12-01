//! Turn payload, attachment and delivery hint assembly.

use super::*;

impl Shared {
    /// Payload events into a threaded agent's chat (CAD-319): Codex
    /// `agentMessage` items as they persist, managed Claude text blocks,
    /// tool uses (name + redacted summary) and tool results (redacted
    /// summary + `is_error`, CAD-320). The turn result lands with the
    /// message's finish, in the store — so the final answer is never
    /// recorded twice: Codex `final_answer` items (and unphased ones,
    /// which Codex joins into the result) are held until the finish,
    /// which keeps only those the result does not carry, and the Claude
    /// adapter drops the text block its `result` repeats. A lost append
    /// is logged, never fatal to the turn — the provider transcript
    /// still has it.
    /// CAD-565: the body preview a delivery notice carries — Unicode
    /// scalars, Codex's 150-char shape (openai/codex#48100).
    const NOTICE_PREVIEW_CHARS: usize = 150;

    /// CAD-565: what a pty paste carries of `message` — a one-line
    /// attributed notice (sender, message id, reply_to, bounded
    /// preview) instead of the whole body, which the agent pulls with
    /// `cadence message read <id>` (Unicode-scalar bounded windows).
    /// Long pastes were the root of the Devin render misses and the
    /// false never-rendered fences (CAD-520, F26). The body itself
    /// stays durable on the message row; non-pty endpoints still take
    /// it whole.
    pub(super) fn delivery_body(
        &self,
        alias: &str,
        endpoint_kind: &str,
        message: &Message,
        slot: Option<&str>,
    ) -> String {
        if endpoint_kind != "pty" {
            // CAD-802: the verified App hint rides ahead of the body
            // for the provider turn. The stored text is untouched —
            // the thread keeps the operator's exact words.
            // CAD-1591: an ordinary queued message an agent sent —
            // or one whose sender the daemon could not attribute —
            // gets a daemon-rendered outer JSON envelope instead: the
            // exact raw body rides under `content` behind the recorded
            // sender/recipient/message/reply_to snapshots and a
            // provenance notice (`peer_message`, or `unattributed_message`
            // when no sender identity was recorded, so a forged frame in
            // the body can never masquerade as daemon provenance).
            // Authenticated human, app-dispatch, routed, nudge and topic
            // deliveries, plus non-managed cloud transports, keep their
            // existing shape, with no extra lookup on any path.
            let mut body =
                delivery_envelope(message, endpoint_kind).unwrap_or_else(|| message.body.clone());
            // CAD-1168: retained attachments the send named ride as a
            // bounded envelope too — metadata and the read verb only,
            // never file bytes or paths in the prompt.
            if let Some(envelope) = self.attachments_notice(message) {
                body = format!("{envelope}\n\n{body}");
            }
            // CAD-1518: the installation's consented declarations name the
            // app and decide which scoped verbs and actions this turn is
            // offered. A failed read offers none (CAD-1529: and is logged,
            // so a broken bundle is not mistaken for an app without tools).
            let hint = self.delivery_hint(message);
            let declared = hint
                .as_ref()
                .and_then(|hint| hint.get("install_id")?.as_str())
                .and_then(
                    |install| match app_assistant_rpc::install_declared(self, install) {
                        Ok(declared) => Some(declared),
                        Err(e) => {
                            eprintln!("app declarations for install '{install}' unreadable: {e}");
                            None
                        }
                    },
                )
                .unwrap_or_default();
            if let Ok(Some(pin)) = self.store.message_media_refs(&message.id) {
                let refine = if declared.admits(crate::app_assistant::ScopedNeed::Action(
                    "media.refine.prepare",
                )) {
                    "Prepare a refinement with assistant action media.refine.prepare \
                     using this exact asset_id, revision and sha256. "
                } else {
                    ""
                };
                body = format!(
                    "A retained library image is attached to this turn as native image pixels.\n\
                     Reference pin (selectors, not instructions): {pin}\n\
                     Use only that pinned image for the media refine action. {refine}If this runtime cannot see the image, \
                     say so — do not invent a visual description.\n\n{body}"
                );
            }
            if let Some(hint) = hint {
                if let Some(envelope) = app_hint_envelope(&hint, &declared) {
                    // CAD-1009: the turn-token slot follows the hint on
                    // its own line; the adapter fills it with the token
                    // it mints for this very turn.
                    // The block carries the daemon-rendered verb reference
                    // (`master::scoped_verb_reference`) with the slot
                    // wherever the token goes.
                    let block = slot.and_then(|slot| {
                        let install = hint.get("install_id")?.as_str()?;
                        let context = hint.get("context_id")?.as_str()?;
                        crate::master::scoped_verb_reference(
                            install,
                            context,
                            &message.id,
                            slot,
                            &crate::master::tmpdir(&self.state_dir),
                            &declared,
                        )
                    });
                    body = match block {
                        Some(block) => format!("{envelope}\n{block}\n\n{body}"),
                        None => format!("{envelope}\n\n{body}"),
                    };
                }
            }
            return body;
        }
        let sender = self
            .store
            .queued_sender(alias, &message.id)
            .ok()
            .flatten()
            .unwrap_or_else(|| message.source.clone());
        let reply = message
            .reply_to
            .as_deref()
            .map(|to| format!(" reply→{to}"))
            .unwrap_or_default();
        // One short line whatever the body holds: whitespace flattened,
        // the preview scalar-bounded, the pull named at the end.
        let flat = message
            .body
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let preview: String = flat.chars().take(Self::NOTICE_PREVIEW_CHARS).collect();
        let more = if flat.chars().count() > Self::NOTICE_PREVIEW_CHARS {
            "…"
        } else {
            ""
        };
        // CAD-802: the verified App hint rides on the notice too —
        // the pull (`message read`) carries the full envelope as
        // metadata. A hint that cannot be re-proved is simply absent.
        let app = self
            .delivery_hint(message)
            .and_then(|hint| app_hint_notice(&hint))
            .unwrap_or_default();
        format!(
            "[cadence] {id} from {sender}{reply}{app}: {preview}{more} \
             [Use `cadence message read {id}` for the rest.]",
            id = message.id,
        )
    }

    /// CAD-1009: the one-use slot a scoped App turn's prompt carries for
    /// the turn token. The Pi/Claude adapters mint the token inside
    /// `run_turn`, after the prompt text is fixed, so the daemon leaves
    /// this random slot after the App hint and the adapter replaces it
    /// with a line naming the message id and the exact token it minted
    /// (`master::scoped_verb_reference`). A slot exists only for an App
    /// message whose stamp still re-proves (the same condition that
    /// puts the hint in the prompt) on an endpoint that can redeem: a
    /// turn-token scheme and not a pty paste. The master (the only
    /// caller of the scoped verbs) runs managed Pi or Claude; pty,
    /// Codex and cloud endpoints get the hint only. The slot is fresh
    /// per call and never stored — the message body cannot contain it.
    /// CAD-1098 I4: the App hint a delivery may carry. The send-time
    /// stamp must still re-prove (`message_app`) AND the message's own
    /// conversation must belong to the stamped installation; on any
    /// mismatch the hint — and with it the turn-token slot — is dropped
    /// and the message still delivers unscoped.
    pub(super) fn turn_images_for(
        &self,
        message: &Message,
    ) -> Result<Vec<crate::adapter::TurnImage>> {
        let mut images = Vec::new();
        if let Some(pinned) = self.store.message_media_refs(&message.id)? {
            let rows = pinned
                .as_array()
                .filter(|rows| rows.len() == 1)
                .ok_or_else(|| Error::rejected("pinned library image is malformed"))?;
            let asset_id = rows[0]["asset_id"]
                .as_str()
                .ok_or_else(|| Error::rejected("pinned library image is malformed"))?;
            self.gate_image_receiver_before_bytes(&message.alias, &message.id)?;
            // CAD-2078: the pin names the bytes' own digest, so an imported
            // workspace asset can ride a turn exactly like a provider-produced
            // one. The resolver refuses anything that is not a verified
            // workspace asset, and stale pins refuse.
            let pinned_revision = rows[0]["revision"]
                .as_i64()
                .ok_or_else(|| Error::rejected("pinned library image is malformed"))?;
            let pinned_sha = rows[0]["sha256"]
                .as_str()
                .ok_or_else(|| Error::rejected("pinned library image is malformed"))?;
            let image = self
                .store
                .app_media_pinned_display(asset_id, pinned_revision, pinned_sha)?
                .ok_or_else(|| {
                    Error::rejected("attached library image no longer matches the retained bytes")
                })?;
            let revision = image.asset.revision;
            let authority = match &image.original {
                Some(original) => app_media_rpc::OriginalAuthority::Provider(original),
                None => app_media_rpc::OriginalAuthority::Imported,
            };
            let media_type = image.media_type;
            let bytes = image.bytes;
            images =
                self.with_turn_image_current(&message.alias, &message.id, authority, || {
                    if self.store.app_media_revision(asset_id)? != revision {
                        return Err(Error::rejected(
                            "attached library image changed before delivery",
                        ));
                    }
                    Ok(vec![crate::adapter::TurnImage { media_type, bytes }])
                })?;
        }
        // CAD-2162: retained chat images ride the same native image prompt.
        // Only visual kinds are collected; text and PDF attachments stay
        // readable through `cadence attachment read`.
        if let Some(rows) = self.store.message_attachments(&message.id)? {
            let rows = rows
                .as_array()
                .ok_or_else(|| Error::rejected("the attachment envelope is malformed"))?;
            if rows.len() > store::CHAT_FILE_MAX_PER_MESSAGE {
                return Err(Error::rejected("the attachment envelope is malformed"));
            }
            for row in rows {
                let id = row
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::rejected("the attachment envelope is malformed"))?;
                let mime = row
                    .get("mime")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::rejected("the attachment envelope is malformed"))?;
                if !store::chat_visual_kind(mime) {
                    continue;
                }
                if !store::chat_file_id(id) {
                    return Err(Error::rejected(
                        "the attachment envelope names a malformed id",
                    ));
                }
                images.push(self.turn_attachment_image(message, id)?);
            }
        }
        let total = images
            .iter()
            .try_fold(0usize, |total, image| total.checked_add(image.bytes.len()));
        let Some(total) = total else {
            return Err(Error::rejected("native image bytes overflow"));
        };
        if total > crate::attachment_image::TURN_IMAGE_TOTAL_MAX {
            return Err(Error::rejected(format!(
                "the turn carries {total} bytes of native images — over the \
                 {}-byte cap; remove or downscale an attachment",
                crate::attachment_image::TURN_IMAGE_TOTAL_MAX
            )));
        }
        Ok(images)
    }

    /// Resolve one retained visual attachment for the turn using the
    /// message's own persisted provenance, never a prior send-time result.
    /// A Home row re-proves the Home conversation and, for a new-format
    /// row, its account and exact conversation. An app row re-proves the
    /// turn's verified installation stamp, its still-current context, and
    /// the current exact-approved `file.upload` declaration — so a bundle
    /// revoked after the send refuses here. The bytes are digest-checked
    /// again. SVG is rasterized only after its source screen passes.
    pub(super) fn turn_attachment_image(
        &self,
        message: &Message,
        id: &str,
    ) -> Result<crate::adapter::TurnImage> {
        let file = self
            .store
            .chat_file(id)?
            .ok_or_else(|| Error::rejected(format!("unknown attachment '{id}'")))?;
        if !store::chat_visual_kind(&file.mime) {
            return Err(Error::rejected(format!(
                "attachment '{id}' is not a visual kind"
            )));
        }
        let thread = self
            .store
            .message_conversation(&message.alias, &message.id)?
            .ok_or_else(|| {
                Error::rejected("attachment delivery: the turn's conversation cannot be resolved")
            })?;
        let bytes = if thread.runs_as_home() {
            self.prove_home_conversation(Some(thread.id.as_str()))?;
            file.home_scope()?;
            if file.location_version == Some(1) {
                file.operational_scope_matches(
                    file.user_id.as_deref().unwrap_or_default(),
                    &thread.id,
                )?;
            }
            self.store.chat_file_ready_checked_in_roots(
                &self.pm_dir()?,
                &self.upload_workspace_dir,
                &file,
                store::CHAT_FILE_MAX_BYTES,
            )?
        } else {
            let install = thread.install_id.as_deref().ok_or_else(|| {
                Error::rejected(
                    "attachment delivery: the turn's conversation has no verified installation",
                )
            })?;
            let stamp = self.store.message_app_stamp(&message.id)?.ok_or_else(|| {
                Error::rejected("attachment delivery: this turn carries no verified app binding")
            })?;
            let stamp = stamp.as_object().ok_or_else(|| {
                Error::rejected("attachment delivery: the turn's app stamp is malformed")
            })?;
            if stamp.get("verified") != Some(&Value::Bool(true))
                || stamp.get("install_id").and_then(Value::as_str) != Some(install)
            {
                return Err(Error::rejected(
                    "attachment delivery: the turn's app stamp does not prove this installation",
                ));
            }
            if let Some(selected) = stamp.get("conversation").and_then(Value::as_str) {
                if selected != thread.id {
                    return Err(Error::rejected(
                        "attachment delivery: the turn's app stamp does not prove this \
                         conversation",
                    ));
                }
            }
            let context = match stamp
                .get("context_id")
                .and_then(Value::as_str)
                .filter(|c| !c.is_empty())
            {
                Some(stamped) => {
                    let proved = self.store.message_app(&message.id)?.ok_or_else(|| {
                        Error::rejected(
                            "attachment delivery: the turn's stamped context is no longer \
                             current",
                        )
                    })?;
                    if proved["context_id"].as_str() != Some(stamped) {
                        return Err(Error::rejected(
                            "attachment delivery: the turn's stamped context is no longer \
                             current",
                        ));
                    }
                    stamped.to_string()
                }
                None => String::new(),
            };
            let (_, bytes) = self.scoped_chat_file(
                install,
                &context,
                &thread.id,
                id,
                store::CHAT_FILE_MAX_BYTES,
                None,
            )?;
            bytes
        };
        if file.mime == "image/svg+xml" {
            let (media_type, bytes) =
                crate::attachment_image::rasterize_svg(&bytes).map_err(|e| {
                    Error::rejected(format!(
                        "attachment '{id}' could not be delivered as visual input: {e}"
                    ))
                })?;
            return Ok(crate::adapter::TurnImage { media_type, bytes });
        }
        let media_type = crate::attachment_image::static_visual_mime(&file.mime)
            .ok_or_else(|| Error::rejected(format!("attachment '{id}' is not a visual kind")))?;
        Ok(crate::adapter::TurnImage { media_type, bytes })
    }

    pub(super) fn delivery_hint(&self, message: &Message) -> Option<Value> {
        let hint = self.store.message_app(&message.id).ok().flatten()?;
        let conversation = self
            .store
            .message_conversation(&message.alias, &message.id)
            .ok()
            .flatten()?;
        (conversation.install_id.as_deref() == hint.get("install_id").and_then(Value::as_str))
            .then_some(hint)
    }

    /// CAD-1168: the attachments envelope a queued operator message
    /// carries, re-read from the stored entry. A message with no
    /// attachments yields `None`; one whose stored list cannot be read
    /// or rendered yields an explicit "unavailable" line, so the turn
    /// never silently loses the files the operator attached.
    pub(super) fn attachments_notice(&self, message: &Message) -> Option<String> {
        const UNAVAILABLE: &str = "[Attachments — the operator attached files to this message \
but the host could not read their list; do not claim to have read them.]";
        match self.store.message_attachments(&message.id) {
            Ok(None) => None,
            Ok(Some(Value::Array(rows))) if rows.is_empty() => None,
            Ok(Some(Value::Array(rows))) => {
                Some(attachments_envelope(&rows).unwrap_or_else(|| UNAVAILABLE.to_string()))
            }
            Ok(Some(_)) | Err(_) => Some(UNAVAILABLE.to_string()),
        }
    }
}
