//! CAD-500 R4 / CAD-2008: the one declaration/integrity validator for the
//! `app-screens/v1|v2` screen-package contract.
//!
//! This module is the single implementation of the screen declaration rules.
//! The native host calls [`validate_map`] with the asset bodies it holds; the
//! bounded `app.screen.integrity` operation calls [`validate_facts`] with the
//! size/sha256 facts its host computed from the exact installed bytes; the
//! additive `app.screen.asset-integrity` operation calls
//! [`validate_facts_asset_integrity`] when its host owns the operation
//! vocabulary. All three enter the same private pipeline — one grammar, one
//! bound set, one declared↔supplied comparison — so hosts cannot drift into
//! different answers for the same declaration. The app-level screen *count*
//! bound ([`MAX_SCREENS`]) is stated here too, so the native bundle scan and
//! the hosted count check agree on how many packages one app may declare.
//!
//! [`validate_map`] checks one closed JSON declaration against a
//! caller-supplied map of UTF-8 asset bodies: exact
//! contract/app/entry grammar, flat asset names against a fixed
//! extension→media mapping, declared sha256/size against the actual
//! bytes, and finite bounds at every stage — raw manifest bytes and
//! bracket depth before parsing, node count after a bounded
//! `serde_json::Value` pass, then a closed typed decode that keeps
//! duplicate JSON keys refused at every level, map-valued fields included.
//!
//! ## Shared structure, host-owned operation vocabulary
//!
//! A declaration's `operations` list carries host operation names. Two
//! admission modes share this one parser, one bound set and one
//! declared↔supplied comparison, and differ *only* in who owns that
//! vocabulary:
//!
//! * [`validate_map`] / [`validate_facts`] resolve each operation against
//!   the closed native [`ScreenOperation`] set and require the matching
//!   `records.call`/`records.slot` `may` grant. This is the native
//!   admission and the existing strict `app.screen.integrity` answer;
//!   it is unchanged.
//! * [`validate_facts_asset_integrity`] checks the same declaration,
//!   assets and `screen_count`, but treats each operation as a bounded,
//!   typed, duplicate-free *host token*: no vocabulary is consulted. Which
//!   operations a host serves, and whether each is a CALL or a host-confirmed
//!   SLOT, is that host's own closed vocabulary and its own permission
//!   classification — this crate neither knows nor infers it. Its result is
//!   the narrower [`AssetIntegrityChecked`] (the app tag only), so it can
//!   never be mistaken for an [`IntegrityCheckedScreen`] carrying a resolved
//!   operation list.
//!
//! The admission is chosen by the decoded list's type, not by a runtime flag:
//! the native paths decode [`ScreenOperation`] inside the one typed decode, so
//! the closed vocabulary is resolved by serde exactly as before and no
//! operation name is ever allocated as a string.
//!
//! Both modes prove shared structure and exact declared↔supplied bytes.
//! Neither mode grants operation permission: an admitted host token is a
//! well-formed declaration, never an authorized call or slot, and the
//! host must still apply its closed operation set and its grant checks
//! before publishing, installing or re-validating a package.
//!
//! ## What this proves — and what it does not
//!
//! A returned [`IntegrityCheckedScreen`] proves only that the
//! declaration and the supplied assets agree: every declared asset is
//! present, every supplied asset is declared, and each supplied UTF-8
//! byte length and sha256 match its declaration. With [`validate_facts`]
//! the digests are the *caller's* reported facts: the agreement is with
//! those facts, and it is the caller's job to hash the bytes it actually
//! installed. The declared provenance digests (source/SDK/toolchain) are
//! checked for *syntax* only — they are inert metadata, never recomputed
//! against anything.
//!
//! Returning the checked value grants **no** approval, source-rebuild
//! attestation, mount, execution or effect authority. Asset bodies
//! stay caller-owned inert strings: this validator does not sanitize
//! JS/CSS/SVG/JSON for execution and does not claim code safety.
//! There is no actor, endpoint, filesystem, network, environment or
//! installed-path surface here — the functions touch nothing but their
//! two arguments.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};

use schemars::JsonSchema;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::issue::valid_tag;

/// Largest raw manifest, bytes — checked before any parse.
pub const MAX_MANIFEST_BYTES: usize = 32_768;
/// Deepest `{}`/`[]` nesting — an iterative quote/escape-aware scan
/// refuses deeper manifests before serde sees them.
const MAX_DEPTH: usize = 32;
/// Most JSON nodes in the manifest — counted by an iterative walk over
/// the bounded `Value` tree.
const MAX_NODES: usize = 4_096;
/// Most assets, declared and supplied alike.
pub const MAX_ASSETS: usize = 32;
/// Most operations one declaration may list — the same bound under both
/// admission modes.
const MAX_OPERATIONS: usize = 64;
/// Longest operation token, bytes. The longest canonical host operation is
/// well under this; the cap keeps a declaration's operation list small
/// whatever vocabulary a host serves.
const MAX_OPERATION_BYTES: usize = 64;
/// Most screen packages one app may declare. The native bundle scan
/// (`app_screen_pkg::tags_in`) and the hosted `app.screen.integrity` count
/// check both read this one number, so a package set is bounded identically on
/// both hosts.
pub const MAX_SCREENS: usize = 8;
/// Most locale entries one app display/nav i18n map may declare.
pub const MAX_I18N_LOCALES: usize = 8;

/// Validates a BCP-47 locale tag (`2..=20` ASCII bytes, `^[A-Za-z]{2,3}(-[A-Za-z0-9]{2,8}){0,2}$`).
pub fn valid_locale_tag(tag: &str) -> bool {
    let bytes = tag.as_bytes();
    if !(2..=20).contains(&bytes.len()) || !bytes.is_ascii() {
        return false;
    }
    let mut parts = tag.split('-');
    let Some(lang) = parts.next() else {
        return false;
    };
    if !(2..=3).contains(&lang.len()) || !lang.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    let mut subtags = 0usize;
    for sub in parts {
        subtags += 1;
        if subtags > 2
            || !(2..=8).contains(&sub.len())
            || !sub.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return false;
        }
    }
    true
}
/// The whole-app aggregate content budget, bytes. A screen's supplied assets
/// share it, and the native installer keeps the same number: the limit is
/// stated here once and re-exported as the native app budget, so the two
/// hosts cannot disagree about the boundary.
pub const MAX_TOTAL_BYTES: u64 = 2 * 1024 * 1024;

/// The read-only contract — a mounted frame may only receive the
/// host-pushed projection (its `may` is empty).
const CONTRACT_V1: &str = "app-screens/v1";
/// CAD-1177: the action-capable contract. Identical integrity/asset
/// grammar to v1, plus an optional `host_contract` pin, a `may`
/// allowlist of bridge methods and a bounded `tools` alias→slot map.
/// A screen that does not declare them stays as read-only as v1.
const CONTRACT_V2: &str = "app-screens/v2";
/// The host contract a v2 screen may pin to call tools.
pub const HOST_CONTRACT_ACTIONS: &str = "screen-actions.v1";
/// CAD-1365: the media contract. Identical action mechanics to
/// `screen-actions.v1`, plus the separate `media.read` catalog
/// permission a media screen declares next to `tools.invoke`.
/// A screen pinning it keeps the same closed alias→slot `tools` map —
/// media rights never ride the provider-alias map.
pub const HOST_CONTRACT_MEDIA: &str = "screen-media.v1";
/// The tool bridge method a v2 `may` may list.
pub const MAY_TOOLS_INVOKE: &str = "tools.invoke";
/// CAD-1365: the workspace media-catalog read permission a
/// `screen-media.v1` screen may declare.
pub const MAY_MEDIA_READ: &str = "media.read";
/// Composer handoff for one retained library image. Media contract only.
pub const MAY_MEDIA_CHAT_ATTACH: &str = "media.chat.attach";
/// CAD-1365: the workspace media-catalog publish permission a
/// `screen-media.v1` screen may declare — the draft→published
/// metadata mutation `app_media_publish` serves. Read rights alone
/// never carry it, and no tools alias can hold it.
pub const MAY_MEDIA_PUBLISH: &str = "media.publish";
/// CAD-1962: the permission a `screen-media.v1` screen declares to copy
/// one of its own retained images into the shared workspace library.
/// Write rights: read and publish never imply it, and no tools alias can
/// hold it.
pub const MAY_MEDIA_IMPORT: &str = "media.import";
pub const HOST_CONTRACT_RECORDS: &str = "screen-records.v1";
pub const MAY_RECORDS_CALL: &str = "records.call";
pub const MAY_RECORDS_SLOT: &str = "records.slot";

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

#[derive(Clone, Debug, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenNavigation {
    pub section_query: String,
    pub default_section: String,
    pub sections: Vec<ScreenSection>,
}

#[derive(Clone, Debug, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenSectionI18n {
    pub label: String,
}

#[derive(Clone, Debug, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenSection {
    pub id: String,
    pub label: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unique_opt_section_i18n"
    )]
    pub i18n: Option<BTreeMap<String, ScreenSectionI18n>>,
}

impl ScreenNavigation {
    fn validate(&self) -> Result<()> {
        // Only app-owned keys can be declared; host authority/routing keys
        // never become a package-selected destination.
        const RESERVED: &[&str] = &[
            "app",
            "install",
            "install_id",
            "context",
            "context_id",
            "ctx",
            "actor",
            "identity",
            "auth",
            "token",
            "key",
            "session",
            "session_key",
            "origin",
            "project",
            "workspace",
            "conversation",
            "thread",
            "message",
            "view",
            "appview",
            "record",
            "record_id",
            "segment",
            "segment_id",
            "screen",
            "contract-preview",
            "nonce",
            "proof",
            "generation",
            "digest",
        ];
        let key = self.section_query.as_bytes();
        if key.is_empty()
            || key.len() > 32
            || !key[0].is_ascii_lowercase()
            || !key
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
            || RESERVED.contains(&self.section_query.as_str())
        {
            return Err(Error::rejected(
                "navigation section_query must be an app-owned query key",
            ));
        }
        if self.sections.is_empty() || self.sections.len() > 8 {
            return Err(Error::rejected("navigation requires 1..8 sections"));
        }
        let has_disallowed_ctrl = |s: &str| {
            s.chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        };
        let mut seen = HashSet::new();
        for section in &self.sections {
            if !valid_tag(&section.id)
                || !seen.insert(&section.id)
                || section.label.trim().is_empty()
                || section.label.encode_utf16().count() > 40
                || has_disallowed_ctrl(&section.label)
            {
                return Err(Error::rejected("invalid or duplicate navigation section"));
            }
            if let Some(i18n) = &section.i18n {
                if i18n.is_empty() || i18n.len() > MAX_I18N_LOCALES {
                    return Err(Error::rejected(
                        "navigation section i18n requires 1..=8 locales",
                    ));
                }
                let mut seen_locales = HashSet::new();
                for (locale, entry) in i18n {
                    if !valid_locale_tag(locale)
                        || !seen_locales.insert(locale.to_ascii_lowercase())
                        || entry.label.trim().is_empty()
                        || entry.label.encode_utf16().count() > 40
                        || has_disallowed_ctrl(&entry.label)
                    {
                        return Err(Error::rejected(
                            "invalid navigation section i18n locale or label",
                        ));
                    }
                }
            }
        }
        if !seen.contains(&self.default_section) {
            return Err(Error::rejected(
                "navigation default_section is not declared",
            ));
        }
        Ok(())
    }
}
/// Most views one screen may declare.
pub const MAX_VIEWS: usize = 20;
/// Most params one view may declare.
pub const MAX_VIEW_PARAMS: usize = 6;
/// Most values one `enum` param may list.
const MAX_VIEW_ENUM_VALUES: usize = 20;
/// Longest declared enum value and longest route/card param value, UTF-16 units.
pub const MAX_VIEW_PARAM_VALUE: usize = 200;
/// Longest view label, UTF-16 units (the `view_ref` card's `view_label` bound).
const MAX_VIEW_LABEL: usize = 60;
/// Longest label for one enum value, UTF-16 units (a navigation section label's bound).
const MAX_VIEW_OPTION_LABEL: usize = 40;
/// Longest view card localized title, UTF-16 units.
const MAX_VIEW_CARD_TITLE: usize = 60;
/// Longest view card localized subtitle, UTF-16 units.
const MAX_VIEW_CARD_SUBTITLE: usize = 160;
/// Most param fields a view card may surface.
const MAX_VIEW_CARD_FIELDS: usize = 4;
/// Most action buttons a view card may declare.
const MAX_VIEW_CARD_ACTIONS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScreenViewCardIcon {
    Mic,
    Edit,
    Upload,
    Document,
    Sparkle,
    Calendar,
    List,
    View,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenViewCardActionRun {
    OpenView,
    OpenEditable,
    AudioStart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScreenViewCardActionStyle {
    Primary,
    Secondary,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenViewCardField {
    pub param: String,
    #[serde(deserialize_with = "unique_view_card_locale_map")]
    pub label: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenViewCardAction {
    pub run: ScreenViewCardActionRun,
    #[serde(deserialize_with = "unique_view_card_locale_map")]
    pub label: BTreeMap<String, String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null_action_style"
    )]
    pub style: Option<ScreenViewCardActionStyle>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null_action_params"
    )]
    pub params: Option<BTreeMap<String, String>>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenViewCard {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null_card_icon"
    )]
    pub icon: Option<ScreenViewCardIcon>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null_card_locale_map"
    )]
    pub title: Option<BTreeMap<String, String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null_card_locale_map"
    )]
    pub subtitle: Option<BTreeMap<String, String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null_card_fields"
    )]
    pub fields: Option<Vec<ScreenViewCardField>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null_card_actions"
    )]
    pub actions: Option<Vec<ScreenViewCardAction>>,
}

