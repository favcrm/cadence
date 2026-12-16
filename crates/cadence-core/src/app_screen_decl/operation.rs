use serde::Deserialize;

/// Closed vocabulary shared by admission and the governed service executor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, Deserialize)]
pub enum ScreenOperation {
    #[serde(rename = "records.list")]
    RecordsList,
    #[serde(rename = "records.show")]
    RecordsShow,
    #[serde(rename = "records.create")]
    RecordsCreate,
    #[serde(rename = "records.update")]
    RecordsUpdate,
    #[serde(rename = "records.csv.preview")]
    RecordsCsvPreview,
    // CAD-2263: hosted app-storage verbs. Both are CALLs (not SLOTs):
    // `records.aggregate` is a read, `records.batch` an owner-gated write.
    // Native execution of either stays unimplemented and refuses.
    #[serde(rename = "records.batch")]
    RecordsBatch,
    #[serde(rename = "records.aggregate")]
    RecordsAggregate,
    // The hosted CRM merge is a write CALL; native execution refuses it.
    #[serde(rename = "records.merge")]
    RecordsMerge,
    // Hosted Meeting Minutes drafts and owner decisions. Native does not execute this call.
    #[serde(rename = "minutes.review")]
    MinutesReview,
    // Hosted platform catalogue access; native execution remains unavailable.
    #[serde(rename = "catalog.call")]
    CatalogCall,
    #[serde(rename = "catalog.status")]
    CatalogStatus,
    #[serde(rename = "catalog.confirm")]
    CatalogConfirm,
    #[serde(rename = "records.csv.import")]
    RecordsCsvImport,
    #[serde(rename = "records.csv.confirm")]
    RecordsCsvConfirm,
    #[serde(rename = "segments.list")]
    SegmentsList,
    #[serde(rename = "segments.show")]
    SegmentsShow,
    #[serde(rename = "segments.save")]
    SegmentsSave,
    #[serde(rename = "exclusions.list")]
    ExclusionsList,
    #[serde(rename = "exclusions.show")]
    ExclusionsShow,
    #[serde(rename = "exclusions.save")]
    ExclusionsSave,
    #[serde(rename = "suppressions.list")]
    SuppressionsList,
    #[serde(rename = "suppressions.add")]
    SuppressionsAdd,
    #[serde(rename = "audience.preview")]
    AudiencePreview,
    #[serde(rename = "audience.prepare")]
    AudiencePrepare,
    #[serde(rename = "audience.show")]
    AudienceShow,
    #[serde(rename = "content.list")]
    ContentList,
    #[serde(rename = "content.show")]
    ContentShow,
    #[serde(rename = "content.save")]
    ContentSave,
    #[serde(rename = "content.clone")]
    ContentClone,
    #[serde(rename = "content.render")]
    ContentRender,
    #[serde(rename = "content.approve")]
    ContentApprove,
    #[serde(rename = "proposals.list")]
    ProposalsList,
    #[serde(rename = "proposals.show")]
    ProposalsShow,
    #[serde(rename = "proposals.render")]
    ProposalsRender,
    #[serde(rename = "proposals.apply")]
    ProposalsApply,
    #[serde(rename = "proposals.discard")]
    ProposalsDiscard,
    #[serde(rename = "sender-bindings.list")]
    SenderBindingsList,
    #[serde(rename = "sender-bindings.show")]
    SenderBindingsShow,
    #[serde(rename = "sender-bindings.save")]
    SenderBindingsSave,
    #[serde(rename = "content.test-prepare")]
    ContentTestPrepare,
    #[serde(rename = "content.send-prepare")]
    ContentSendPrepare,
    #[serde(rename = "sends.prepare")]
    SendsPrepare,
    #[serde(rename = "sends.show")]
    SendsShow,
    #[serde(rename = "sends.list")]
    SendsList,
    #[serde(rename = "sends.approve")]
    SendsApprove,
    #[serde(rename = "sends.resolve")]
    SendsResolve,
    #[serde(rename = "smtp.show")]
    SmtpShow,
    #[serde(rename = "smtp.manage")]
    SmtpManage,
    #[serde(rename = "smtp.bind")]
    SmtpBind,
    #[serde(rename = "smtp.rebind")]
    SmtpRebind,
    #[serde(rename = "smtp.revoke")]
    SmtpRevoke,
    #[serde(rename = "smtp.test-send")]
    SmtpTestSend,
    #[serde(rename = "origin.show")]
    OriginShow,
    #[serde(rename = "origin.manage")]
    OriginManage,
    #[serde(rename = "chat.campaign.open")]
    ChatCampaignOpen,
    #[serde(rename = "chat.campaign.brief")]
    ChatCampaignBrief,
    #[serde(rename = "screen.preview.show")]
    ScreenPreviewShow,
    #[serde(rename = "screen.preview.clear")]
    ScreenPreviewClear,
    #[serde(rename = "screen.route.patch")]
    ScreenRoutePatch,
    // CAD-1562: the hosted WhatsApp door (`agenticos.whatsapp-door.v1`).
    #[serde(rename = "whatsapp.status")]
    WhatsappStatus,
    #[serde(rename = "whatsapp.connect_session")]
    WhatsappConnectSession,
    #[serde(rename = "whatsapp.conversations.list")]
    WhatsappConversationsList,
    #[serde(rename = "whatsapp.conversations.show")]
    WhatsappConversationsShow,
    #[serde(rename = "whatsapp.messages")]
    WhatsappMessages,
    #[serde(rename = "whatsapp.reply.prepare")]
    WhatsappReplyPrepare,
    #[serde(rename = "whatsapp.reply.send")]
    WhatsappReplySend,
    #[serde(rename = "whatsapp.reply.status")]
    WhatsappReplyStatus,
    // CAD-1590: door v2 templates and broadcasts.
    #[serde(rename = "whatsapp.templates.list")]
    WhatsappTemplatesList,
    #[serde(rename = "whatsapp.template.show")]
    WhatsappTemplateShow,
    #[serde(rename = "whatsapp.template.prepare")]
    WhatsappTemplatePrepare,
    #[serde(rename = "whatsapp.template.send")]
    WhatsappTemplateSend,
    #[serde(rename = "whatsapp.template.status")]
    WhatsappTemplateStatus,
    #[serde(rename = "whatsapp.broadcasts.list")]
    WhatsappBroadcastsList,
    #[serde(rename = "whatsapp.broadcast.show")]
    WhatsappBroadcastShow,
    #[serde(rename = "whatsapp.broadcast.estimate")]
    WhatsappBroadcastEstimate,
    #[serde(rename = "whatsapp.broadcast.results")]
    WhatsappBroadcastResults,
    #[serde(rename = "whatsapp.broadcast.draft")]
    WhatsappBroadcastDraft,
    #[serde(rename = "whatsapp.broadcast.test.prepare")]
    WhatsappBroadcastTestPrepare,
    #[serde(rename = "whatsapp.broadcast.test.send")]
    WhatsappBroadcastTestSend,
    #[serde(rename = "whatsapp.broadcast.prepare")]
    WhatsappBroadcastPrepare,
    #[serde(rename = "whatsapp.broadcast.send")]
    WhatsappBroadcastSend,
    #[serde(rename = "whatsapp.broadcast.stop")]
    WhatsappBroadcastStop,
    // CAD-1651: takeover. Set only reduces automation (no SLOT); release
    // lets FavCRM's AI reply again, so it is a confirm SLOT.
    #[serde(rename = "whatsapp.handoff.set")]
    WhatsappHandoffSet,
    #[serde(rename = "whatsapp.handoff.release")]
    WhatsappHandoffRelease,
    // CAD-1636: the reply copilot. Not door verbs (`is_whatsapp`): the
    // host serves them itself, on a hosted daemon only.
    #[serde(rename = "chat.whatsapp.open")]
    ChatWhatsappOpen,
    #[serde(rename = "chat.whatsapp.brief")]
    ChatWhatsappBrief,
    #[serde(rename = "whatsapp.draft.show")]
    WhatsappDraftShow,
    #[serde(rename = "whatsapp.draft.discard")]
    WhatsappDraftDiscard,
    // CAD-1662: Works content. A closed CALL set plus two host-confirmed
    // SLOT operations (review decision and export receipt).
    #[serde(rename = "works.query")]
    WorksQuery,
    #[serde(rename = "works.get")]
    WorksGet,
    #[serde(rename = "works.create")]
    WorksCreate,
    #[serde(rename = "works.patch")]
    WorksPatch,
    #[serde(rename = "works.trash")]
    WorksTrash,
    #[serde(rename = "works.restore")]
    WorksRestore,
    #[serde(rename = "works.request_review")]
    WorksRequestReview,
    #[serde(rename = "works.review")]
    WorksReview,
    #[serde(rename = "works.export")]
    WorksExport,
    // CAD-1827: CRM campaign work metadata (`crm-campaign-work/v1`). The
    // show operation is a read; save is a *direct* write with revision
    // CAS and caller-derived attribution, not a host confirmation slot.
    // Neither grants approval, send or publish authority.
    #[serde(rename = "campaign-work.show")]
    CampaignWorkShow,
    #[serde(rename = "campaign-work.save")]
    CampaignWorkSave,
    // CAD-2379: one read over the workspace's dated items (posts, routine
    // slots, due dates). A CALL, never a SLOT; the host builds the reply
    // and it carries titles, instants and states only.
    #[serde(rename = "calendar.query")]
    CalendarQuery,
    // CAD-2402: the workspace's routines as names, schedules and status. An
    // operator-session CALL; deliberately not a read-only-mount operation.
    #[serde(rename = "routines.list")]
    RoutinesList,
    // CAD-2706: owner-only hosted Composio connection asset discovery; native
    // execution stays unavailable and read-only mounts never advertise it.
    #[serde(rename = "connections.assets")]
    ConnectionsAssets,
    // CAD-2734: owner-only hosted connect launch for an ad/app toolkit;
    // executes host top-level redirect without exposing URLs inside the iframe.
    #[serde(rename = "connections.connect")]
    ConnectionsConnect,
    // CAD-2751: owner-only hosted campaign + 7-day reporting import for a
    // verified connected ad account; native execution stays unavailable.
    #[serde(rename = "connections.ads.campaigns")]
    ConnectionsAdsCampaigns,
    // Owner-only hosted live ad account discovery and reporting.
    #[serde(rename = "connections.ads.report.accounts")]
    ConnectionsAdsReportAccounts,
    #[serde(rename = "connections.ads.report.read")]
    ConnectionsAdsReportRead,
    // Hosted read-only investigation handoff; native execution remains unavailable.
    #[serde(rename = "ads.investigation.start")]
    AdsInvestigationStart,
    // CAD-3134 / AOS-926: External public OAuth 2.1 + Streamable HTTP MCP screen bridge.
    #[serde(rename = "mcp.connections.list")]
    McpConnectionsList,
    #[serde(rename = "mcp.connect")]
    McpConnect,
    #[serde(rename = "mcp.call")]
    McpCall,
    #[serde(rename = "mcp.write")]
    McpWrite,
}

