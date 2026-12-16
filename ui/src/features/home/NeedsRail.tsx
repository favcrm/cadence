import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useWriteBlock } from "../auth/WriteGate";
import type { HomeOverview } from "../../lib/useDeferredOverview";
import type { AgentFeedItem, AgentsPayload, DocumentFollowUps, HostedLocalAssignmentTodo, ManagedDeliveryTarget } from "../../lib/types";
import { activityTimeMs } from "../../lib/fmt";
import { ageWords, kindSpec, stagedNeed, todoSplit, updateTitle, withStaged, type HomeNeed } from "./needs";
import StagedWriteDetail, { noticeText } from "../decisions/StagedWriteDetail";
import { ageText, countNonLegacyRequests, externalToolReceipt, failureReason, hasPendingExternalUncertainty, isExternalToolDecision, isLegacyExternalRequest, isUncertain, isolate, outcomeOf, reasonText, titleOf, type StagedWrite } from "../decisions/stagedWrite";
import { mcpActivitySubject, mcpActivityTitle } from "../decisions/mcpActivity";
import { homeDecisions, useDecisions } from "../decisions/useDecisions";
import AgentUpdates from "./AgentUpdates";
import { useTranslate } from "../../lib/locale";
import { READ_ONLY_COPY } from "./AnswerForm";
import TodoCard from "./TodoCard";
import { RailCard } from "./RailCard";
import { LiveJobCard } from "./LiveJobCard";
import RailTodoDrawer, { type RailTodoTarget } from "./RailTodoDrawer";
import RailFeedDrawer, { canCheckActivityReceipt, type RailFeedTarget } from "./RailFeedDrawer";
import {
  feedBucketForState,
  feedCategoriesForItem,
  feedToneForState,
  isLiveFeedState,
  sortLiveFeedItems,
} from "./feedRailModel";
import {
  coveredAttentionIssueIds,
  decidedWriteStatusLabel,
  dedupeAttentionFeedItems,
  FEED_CATEGORY_ORDER,
  feedCategoriesForDecidedWrite,
  feedCategoriesForInfoNeed,
  formatRailErrorTitle,
  formatRailSourceLabel,
  localAssignmentPresentation,
  sortUnifiedTodos,
  stagedApprovalGroupKey,
  TODO_CATEGORY_ORDER,
  todoCategoryForNeed,
  waitingRoutineReason,
  type FeedCategory,
  type FeedCategoryKey,
  type TodoCategory,
  type TodoCategoryKey,
  type UnifiedTodoItem,
} from "./railModel";
import StagedApprovalCard from "./StagedApprovalCard";
import { decisionReviewHead, nextDecisionToken, type HomeDecisionOpen } from "../../lib/workItems";
import {
  beginTodoVisit,
  decideRoutine,
  doneTodo,
  hideTodo,
  isLocalAssignmentReviewed,
  localAssignmentFingerprint,
  marksFor,
  reconcileLocalAssignments,
  useTodoLocal,
} from "./todoLocal";
import { resources } from "../../lib/resources";
import type { HostedTemplateList, HostedTemplateRail } from "../templates/HostedTemplateReview";
import DrawerShell from "../app-shell/shared/DrawerShell";
import Link from "../../ui/Link";
import { HostedDeliveryActivityDrawer } from "./HostedMergeGate";
import { deliveryTargetKey, type ManagedDeliveryActivity } from "./useManagedDeliveryActivity";

export { NeedMenu } from "./NeedMenu";

export type DocumentFollowUpState = DocumentFollowUps | { status: "loading" };

const APPROVAL_PREVIEW = 3;
const ATTENTION_PREVIEW = 5;
const LIVE_PREVIEW = 3;
const RAIL_WIDTH = 1100;
type ActivityFilter = FeedCategory | "tickets" | "workspace";
type DeliveryCard = ManagedDeliveryActivity["cards"][number];
const NO_DELIVERY_CARDS: readonly DeliveryCard[] = [];
const NO_DELIVERY_FAILURES: ManagedDeliveryActivity["failures"] = [];
const LOADING_ASSIGNMENT_TARGET = { kind: "local_assignment_loading" } as const;
type FeedOpenTarget = Exclude<RailFeedTarget, { kind: "missing_receipt" }>;
type FeedSelection = Exclude<FeedOpenTarget, { kind: "staged_receipt" }>
  | { kind: "staged_receipt"; id: string; checkable: boolean };

interface ActivityEntry {
  at: number;
  categories: readonly FeedCategoryKey[];
  scope: "tickets" | "workspace";
  row: ReactNode;
}

function ageAt(at: number): string | undefined {
  return at > 0 ? ageWords((Date.now() - at) / 1000) : undefined;
}