/// CAD-2555: one declared app view — a named, parameterised place in a
/// screen ("Profit and loss" for a date range). A declaration only; it grants
/// nothing, and the host re-checks every route and card against it.
#[derive(Clone, Debug, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenView {
    pub id: String,
    /// Locale → label; at least one locale.
    #[serde(deserialize_with = "unique_view_label")]
    pub label: BTreeMap<String, String>,
    /// A declared navigation section.
    pub section: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "unique_view_params"
    )]
    pub params: BTreeMap<String, ScreenViewParam>,
    /// CAD-3142: optional data-only card configuration rendered on host cards and Canvas header.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null_view_card"
    )]
    pub card: Option<ScreenViewCard>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScreenViewParamType {
    Date,
    String,
    Enum,
}

#[derive(Clone, Debug, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenViewParam {
    #[serde(rename = "type")]
    pub kind: ScreenViewParamType,
    /// `enum` only: the allowed values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub required: bool,
    /// CAD-2710, `enum` only: value → locale → text the board shows in place
    /// of the humanized value. Optional per value; the values themselves do
    /// not change.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unique_option_labels"
    )]
    pub labels: Option<OptionLabelMap>,
}

/// An enum param's `labels`: value → locale → text.
pub type OptionLabelMap = BTreeMap<String, BTreeMap<String, String>>;

/// One value's locale → text map, a repeated locale refused.
struct LocaleLabels(BTreeMap<String, String>);

impl<'de> Deserialize<'de> for LocaleLabels {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        unique_btreemap(d, "option label locale").map(Self)
    }
}

/// An enum param's `labels`, a repeated value or locale refused.
struct OptionLabels(BTreeMap<String, LocaleLabels>);

impl<'de> Deserialize<'de> for OptionLabels {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        unique_btreemap(d, "option label value").map(Self)
    }
}

