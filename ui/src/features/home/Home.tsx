import { useWriteBlock, WriteGate } from "../auth/WriteGate";
import { useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { AttachmentNamesContext, SkillDraftReviewContext, homeToolWrites } from "./TurnRichCards";
import { useHomeSkillReview } from "./HomeSkillReview";
import { activityAfterStagedTool, attachmentNames, stagedActionId } from "./turnCards";
import { api, ApiError } from "../../lib/api";
import type { HomeOverview } from "../../lib/useDeferredOverview";
import { resources, threadReader } from "../../lib/resources";
import { routePath } from "../../lib/router";
import { navigate } from "../../lib/useLocation";
import { useQuery } from "../../lib/useResource";
import { useTranslate } from "../../lib/locale";
import { trackUpgradeEvent, upgradeHref } from "../settings/upgradeTelemetry";
import type { MasterCommandResult, ThreadRef } from "../../lib/types";
import Link from "../../ui/Link";
import { IconCaret } from "../../ui/icons";
import { buildMentionCandidates } from "../mentions/candidates";
import { useWorkspaceTeammates } from "../mentions/useWorkspacePeople";
import {
  composerBlock,
  fmtCommandResult,
  helpText,
  MASTER,
  masterStatus,
  restingStatus,
  SLASH_COMMANDS,
  WIKI_COMMAND,
  turnState,
} from "./master";
import { useAssistantModelState } from "../app-shell/chat/assistantModelState";
import { useCanvasFeed } from "../canvas/feed";
import { BrowserHeaderToggle } from "../canvas/BrowserPanel";
import { useBrowserFeed } from "../canvas/browserStore";
import { ImageConversation } from "../canvas/imageConversation";
import Composer from "./Composer";
import {
  AssistantAboutButton,
  AssistantActorProvider,
  AssistantBootstrapCard,
  AssistantFace,
  useConversationActor,
  useHostedPersonalBootstrap,
} from "../assistant/AssistantIdentity";
import { displayName, personalAssistantProfileHref, readConversationIdentity, scopeDescriptor } from "../assistant/identity";
import type { AttachDestination } from "../app-shell/chat/attach";
import { jumpLabel } from "./dock";
import MasterChips from "./MasterChips";
import Day0WelcomeCard, { readRoleFromLocation } from "./Day0WelcomeCard";
import HomeWhatsAppPairCard from "./HomeWhatsAppPairCard";
import ConversationIdCopy from "./ConversationIdCopy";
import NeedsRail, { type DocumentFollowUpState } from "./NeedsRail";
import type { ManagedDeliveryActivity } from "./useManagedDeliveryActivity";
import type { TrialBannerState } from "../settings/useHostedTrialStatus";
import { homeDecisions, useDecisions } from "../decisions/useDecisions";
import { StagedSourceContext } from "../../ui/StagedChip";
import { askDraft, type HomeNeed } from "./needs";
import type { HomeDecisionOpen } from "../../lib/workItems";
import { appendRejectReplyDraft, PermissionEnabledContext, PermissionReplyContext } from "./PermissionCard";
import { appendComposerDraft, ComposerFillContext } from "./composerFill";
import { PdfPageTarget } from "./PdfPageAction";
import { useChatAutoScroll } from "./useChatAutoScroll";
import { useDockHeight } from "./useDockHeight";
import {
  focusApprovalBar as focusApprovalBarIn,
  focusComposerById,
  openComposerModelPicker,
  TurnBar,
} from "../app-shell/chat/TurnBar";
import { composerDraftState, requestComposerFocus, setComposerDraft } from "../app-shell/chat/composerStore";
import { usePendingPermissionRequest } from "../app-shell/chat/usePendingApproval";
import PrivateAppReviewCards from "./PrivateAppReviewCards";
import { PrivateRemindersContext, reminderDeliveryVersions } from "./ReminderCard";
import { noteHomeSeen } from "../app-shell/chat/homeUnread";
import { earlierStep, useThreadStream, type StreamLink } from "../app-shell/chat/conversationThread";
import { useConversationPreview } from "../app-shell/chat/conversationPreview";
import { turnBarState } from "../app-shell/chat/turnBarState";
import { useConversationDestination } from "../app-shell/chat/conversationNavigation";
import MemberChat from "./MemberChat";
import { useHostedTemplateReview, type HostedTemplateList, type HostedTemplateRail } from "../templates/HostedTemplateReview";
import { consumeCanvasTemplateReview, onCanvasTemplateReview } from "../templates/canvasTemplateDraft";
import { closeDrawer as closeCanvas, openWikiView } from "../canvas/canvasStore";
import { useSendHandoff } from "./sendHandoff";
import { memberScope } from "./memberThread";
import { AgentSurfaceScopeContext, useAgentSurfaceScope } from "./surfaceCanvas";
import { CloudContentNotice } from "./ThreadView";
import CredentialRequestList from "../connections/CredentialRequestCard";
import { useQueuedTurnDispatcher } from "./useMidRunQueue";
import { sendToMaster } from "./send";
import SinceCard from "./SinceCard";
import {
  failWithdrawn,
  lastSeq,
  newMessageId,
  openStep,
  threadItems,
  toolApprovalDecisionId,
  WINDOW,
  type PendingAttachment,
} from "./thread";
import {
  CmdCard,
  Examples,
  HOME_COMPOSER_ID,
  NotStarted,
  WorkingRow,
  type CmdResult,
} from "./HomeStatusCards";
import { discard, ThreadList } from "./HomeThreadList";

export { EXAMPLES, DAY0_EXAMPLES, activityAnchor } from "./homeHelpers";
export { Examples };

/**
 * Home (CAD-328): the master's thread with a composer, the "since you
 * left" card above it, and the Needs-you rail beside it. CAD-551 adds
 * the header session chips, the working/queued turn row, `/` commands,
 * and the smart-scroll pill. CAD-574 detaches the rail — its own
 * scroll, collapsible, a slide-over drawer under ~1100px — and turns
 * its "copy command" rows into Ask-master prefills with `refs`, plus
 * model/effort dropdowns on the header chips. CAD-600 makes the chat a
 * full-height panel — the thread scrolls inside it, the composer is a
 * floating dock at its bottom, and the empty/not-started states sit
 * centred in it with the dock disabled.
 */
/**
 * CAD-1485: the outer Home owns the mode decision only. A signed-in
 * member (or an explicit `?chat=assistant` on a hosted board) gets the
 * private-assistant surface; everyone else gets the Master workspace.
 * The two are siblings — MemberChat never mounts MasterHome's hooks,
 * so a member never subscribes, reads or sends on any Master resource.
 */
export default function Home({
  readOnly,
  canLocalDispatch = false,
  privateChat = false,
  hosted = null,
  supportWorkspaceId,
  viewerSub = null,
  viewerIsMember = false,
  sessionId = null,
  overview,
  managedDelivery,
  documentFollowUps,
  onOpenIssue,
  onToast,
  onOpenDecision,
  decisions = false,
  permissionsHref,
  resolveAppPath,
  setupNotice = null,
  operator = null,
  credentialRequestsEnabled = true,
  templateReviewEnabled = false,
  templateReviewCanApprove = false,
  wikiEnabled = false,
  streamHealthy = false,
  workspaceEmpty = false,
  deepLinkActionId = null,
  onClearDeepLinkAction,
  canUpgrade = false,
  trialStatus = null,
}: {
  readOnly: boolean;
  canLocalDispatch?: boolean;
  privateChat?: boolean;
  hosted?: boolean | null;
  supportWorkspaceId?: string;
  credentialRequestsEnabled?: boolean;
  templateReviewEnabled?: boolean;
  templateReviewCanApprove?: boolean;
  wikiEnabled?: boolean;
  streamHealthy?: boolean;
  deepLinkActionId?: string | null;
  onClearDeepLinkAction?: () => void;
  /** CAD-1817: the verified session proves operator authority, the only
   *  viewer that may edit the workspace coordinator's identity. `null`
   *  is unproven, never an operator. */
  operator?: boolean | null;
  /** CAD-1485: the verified public session's subject — member or
   *  operator/owner — when the session names one. `?chat=assistant`
   *  keys the owner's private chat on it; a member's default view is
   *  already private. */
  viewerSub?: string | null;
  /** The verified session's `role === "member"`. Members use the private
   *  assistant layout; owners/operators keep the master-transport layout
   *  unless they select the private layout. The backend still determines
   *  the actual conversation actor. */
  viewerIsMember?: boolean;
  /** The verified session's id — scopes the member-chat store so a
   *  re-login as another member never reads the previous chat. */
  sessionId?: string | null;
  overview: HomeOverview;
  managedDelivery?: ManagedDeliveryActivity;
  documentFollowUps?: DocumentFollowUpState;
  onOpenIssue: (id: string) => void;
  onToast?: (msg: string) => void;
  /** Open a reading item in the shared work-item detail (App owns the mount). */
  onOpenDecision: (open: HomeDecisionOpen) => void;
  /** Read the owner's staged decisions (App's predicate: signed in, hosted, not a member). */
  decisions?: boolean;
  /** Settings → Master permissions (the standing "Always" rules). */
  permissionsHref: string;
  /** CAD-1438: resolves an install id to its unique canonical `/apps/<key>` path, or null. */
  resolveAppPath: (installId: string) => string | null;
  /** The first-run setup strip (CAD-1312): rendered inside the chat
   *  panel below the Assistant heading so the Needs-you rail beside it
   *  keeps the workspace's top edge. */
  setupNotice?: ReactNode;
  /** True when the workspace has zero projects, agents, and profiles yet. */
  workspaceEmpty?: boolean;
  /** Workspace owner can open hosted billing & upgrade plans. */
  canUpgrade?: boolean;
  /** Compact trial allowance state for urgent Home nudge display. */
  trialStatus?: TrialBannerState | null;
}) {
  // `?chat=assistant` is a UI-mode selector only — it names the signed-in
  // user's OWN private assistant, never another actor. It changes no actor
  // and no authority. The private surface is a HOSTED-board feature: a
  // local or tailnet board's named session (device grant, unsigned local
  // sign-in) never enters it — those keep the Master workspace, exactly
  // like a standalone board. On a hosted board a member lands on their own
  // assistant by default; an owner reaches theirs only through the query.
  const memberChat = hosted === true && viewerSub !== null && (viewerIsMember || privateChat);
  const composerKey = memberChat && viewerSub !== null ? `member-assist:${memberScope(sessionId, viewerSub)}` : "home";
  const onCompose = useCallback((text: string) => {
    if (readOnly) return;
    closeCanvas();
    setComposerDraft(composerKey, appendComposerDraft(composerDraftState(composerKey).text, text));
    requestComposerFocus(composerKey);
  }, [composerKey, readOnly]);
  const review = useHostedTemplateReview({ enabled: templateReviewEnabled, canApprove: templateReviewCanApprove && !readOnly, onCompose: readOnly ? undefined : onCompose });
  const skillReview = useHomeSkillReview({
    enabled: hosted === true,
    writable: hosted === true && operator === true && !viewerIsMember && !readOnly,
  });
  useEffect(() => {
    if (!templateReviewEnabled) return;
    const openPending = () => {
      const request = consumeCanvasTemplateReview();
      if (request) {
        review.refresh();
        review.open(request.target, request.opener?.isConnected ? request.opener : undefined);
      }
    };
    openPending();
    return onCanvasTemplateReview(openPending);
  }, [templateReviewEnabled, review.open, review.refresh]);
  if (memberChat && viewerSub !== null) {
    const scope = memberScope(sessionId, viewerSub);
    return (
      <SkillDraftReviewContext.Provider value={skillReview.source}>
        <MemberChat
          supportWorkspaceId={supportWorkspaceId}
          key={scope}
          scope={scope}
          viewerSub={viewerSub}
          readOnly={readOnly}
          onOpenIssue={onOpenIssue}
          decisions={decisions && operator === true && !viewerIsMember}
          documentFollowUps={documentFollowUps}
          wikiEnabled={wikiEnabled}
          templateRail={review.rail}
          templateCount={review.pendingCount}
          templateList={review.templateList}
          streamHealthy={streamHealthy}
          deepLinkActionId={deepLinkActionId}
          onClearDeepLinkAction={onClearDeepLinkAction}
          onToast={onToast}
        />
        {review.drawer}
        {skillReview.drawer}
      </SkillDraftReviewContext.Provider>
    );
  }
  return (
    <SkillDraftReviewContext.Provider value={skillReview.source}>
      <MasterHome
        readOnly={readOnly}
        canLocalDispatch={canLocalDispatch}
        hosted={hosted}
        viewerSub={viewerSub}
        supportWorkspaceId={supportWorkspaceId}
        overview={overview}
        managedDelivery={managedDelivery}
        documentFollowUps={documentFollowUps}
        onOpenIssue={onOpenIssue}
        onToast={onToast}
        onOpenDecision={onOpenDecision}
        decisions={decisions}
        permissionsHref={permissionsHref}
        resolveAppPath={resolveAppPath}
        setupNotice={setupNotice}
        operator={operator}
        credentialRequestsEnabled={credentialRequestsEnabled}
        templateRail={review.rail}
        templateCount={review.pendingCount}
        templateList={review.templateList}
        streamHealthy={streamHealthy}
        workspaceEmpty={workspaceEmpty}
        wikiEnabled={wikiEnabled}
        deepLinkActionId={deepLinkActionId}
        onClearDeepLinkAction={onClearDeepLinkAction}
        canUpgrade={canUpgrade}
        trialStatus={trialStatus}
      />
      {review.drawer}
      {skillReview.drawer}
    </SkillDraftReviewContext.Provider>
  );
}

/** The shared master-transport pane: Native coordinator or verified hosted
 *  actor. The outer Home chooses the layout without changing recipients. */
function MasterHome({
  readOnly,
  canLocalDispatch = false,
  hosted = null,
  viewerSub = null,
  supportWorkspaceId,
  overview,
  managedDelivery,
  documentFollowUps,
  onOpenIssue,
  onToast,
  onOpenDecision,
  decisions = false,
  permissionsHref,
  resolveAppPath,
  setupNotice = null,
  operator = null,
  credentialRequestsEnabled = true,
  templateRail,
  templateCount,
  templateList,
  streamHealthy = false,
  workspaceEmpty = false,
  wikiEnabled = false,
  deepLinkActionId = null,
  onClearDeepLinkAction,
  canUpgrade = false,
  trialStatus = null,
}: {
  readOnly: boolean;
  canLocalDispatch?: boolean;
  hosted?: boolean | null;
  viewerSub?: string | null;
  supportWorkspaceId?: string;
  wikiEnabled?: boolean;
  credentialRequestsEnabled?: boolean;
  templateRail?: HostedTemplateRail;
  templateCount?: number;
  templateList?: HostedTemplateList;
  streamHealthy?: boolean;
  deepLinkActionId?: string | null;
  onClearDeepLinkAction?: () => void;
  operator?: boolean | null;
  overview: HomeOverview;
  managedDelivery?: ManagedDeliveryActivity;
  documentFollowUps?: DocumentFollowUpState;
  onOpenIssue: (id: string) => void;
  onToast?: (msg: string) => void;
  onOpenDecision: (open: HomeDecisionOpen) => void;
  /** Read the owner's staged decisions (App's predicate: signed in, hosted, not a member). */
  decisions?: boolean;
  permissionsHref: string;
  resolveAppPath: (installId: string) => string | null;
  setupNotice?: ReactNode;
  workspaceEmpty?: boolean;
  canUpgrade?: boolean;
  trialStatus?: TrialBannerState | null;
}) {
  const t = useTranslate();
  const thread = useQuery(resources.masterThread);
  const agents = useQuery(resources.agents);
  const teammates = useWorkspaceTeammates(hosted === true, viewerSub);
  const [seed, setSeed] = useState<{ text: string; n: number; refs?: ThreadRef[] }>({
    text: "",
    n: 0,
  });
  const [link, setLink] = useState<StreamLink>("connecting");
  const [limit, setLimit] = useState(WINDOW);
  const [loadingEarlier, setLoadingEarlier] = useState(false);
  const [cmds, setCmds] = useState<CmdResult[]>([]);
  const [sessionReset, setSessionReset] = useState(false);
  const [railFocusSeq, setRailFocusSeq] = useState(0);
  const [nudgeDismissed, setNudgeDismissed] = useState(() => {
    try {
      return typeof sessionStorage !== "undefined" && sessionStorage.getItem("cadence-trial-nudge-dismissed") === "1";
    } catch {
      return false;
    }
  });
  const [sendingStarter, setSendingStarter] = useState<string | null>(null);
  const sendingStarterRef = useRef(false);
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  // Latest moves in the tab order as well as visually; desktop leaves
  // it after the transcript. Match the narrow Home layout in styles.css.
  const [compactHome, setCompactHome] = useState(false);
  useLayoutEffect(() => {
    const media = window.matchMedia?.("(width < 640px)");
    if (!media) return;
    const update = () => setCompactHome(media.matches);
    media.addEventListener("change", update);
    update();
    return () => media.removeEventListener("change", update);
  }, []);
  const cmdSeq = useRef(0);
  const liveAfter = useRef<number | null>(null);
  // CAD-600: the panel scrolls, not the page — its own scroller and the
  // dock's measured height drive the follow, the pill and the padding.
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const contentRef = useRef<HTMLDivElement | null>(null);
  const dockRef = useRef<HTMLDivElement | null>(null);
  const homeMentionCandidates = useMemo(
    () => buildMentionCandidates(agents.data?.agents, teammates, "", MASTER, agents.data?.profiles),
    [agents.data?.agents, agents.data?.profiles, teammates],
  );

  const missing = thread.data?.missing === true;
  const status = masterStatus(agents.data, missing);
  const gateBlock = useContext(WriteGate);
  const writeBlock = useWriteBlock(readOnly) ?? gateBlock;
  const block = composerBlock(writeBlock, status, hosted);
  const preparing =
    writeBlock === null &&
    (status.kind === "unknown" || (hosted === null && (status.kind === "absent" || status.kind === "stopped")));
  const effectiveReadOnly = readOnly || writeBlock !== null || operator !== true;
  const modelState = useAssistantModelState({
    hosted,
    readOnly: readOnly || writeBlock !== null,
    requireLoaded: true,
  });
  const master = modelState.state;
  const modelLoading = preparing || (master.data === null && master.status !== "failed");
  const offered = useMemo(
    () => (wikiEnabled ? [...modelState.offered, WIKI_COMMAND] : modelState.offered),
    [modelState.offered, wikiEnabled],
  );
  const showToolApprovals = hosted === true && decisions;
  const loaded = thread.data !== null;
  // The seq watermark for the enter animation: items at or below the mount
  // tail are history and render still; only what lands after rises in. Set
  // here, before the first loaded render paints its rows, not in an effect
  // that runs after they have already animated.
  if (liveAfter.current === null && loaded) {
    liveAfter.current = lastSeq(thread.data) ?? 0;
  }
  const moreBefore = thread.data?.moreBefore === true;
  // The default master-state response already resolves Home before its first
  // transcript exists. Seed only an empty thread: a projection cannot prove
  // the origin of previously loaded entries that lack a conversation ID.
  const homeProjection = master.status === "ok" ? master.data?.actor_identity : null;
  const homeConversation = thread.data?.conversation
    ?? (homeProjection?.scope === "personal"
      && typeof homeProjection.conversation_id === "string"
      && readConversationIdentity(master.data, homeProjection.conversation_id).read.state === "ready"
      ? homeProjection.conversation_id
      : undefined);
  useEffect(() => {
    if (homeConversation === undefined || thread.data === null
      || thread.data.conversation !== undefined
      || resources.masterState.get().data !== master.data) return;
    // Stream admission and turn controls use the same canonical binding.
    // Never replace a transcript's ID or seed a superseded session's store.
    resources.masterThread.mutate((current) => current.conversation === undefined && !current.entries.length
      ? { ...current, conversation: homeConversation }
      : current);
  }, [homeConversation, thread.data, master.data]);
  const pending = useMemo(() => {
    const rows = thread.data?.pending ?? [];
    return rows.some((p) => p.conversation !== undefined && p.conversation !== homeConversation)
      ? rows.filter((p) => p.conversation === undefined || p.conversation === homeConversation)
      : rows;
  }, [thread.data?.pending, homeConversation]);
  const items = useMemo(() => {
    const data = thread.data;
    return threadItems(data && pending !== data.pending ? { ...data, pending } : data, showToolApprovals);
  }, [thread.data, pending, showToolApprovals]);
  const attachDestination: AttachDestination | undefined = loaded && !missing
    ? homeConversation ? { conversation: homeConversation } : {}
    : undefined;
  const canAttach = !readOnly && attachDestination !== undefined;
  // Native public boards can report hosted metadata but do not publish the
  // hosted master projection or serve the PDF renderer's assets.
  const canCapturePdfPages = hosted === true && master.data !== null && Object.hasOwn(master.data, "actor_identity") &&
    canAttach && !effectiveReadOnly && homeConversation !== undefined;

  const masterRow = agents.data?.agents.find((a) => a.alias === MASTER);
  const handoff = useSendHandoff(thread.data?.entries ?? [], pending, master);
  const submitting = handoff !== null || pending.some((p) => p.state !== "failed");
  const turn = turnState(master.data, masterRow, submitting);
  // The turn bar (turnBar.ts) is the same derivation Conversation uses, so
  // the two surfaces cannot disagree: Stop only for the running turn's own
  // message, Cancel only for this surface's own queued message. Home uses
  // the server-issued thread ID, just as app conversations do.
  const threadEntries = thread.data?.entries ?? [];
  const { rows: decisionRows, pending: pendingDecisions } = useDecisions(showToolApprovals);
  const latestStaging = useMemo(() => {
    if (decisionRows.length === 0) return null;
    const start = threadEntries.findLastIndex((entry) => entry.role === "operator" && entry.kind === "message");
    if (start === -1) return null;
    const tail = threadEntries.slice(start + 1);
    const actions = homeToolWrites(tail, decisionRows);
    if (actions.length === 0) return null;
    return {
      pending: actions.some((action) => pendingDecisions.includes(action)),
      ...activityAfterStagedTool(tail, actions),
    };
  }, [threadEntries, decisionRows, pendingDecisions]);
  const lastDecisionSeq = useRef<number | null>(null);
  useEffect(() => {
    if (!showToolApprovals || thread.data === null) return;
    const last = lastDecisionSeq.current;
    lastDecisionSeq.current = threadEntries.at(-1)?.seq ?? 0;
    // The hosted list polls as a fallback. Read promptly when the transcript
    // carries a new staging result or the server's redacted continuation.
    if (last === null) return;
    for (let i = threadEntries.length - 1; i >= 0 && threadEntries[i].seq > last; i--) {
      const entry = threadEntries[i];
      if ((entry.kind === "tool_result" && stagedActionId(entry) !== null) || toolApprovalDecisionId(entry) !== null) {
        homeDecisions.backgroundReload();
        break;
      }
    }
  }, [showToolApprovals, thread.data, threadEntries]);
  // CAD-2463: a Sources chip names an attachment by the file the user sent.
  const homeAttachmentNames = useMemo(() => attachmentNames(threadEntries), [threadEntries]);
  const pendingPermission = usePendingPermissionRequest(threadEntries, hosted === false);
  const permissionPending = pendingPermission !== null;
  // Results older than this Home visit are history, not a live outcome.
  const liveSince = useMemo(() => Date.now(), []);
  // A first connection in progress is not an outage, so it shows no notice.
  // Stop still waits for a live stream (`canStop`).
  const streamReconnecting = link !== "live" && link !== "connecting";
  const turnBar = turnBarState(
    {
      master: master.data,
      entries: threadEntries,
      pendingMessages: [
        ...pending.filter((p) => p.state !== "failed").map((p) => p.message),
        ...(handoff !== null ? [handoff] : []),
      ],
      awaitingApproval: permissionPending,
      // Actions stay off until the stream has proved the turn is current, even
      // while a first connection shows no outage notice.
      reconnecting: link !== "live",
      liveSince,
    },
    homeConversation ?? null,
  );
  const workingHere = turnBar.kind === "working" || turnBar.kind === "writing";
  const previewAfterStaging = useConversationPreview(homeConversation ?? null, latestStaging !== null && workingHere);
  // A recorded decision does not restart the old turn. The runtime may still
  // report that turn as working until it settles or starts the continuation.
  const stagingPaused = latestStaging !== null && !(workingHere && (
    latestStaging.continuing || previewAfterStaging !== null ||
    (latestStaging.continuation !== null && latestStaging.continuation === master.data?.turn?.message)
  ));
  // The Pi watch closes normally between turns; the SPA reconnects with a
  // fresh cursor. That is not a stale conversation while no turn is active.
  // `writing` and `approval` are presentations of a running turn; `sending`
  // is a message already in flight. All three still need the outage notice.
  const activeTurn =
    turnBar.kind === "working" ||
    turnBar.kind === "writing" ||
    turnBar.kind === "approval" ||
    turnBar.kind === "sending" ||
    turnBar.kind === "queued";
  // The header's plain-word status. A state this list does not know is shown
  // as it is, never rounded up to "Available".
  const headerChip = (() => {
    const warn = "bg-warn/10 text-warn";
    const ok = "bg-ok/15 text-ok";
    if (status.kind === "unknown") return { label: status.kind, tone: "bg-ink-800 text-ink-400" };
    if (status.kind === "unavailable") return { label: t("Availability unknown"), tone: warn };
    if (status.kind !== "running") return { label: status.kind === "absent" ? t("not started") : status.kind, tone: warn };
    if (streamReconnecting && activeTurn) {
      return { label: link === "stopped" ? t("stream stopped") : t("reconnecting…"), tone: warn };
    }
    if ((stagingPaused && latestStaging?.pending) || turnBar.kind === "approval") return { label: t("Needs you"), tone: warn };
    if (stagingPaused && workingHere) return { label: t("Available"), tone: ok };
    if (turnBar.kind === "queued") return { label: t("Queued"), tone: ok };
    // A turn in another conversation still occupies this assistant.
    if (activeTurn || master.data?.turn?.state === "working") return { label: t("Working"), tone: ok };
    const word = restingStatus(status.state);
    return word === null ? { label: status.state, tone: warn } : { label: t(word), tone: ok };
  })();
  // CAD-1880: Stop sits in the composer's send slot while this pane's own
  // turn runs. Never while the stream is down: that state is last known.
  const runningMessage = !stagingPaused && workingHere ? turnBar.stopMessage : null;
  const canStop = writeBlock === null && loaded && link === "live" && runningMessage !== null;
  const isTurnBusy = canStop || activeTurn || master.data?.turn?.state === "working";
  const midRunQueue = useQueuedTurnDispatcher({
    busy: isTurnBusy,
    blocked: writeBlock !== null,
    conversationKey: attachDestination?.conversation,
    onDispatch: (send) =>
      sendToMaster(
        send.body,
        newMessageId(),
        send.refs,
        send.attachments,
        attachDestination?.conversation,
        undefined,
        send.mediaRefs,
      ).finally(() => engage()),
  });
  const aheadHref = useConversationDestination(
    turnBar.kind === "queued" ? turnBar.aheadConversation : null,
    master.data,
    homeConversation,
  );
  const failedEntry = turnBar.kind === "failed" && turnBar.message !== null
    ? threadEntries.find((entry) => entry.role === "operator" && entry.message === turnBar.message) ?? null
    : null;
  const serverTurn = master.data?.turn;
  // `turnState` retains the message id for working turns. For queued turns
  // it drops that id, so recover it only when its server-derived display
  // fields still match the same queued master turn (before its row fallback).
  const displayedTurnMessage =
    turn.kind === "working"
      ? turn.message
      : turn.kind === "queued" &&
          serverTurn?.state === "queued" &&
          turn.summary === serverTurn.summary &&
          turn.since === serverTurn.since
        ? serverTurn.message
        : undefined;
  const turnOrigin =
    master.status === "ok" &&
    !master.inFlight &&
    serverTurn !== undefined &&
    serverTurn !== null &&
    displayedTurnMessage !== undefined &&
    displayedTurnMessage === serverTurn.message &&
    serverTurn.app_origin != null &&
    serverTurn.conversation === serverTurn.app_origin.conversation_id
      ? serverTurn.app_origin
      : null;
  const step = useMemo(() => openStep(thread.data?.entries ?? []), [thread.data]);
  useCanvasFeed({
    conversation: homeConversation ?? null,
    surface: "home",
    composerKey: "home",
    items,
    loaded: loaded && !missing,
    wikiEnabled,
    // The turn must be this conversation's own: an app-origin turn is not.
    running: turn.kind === "working" && turnOrigin === null ? turn.message : null,
  });
  // CAD-2103: the browser is a hosted board's. A native board never feeds it,
  // so it never reads /api/browser. The operator's Home is the same
  // conversation the canvas is fed, so the card and tab follow it.
  useBrowserFeed(hosted === true ? (homeConversation ?? null) : null, activeTurn && turnOrigin === null, `${lastSeq(thread.data) ?? 0}:${thread.data?.pending?.length ?? 0}`);
  // The running turn's name-row activity anchors to this turn's own
  // message id — the item holding its newest stored entry (a pending
  // row has no stored entry yet, so its row is the anchor while it
  // waits). Once the terminal `turn_result` lands the daemon flips
  // `turn.state` off working and the indicator clears with the reply.
  // The inline typing bubble starts the moment the send begins: `submitting`
  // is the composer's own POST in flight (no stored entry to anchor on yet),
  // `working` the daemon's verified turn. A queued wait keeps the dock's
  // honest "behind a turn" line instead of claiming to type.
  // Hosted master state can describe another conversation's turn. Only
  // paint activity when the conversation-scoped projection owns it, and
  // never present a disconnected stream's last-known state as live.
  const hostedActivityCurrent = hosted !== true || (!streamReconnecting && (
    turn.kind === "working"
      ? (!stagingPaused && workingHere) || turnBar.kind === "approval"
      : turnBar.kind === "sending"
  ));
  const workingActivity =
    !hostedActivityCurrent ? null : turn.kind === "working"
      ? {
          message: turn.message,
          since: typeof turn.since === "number" ? turn.since : null,
          // Hosted boards report a running turn with `message: null`.
          unnamed: !turn.message,
        }
      : turn.kind === "submitting"
        // Once the send is stored, rows of its turn may land before the state
        // names it: this id makes them this turn, not an older one.
        ? { message: handoff, since: null }
        : null;

  // Live entries: the store opened on the newest page, so the stream
  // resumes after its last seq — never a replay of the history. On a
  // reconnect the subscription resumes with `?after=<last id>` and the
  // reducer dedupes by seq: no gaps, no repeats.
  const bindingRejected = useThreadStream(
    resources.masterThread,
    `/api/threads/${MASTER}/stream`,
    loaded && !missing && (master.data === null
      || !Object.hasOwn(master.data, "actor_identity")
      || thread.data?.conversation !== undefined),
    setLink,
    undefined,
    undefined,
    // CAD-2228: this stream's preview frames are the home conversation's
    // in-flight text, shown only while that conversation generates.
    homeConversation ?? null,
    showToolApprovals,
  );

  // Keep master_state honest: it follows the agents resource's
  // invalidations (turn boundaries land there) and the `master` stream
  // frame (CAD-1700: turn, queue, tool steps and permissions in any
  // conversation). A daemon that answered 501 (no master_state) stops the
  // follow — send/command refreshes still retry it explicitly.
  useEffect(() => {
    if (master.status !== "failed") void resources.masterState.refresh();
  }, [agents.data, master.status]);
  // A read already out may predate the stored send, so ask for one after it.
  // Before the refresh below, which would otherwise join this one. A turn the
  // state already names needs no read.
  const handoffUnread = master.data?.turn ? null : handoff;
  useEffect(() => {
    if (handoffUnread !== null) void resources.masterState.invalidate();
  }, [handoffUnread]);
  // Turn boundaries land on the thread stream before the agents row
  // moves — a `turn_result` or a queued `message` tail revalidates the
  // state immediately so the working row clears with the reply, not a
  // beat after it.
  const tailSeq = thread.data?.entries.at(-1)?.seq ?? 0;
  useEffect(() => {
    const tail = thread.data?.entries.at(-1);
    if (tail && (tail.kind === "turn_result" || tail.kind === "message")) {
      void resources.masterState.refresh();
    }
  }, [tailSeq]);
  // Opening Home marks its complete latest reply watermark, not a bounded tail.
  const homeReplySeq = thread.data?.replySeq ?? 0;
  useEffect(() => {
    if (homeReplySeq > 0) noteHomeSeen(homeReplySeq);
  }, [homeReplySeq]);

  const pendingActionCount = (permissionPending ? 1 : 0) + (latestStaging?.pending ? 1 : 0);
  const chatScroll = useChatAutoScroll({
    scrollRef,
    contentRef,
    items,
    resetKey: "home",
    streaming: workingActivity !== null || workingHere || turnBar.kind === "sending",
    layoutKey: limit,
    pendingActions: pendingActionCount,
  });

  // Publish `--dock-h` so the narrow-viewport Needs-you button clears the dock.
  const noopDockTail = useCallback(() => {}, []);
  useDockHeight(dockRef, scrollRef, noopDockTail);

  // A send pins before the pending row paints; the rAF glide runs smoothly.
  const engage = useCallback(() => {
    setSessionReset(false);
    chatScroll.engage();
    // A command's answer lasts until the next send; one still running stays.
    setCmds((c) => c.filter((x) => x.running));
  }, [chatScroll]);
  const sendPersonalRequest = useCallback(async (text: string) => {
    if (readOnly || block || homeConversation === undefined) throw new Error("Sending is unavailable.");
    engage();
    const receipt = await sendToMaster(text, newMessageId(), undefined, undefined, homeConversation);
    if (!receipt.ok) throw new Error(receipt.error);
  }, [readOnly, block, homeConversation, engage]);
  const homePersonalRevision =
    homeProjection?.scope === "personal" &&
    homeProjection.identity !== null &&
    typeof homeProjection.identity === "object" &&
    "revision" in homeProjection.identity &&
    typeof homeProjection.identity.revision === "number"
      ? homeProjection.identity.revision
      : null;
  const personalBootstrap = useHostedPersonalBootstrap(
    hosted === true && !readOnly && homeProjection?.scope === "personal",
    homeConversation ?? null,
    homePersonalRevision,
  );
  const actor = useConversationActor(
    master,
    operator === true && !readOnly,
    homeConversation ?? null,
    readOnly || !!block || homeConversation === undefined ? null : sendPersonalRequest,
    !readOnly,
    personalBootstrap.identity,
  );
  // The owner layout also carries workspace threads. Both the default Home
  // projection and the conversation-specific actor must attest this thread.
  const canManageReminders = hosted === true && !effectiveReadOnly &&
    !!viewerSub && !viewerSub.startsWith("operator-token:") &&
    thread.status === "ok" && !missing && !bindingRejected &&
    thread.data?.cloudWithheld == null && !thread.data?.cloudRefreshNeeded &&
    !!thread.data?.conversation && homeProjection?.scope === "personal" &&
    homeProjection.conversation_id === thread.data.conversation &&
    actor.scope === "personal" && actor.read.state === "ready";
  const reminderDeliveries = useMemo(
    () => canManageReminders ? reminderDeliveryVersions(thread.data?.entries ?? []) : null,
    [canManageReminders, thread.data?.entries],
  );
  // A native public board is also hosted, but its daemon returns a native
  // endpoint and no actor projection. Tenant Home needs a workspace projection
  // for this conversation; a missing tenant projection proves nothing.
  const nativePublicMaster = master.status === "ok" && master.data !== null &&
    !Object.hasOwn(master.data, "actor_identity") &&
    master.data.provider !== "cadence" && Boolean(master.data.endpoint_kind) &&
    master.data.endpoint_kind !== "durable_object";
  const agentSurfaceScope = useAgentSurfaceScope(
    operator === true && hosted !== null && loaded && !missing && thread.data?.cloudWithheld == null
      ? homeConversation ?? null
      : null,
    hosted === true && !nativePublicMaster,
  );
  const workspaceProfile = hosted === false || (hosted === true && operator === true && (
    nativePublicMaster || (homeProjection?.scope === "workspace" && homeProjection.conversation_id === homeConversation)
  ));
  const profileHref =
    actor.scope === "workspace" && actor.read.state === "ready" && masterRow && workspaceProfile
      ? `/agents/${MASTER}?tab=instructions`
      : personalAssistantProfileHref(actor.scope, actor.read, agents);
  const onRetrySend = useCallback(
    (
      message: string,
      text: string,
      refs?: ThreadRef[],
      attachments?: PendingAttachment[],
      conversation?: string,
    ) => {
      engage();
      void sendToMaster(text, message, refs, attachments, conversation);
    },
    [engage],
  );
  // Unified scroll controller handles wheel/touch/keyboard unpinning,
  // ResizeObserver on contentRef + scrollRef, and rAF live-tail glides.


  const handBackWithdrawn = useCallback((r: MasterCommandResult) => {
    if (!r.withdrawn?.length) return;
    const withdrawn = r.withdrawn;
    const state = resources.masterThread.get().data;
    if (state) {
      resources.masterThread.write((current) =>
        failWithdrawn(current ?? state, withdrawn, t("Withdrawn when the turn was stopped. Retry to send it again."), newMessageId),
      );
    }
    // A message sent from another tab has no row here to hand back.
    if (!state || withdrawn.some((message) => !state.pending.some((row) => row.message === message))) {
      // Its own card: the caller's card is about to take the command's result.
      const id = ++cmdSeq.current;
      setCmds((c) => [...c, { id, name: "stop", ok: true, text: t("A queued message was withdrawn too. Send it again if you still need it.") }]);
    }
  }, [t]);

  /** One `/` verb → the board's command route; its answer is a card. */
  const runCommand = useCallback(
    (name: string, arg: string): boolean | void => {
      const id = ++cmdSeq.current;
      if (name === "help") {
        setCmds((c) => [...c, { id, name, ok: true, text: t(helpText(offered)) }]);
        return arg ? false : undefined;
      }
      if (name === "wiki") {
        if (!wikiEnabled) {
          setCmds((c) => [
            ...c,
            { id, name, unavailable: true, text: t("This command isn't available in this workspace. `/help` lists what is.") },
          ]);
          return arg ? false : undefined;
        }
        const query = arg.trim();
        openWikiView({
          mode: "search",
          query,
          title: query ? `“${query}”` : t("Wiki search"),
        });
        return;
      }
      const known = SLASH_COMMANDS.find((c) => c.name === name);
      if (!known) {
        setCmds((c) => [
          ...c,
          { id, name, ok: false, text: `Unknown command — \`/help\` lists what the master accepts.` },
        ]);
        return false;
      }
      if (!offered.includes(known)) {
        setCmds((c) => [
          ...c,
          { id, name, unavailable: true, text: t("This command isn't available in this workspace. `/help` lists what is.") },
        ]);
        return arg ? false : undefined;
      }
      // `/new hire starts Monday` is a sentence, not a request to start over.
      if (arg && known.arg === undefined) {
        setCmds((c) => [
          ...c,
          { id, name, notRun: true, text: t("This command takes nothing after its name, so it did not run.") },
        ]);
        return false;
      }
      if (name === "permissions") {
        setCmds((c) => [...c, { id, name, ok: true, kind: "permissions" }]);
        return;
      }
      if (name === "new") {
        setCmds((c) => c.filter((x) => x.running));
        api
          .masterCommand(name)
          .then((r) => {
            handBackWithdrawn(r);
            if (r.ok) {
              setSessionReset(true);
              chatScroll.scrollToTail("jump");
            } else {
              const { text, value } = fmtCommandResult(r);
              setCmds((c) => [...c, { id, name, running: false, ok: false, text, value }]);
            }
            void resources.masterState.refresh();
            void resources.masterThread.refresh();
          })
          .catch((e: ApiError) =>
            setCmds((c) => [...c, { id, name, running: false, ok: false, text: e.message ?? String(e) }]),
          );
        return;
      }
      setCmds((c) => [...c, { id, name, arg: arg || undefined, running: true }]);
      api
        .masterCommand(name, arg || undefined)
        .then((r) => {
          handBackWithdrawn(r);
          const { text, value } = fmtCommandResult(r);
          setCmds((c) =>
            c.map((x) => (x.id === id ? { ...x, running: false, ok: r.ok, text, value } : x)),
          );
          // Mutations move the session — refresh the chips/state, and the
          // thread after `/new` (the session restart lands entries too).
          void resources.masterState.refresh();
          if (known.kind === "act" || known.kind === "set") void resources.masterThread.refresh();
        })
        .catch((e: ApiError) =>
          setCmds((c) =>
            c.map((x) =>
              x.id === id ? { ...x, running: false, ok: false, text: e.message ?? String(e) } : x,
            ),
          ),
        );
    },
    [offered, t, handBackWithdrawn, wikiEnabled, chatScroll],
  );

  const runTurnCommand = useCallback((command: "stop" | "cancel", message: string) => {
    if (writeBlock !== null) return;
    const id = ++cmdSeq.current;
    api
      .masterCommand(command, undefined, undefined, message)
      .then((r) => {
        void resources.masterState.refresh();
        handBackWithdrawn(r);
        if (!r.ok) setCmds((c) => [...c, { id, name: command, ok: false, text: "The master did not accept the command." }]);
      })
      .catch((e: ApiError) => setCmds((c) => [...c, { id, name: command, ok: false, text: e.message }]));
  }, [writeBlock, handBackWithdrawn]);

  const onEarlier = useCallback(() => {
    const step = earlierStep(resources.masterThread, threadReader(MASTER), limit);
    if (step === null || step.kind === "complete") return;
    if (step.kind === "widen") {
      chatScroll.captureAnchor();
      setLimit((l) => l + WINDOW);
      return;
    }
    setLoadingEarlier(true);
    step.page
      .then((older) => {
        chatScroll.captureAnchor();
        step.land(older);
        setLimit((l) => l + WINDOW);
      })
      .catch(() => undefined)
      .finally(() => setLoadingEarlier(false));
  }, [limit, chatScroll]);

  const showNotStarted = status.kind === "absent" || status.kind === "stopped";
  const empty = loaded && !missing && items.length === 0;
  const rawBootstrapIdentity =
    !readOnly && actor.scope === "personal" && personalBootstrap.bootstrap === "pending"
      ? personalBootstrap.identity ?? (actor.read.state === "ready" ? actor.read.identity : null)
      : null;
  // Stage 1 (Avatar + Name card) hides once a name is saved while keeping
  // `bootstrap === "pending"` for Stage 2's interactive company/personal setup.
  const bootstrapCardIdentity =
    rawBootstrapIdentity !== null && rawBootstrapIdentity.name === null
      ? rawBootstrapIdentity
      : null;
  const roleHint = readRoleFromLocation();
  const showHomeWaPair =
    thread.data?.cloudWithheld == null && workspaceEmpty && empty && !showNotStarted;

  /** Ask master: a prefilled draft with the row's subject as refs —
   *  never sends; the operator reviews it in the composer. */
  const onAsk = (need: HomeNeed, lead?: string) => {
    const draft = askDraft(need, lead, hosted === false ? undefined : t("what should we do?"));
    setSeed((s) => ({ text: draft.text, refs: draft.refs, n: s.n + 1 }));
  };

  const focusHomeComposer = useCallback(() => focusComposerById(dockRef.current, HOME_COMPOSER_ID), []);

  const focusApprovalBar = useCallback(() => focusApprovalBarIn(dockRef.current), []);

  const rejectAndReplyDraft = useCallback(
    (command: string) => {
      if (effectiveReadOnly) return;
      const existing = composerDraftState("home").text;
      setComposerDraft("home", appendRejectReplyDraft(existing, command));
      focusHomeComposer();
    },
    [effectiveReadOnly, focusHomeComposer],
  );

  const fillComposer = useCallback(
    (text: string) => {
      if (effectiveReadOnly) return;
      setComposerDraft("home", appendComposerDraft(composerDraftState("home").text, text));
      focusHomeComposer();
    },
    [effectiveReadOnly, focusHomeComposer],
  );

  const sendStarterPrompt = useCallback(
    async (text: string) => {
      if (sendingStarterRef.current) return;
      if (!preparing && !readOnly && !block && !canStop) {
        sendingStarterRef.current = true;
        setSendingStarter(text);
        const messageId = newMessageId();
        try {
          engage();
          const receipt = await sendToMaster(
            text,
            messageId,
            undefined,
            undefined,
            attachDestination?.conversation,
          );
          if (!receipt.ok) {
            discard(messageId);
            setSeed((s) => ({ text, n: s.n + 1 }));
          }
        } catch {
          discard(messageId);
          setSeed((s) => ({ text, n: s.n + 1 }));
        } finally {
          sendingStarterRef.current = false;
          if (mountedRef.current) setSendingStarter(null);
        }
        return;
      }
      setSeed((s) => ({ text, n: s.n + 1 }));
    },
    [preparing, readOnly, block, canStop, engage, attachDestination?.conversation],
  );

  const latestLabel = !chatScroll.pill.show
    ? ""
    : chatScroll.pill.kind === "action_required"
      ? t("Action required")
      : chatScroll.pill.kind === "unseen"
        ? jumpLabel(chatScroll.unseen, t)
        : chatScroll.pill.kind === "streaming"
          ? t("Generating…")
          : t("Jump to latest");

  return (
    <AssistantActorProvider actor={actor}>
    <PermissionEnabledContext.Provider value={hosted === false}>
    <PermissionReplyContext.Provider value={!effectiveReadOnly ? rejectAndReplyDraft : null}>
    <ComposerFillContext.Provider value={!effectiveReadOnly ? fillComposer : null}>
    <PdfPageTarget.Provider value={canCapturePdfPages && attachDestination
      ? { key: "home", destination: attachDestination }
      : null}>
    {/* CAD-2364: answers name the rail's staged writes as chips that open its review card. */}
    <StagedSourceContext.Provider value={decisions ? homeDecisions : null}>
    <AttachmentNamesContext.Provider value={homeAttachmentNames}>
    <main
      className="home-workspace home-master px-4 lg:px-8 sm:pt-5 pb-3 w-full min-w-0 grid gap-5 grid-rows-[minmax(0,1fr)] rail:grid-cols-[minmax(0,1fr)_minmax(0,24rem)] flex-1 min-h-0"
    >
      {/* The rail is its own column (CAD-574), bounded by the panel's
          height (CAD-600): its `rail-scroll` scrolls independently of
          the thread, and the dock never moves. */}
      <aside className="absolute rail:static min-w-0 rail:order-2 rail:h-full rail:min-h-0">
        <NeedsRail
          overview={overview}
          managedDelivery={managedDelivery}
          documentFollowUps={documentFollowUps}
          templateRail={templateRail}
          templateCount={templateCount}
          templateList={templateList}
          hasLiveAgents={
            (agents.data?.agents ?? []).some((a) => a.running > 0) ||
            (agents.data?.feed_items ?? []).some(
              (item) => item.state === "working" || item.state === "monitoring",
            )
          }
          readOnly={readOnly}
          canLocalDispatch={canLocalDispatch}
          scopedHost={hosted !== false}
          hostedRoster={hosted === false ? undefined : agents.data ?? null}
          onOpenIssue={onOpenIssue}
          onToast={onToast}
          permissionsHref={permissionsHref}
          onAsk={onAsk}
          onOpenDecision={onOpenDecision}
          decisions={decisions}
          streamHealthy={streamHealthy}
          deepLinkActionId={deepLinkActionId}
          onClearDeepLinkAction={onClearDeepLinkAction}
          highlightApprovals={railFocusSeq}
          onAskFeedItem={!effectiveReadOnly ? (item) => setSeed((s) => ({
            text: `Check in with ${item.alias}${item.ticket_id ? ` on ${item.ticket_id}` : ""}. Latest update (${item.state_label}): ${item.latest_action}. What is the current progress, and does anything need my input?`,
            refs: [], n: s.n + 1,
          })) : undefined}
          onSteerFeedItem={!effectiveReadOnly ? (item, note) => setSeed((s) => ({
            text: `Steer ${item.alias}${item.ticket_id ? ` on ${item.ticket_id}` : ""}: ${note}`,
            refs: [], n: s.n + 1,
          })) : undefined}
          onSent={engage}
        />
      </aside>

      <section className="min-w-0 rail:order-1 flex flex-col min-h-0 gap-4" aria-label={t("master thread")}>
        <SinceCard onOpenIssue={onOpenIssue} hosted={hosted} />

        {/* CAD-600: the conversation panel — the master's header, the
            thread scrolling inside it, and the composer docked to its
            bottom. It fills the height below the board header; the page
            itself never scrolls for the chat. */}
        <div className="relative flex-1 min-h-0 flex flex-col" data-chat-panel>
          <div
            className="master-heading assistant-heading pb-2.5 border-b border-ink-700/70"
            data-assistant-identity={actor.scope ?? undefined}
            data-identity-state={actor.read.state}
          >
            <div className="assistant-heading-text">
              <div className="assistant-heading-name">
                <h1 className="text-section font-semibold text-ink-100" data-assistant-name>
                  <AssistantAboutButton className="assistant-identity-trigger" profileHref={profileHref} contextUsage={master.data?.context}>
                    <AssistantFace size={30} active={status.kind === "running"} />
                    <span className="assistant-identity-name">{displayName(actor.read, actor.scope, t)}</span>
                    <IconCaret size={11} className="assistant-identity-chevron" />
                  </AssistantAboutButton>
                </h1>
                <span className={`chip chip-sans ${headerChip.tone}`} data-assistant-status>
                  {headerChip.label}
                </span>
                {actor.scope === "personal" && personalBootstrap.bootstrap === "pending" && (
                  <span className="text-micro text-ink-500">{t("first-time setup")}</span>
                )}
                <MasterChips master={master.data} row={masterRow} readOnly={readOnly} canPickModel={false} showEffort={false} />
              </div>
              {actor.scope === "workspace" && <p className="assistant-scope">{scopeDescriptor(actor.scope, t)}</p>}
            </div>
            <div className="assistant-heading-actions">
              {!missing && homeConversation && (
                <ConversationIdCopy key={homeConversation} id={homeConversation} workspaceId={supportWorkspaceId} />
              )}
              {compactHome && chatScroll.pill.show && (
                <button
                  type="button"
                  className="newpill"
                  data-jump-to-latest
                  data-kind={chatScroll.pill.kind}
                  aria-label={latestLabel}
                  onClick={(event) => {
                    if (document.activeElement === event.currentTarget) {
                      scrollRef.current?.focus({ preventScroll: true });
                    }
                    chatScroll.jumpToLatest();
                  }}
                >
                  <span aria-hidden="true">↓</span>{" "}
                  {chatScroll.pill.kind === "streaming"
                    ? t("Generating…")
                    : t("Latest")}{chatScroll.unseen > 0 ? ` · ${chatScroll.unseen}` : ""}
                </button>
              )}
              {!readOnly && actor.scope === "personal" && personalBootstrap.bootstrap === "deferred" && (
                <button
                  type="button"
                  className="lnk text-label"
                  disabled={personalBootstrap.resuming}
                  onClick={() => void personalBootstrap.resume()}
                >
                  {t("Finish setup")}
                </button>
              )}
              <BrowserHeaderToggle />
            </div>
          </div>

          {setupNotice}

          {thread.status === "failed" && (
            <div className="card px-3.5 py-3 mt-3 text-label text-fail break-words" role="alert">
              {t("The thread could not be read —")} {thread.error}{" "}
              <button className="lnk" onClick={() => void resources.masterThread.refresh()}>
                {t("Retry")}
              </button>
            </div>
          )}

          <div className="chat-scroll-wrap">
            <div
              className="chat-scroll min-h-0 flex-1 overflow-y-auto pt-3"
              ref={scrollRef}
              onScroll={chatScroll.onScroll}
              tabIndex={compactHome ? 0 : undefined}
              data-chat-scroll
            >
              <div className="chat-scroll-content" ref={contentRef} data-scroll-content>
                {!loaded && thread.status !== "failed" && (
                  <p className="text-label text-ink-500">{t("Reading the thread…")}</p>
                )}
                <CloudContentNotice withheld={thread.data?.cloudWithheld} />
                {showHomeWaPair && roleHint === "whatsapp-cs" && (
                  <HomeWhatsAppPairCard defaultOpen disabled={!!block || preparing} />
                )}
                {thread.data?.cloudWithheld == null && bootstrapCardIdentity !== null && (
                  <AssistantBootstrapCard
                    identity={bootstrapCardIdentity}
                    onComplete={personalBootstrap.complete}
                    onDefer={personalBootstrap.defer}
                  />
                )}
                {showHomeWaPair && roleHint !== "whatsapp-cs" && (
                  <HomeWhatsAppPairCard defaultOpen={false} disabled={!!block || preparing} />
                )}
                {thread.data?.cloudWithheld == null && showNotStarted && items.length === 0 && bootstrapCardIdentity === null && (
                  <div className="chat-empty">
                    <NotStarted status={status} hosted={hosted} />
                  </div>
                )}
                {thread.data?.cloudWithheld == null && empty && !showNotStarted && (
                  <div className="chat-empty">
                    {workspaceEmpty && bootstrapCardIdentity === null ? (
                      <Day0WelcomeCard
                        sending={sendingStarter}
                        onPick={(prompt) => void sendStarterPrompt(prompt)}
                        disabled={!!block || preparing}
                      />
                    ) : (
                      <Examples
                        compact={bootstrapCardIdentity !== null}
                        sending={sendingStarter}
                        onPick={(prompt) => void sendStarterPrompt(prompt)}
                        disabled={!!block || preparing}
                        workspaceEmpty={workspaceEmpty}
                      />
                    )}
                  </div>
                )}

                <ImageConversation.Provider value={homeConversation ?? null}>
                <AgentSurfaceScopeContext.Provider value={agentSurfaceScope}>
                <PrivateRemindersContext.Provider value={reminderDeliveries}>
                <ThreadList
                  items={items}
                  conversation={homeConversation ?? null}
                  limit={limit}
                  moreBefore={moreBefore}
                  loadingEarlier={loadingEarlier}
                  onEarlier={onEarlier}
                  readOnly={effectiveReadOnly}
                  hosted={hosted === true}
                  onOpenIssue={onOpenIssue}
                  liveAfter={liveAfter.current ?? 0}
                  onRetry={onRetrySend}
                  onReusePrompt={
                    !effectiveReadOnly && !block
                      ? (text, refs) => {
                          setSeed((s) => ({ text, refs, n: s.n + 1 }));
                          focusHomeComposer();
                        }
                      : undefined
                  }
                  onRerunPrompt={
                    !effectiveReadOnly && !block && homeConversation !== undefined
                      ? (text, refs) => {
                          if (isTurnBusy) return;
                          engage();
                          void sendToMaster(text, newMessageId(), refs, undefined, homeConversation);
                        }
                      : undefined
                  }
                  turnBusy={isTurnBusy}
                  working={workingActivity}
                  queued={(master.data?.queue ?? []).map((q) => q.message)}
                  stale={streamReconnecting && activeTurn}
                />
                </PrivateRemindersContext.Provider>
                </AgentSurfaceScopeContext.Provider>
                </ImageConversation.Provider>
                <CredentialRequestList conversationId={homeConversation} enabled={credentialRequestsEnabled} className="mx-1" />
                <PrivateAppReviewCards enabled={decisions && !effectiveReadOnly && hosted === true} revision={lastSeq(thread.data) ?? 0} />
                {sessionReset && (
                  <div className="day-sep" data-session-reset>
                    <span>{t("New session")}</span>
                  </div>
                )}
                {cmds.map((c) => (
                  <CmdCard
                    key={c.id}
                    cmd={c}
                    onOpenIssue={onOpenIssue}
                    readOnly={effectiveReadOnly}
                    permissionsHref={permissionsHref}
                  />
                ))}
              </div>
            </div>

            {/* Keep the live region mounted so its updated text is announced. */}
            <span role="status" aria-live="polite" className="sr-only">
              {latestLabel}
            </span>
            {!compactHome && chatScroll.pill.show && (
              <button
                type="button"
                className="newpill"
                onClick={() => {
                  if (chatScroll.pill.kind === "action_required") {
                    const card = scrollRef.current?.querySelector<HTMLElement>("[data-permission-status='pending'], [data-staged-review]");
                    chatScroll.revealElement(card ?? null);
                  } else {
                    chatScroll.jumpToLatest();
                  }
                }}
                data-jump-to-latest
                data-kind={chatScroll.pill.kind}
              >
                {(chatScroll.pill.kind === "streaming" || chatScroll.pill.kind === "action_required") && (
                  <span className="newpill-dot" aria-hidden="true" />
                )}
                <span aria-hidden="true">↓</span> {latestLabel}
              </button>
            )}
          </div>

          <div className="chatdock" ref={dockRef} data-chat-dock>
            {trialStatus && trialStatus.urgent && !trialStatus.exhausted && !nudgeDismissed && (
              <div className="home-trial-nudge" role="status" data-trial-nudge>
                <span>
                  {trialStatus.daysLeft !== null && trialStatus.daysLeft <= 3
                    ? t("{pct}% of trial used · {days}d left").replace("{pct}", String(trialStatus.usedPercent)).replace("{days}", String(trialStatus.daysLeft))
                    : t("{pct}% of trial allowance used").replace("{pct}", String(trialStatus.usedPercent))}
                </span>
                <span className="home-trial-nudge-actions">
                  <Link
                    href={upgradeHref("home_nudge")}
                    className="btn btn-primary btn-sm"
                    onClick={() => trackUpgradeEvent("upgrade_cta_clicked", "home_nudge")}
                  >
                    {t("Upgrade plan")}
                  </Link>
                  <button
                    type="button"
                    className="home-trial-nudge-dismiss"
                    aria-label={t("Dismiss")}
                    onClick={() => {
                      setNudgeDismissed(true);
                      try {
                        sessionStorage.setItem("cadence-trial-nudge-dismissed", "1");
                      } catch {
                        // Ignore private-mode storage refusals.
                      }
                    }}
                  >
                    ×
                  </button>
                </span>
              </div>
            )}
            {/* The transcript already shows Home's pending send and assistant
                activity. Keep the dock bar for other turn statuses and actions. */}
            <TurnBar
              state={turnBar}
              hideSending
              reconnecting={streamReconnecting && activeTurn}
              actions={{
                onCancel: writeBlock === null ? (message) => runTurnCommand("cancel", message) : undefined,
                onUpgrade: canUpgrade
                  ? () => {
                      trackUpgradeEvent("upgrade_cta_clicked", "turnbar_402");
                      navigate(upgradeHref("turnbar_402"));
                    }
                  : undefined,
                onSwitchModel:
                  writeBlock === null && modelState.canPickModel
                    ? () => {
                        openComposerModelPicker(dockRef.current);
                      }
                    : undefined,
                onCompact:
                  writeBlock === null && offered.some((c) => c.name === "compact")
                    ? () => {
                        engage();
                        runCommand("compact", "");
                      }
                    : undefined,
                onNewChat:
                  writeBlock === null && offered.some((c) => c.name === "new")
                    ? () => {
                        engage();
                        runCommand("new", "");
                      }
                    : undefined,
                onReconnect:
                  writeBlock === null
                    ? () => navigate(routePath({ screen: "settings", section: "connections" }))
                    : undefined,
                onRetry:
                  writeBlock === null && failedEntry !== null
                    ? () => {
                        engage();
                        const payload = failedEntry.payload ?? {};
                        const list = (key: string) => (Array.isArray(payload[key]) ? (payload[key] as unknown[]) : []);
                        const refs = list("refs").flatMap((item) => {
                          const r = item as { kind?: unknown; id?: unknown };
                          return typeof r.kind === "string" && typeof r.id === "string"
                            ? [{ kind: r.kind, id: r.id }]
                            : [];
                        });
                        const attachments = list("attachments").flatMap((item): PendingAttachment[] => {
                          const a = item as { id?: unknown; name?: unknown; size?: unknown; mime?: unknown };
                          return typeof a.id === "string"
                            ? [{
                                id: a.id,
                                ...(typeof a.name === "string" ? { name: a.name } : {}),
                                ...(typeof a.size === "number" ? { size: a.size } : {}),
                                ...(typeof a.mime === "string" ? { mime: a.mime } : {}),
                              }]
                            : [];
                        });
                        const mediaRefs = list("media_refs").flatMap((item) => {
                          if (!item || typeof item !== "object") return [];
                          const ref = item as Record<string, unknown>;
                          return typeof ref.asset_id === "string" && typeof ref.revision === "number" && typeof ref.sha256 === "string"
                            ? [{ asset_id: ref.asset_id, revision: ref.revision, sha256: ref.sha256 }]
                            : [];
                        });
                        const conversation =
                          typeof payload.conversation === "string" ? payload.conversation : undefined;
                        void sendToMaster(failedEntry.text, newMessageId(), refs, attachments.length ? attachments : undefined,
                          conversation, undefined, mediaRefs.length ? mediaRefs : undefined);
                      }
                    : undefined,
                onView: turnBar.kind === "queued" && aheadHref !== null
                  ? aheadHref === "/" ? chatScroll.jumpToLatest : () => window.location.assign(aheadHref)
                  : undefined,
                onReview: () => {
                  const card = scrollRef.current?.querySelector<HTMLElement>("[data-permission-status='pending'], [data-staged-review]");
                  if (card) {
                    chatScroll.revealElement(card);
                    return;
                  }
                  setRailFocusSeq((n) => n + 1);
                },
              }}
              permission={
                pendingPermission !== null
                  ? {
                      request: pendingPermission,
                      readOnly: effectiveReadOnly,
                      onRejectAndReply: (req) => rejectAndReplyDraft(req.command),
                      onFocusComposer: focusHomeComposer,
                    }
                  : null
              }
            />
            {/* Another conversation's turn (an app's), with its link: Home's
                own turn is the turn bar above. */}
            {turnBar.kind === "idle" && (
              <WorkingRow
                turn={turn}
                appOrigin={turnOrigin}
                step={step}
                resolveAppPath={resolveAppPath}
              />
            )}
            <Composer
              preparing={preparing}
              block={preparing ? null : block}
              blockKind={writeBlock !== null ? "readonly" : "unavailable"}
              blockedPlaceholder={writeBlock !== null ? "Read-only · Sending is unavailable" : "Assistant is currently unavailable…"}
              seed={seed}
              onCommand={runCommand}
              commands={offered}
              onSent={engage}
              stop={canStop ? { onStop: () => { if (runningMessage) runTurnCommand("stop", runningMessage); } } : null}
              midRun={
                canStop
                  ? {
                      queuedCount: midRunQueue.queuedCount,
                      onClearQueue: midRunQueue.clear,
                      onSteerNow: (send) =>
                        sendToMaster(
                          send.body,
                          newMessageId(),
                          send.refs,
                          send.attachments,
                          attachDestination?.conversation,
                          undefined,
                          send.mediaRefs,
                        ).then(() => {}),
                      onQueueNext: (send) => {
                        midRunQueue.enqueue(send, newMessageId(), Date.now());
                      },
                      onSeparateTask: (send) =>
                        sendToMaster(
                          `/new ${send.body}`,
                          newMessageId(),
                          send.refs,
                          send.attachments,
                          attachDestination?.conversation,
                          undefined,
                          send.mediaRefs,
                        ).then(() => {}),
                    }
                  : null
              }
              textareaId={HOME_COMPOSER_ID}
              onArrowUpEmpty={turnBar.kind === "approval" && pendingPermission !== null ? focusApprovalBar : undefined}
              mentionCandidates={homeMentionCandidates}
              allowNote
              attachEnabled={canAttach}
              attachDestination={attachDestination}
              modelPicker={{
                ...modelState.modelPicker,
                loading: modelLoading,
                row: masterRow,
                conversation: hosted ? (homeConversation ?? undefined) : undefined,
              }}
              attachReason={readOnly
                ? t("The board is read-only.")
                : missing
                  ? t("The Master conversation is unavailable.")
                  : t("A Home conversation must be ready before attaching files.")}
            />
          </div>
        </div>
      </section>
    </main>
    </AttachmentNamesContext.Provider>
    </StagedSourceContext.Provider>
    </PdfPageTarget.Provider>
    </ComposerFillContext.Provider>
    </PermissionReplyContext.Provider>
    </PermissionEnabledContext.Provider>
    </AssistantActorProvider>
  );
}
