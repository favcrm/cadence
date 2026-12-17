//! Generation pipeline helpers and `Shared` methods extracted from `app_tools_rpc`.

use std::sync::Arc;

use serde_json::{json, Value};

use super::super::{required_str, Shared};
use super::{ToolCall, ToolContext};
use crate::contract_fixture::{classify_call, Effect};
use crate::error::{Error, Result};
use crate::platform::{AppCapabilityError, ImageReason};
use crate::store::app_runs;

/// How a failed generation call settles its intent, from the adapter's
/// TYPED outcome — never from message text. Only a `Refused` (the provider
/// confirmed it did not execute) is terminal; every `Uncertain` keeps the
/// intent so a retry reuses the same idempotency key and no second hold
/// is ever placed under a new request id.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum GenerationSettlement {
    Refused,
    Pending,
    Uncertain,
}

pub(super) fn generation_settlement(error: &AppCapabilityError) -> GenerationSettlement {
    match error {
        AppCapabilityError::Refused(_) | AppCapabilityError::InsufficientFunds(_) => {
            GenerationSettlement::Refused
        }
        // `idempotency_in_progress` is the provider's own typed code, carried
        // in the uncertain reason; it only picks the pending sub-state.
        AppCapabilityError::Uncertain(reason) if reason.contains("idempotency_in_progress") => {
            GenerationSettlement::Pending
        }
        AppCapabilityError::Uncertain(_) => GenerationSettlement::Uncertain,
    }
}

/// A tool-call refusal for the assistant: a 402 keeps its typed code.
fn tool_refusal(error: &AppCapabilityError) -> Error {
    match error {
        AppCapabilityError::InsufficientFunds(_) => {
            Error::invalid("insufficient_funds", error.to_string())
        }
        _ => Error::rejected(error.to_string()),
    }
}

pub(super) struct GenerationSession {
    pub(super) records: crate::store::app_records::RecordStore,
    pub(super) context: String,
    pub(super) intent_digest: String,
    pub(super) scope: Value,
    pub(super) plan: Value,
}

pub(super) struct ResolvedGeneration {
    pub(super) session: GenerationSession,
    pub(super) adapter_input: Value,
    pub(super) authority_inputs: Value,
    pub(super) authority_source: Value,
}

pub(super) enum GenerationGateOutcome {
    Reply(Value),
    Proceed(Box<ResolvedGeneration>),
}

pub(super) struct ImageJobStartArgs<'a, 'b> {
    pub(super) call: &'a ToolCall<'b>,
    pub(super) proof: &'a crate::store::app_bindings::BindingProof,
    pub(super) input_digest: &'a str,
    pub(super) call_id: &'a str,
    pub(super) claim_receipt: &'a crate::store::app_tools::AppToolClaimReceipt<'a>,
    pub(super) authority: &'a mut Value,
}

/// The reply for an image intent whose job is queued or running. It is the
/// shape a pending intent has always had, so an older app bundle validates it.
fn pending_image_reply(request_id: &str, scope: &Value, plan: &Value) -> Value {
    json!({"generation_intent":{"request_id":request_id,"operation":scope["operation"],"draft_id":scope["draft_id"],"revision":scope["revision"],"input_digest":app_runs::material_digest(plan),"input":plan,"state":"pending","updated_at":crate::issue::time::now_epoch()},"replayed":true})
}

/// CAD-1303: the owner's per-post image idea. The image tool input is `{}` or
/// exactly `{image_prompt}`: plain text, at most 512 characters, no control
/// characters. Anything else is refused, never truncated or dropped.
pub(super) fn image_idea(input: &Value) -> Result<String> {
    let fields = input
        .as_object()
        .ok_or_else(|| Error::rejected("image input must be an object"))?;
    if fields.is_empty() {
        return Ok(String::new());
    }
    let idea = match (fields.len(), fields.get("image_prompt")) {
        (1, Some(Value::String(text))) => text.trim(),
        _ => {
            return Err(Error::rejected(
                "image input accepts only an image_prompt text",
            ))
        }
    };
    if idea.is_empty() || idea.chars().count() > 512 || idea.chars().any(char::is_control) {
        return Err(Error::rejected(
            "image idea must be plain text of at most 512 characters",
        ));
    }
    Ok(idea.to_owned())
}