fn unique_option_labels<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<OptionLabelMap>, D::Error> {
    // Absent is `None` (serde `default`); a present `labels` must be an object, so `null` is refused.
    let labels = OptionLabels::deserialize(d)?;
    Ok(Some(
        labels
            .0
            .into_iter()
            .map(|(value, l)| (value, l.0))
            .collect(),
    ))
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// A route/card param name: `[a-z_]{1,24}`.
pub fn valid_view_param_name(name: &str) -> bool {
    (1..=24).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

/// A route/card param value: plain text, `1..=200` UTF-16 units, no control
/// characters. Types, dates and enums are the declaration's to check.
pub fn valid_view_param_value(value: &str) -> bool {
    let units = value.encode_utf16().count();
    (1..=MAX_VIEW_PARAM_VALUE).contains(&units)
        && !value
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

fn unique_view_label<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<BTreeMap<String, String>, D::Error> {
    unique_btreemap(d, "view label locale")
}

fn unique_view_params<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<BTreeMap<String, ScreenViewParam>, D::Error> {
    unique_btreemap(d, "view param")
}

fn unique_view_card_locale_map<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<BTreeMap<String, String>, D::Error> {
    unique_btreemap(d, "view card label locale")
}

fn non_null_view_card<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<ScreenViewCard>, D::Error> {
    ScreenViewCard::deserialize(d).map(Some)
}

fn non_null_card_icon<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<ScreenViewCardIcon>, D::Error> {
    ScreenViewCardIcon::deserialize(d).map(Some)
}

fn non_null_card_locale_map<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<BTreeMap<String, String>>, D::Error> {
    unique_btreemap(d, "view card locale").map(Some)
}

fn non_null_card_fields<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Vec<ScreenViewCardField>>, D::Error> {
    Vec::<ScreenViewCardField>::deserialize(d).map(Some)
}

fn non_null_card_actions<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Vec<ScreenViewCardAction>>, D::Error> {
    Vec::<ScreenViewCardAction>::deserialize(d).map(Some)
}

fn non_null_action_style<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<ScreenViewCardActionStyle>, D::Error> {
    ScreenViewCardActionStyle::deserialize(d).map(Some)
}

fn non_null_action_params<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<BTreeMap<String, String>>, D::Error> {
    unique_btreemap(d, "view card action param").map(Some)
}

fn is_valid_calendar_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    if !bytes[0..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    let (Ok(year), Ok(month), Ok(day)) = (
        value[0..4].parse::<u16>(),
        value[5..7].parse::<u8>(),
        value[8..10].parse::<u8>(),
    ) else {
        return false;
    };
    if !(100..=9999).contains(&year) || !(1..=12).contains(&month) {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=max_day).contains(&day)
}

fn valid_card_locale_map(texts: &BTreeMap<String, String>, max_units: usize) -> bool {
    !texts.is_empty()
        && texts.len() <= MAX_I18N_LOCALES
        && texts.iter().all(|(locale, text)| {
            valid_locale_tag(locale)
                && !text.chars().all(|c| c.is_whitespace() || c == '\u{feff}')
                && text.encode_utf16().count() <= max_units
                && !text
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        })
}

/// The declared views of one screen, validated against its navigation.
fn validate_views(views: &[ScreenView], nav: Option<&ScreenNavigation>) -> Result<()> {
    let Some(nav) = nav else {
        return Err(Error::rejected("views require navigation"));
    };
    if views.is_empty() || views.len() > MAX_VIEWS {
        return Err(Error::rejected(format!(
            "views require 1..={MAX_VIEWS} entries"
        )));
    }
    let has_disallowed_ctrl = |s: &str| {
        s.chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    };
    let mut seen = HashSet::new();
    for view in views {
        let id = view.id.as_bytes();
        if id.is_empty()
            || id.len() > 32
            || !id
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
            || !seen.insert(view.id.as_str())
        {
            return Err(Error::rejected("invalid or duplicate view id"));
        }
        if view.label.is_empty() || view.label.len() > MAX_I18N_LOCALES {
            return Err(Error::rejected("view label requires 1..=8 locales"));
        }
        for (locale, label) in &view.label {
            if !valid_locale_tag(locale)
                || label.trim().is_empty()
                || label.encode_utf16().count() > MAX_VIEW_LABEL
                || has_disallowed_ctrl(label)
            {
                return Err(Error::rejected("invalid view label locale or text"));
            }
        }
        if !nav.sections.iter().any(|s| s.id == view.section) {
            return Err(Error::rejected("view section is not declared"));
        }
        // The route's record id grammar (`[a-z0-9_-]{1,64}`).
        if let Some(record) = &view.record_id
            && (record.is_empty()
                || record.len() > 64
                || !record.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-')
                }))
        {
            return Err(Error::rejected("invalid view record_id"));
        }
        if view.params.len() > MAX_VIEW_PARAMS {
            return Err(Error::rejected(format!(
                "a view declares at most {MAX_VIEW_PARAMS} params"
            )));
        }
        for (name, param) in &view.params {
            if !valid_view_param_name(name) {
                return Err(Error::rejected("invalid view param name"));
            }
            if param.labels.is_some() && param.kind != ScreenViewParamType::Enum {
                return Err(Error::rejected("only an enum view param declares labels"));
            }
            match (param.kind, &param.values) {
                (ScreenViewParamType::Enum, Some(values)) => {
                    let mut distinct = HashSet::new();
                    if values.is_empty()
                        || values.len() > MAX_VIEW_ENUM_VALUES
                        || !values
                            .iter()
                            .all(|v| valid_view_param_value(v) && distinct.insert(v.as_str()))
                    {
                        return Err(Error::rejected("invalid view enum values"));
                    }
                    if param.labels.as_ref().is_some_and(|l| l.is_empty()) {
                        return Err(Error::rejected("invalid view enum labels"));
                    }
                    for (value, texts) in param.labels.iter().flatten() {
                        if !values.contains(value)
                            || texts.is_empty()
                            || texts.len() > MAX_I18N_LOCALES
                            || !texts.iter().all(|(locale, text)| {
                                valid_locale_tag(locale)
                                    // Blank = only Unicode White_Space or U+FEFF (`trim` keeps U+FEFF).
                                    && !text.chars().all(|c| c.is_whitespace() || c == '\u{feff}')
                                    && text.encode_utf16().count() <= MAX_VIEW_OPTION_LABEL
                                    && !has_disallowed_ctrl(text)
                            })
                        {
                            return Err(Error::rejected("invalid view enum labels"));
                        }
                    }
                }
                (ScreenViewParamType::Enum, None) => {
                    return Err(Error::rejected("an enum view param requires values"));
                }
                (_, Some(_)) => {
                    return Err(Error::rejected("only an enum view param declares values"));
                }
                (_, None) => {}
            }
        }
        if let Some(card) = &view.card {
            if card.icon.is_none()
                && card.title.is_none()
                && card.subtitle.is_none()
                && card.fields.is_none()
                && card.actions.is_none()
            {
                return Err(Error::rejected("view card cannot be empty"));
            }
            if let Some(title) = &card.title
                && !valid_card_locale_map(title, MAX_VIEW_CARD_TITLE)
            {
                return Err(Error::rejected("invalid view card title"));
            }
            if let Some(subtitle) = &card.subtitle
                && !valid_card_locale_map(subtitle, MAX_VIEW_CARD_SUBTITLE)
            {
                return Err(Error::rejected("invalid view card subtitle"));
            }
            if let Some(fields) = &card.fields {
                if fields.is_empty() || fields.len() > MAX_VIEW_CARD_FIELDS {
                    return Err(Error::rejected("invalid view card fields count"));
                }
                let mut seen_params = HashSet::new();
                for field in fields {
                    if !view.params.contains_key(&field.param)
                        || !seen_params.insert(field.param.as_str())
                        || !valid_card_locale_map(&field.label, MAX_VIEW_OPTION_LABEL)
                    {
                        return Err(Error::rejected("invalid view card field"));
                    }
                }
            }
            if let Some(actions) = &card.actions {
                if actions.is_empty() || actions.len() > MAX_VIEW_CARD_ACTIONS {
                    return Err(Error::rejected("invalid view card actions count"));
                }
                let primary_count = actions
                    .iter()
                    .filter(|a| a.style == Some(ScreenViewCardActionStyle::Primary))
                    .count();
                if primary_count > 1 {
                    return Err(Error::rejected(
                        "view card allows at most one primary action",
                    ));
                }
                for action in actions {
                    if !valid_card_locale_map(&action.label, MAX_VIEW_OPTION_LABEL) {
                        return Err(Error::rejected("invalid view card action label"));
                    }
                    if let Some(params) = &action.params {
                        if params.is_empty() {
                            return Err(Error::rejected("view card action params cannot be empty"));
                        }
                        for (name, value) in params {
                            let Some(decl) = view.params.get(name) else {
                                return Err(Error::rejected(
                                    "view card action param is not declared",
                                ));
                            };
                            if !valid_view_param_value(value) {
                                return Err(Error::rejected(
                                    "invalid view card action param value",
                                ));
                            }
                            match decl.kind {
                                ScreenViewParamType::Enum => {
                                    if !decl
                                        .values
                                        .as_ref()
                                        .is_some_and(|vals| vals.iter().any(|v| v == value))
                                    {
                                        return Err(Error::rejected(
                                            "view card action param value is not in enum",
                                        ));
                                    }
                                }
                                ScreenViewParamType::Date => {
                                    if !is_valid_calendar_date(value) {
                                        return Err(Error::rejected(
                                            "view card action date param is invalid",
                                        ));
                                    }
                                }
                                ScreenViewParamType::String => {}
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// The one entry point — pinned, and it must be a declared, supplied
/// asset.
const ENTRY: &str = "client.js";

/// CAD-1123 (operator decision Q1): the closed set of named remote image
/// origins a screen may opt into with `remote_images`. A declaration
/// names a set, never a host, so a package cannot widen the frame's
/// egress beyond what the host lists here. The browser loads these
/// directly into the frame; the daemon never fetches them.
const REMOTE_IMAGE_SETS: &[(&str, &[&str])] = &[(
    "instagram-cdn",
    &["https://*.cdninstagram.com", "https://*.fbcdn.net"],
)];

/// The CSP `img-src` sources one declared remote image set admits, or
/// `None` for a name the host does not list.
pub fn remote_image_sources(name: &str) -> Option<&'static [&'static str]> {
    REMOTE_IMAGE_SETS
        .iter()
        .find(|(set, _)| *set == name)
        .map(|(_, hosts)| *hosts)
}

/// A declaration that passed every check [`validate_map`] makes.
///
/// Carries small validated metadata only — never asset bodies and
/// never host paths. Fields are private, there is no `Deserialize`
/// and no unchecked constructor, so a value can only come out of the
/// validator. See the module docs: this value is integrity evidence,
/// not authority of any kind.
#[derive(Debug)]
pub struct IntegrityCheckedScreen {
    contract: String,
    app: String,
    entry: String,
    asset_count: usize,
    source_digest: String,
    sdk_digest: String,
    toolchain_digest: String,
    remote_images: Vec<String>,
    /// v2 only: the declared `may` methods (the closed `tools.invoke`/
    /// `media.*` set). Empty on v1 and on a v2 that declares none.
    may: Vec<String>,
    /// v2 only: the declared `host_contract` pin.
    host_contract: Option<String>,
    /// v2 only: declared logical tool alias → declared capability slot.
    /// The alias is app-owned vocabulary the frame calls; the slot is
    /// the `needs.capabilities` key it resolves through. Empty on v1.
    tools: BTreeMap<String, String>,
    /// v2 `screen-records.v1` only: the declared operations resolved
    /// against the closed native vocabulary. Always fully resolved: this
    /// value is only ever produced by the native-vocabulary admissions.
    operations: Vec<ScreenOperation>,
    navigation: Option<ScreenNavigation>,
    views: Option<Vec<ScreenView>>,
    startup: Option<Vec<String>>,
}

impl IntegrityCheckedScreen {
    /// The declared remote image sets — each a name in the host's closed
    /// list, distinct; empty unless the screen opted in.
    pub fn remote_images(&self) -> &[String] {
        &self.remote_images
    }
    /// The contract this declaration passed under (`app-screens/v1` or
    /// `app-screens/v2`).
    pub fn contract(&self) -> &str {
        &self.contract
    }
    /// The declared `may` bridge methods (v2 only; empty on v1).
    pub fn may(&self) -> &[String] {
        &self.may
    }
    /// The declared `host_contract` pin (v2 only; `None` unless the
    /// declaration named one of the host-served contracts).
    pub fn host_contract(&self) -> Option<&str> {
        self.host_contract.as_deref()
    }
    /// The declared tool alias→capability-slot map (v2 only; empty on v1).
    pub fn tools(&self) -> &BTreeMap<String, String> {
        &self.tools
    }
    /// The declared `screen-records.v1` operations, resolved against the
    /// closed native vocabulary.
    pub fn operations(&self) -> &[ScreenOperation] {
        &self.operations
    }
    pub fn navigation(&self) -> Option<&ScreenNavigation> {
        self.navigation.as_ref()
    }
    /// The declared app views (CAD-2555); `None` when the screen declares none.
    pub fn views(&self) -> Option<&[ScreenView]> {
        self.views.as_deref()
    }
    /// Explicit execution order, records-v2 only; absence keeps all leaves
    /// except the entry inert. Integrity evidence, never execution authority.
    pub fn startup(&self) -> Option<&[String]> {
        self.startup.as_deref()
    }
    /// The declared app tag (`valid_tag` grammar).
    pub fn app(&self) -> &str {
        &self.app
    }
    /// The entry asset name — always `client.js` in v1.
    pub fn entry(&self) -> &str {
        &self.entry
    }
    /// How many assets the declaration lists (1..=32).
    pub fn asset_count(&self) -> usize {
        self.asset_count
    }
    /// Declared provenance digest — syntax checked, inert; no source
    /// rebuild is recomputed or implied.
    pub fn source_digest(&self) -> &str {
        &self.source_digest
    }
    /// Declared SDK digest — syntax checked, inert.
    pub fn sdk_digest(&self) -> &str {
        &self.sdk_digest
    }
    /// Declared toolchain digest — syntax checked, inert.
    pub fn toolchain_digest(&self) -> &str {
        &self.toolchain_digest
    }
    /// Consume the value for its app tag — the only field an ABI success
    /// value carries, so the encoded result never clones it.
    pub fn into_app(self) -> String {
        self.app
    }
}

/// The proven facts of [`validate_facts_asset_integrity`] — the declared app
/// tag, and nothing else.
///
/// Deliberately *not* an [`IntegrityCheckedScreen`]. The host-owned admission
/// never resolves the declaration's `operations` against any vocabulary, so
/// there is no operation list this admission could honestly publish: handing
/// back a screen value with an empty list would read as a verified empty set.
/// A caller therefore cannot confuse the host-owned result with a native one,
/// and this value grants no operation, call, slot, install, mount, execution
/// or effect authority.
#[derive(Debug)]
pub struct AssetIntegrityChecked {
    app: String,
}

impl AssetIntegrityChecked {
    /// The declared app tag (`valid_tag` grammar) — the same value
    /// `app.screen.integrity` returns for a declaration it admits.
    pub fn app(&self) -> &str {
        &self.app
    }
    /// Consume the value for its app tag, moving the one String it holds.
    pub fn into_app(self) -> String {
        self.app
    }
}

/// The closed top-level `app-screens/v1` shape. `deny_unknown_fields`
/// refuses stray keys; serde's own duplicate-field error refuses
/// repeated ones. `may` is the optional method list — the contract
/// carries none, so only absence or `[]` passes the explicit check.
///
/// `O` is the declaration's operation-list type, and it *is* the admission:
/// the native paths instantiate [`ScreenOperation`] so serde resolves the
/// closed vocabulary during the one typed decode (no name strings, no second
/// parse, unchanged parse-time refusal of an unknown operation), while
/// [`validate_facts_asset_integrity`] instantiates `String` so a host token is
/// bounded and typed but never resolved against this build's vocabulary.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDecl<O> {
    contract: String,
    app: String,
    entry: String,
    assets: Vec<RawAsset>,
    provenance: RawProvenance,
    /// Optional; `null`, a non-array or any member refuses. v1 requires
    /// empty; v2 admits only the closed `MAY_TOOLS_INVOKE` verb.
    #[serde(default)]
    may: Vec<Value>,
    /// Optional named remote image sets (CAD-1123); each must be a host
    /// listed set, without repeats.
    #[serde(default)]
    remote_images: Vec<String>,
    /// v2 only: the host contract this screen was built against. Must be
    /// a host-served contract when present (v2 with `may`/`tools`) — an
    /// unknown or missing contract keeps the screen read-only.
    #[serde(default)]
    host_contract: Option<String>,
    /// v2 only: logical alias → capability-slot declaration. Each alias
    /// is app-owned; each slot must name a `needs.capabilities` key the
    /// installed app declares (checked at invoke, never trusted here).
    /// A repeated alias refuses: a map decode would otherwise keep only
    /// the last slot and hide the shadowed one.
    #[serde(default, deserialize_with = "unique_map")]
    tools: BTreeMap<String, String>,
    /// v2 `screen-records.v1` only; see [`DeclaredOperations`].
    #[serde(default)]
    operations: O,
    #[serde(default)]
    navigation: Option<ScreenNavigation>,
    /// CAD-2555: optional declared app views; need `navigation`.
    #[serde(default)]
    views: Option<Vec<ScreenView>>,
    #[serde(default)]
    startup: Option<Vec<String>>,
}

/// The `may` grants a declaration actually carries, reduced to the two facts
/// the native operation rule needs. Computed once while `may` is validated, so
/// the admission never re-borrows (or re-allocates) the declaration's `may`
/// list after the declaration is consumed.
#[derive(Default)]
struct MayGrants {
    records_call: bool,
    records_slot: bool,
}

/// One declaration's `operations` list under the admission its host runs.
///
/// The type of the decoded list chooses the implementation, so a host-owned
/// list can never be mistaken for a native one. The two methods match the two
/// points the declaration is needed: [`validate`](Self::validate) applies the
/// admission's operation rules where the original validator applied them —
/// before asset grammar and before any body is hashed — and
/// [`into_checked`](Self::into_checked) consumes the declaration at the end to
/// assemble only the fields that admission publishes.
trait DeclaredOperations: Sized {
    /// The published result of this admission.
    type Checked;
    /// How many operations the declaration lists.
    fn len(&self) -> usize;
    /// Whether the declaration lists none.
    fn is_empty(&self) -> bool;
    /// Apply this admission's operation rules. Borrowed: the list stays in the
    /// declaration until the result is assembled.
    fn validate(&self, grants: MayGrants) -> Result<()>;
    /// Assemble the published result, consuming the declaration so each
    /// admission moves only the fields it actually carries.
    fn into_checked(decl: RawDecl<Self>) -> Self::Checked;
}

impl DeclaredOperations for Vec<ScreenOperation> {
    type Checked = IntegrityCheckedScreen;

    fn len(&self) -> usize {
        self.as_slice().len()
    }
    fn is_empty(&self) -> bool {
        self.as_slice().is_empty()
    }
    /// The native rule, unchanged: a repeated operation or an operation whose
    /// CALL/SLOT class is not granted in `may` refuses.
    fn validate(&self, grants: MayGrants) -> Result<()> {
        let mut seen = HashSet::with_capacity(self.len());
        for operation in self {
            let granted = if operation.is_slot() {
                grants.records_slot
            } else {
                grants.records_call
            };
            if !seen.insert(*operation) || !granted {
                return Err(Error::rejected(
                    "duplicate operation or missing records permission",
                ));
            }
        }
        Ok(())
    }
    /// Moves the already-validated list and the rest of the metadata straight
    /// into the result — no clone, no per-operation allocation.
    fn into_checked(decl: RawDecl<Self>) -> IntegrityCheckedScreen {
        IntegrityCheckedScreen {
            contract: decl.contract,
            asset_count: decl.assets.len(),
            app: decl.app,
            entry: decl.entry,
            source_digest: decl.provenance.source_digest,
            sdk_digest: decl.provenance.sdk_digest,
            toolchain_digest: decl.provenance.toolchain_digest,
            remote_images: decl.remote_images,
            may: decl
                .may
                .into_iter()
                .filter_map(|value| match value {
                    Value::String(value) => Some(value),
                    _ => None,
                })
                .collect(),
            host_contract: decl.host_contract,
            tools: decl.tools,
            operations: decl.operations,
            navigation: decl.navigation,
            views: decl.views,
            startup: decl.startup,
        }
    }
}

impl DeclaredOperations for Vec<String> {
    type Checked = AssetIntegrityChecked;

    fn len(&self) -> usize {
        self.as_slice().len()
    }
    fn is_empty(&self) -> bool {
        self.as_slice().is_empty()
    }
    /// The host-owned rule: bounded, typed and duplicate-free tokens only. No
    /// grant or membership check exists here to run — the caller applies its
    /// own closed operation set and its own CALL/SLOT classification.
    fn validate(&self, _grants: MayGrants) -> Result<()> {
        let mut seen: HashSet<&str> = HashSet::with_capacity(self.len());
        for name in self {
            if !seen.insert(name.as_str()) {
                return Err(Error::rejected(format!(
                    "operation {name:?} is declared twice"
                )));
            }
            check_host_operation(name)?;
        }
        Ok(())
    }
    /// Only the app tag is moved out; nothing else is assembled.
    fn into_checked(decl: RawDecl<Self>) -> AssetIntegrityChecked {
        AssetIntegrityChecked { app: decl.app }
    }
}

/// One declared asset member — closed, all four fields required.
/// `size: u64` makes negative/float/string/null refuse through serde
/// typing alone.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAsset {
    name: String,
    media_type: String,
    sha256: String,
    size: u64,
}

/// Declared provenance — required, closed, digest *syntax* only.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProvenance {
    source_digest: String,
    sdk_digest: String,
    toolchain_digest: String,
}

/// One supplied asset as a host *reports* it: the exact byte length of the
/// installed UTF-8 body and the `sha256:<64 lowercase hex>` digest the host
/// computed over those same bytes.
///
/// The validator compares a declaration against these facts and never sees
/// the bytes, so the agreement it proves is with the caller's report. A
/// caller that has not hashed the exact bytes it installed has proved only
/// self-consistency, not package integrity.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScreenAssetFact {
    /// Exact UTF-8 byte length of the supplied body.
    pub size: u64,
    /// The body's `sha256:<64 lowercase hex>` digest.
    pub sha256: String,
}

/// The supplied side of one declaration↔supplied comparison, borrowed.
///
/// Only lengths are read while the bound stage runs; a digest is produced
/// only after the declaration's own grammar, size and digest syntax already
/// agreed, so a declaration that is invalid for any other reason never
/// causes a body to be hashed.
trait Supplied {
    /// How many assets were supplied.
    fn count(&self) -> usize;
    /// Every supplied name with its byte length, borrowed from the caller.
    fn lengths(&self) -> impl Iterator<Item = (&str, u64)>;
    /// The byte length supplied for `name`, or `None` when it is absent.
    fn length(&self, name: &str) -> Option<u64>;
    /// The `sha256:<64 lowercase hex>` digest of the supplied bytes for
    /// `name`: computed on demand from a body, quoted from a fact.
    fn sha256(&self, name: &str) -> Option<Cow<'_, str>>;
}

/// Asset bodies the caller holds: the digest is computed from the bytes.
struct SuppliedBodies<'a>(&'a BTreeMap<String, String>);

impl Supplied for SuppliedBodies<'_> {
    fn count(&self) -> usize {
        self.0.len()
    }
    fn lengths(&self) -> impl Iterator<Item = (&str, u64)> {
        self.0
            .iter()
            .map(|(name, body)| (name.as_str(), body.len() as u64))
    }
    fn length(&self, name: &str) -> Option<u64> {
        self.0.get(name).map(|body| body.len() as u64)
    }
    fn sha256(&self, name: &str) -> Option<Cow<'_, str>> {
        self.0
            .get(name)
            .map(|body| Cow::Owned(format!("sha256:{:x}", Sha256::digest(body.as_bytes()))))
    }
}

/// Host-reported facts: no bytes, so nothing is hashed here at all.
struct SuppliedFacts<'a>(&'a BTreeMap<String, ScreenAssetFact>);