/** One Home activity rail; at narrow widths the same list opens in DrawerShell. */
export default function NeedsRail({
  overview,
  documentFollowUps,
  managedDelivery,
  readOnly,
  canLocalDispatch = false,
  scopedHost = false,
  hostedRoster,
  onOpenIssue,
  onToast,
  permissionsHref,
  onAsk,
  onOpenDecision,
  onAskFeedItem,
  onSteerFeedItem,
  onSent,
  decisions: decisionsOn = false,
  templateRail,
  templateCount,
  templateList,
  hasLiveAgents = false,
  streamHealthy = false,
  deepLinkActionId = null,
  onClearDeepLinkAction,
  highlightApprovals = 0,
}: {
  /** Only Master Home supplies the existing operator overview. */
  overview?: HomeOverview;
  documentFollowUps?: DocumentFollowUpState;
  managedDelivery?: ManagedDeliveryActivity;
  readOnly: boolean;
  canLocalDispatch?: boolean;
  scopedHost?: boolean;
  hostedRoster?: AgentsPayload | null;
  onOpenIssue?: (id: string) => void;
  onToast?: (msg: string) => void;
  /** Settings → Master permissions, where the standing "Always" rules live. */
  permissionsHref?: string;
  onAsk?: (need: HomeNeed, lead?: string) => void;
  /** Open a reading item in the shared detail (App owns the one mount). */
  onOpenDecision?: (open: HomeDecisionOpen) => void;
  onAskFeedItem?: (item: AgentFeedItem) => void;
  /** Seed the Home composer with an inline steer note for a live feed item. */
  onSteerFeedItem?: (item: AgentFeedItem, note: string) => void;
  /** A "Fix it" reached Master: Home pins the chat to the sent message. */
  onSent?: () => void;
  /** CAD-2186: also read the owner's staged decisions (`/api/assist/actions`) and
   *  list them in To do. Off for a board with no such route or a non-owner. */
  decisions?: boolean;
  templateRail?: HostedTemplateRail;
  templateCount?: number;
  templateList?: HostedTemplateList;
  /** Live running agents known from the parent workspace roster. */
  hasLiveAgents?: boolean;
  /** The same stream health check that gates background recovery reads. */
  streamHealthy?: boolean;
  /** CAD-2825: staged action ID from `/?action=<actionId>` deep-link. */
  deepLinkActionId?: string | null;
  onClearDeepLinkAction?: () => void;
  /** Incrementing signal from TurnBar to focus Pending approval in Activity. */
  highlightApprovals?: number;
}) {
  const [expanded, setExpanded] = useState(false);
  const [liveExpanded, setLiveExpanded] = useState(false);
  const [attentionExpanded, setAttentionExpanded] = useState(false);
  const [inlineOpenId, setInlineOpenId] = useState<string | null>(null);
  const [todoFilter, setTodoFilter] = useState<TodoCategory>("all");
  const [highlightPin, setHighlightPin] = useState(false);
  const [feedFilter, setFeedFilter] = useState<ActivityFilter>("all");
  const [todoTarget, setTodoTarget] = useState<RailTodoTarget | null>(null);
  const [feedTarget, setFeedTarget] = useState<FeedSelection | null>(null);
  const [deliveryTarget, setDeliveryTarget] = useState<(ManagedDeliveryTarget & { head: string }) | null>(null);

  const block = useWriteBlock(readOnly);
  const t = useTranslate();
  const privateHome = overview === undefined;
  const overviewData = overview?.data;
  const assignmentRead = overview?.assignmentRead;
  const deliveryCards = !readOnly ? managedDelivery?.cards ?? NO_DELIVERY_CARDS : NO_DELIVERY_CARDS;
  const deliveryUnchecked = !readOnly && managedDelivery?.hasUncheckedTargets === true;
  const deliverySlowCount = readOnly ? 0 : managedDelivery?.slowReadCount ?? 0;
  const deliveryFailures = !readOnly ? managedDelivery?.failures ?? NO_DELIVERY_FAILURES : NO_DELIVERY_FAILURES;
  const activeDeliveryTarget = deliveryTarget && !readOnly && managedDelivery?.targets.some(
    (target) => deliveryTargetKey(target) === deliveryTargetKey(deliveryTarget),
  ) ? deliveryTarget : null;
  const pendingDocuments = documentFollowUps?.status === "ready" && !readOnly ? documentFollowUps.pending : [];
  const recentDocuments = documentFollowUps?.status === "ready" ? documentFollowUps.recent : [];
  const split = todoSplit(overviewData?.needs_me);
  const { updates, decided } = split;
  const staged = useDecisions(decisionsOn);
  const local = useTodoLocal();
  // A new visit to Home: earlier decided and sent marks stop applying.
  useLayoutEffect(() => { if (!privateHome) beginTodoVisit(); }, [privateHome]);
  const waitingRoutines = (overviewData?.routine_needs ?? []).filter((r) => !local.decidedRoutines.has(r.id));
  const routineProposals = (overviewData?.routine_proposals ?? []).filter((p) => !local.decidedRoutines.has(p.id));
  const routineStepHolds = (overviewData?.routine_step_holds ?? []).filter((run) => !local.decidedRoutines.has(run.id));

  const stagedById = useMemo(
    () => new Map(staged.pending.map((write) => [write.id, write])),
    [staged.pending],
  );

  const { stagedCards, pendingToolReceipts, legacyRequests } = useMemo(() => {
    const stagedCards: HomeNeed[] = [];
    const pendingToolReceipts: StagedWrite[] = [];
    const legacyRequests: StagedWrite[] = [];
    for (const write of staged.pending) {
      if (isExternalToolDecision(write) &&
          (hasPendingExternalUncertainty(write) || staged.attempts.get(write.id)?.phase === "unconfirmed")) {
        pendingToolReceipts.push(write);
      } else if (isLegacyExternalRequest(write, staged.externalApprovalReceipts)) {
        legacyRequests.push(write);
      } else {
        stagedCards.push(stagedNeed(write, t));
      }
    }
    return { stagedCards, pendingToolReceipts, legacyRequests };
  }, [staged.pending, staged.attempts, staged.externalApprovalReceipts, t]);
  const todo = useMemo(() => withStaged(split.todo.filter((need) =>
    need.action.type !== "merge" || readOnly ||
      !managedDelivery?.replaces(need.action.issue, need.action.pr, need.action.sha),
  ), stagedCards), [split.todo, stagedCards, readOnly, managedDelivery]);

  // The staged detail: the ids that were waiting when it opened, and where in them it is.
  const [review, setReview] = useState<{ queue: string[]; at: number; initialView?: "single" | "overview" } | null>(null);
  const [drawerToken, setDrawerToken] = useState<number | null>(null);
  const drawerSeq = useRef(0);
  const drawer = drawerToken !== null;
  const openDrawer = () => {
    drawerSeq.current += 1;
    setDrawerToken(drawerSeq.current);
  };
  const closeDelivery = () => {
    setDeliveryTarget(null);
    if (activeDeliveryTarget) managedDelivery?.refresh(activeDeliveryTarget);
    restoreRailFocus(detailOpener.current);
  };
  const closeDrawerImmediate = () => setDrawerToken(null);

  // The floating button that owns the slide-over's focus on the way out.
  const needBtn = useRef<HTMLButtonElement | null>(null);
  const stagedOpener = useRef<Element | null>(null);
  const detailOpener = useRef<Element | null>(null);
  const deliveryRetryOpener = useRef<HTMLButtonElement | null>(null);
  const activityTitle = useRef<HTMLHeadingElement | null>(null);
  const scroll = useRef<HTMLDivElement | null>(null);
  const recentHeading = useRef<HTMLHeadingElement | null>(null);
  const approvalListId = useId();
  const attentionListId = useId();
  const measureApprovalPin = useCallback((pin: HTMLElement | null) => {
    const viewport = pin?.closest<HTMLElement>(".activity-scroll");
    if (!pin || !viewport || typeof ResizeObserver === "undefined") return;
    const header = pin.firstElementChild;
    const measure = () => {
      // When only the heading is sticky, the section uses display: contents.
      const height = pin.getBoundingClientRect().height || header?.getBoundingClientRect().height || 0;
      viewport.style.setProperty("--activity-pinned-height", `${Math.ceil(height)}px`);
    };
    const observer = new ResizeObserver(measure);
    observer.observe(pin);
    if (header) observer.observe(header);
    measure();
    return () => {
      observer.disconnect();
      viewport.style.removeProperty("--activity-pinned-height");
    };
  }, []);
  useEffect(() => {
    if (!drawer) return;
    const onResize = () => {
      if (window.innerWidth >= RAIL_WIDTH) setDrawerToken(null);
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, [drawer]);

  const restoreRailFocus = (opener: Element | null) => {
    window.setTimeout(() => {
      const back = opener instanceof HTMLElement && opener !== document.body && opener.isConnected
        ? opener
        : drawer && window.innerWidth < RAIL_WIDTH
          ? scroll.current
          : window.innerWidth >= RAIL_WIDTH ? activityTitle.current : needBtn.current;
      back?.focus({ preventScroll: true });
    }, 20);
  };

  useLayoutEffect(() => {
    if (!deliveryTarget || activeDeliveryTarget) return;
    setDeliveryTarget(null);
    restoreRailFocus(detailOpener.current);
  }, [deliveryTarget, activeDeliveryTarget]);

  useLayoutEffect(() => {
    const opener = deliveryRetryOpener.current;
    if (!opener || opener.isConnected) return;
    deliveryRetryOpener.current = null;
    if (document.activeElement === document.body) {
      (activityTitle.current ?? scroll.current)?.focus({ preventScroll: true });
    }
  }, [deliveryFailures]);

  // An issue opened from the slide-over leaves Home — drop the drawer so
  // a stale overlay never hangs over the navigation.
  const openIssue = (id: string) => {
    closeDrawerImmediate();
    onOpenIssue?.(id);
  };
  const [showDecided, setShowDecided] = useState(false);
  const showRecent = () => {
    setFeedFilter("all");
    homeDecisions.clearNotice();
    homeDecisions.markFailedSeen();
    recentHeading.current?.scrollIntoView({ block: "start" });
    recentHeading.current?.focus({ preventScroll: true });
  };
  const inspectNoticeReceipt = (opener: HTMLElement) => {
    const notice = staged.notice;
    const match = staged.decided.find((row) => row.id === notice?.actionId);
    homeDecisions.clearNotice();
    homeDecisions.markFailedSeen();
    if (match) {
      openFeedDetail({ kind: "staged_receipt", write: match }, opener);
      return;
    }
    showRecent();
  };

  const closeStaged = () => {
    setReview(null);
    restoreRailFocus(stagedOpener.current);
  };

  const openTodoDetail = (next: RailTodoTarget, opener: HTMLElement) => {
    detailOpener.current = opener;
    setTodoTarget(next);
  };

  const closeTodoDetail = (restoreFocus = true) => {
    setTodoTarget(null);
    if (restoreFocus !== false) restoreRailFocus(detailOpener.current);
  };

  const openFeedDetail = (next: FeedOpenTarget, opener: HTMLElement | null) => {
    detailOpener.current = opener;
    if (next.kind === "staged_receipt" && outcomeOf(next.write) === "failed") {
      homeDecisions.markFailedSeen();
    }
    if (next.kind === "staged_receipt" && next.write.customMcp?.activity?.priceReview !== undefined) {
      reviewStaged([next.write.id], 0, opener);
      return;
    }
    setFeedTarget(next.kind === "staged_receipt"
      ? { kind: "staged_receipt", id: next.write.id, checkable: canCheckActivityReceipt(next.write, staged.attempts.get(next.write.id)) }
      : next);
  };

  const closeFeedDetail = (restoreFocus = true) => {
    setFeedTarget(null);
    if (restoreFocus !== false) restoreRailFocus(detailOpener.current);
  };

  const currentFeedWrite = feedTarget?.kind === "staged_receipt" && decisionsOn
    ? staged.rows.find((row) => row.id === feedTarget.id)
    : undefined;
  const previousPrivateHome = useRef(privateHome);
  useLayoutEffect(() => {
    const privateReset = !previousPrivateHome.current && privateHome;
    previousPrivateHome.current = privateHome;
    if (feedTarget?.kind !== "staged_receipt") return;
    if (!decisionsOn || staged.phase === "unavailable" || privateReset) {
      closeFeedDetail(false);
    } else if (currentFeedWrite) {
      const checkable = canCheckActivityReceipt(currentFeedWrite, staged.attempts.get(currentFeedWrite.id));
      if (feedTarget.checkable !== checkable) setFeedTarget({ ...feedTarget, checkable });
    } else if (staged.phase !== "ready" || !feedTarget.checkable) {
      closeFeedDetail();
    }
  }, [feedTarget, currentFeedWrite, decisionsOn, staged.phase, staged.attempts, privateHome]);

  const cards = useMemo(() => todo.filter((n) => !marksFor(local, n).hidden), [todo, local]);
  const isDone = (n: HomeNeed) => marksFor(local, n).doneText !== undefined;

  const rawLocalAssignments = useMemo(
    () => overviewData?.local_assignment_todos ?? [],
    [overviewData?.local_assignment_todos],
  );
  const localAssignmentsSig = rawLocalAssignments
    .map((item) => `${item.issue_id}\t${localAssignmentFingerprint(item)}`)
    .join("\n");
  useEffect(() => {
    if (overviewData?.local_assignment_todos) reconcileLocalAssignments(overviewData.local_assignment_todos);
  }, [localAssignmentsSig]);

  const localAssignmentTodos = useMemo<HostedLocalAssignmentTodo[]>(
    () => rawLocalAssignments.filter((item) => !isLocalAssignmentReviewed(local, item)),
    [rawLocalAssignments, local],
  );

  const visibleTodoTarget = useMemo(() => {
    if (todoTarget?.kind !== "local_assignment") return todoTarget;
    if (assignmentRead?.status === "loading") return LOADING_ASSIGNMENT_TARGET;
    const fingerprint = localAssignmentFingerprint(todoTarget.item);
    const item = localAssignmentTodos.find((row) =>
      row.issue_id === todoTarget.item.issue_id && localAssignmentFingerprint(row) === fingerprint);
    return item ? (item === todoTarget.item ? todoTarget : { ...todoTarget, item }) : null;
  }, [todoTarget, assignmentRead?.status, localAssignmentTodos]);
  useEffect(() => {
    if ((todoTarget?.kind === "need" && !cards.some((n) => n.key === todoTarget.key)) ||
      (todoTarget !== null && visibleTodoTarget === null)) setTodoTarget(null);
  }, [todoTarget, cards, visibleTodoTarget]);

  const pendingTemplates = useMemo(() => templateList?.pending ?? [], [templateList?.pending]);
  const approvedTemplates = useMemo(() => templateList?.approved ?? [], [templateList?.approved]);

  const unifiedTodos = useMemo<UnifiedTodoItem[]>(() => {
    const raw: UnifiedTodoItem[] = [
      ...cards.map((need): UnifiedTodoItem => ({
        kind: "need",
        key: `need:${need.key}`,
        category: todoCategoryForNeed(need),
        need,
      })),
      ...routineStepHolds.map((run): UnifiedTodoItem => ({
        kind: "routine_step_hold",
        key: `step:${run.id}`,
        category: "approvals",
        run,
      })),
      ...routineProposals.map((proposal): UnifiedTodoItem => ({
        kind: "routine_proposal",
        key: `proposal:${proposal.id}`,
        category: "approvals",
        proposal,
      })),
      ...waitingRoutines.map((routine): UnifiedTodoItem => ({
        kind: "waiting_routine",
        key: `routine:${routine.id}`,
        category: "reviews",
        routine,
      })),
      ...pendingDocuments.map((doc): UnifiedTodoItem => ({
        kind: "document",
        key: `doc:${doc.id}:${doc.version}`,
        category: "approvals",
        doc,
      })),
      ...pendingTemplates.map((template): UnifiedTodoItem => ({
        kind: "template",
        key: `tpl:${template.name}:${template.version}`,
        category: "reviews",
        template,
      })),
      ...localAssignmentTodos.map((item): UnifiedTodoItem => ({
        kind: "local_assignment",
        key: `hla:${item.issue_id}`,
        category: item.category,
        item,
      })),
    ];
    return sortUnifiedTodos(raw);
  }, [
    cards,
    routineStepHolds,
    routineProposals,
    waitingRoutines,
    pendingDocuments,
    pendingTemplates,
    localAssignmentTodos,
  ]);

  const pending = unifiedTodos.filter((row) => row.kind !== "need" || !isDone(row.need));
  const approvals: (UnifiedTodoItem | DeliveryCard)[] = deliveryCards.filter((card) => card.placement === "approval");
  const attention: (UnifiedTodoItem | DeliveryCard)[] = deliveryCards.filter((card) => card.placement === "attention");
  const deliveryWaiting = !readOnly ? managedDelivery?.pendingCount ?? 0 : 0;
  for (const row of pending) {
    const batch = row.kind === "need" && row.need.action.type === "staged" ? row.need.action.batch : null;
    if (row.category === "approvals" && batch?.status !== "running" && batch?.status !== "partial_failed") approvals.push(row);
    else attention.push(row);
  }
  const visibleApprovals = expanded ? approvals : approvals.slice(0, APPROVAL_PREVIEW);
  const settled = unifiedTodos.filter((row) => row.kind === "need" && isDone(row.need));
  useEffect(() => {
    if (highlightApprovals <= 0) return;
    if (approvals.length > 0) setTodoFilter("approvals");
    if (typeof window !== "undefined" && window.innerWidth < RAIL_WIDTH) openDrawer();
    scroll.current?.scrollTo?.({ top: 0 });
    setHighlightPin(true);
    const timer = window.setTimeout(() => setHighlightPin(false), 1200);
    return () => window.clearTimeout(timer);
  }, [highlightApprovals]);

  const waitingReceipts = countNonLegacyRequests(pendingToolReceipts, staged.externalApprovalReceipts);
  const count = pending.length + waitingReceipts + deliveryWaiting + (templateList ? 0 : (templateCount ?? 0));
  const countKnown =
    !assignmentRead &&
    !deliveryUnchecked &&
    (Boolean(overviewData) ||
      (privateHome &&
        (documentFollowUps?.status === "ready" ||
          templateCount !== undefined ||
          (templateList !== undefined && !templateList.loading) ||
          (decisionsOn && staged.phase === "ready")))) &&
    (templateList ? !templateList.loading && templateCount !== undefined : templateRail == null || templateCount !== undefined);

  const readers = useMemo(
    () =>
      unifiedTodos.flatMap((item) =>
        item.kind === "need" && kindSpec(item.need).place === "drawer" && item.need.action.type !== "staged"
          ? [item.need]
          : [],
      ),
    [unifiedTodos],
  );

  const ask = (need: HomeNeed, lead?: string) => {
    closeDrawerImmediate();
    onAsk?.(need, lead);
  };

  /** One reading item, with the queue as it stood when the detail opened:
   *  "n of m" does not recount when the overview refreshes mid-run. */
  const decisionFor = (need: HomeNeed, queue: HomeNeed[]): HomeDecisionOpen => ({
    need,
    index: Math.max(queue.findIndex((n) => n.key === need.key), 0) + 1,
    total: Math.max(queue.length, 1),
    token: nextDecisionToken(),
    reviewHead: decisionReviewHead(need),
    next: (text) => {
      doneTodo(need, text);
      const at = queue.findIndex((n) => n.key === need.key);
      const following = queue.slice(at + 1).find((n) => !isDone(n));
      return following ? decisionFor(following, queue) : null;
    },
    ask: (lead) => ask(need, lead),
  });

  const reviewStaged = (
    queue: string[],
    at: number,
    opener: Element | null = document.activeElement,
    initialView: "single" | "overview" = "single",
  ) => {
    stagedOpener.current = opener;
    homeDecisions.clearNotice();
    // A live price comparison is one transaction, never a stop in a
    // carousel of unrelated decisions.
    const selected = queue[at];
    const isPrice = (id: string) => stagedById.get(id)?.customMcp?.activity?.priceReview !== undefined;
    const scoped = isPrice(selected) ? [selected] : queue.filter((id) => !isPrice(id));
    setReview({ queue: scoped, at: scoped.indexOf(selected), initialView });
  };

  const stagedQueue = useCallback((id: string) => {
    const write = staged.pending.find((row) => row.id === id);
    if (!write) return [];
    if (isLegacyExternalRequest(write, staged.externalApprovalReceipts)) return [id];
    return staged.pending.filter((row) => !isLegacyExternalRequest(row, staged.externalApprovalReceipts)).map((row) => row.id);
  }, [staged.pending, staged.externalApprovalReceipts]);

  // CAD-2364: a chip in the thread opens the same review card, over what is waiting now.
  const openStaged = useRef<(id: string, opener: HTMLElement) => void>(() => {});
  openStaged.current = (id: string, opener: HTMLElement) => {
    // A renewal can finish between publishing the new list and React's next render.
    const row = homeDecisions.currentDecisions().rows.find((w) => w.id === id);
    if (row?.customMcp?.activity?.priceReview !== undefined) {
      reviewStaged([id], 0, review ? stagedOpener.current : opener);
      return;
    }
    const queue = stagedQueue(id);
    const at = queue.indexOf(id);
    if (at >= 0) {
      reviewStaged(queue, at, opener);
      return;
    }
    const decidedMatch = staged.decided.find((w) => w.id === id);
    if (decidedMatch) openFeedDetail({ kind: "staged_receipt", write: decidedMatch }, opener);
  };
  useEffect(() => {
    if (decisionsOn) return homeDecisions.onReviewRequest((id, opener) => openStaged.current(id, opener));
  }, [decisionsOn]);

  // CAD-2825: opening `/?action=<actionId>` waits for staged decisions to load,
  // auto-opens that exact action in StagedWriteDetail, or surfaces a non-destructive notice.
  const handledActionRef = useRef<string | null>(null);
  const [deepLinkNotice, setDeepLinkNotice] = useState<string | null>(null);
  useEffect(() => {
    if (!deepLinkActionId) {
      handledActionRef.current = null;
      return;
    }
    if (handledActionRef.current === deepLinkActionId) return;
    if (!decisionsOn || staged.phase === "unavailable") {
      handledActionRef.current = deepLinkActionId;
      const msg = t("Staged approvals are not available in this view.");
      setDeepLinkNotice(msg);
      onToast?.(msg);
      onClearDeepLinkAction?.();
      return;
    }
    if (staged.phase === "idle" || staged.phase === "loading") return;
    if (staged.phase === "error") {
      handledActionRef.current = deepLinkActionId;
      const msg = t("Could not load pending approvals to open that action. Try refreshing.");
      setDeepLinkNotice(msg);
      onToast?.(msg);
      onClearDeepLinkAction?.();
      return;
    }
    handledActionRef.current = deepLinkActionId;
    const queue = stagedQueue(deepLinkActionId);
    const at = queue.indexOf(deepLinkActionId);
    if (at >= 0) {
      setDeepLinkNotice(null);
      reviewStaged(queue, at, null);
      onClearDeepLinkAction?.();
      return;
    }
    const decidedMatch = staged.decided.find((w) => w.id === deepLinkActionId);
    if (decidedMatch?.customMcp?.activity?.priceReview !== undefined) {
      setDeepLinkNotice(null);
      reviewStaged([deepLinkActionId], 0, null);
      onClearDeepLinkAction?.();
      return;
    }
    if (decidedMatch) {
      const msg = t("That staged action has already been decided.");
      setDeepLinkNotice(msg);
      onToast?.(msg);
      openFeedDetail({ kind: "staged_receipt", write: decidedMatch }, null);
      onClearDeepLinkAction?.();
      return;
    }
    const msg = t("That staged action is no longer pending (it may already have been decided or expired).");
    setDeepLinkNotice(msg);
    onToast?.(msg);
    onClearDeepLinkAction?.();
  }, [deepLinkActionId, decisionsOn, staged.phase, stagedQueue, staged.decided, onClearDeepLinkAction, onToast, t]);

  const openDecision = (key: string, opener?: HTMLElement) => {
    const stagedCard = cards.find((n) => n.key === key && n.action.type === "staged");
    if (stagedCard) {
      const queue = cards.flatMap((n) => (n.action.type === "staged" ? [n.action.id] : []));
      reviewStaged(queue, Math.max(queue.indexOf(stagedCard.action.type === "staged" ? stagedCard.action.id : ""), 0), opener ?? document.activeElement);
      return;
    }
    const need = readers.find((n) => n.key === key);
    if (!need) return;
    onOpenDecision?.(decisionFor(need, readers.filter((n) => n.key === key || !isDone(n))));
  };

  const openNeedCard = (need: HomeNeed, opener: HTMLElement) => {
    if (need.action.type === "staged" || kindSpec(need).place === "drawer") {
      openDecision(need.key, opener);
      return;
    }
    openTodoDetail({ kind: "need", key: need.key }, opener);
  };

  const renderUnifiedTodoItem = (item: UnifiedTodoItem | DeliveryCard) => {
    if (item.kind === "managed_delivery") {
      return (
        <li key={`delivery:${item.key}`} className="needrow">
          <RailCard
            tone={item.tone}
            live={item.live}
            statusLabel={t(item.label)}
            source={item.target.issue}
            meta={`PR #${item.target.pr}`}
            title={<bdi>{isolate(item.target.title)}</bdi>}
            summary={item.summary ? t(item.summary) : undefined}
            age={ageAt(item.at)}
            onOpen={(event) => {
              detailOpener.current = event.currentTarget;
              setDeliveryTarget({ ...item.target, head: item.head });
            }}
          />
        </li>
      );
    }
    if (item.kind === "need") {
      const approving =
        item.need.action.type === "staged" &&
        staged.attempts.get(item.need.action.id)?.phase === "busy";
      return (
        <TodoCard
          key={item.key}
          need={item.need}
          doneText={marksFor(local, item.need).doneText}
          approving={approving}
          onOpen={openNeedCard}
        />
      );
    }
    if (item.kind === "routine_step_hold") {
      const { run } = item;
      const waitingStep =
        (run.checklist_state ?? run.checklist ?? []).find((s) => s.state === "waiting_approval")?.label ??
        t("Ask for approval first");
      return (
        <li key={item.key} className="needrow">
          <RailCard
            className="todo-card"
            titleClassName="todo-hit"
            tone="warn"
            statusLabel={t("Approval")}
            source={run.agent_alias ?? t("Routine")}
            title={<span className="todo-title">{run.routine_name ?? run.routine_id}</span>}
            summary={waitingStep}
            onOpen={(event) => openTodoDetail({ kind: "routine_step_hold", run }, event.currentTarget)}
          />
        </li>
      );
    }
    if (item.kind === "routine_proposal") {
      const { proposal } = item;
      return (
        <li key={item.key} className="needrow">
          <RailCard
            className="todo-card"
            titleClassName="todo-hit"
            tone="warn"
            statusLabel={t("Approval")}
            source={proposal.proposed_by ?? t("Agent")}
            title={<span className="todo-title">{proposal.title}</span>}
            summary={t(proposal.kind === "wiki_propose" ? "Playbook draft" : "Routine draft")}
            onOpen={(event) => openTodoDetail({ kind: "routine_proposal", proposal }, event.currentTarget)}
          />
        </li>
      );
    }
    if (item.kind === "waiting_routine") {
      const { routine } = item;
      const reason = waitingRoutineReason(routine, t);
      return (
        <li key={item.key} className="needrow">
          <RailCard
            className="todo-card"
            titleClassName="todo-hit"
            tone="info"
            statusLabel={t("Review")}
            source={routine.agent_alias ?? t("Routine")}
            title={<span className="todo-title">{routine.name}</span>}
            summary={reason}
            onOpen={(event) => openTodoDetail({ kind: "waiting_routine", routine }, event.currentTarget)}
          />
        </li>
      );
    }
    if (item.kind === "document") {
      const { doc } = item;
      return (
        <li key={item.key} className="needrow">
          <RailCard
            className="todo-card"
            titleClassName="todo-hit"
            tone="warn"
            statusLabel={t("Approval")}
            source={doc.project ?? t("Wiki")}
            title={<span className="todo-title">{doc.title}</span>}
            meta={`v${doc.version}`}
            age={ageAt(doc.at)}
            onOpen={(event) => openTodoDetail({ kind: "document", doc }, event.currentTarget)}
          />
        </li>
      );
    }
    if (item.kind === "local_assignment") {
      const entry = item.item;
      const pres = localAssignmentPresentation(entry);
      return (
        <li key={item.key} className="needrow" data-local-assignment-issue={entry.issue_id}>
          <RailCard
            className="todo-card"
            titleClassName="todo-hit"
            tone={pres.tone}
            statusLabel={t(pres.statusLabel)}
            source={pres.sourceLabel}
            title={<span className="todo-title">{entry.issue_id} · {entry.issue_title}</span>}
            summary={pres.summaryText}
            meta={pres.metaLabel}
            onOpen={(event) => openTodoDetail({ kind: "local_assignment", item: entry }, event.currentTarget)}
          />
        </li>
      );
    }
    const { template } = item;
    return (
      <li key={item.key} className="needrow" data-record-id={`template:${template.name}:${template.version}`}>
        <RailCard
          className="todo-card"
          titleClassName="todo-hit"
          tone="info"
          statusLabel={t("Review")}
          source={t("Templates")}
          title={<span className="todo-title">{template.name} · v{template.version}</span>}
          summary={t("Draft awaiting review")}
          meta={t(template.kind)}
          onOpen={(event) => {
            closeDrawerImmediate();
            templateList?.open(template, event.currentTarget);
          }}
        />
      </li>
    );
  };

  const stagedLoading = decisionsOn && (staged.phase === "idle" || staged.phase === "loading");
  const stagedFailed = decisionsOn && staged.phase === "error";
  const actionSourcesKnown =
    (!overview || (overviewData != null && (overview.status === "ok" || overview.status === "empty"))) &&
    !deliveryUnchecked && deliveryFailures.length === 0 &&
    !assignmentRead &&
    !stagedLoading && !stagedFailed &&
    (!documentFollowUps || documentFollowUps.status === "ready") &&
    (!templateList || (!templateList.loading && !templateList.error)) &&
    (!templateRail || templateCount !== undefined);
  const notices = (
    <>
      {!templateList && templateRail?.(closeDrawerImmediate)}
      {templateList?.error && (
        <p className="rail-state-card warn" role="alert">
          {t("Templates could not be loaded.")}{" "}
          <button type="button" className="lnk" onClick={templateList.refresh}>{t("Retry")}</button>
        </p>
      )}
      {templateList?.loading && <p className="rail-state-card">{t("Loading templates…")}</p>}
      {block && <p className="todo-note">{t(READ_ONLY_COPY)}</p>}
      {deepLinkNotice && review === null && (
        <p className="todo-note text-label text-ink-300 px-3 pt-2" role="status" data-deep-link-notice>
          <span>{deepLinkNotice}</span>{" "}
          <button type="button" className="lnk text-label" onClick={() => setDeepLinkNotice(null)}>
            {t("Dismiss")}
          </button>
        </p>
      )}
      {staged.notice && review === null &&
        ((staged.notice.outcome !== "applied" && staged.notice.outcome !== "denied") ||
          Boolean(staged.notice.share) ||
          Boolean(staged.notice.access)) && (
        <p className="todo-note text-label text-ink-300 px-3 pt-2" role="status">
          <span>{noticeText(staged.notice, t)}</span>
          <span className="inline-flex items-center gap-2 shrink-0">
            {staged.notice.outcome !== "still-waiting" && (
              <button type="button" className="lnk text-label" onClick={(event) => inspectNoticeReceipt(event.currentTarget)}>
                {t("Inspect receipt")}
              </button>
            )}
            <button type="button" className="lnk text-label" onClick={() => homeDecisions.clearNotice()}>
              {t("Dismiss")}
            </button>
          </span>
        </p>
      )}
      {overview && !overviewData && overview.status === "failed" && (
        <p className="rail-state-card fail">{t("The list couldn't be loaded. It will try again.")}</p>
      )}
      {overview && !overviewData && overview.status !== "failed" && (
        <p className="rail-state-card">{t("Reading what needs you…")}</p>
      )}
      {assignmentRead?.status === "loading" && pending.length === 0 && (
        <p className="rail-state-card" role="status">{t("Loading assignments…")}</p>
      )}
      {assignmentRead?.status === "unavailable" && (
        <p className="rail-state-card warn" role="status">
          {t("Assignments unavailable")}{assignmentRead.retry && (
            <>{" "}<button type="button" className="lnk" onClick={assignmentRead.retry}>{t("Retry")}</button></>
          )}
        </p>
      )}
      {stagedLoading && pending.length === 0 && (!overview || overviewData) && (
        <p className="rail-state-card">{t("Reading what needs you…")}</p>
      )}
      {stagedFailed && (
        <p className="rail-state-card fail" role="alert">{t("The list couldn't be loaded. It will try again.")}</p>
      )}
      {documentFollowUps?.status === "loading" && (
        <p className="rail-state-card">{t("Reading document follow-ups…")}</p>
      )}
      {documentFollowUps?.status === "unavailable" && (
        <p className="rail-state-card warn">
          {t("Document follow-ups could not be loaded.")}{" "}
          <button type="button" className="lnk" onClick={() => void resources.overview.refresh()}>{t("Retry")}</button>
        </p>
      )}
    </>
  );

  const permissionHistory = (
    <>
      {decided.length > 0 && (
        <section className="todo-decided" data-todo-decided>
          <button type="button" className="todo-decided-h" aria-expanded={showDecided} onClick={() => setShowDecided((s) => !s)}>
            <span className="steps-caret num" aria-hidden>
              ›
            </span>
            {t("Recently decided")} ({decided.length})
          </button>
          {showDecided && (
            <>
              <ul>
                {decided.map((n) => (
                  <li key={n.key}>
                    <span className="todo-decided-t">{n.why ?? n.shortTitle ?? kindSpec(n).title(n, { issueTitle: null })}</span>
                    <span className="chip bg-ink-800 text-ink-300 shrink-0">
                      {n.action.type === "permission" ? n.action.decisionLabel || n.action.status : "decided"}
                    </span>
                  </li>
                ))}
              </ul>
              {permissionsHref && (
                <Link href={permissionsHref} className="lnk text-label" onClick={closeDrawerImmediate}>
                  {t("Standing rules are in Settings")}
                </Link>
              )}
            </>
          )}
        </section>
      )}
    </>
  );

  const renderPanel = (
    items: readonly AgentFeedItem[],
    agentNotices: ReactNode,
    loading: boolean,
    agentKnown: boolean,
    attentionFeedIds: ReadonlySet<string>,
  ) => {
    const recent: ActivityEntry[] = [];
    const attentionFeedEntries: { category: TodoCategoryKey; row: ReactNode }[] = [];
    const liveFeedItemsRaw: AgentFeedItem[] = [];
    for (const card of deliveryCards) {
      if (card.placement === "recent")
        recent.push({
          at: card.at,
          scope: "tickets",
          categories: card.label === "Reviews in progress" ? ["working"] : ["completed"],
          row: renderUnifiedTodoItem(card),
        });
    }
    for (const item of items) {
      const action = item.operator_action;
      const head = action?.head_sha ?? item.head_sha;
      if (!readOnly && item.state === "action_required" && action?.kind === "delivery_enqueue" &&
          managedDelivery?.replaces(item.ticket_id, item.pr_ref, head)) continue;
      if (!item.operator_action && feedBucketForState(item.state) === "live") {
        liveFeedItemsRaw.push(item);
        continue;
      }
      const isAttentionFeed = Boolean(item.operator_action || feedBucketForState(item.state) === "attention");
      if (isAttentionFeed && !attentionFeedIds.has(item.id)) continue;
      const at = activityTimeMs(item.updated_at);
      const tone = feedToneForState(item.state);
      const rawTitle = item.latest_action || item.task_title;
      const formatted = tone === "fail" ? formatRailErrorTitle(rawTitle) : null;
      const row = (
        <li key={`agent:${item.id}`} className="needrow" data-feed-item={item.id} data-feed-state={item.state}>
          <RailCard
            tone={tone}
            live={isLiveFeedState(item.state)}
            statusLabel={t(item.state_label)}
            source={<bdi>{isolate(formatRailSourceLabel(item.alias, "Worker"))}</bdi>}
            title={<bdi>{isolate(formatted ? formatted.title : rawTitle)}</bdi>}
            summary={formatted?.detail ? <bdi>{isolate(formatted.detail)}</bdi> : undefined}
            meta={item.ticket_id}
            age={ageAt(at)}
            onOpen={(event) => openFeedDetail({ kind: "feed_item", item }, event.currentTarget)}
          />
        </li>
      );
      if (isAttentionFeed) {
        attentionFeedEntries.push({ category: tone === "fail" ? "blocked" : "reviews", row });
      } else {
        recent.push({ at, categories: feedCategoriesForItem(item), scope: item.ticket_id ? "tickets" : "workspace", row });
      }
    }
    const liveFeedItems = sortLiveFeedItems(liveFeedItemsRaw);
    const stalledCount = liveFeedItems.filter((item) => item.state === "unverifiable").length;
    const visibleLive = liveExpanded ? liveFeedItems : liveFeedItems.slice(0, LIVE_PREVIEW);
    for (const doc of recentDocuments) {
      recent.push({
        at: doc.at,
        categories: ["uploaded", "completed"],
        scope: "workspace",
        row: (
          <li key={`doc:${doc.id}:${doc.version}`} className="needrow">
            <RailCard
              tone="ok"
              statusLabel={t(doc.outcome === "delivered" ? "Delivered" : "Approved")}
              source={doc.project ?? t("Wiki")}
              title={doc.title}
              meta={`v${doc.version}`}
              age={ageAt(doc.at)}
              onOpen={(event) => openFeedDetail({ kind: "document", doc }, event.currentTarget)}
            />
          </li>
        ),
      });
    }
    for (const tpl of approvedTemplates) {
      recent.push({
        // The directory records version creation, not the approval time.
        at: 0,
        categories: ["uploaded", "completed"],
        scope: "workspace",
        row: (
          <li key={`tpl:${tpl.name}:${tpl.version}`} className="needrow" data-record-id={`template:${tpl.name}:${tpl.version}`}>
            <RailCard
              tone="ok"
              statusLabel={t("Approved")}
              source={t("Templates")}
              title={`${tpl.name} · v${tpl.version}`}
              meta={t(tpl.kind)}
              onOpen={(event) => {
                closeDrawerImmediate();
                templateList?.open(tpl, event.currentTarget);
              }}
            />
          </li>
        ),
      });
    }
    // The history cap is for receipts, not expired proposals the owner
    // can still inspect and refresh. Replaced previews are history.
    const recentWrites = staged.decided.filter((row, index) => {
      const price = row.customMcp?.activity?.priceReview;
      return index < 8 || (row.status === "pending" && price && !price.replacedBy);
    });
    for (const write of [...pendingToolReceipts, ...recentWrites]) {
      const outcome = write.status === "pending" ? "unconfirmed" : outcomeOf(write);
      const at = write.decidedAt ?? write.createdAt;
      const price = write.customMcp?.activity?.priceReview;
      const checking = staged.attempts.get(write.id)?.phase === "unconfirmed";
      const status = price && checking ? t("Decision not confirmed") : decidedWriteStatusLabel(write, outcome, t);
      const external = isExternalToolDecision(write);
      const activity = write.customMcp?.activity;
      const subject = mcpActivitySubject(activity, t);
      const receipt = external ? externalToolReceipt(write) : null;
      const reason =
        outcome === "failed" || (outcome === "unconfirmed" && external && isUncertain(write))
          ? reasonText(failureReason(write), t)
          : write.target?.label;
      const summary = price ? reason : [receipt?.decision ? t(receipt.decision) : null, reason].filter(Boolean).join(" · ");
      recent.push({
        at,
        categories: external && outcome === "unconfirmed" ? ["external"] : feedCategoriesForDecidedWrite(write),
        scope: "workspace",
        row: (
          <li key={`write:${write.id}`} className="needrow" data-decided-write={write.status !== "pending" ? "" : undefined} data-fail={outcome === "failed" ? "" : undefined}>
            <RailCard
              className="decided-card"
              tone={outcome === "failed" ? "fail" : outcome === "unconfirmed" || price?.receipt?.verified === false ? "warn" : outcome === "denied" ? "muted" : "ok"}
              statusLabel={status}
              source={write.app ? <bdi>{isolate(activity ? write.customMcp?.connectionName ?? write.app : write.app)}</bdi> : t("Workspace")}
              title={<bdi>{isolate(activity ? mcpActivityTitle(activity, t) : titleOf(write, t))}</bdi>}
              subject={subject ? <bdi>{isolate(subject)}</bdi> : undefined}
              age={ageText(at, t)}
              summary={summary ? <bdi>{isolate(summary)}</bdi> : undefined}
              meta={external ? t("External") : undefined}
              external={external}
              onOpen={(event) => openFeedDetail({ kind: "staged_receipt", write }, event.currentTarget)}
            />
          </li>
        ),
      });
    }
    for (const need of updates) {
      recent.push({
        at: overview?.asOf ? overview.asOf - Math.max(0, need.age) * 1000 : 0,
        categories: feedCategoriesForInfoNeed(need),
        scope: need.issue ? "tickets" : "workspace",
        row: (
          <li key={`update:${need.key}`} className="needrow">
            <RailCard
              tone="info"
              statusLabel={t("Update")}
              source={need.project && need.project !== "all" ? need.project : t("Workspace")}
              age={ageWords(need.age)}
              title={t(updateTitle(need))}
              summary={need.why}
              meta={need.issue}
              onOpen={(event) => openFeedDetail({ kind: "info_need", need }, event.currentTarget)}
            />
          </li>
        ),
      });
    }
    const recentRows = recent
      .filter((row) => feedFilter === "all" || (feedFilter === "tickets" || feedFilter === "workspace"
        ? row.scope === feedFilter : row.categories.includes(feedFilter)))
      .sort((a, b) => b.at - a.at);
    const categoryOfAttention = (item: UnifiedTodoItem | DeliveryCard): TodoCategoryKey =>
      item.kind === "managed_delivery" ? (item.tone === "fail" ? "blocked" : "reviews") : item.category;
    const categoryCounts: Record<TodoCategoryKey, number> = {
      approvals: approvals.length + attention.filter((item) => categoryOfAttention(item) === "approvals").length,
      reviews:
        attention.filter((item) => categoryOfAttention(item) === "reviews").length +
        attentionFeedEntries.filter((entry) => entry.category === "reviews").length,
      blocked:
        attention.filter((item) => categoryOfAttention(item) === "blocked").length +
        attentionFeedEntries.filter((entry) => entry.category === "blocked").length,
    };
    const presentTriageCats = TODO_CATEGORY_ORDER.filter((c) => categoryCounts[c.key] > 0);
    const totalTriageCount = categoryCounts.approvals + categoryCounts.reviews + categoryCounts.blocked;
    const showTriageFilters = presentTriageCats.length >= 2;
    const effectiveTodoFilter: TodoCategory =
      showTriageFilters && (todoFilter === "all" || categoryCounts[todoFilter] > 0)
        ? todoFilter
        : "all";
    const showApprovals = approvals.length > 0 && (effectiveTodoFilter === "all" || effectiveTodoFilter === "approvals");
    const filteredAttention = effectiveTodoFilter === "all"
      ? attention
      : attention.filter((item) => categoryOfAttention(item) === effectiveTodoFilter);
    const filteredLegacy = effectiveTodoFilter === "all" || effectiveTodoFilter === "blocked" ? legacyRequests : [];
    const filteredNeedsAttention = (effectiveTodoFilter === "all"
      ? attentionFeedEntries
      : attentionFeedEntries.filter((entry) => entry.category === effectiveTodoFilter)
    ).map((entry) => entry.row);
    const hasAttention = filteredAttention.length > 0 || filteredLegacy.length > 0 || filteredNeedsAttention.length > 0;
    const hasAnyAttention = attention.length > 0 || legacyRequests.length > 0 || attentionFeedEntries.length > 0;

    const renderApprovalItem = (item: UnifiedTodoItem | DeliveryCard) => {
      if (item.kind === "need" && item.need.action.type === "staged") {
        const write = stagedById.get(item.need.action.id);
        // Live prices require the full comparison, never the generic Quick preview action.
        if (write && write.customMcp?.activity?.priceReview === undefined) {
          return (
            <StagedApprovalCard
              key={item.key}
              need={item.need}
              write={write}
              attempt={staged.attempts.get(write.id)}
              doneText={marksFor(local, item.need).doneText}
              readOnly={readOnly}
              externalApprovalReceipts={staged.externalApprovalReceipts}
              onOpen={openNeedCard}
              onOpenFull={(id, opener) => openDecision(`staged:${id}`, opener)}
              onDecide={(id, verb) => {
                void homeDecisions.decide(id, verb);
              }}
            />
          );
        }
      }
      return renderUnifiedTodoItem(item);
    };

    const visibleStagedWrites = visibleApprovals.flatMap((item) => {
      if (item.kind !== "need" || item.need.action.type !== "staged") return [];
      const write = stagedById.get(item.need.action.id);
      return write ? [{ item, write }] : [];
    });
    const renderApprovalsBody = () => {
      if (visibleStagedWrites.length < 2) {
        return visibleApprovals.map(renderApprovalItem);
      }
      const groups = new Map<string, { item: UnifiedTodoItem | DeliveryCard; write: StagedWrite }[]>();
      for (const entry of visibleStagedWrites) {
        const key = stagedApprovalGroupKey(entry.write);
        const list = groups.get(key) ?? [];
        list.push(entry);
        groups.set(key, list);
      }
      const nonStagedVisible = visibleApprovals.filter(
        (item) => !(item.kind === "need" && item.need.action.type === "staged" && stagedById.has(item.need.action.id)),
      );
      return (
        <>
          {Array.from(groups.entries()).map(([groupName, entries]) => {
            const groupIds = entries.filter(({ write }) => write.customMcp?.activity?.priceReview === undefined).map(({ write }) => write.id);
            return (
              <li key={`grp:${groupName}`} className="activity-app-group" data-approval-group={groupName}>
                <div className="activity-app-group-head">
                  <span className="activity-app-group-title">
                    <bdi>{isolate(groupName)}</bdi>{" "}
                    <span className="todo-count">{entries.length}</span>
                  </span>
                  {groupIds.length > 1 && (
                    <button
                      type="button"
                      className="activity-expand"
                      data-review-group={groupName}
                      onClick={(event) => reviewStaged(groupIds, 0, event.currentTarget, "overview")}
                    >
                      {t("Review group")} ({groupIds.length})
                    </button>
                  )}
                </div>
                <ul className="rail-cards todo-list">
                  {entries.map((e) => renderApprovalItem(e.item))}
                </ul>
              </li>
            );
          })}
          {nonStagedVisible.map(renderApprovalItem)}
        </>
      );
    };

    return (
      <div
        className="rail-scroll activity-scroll min-h-0"
        ref={scroll}
        tabIndex={-1}
      >
        <div className="activity-content">
          {showTriageFilters && (
            <div className="activity-triage-filters" role="group" aria-label={t("Filter pending items")}>
              <button
                type="button"
                className="activity-filter-chip"
                data-triage-filter="all"
                aria-pressed={effectiveTodoFilter === "all"}
                onClick={() => setTodoFilter("all")}
              >
                {t("All")} <span className="num">{totalTriageCount}</span>
              </button>
              {presentTriageCats.map((cat) => (
                <button
                  key={cat.key}
                  type="button"
                  className="activity-filter-chip"
                  data-triage-filter={cat.key}
                  aria-pressed={effectiveTodoFilter === cat.key}
                  onClick={() => setTodoFilter(cat.key)}
                >
                  {t(cat.label)} <span className="num">{categoryCounts[cat.key]}</span>
                </button>
              ))}
            </div>
          )}
          {showApprovals && (
            <section
              ref={measureApprovalPin}
              className={`activity-pin${expanded ? " is-expanded" : ""}${highlightPin ? " is-highlighted" : ""}`}
              aria-label={t("Pending approval")}
            >
              <div className="activity-approval-head activity-section-head">
                <h3>{t("Pending approval")} <span className="todo-count on">{approvals.length}</span></h3>
                {approvals.length > APPROVAL_PREVIEW && (
                  <button
                    type="button"
                    className="activity-expand"
                    aria-expanded={expanded}
                    aria-controls={approvalListId}
                    onClick={() => {
                      setExpanded(!expanded);
                      if (scroll.current) scroll.current.scrollTop = 0;
                    }}
                  >
                    {expanded ? t("Show fewer") : t("Show {count} more").replace("{count}", String(approvals.length - APPROVAL_PREVIEW))}
                  </button>
                )}
              </div>
              <ul className="rail-cards todo-list activity-approval-preview" id={approvalListId}>
                {renderApprovalsBody()}
              </ul>
            </section>
          )}
          {notices}
          {hasAttention && (() => {
            const attentionRows: ReactNode[] = [
              ...filteredAttention.map(renderUnifiedTodoItem),
              ...filteredLegacy.map((write) => {
                const activity = write.customMcp?.activity;
                const source = write.customMcp?.connectionName ?? write.app;
                const subject = mcpActivitySubject(activity, t);
                return (
                  <li key={`legacy:${write.id}`} className="needrow">
                    <RailCard
                      tone="warn"
                      statusLabel={t("Outcome unconfirmed")}
                      source={source ? <bdi>{isolate(source)}</bdi> : t("Workspace")}
                      title={<bdi>{isolate(activity ? mcpActivityTitle(activity, t) : titleOf(write, t))}</bdi>}
                      subject={subject ? <bdi>{isolate(subject)}</bdi> : undefined}
                      age={ageText(write.createdAt, t)}
                      meta={activity?.impact ? t(activity.impact) : t("External")}
                      external
                      onOpen={(event) => reviewStaged([write.id], 0, event.currentTarget)}
                    />
                  </li>
                );
              }),
              ...filteredNeedsAttention,
            ];
            const visibleAttention = attentionExpanded ? attentionRows : attentionRows.slice(0, ATTENTION_PREVIEW);
            return (
              <section className="activity-section" aria-label={t("Needs attention")}>
                <div className="activity-section-head">
                  <h3>{t("Needs attention")} <span className="todo-count">{attentionRows.length}</span></h3>
                  {attentionRows.length > ATTENTION_PREVIEW && (
                    <button
                      type="button"
                      className="activity-expand"
                      data-attention-expand
                      aria-expanded={attentionExpanded}
                      aria-controls={attentionListId}
                      onClick={() => setAttentionExpanded((open) => !open)}
                    >
                      {attentionExpanded
                        ? t("Show fewer")
                        : t("Show {count} more").replace("{count}", String(attentionRows.length - ATTENTION_PREVIEW))}
                    </button>
                  )}
                </div>
                <ul className="rail-cards todo-list" id={attentionListId}>
                  {visibleAttention}
                </ul>
              </section>
            );
          })()}
          {(deliverySlowCount > 0 || deliveryFailures.length > 0) && (
            <section className="activity-section" aria-label={t("Delivery status")}>
              <div className="activity-section-head"><h3>{t("Delivery status")}</h3></div>
              {deliverySlowCount > 0 && (
                <p className="activity-delivery-loading" role="status">
                  {deliverySlowCount === 1
                    ? t("Loading PR status…")
                    : t("Loading PR status for {count} pull requests…").replace("{count}", String(deliverySlowCount))}
                </p>
              )}
              {deliveryFailures.length > 0 && (
                <ul className="rail-cards">
                  {deliveryFailures.map(({ target, retrying }) => (
                    <li key={deliveryTargetKey(target)} className="needrow">
                      <RailCard
                        className="activity-delivery-failure"
                        tone="warn"
                        statusLabel={t("Delivery status unavailable")}
                        source={target.issue}
                        meta={`PR #${target.pr}`}
                        title={<bdi>{isolate(target.title)}</bdi>}
                        disabled={!onOpenIssue}
                        onOpen={() => openIssue(target.issue)}
                        details={
                          <button
                            type="button"
                            className="activity-delivery-retry lnk"
                            aria-label={retrying ? t("Retrying…") : t("Retry delivery status for {issue}").replace("{issue}", target.issue)}
                            aria-disabled={retrying}
                            onClick={(event) => {
                              if (retrying) return;
                              deliveryRetryOpener.current = event.currentTarget;
                              managedDelivery?.refresh(target);
                            }}
                          >
                            {t(retrying ? "Retrying…" : "Retry")}
                          </button>
                        }
                      />
                    </li>
                  ))}
                </ul>
              )}
            </section>
          )}
          {count === 0 && !hasAnyAttention && liveFeedItems.length === 0 && agentKnown && actionSourcesKnown && (
            <p className="activity-empty">{t("No approvals or follow-ups pending.")}</p>
          )}
          {liveFeedItems.length > 0 && (
            <section className="activity-section" aria-label={t("In progress")}>
              <div className="activity-section-head">
                <h3>
                  <Link href="/activity?state=in_progress" className="activity-head-link" onClick={closeDrawerImmediate}>
                    <span>{t("In progress")}</span>
                    <span className="todo-count live">{liveFeedItems.length}</span>
                    <span className="activity-head-chev" aria-hidden="true">›</span>
                  </Link>
                  {stalledCount > 0 && (
                    <Link href="/activity?state=stalled" className="stalled-chip num" onClick={closeDrawerImmediate}>
                      {t("{count} stalled").replace("{count}", String(stalledCount))}
                    </Link>
                  )}
                </h3>
                {liveFeedItems.length > LIVE_PREVIEW && (
                  <button
                    type="button"
                    className="activity-expand"
                    aria-expanded={liveExpanded}
                    onClick={() => setLiveExpanded((open) => !open)}
                  >
                    {liveExpanded
                      ? t("Show fewer")
                      : t("Show {count} more").replace("{count}", String(liveFeedItems.length - LIVE_PREVIEW))}
                  </button>
                )}
              </div>
              <ul className="rail-cards">
                {visibleLive.map((item) => (
                  <li key={`agent:${item.id}`} className="needrow" data-feed-item={item.id} data-feed-state={item.state}>
                    <LiveJobCard
                      item={item}
                      inlineOpen={inlineOpenId === item.id}
                      readOnly={readOnly}
                      onToggleInline={() => setInlineOpenId((cur) => (cur === item.id ? null : item.id))}
                      onOpen={(opener) => openFeedDetail({ kind: "feed_item", item }, opener)}
                      onSteer={onSteerFeedItem}
                      onCheckStatus={() => {
                        void resources.agents.revalidate();
                        onToast?.(t("Checked daemon status"));
                      }}
                      onOpenIssue={onOpenIssue ? openIssue : undefined}
                      onAsk={onAskFeedItem}
                    />
                  </li>
                ))}
              </ul>
            </section>
          )}
          <section className="activity-section" aria-label={t("Recent activity")}>
            <div className="activity-section-head">
              <h3 tabIndex={-1} ref={recentHeading}>{t("Recent activity")}</h3>
              <select
                className="activity-filter"
                aria-label={t("Filter recent activity")}
                value={feedFilter}
                onChange={(event) => setFeedFilter(event.currentTarget.value as ActivityFilter)}
              >
                <option value="all">{t("All updates")}</option>
                <option value="tickets">{t("Tickets")}</option>
                <option value="workspace">{t("Workspace")}</option>
                {FEED_CATEGORY_ORDER.filter((entry) => entry.key !== "action").map(({ key, label }) => (
                  <option key={key} value={key}>{t(label)}</option>
                ))}
              </select>
            </div>
            {agentNotices}
            {recentRows.length > 0 || (feedFilter === "all" && settled.length > 0) ? (
              <ul className="rail-cards">
                {recentRows.map((row) => row.row)}
                {feedFilter === "all" && settled.map(renderUnifiedTodoItem)}
              </ul>
            ) : !loading && agentKnown && actionSourcesKnown && (feedFilter !== "all" || decided.length === 0) && (
              <p className="activity-empty">{t("No activity in this category yet.")}</p>
            )}
            {feedFilter === "all" && permissionHistory}
            {(items.length > 0 || recentRows.length > 0) && (
              <div className="recent-history-foot">
                <Link href="/activity" className="activity-view-all" onClick={closeDrawerImmediate}>
                  {t("View all")} →
                </Link>
              </div>
            )}
          </section>
        </div>
      </div>
    );
  };

  const streamStatus = (liveAgents: boolean) => (
    <div className="activity-status">
      {staged.failedUnseen && (
        <button type="button" className="activity-failed" onClick={showRecent} aria-label={t("A write was approved but did not apply")}>
          <span className="dx-dot" aria-hidden="true" />
          {t("Failed")}
        </button>
      )}
      {streamHealthy && (
        <span className="rail-stream-pill" aria-live="polite">
          <span className={`live-dot${liveAgents ? " active" : ""}`} aria-hidden="true" />
          {t("Live")}
        </span>
      )}
    </div>
  );

  return (
    <>
      <AgentUpdates includeMasterReports={!privateHome}>
        {({ items, notices: agentNotices, loading, known }) => {
          const coveredIssueIds = coveredAttentionIssueIds({
            needs: cards.filter((n) => !isDone(n)),
            localAssignments: localAssignmentTodos,
            deliveryCards,
          });
          const dedupedAttentionFeed = dedupeAttentionFeedItems(items, {
            coveredIssueIds,
            skipItem: (item) =>
              !readOnly &&
              item.state === "action_required" &&
              item.operator_action?.kind === "delivery_enqueue" &&
              managedDelivery?.replaces(
                item.ticket_id,
                item.pr_ref,
                item.operator_action?.head_sha ?? item.head_sha,
              ) === true,
          });
          const attentionFeedIds = new Set(dedupedAttentionFeed.map((item) => item.id));
          const mobileCount = count + dedupedAttentionFeed.length;
          const mobileCountLabel = mobileCount > 0 ? `${mobileCount}${assignmentRead ? "+" : ""}` : null;
          const status = streamStatus(hasLiveAgents || items.some((item) => isLiveFeedState(item.state)));
          const panel = renderPanel(items, agentNotices, loading, known, attentionFeedIds);
          return (
            <>
              {drawerToken === null ? (
                <div className="hidden rail:block h-full min-h-0">
                  <section className="needsrail overflow-hidden rounded-lg" aria-label={t("Activity")}>
                    <header className="activity-header">
                      <h2 ref={activityTitle} tabIndex={-1} data-home-activity-focus>{t("Activity")}</h2>
                      {status}
                    </header>
                    {panel}
                  </section>
                </div>
              ) : (
                <DrawerShell
                  key={drawerToken}
                  kind="needs"
                  scrim="board"
                  modal
                  trapFocus
                  size="sm"
                  className="needsdrawer rail:hidden"
                  scrimClassName="rail:hidden"
                  closeLabel={t("Close")}
                  label={t("Activity")}
                  title={t("Activity")}
                  headerActions={status}
                  onClose={() => setDrawerToken((cur) => cur === drawerToken ? null : cur)}
                >
                  {panel}
                </DrawerShell>
              )}
              <button
                type="button"
                className="needbtn rail:hidden"
                ref={needBtn}
                onClick={openDrawer}
                aria-expanded={drawer}
                aria-label={mobileCountLabel !== null
                  ? t("Activity — {count} waiting").replace("{count}", mobileCountLabel)
                  : t("Open Activity")}
              >
                {t("Activity")}
                {(!countKnown || mobileCount > 0) && (
                  <span className="chip bg-warn/15 text-warn">{mobileCountLabel ?? "…"}</span>
                )}
              </button>
            </>
          );
        }}
      </AgentUpdates>
      {review !== null && (
        <StagedWriteDetail
          decisions={staged}
          store={homeDecisions}
          queue={review.queue}
          at={review.at}
          readOnly={readOnly}
          home
          initialView={review.initialView}
          onAt={(at) => setReview((r) => (r === null ? r : { ...r, at }))}
          onClose={closeStaged}
        />
      )}
      <RailTodoDrawer
        target={visibleTodoTarget}
        needs={cards}
        readOnly={readOnly}
        canLocalDispatch={canLocalDispatch}
        scopedHost={scopedHost}
        hostedRoster={hostedRoster}
        onOpenIssue={openIssue}
        onToast={onToast}
        onAsk={onAsk ? (need) => ask(need) : undefined}
        onDone={doneTodo}
        onHide={hideTodo}
        onSent={() => {
          closeDrawerImmediate();
          onSent?.();
        }}
        onRoutineDecided={decideRoutine}
        onClose={closeTodoDetail}
      />
      <RailFeedDrawer
        target={feedTarget?.kind === "staged_receipt"
          ? currentFeedWrite ? { kind: "staged_receipt", write: currentFeedWrite }
            : decisionsOn && staged.phase === "ready" && feedTarget.checkable ? { kind: "missing_receipt", id: feedTarget.id } : null
          : feedTarget}
        attempt={currentFeedWrite ? staged.attempts.get(currentFeedWrite.id) : undefined}
        readOnly={readOnly}
        onCheckDecision={(id) => homeDecisions.checkDecision(id)}
        onReviewDecision={(id) => {
          const queue = stagedQueue(id);
          const at = queue.indexOf(id);
          if (at < 0) return;
          closeFeedDetail(false);
          reviewStaged(queue, at, detailOpener.current);
        }}
        onAskFeedItem={onAskFeedItem ? (item) => {
          closeDrawerImmediate();
          onAskFeedItem(item);
        } : undefined}
        onAskNeed={onAsk ? (need) => ask(need) : undefined}
        onOpenIssue={openIssue}
        onClose={closeFeedDetail}
      />
      {activeDeliveryTarget && (
        <HostedDeliveryActivityDrawer
          key={`${deliveryTargetKey(activeDeliveryTarget)}\t${activeDeliveryTarget.head}`}
          target={activeDeliveryTarget}
          readOnly={readOnly}
          onOpenIssue={onOpenIssue ? (issue) => {
            setDeliveryTarget(null);
            openIssue(issue);
          } : undefined}
          onClose={closeDelivery}
          onChange={() => {
            managedDelivery?.refresh(activeDeliveryTarget);
            void resources.overview.revalidate();
          }}
        />
      )}
    </>
  );
}
