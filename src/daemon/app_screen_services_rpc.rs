//! Closed screen-records adapter. No caller-selected native method, scope,
//! credential connection or approval material reaches an executor.
use super::{app_tools_rpc::ToolContext, required_str, Shared};
use crate::error::{Error, Result};
use crate::issue::{
    app_catalog::workspace,
    app_screen_decl::{ScreenOperation, HOST_CONTRACT_RECORDS, MAY_RECORDS_CALL, MAY_RECORDS_SLOT},
    app_screen_pkg,
};
use crate::operator_auth::Origin;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[path = "app_screen_services_rpc/campaign_work.rs"]
mod campaign_work;
#[path = "app_screen_services_rpc/slots.rs"]
mod slots;
const RESULT_CAP: usize = 1_048_576;
/// CAD-1827: installation bound for campaign-work source discovery.
const CAMPAIGN_WORK_SOURCES_MAX: usize = 64;
const CONFIRM_TTL: Duration = Duration::from_secs(60);

fn screen_access_denied(reason: &'static str) -> Error {
    Error::invalid("screen_access_denied", reason)
}

// Only authority derivations use this adapter. Storage/transport failures
// keep their class, and executor/CAS errors never pass through it.
fn screen_authority_error(error: Error, reason: &'static str) -> Error {
    if error.kind() == "rejected" {
        screen_access_denied(reason)
    } else {
        error
    }
}

/// Private, non-deserializable authority carried into the actual executor.
/// Every use re-proves the stored context inside its runtime/release fence.
#[derive(Clone)]
pub(super) struct ScreenServiceProof {
    action_token: String,
    // Server-private bearer; only native attribution consumers receive it.
    public_session: Option<String>,
    context: ToolContext,
    operation: ScreenOperation,
    confirmed: Option<(Value, Value)>,
    csv_confirmation: Option<(String, String)>,
    command_args: Option<Value>,
    /// CAD-2379, CAD-2717: who the live session is, derived from the live
    /// session, never from a frame field.
    actor: ScreenActor,
}

/// CAD-2717: the live session's person, decided once where the proof is
/// built. `Operator` is a positive fact (a native operator origin, or a
/// public session whose board user is an operator); operator-only
/// operations admit it and nothing else.
#[derive(Clone)]
enum ScreenActor {
    Operator,
    /// A board member; carries its project-policy spelling (CAD-2379).
    Member {
        policy_actor: String,
    },
}

impl ScreenServiceProof {
    pub(super) fn install(&self) -> &str {
        &self.context.install_id
    }
    pub(super) fn context(&self) -> Result<&str> {
        self.context
            .context_id
            .as_deref()
            .ok_or_else(|| screen_access_denied("missing screen context"))
    }
    pub(super) fn policy_actor(&self) -> &str {
        match &self.actor {
            ScreenActor::Operator => "operator",
            ScreenActor::Member { policy_actor } => policy_actor,
        }
    }
    pub(super) fn is_operator(&self) -> bool {
        matches!(self.actor, ScreenActor::Operator)
    }
    pub(super) fn csv_confirmation(&self) -> Option<(&str, &str)> {
        self.csv_confirmation
            .as_ref()
            .map(|(token, digest)| (token.as_str(), digest.as_str()))
    }
}

pub(super) struct ScreenServiceConfirmation {
    proof: ScreenServiceProof,
    args: Value,
    facts: Value,
    issued: Instant,
}

impl ScreenServiceConfirmation {
    pub(super) fn current_in(
        &self,
        mounts: &std::collections::HashMap<String, ToolContext>,
    ) -> bool {
        self.issued.elapsed() < CONFIRM_TTL
            && mounts.get(&self.proof.action_token).is_some_and(|ctx| {
                ctx.mount == self.proof.context.mount && ctx.session == self.proof.context.session
            })
    }
}

#[cfg(test)]
impl Shared {}