impl Supplied for SuppliedFacts<'_> {
    fn count(&self) -> usize {
        self.0.len()
    }
    fn lengths(&self) -> impl Iterator<Item = (&str, u64)> {
        self.0.iter().map(|(name, fact)| (name.as_str(), fact.size))
    }
    fn length(&self, name: &str) -> Option<u64> {
        self.0.get(name).map(|fact| fact.size)
    }
    fn sha256(&self, name: &str) -> Option<Cow<'_, str>> {
        self.0
            .get(name)
            .map(|fact| Cow::Borrowed(fact.sha256.as_str()))
    }
}

/// Validate one declaration against caller-supplied UTF-8 asset bodies.
///
/// `manifest` is the raw JSON text (a separate argument — never an
/// asset-map member). `assets` maps flat asset names to bodies; it is
/// borrowed read-only and is identical on success and on refusal.
///
/// Check order is part of the contract: supplied count/size bounds,
/// raw manifest byte cap and bracket depth before any parse; a
/// bounded `Value` pass only to enforce the node budget; then the
/// closed typed decode of the *original* raw text (so duplicate JSON
/// fields still refuse — a `Value` map would hide them); then the
/// grammar and the declared↔supplied integrity match. Resource bounds
/// precede body hashing; integrity refusals can occur while comparing bodies.
pub fn validate_map(
    manifest: &str,
    assets: &BTreeMap<String, String>,
) -> Result<IntegrityCheckedScreen> {
    validate_with::<_, Vec<ScreenOperation>>(manifest, &SuppliedBodies(assets))
}

/// Validate one declaration against host-reported facts for the exact bytes
/// that host installed — the same pipeline [`validate_map`] runs, with the
/// digests quoted from the caller instead of computed from bodies.
///
/// Nothing is hashed here: the facts are the whole supplied side. See
/// [`ScreenAssetFact`] for what the agreement does and does not prove.
pub fn validate_facts(
    manifest: &str,
    facts: &BTreeMap<String, ScreenAssetFact>,
) -> Result<IntegrityCheckedScreen> {
    validate_with::<_, Vec<ScreenOperation>>(manifest, &SuppliedFacts(facts))
}

/// Validate one declaration against host-reported facts under the
/// **host-owned operation admission** — the shared body-integrity half of
/// `app.screen.asset-integrity`.
///
/// It runs the identical pipeline as [`validate_facts`]: same byte, depth,
/// node, asset, grammar, `may`/`tools`/navigation/startup and
/// declared↔supplied checks, so a malformed declaration, a duplicated JSON
/// field or operation, a wrong size or digest refuses exactly as before. The
/// single difference is the `operations` list: each name must be a bounded,
/// typed, duplicate-free host token, but the core does **not** resolve it
/// against [`ScreenOperation`] and does **not** require a `records.call` or
/// `records.slot` grant, because which operations a host serves and how it
/// classifies them is that host's own closed vocabulary.
///
/// The result is the narrower [`AssetIntegrityChecked`] — the proven app tag
/// only, moved out of the decoded declaration. No screen metadata is
/// assembled: the host path never builds a `may` list or any other field it
/// would immediately drop. The value cannot be passed off as an
/// [`IntegrityCheckedScreen`], so an operation set this crate never resolved
/// can never read as a verified one. It authorizes nothing: a host that
/// admits a package must still check each token against its own operation set
/// and its own permission classification at every publication, install and
/// revalidation entry point.
pub fn validate_facts_asset_integrity(
    manifest: &str,
    facts: &BTreeMap<String, ScreenAssetFact>,
) -> Result<AssetIntegrityChecked> {
    validate_with::<_, Vec<String>>(manifest, &SuppliedFacts(facts))
}

/// The one pipeline every entry point runs: one bound set, one grammar, one
/// declared↔supplied comparison.
///
/// `O` selects the operation admission at compile time: [`ScreenOperation`]
/// resolves the closed native vocabulary inside the typed decode, `String`
/// leaves a host token unresolved. `O::Checked` is that admission's own
/// result, assembled by moving only the fields it publishes — the native path
/// keeps every screen field, the host path keeps the app tag.
fn validate_with<S, O>(manifest: &str, supplied: &S) -> Result<O::Checked>
where
    S: Supplied,
    O: DeclaredOperations,
    for<'de> O: Deserialize<'de> + Default,
{
    // Supplied-side bounds first — before anything copies, parses or hashes a
    // byte. Only lengths are read.
    check_supplied_bounds(supplied)?;

    // Raw byte cap and bracket depth before serde touches the text.
    if manifest.len() > MAX_MANIFEST_BYTES {
        return Err(Error::rejected(format!(
            "manifest is {} bytes — at most {MAX_MANIFEST_BYTES}",
            manifest.len()
        )));
    }
    check_depth(manifest)?;

    // The bounded `Value` parse exists only for the node budget — it
    // decides nothing about validity (malformed input still refuses
    // here) and never feeds semantics.
    let value: Value = serde_json::from_str(manifest)
        .map_err(|e| Error::rejected(format!("manifest is not valid JSON: {e}")))?;
    check_nodes(&value)?;

    // The closed typed decode reads the ORIGINAL raw text so duplicate
    // fields at every struct level refuse; a `Value` map would hide them.
    // The one map-valued field (`tools`) carries its own duplicate-key guard.
    // For the native admission the operation vocabulary is resolved here, by
    // serde, exactly as before.
    let decl: RawDecl<O> = serde_json::from_str(manifest)
        .map_err(|e| Error::rejected(format!("manifest declaration: {e}")))?;

    // Preserve the exact old v1/screen-actions schema floors: even empty
    // new fields are records-contract-only, not a silent old-schema widening.
    if decl.host_contract.as_deref() != Some(HOST_CONTRACT_RECORDS)
        && value.as_object().is_some_and(|fields| {
            ["operations", "navigation", "views"]
                .iter()
                .any(|key| fields.contains_key(*key))
        })
    {
        return Err(Error::rejected(
            "operations/navigation/views require screen-records.v1",
        ));
    }
    if value.get("startup").is_some() && decl.startup.is_none() {
        return Err(Error::rejected("startup must be a non-null array"));
    }
    check_declaration(decl, supplied)
}

/// Supplied-side bounds: count, then each length, then the aggregate — all
/// before a single byte is parsed or hashed.
fn check_supplied_bounds<S: Supplied>(supplied: &S) -> Result<()> {
    let count = supplied.count();
    if count > MAX_ASSETS {
        return Err(Error::rejected(format!(
            "{count} supplied assets — at most {MAX_ASSETS}"
        )));
    }
    let mut total_bytes = 0u64;
    for (name, len) in supplied.lengths() {
        if len > MAX_TOTAL_BYTES {
            return Err(Error::rejected(format!(
                "asset {name:?} body is {len} bytes — at most {MAX_TOTAL_BYTES}"
            )));
        }
        // At most `MAX_ASSETS` lengths, each already bounded: no overflow.
        total_bytes += len;
    }
    if total_bytes > MAX_TOTAL_BYTES {
        return Err(Error::rejected(format!(
            "asset bodies total {total_bytes} bytes — at most {MAX_TOTAL_BYTES}"
        )));
    }
    Ok(())
}