impl ScreenOperation {
    /// CAD-1827: an operation of the paired `crm-campaign-work/v1`
    /// contract. A package that declares one must also declare the
    /// contract in its manifest, and vice versa.
    pub fn is_campaign_work(self) -> bool {
        matches!(self, Self::CampaignWorkShow | Self::CampaignWorkSave)
    }

    pub fn is_slot(self) -> bool {
        matches!(
            self,
            Self::RecordsCsvImport
                | Self::RecordsCsvConfirm
                | Self::CatalogConfirm
                | Self::AdsInvestigationStart
                | Self::ContentApprove
                | Self::SendsApprove
                | Self::SendsResolve
                | Self::SmtpManage
                | Self::SmtpBind
                | Self::SmtpRebind
                | Self::SmtpRevoke
                | Self::SmtpTestSend
                | Self::OriginManage
                | Self::ChatCampaignOpen
                | Self::ChatCampaignBrief
                | Self::WhatsappReplySend
                | Self::WhatsappTemplateSend
                | Self::WhatsappBroadcastTestSend
                | Self::WhatsappBroadcastSend
                | Self::WhatsappBroadcastStop
                | Self::WhatsappHandoffRelease
                | Self::ChatWhatsappBrief
                | Self::WorksReview
                | Self::WorksExport
        )
    }
    /// CAD-1562: an operation of the hosted WhatsApp door.
    pub fn is_whatsapp(self) -> bool {
        matches!(
            self,
            Self::WhatsappStatus
                | Self::WhatsappConnectSession
                | Self::WhatsappConversationsList
                | Self::WhatsappConversationsShow
                | Self::WhatsappMessages
                | Self::WhatsappReplyPrepare
                | Self::WhatsappReplySend
                | Self::WhatsappReplyStatus
                | Self::WhatsappTemplatesList
                | Self::WhatsappTemplateShow
                | Self::WhatsappTemplatePrepare
                | Self::WhatsappTemplateSend
                | Self::WhatsappTemplateStatus
                | Self::WhatsappBroadcastsList
                | Self::WhatsappBroadcastShow
                | Self::WhatsappBroadcastEstimate
                | Self::WhatsappBroadcastResults
                | Self::WhatsappBroadcastDraft
                | Self::WhatsappBroadcastTestPrepare
                | Self::WhatsappBroadcastTestSend
                | Self::WhatsappBroadcastPrepare
                | Self::WhatsappBroadcastSend
                | Self::WhatsappBroadcastStop
                | Self::WhatsappHandoffSet
                | Self::WhatsappHandoffRelease
        )
    }
    /// CAD-1537: the closed allowlist a read-only screen (a member or a
    /// `--read-only` board viewer) may call. Every other operation —
    /// each write, SLOT and effectful host command — is refused for it.
    pub fn is_screen_read(self) -> bool {
        matches!(
            self,
            Self::RecordsList
                | Self::CatalogStatus
                | Self::RecordsShow
                | Self::SegmentsList
                | Self::SegmentsShow
                | Self::ExclusionsList
                | Self::ExclusionsShow
                | Self::SuppressionsList
                | Self::AudiencePreview
                | Self::ContentList
                | Self::ContentShow
                | Self::ContentRender
                | Self::ProposalsList
                | Self::ProposalsShow
                | Self::ProposalsRender
                | Self::SendsList
                | Self::SendsShow
                | Self::SmtpShow
                | Self::OriginShow
                // Presentation-only host commands: the daemon validates and
                // echoes them; the host changes its URL or inert preview.
                | Self::ScreenRoutePatch
                | Self::ScreenPreviewShow
                | Self::ScreenPreviewClear
                // CAD-1562: WhatsApp reads. The connect link and every
                // reply step stay operator-only.
                | Self::WhatsappStatus
                | Self::WhatsappConversationsList
                | Self::WhatsappConversationsShow
                | Self::WhatsappMessages
                | Self::WhatsappReplyStatus
                // CAD-1590: template and broadcast reads only; drafts,
                // prepares, sends and stop stay operator-only.
                | Self::WhatsappTemplatesList
                | Self::WhatsappTemplateShow
                | Self::WhatsappTemplateStatus
                | Self::WhatsappBroadcastsList
                | Self::WhatsappBroadcastShow
                | Self::WhatsappBroadcastEstimate
                | Self::WhatsappBroadcastResults
                // CAD-1636: members read the parked draft only.
                | Self::WhatsappDraftShow
                // CAD-1827: recorded campaign work facts are a read; the
                // work write stays operator-only.
                | Self::CampaignWorkShow
                // CAD-2379: dated summary read; titles, times and states.
                | Self::CalendarQuery
                // CAD-2481: report totals are a read; the hosted board
                // applies the same member row visibility as records.list.
                // Native still refuses to execute it.
                | Self::RecordsAggregate
                // CAD-2683: Works reads. Every other Works operation stays a
                // write (create, patch, trash, restore, request_review) or a
                // host slot (review, export) and is refused here.
                | Self::WorksQuery
                | Self::WorksGet
                // CAD-3134: external MCP read-only discovery & tool calls; connect and writes stay owner-only.
                | Self::McpConnectionsList
                | Self::McpCall
        )
    }
    pub fn args_limit(self) -> usize {
        match self {
            Self::RecordsCsvPreview | Self::RecordsCsvImport | Self::RecordsCsvConfirm => 327_680,
            Self::RecordsCreate
            | Self::RecordsUpdate
            | Self::RecordsBatch
            | Self::MinutesReview
            | Self::ContentSave
            | Self::ScreenPreviewShow
            | Self::WhatsappReplyPrepare
            | Self::WhatsappReplySend
            | Self::WhatsappTemplatePrepare
            | Self::WhatsappTemplateSend
            | Self::McpWrite => 49_152,
            // CAD-1662: a Works revision holds up to 64 KiB of content plus
            // title, tags, operations and key overhead; not widened for others.
            Self::WorksCreate | Self::WorksPatch => 81_920,
            // CAD-1590: an individual audience holds up to 1000 ids.
            Self::WhatsappBroadcastDraft => 196_608,
            _ => 16_384,
        }
    }
}