impl Shared {
    pub(super) fn resolve_tool_adapter(
        &self,
        config: &Value,
    ) -> Result<(String, Arc<dyn crate::platform::PlatformAdapter>)> {
        let provider = required_str(config, "provider")?;
        let tool = required_str(&config["mapping"], "tool")?.to_string();
        let effect = required_str(&config["mapping"], "effect")?;
        let adapter = self
            .platforms
            .get(provider)
            .ok_or_else(|| Error::rejected("bound capability adapter unavailable"))?;
        if !matches!(effect, "read" | "draft")
            || classify_call(
                adapter.table(),
                adapter.reported_manifest_version().as_deref(),
                &tool,
            ) != if effect == "read" {
                Effect::Read
            } else {
                Effect::Draft
            }
        {
            return Err(Error::rejected(
                "bound tool is not a current read/draft action",
            ));
        }
        Ok((tool, Arc::clone(adapter)))
    }

    fn build_image_generation_plan(
        &self,
        ctx: &ToolContext,
        context: &str,
        records: &crate::store::app_records::RecordStore,
        draft: &str,
        input: &Value,
    ) -> Result<(Value, Value, Value)> {
        let image_idea = image_idea(input)?;
        // Standalone image generation is grounded in the draft's
        // retained source, never a caller-supplied receipt or facts.
        let current = records.app_social_draft_show(context, draft)?;
        let source_ref = &current["source"];
        if source_ref["kind"] != "tool_receipt" {
            return Err(Error::rejected(
                "standalone image generation needs a retained tool-receipt source",
            ));
        }
        let receipt_id = source_ref["receipt_id"]
            .as_str()
            .ok_or_else(|| Error::rejected("draft source receipt is missing"))?;
        let post_id = source_ref["post_id"]
            .as_str()
            .ok_or_else(|| Error::rejected("draft source post is missing"))?;
        let receipt = self.store.app_tool_result(receipt_id)?;
        if receipt["install_id"] != ctx.install_id
            || receipt["result"]["kind"] != "social.source.posts"
            || !self
                .store
                .app_tool_source_post_exists(&ctx.install_id, receipt_id, post_id)?
        {
            return Err(Error::rejected(
                "draft source post is not present in an owned retained receipt",
            ));
        }
        let posts = receipt["result"]["posts"]
            .as_array()
            .ok_or_else(|| Error::rejected("source receipt has no normalized posts"))?;
        let mut selected = posts.iter().filter(|post| post["id"] == post_id);
        let post = selected
            .next()
            .ok_or_else(|| Error::rejected("draft source post is absent from its receipt"))?;
        if selected.next().is_some() {
            return Err(Error::rejected("draft source post is ambiguous"));
        }
        let caption = post["caption"]
            .as_str()
            .ok_or_else(|| Error::rejected("draft source post has no caption"))?;
        let frozen_source = crate::issue::workflow::source_input_line(caption)?;
        let subject = current["caption"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(120)
            .collect::<String>();
        if subject.trim().is_empty() {
            return Err(Error::rejected(
                "draft caption cannot seed an image subject",
            ));
        }
        let plan = json!({
            "subject": subject,
            "source": frozen_source,
            "brand_voice": "",
            "image_prompt": image_idea,
        });
        let authority_source = json!({
            "receipt_id": receipt_id,
            "post": post,
            "post_digest": app_runs::material_digest(post),
        });
        Ok((plan, authority_source, current))
    }

    pub(super) fn prepare_generation_session(
        self: &Arc<Self>,
        ctx: &ToolContext,
        call: &ToolCall<'_>,
        declaration: &crate::issue::app::CapabilityNeed,
        tool: &str,
        input_digest: &str,
    ) -> Result<GenerationGateOutcome> {
        let spec = call
            .generation_scope
            .and_then(Value::as_object)
            .ok_or_else(|| {
                Error::rejected("generation tool needs a stable draft-operation scope")
            })?;
        if !(spec.len() == 3
            && spec.contains_key("operation")
            && spec.contains_key("draft_id")
            && spec.contains_key("revision"))
        {
            return Err(Error::rejected("generation scope fields are invalid"));
        }
        let operation = spec
            .get("operation")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::rejected("generation scope operation is missing"))?;
        let expected = if declaration.capability == "text.generate" {
            "caption"
        } else {
            "image"
        };
        if operation != expected {
            return Err(Error::rejected(
                "generation scope operation differs from the bound tool",
            ));
        }
        let context = ctx
            .context_id
            .as_deref()
            .ok_or_else(|| Error::rejected("generation needs a mounted active context"))?;
        let draft = spec
            .get("draft_id")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::rejected("generation needs a draft id"))?;
        let revision = spec
            .get("revision")
            .and_then(Value::as_i64)
            .filter(|v| *v > 0)
            .ok_or_else(|| Error::rejected("generation needs a positive draft revision"))?;
        crate::proto::identifier(draft, "generation draft ID")?;
        let records =
            crate::store::app_records::RecordStore::open(&self.state_dir, &ctx.install_id)?;
        if records.app_social_draft_show(context, draft)?["revision"].as_i64() != Some(revision) {
            return Err(Error::rejected("generation draft revision is stale"));
        }
        let scope = json!({"operation": operation, "draft_id": draft, "revision": revision});
        let intent_digest = app_runs::material_digest(
            &json!({"context": context, "alias": call.alias, "tool": tool, "scope": scope}),
        );
        let mut plan = call.input.clone();
        let mut adapter_input = call.input.clone();
        let mut authority_inputs = call.input.clone();
        let mut authority_source = Value::Null;
        let mut draft_snapshot: Option<Value> = None;
        if operation == "image" {
            let (image_plan, source, snapshot) =
                self.build_image_generation_plan(ctx, context, &records, draft, call.input)?;
            plan = image_plan;
            adapter_input = json!({});
            authority_inputs = plan.clone();
            authority_source = source;
            draft_snapshot = Some(snapshot);
        }
        let gate = records.app_social_generation_begin_with(
            context,
            &intent_digest,
            &crate::store::app_social_drafts::GenerationStart {
                alias: call.alias,
                tool,
                caller_input_digest: input_digest,
                input: &plan,
                scope: &scope,
                request: call.request_id,
            },
        )?;
        match gate["mode"].as_str() {
            Some("existing") => {
                let mut intent = gate["intent"].clone();
                // The app validates this reply with `outcome: null`; the
                // reason code rides the draft listing instead.
                if operation == "image" {
                    intent["outcome"] = Value::Null;
                }
                Ok(GenerationGateOutcome::Reply(
                    json!({"generation_intent": intent, "replayed": true}),
                ))
            }
            Some("terminal") => Err(Error::rejected(
                "generation intent already reached a terminal outcome",
            )),
            Some("start" | "retry") => {
                // On an explicit retry, the retained plan wins over
                // changed defaults or source projections.
                if gate["mode"] == "retry" {
                    plan = gate["intent"]["input"].clone();
                    if operation == "image" {
                        adapter_input = json!({});
                        authority_inputs = plan.clone();
                        let current = draft_snapshot.as_ref().ok_or_else(|| {
                            Error::rejected("draft image source snapshot is unavailable")
                        })?;
                        let receipt_id = current["source"]["receipt_id"]
                            .as_str()
                            .ok_or_else(|| Error::rejected("draft source receipt is missing"))?;
                        let receipt = self.store.app_tool_result(receipt_id)?;
                        let post_id = current["source"]["post_id"]
                            .as_str()
                            .ok_or_else(|| Error::rejected("draft source post is missing"))?;
                        let post = receipt["result"]["posts"]
                            .as_array()
                            .and_then(|posts| posts.iter().find(|post| post["id"] == post_id))
                            .ok_or_else(|| {
                                Error::rejected("retained image source post is unavailable")
                            })?;
                        authority_source = json!({
                            "receipt_id": receipt_id,
                            "post": post,
                            "post_digest": app_runs::material_digest(post),
                        });
                    }
                }
                // CAD-1315: an image intent that already has its job
                // never submits again from here. An unresolved one is
                // re-checked under the SAME key; an active one just
                // gets a worker if none is alive.
                if operation == "image" {
                    if let Some(job) = records.app_social_image_job_for_request(call.request_id)? {
                        if job.state == "uncertain" {
                            records.app_social_image_job_resume(
                                &job.call_id,
                                self.image_job_deadline(),
                            )?;
                        }
                        self.spawn_image_job_worker(&ctx.install_id, &job.call_id);
                        return Ok(GenerationGateOutcome::Reply(pending_image_reply(
                            call.request_id,
                            &scope,
                            &plan,
                        )));
                    }
                }
                Ok(GenerationGateOutcome::Proceed(Box::new(
                    ResolvedGeneration {
                        session: GenerationSession {
                            records,
                            context: context.to_owned(),
                            intent_digest,
                            scope,
                            plan,
                        },
                        adapter_input,
                        authority_inputs,
                        authority_source,
                    },
                )))
            }
            _ => Err(Error::rejected("generation intent state is invalid")),
        }
    }

    pub(super) fn enqueue_image_generation_job(
        self: &Arc<Self>,
        ctx: &ToolContext,
        resolved: &ResolvedGeneration,
        args: &mut ImageJobStartArgs<'_, '_>,
    ) -> Result<Value> {
        match crate::platform::agenticos_external::frozen_image_prompt(
            args.authority,
            &resolved.adapter_input,
        ) {
            Ok(prompt) => args.authority["frozen_prompt"] = json!(prompt),
            Err(_) => {
                resolved.session.records.app_social_generation_finish(
                    &resolved.session.context,
                    &resolved.session.intent_digest,
                    args.call.request_id,
                    "refused",
                    None,
                    Some(ImageReason::PlanInvalid.code()),
                )?;
                return Err(Error::rejected("image plan is invalid"));
            }
        }
        let spec = json!({
            "alias": args.call.alias,
            "slot": args.call.slot,
            "binding_digest": args.proof.digest,
            "input_digest": args.input_digest,
            "input": args.call.input,
            "authority": args.authority,
        });
        resolved.session.records.app_social_image_job_start(
            &resolved.session.context,
            &resolved.session.intent_digest,
            args.call.request_id,
            args.call_id,
            &spec,
            args.claim_receipt,
            self.image_job_deadline(),
        )?;
        self.spawn_image_job_worker(&ctx.install_id, args.call_id);
        Ok(pending_image_reply(
            args.call.request_id,
            &resolved.session.scope,
            &resolved.session.plan,
        ))
    }

    pub(super) fn settle_generation_failure(
        resolved: Option<&ResolvedGeneration>,
        request_id: &str,
        error: &AppCapabilityError,
    ) -> Result<Value> {
        if let Some(resolved) = resolved {
            let session = &resolved.session;
            let settlement = generation_settlement(error);
            if settlement == GenerationSettlement::Refused {
                session.records.app_social_generation_finish(
                    &session.context,
                    &session.intent_digest,
                    request_id,
                    "refused",
                    None,
                    Some("verified_provider_refusal"),
                )?;
                return Err(tool_refusal(error));
            }
            let pending = settlement == GenerationSettlement::Pending;
            let state = if pending { "pending" } else { "uncertain" };
            let reason = if pending {
                "upstream_idempotency_in_progress"
            } else {
                "upstream_outcome_uncertain"
            };
            session.records.app_social_generation_finish(
                &session.context,
                &session.intent_digest,
                request_id,
                state,
                None,
                Some(reason),
            )?;
            return Ok(json!({
                "generation_intent": {
                    "request_id": request_id,
                    "operation": session.scope["operation"],
                    "draft_id": session.scope["draft_id"],
                    "revision": session.scope["revision"],
                    "input_digest": app_runs::material_digest(&session.plan),
                    "input": session.plan,
                    "state": state,
                    "updated_at": crate::issue::time::now_epoch()
                },
                "replayed": true
            }));
        }
        Err(tool_refusal(error))
    }

    pub(super) fn record_tool_side_effects(
        &self,
        ctx: &ToolContext,
        resolved: Option<&ResolvedGeneration>,
        call: &ToolCall<'_>,
        receipt: &Value,
        result: &Value,
    ) -> Result<()> {
        if let Some(resolved) = resolved {
            resolved.session.records.app_social_generation_finish(
                &resolved.session.context,
                &resolved.session.intent_digest,
                call.request_id,
                "completed",
                receipt["id"].as_str(),
                None,
            )?;
        }
        if let Some(context) = ctx.context_id.as_deref() {
            if let Some(created) = receipt["created_at"].as_f64() {
                crate::store::app_records::RecordStore::open(&self.state_dir, &ctx.install_id)?
                    .app_social_tool_receipt_attach(
                        context,
                        required_str(receipt, "id")?,
                        created,
                        receipt["result"]["kind"].as_str().unwrap_or(""),
                    )?;
            }
        }
        if result["kind"].as_str() == Some("social.source.posts") {
            if let (Some(context), Some(handle), Some(created)) = (
                ctx.context_id.as_deref(),
                result["handle"].as_str(),
                receipt["created_at"].as_f64(),
            ) {
                let requested = call.input["handle"]
                    .as_str()
                    .unwrap_or("")
                    .trim()
                    .trim_start_matches('@')
                    .to_ascii_lowercase();
                let fetched = handle.trim().trim_start_matches('@').to_ascii_lowercase();
                if requested == fetched {
                    crate::store::app_records::RecordStore::open(&self.state_dir, &ctx.install_id)?
                        .app_social_freshness_save(
                            context,
                            &fetched,
                            required_str(receipt, "id")?,
                            created,
                        )?;
                }
            }
        }
        Ok(())
    }
}