/// Iterative, quote/escape-aware bracket scan: refuse `{}`/`[]`
/// nesting deeper than [`MAX_DEPTH`] before serde parses. String
/// contents — escaped quotes and literal brackets included — never
/// count as structure. Malformedness stays serde's job; this only
/// bounds the one thing serde's recursive descent must be shielded
/// from.
fn check_depth(raw: &str) -> Result<()> {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    // `"`, `\` and the brackets are all single bytes <0x80, so a byte
    // walk cannot split a UTF-8 sequence.
    for &b in raw.as_bytes() {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' | b'[' => {
                depth += 1;
                if depth > MAX_DEPTH {
                    return Err(Error::rejected(format!(
                        "manifest nesting exceeds depth {MAX_DEPTH}"
                    )));
                }
            }
            // A closer without an opener is malformed, not deep — serde
            // refuses it; the saturating_sub keeps the scan panic-free.
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    Ok(())
}

/// Post-parse node budget: an iterative walk (heap stack, never
/// recursion) counting every `Value` — each scalar, each array
/// element, each object member's value, and each container once.
fn check_nodes(value: &Value) -> Result<()> {
    let mut nodes = 0usize;
    let mut stack = vec![value];
    while let Some(v) = stack.pop() {
        nodes += 1;
        if nodes > MAX_NODES {
            return Err(Error::rejected(format!(
                "manifest exceeds {MAX_NODES} JSON nodes"
            )));
        }
        match v {
            Value::Array(items) => {
                if nodes + stack.len() + items.len() > MAX_NODES {
                    return Err(Error::rejected("manifest exceeds JSON node budget"));
                }
                stack.extend(items.iter());
            }
            Value::Object(map) => {
                if nodes + stack.len() + map.len() > MAX_NODES {
                    return Err(Error::rejected("manifest exceeds JSON node budget"));
                }
                stack.extend(map.values());
            }
            _ => {}
        }
    }
    Ok(())
}

/// The closed grammar beyond serde's structural decode: exact
/// contract/app/entry, an effectively empty `may`, at most
/// [`MAX_ASSETS`] uniquely-named assets each carrying the pinned
/// `client.js` entry, name/media/digest grammar per member, and
/// provenance digest syntax.
/// A v2 logical alias grammar: `word` or dotted `word.word`, each word
/// lowercase-alnum starting with a letter (e.g. `instagram.read`,
/// `image.generate`). Bounded, never a provider/tool/account/route name.
fn valid_tool_alias(alias: &str) -> bool {
    if alias.is_empty() || alias.len() > 64 {
        return false;
    }
    alias.split('.').all(|word| {
        !word.is_empty()
            && word.len() <= 32
            && word.as_bytes()[0].is_ascii_lowercase()
            && word
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

/// A host-owned operation token: 1..=64 bytes of printable, non-blank ASCII.
///
/// This is the *bound and type* half only — the three properties the shared
/// contract keeps for a host token: bounded, typed (a JSON string) and
/// duplicate-free (checked by the caller loop). It deliberately does **not**
/// impose a vocabulary grammar: which operations a host serves, and whether
/// each is a CALL or a host-confirmed SLOT, is the caller's closed set and
/// classification, and a core-side grammar would only re-block a legitimate
/// host name. No asset byte is compared for a token this bound refuses.
fn check_host_operation(name: &str) -> Result<()> {
    let shaped = (1..=MAX_OPERATION_BYTES).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_graphic());
    if !shaped {
        return Err(Error::rejected(format!(
            "operation {name:?} — 1 to {MAX_OPERATION_BYTES} printable ASCII bytes"
        )));
    }
    Ok(())
}

/// The grammar and declared↔supplied match for one decoded declaration,
/// consumed so the admission can assemble its own result from moved fields.
fn check_declaration<S, O>(decl: RawDecl<O>, supplied: &S) -> Result<O::Checked>
where
    S: Supplied,
    O: DeclaredOperations,
{
    let is_v2 = match decl.contract.as_str() {
        c if c == CONTRACT_V1 => false,
        c if c == CONTRACT_V2 => true,
        other => {
            return Err(Error::rejected(format!(
                "contract {other:?} — the only accepted contracts are \
                 {CONTRACT_V1:?} and {CONTRACT_V2:?}",
            )));
        }
    };
    if !valid_tag(&decl.app) {
        return Err(Error::rejected(format!(
            "app {:?} — 1-32 lowercase letters, digits or hyphens, not starting with a hyphen",
            decl.app
        )));
    }
    if decl.entry != ENTRY {
        return Err(Error::rejected(format!(
            "entry {:?} — the only entry is {ENTRY:?}",
            decl.entry
        )));
    }
    // `may` is a string allowlist of bridge methods. v1 admits none;
    // v2 admits only the closed set, each a string, no repeats. A
    // non-string member or a method outside the set refuses (fail closed).
    // The `media.*` permissions exist only under `screen-media.v1` — an
    // actions-contract screen cannot smuggle catalog rights in `may`.
    // `media.read` and `media.publish` are the granted media members;
    // publish is a separate declaration — read never implies mutation.
    let media_contract = decl.host_contract.as_deref() == Some(HOST_CONTRACT_MEDIA);
    // Scoped so the duplicate-detection set's borrow of `decl.may` ends before
    // the declaration is consumed by its admission.
    let grants = {
        let mut may_seen = HashSet::new();
        let mut grants = MayGrants::default();
        for member in &decl.may {
            let Some(name) = member.as_str() else {
                return Err(Error::rejected("`may` members are strings"));
            };
            let records = decl.host_contract.as_deref() == Some(HOST_CONTRACT_RECORDS);
            let granted = is_v2
                && if records {
                    matches!(name, MAY_RECORDS_CALL | MAY_RECORDS_SLOT)
                } else {
                    name == MAY_TOOLS_INVOKE
                        || (media_contract
                            && matches!(
                                name,
                                MAY_MEDIA_READ
                                    | MAY_MEDIA_PUBLISH
                                    | MAY_MEDIA_IMPORT
                                    | MAY_MEDIA_CHAT_ATTACH
                            ))
                };
            if !granted {
                return Err(Error::rejected(format!(
                    "`may` method {name:?} is not a method this contract grants"
                )));
            }
            if !may_seen.insert(name) {
                return Err(Error::rejected(format!(
                    "`may` method {name:?} is declared twice"
                )));
            }
            grants.records_call |= name == MAY_RECORDS_CALL;
            grants.records_slot |= name == MAY_RECORDS_SLOT;
        }
        grants
    };
    // `host_contract`/`tools` are v2-only action declarations. Declaring
    // either under v1 refuses — a v1 screen stays read-only and cannot
    // smuggle a contract it was not reviewed against.
    if !is_v2
        && (decl.host_contract.is_some()
            || !decl.tools.is_empty()
            || !decl.operations.is_empty()
            || decl.navigation.is_some())
    {
        return Err(Error::rejected(
            "host_contract and tools require contract app-screens/v2",
        ));
    }
    if let Some(host) = &decl.host_contract
        && host != HOST_CONTRACT_ACTIONS
        && host != HOST_CONTRACT_MEDIA
        && host != HOST_CONTRACT_RECORDS
    {
        return Err(Error::rejected(format!(
            "host_contract {host:?} — the only served contracts are \
                 {HOST_CONTRACT_ACTIONS:?}, {HOST_CONTRACT_MEDIA:?} and {HOST_CONTRACT_RECORDS:?}",
        )));
    }
    // A screen that declares tools or a may-method must pin the host
    // contract it was built against; the pin alone grants nothing.
    if (!decl.tools.is_empty() || !decl.may.is_empty()) && decl.host_contract.is_none() {
        return Err(Error::rejected(
            "a screen declaring may/tools must pin host_contract",
        ));
    }
    // Contract-level operation rules and the admission's own operation rules
    // run here, before `tools`/`remote_images`/asset grammar and before
    // `check_assets` — so a declaration already known invalid is refused
    // before any supplied body is compared (or hashed). Result assembly
    // happens at the end, from the moved declaration.
    if decl.host_contract.as_deref() == Some(HOST_CONTRACT_RECORDS) {
        if !decl.tools.is_empty() || decl.operations.len() > MAX_OPERATIONS {
            return Err(Error::rejected(format!(
                "records screens require empty tools and at most {MAX_OPERATIONS} operations"
            )));
        }
        decl.operations.validate(grants)?;
        if let Some(nav) = &decl.navigation {
            nav.validate()?;
        }
        if let Some(views) = &decl.views {
            validate_views(views, decl.navigation.as_ref())?;
        }
    } else if !decl.operations.is_empty() || decl.navigation.is_some() || decl.views.is_some() {
        return Err(Error::rejected(
            "operations/navigation/views require screen-records.v1",
        ));
    }
    // `tools` is a bounded alias→slot map (≤8, matching the app
    // capability-slot ceiling). Each alias is closed grammar; each slot
    // is a tag grammar capability key. The actual slot existence is
    // proven at invoke against the installed app — here we only prove
    // the declaration is well-formed and bounded.
    if decl.tools.len() > 8 {
        return Err(Error::rejected(format!(
            "{} declared tools — at most 8",
            decl.tools.len()
        )));
    }
    for (alias, slot) in &decl.tools {
        if !valid_tool_alias(alias) {
            return Err(Error::rejected(format!(
                "tool alias {alias:?} — lowercase words joined by dots"
            )));
        }
        if !valid_tag(slot) {
            return Err(Error::rejected(format!(
                "tool {alias:?} slot {slot:?} — must name a capability slot"
            )));
        }
    }
    let mut sets = HashSet::new();
    for name in &decl.remote_images {
        if remote_image_sources(name).is_none() {
            return Err(Error::rejected(format!(
                "remote_images {name:?} — not a host-listed image set"
            )));
        }
        if !sets.insert(name.as_str()) {
            return Err(Error::rejected(format!(
                "remote_images {name:?} is declared twice"
            )));
        }
    }
    if decl.assets.is_empty() {
        return Err(Error::rejected(format!(
            "at least the {ENTRY:?} entry asset must be declared"
        )));
    }
    if decl.assets.len() > MAX_ASSETS {
        return Err(Error::rejected(format!(
            "{} declared assets — at most {MAX_ASSETS}",
            decl.assets.len()
        )));
    }
    let mut names = HashSet::with_capacity(decl.assets.len());
    let mut entry_declared = false;
    for asset in &decl.assets {
        check_asset_name(&asset.name)?;
        check_media(&asset.name, &asset.media_type)?;
        check_digest(&asset.sha256, "asset sha256")?;
        let bound = MAX_TOTAL_BYTES;
        if asset.size > bound {
            return Err(Error::rejected(format!(
                "asset {:?} declares {} bytes — at most {bound}",
                asset.name, asset.size
            )));
        }
        if !names.insert(asset.name.as_str()) {
            return Err(Error::rejected(format!(
                "asset {:?} is declared twice",
                asset.name
            )));
        }
        entry_declared |= asset.name == ENTRY;
    }
    if !entry_declared {
        return Err(Error::rejected(format!(
            "entry {ENTRY:?} must be one of the declared assets"
        )));
    }
    if let Some(startup) = &decl.startup {
        if !is_v2 || decl.host_contract.as_deref() != Some(HOST_CONTRACT_RECORDS) {
            return Err(Error::rejected(
                "startup requires app-screens/v2 and screen-records.v1",
            ));
        }
        if !(2..=MAX_ASSETS).contains(&startup.len())
            || startup.last().map(String::as_str) != Some(ENTRY)
        {
            return Err(Error::rejected(
                "startup requires 2..32 scripts with client.js last",
            ));
        }
        let scripts: HashSet<&str> = decl
            .assets
            .iter()
            .filter(|asset| asset.media_type == "text/javascript")
            .map(|asset| asset.name.as_str())
            .collect();
        let mut ordered = HashSet::new();
        for name in startup {
            if !scripts.contains(name.as_str()) || !ordered.insert(name.as_str()) {
                return Err(Error::rejected(
                    "startup members must be distinct declared JavaScript leaves",
                ));
            }
        }
        if ordered != scripts {
            return Err(Error::rejected(
                "startup must list every declared JavaScript leaf",
            ));
        }
    }
    // Provenance is declared syntax — checked for shape, never
    // recomputed against a rebuild.
    check_digest(&decl.provenance.source_digest, "provenance.source_digest")?;
    check_digest(&decl.provenance.sdk_digest, "provenance.sdk_digest")?;
    check_digest(
        &decl.provenance.toolchain_digest,
        "provenance.toolchain_digest",
    )?;
    check_assets(&decl.assets, supplied)?;
    Ok(O::into_checked(decl))
}

/// A flat leaf `<stem>.<ext>`: the stem is `valid_tag` (which
/// already forbids slash, backslash, percent, control, non-ASCII and
/// dot-containing stems) and the single final extension is one of the
/// mapped four.
fn check_asset_name(name: &str) -> Result<()> {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return Err(Error::rejected(format!(
            "asset name {name:?} — expected a flat <name>.<ext> leaf"
        )));
    };
    if !matches!(ext, "js" | "css" | "svg" | "json") {
        return Err(Error::rejected(format!(
            "asset name {name:?} — the only extensions are js, css, svg, json"
        )));
    }
    if !valid_tag(stem) {
        return Err(Error::rejected(format!(
            "asset name {name:?} — the stem must be a 1-32 char tag (lowercase, digits, hyphens)"
        )));
    }
    Ok(())
}

/// The fixed extension→media mapping; `client.js` therefore must be
/// JavaScript media.
fn check_media(name: &str, media_type: &str) -> Result<()> {
    let ext = name.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    let want = match ext {
        "js" => "text/javascript",
        "css" => "text/css",
        "svg" => "image/svg+xml",
        "json" => "application/json",
        _ => {
            return Err(Error::rejected(format!(
                "asset name {name:?} has no mapped media type"
            )));
        }
    };
    if media_type != want {
        return Err(Error::rejected(format!(
            "asset {name:?} declares media_type {media_type:?} — {want:?} is required"
        )));
    }
    Ok(())
}

/// `sha256:` plus exactly 64 lowercase hex digits — the only digest
/// syntax anywhere in the declaration.
fn check_digest(digest: &str, what: &str) -> Result<()> {
    let Some(hex) = digest.strip_prefix("sha256:") else {
        return Err(Error::rejected(format!(
            "{what} {digest:?} — expected sha256:<64 lowercase hex>"
        )));
    };
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Error::rejected(format!(
            "{what} {digest:?} — expected sha256:<64 lowercase hex>"
        )));
    }
    Ok(())
}

/// The declared↔supplied match: every declared asset is supplied with exactly
/// the declared UTF-8 byte length and sha256, and every supplied name is
/// declared — no undeclared asset passes. The digest is compared last, so a
/// declaration that is invalid for any other reason never hashes a body.
fn check_assets<S: Supplied>(assets: &[RawAsset], supplied: &S) -> Result<()> {
    for asset in assets {
        let Some(len) = supplied.length(&asset.name) else {
            return Err(Error::rejected(format!(
                "declared asset {:?} is not supplied",
                asset.name
            )));
        };
        if asset.size != len {
            return Err(Error::rejected(format!(
                "asset {:?} declares {} bytes — the body is {len}",
                asset.name, asset.size
            )));
        }
        let Some(actual) = supplied.sha256(&asset.name) else {
            return Err(Error::rejected(format!(
                "declared asset {:?} is not supplied",
                asset.name
            )));
        };
        if asset.sha256.as_str() != &*actual {
            return Err(Error::rejected(format!(
                "asset {:?} sha256 does not match its body",
                asset.name
            )));
        }
    }
    let declared: HashSet<&str> = assets.iter().map(|a| a.name.as_str()).collect();
    for (name, _) in supplied.lengths() {
        if !declared.contains(name) {
            return Err(Error::rejected(format!(
                "supplied asset {name:?} is not declared"
            )));
        }
    }
    Ok(())
}