struct CsvInFlight<'a> {
    key: String,
    live: &'a std::sync::Mutex<std::collections::HashSet<String>>,
}
impl Drop for CsvInFlight<'_> {
    fn drop(&mut self) {
        self.live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CallRequest {
    action_token: String,
    operation: ScreenOperation,
    args: Value,
    token: String,
    #[serde(default)]
    key: String,
    origin: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfirmRequest {
    action_token: String,
    confirmation_token: String,
    confirmation: Confirmation,
    token: String,
    #[serde(default)]
    key: String,
    origin: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Confirmation {
    Tap(Tap),
    Recipient(Recipient),
    Connection(Connection),
    Resolution(Resolution),
    GlobalOrigin(GlobalOrigin),
    Csv(CsvConfirmation),
    Brief(BriefConfirmation),
    WorksChoice(WorksChoice),
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BriefConfirmation {
    confirmed: bool,
    brief: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tap {
    confirmed: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recipient {
    confirmed: bool,
    to_email: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Connection {
    confirmed: bool,
    connection_id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resolution {
    confirmed: bool,
    resolution: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorksChoice {
    confirmed: bool,
    choice: String,
    note: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GlobalOrigin {
    confirmed: bool,
    unsubscribe_origin: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CsvConfirmation {
    confirmed: bool,
    csv_confirm_token: String,
}

// Each operation decodes a closed top-level body; native nested validators
// remain authoritative. Option fields are omitted, never converted to null.
macro_rules! args {
    ($name:ident { $($field:ident : $ty:ty),* $(,)? }) => {
        #[derive(Deserialize, Serialize)]
        #[serde(deny_unknown_fields)]
        struct $name { $($field: $ty),* }
    };
}
args!(Empty {});
args!(RecordList { query: Option<String>, limit: Option<u64>, cursor: Option<String> });
args!(RecordId { record_id: String });
args!(RecordCreate { record_id: String, profile: Value, consent_provenance: Option<Value> });
args!(RecordUpdate { record_id: String, expected_revision: i64, profile: Value, consent_provenance: Option<Value> });
args!(CsvPreview { csv_text: String });
args!(CsvImport { csv_text: String, preview_token: String, request_id: String, decisions: Option<Vec<Value>> });
args!(SegmentId { segment_id: String });
args!(SegmentSave { segment_id: String, name: String, predicates: Vec<Value>, expected_revision: Option<i64> });
args!(ExclusionId { list_id: String });
args!(ExclusionSave { list_id: String, name: String, member_ids: Vec<String>, expected_revision: Option<i64> });
args!(SuppressionAdd { email: Option<String>, customer_id: Option<String>, reason: String });
args!(AudiencePreviewArgs { base: Value, exclusion_list_id: Option<String> });
args!(AudiencePrepareArgs { freeze_id: String, base: Value, exclusion_list_id: Option<String>, max_recipients: i64 });
args!(FreezeId { freeze_id: String });
args!(CampaignId {
    campaign_id: String
});
args!(ContentSaveArgs { campaign_id: String, subject: String, preheader: Option<String>, blocks: Option<Vec<Value>>, html: Option<String>, text: Option<String>, name: Option<String>, expected_revision: Option<i64> });
args!(ContentCloneArgs { campaign_id: String, expected_revision: i64, name: String, copy_audience: bool, copy_sender: bool, source_freeze_id: Option<String>, source_binding_id: Option<String> });
args!(ContentRenderArgs { campaign_id: String, revision: Option<i64>, sample_first_name: Option<String>, binding_id: Option<String> });
args!(ContentApproveArgs {
    campaign_id: String,
    expected_revision: i64
});
args!(ProposalList { campaign_id: Option<String> });
args!(ProposalId {
    proposal_id: String
});
args!(ProposalApply { proposal_id: String, expected_revision: Option<i64> });
args!(BindingId { binding_id: String });
// Deliberately NO connection_id: only the live admitted scoped SMTP link
// can supply custody selection, inside the executor fence.
args!(BindingSave { binding_id: String, sender_name: String, sender_address: String, unsubscribe_base: String, expected_revision: Option<i64> });
args!(TestPrepare { campaign_id: String, to_email: String, binding_id: Option<String> });
args!(SendPrepare { campaign_id: String, binding_id: String, audience_freeze_id: Option<String> });
args!(SendPrepareArgs {
    campaign_id: String,
    audience_freeze_id: String,
    request_id: String,
    base: Option<Value>,
    exclusion_list_id: Option<String>,
    max_recipients: Option<i64>
});
args!(SendId { send_id: String });
args!(ResolveArgs {
    send_id: String,
    customer_id: String
});
args!(CampaignBrief {
    campaign_id: String,
    brief: String
});
args!(PreviewShow {
    preview_id: String,
    document: String,
    anchor: PreviewAnchor,
    mode: PreviewMode
});
args!(PreviewClear { preview_id: String });
args!(Anchor {
    x: f64,
    y: f64,
    w: f64,
    h: f64
});
#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum PreviewAnchor {
    Box(Anchor),
    Footer(Footer),
}
#[derive(Deserialize, Serialize)]
enum Footer {
    #[serde(rename = "footer")]
    Footer,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum PreviewMode {
    Draft,
    Saved,
}
// CAD-1562: WhatsApp door arguments. No key, digest, company or
// connection field exists: the host derives each of them.
args!(WaPage { cursor: Option<String>, limit: Option<u64> });
args!(WaConversation {
    conversation_id: String
});
args!(WaMessages { conversation_id: String, cursor: Option<String>, limit: Option<u64> });
args!(WaReply { conversation_id: String, text: String, reply_to_message_id: Option<String> });
args!(WaReplySend { conversation_id: String, text: String, effect_id: String, reply_to_message_id: Option<String> });
args!(WaEffect { effect_id: String });
// CAD-1590: door v2. Nested audience/exclusions/variables stay JSON and
// are validated natively; no key, digest or connection field exists.
args!(WaTemplates { status: Option<String> });
args!(WaTemplate {
    template_id: String
});
args!(WaTemplatePrepare {
    conversation_id: String,
    template_id: String,
    variables: Value
});
args!(WaTemplateSend {
    effect_id: String,
    conversation_id: String,
    template_id: String,
    variables: Value
});
args!(WaBroadcast {
    broadcast_id: String
});
args!(WaResults { broadcast_id: String, cursor: Option<String>, limit: Option<u64>, status: Option<String> });
args!(WaDraft { broadcast_id: Option<String>, name: String, template_id: String, body_parameters: Value, header_media_url: Option<String>, audience: Value, exclusions: Option<Value> });
args!(WaTestPrepare {
    broadcast_id: String,
    to: String
});
args!(WaBroadcastPrepare { broadcast_id: String, send_at: Option<String> });
// CAD-1636: the reply copilot's brief.
args!(WaBrief {
    conversation_id: String,
    guidance: String
});
args!(RoutePatch { section: Option<String>, view: Option<String>, record_id: Option<String>, segment_id: Option<String>, params: Option<Value>, replace: Option<bool> });
/// CAD-2555: a route patch's `params` — an object of at most six plain-text
/// values under `[a-z_]{1,24}` names. Types, dates and enums are the app's
/// declared view's to check; the shell only keeps the set bounded and plain.
fn check_route_params(params: &Value) -> Result<()> {
    use crate::issue::app_screen_decl as decl;
    let ok = params.as_object().is_some_and(|map| {
        map.len() <= decl::MAX_VIEW_PARAMS
            && map.iter().all(|(name, value)| {
                decl::valid_view_param_name(name)
                    && value.as_str().is_some_and(decl::valid_view_param_value)
            })
    });
    if ok {
        Ok(())
    } else {
        Err(Error::rejected("invalid route params"))
    }
}
// CAD-1662: Works content. Bounds follow the store's grammar; the daemon
// re-validates every field, these structs only close the shape.
args!(WorksId { id: String });
args!(WorksQueryArgs { text: Option<String>, kind: Option<String>, review: Option<String>, export: Option<String>, tag: Option<String>, owner: Option<String>, sort: Option<String> });
args!(WorksCreateArgs { kind: String, title: String, content: Value, tags: Option<Value>, idempotency_key: String });
args!(WorksPatchArgs { id: String, if_revision: i64, operations: Vec<Value>, idempotency_key: String });
args!(WorksTrashArgs {
    id: String,
    if_revision: i64,
    idempotency_key: String
});
args!(WorksRequestReviewArgs {
    id: String,
    revision: i64
});
args!(WorksReviewArgs { id: String, revision: i64, decision: Option<String>, note: Option<String> });
args!(WorksExportArgs { id: String, revision: i64, format: Option<String> });
// CAD-2379: the dated read's window. The shape is closed here; the day
// grammar and the span bound are enforced by `app_calendar_query::parse_window`.
args!(CalendarQueryArgs {
    from: String,
    to: String
});
// CAD-1827: campaign work. Scope and the writing actor are host-derived;
// the body carries only the campaign, the CAS token and the values. Nulls
// are kept (a typed round-trip would drop an explicit clear), so `save`
// decodes the raw object exactly like the route patch does.
args!(CampaignWorkSaveArgs {
    campaign_id: String,
    expected_revision: i64,
    assignee: Option<Value>,
    due_at: Option<Value>,
    status: Option<Value>,
    blocked_reason: Option<Value>
});

fn typed<T: for<'de> Deserialize<'de> + Serialize>(value: &Value) -> Result<Value> {
    let body: T = serde_json::from_value(value.clone())
        .map_err(|_| Error::rejected("screen service arguments exceed their closed shape"))?;
    let mut value = serde_json::to_value(body)?;
    // Option fields are absent on native APIs, not null. Unknown/forged keys
    // already refused above; this never strips caller-selected scope fields.
    if let Some(fields) = value.as_object_mut() {
        fields.retain(|_, value| !value.is_null());
    }
    Ok(value)
}

fn call_args(operation: ScreenOperation, value: &Value) -> Result<Value> {
    use ScreenOperation::*;
    match operation {
        RecordsList => typed::<RecordList>(value),
        RecordsShow => typed::<RecordId>(value),
        RecordsCreate => typed::<RecordCreate>(value),
        RecordsUpdate => typed::<RecordUpdate>(value),
        RecordsCsvPreview => typed::<CsvPreview>(value),
        WorksQuery => typed::<WorksQueryArgs>(value),
        WorksGet => typed::<WorksId>(value),
        WorksCreate => typed::<WorksCreateArgs>(value),
        WorksPatch => typed::<WorksPatchArgs>(value),
        WorksTrash | WorksRestore => typed::<WorksTrashArgs>(value),
        WorksRequestReview => typed::<WorksRequestReviewArgs>(value),
        // CAD-1827: a campaign work read is the campaign alone; a save keeps
        // its explicit nulls so `null` clears instead of disappearing.
        CampaignWorkShow => typed::<CampaignId>(value),
        CalendarQuery => {
            let args: CalendarQueryArgs = serde_json::from_value(value.clone()).map_err(|_| {
                Error::rejected("screen service arguments exceed their closed shape")
            })?;
            super::app_calendar_query::parse_window(&args.from, &args.to)?;
            typed::<CalendarQueryArgs>(value)
        }
        // CAD-2402: the call takes no arguments; any key is refused.
        RoutinesList => typed::<Empty>(value),
        CampaignWorkSave => {
            let _: CampaignWorkSaveArgs = serde_json::from_value(value.clone()).map_err(|_| {
                Error::rejected("screen service arguments exceed their closed shape")
            })?;
            Ok(value.clone())
        }
        SegmentsList | ExclusionsList | SuppressionsList | ContentList | SenderBindingsList => {
            typed::<Empty>(value)
        }
        SegmentsShow => typed::<SegmentId>(value),
        SegmentsSave => typed::<SegmentSave>(value),
        ExclusionsShow => typed::<ExclusionId>(value),
        ExclusionsSave => typed::<ExclusionSave>(value),
        SuppressionsAdd => typed::<SuppressionAdd>(value),
        AudiencePreview => typed::<AudiencePreviewArgs>(value),
        AudiencePrepare => typed::<AudiencePrepareArgs>(value),
        AudienceShow => typed::<FreezeId>(value),
        ContentShow => typed::<CampaignId>(value),
        ContentSave => typed::<ContentSaveArgs>(value),
        ContentClone => typed::<ContentCloneArgs>(value),
        ContentRender => typed::<ContentRenderArgs>(value),
        ProposalsList => typed::<ProposalList>(value),
        ProposalsShow | ProposalsRender | ProposalsDiscard => typed::<ProposalId>(value),
        ProposalsApply => typed::<ProposalApply>(value),
        SenderBindingsShow => typed::<BindingId>(value),
        SenderBindingsSave => typed::<BindingSave>(value),
        ContentTestPrepare => typed::<TestPrepare>(value),
        ContentSendPrepare => typed::<SendPrepare>(value),
        SendsPrepare => typed::<SendPrepareArgs>(value),
        SendsShow => typed::<SendId>(value),
        SendsList => typed::<ProposalList>(value),
        SmtpShow | OriginShow => typed::<Empty>(value),
        WhatsappStatus | WhatsappConnectSession => typed::<Empty>(value),
        WhatsappConversationsList => typed::<WaPage>(value),
        WhatsappConversationsShow => typed::<WaConversation>(value),
        WhatsappMessages => typed::<WaMessages>(value),
        WhatsappReplyPrepare => typed::<WaReply>(value),
        WhatsappReplyStatus => typed::<WaEffect>(value),
        WhatsappTemplatesList => typed::<WaTemplates>(value),
        WhatsappTemplateShow => typed::<WaTemplate>(value),
        WhatsappTemplatePrepare => typed::<WaTemplatePrepare>(value),
        WhatsappTemplateStatus => typed::<WaEffect>(value),
        WhatsappBroadcastsList => typed::<WaPage>(value),
        WhatsappBroadcastShow | WhatsappBroadcastEstimate => typed::<WaBroadcast>(value),
        WhatsappBroadcastResults => typed::<WaResults>(value),
        WhatsappBroadcastDraft => typed::<WaDraft>(value),
        WhatsappBroadcastTestPrepare => typed::<WaTestPrepare>(value),
        WhatsappBroadcastPrepare => typed::<WaBroadcastPrepare>(value),
        ChatWhatsappOpen | WhatsappDraftShow | WhatsappDraftDiscard | WhatsappHandoffSet => {
            typed::<WaConversation>(value)
        }
        ScreenPreviewShow => typed::<PreviewShow>(value),
        ScreenPreviewClear => typed::<PreviewClear>(value),
        ScreenRoutePatch => {
            // Preserve explicit null clears and field absence separately.
            let _: RoutePatch = serde_json::from_value(value.clone())
                .map_err(|_| Error::rejected("unsupported route patch"))?;
            if value.get("replace").is_some_and(|flag| !flag.is_boolean()) {
                return Err(Error::rejected("route replace must be a boolean"));
            }
            if let Some(params) = value.get("params") {
                check_route_params(params)?;
            }
            Ok(value.clone())
        }
        _ => Err(Error::rejected(
            "operation is not an implemented non-protected screen CALL",
        )),
    }
}

/// The four value fields of a `campaign-work.save` body, exactly as the
/// caller sent them: an absent key stays absent (untouched) and an explicit
/// `null` stays a clear.
fn campaign_work_values(params: &Value) -> Value {
    let mut values = serde_json::Map::new();
    for key in ["assignee", "due_at", "status", "blocked_reason"] {
        if let Some(value) = params.get(key) {
            values.insert(key.to_string(), value.clone());
        }
    }
    Value::Object(values)
}

fn slot_args(operation: ScreenOperation, value: &Value) -> Result<Value> {
    match operation {
        ScreenOperation::RecordsCsvImport | ScreenOperation::RecordsCsvConfirm => {
            typed::<CsvImport>(value)
        }
        ScreenOperation::ContentApprove => typed::<ContentApproveArgs>(value),
        ScreenOperation::SendsApprove => typed::<SendId>(value),
        ScreenOperation::SendsResolve => typed::<ResolveArgs>(value),
        ScreenOperation::SmtpBind
        | ScreenOperation::SmtpRebind
        | ScreenOperation::SmtpRevoke
        | ScreenOperation::SmtpManage
        | ScreenOperation::OriginManage => typed::<Empty>(value),
        ScreenOperation::SmtpTestSend | ScreenOperation::ChatCampaignOpen => {
            typed::<CampaignId>(value)
        }
        ScreenOperation::ChatCampaignBrief => typed::<CampaignBrief>(value),
        ScreenOperation::WhatsappReplySend => typed::<WaReplySend>(value),
        ScreenOperation::WhatsappTemplateSend => typed::<WaTemplateSend>(value),
        ScreenOperation::WhatsappBroadcastTestSend | ScreenOperation::WhatsappBroadcastSend => {
            typed::<WaEffect>(value)
        }
        ScreenOperation::WhatsappBroadcastStop => typed::<WaBroadcast>(value),
        ScreenOperation::WhatsappHandoffRelease => typed::<WaConversation>(value),
        ScreenOperation::ChatWhatsappBrief => typed::<WaBrief>(value),
        // CAD-1662: review and export are host-confirmed SLOT operations; the
        // decode mirrors their CALL shape so slot-prepare can fix the facts.
        ScreenOperation::WorksReview => typed::<WorksReviewArgs>(value),
        ScreenOperation::WorksExport => typed::<WorksExportArgs>(value),
        _ => Err(Error::rejected("screen SLOT operation is not implemented")),
    }
}

fn native_method(operation: ScreenOperation) -> Result<&'static str> {
    use ScreenOperation::*;
    Ok(match operation {
        RecordsList => "app_record_list",
        RecordsShow => "app_record_show",
        RecordsCreate => "app_record_create",
        RecordsUpdate => "app_record_update",
        RecordsCsvPreview => "app_record_csv_preview",
        RecordsCsvImport => "app_record_csv_import",
        RecordsCsvConfirm => "app_record_csv_confirm",
        SegmentsList => "app_segment_list",
        SegmentsShow => "app_segment_show",
        SegmentsSave => "app_segment_save",
        ExclusionsList => "app_exclusion_list",
        ExclusionsShow => "app_exclusion_show",
        ExclusionsSave => "app_exclusion_save",
        SuppressionsList => "app_suppression_list",
        SuppressionsAdd => "app_suppression_add",
        AudiencePreview => "app_audience_preview",
        AudiencePrepare => "app_audience_prepare",
        AudienceShow => "app_audience_show",
        ContentList => "app_content_list",
        ContentShow => "app_content_show",
        ContentSave => "app_content_save",
        ContentClone => "app_content_clone",
        ContentRender => "app_content_render",
        ContentApprove => "app_content_approve",
        ProposalsList => "app_content_proposal_list",
        ProposalsShow => "app_content_proposal_show",
        ProposalsRender => "app_content_proposal_render",
        ProposalsApply => "app_content_proposal_apply",
        ProposalsDiscard => "app_content_proposal_discard",
        SenderBindingsList => "app_sender_binding_list",
        SenderBindingsShow => "app_sender_binding_show",
        SenderBindingsSave => "app_sender_binding_save",
        ContentTestPrepare => "app_content_test_prepare",
        ContentSendPrepare => "app_content_send_prepare",
        SendsPrepare => "crm_send_prepare",
        SendsShow => "crm_send_show",
        SendsList => "crm_send_list",
        SendsApprove => "crm_send_approve",
        SendsResolve => "crm_send_resolve",
        SmtpShow => "crm_smtp_show",
        SmtpBind => "crm_smtp_bind",
        SmtpRebind => "crm_smtp_rebind",
        SmtpRevoke => "crm_smtp_revoke",
        SmtpTestSend => "crm_smtp_test_send",
        OriginShow => "crm_send_origin_show",
        OriginManage => "crm_send_origin_set",
        WhatsappStatus => "whatsapp_status",
        WhatsappConnectSession => "whatsapp_connect_session",
        WhatsappConversationsList => "whatsapp_conversations_list",
        WhatsappConversationsShow => "whatsapp_conversations_show",
        WhatsappMessages => "whatsapp_messages",
        WhatsappReplyPrepare => "whatsapp_reply_prepare",
        WhatsappReplySend => "whatsapp_reply_send",
        WhatsappReplyStatus => "whatsapp_reply_status",
        WhatsappTemplatesList => "whatsapp_templates_list",
        WhatsappTemplateShow => "whatsapp_template_show",
        WhatsappTemplatePrepare => "whatsapp_template_prepare",
        WhatsappTemplateSend => "whatsapp_template_send",
        WhatsappTemplateStatus => "whatsapp_template_status",
        WhatsappBroadcastsList => "whatsapp_broadcasts_list",
        WhatsappBroadcastShow => "whatsapp_broadcast_show",
        WhatsappBroadcastEstimate => "whatsapp_broadcast_estimate",
        WhatsappBroadcastResults => "whatsapp_broadcast_results",
        WhatsappBroadcastDraft => "whatsapp_broadcast_draft",
        WhatsappBroadcastTestPrepare => "whatsapp_broadcast_test_prepare",
        WhatsappBroadcastTestSend => "whatsapp_broadcast_test_send",
        WhatsappBroadcastPrepare => "whatsapp_broadcast_prepare",
        WhatsappBroadcastSend => "whatsapp_broadcast_send",
        WhatsappBroadcastStop => "whatsapp_broadcast_stop",
        WhatsappHandoffSet => "whatsapp_handoff_set",
        WhatsappHandoffRelease => "whatsapp_handoff_release",
        WorksQuery => "app_works_query",
        WorksGet => "app_works_get",
        WorksCreate => "app_works_create",
        WorksPatch => "app_works_patch",
        WorksTrash => "app_works_trash",
        WorksRestore => "app_works_restore",
        WorksRequestReview => "app_works_request_review",
        WorksReview => "app_works_review",
        WorksExport => "app_works_export",
        // CAD-1827: the paired campaign-work contract's two operations.
        CampaignWorkShow => "crm_campaign_work_show",
        CampaignWorkSave => "crm_campaign_work_save",
        // CAD-2379: served by the host itself, never a daemon RPC method.
        CalendarQuery => "app_calendar_query",
        // CAD-2402: served by the host itself, never a daemon RPC method.
        RoutinesList => "app_routines_list",
        _ => {
            return Err(Error::rejected(
                "screen operation has no implemented executor",
            ))
        }
    })
}

fn sanitized_smtp(mut value: Value) -> Value {
    if let Some(binding) = value.get_mut("binding").and_then(Value::as_object_mut) {
        // Native projection remains unchanged for native clients. A frame
        // receives only sender/status/revisions, not custody discovery rows.
        binding.remove("connection");
        binding.remove("transport");
        binding.remove("install_id");
        binding.remove("context_id");
    }
    value
}

fn bounded(operation: ScreenOperation, args: &Value) -> Result<()> {
    if !args.is_object() || serde_json::to_vec(args)?.len() > operation.args_limit() {
        return Err(Error::rejected(
            "screen operation arguments exceed their byte bound",
        ));
    }
    Ok(())
}

fn response(value: Value) -> Result<Value> {
    if serde_json::to_vec(&value)?.len() > RESULT_CAP {
        return Err(Error::rejected(
            "screen service response exceeds its byte bound",
        ));
    }
    Ok(value)
}

impl Shared {
    fn screen_csv_claim(&self, proof: &ScreenServiceProof) -> Result<Option<CsvInFlight<'_>>> {
        if !matches!(
            proof.operation,
            ScreenOperation::RecordsCsvPreview
                | ScreenOperation::RecordsCsvImport
                | ScreenOperation::RecordsCsvConfirm
        ) {
            return Ok(None);
        }
        let mut live = self
            .app_screen
            .screen_service_csv
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if live.len() >= super::app_tools_rpc::TOOL_CTX_GLOBAL
            || !live.insert(proof.action_token.clone())
        {
            return Err(Error::rejected(
                "a CSV operation is already in flight for this mount",
            ));
        }
        Ok(Some(CsvInFlight {
            key: proof.action_token.clone(),
            live: &self.app_screen.screen_service_csv,
        }))
    }

    fn screen_service_proof(
        &self,
        action_token: &str,
        token: &str,
        key: &str,
        origin: &str,
        operation: ScreenOperation,
    ) -> Result<ScreenServiceProof> {
        let origin = match origin {
            "loopback" => Origin::Loopback,
            "tailnet" => Origin::Tailnet,
            "public" => Origin::Public,
            _ => {
                return Err(screen_access_denied(
                    "screen service requires classified session origin",
                ))
            }
        };
        let (session, view) = self
            .tool_session(token, key, origin)
            .ok_or_else(|| screen_access_denied("screen service requires live operator session"))?;
        // CAD-2717: classify every origin explicitly, so a new kind of
        // session must be placed here before it can be admitted at all.
        let actor = match origin {
            Origin::Loopback | Origin::Tailnet => ScreenActor::Operator,
            Origin::Public => match view.user.as_ref() {
                Some(user) if user.is_operator() => ScreenActor::Operator,
                Some(user) => ScreenActor::Member {
                    policy_actor: crate::project_policy::policy_user_actor(&user.sub),
                },
                None => ScreenActor::Member {
                    policy_actor: "service/unresolved-member".to_string(),
                },
            },
        };
        let context = self
            .tool_context_proven(action_token, &session)
            .map_err(|error| {
                screen_authority_error(error, "screen mount or session unavailable")
            })?;
        // CAD-1537: a member uses only a read-only mount, and a read-only
        // mount admits only the read allowlist — every write, SLOT
        // (prepare and confirm) and host command is refused here.
        if !matches!(actor, ScreenActor::Operator) && !context.read_only {
            return Err(screen_access_denied(
                "screen service requires operator-role public session",
            ));
        }
        if context.read_only && !operation.is_screen_read() {
            return Err(screen_access_denied(
                "a read-only screen admits only read operations",
            ));
        }
        if context.context_id.is_none() {
            return Err(screen_access_denied(
                "screen service requires active context",
            ));
        }
        Ok(ScreenServiceProof {
            action_token: action_token.to_owned(),
            public_session: (origin == Origin::Public).then(|| token.to_owned()),
            context,
            operation,
            confirmed: None,
            csv_confirmation: None,
            command_args: None,
            actor,
        })
    }

    /// Native None retains its auth/context/CAS contract, but holds the
    /// release fence through execution too: native edits must not race a
    /// screen's frozen facts and its actual executor. Screen Some adds its
    /// current action-context map entry held through the actual DB operation.
    /// Lock order: PM -> optional custody -> release -> action contexts.
    pub(super) fn screen_service_scope<R>(
        &self,
        install: &str,
        context: &str,
        prove_context: bool,
        proof: Option<&ScreenServiceProof>,
        action: impl FnOnce() -> Result<R>,
    ) -> Result<R> {
        let pm = self.pm_at(&self.pm_dir()?)?;
        if let Some(proof) = proof {
            workspace::with_runtime_snapshot(&pm, install, |bundle, files| {
                let _custody = matches!(
                    proof.operation,
                    ScreenOperation::SenderBindingsSave
                        | ScreenOperation::SendsPrepare
                        | ScreenOperation::SendsShow
                        | ScreenOperation::SendsList
                        | ScreenOperation::SendsApprove
                        | ScreenOperation::SendsResolve
                        | ScreenOperation::SmtpShow
                        | ScreenOperation::SmtpManage
                        | ScreenOperation::SmtpBind
                        | ScreenOperation::SmtpRebind
                        | ScreenOperation::SmtpRevoke
                        | ScreenOperation::SmtpTestSend
                        | ScreenOperation::OriginShow
                        | ScreenOperation::OriginManage
                )
                .then(|| {
                    self.platform_custody_lock
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                });
                let _release = self
                    .app_screen
                    .app_release_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let current = self
                    .tool_context_proven(&proof.action_token, &proof.context.session)
                    .map_err(|error| {
                        screen_authority_error(error, "screen mount or session unavailable")
                    })?;
                let mounts = self
                    .app_screen
                    .tool_contexts
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let mounted = mounts
                    .get(&proof.action_token)
                    .ok_or_else(|| screen_access_denied("screen mount retired"))?;
                if current.install_id != install
                    || current.context_id.as_deref() != Some(context)
                    || current.digest != proof.context.digest
                    || current.mount != proof.context.mount
                    || current.generation != proof.context.generation
                    || current.tag != proof.context.tag
                    || mounted.install_id != current.install_id
                    || mounted.mount != current.mount
                    || mounted.generation != current.generation
                    || mounted.session != current.session
                    || mounted.context_id != current.context_id
                    || mounted.digest != current.digest
                    || mounted.tag != current.tag
                {
                    return Err(screen_access_denied(
                        "screen service scope or current mount changed",
                    ));
                }
                let digest = required_str(bundle, "digest").map_err(|error| {
                    screen_authority_error(error, "screen installation digest unavailable")
                })?;
                if digest != current.digest
                    || self.store.app_capability_status(install, digest)?["state"] != "approved"
                {
                    return Err(screen_access_denied(
                        "screen bundle changed or approval revoked",
                    ));
                }
                let pkg = app_screen_pkg::extract(files, &current.tag).map_err(|error| {
                    screen_authority_error(error, "current screen package unavailable")
                })?;
                let manifest =
                    crate::issue::app::parse_manifest(files.get("app.md").ok_or_else(|| {
                        screen_access_denied("screen installation manifest missing")
                    })?)
                    .map_err(|error| {
                        screen_authority_error(error, "screen installation manifest unavailable")
                    })?;
                let permission = if proof.operation.is_slot() {
                    MAY_RECORDS_SLOT
                } else {
                    MAY_RECORDS_CALL
                };
                if pkg.app != manifest.app
                    || pkg.host_contract.as_deref() != Some(HOST_CONTRACT_RECORDS)
                    || !pkg.operations.contains(&proof.operation)
                    || !pkg.may.iter().any(|p| p == permission)
                {
                    return Err(screen_access_denied(
                        "screen operation is not declared by current package",
                    ));
                }
                self.store
                    .app_context_proof(install, context)
                    .map_err(|error| screen_authority_error(error, "screen context unavailable"))?;
                if proof.operation == ScreenOperation::ScreenRoutePatch {
                    let navigation = pkg
                        .navigation
                        .as_ref()
                        .ok_or_else(|| Error::rejected("screen has no navigation declaration"))?;
                    let args = proof
                        .command_args
                        .as_ref()
                        .ok_or_else(|| Error::rejected("missing route command"))?;
                    if let Some(section) = args.get("section").filter(|s| !s.is_null()) {
                        if !navigation
                            .sections
                            .iter()
                            .any(|declared| section.as_str() == Some(declared.id.as_str()))
                        {
                            return Err(Error::rejected(
                                "section is not declared by current screen",
                            ));
                        }
                    }
                }
                if let Some((args, facts)) = &proof.confirmed {
                    // A takeover cleared since the card was drawn is the same
                    // changed-facts refusal; only this exact code maps.
                    let now = match self.screen_slot_facts_locked(proof, args) {
                        Err(e) if e.code() == Some("not_taken_over") => None,
                        other => Some(other?),
                    };
                    if now.as_ref() != Some(facts) {
                        return Err(Error::conflict_coded(
                            "facts_changed",
                            "confirmation facts changed; prepare again",
                        ));
                    }
                }
                action()
            })
        } else {
            workspace::with_runtime_snapshot(&pm, install, |_, _| {
                let _release = self
                    .app_screen
                    .app_release_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if prove_context {
                    self.store.app_context_proof(install, context)?;
                }
                action()
            })
        }
    }

    pub(super) fn screen_service_method(
        proof: Option<&ScreenServiceProof>,
        method: &str,
    ) -> Result<()> {
        if let Some(proof) = proof {
            if native_method(proof.operation)? != method {
                return Err(Error::rejected("screen executor does not match operation"));
            }
        }
        Ok(())
    }

    fn screen_service_execute(
        self: &Arc<Self>,
        proof: &ScreenServiceProof,
        args: Value,
        peer_pid: u32,
    ) -> Result<Value> {
        let mut params = args;
        params["install_id"] = json!(proof.context.install_id);
        params["context_id"] = json!(proof.context.context_id);
        use ScreenOperation::*;
        if matches!(proof.operation, WorksReview | WorksExport) && proof.confirmed.is_none() {
            return Err(Error::rejected(
                "works review and export require host confirmation",
            ));
        }
        // Only native attribution consumers receive the verified public bearer;
        // each re-derives the human from its live session, never child fields.
        if matches!(
            proof.operation,
            RecordsCreate
                | RecordsUpdate
                | RecordsCsvImport
                | ContentSave
                | WorksCreate
                | WorksPatch
                | WorksTrash
                | WorksRestore
                | WorksRequestReview
                | WorksReview
                | WorksExport
                // CAD-1827: a campaign work save records who made the
                // assignment decision from the verified caller.
                | CampaignWorkSave
        ) {
            if let Some(public_session) = &proof.public_session {
                params["public_session"] = json!(public_session);
            }
        }
        if matches!(
            proof.operation,
            ScreenRoutePatch | ScreenPreviewShow | ScreenPreviewClear | SmtpManage
        ) {
            let mut command_proof = proof.clone();
            command_proof.command_args = Some(params.clone());
            return self.screen_service_scope(
                proof.install(),
                proof.context()?,
                true,
                Some(&command_proof),
                || self.screen_host_command_locked(proof, &params),
            );
        }
        if matches!(proof.operation, ChatCampaignOpen | ChatCampaignBrief) {
            return self.screen_service_scope(proof.install(), proof.context()?, true, Some(proof), || {
                self.operator_chat("screen campaign chat", peer_pid)?;
                let campaign = required_str(&params, "campaign_id")?;
                let context = proof.context()?;
                let subject = format!("campaign:{campaign}");
                self.verify_campaign_subject(proof.install(), context, &subject)?;
                let alias = self.resolve_alias("master")?;
                if proof.operation == ChatCampaignOpen {
                    // Page entry selects an existing conversation or a draft
                    // subject. It must not create one until the first send.
                    let conversation = self.store.conversation_list(&alias, proof.install())?
                        .into_iter().find(|row| !row.archived && row.context_id.as_deref() == Some(context) && row.subject.as_deref() == Some(subject.as_str()));
                    return Ok(json!({"host_command": {"operation": proof.operation, "args": {"campaign_id": campaign},
                        "conversation_id": conversation.map(|row| row.id)}}));
                }
                let shown = crate::store::app_records::RecordStore::open(&self.state_dir, proof.install())?.app_content_show(context, campaign)?;
                let name = shown["content"]["name"].as_str().unwrap_or(campaign);
                let text = format!("Draft the email for campaign {campaign} (“{name}”): {}", required_str(&params, "brief")?.trim());
                let (conversation, _) = self.store.conversation_create(&alias, proof.install(), Some(context), crate::store::ConversationKind::Subject(&subject))?;
                // Native thread validation and enqueue execute while the
                // current mount/runtime/release guard remains held. No frame
                // alias, scope, message ID, receipt or turn token is accepted.
                let message = format!("screen-{}", uuid::Uuid::new_v4().simple());
                let mut thread_params = json!({"alias": alias, "text": text,
                    "message": message, "app": {"install_id": proof.install(), "context_id": proof.context()?},
                    "conversation": conversation.id});
                if let Some(public_session) = &proof.public_session {
                    thread_params["public_session"] = json!(public_session);
                }
                let receipt = self.rpc_thread_send(&thread_params, peer_pid)?;
                Ok(json!({"host_command": {"operation": proof.operation, "args": {"campaign_id": campaign}, "conversation_id": conversation.id},
                    "receipt": {"message": receipt["message"], "queued": true}}))
            });
        }
        if matches!(
            proof.operation,
            ChatWhatsappOpen | ChatWhatsappBrief | WhatsappDraftShow | WhatsappDraftDiscard
        ) {
            let public_session = proof.public_session.clone();
            return self.screen_service_scope(
                proof.install(),
                proof.context()?,
                true,
                Some(proof),
                || {
                    self.whatsapp_copilot_screen(
                        proof.operation,
                        proof.install(),
                        proof.context()?,
                        &params,
                        public_session.as_deref(),
                        peer_pid,
                    )
                },
            );
        }
        if proof.operation == CalendarQuery {
            // The scope proof re-checks the live mount, the approved bundle
            // and that this package declares the operation. The sources are
            // gathered after it: each opens its own stores and the catalog,
            // which must not nest inside the runtime snapshot it holds.
            self.screen_service_scope(
                proof.install(),
                proof.context()?,
                true,
                Some(proof),
                || Ok(()),
            )?;
            return self.screen_calendar_query(proof, &params);
        }
        if matches!(proof.operation, WorksQuery | WorksGet) {
            // CAD-2683: the Works reads are in the read-only allowlist for the
            // operator's canvas mount. Members also hold read-only mounts and
            // the read runs as the operator, so only a verified operator
            // session is admitted (CAD-2717).
            if !proof.is_operator() {
                return Err(screen_access_denied(
                    "screen service requires operator-role public session",
                ));
            }
        }
        if proof.operation == RoutinesList {
            // CAD-2402: routines are an operator read. A member session is
            // already refused at the proof (members hold read-only mounts,
            // which admit only the read allowlist); this is the second wall,
            // and it admits only a verified operator session (CAD-2717).
            if !proof.is_operator() {
                return Err(screen_access_denied(
                    "screen service requires operator-role public session",
                ));
            }
            self.screen_service_scope(
                proof.install(),
                proof.context()?,
                true,
                Some(proof),
                || Ok(()),
            )?;
            return self.screen_routines_list();
        }
        if matches!(proof.operation, OriginShow | OriginManage) {
            params
                .as_object_mut()
                .expect("typed object")
                .remove("install_id");
            params
                .as_object_mut()
                .expect("typed object")
                .remove("context_id");
        }
        let method = native_method(proof.operation)?;
        match proof.operation {
            RecordsList | RecordsShow | RecordsCreate | RecordsUpdate | RecordsCsvPreview
            | RecordsCsvImport | RecordsCsvConfirm => {
                self.rpc_app_record_with_proof(method, &params, peer_pid, Some(proof))
            }
            SegmentsList | SegmentsShow | SegmentsSave | ExclusionsList | ExclusionsShow
            | ExclusionsSave | SuppressionsList | SuppressionsAdd | AudiencePreview
            | AudiencePrepare | AudienceShow => {
                self.rpc_app_audience_with_proof(method, &params, peer_pid, Some(proof))
            }
            SendsPrepare | SendsShow | SendsList | SendsApprove | SendsResolve | OriginShow
            | OriginManage => self.rpc_crm_send_with_proof(method, &params, peer_pid, Some(proof)),
            SmtpShow | SmtpBind | SmtpRebind | SmtpRevoke | SmtpTestSend => {
                let value = self.rpc_crm_smtp_with_proof(method, &params, peer_pid, Some(proof))?;
                Ok(sanitized_smtp(value))
            }
            op if op.is_whatsapp() => {
                self.rpc_whatsapp_with_proof(method, &params, peer_pid, Some(proof))
            }
            WorksQuery | WorksGet | WorksCreate | WorksPatch | WorksTrash | WorksRestore
            | WorksRequestReview | WorksReview | WorksExport => {
                self.rpc_app_works(method, &params, peer_pid, Some(proof))
            }
            // CAD-1827: campaign work metadata is the paired contract's own
            // scope; save is a direct CAS write, never a SLOT confirmation.
            CampaignWorkShow | CampaignWorkSave => {
                self.rpc_crm_campaign_work(method, &params, peer_pid, Some(proof))
            }
            _ => self.rpc_app_content_with_proof(method, &params, peer_pid, Some(proof)),
        }
    }
}

#[cfg(test)]
mod route_patch_params_tests {
    use super::*;

    #[test]
    fn route_patch_params_refusals() {
        let patch = |params: Value| json!({ "section": "a", "params": params });
        let many: serde_json::Map<String, Value> = (0..7)
            .map(|i| (format!("k{}", "a".repeat(i)), json!("v")))
            .collect();
        let six: serde_json::Map<String, Value> = (0..6)
            .map(|i| (format!("k{}", "a".repeat(i)), json!("v")))
            .collect();
        let long_name = "a".repeat(25);
        let ok_name = "a".repeat(24);
        let ok_value = "x".repeat(200);
        let long_value = "x".repeat(201);

        let accepted = [
            json!({ "section": "a" }),
            json!({ "section": "a", "view": "v", "record_id": "r", "segment_id": "s", "replace": true }),
            patch(json!({})),
            patch(json!({ "q": "hello world", "sort_by": "name" })),
            patch(json!({ ok_name.clone(): ok_value })),
            patch(Value::Object(six)),
        ];
        for args in &accepted {
            assert!(
                call_args(ScreenOperation::ScreenRoutePatch, args).is_ok(),
                "should accept {args}"
            );
        }

        let refused = [
            ("too many entries", patch(Value::Object(many))),
            ("uppercase name", patch(json!({ "Q": "v" }))),
            ("digit name", patch(json!({ "q1": "v" }))),
            ("dash name", patch(json!({ "a-b": "v" }))),
            ("empty name", patch(json!({ "": "v" }))),
            ("overlong name", patch(json!({ long_name: "v" }))),
            ("empty value", patch(json!({ "q": "" }))),
            ("overlong value", patch(json!({ "q": long_value }))),
            ("newline in value", patch(json!({ "q": "a\nb" }))),
            ("nul in value", patch(json!({ "q": "a\u{0}b" }))),
            ("number value", patch(json!({ "q": 1 }))),
            ("bool value", patch(json!({ "q": true }))),
            ("null value", patch(json!({ "q": null }))),
            ("object value", patch(json!({ "q": {} }))),
            ("array value", patch(json!({ "q": ["a"] }))),
            ("params array", patch(json!(["a"]))),
            ("params string", patch(json!("q=v"))),
            ("params null", patch(Value::Null)),
            ("unknown key", json!({ "section": "a", "bogus": "x" })),
        ];
        for (case, args) in &refused {
            assert!(
                call_args(ScreenOperation::ScreenRoutePatch, args).is_err(),
                "should refuse {case}: {args}"
            );
        }
    }
}