fn unique_btreemap<'de, D, V>(
    deserializer: D,
    kind: &'static str,
) -> std::result::Result<BTreeMap<String, V>, D::Error>
where
    D: Deserializer<'de>,
    V: Deserialize<'de>,
{
    struct UniqueMap<V>(std::marker::PhantomData<V>, &'static str);
    impl<'de, V: Deserialize<'de>> Visitor<'de> for UniqueMap<V> {
        type Value = BTreeMap<String, V>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a map without a repeated key")
        }
        fn visit_map<A: MapAccess<'de>>(
            self,
            mut map: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some(key) = map.next_key::<String>()? {
                if out.contains_key(&key) {
                    return Err(serde::de::Error::custom(format!(
                        "{} {key:?} is declared twice",
                        self.1
                    )));
                }
                out.insert(key, map.next_value::<V>()?);
            }
            Ok(out)
        }
    }
    deserializer.deserialize_map(UniqueMap(std::marker::PhantomData, kind))
}

/// A string→string map that refuses a repeated key. serde's map decoding keeps
/// the last value for a repeated key, so a declaration could otherwise hide a
/// shadowed tool slot behind one. Every other object in a declaration is a
/// closed struct, whose derived decode already refuses a repeated field.
fn unique_map<'de, D>(deserializer: D) -> std::result::Result<BTreeMap<String, String>, D::Error>
where
    D: Deserializer<'de>,
{
    unique_btreemap(deserializer, "tool alias")
}

fn unique_opt_section_i18n<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<BTreeMap<String, ScreenSectionI18n>>, D::Error>
where
    D: Deserializer<'de>,
{
    struct W(BTreeMap<String, ScreenSectionI18n>);
    impl<'de> Deserialize<'de> for W {
        fn deserialize<D2: Deserializer<'de>>(d: D2) -> std::result::Result<Self, D2::Error> {
            unique_btreemap(d, "i18n locale").map(Self)
        }
    }
    Option::<W>::deserialize(deserializer).map(|opt| opt.map(|w| w.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = "console.log(1);\n";

    fn digest(bytes: &str) -> String {
        format!("sha256:{:x}", Sha256::digest(bytes.as_bytes()))
    }

    /// A genuine `app-screens/v1` declaration for exactly `body` as
    /// `client.js`, with every digest computed from the same bytes.
    fn declaration(app: &str, body: &str) -> String {
        serde_json::json!({
            "contract": "app-screens/v1",
            "app": app,
            "entry": "client.js",
            "assets": [{
                "name": "client.js",
                "media_type": "text/javascript",
                "sha256": digest(body),
                "size": body.len(),
            }],
            "provenance": {
                "source_digest": digest("source"),
                "sdk_digest": digest("sdk"),
                "toolchain_digest": digest("toolchain"),
            },
        })
        .to_string()
    }

    fn facts(body: &str) -> BTreeMap<String, ScreenAssetFact> {
        BTreeMap::from([(
            "client.js".to_string(),
            ScreenAssetFact {
                size: body.len() as u64,
                sha256: digest(body),
            },
        )])
    }

    /// One implementation, two callers: the bodies a native host holds and the
    /// facts a hosted host reports reach the same verdict.
    #[test]
    fn facts_and_bodies_reach_the_same_verdict() {
        let manifest = declaration("demo", BODY);
        let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
        let from_bodies = validate_map(&manifest, &bodies).expect("bodies agree");
        let from_facts = validate_facts(&manifest, &facts(BODY)).expect("facts agree");
        assert_eq!(from_facts.app(), from_bodies.app());
        assert_eq!(from_facts.app(), "demo");
        assert_eq!(from_facts.asset_count(), 1);
        assert_eq!(from_facts.entry(), from_bodies.entry());
    }

    /// Every way the supplied facts can disagree with the declaration refuses:
    /// a same-length body swap (digest only), a wrong size, a missing fact and
    /// an undeclared fact.
    #[test]
    fn wrong_facts_are_refused() {
        let manifest = declaration("demo", BODY);
        let swapped = BODY.replace('1', "2");
        assert_eq!(swapped.len(), BODY.len());

        let mut tampered = facts(BODY);
        tampered.get_mut("client.js").unwrap().sha256 = digest(&swapped);
        assert!(validate_facts(&manifest, &tampered).is_err());

        let mut sized = facts(BODY);
        sized.get_mut("client.js").unwrap().size += 1;
        assert!(validate_facts(&manifest, &sized).is_err());

        assert!(validate_facts(&manifest, &BTreeMap::new()).is_err());

        let mut extra = facts(BODY);
        extra.insert(
            "styles.css".to_string(),
            ScreenAssetFact {
                size: 0,
                sha256: digest(""),
            },
        );
        assert!(validate_facts(&manifest, &extra).is_err());
    }

    /// Duplicate object keys refuse wherever they appear: a repeated top-level
    /// field (serde's derived decode) and a repeated key inside the `tools`
    /// map, which a plain map decode would otherwise collapse to the last
    /// value. Each refusal is proved by behaviour, not by refusal wording: the
    /// same declaration carrying the key once is admitted.
    #[test]
    fn a_repeated_key_anywhere_is_refused() {
        let manifest = declaration("demo", BODY);
        let repeated_field = manifest.replacen('{', "{\"app\":\"other\",", 1);
        assert!(validate_facts(&repeated_field, &facts(BODY)).is_err());

        let v2_with_tools = |tools: &str| {
            manifest
                .replacen("\"app-screens/v1\"", "\"app-screens/v2\"", 1)
                .replacen(
                    '{',
                    &format!("{{\"host_contract\":\"screen-media.v1\",\"tools\":{tools},"),
                    1,
                )
        };
        let unique_alias = v2_with_tools("{\"media.read\":\"catalog\"}");
        assert!(
            validate_facts(&unique_alias, &facts(BODY)).is_ok(),
            "one alias is a valid declaration: {unique_alias}"
        );

        let repeated_alias =
            v2_with_tools("{\"media.read\":\"catalog\",\"media.read\":\"catalog\"}");
        assert!(
            validate_facts(&repeated_alias, &facts(BODY)).is_err(),
            "a shadowed tool alias must refuse: {repeated_alias}"
        );
    }

    /// The declaration grammar and bounds still decide before any digest is
    /// compared: a declaration that breaks the closed grammar refuses from
    /// bodies and from facts alike, while the valid one it was derived from is
    /// admitted by both.
    #[test]
    fn declaration_rules_are_unchanged() {
        let manifest = declaration("demo", BODY);
        let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
        assert!(validate_map(&manifest, &bodies).is_ok());
        assert!(validate_facts(&manifest, &facts(BODY)).is_ok());

        let broken = manifest.replacen("\"app\":\"demo\"", "\"app\":\"Demo\"", 1);
        assert!(validate_map(&broken, &bodies).is_err());
        assert!(validate_facts(&broken, &facts(BODY)).is_err());
    }

    /// A `screen-records.v1` declaration — the one contract that carries an
    /// operations list — for exactly `body` as `client.js`.
    fn records_declaration(body: &str, may: &[&str], operations: &[&str]) -> String {
        serde_json::json!({
            "contract": "app-screens/v2",
            "app": "demo",
            "entry": "client.js",
            "assets": [{
                "name": "client.js",
                "media_type": "text/javascript",
                "sha256": digest(body),
                "size": body.len(),
            }],
            "provenance": {
                "source_digest": digest("source"),
                "sdk_digest": digest("sdk"),
                "toolchain_digest": digest("toolchain"),
            },
            "host_contract": "screen-records.v1",
            "may": may,
            "operations": operations,
        })
        .to_string()
    }

    /// CAD-2263: `records.batch` and `records.aggregate` are native
    /// vocabulary. A declaration listing them passes the strict admission
    /// with only the `records.call` grant, because both are CALLs; a name
    /// outside the closed set still refuses there.
    #[test]
    fn batch_and_aggregate_are_calls_and_an_unknown_verb_still_refuses() {
        let operations = ["records.batch", "records.aggregate"];
        let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
        let call = records_declaration(BODY, &[MAY_RECORDS_CALL], &operations);
        let checked = validate_map(&call, &bodies).expect("both verbs decode and validate");
        assert_eq!(
            checked.operations(),
            &[
                ScreenOperation::RecordsBatch,
                ScreenOperation::RecordsAggregate
            ]
        );
        assert!(checked.operations().iter().all(|op| !op.is_slot()));
        assert_eq!(ScreenOperation::RecordsBatch.args_limit(), 49_152);
        assert_eq!(ScreenOperation::RecordsAggregate.args_limit(), 16_384);
        // CAD-2481: aggregate is a read-only-screen read; batch is a write.
        assert!(ScreenOperation::RecordsAggregate.is_screen_read());
        assert!(!ScreenOperation::RecordsBatch.is_screen_read());
        assert!(validate_facts(&call, &facts(BODY)).is_ok());

        let slot_only = records_declaration(BODY, &[MAY_RECORDS_SLOT], &operations);
        assert!(
            validate_map(&slot_only, &bodies).is_err(),
            "a CALL verb is not granted by the slot permission"
        );

        let unknown = records_declaration(BODY, &[MAY_RECORDS_CALL], &["records.truncate"]);
        assert!(validate_map(&unknown, &bodies).is_err());
        assert!(validate_facts(&unknown, &facts(BODY)).is_err());
    }

    #[test]
    fn minutes_review_is_a_hosted_call_and_never_a_read_only_operation() {
        let call = records_declaration(BODY, &[MAY_RECORDS_CALL], &["minutes.review"]);
        let checked = validate_facts(&call, &facts(BODY)).expect("review is declared as a call");
        assert_eq!(checked.operations(), &[ScreenOperation::MinutesReview]);
        assert!(!ScreenOperation::MinutesReview.is_slot());
        assert!(!ScreenOperation::MinutesReview.is_screen_read());
        assert_eq!(ScreenOperation::MinutesReview.args_limit(), 49_152);
    }

    #[test]
    fn hosted_records_merge_admits_a_write_call_but_not_a_slot() {
        let operations = ["records.merge"];
        let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
        let call = records_declaration(BODY, &[MAY_RECORDS_CALL], &operations);
        let checked = validate_map(&call, &bodies).expect("hosted merge declaration is valid");
        let [operation] = checked.operations() else {
            panic!("expected exactly the declared merge operation");
        };
        assert!(!operation.is_slot());
        assert!(!operation.is_screen_read());
        assert!(validate_facts(&call, &facts(BODY)).is_ok());

        let slot_only = records_declaration(BODY, &[MAY_RECORDS_SLOT], &operations);
        assert!(validate_map(&slot_only, &bodies).is_err());
    }

    /// CAD-2379: `calendar.query` is a read CALL. A declaration listing it
    /// passes with `records.call` alone, a read-only screen may call it, and
    /// it is not a SLOT; an unknown neighbour still refuses.
    #[test]
    fn calendar_query_is_a_read_call_and_an_unknown_verb_still_refuses() {
        let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
        let call = records_declaration(BODY, &[MAY_RECORDS_CALL], &["calendar.query"]);
        let checked = validate_map(&call, &bodies).expect("calendar.query validates");
        assert_eq!(checked.operations(), &[ScreenOperation::CalendarQuery]);
        assert!(ScreenOperation::CalendarQuery.is_screen_read());
        assert!(!ScreenOperation::CalendarQuery.is_slot());
        assert_eq!(ScreenOperation::CalendarQuery.args_limit(), 16_384);

        let slot_only = records_declaration(BODY, &[MAY_RECORDS_SLOT], &["calendar.query"]);
        assert!(validate_map(&slot_only, &bodies).is_err());

        let unknown = records_declaration(BODY, &[MAY_RECORDS_CALL], &["calendar.update"]);
        assert!(validate_map(&unknown, &bodies).is_err());
    }

    /// CAD-2683: a read-only screen admits `works.query` and `works.get`;
    /// every other Works operation (writes and the two slots) is refused.
    #[test]
    fn works_reads_are_screen_reads_and_every_works_write_and_slot_is_not() {
        assert!(ScreenOperation::WorksQuery.is_screen_read());
        assert!(ScreenOperation::WorksGet.is_screen_read());
        assert!(!ScreenOperation::WorksQuery.is_slot());
        assert!(!ScreenOperation::WorksGet.is_slot());
        for op in [
            ScreenOperation::WorksCreate,
            ScreenOperation::WorksPatch,
            ScreenOperation::WorksTrash,
            ScreenOperation::WorksRestore,
            ScreenOperation::WorksRequestReview,
            ScreenOperation::WorksReview,
            ScreenOperation::WorksExport,
        ] {
            assert!(
                !op.is_screen_read(),
                "{op:?} must stay refused on a read-only mount"
            );
        }
        assert!(ScreenOperation::WorksReview.is_slot());
        assert!(ScreenOperation::WorksExport.is_slot());
    }

    /// CAD-2402: `routines.list` is a CALL that parses with `records.call`
    /// alone. It is not a SLOT and not a read-only-mount operation, so only an
    /// operator session can call it.
    #[test]
    fn routines_list_is_an_operator_call_that_parses() {
        let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
        let call = records_declaration(BODY, &[MAY_RECORDS_CALL], &["routines.list"]);
        let checked = validate_map(&call, &bodies).expect("routines.list validates");
        assert_eq!(checked.operations(), &[ScreenOperation::RoutinesList]);
        assert!(!ScreenOperation::RoutinesList.is_slot());
        assert!(!ScreenOperation::RoutinesList.is_screen_read());
        let slot_only = records_declaration(BODY, &[MAY_RECORDS_SLOT], &["routines.list"]);
        assert!(validate_map(&slot_only, &bodies).is_err());
    }

    /// CAD-2706: `connections.assets` is an owner-only hosted CALL that parses
    /// with `records.call` alone; it is not a SLOT and not a read-only-mount verb.
    #[test]
    fn connections_assets_is_an_owner_call_that_parses() {
        let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
        let call = records_declaration(BODY, &[MAY_RECORDS_CALL], &["connections.assets"]);
        let checked = validate_map(&call, &bodies).expect("connections.assets validates");
        assert_eq!(checked.operations(), &[ScreenOperation::ConnectionsAssets]);
        assert!(!ScreenOperation::ConnectionsAssets.is_slot());
        assert!(!ScreenOperation::ConnectionsAssets.is_screen_read());
        assert_eq!(ScreenOperation::ConnectionsAssets.args_limit(), 16_384);
        let slot_only = records_declaration(BODY, &[MAY_RECORDS_SLOT], &["connections.assets"]);
        assert!(validate_map(&slot_only, &bodies).is_err());
    }

    /// CAD-2734: `connections.connect` is an owner-only hosted CALL that parses
    /// with `records.call` alone; it is not a SLOT and not a read-only-mount verb.
    #[test]
    fn connections_connect_is_an_owner_call_that_parses() {
        let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
        let call = records_declaration(BODY, &[MAY_RECORDS_CALL], &["connections.connect"]);
        let checked = validate_map(&call, &bodies).expect("connections.connect validates");
        assert_eq!(checked.operations(), &[ScreenOperation::ConnectionsConnect]);
        assert!(!ScreenOperation::ConnectionsConnect.is_slot());
        assert!(!ScreenOperation::ConnectionsConnect.is_screen_read());
        assert_eq!(ScreenOperation::ConnectionsConnect.args_limit(), 16_384);
        let slot_only = records_declaration(BODY, &[MAY_RECORDS_SLOT], &["connections.connect"]);
        assert!(validate_map(&slot_only, &bodies).is_err());
    }

    /// CAD-2751: `connections.ads.campaigns` is an owner-only hosted CALL that
    /// parses with `records.call` alone; it is not a SLOT and not a read-only-mount verb.
    #[test]
    fn connections_ads_campaigns_is_an_owner_call_that_parses() {
        let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
        let call = records_declaration(BODY, &[MAY_RECORDS_CALL], &["connections.ads.campaigns"]);
        let checked = validate_map(&call, &bodies).expect("connections.ads.campaigns validates");
        assert_eq!(
            checked.operations(),
            &[ScreenOperation::ConnectionsAdsCampaigns]
        );
        assert!(!ScreenOperation::ConnectionsAdsCampaigns.is_slot());
        assert!(!ScreenOperation::ConnectionsAdsCampaigns.is_screen_read());
        assert_eq!(
            ScreenOperation::ConnectionsAdsCampaigns.args_limit(),
            16_384
        );
        let slot_only =
            records_declaration(BODY, &[MAY_RECORDS_SLOT], &["connections.ads.campaigns"]);
        assert!(validate_map(&slot_only, &bodies).is_err());
    }

    /// CAD-3134 / AOS-926: External MCP bridge operations (`mcp.*`) parse under
    /// `records.call`, never as SLOTs; reads allow `is_screen_read` while writes/connect stay owner-only.
    #[test]
    fn external_mcp_operations_validate_under_records_call() {
        let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
        let ops = [
            "mcp.connections.list",
            "mcp.connect",
            "mcp.call",
            "mcp.write",
        ];
        let call = records_declaration(BODY, &[MAY_RECORDS_CALL], &ops);
        let checked = validate_map(&call, &bodies).expect("mcp.* operations validate");
        assert_eq!(
            checked.operations(),
            &[
                ScreenOperation::McpConnectionsList,
                ScreenOperation::McpConnect,
                ScreenOperation::McpCall,
                ScreenOperation::McpWrite,
            ]
        );
        for op in checked.operations() {
            assert!(!op.is_slot());
        }
        assert!(ScreenOperation::McpConnectionsList.is_screen_read());
        assert!(ScreenOperation::McpCall.is_screen_read());
        assert!(!ScreenOperation::McpConnect.is_screen_read());
        assert!(!ScreenOperation::McpWrite.is_screen_read());
        assert_eq!(ScreenOperation::McpConnectionsList.args_limit(), 16_384);
        assert_eq!(ScreenOperation::McpConnect.args_limit(), 16_384);
        assert_eq!(ScreenOperation::McpCall.args_limit(), 16_384);
        assert_eq!(ScreenOperation::McpWrite.args_limit(), 49_152);
        let slot_only = records_declaration(BODY, &[MAY_RECORDS_SLOT], &["mcp.connections.list"]);
        assert!(validate_map(&slot_only, &bodies).is_err());
    }

    /// The seam this operation exists for: a host-only operation passes the
    /// host-owned asset-integrity admission while every native/strict
    /// admission still refuses it. The admitted value is the narrow
    /// [`AssetIntegrityChecked`] — the app tag and nothing else, so no
    /// operation list can be read as verified — and it grants nothing.
    #[test]
    fn a_host_only_operation_passes_only_the_asset_integrity_admission() {
        let manifest = records_declaration(BODY, &[MAY_RECORDS_CALL], &["sends.cancel"]);
        let checked = validate_facts_asset_integrity(&manifest, &facts(BODY))
            .expect("a well-formed host operation token is admitted");
        assert_eq!(checked.app(), "demo");

        assert!(
            validate_facts(&manifest, &facts(BODY)).is_err(),
            "the strict fact admission still refuses an operation this core does not serve"
        );
        let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
        assert!(
            validate_map(&manifest, &bodies).is_err(),
            "the native body admission still refuses it"
        );

        // The same declaration with a native operation passes both: the
        // host-owned admission decides the token bound only, never membership.
        let native = records_declaration(BODY, &[MAY_RECORDS_CALL], &["records.list"]);
        assert!(validate_facts_asset_integrity(&native, &facts(BODY)).is_ok());
        assert!(validate_facts(&native, &facts(BODY)).is_ok());

        // Deferring the CALL/SLOT grant to the caller does not widen the
        // `may` vocabulary or any other declaration rule.
        let ungranted_may = records_declaration(BODY, &["records.nope"], &["sends.cancel"]);
        assert!(validate_facts_asset_integrity(&ungranted_may, &facts(BODY)).is_err());
        let slot_on_actions = records_declaration(BODY, &[MAY_RECORDS_SLOT], &["sends.cancel"])
            .replacen("\"screen-records.v1\"", "\"screen-actions.v1\"", 1);
        assert!(validate_facts_asset_integrity(&slot_on_actions, &facts(BODY)).is_err());
    }

    /// The host-owned admission compares bytes exactly as the strict one
    /// does: a same-length body swap, a wrong size, a missing fact and an
    /// undeclared fact all refuse.
    #[test]
    fn asset_integrity_still_compares_the_supplied_bytes_exactly() {
        let manifest = records_declaration(BODY, &[MAY_RECORDS_CALL], &["sends.cancel"]);
        assert!(validate_facts_asset_integrity(&manifest, &facts(BODY)).is_ok());

        let swapped = BODY.replace('1', "2");
        assert_eq!(swapped.len(), BODY.len());

        let mut tampered = facts(BODY);
        tampered.get_mut("client.js").unwrap().sha256 = digest(&swapped);
        assert!(validate_facts_asset_integrity(&manifest, &tampered).is_err());

        let mut sized = facts(BODY);
        sized.get_mut("client.js").unwrap().size += 1;
        assert!(validate_facts_asset_integrity(&manifest, &sized).is_err());

        assert!(validate_facts_asset_integrity(&manifest, &BTreeMap::new()).is_err());

        let mut extra = facts(BODY);
        extra.insert(
            "styles.css".to_string(),
            ScreenAssetFact {
                size: 0,
                sha256: digest(""),
            },
        );
        assert!(validate_facts_asset_integrity(&manifest, &extra).is_err());
    }

    /// Deferring the vocabulary does not weaken the shared parser:
    /// malformed and duplicated declarations still refuse, operation tokens
    /// stay typed, bounded and duplicate-free, and an unknown contract or
    /// field still refuses.
    #[test]
    fn asset_integrity_still_refuses_malformed_and_duplicate_declarations() {
        let manifest = records_declaration(BODY, &[MAY_RECORDS_CALL], &["sends.cancel"]);
        assert!(validate_facts_asset_integrity(&manifest, &facts(BODY)).is_ok());

        // A repeated operation entry, in the list and as a JSON field.
        let duplicate =
            records_declaration(BODY, &[MAY_RECORDS_CALL], &["sends.cancel", "sends.cancel"]);
        assert!(validate_facts_asset_integrity(&duplicate, &facts(BODY)).is_err());
        let repeated_field = manifest.replacen('{', "{\"app\":\"other\",", 1);
        assert!(validate_facts_asset_integrity(&repeated_field, &facts(BODY)).is_err());

        // The token bound stays enforced: non-empty, printable ASCII, at most
        // 64 bytes. The vocabulary grammar is the caller's, so a name like
        // `Sends.cancel` is a well-formed token here and the host's own
        // closed set is what refuses it.
        for bad in [
            "",
            "sends cancel",
            "sends\tcancel",
            "sends\ncancel",
            "sends.cancél",
        ] {
            let malformed = records_declaration(BODY, &[MAY_RECORDS_CALL], &[bad]);
            assert!(
                validate_facts_asset_integrity(&malformed, &facts(BODY)).is_err(),
                "operation {bad:?} must refuse"
            );
        }
        let too_long = "a".repeat(MAX_OPERATION_BYTES + 1);
        let malformed = records_declaration(BODY, &[MAY_RECORDS_CALL], &[too_long.as_str()]);
        assert!(validate_facts_asset_integrity(&malformed, &facts(BODY)).is_err());

        // A non-string member refuses through the typed decode.
        let non_string = manifest.replacen("\"sends.cancel\"", "1", 1);
        assert!(validate_facts_asset_integrity(&non_string, &facts(BODY)).is_err());

        // The operation count keeps its bound, at 64 accepted and 65 refused.
        {
            let names: Vec<String> = (0..MAX_OPERATIONS).map(|i| format!("sends.o{i}")).collect();
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            let full = records_declaration(BODY, &[MAY_RECORDS_CALL], &refs);
            assert!(validate_facts_asset_integrity(&full, &facts(BODY)).is_ok());
        }
        {
            let mut names: Vec<String> =
                (0..MAX_OPERATIONS).map(|i| format!("sends.o{i}")).collect();
            names.push("sends.overflow".to_string());
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            let oversized = records_declaration(BODY, &[MAY_RECORDS_CALL], &refs);
            assert!(validate_facts_asset_integrity(&oversized, &facts(BODY)).is_err());
        }

        // Operations still require the records host contract, the exact
        // provenance/digest grammar, and valid JSON.
        let actions = manifest.replacen("\"screen-records.v1\"", "\"screen-actions.v1\"", 1);
        assert!(validate_facts_asset_integrity(&actions, &facts(BODY)).is_err());
        let v1 = manifest.replacen("\"app-screens/v2\"", "\"app-screens/v1\"", 1);
        assert!(validate_facts_asset_integrity(&v1, &facts(BODY)).is_err());
        let bad_digest = manifest.replacen(&digest(BODY), "sha256:short", 1);
        assert!(validate_facts_asset_integrity(&bad_digest, &facts(BODY)).is_err());
        assert!(validate_facts_asset_integrity("{", &facts(BODY)).is_err());
    }

    #[test]
    fn navigation_section_i18n_validates_bounds_and_rejects_bad_inputs() {
        let base_manifest = |sections: &str| {
            format!(
                r#"{{"contract":"app-screens/v2","app":"crm","entry":"client.js","assets":[{{"name":"client.js","media_type":"text/javascript","size":{},"sha256":"{}"}}],"provenance":{{"source_digest":"{}","sdk_digest":"{}","toolchain_digest":"{}"}},"host_contract":"screen-records.v1","may":[],"navigation":{{"section_query":"section","default_section":"customers","sections":{sections}}}}}"#,
                BODY.len(),
                digest(BODY),
                digest("source"),
                digest("sdk"),
                digest("toolchain"),
            )
        };
        let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
        let nav = validate_map(
            &base_manifest(r#"[{"id":"customers","label":"Customers","i18n":{"zh-TW":{"label":"客戶"},"zh-HK":{"label":"客戶"}}}]"#),
            &bodies,
        )
        .unwrap()
        .navigation()
        .unwrap()
        .clone();
        assert_eq!(
            nav.sections[0].i18n.as_ref().unwrap()["zh-TW"].label,
            "客戶"
        );

        for bad_i18n in [
            "{}",
            r#"{"zh_TW":{"label":"客"}}"#,
            r#"{"zh-TW":{"label":"   "}}"#,
            r#"{"zh-TW":{"label":"客\n"}}"#,
            r#"{"zh-TW":{"label":"客\u2028"}}"#,
            r#"{"zh-tw":{"label":"客"},"zh-TW":{"label":"客"}}"#,
            r#"{"zh-TW":{"label":"客","extra":"x"}}"#,
            r#"{"zh-TW":{"label":"客"},"zh-TW":{"label":"客"}}"#,
        ] {
            let m = base_manifest(&format!(r#"[{{"id":"c","label":"C","i18n":{bad_i18n}}}]"#));
            assert!(validate_map(&m, &bodies).is_err(), "{bad_i18n}");
        }
        for bad_lbl in [r#""   ""#, r#""Bad\u2029Label""#] {
            assert!(
                validate_map(
                    &base_manifest(&format!(r#"[{{"id":"c","label":{bad_lbl}}}]"#)),
                    &bodies
                )
                .is_err()
            );
        }

        for reserved in ["ctx", "generation", "digest", "proof"] {
            let m = format!(
                r#"{{"contract":"app-screens/v2","app":"crm","entry":"client.js","assets":[{{"name":"client.js","media_type":"text/javascript","size":{},"sha256":"{}"}}],"provenance":{{"source_digest":"{}","sdk_digest":"{}","toolchain_digest":"{}"}},"host_contract":"screen-records.v1","may":[],"navigation":{{"section_query":"{reserved}","default_section":"customers","sections":[{{"id":"customers","label":"Customers"}}]}}}}"#,
                BODY.len(),
                digest(BODY),
                digest("source"),
                digest("sdk"),
                digest("toolchain"),
            );
            assert!(validate_map(&m, &bodies).is_err(), "{reserved}");
        }

        let many = (0..=MAX_I18N_LOCALES)
            .map(|i| format!(r#""en-x{i}":{{"label":"S"}}"#))
            .collect::<Vec<_>>()
            .join(",");
        assert!(
            validate_map(
                &base_manifest(&format!(
                    r#"[{{"id":"customers","label":"C","i18n":{{{many}}}}}]"#
                )),
                &bodies
            )
            .is_err()
        );
    }
    /// CAD-2555: a records-contract manifest with navigation sections
    /// `customers` and `reports`, and `views` spliced in verbatim.
    fn views_manifest(views: &str) -> String {
        format!(
            r#"{{"contract":"app-screens/v2","app":"crm","entry":"client.js","assets":[{{"name":"client.js","media_type":"text/javascript","size":{},"sha256":"{}"}}],"provenance":{{"source_digest":"{}","sdk_digest":"{}","toolchain_digest":"{}"}},"host_contract":"screen-records.v1","may":[],"navigation":{{"section_query":"section","default_section":"customers","sections":[{{"id":"customers","label":"Customers"}},{{"id":"reports","label":"Reports"}}]}},"views":{views}}}"#,
            BODY.len(),
            digest(BODY),
            digest("source"),
            digest("sdk"),
            digest("toolchain"),
        )
    }

    const PNL: &str = r#"{"id":"pnl","label":{"en":"Profit and loss","zh-TW":"損益表"},"section":"reports","record_id":"pnl","params":{"from":{"type":"date"},"to":{"type":"date"},"basis":{"type":"enum","values":["cash","accrual"],"required":true},"note":{"type":"string"}}}"#;

    #[test]
    fn views_are_parsed_with_their_labels_and_typed_params() {
        let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
        let checked = validate_map(&views_manifest(&format!("[{PNL}]")), &bodies).unwrap();
        let view = &checked.views().unwrap()[0];
        assert_eq!(view.id, "pnl");
        assert_eq!(view.label["zh-TW"], "損益表");
        assert_eq!(view.section, "reports");
        assert_eq!(view.record_id.as_deref(), Some("pnl"));
        assert_eq!(view.params["from"].kind, ScreenViewParamType::Date);
        assert_eq!(view.params["note"].kind, ScreenViewParamType::String);
        assert!(view.params["basis"].required);
        assert_eq!(
            view.params["basis"].values.as_deref(),
            Some(&["cash".to_string(), "accrual".to_string()][..])
        );
        assert!(!view.params["from"].required);
        assert!(view.params["basis"].labels.is_none());
        // A screen without `views` still validates and reports none.
        let bare = views_manifest("[]").replacen(r#","views":[]"#, "", 1);
        assert!(validate_map(&bare, &bodies).unwrap().views().is_none());
    }

    #[test]
    fn enum_params_carry_optional_value_labels() {
        let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
        let view = r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"compare":{"type":"enum","values":["prior_year","none"],"labels":{"prior_year":{"en":"vs prior year","zh-TW":"對比去年"}}}}}"#;
        let checked = validate_map(&views_manifest(&format!("[{view}]")), &bodies).unwrap();
        let param = &checked.views().unwrap()[0].params["compare"];
        let labels = param.labels.as_ref().unwrap();
        assert_eq!(labels["prior_year"]["zh-TW"], "對比去年");
        // A value without a label is allowed, and the values are untouched.
        assert!(!labels.contains_key("none"));
        assert_eq!(param.values.as_ref().unwrap().len(), 2);
        // The bound is 40 UTF-16 units.
        let long = |n: usize| {
            let v = format!(
                r#"{{"id":"v","label":{{"en":"V"}},"section":"reports","params":{{"a":{{"type":"enum","values":["x"],"labels":{{"x":{{"en":"{}"}}}}}}}}}}"#,
                "x".repeat(n)
            );
            validate_map(&views_manifest(&format!("[{v}]")), &bodies)
        };
        assert!(long(40).is_ok() && long(41).is_err());
        // Blank means only White_Space or U+FEFF (`trim` keeps U+FEFF); FEFF inside text is fine.
        let text = |t: &str| {
            let v = format!(
                r#"{{"id":"v","label":{{"en":"V"}},"section":"reports","params":{{"a":{{"type":"enum","values":["x"],"labels":{{"x":{{"en":"{t}"}}}}}}}}}}"#
            );
            validate_map(&views_manifest(&format!("[{v}]")), &bodies)
        };
        assert!(text("\u{feff}").is_err() && text("\u{a0}\u{feff}\u{2003}").is_err());
        assert!(text("a\u{feff}b").is_ok());
    }

    #[test]
    fn route_param_grammar_matches_the_card_and_the_route() {
        assert!(
            valid_view_param_name("as_at")
                && !valid_view_param_name("From")
                && !valid_view_param_name("")
        );
        assert!(!valid_view_param_name(&"a".repeat(25)) && valid_view_param_name(&"a".repeat(24)));
        assert!(valid_view_param_value("2026-07-01") && valid_view_param_value(&"x".repeat(200)));
        assert!(!valid_view_param_value("") && !valid_view_param_value(&"x".repeat(201)));
        assert!(!valid_view_param_value("a\u{7}b") && !valid_view_param_value("a\u{2028}b"));
    }

    #[test]
    fn views_refuse_every_invalid_declaration() {
        let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
        let ok = |view: &str| validate_map(&views_manifest(&format!("[{view}]")), &bodies);
        assert!(ok(r#"{"id":"v","label":{"en":"V"},"section":"reports"}"#).is_ok());
        let too_many_params = (0..=MAX_VIEW_PARAMS)
            .map(|i| format!(r#""p{}":{{"type":"string"}}"#, "x".repeat(i + 1)))
            .collect::<Vec<_>>()
            .join(",");
        let bad = [
            r#"{"id":"V","label":{"en":"V"},"section":"reports"}"#, // id grammar
            r#"{"id":"","label":{"en":"V"},"section":"reports"}"#,
            r#"{"id":"v","label":{"en":"V"},"section":"nope"}"#, // undeclared section
            r#"{"id":"v","label":{},"section":"reports"}"#,      // no label
            r#"{"id":"v","label":{"en":"  "},"section":"reports"}"#,
            r#"{"id":"v","label":{"en":"V"},"section":"reports","record_id":"Bad Id"}"#, // record id grammar
            r#"{"id":"v","label":{"en":"V"},"section":"reports","extra":1}"#, // unknown key
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"From":{"type":"date"}}}"#,
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"number"}}}"#,
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"date","values":["x"]}}}"#,
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum"}}}"#,
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":[]}}}"#,
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x","x"]}}}"#,
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"date","extra":1}}}"#,
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"date"},"a":{"type":"date"}}}"#,
            // CAD-2710: option labels
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":{"y":{"en":"Y"}}}}}"#, // undeclared value
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":{"x":{}}}}}"#, // empty locale map
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":{}}}}"#, // empty labels
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"string","labels":{"x":{"en":"X"}}}}}"#, // not an enum
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":{"x":{"en":"X","en":"Y"}}}}}"#, // repeated locale
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":{"x":{"en":"X"},"x":{"en":"Y"}}}}}"#, // repeated value
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":{"x":{"zh_TW":"X"}}}}}"#, // bad locale tag
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":{"x":{"en":" "}}}}}"#,
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":{"x":{"en":"X\n"}}}}}"#,
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":{"x":"X"}}}}"#,
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":null}}}"#, // null labels
            r#"{"id":"v","label":{"en":"V","en":"W"},"section":"reports"}"#,
            // CAD-3142: view card duplicate keys
            r#"{"id":"v","label":{"en":"V"},"section":"reports","card":{"title":{"en":"A","en":"B"}}}"#,
            r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"mode":{"type":"enum","values":["a","b"]}},"card":{"actions":[{"run":"open_view","label":{"en":"Open"},"params":{"mode":"a","mode":"b"}}]}}"#,
        ];
        for view in bad {
            assert!(ok(view).is_err(), "{view}");
        }
        assert!(ok(&format!(r#"{{"id":"v","label":{{"en":"V"}},"section":"reports","params":{{{too_many_params}}}}}"#)).is_err());
        let long_enum = (0..=20)
            .map(|i| format!(r#""v{i}""#))
            .collect::<Vec<_>>()
            .join(",");
        assert!(ok(&format!(r#"{{"id":"v","label":{{"en":"V"}},"section":"reports","params":{{"a":{{"type":"enum","values":[{long_enum}]}}}}}}"#)).is_err());
        // Whole-list rules: empty, duplicate ids, more than 20.
        assert!(validate_map(&views_manifest("[]"), &bodies).is_err());
        let one = r#"{"id":"v","label":{"en":"V"},"section":"reports"}"#;
        assert!(validate_map(&views_manifest(&format!("[{one},{one}]")), &bodies).is_err());
        let views = |count: usize| {
            let list = (0..count)
                .map(|i| format!(r#"{{"id":"v{i}","label":{{"en":"V"}},"section":"reports"}}"#))
                .collect::<Vec<_>>()
                .join(",");
            validate_map(&views_manifest(&format!("[{list}]")), &bodies)
        };
        assert!(views(MAX_VIEWS).is_ok());
        assert!(views(MAX_VIEWS + 1).is_err());
    }

    #[test]
    fn views_need_the_records_contract_and_navigation() {
        let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
        let manifest = views_manifest(r#"[{"id":"v","label":{"en":"V"},"section":"reports"}]"#);
        let no_nav = manifest.replacen("\"navigation\"", "\"navigation_unused\"", 1);
        assert!(validate_map(&no_nav, &bodies).is_err());
        let v1_like = manifest.replacen("\"screen-records.v1\"", "\"screen-actions.v1\"", 1);
        assert!(validate_map(&v1_like, &bodies).is_err());
        assert!(validate_facts_asset_integrity(&v1_like, &BTreeMap::new()).is_err());
    }
}
