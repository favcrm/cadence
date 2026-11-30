import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { useWriteBlock } from "../auth/WriteGate";
import type { ResourceState } from "../../lib/cache";
import type { AgentFeedItem, AgentsPayload, DocumentFollowUps, HostedLocalAssignmentTodo, ManagedDeliveryTarget, Overview } from "../../lib/types";
import { activityTimeMs } from "../../lib/fmt";
import { ageWords, kindSpec, stagedNeed, todoSplit, updateTitle, withStaged, type HomeNeed } from "./needs";
import StagedWriteDetail, { noticeText } from "../decisions/StagedWriteDetail";
import { ageText, failureReason, isUncertain, isolate, outcomeOf, reasonText, titleOf } from "../decisions/stagedWrite";
import { homeDecisions, useDecisions } from "../decisions/useDecisions";
import AgentUpdates from "./AgentUpdates";
import { useTranslate } from "../../lib/locale";
import { READ_ONLY_COPY } from "./AnswerForm";
import TodoCard from "./TodoCard";
import { RailCard } from "./RailCard";
import RailTodoDrawer, { type RailTodoTarget } from "./RailTodoDrawer";
import RailFeedDrawer, { type RailFeedTarget } from "./RailFeedDrawer";
import { feedBucketForState, feedCategoriesForItem, feedToneForState, isLiveFeedState } from "./feedRailModel";
import {
  decidedWriteStatusLabel,
  FEED_CATEGORY_ORDER,
  feedCategoriesForDecidedWrite,
  feedCategoriesForInfoNeed,
  localAssignmentPresentation,
  sortUnifiedTodos,
  todoCategoryForNeed,
  waitingRoutineReason,
  type FeedCategory,
  type FeedCategoryKey,
  type UnifiedTodoItem,
  type RailTone,
} from "./railModel";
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
import { deliveryTargetKey, useManagedDeliveryActivity } from "./useManagedDeliveryActivity";

export { NeedMenu } from "./NeedMenu";

export type DocumentFollowUpState = DocumentFollowUps | { status: "loading" };

const APPROVAL_PREVIEW = 3;
const RAIL_WIDTH = 1100;
type ActivityFilter = FeedCategory | "tickets" | "workspace";
const NO_DELIVERY_TARGETS: readonly ManagedDeliveryTarget[] = [];

type DeliveryCard = {
  kind: "managed_delivery";
  key: string;
  target: ManagedDeliveryTarget;
  head: string | null;
  placement: "approval" | "attention" | "recent";
  label: string;
  tone: RailTone;
  live?: boolean;
  summary?: string;
  at: number;
};

function deliveryCardStatus(
  phase: string,
  allPassed: boolean,
  wasEjected: boolean,
): Pick<DeliveryCard, "placement" | "label" | "tone" | "live" | "summary"> {
  switch (phase) {
    case "ready_for_approval": return { placement: "approval", label: "Ready for approval", tone: "warn" };
    case "ready_to_queue": return { placement: "attention", label: "Ready to queue", tone: "info", summary: "Already approved" };
    case "not_started": return { placement: "attention", label: "Start managed reviews", tone: "info" };
    case "changes_requested": return { placement: "attention", label: "Review needs attention", tone: "warn" };
    case "reviewing": return { placement: "recent", label: "Reviews in progress", tone: "info", live: true };
    case "waiting_for_gate":
      if (wasEjected) return { placement: "attention", label: "Removed from merge queue", tone: "warn" };
      return allPassed
        ? { placement: "recent", label: "Reviews finished", tone: "ok", summary: "Waiting for merge checks" }
        : { placement: "recent", label: "Waiting for merge checks", tone: "muted" };
    case "merge_requested": return { placement: "recent", label: "Merge requested", tone: "info" };
    case "queued": return { placement: "recent", label: "Queued", tone: "ok" };
    case "merged": return { placement: "recent", label: "Merged", tone: "ok" };
    case "queue_unconfirmed": return { placement: "attention", label: "Queue status unconfirmed", tone: "warn" };
    case "queue_unavailable": return { placement: "attention", label: "GitHub queue unavailable", tone: "warn" };
    default: return { placement: "attention", label: "Delivery status unavailable", tone: "muted" };
  }
}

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
  onSent,
  decisions: decisionsOn = false,
  templateRail,
  templateCount,
  templateList,
  hasLiveAgents = false,
  streamDegraded = false,
  deepLinkActionId = null,
  onClearDeepLinkAction,
}: {
  /** Only Master Home supplies the existing operator overview. */
  overview?: ResourceState<Overview>;
  documentFollowUps?: DocumentFollowUpState;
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
  /** True when the live event stream is degraded to 15s polling. */
  streamDegraded?: boolean;
  /** CAD-2825: staged action ID from `/?action=<actionId>` deep-link. */
  deepLinkActionId?: string | null;
  onClearDeepLinkAction?: () => void;
}) {
  const [expanded, setExpanded] = useState(false);
  const [feedFilter, setFeedFilter] = useState<ActivityFilter>("all");
  const [todoTarget, setTodoTarget] = useState<RailTodoTarget | null>(null);
  const [feedTarget, setFeedTarget] = useState<RailFeedTarget | null>(null);
  const [deliveryTarget, setDeliveryTarget] = useState<(ManagedDeliveryTarget & { head: string }) | null>(null);

  const block = useWriteBlock(readOnly);
  const t = useTranslate();
  const privateHome = overview === undefined;
  const overviewData = overview?.data;
  const targets = readOnly ? NO_DELIVERY_TARGETS : (overviewData?.managed_delivery_targets ?? NO_DELIVERY_TARGETS);
  const { snapshots: deliverySnapshots, refresh: refreshDelivery } = useManagedDeliveryActivity(targets, (ready) => {
    const first = ready[0]!;
    onToast?.(
      ready.length > 1
        ? t("{count} pull requests need your decision in Activity.").replace("{count}", String(ready.length))
        : t(first.phase === "ready_to_queue"
          ? "{issue} is approved and ready to queue."
          : "{issue} is ready for your approval.").replace("{issue}", first.issue),
    );
  });
  const managedReadyHeads = useMemo(() => {
    const heads = new Map<string, string>();
    for (const target of targets) {
      const snapshot = deliverySnapshots.get(deliveryTargetKey(target));
      if (snapshot?.review.phase === "ready_for_approval" || snapshot?.review.phase === "ready_to_queue") {
        heads.set(`${target.issue}\t${target.repo}#${target.pr}`, snapshot.head);
      }
    }
    return heads;
  }, [targets, deliverySnapshots]);
  const deliveryCards: DeliveryCard[] = [];
  let deliveryLoading = false;
  for (const target of targets) {
    const key = deliveryTargetKey(target);
    const snapshot = deliverySnapshots.get(key);
    if (snapshot === undefined) {
      deliveryLoading = true;
      continue;
    }
    const slots = snapshot?.review.slots ?? [];
    const phase = snapshot?.review.phase ?? "unavailable";
    let at = 0;
    if (!["merged", "queued", "merge_requested"].includes(phase))
      for (const slot of slots) at = Math.max(at, slot.at ?? 0);
    deliveryCards.push({
      kind: "managed_delivery",
      key,
      target,
      head: snapshot?.head ?? null,
      at,
      ...deliveryCardStatus(phase, slots.length > 0 && slots.every((slot) => slot.status === "pass"), snapshot?.wasEjected ?? false),
    });
  }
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

  const stagedCards = useMemo(() => staged.pending.map((w) => stagedNeed(w, t)), [staged.pending, t]);
  const todo = useMemo(() => withStaged(split.todo.filter((need) =>
    need.action.type !== "merge" || !need.action.sha ||
      managedReadyHeads.get(`${need.action.issue}\t${need.action.pr?.toLowerCase()}`) !== need.action.sha.toLowerCase(),
  ), stagedCards), [split.todo, stagedCards, managedReadyHeads]);

  // The staged detail: the ids that were waiting when it opened, and where in them it is.
  const [review, setReview] = useState<{ queue: string[]; at: number } | null>(null);
  const [drawerToken, setDrawerToken] = useState<number | null>(null);
  const drawerSeq = useRef(0);
  const drawer = drawerToken !== null;
  const openDrawer = () => {
    drawerSeq.current += 1;
    setDrawerToken(drawerSeq.current);
  };
  const closeDelivery = () => {
    setDeliveryTarget(null);
    if (deliveryTarget) refreshDelivery(deliveryTarget);
    restoreRailFocus(detailOpener.current);
  };
  const closeDrawerImmediate = () => setDrawerToken(null);

  // The floating button that owns the slide-over's focus on the way out.
  const needBtn = useRef<HTMLButtonElement | null>(null);
  const stagedOpener = useRef<Element | null>(null);
  const detailOpener = useRef<Element | null>(null);
  const activityTitle = useRef<HTMLHeadingElement | null>(null);
  const scroll = useRef<HTMLDivElement | null>(null);
  const recentHeading = useRef<HTMLHeadingElement | null>(null);
  const approvalListId = useId();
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

  const openFeedDetail = (next: RailFeedTarget, opener: HTMLElement | null) => {
    detailOpener.current = opener;
    if (next.kind === "decided_write" && outcomeOf(next.write) === "failed") {
      homeDecisions.markFailedSeen();
    }
    setFeedTarget(next);
  };

  const closeFeedDetail = (restoreFocus = true) => {
    setFeedTarget(null);
    if (restoreFocus !== false) restoreRailFocus(detailOpener.current);
  };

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

  useEffect(() => {
    if (todoTarget?.kind === "need" && !cards.some((n) => n.key === todoTarget.key)) {
      setTodoTarget(null);
    }
    if (
      todoTarget?.kind === "local_assignment" &&
      !localAssignmentTodos.some(
        (item) =>
          item.issue_id === todoTarget.item.issue_id &&
          localAssignmentFingerprint(item) === localAssignmentFingerprint(todoTarget.item),
      )
    ) {
      setTodoTarget(null);
    }
  }, [todoTarget, cards, localAssignmentTodos]);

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
  const deliveryWaiting = approvals.length + attention.length;
  for (const row of pending) {
    const batch = row.kind === "need" && row.need.action.type === "staged" ? row.need.action.batch : null;
    if (row.category === "approvals" && batch?.status !== "running" && batch?.status !== "partial_failed") approvals.push(row);
    else attention.push(row);
  }
  const visibleApprovals = expanded ? approvals : approvals.slice(0, APPROVAL_PREVIEW);
  const settled = unifiedTodos.filter((row) => row.kind === "need" && isDone(row.need));

  const count = pending.length + deliveryWaiting + (templateList ? 0 : (templateCount ?? 0));
  const countKnown =
    !deliveryLoading &&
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

  const reviewStaged = (queue: string[], at: number, opener: Element | null = document.activeElement) => {
    stagedOpener.current = opener;
    homeDecisions.clearNotice();
    setReview({ queue, at });
  };

  // CAD-2364: a chip in the thread opens the same review card, over what is waiting now.
  const openStaged = useRef<(id: string, opener: HTMLElement) => void>(() => {});
  openStaged.current = (id: string, opener: HTMLElement) => {
    const queue = staged.pending.map((w) => w.id);
    const at = queue.indexOf(id);
    if (at >= 0) reviewStaged(queue, at, opener);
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
    const queue = staged.pending.map((w) => w.id);
    const at = queue.indexOf(deepLinkActionId);
    if (at >= 0) {
      setDeepLinkNotice(null);
      reviewStaged(queue, at, null);
      onClearDeepLinkAction?.();
      return;
    }
    const decidedMatch = staged.decided.find((w) => w.id === deepLinkActionId);
    if (decidedMatch) {
      const msg = t("That staged action has already been decided.");
      setDeepLinkNotice(msg);
      onToast?.(msg);
      openFeedDetail({ kind: "decided_write", write: decidedMatch }, null);
      onClearDeepLinkAction?.();
      return;
    }
    const msg = t("That staged action is no longer pending (it may already have been decided or expired).");
    setDeepLinkNotice(msg);
    onToast?.(msg);
    onClearDeepLinkAction?.();
  }, [deepLinkActionId, decisionsOn, staged.phase, staged.pending, staged.decided, onClearDeepLinkAction, onToast, t]);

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
            disabled={!item.head && !onOpenIssue}
            onOpen={(event) => {
              if (!item.head) {
                openIssue(item.target.issue);
                return;
              }
              detailOpener.current = event.currentTarget;
              setDeliveryTarget({ ...item.target, head: item.head });
            }}
          />
        </li>
      );
    }
    if (item.kind === "need") {
      return (
        <TodoCard
          key={item.key}
          need={item.need}
          doneText={marksFor(local, item.need).doneText}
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
    !deliveryLoading &&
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
      {staged.notice && review === null && (
        <p className="todo-note text-label text-ink-300 px-3 pt-2" role="status">
          <span>{noticeText(staged.notice, t)}</span>
          {staged.notice.outcome !== "still-waiting" && (
            <button type="button" className="lnk text-label" onClick={showRecent}>
              {t("View in Activity")}
            </button>
          )}
        </p>
      )}
      {overview && !overviewData && overview.status === "failed" && (
        <p className="rail-state-card fail">{t("The list couldn't be loaded. It will try again.")}</p>
      )}
      {overview && !overviewData && overview.status !== "failed" && (
        <p className="rail-state-card">{t("Reading what needs you…")}</p>
      )}
      {stagedLoading && pending.length === 0 && (!overview || overviewData) && (
        <p className="rail-state-card">{t("Reading what needs you…")}</p>
      )}
      {stagedFailed && (
        <p className="rail-state-card fail" role="alert">{t("The list couldn't be loaded. It will try again.")}</p>
      )}
      {deliveryLoading && (
        <p className="rail-state-card">{t("Checking delivery gates…")}</p>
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

  const renderPanel = (items: readonly AgentFeedItem[], agentNotices: ReactNode, loading: boolean, agentKnown: boolean) => {
    const recent: ActivityEntry[] = [];
    const needsAttention: ReactNode[] = [];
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
      if (item.state === "action_required" && action?.kind === "delivery_enqueue" && head &&
          managedReadyHeads.get(`${item.ticket_id}\t${item.pr_ref?.toLowerCase()}`) === head.toLowerCase()) continue;
      const at = activityTimeMs(item.updated_at);
      const row = (
        <li key={`agent:${item.id}`} className="needrow" data-feed-item={item.id} data-feed-state={item.state}>
          <RailCard
            tone={feedToneForState(item.state)}
            live={isLiveFeedState(item.state)}
            statusLabel={t(item.state_label)}
            source={<bdi>{isolate(item.alias)}</bdi>}
            title={<bdi>{isolate(item.latest_action || item.task_title)}</bdi>}
            meta={item.ticket_id}
            age={ageAt(at)}
            onOpen={(event) => openFeedDetail({ kind: "feed_item", item }, event.currentTarget)}
          />
        </li>
      );
      if (item.operator_action || feedBucketForState(item.state) === "attention") needsAttention.push(row);
      else recent.push({ at, categories: feedCategoriesForItem(item), scope: item.ticket_id ? "tickets" : "workspace", row });
    }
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
    for (const write of staged.decided.slice(0, 8)) {
      const outcome = outcomeOf(write);
      const at = write.decidedAt ?? write.createdAt;
      const status = decidedWriteStatusLabel(write, outcome, t);
      const reason =
        outcome === "failed" || (outcome === "unconfirmed" && write.connected !== null && isUncertain(write))
          ? reasonText(failureReason(write), t)
          : write.target?.label;
      recent.push({
        at,
        categories: feedCategoriesForDecidedWrite(write),
        scope: "workspace",
        row: (
          <li key={`write:${write.id}`} className="needrow" data-decided-write data-fail={outcome === "failed" ? "" : undefined}>
            <RailCard
              className="decided-card"
              tone={outcome === "failed" ? "fail" : outcome === "unconfirmed" ? "warn" : "ok"}
              statusLabel={status}
              source={write.app ? <bdi>{isolate(write.app)}</bdi> : t("Workspace")}
              title={<bdi>{isolate(titleOf(write, t))}</bdi>}
              age={ageText(at, t)}
              summary={reason ? <bdi>{isolate(reason)}</bdi> : undefined}
              meta={write.connected !== null ? t("External") : undefined}
              external={write.connected !== null}
              onOpen={(event) => openFeedDetail({ kind: "decided_write", write }, event.currentTarget)}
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
    const hasAttention = attention.length > 0 || needsAttention.length > 0;
    return (
      <div
        className="rail-scroll activity-scroll min-h-0"
        ref={scroll}
        tabIndex={-1}
        style={{ "--activity-preview-count": expanded ? 0 : visibleApprovals.length } as CSSProperties}
      >
        <div className="activity-content">
          {approvals.length > 0 && (
            <section className={`activity-pin${expanded ? " is-expanded" : ""}`} aria-label={t("Pending approval")}>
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
                {visibleApprovals.map(renderUnifiedTodoItem)}
              </ul>
            </section>
          )}
          {notices}
          {hasAttention && (
            <section className="activity-section" aria-label={t("Needs attention")}>
              <div className="activity-section-head"><h3>{t("Needs attention")}</h3></div>
              <ul className="rail-cards todo-list">
                {attention.map(renderUnifiedTodoItem)}
                {needsAttention}
              </ul>
            </section>
          )}
          {count === 0 && !hasAttention && agentKnown && actionSourcesKnown && (
            <p className="activity-empty">{t("No approvals or follow-ups pending.")}</p>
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
      <span className={`rail-stream-pill${streamDegraded ? " warn" : ""}`} aria-live="polite">
        {!streamDegraded && <span className={`live-dot${liveAgents ? " active" : ""}`} aria-hidden="true" />}
        {streamDegraded ? t("Poll 15s") : t("Live")}
      </span>
    </div>
  );

  return (
    <>
      <AgentUpdates includeMasterReports={!privateHome}>
        {({ items, notices: agentNotices, loading, known }) => {
          const status = streamStatus(hasLiveAgents || items.some((item) => isLiveFeedState(item.state)));
          const panel = renderPanel(items, agentNotices, loading, known);
          return drawerToken === null ? (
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
          );
        }}
      </AgentUpdates>
      <button
        type="button"
        className="needbtn rail:hidden"
        ref={needBtn}
        onClick={openDrawer}
        aria-expanded={drawer}
        aria-label={count > 0
          ? t("Activity — {count} waiting").replace("{count}", String(count))
          : t("Open Activity")}
      >
        {t("Activity")}
        {(!countKnown || count > 0) && (
          <span className="chip bg-warn/15 text-warn">{count > 0 ? count : "…"}</span>
        )}
      </button>
      {review !== null && (
        <StagedWriteDetail
          decisions={staged}
          store={homeDecisions}
          queue={review.queue}
          at={review.at}
          readOnly={readOnly}
          home
          onAt={(at) => setReview((r) => (r === null ? r : { ...r, at }))}
          onClose={closeStaged}
        />
      )}
      <RailTodoDrawer
        target={todoTarget}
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
        target={feedTarget}
        readOnly={readOnly}
        onAskFeedItem={onAskFeedItem ? (item) => {
          closeDrawerImmediate();
          onAskFeedItem(item);
        } : undefined}
        onAskNeed={onAsk ? (need) => ask(need) : undefined}
        onOpenIssue={openIssue}
        onClose={closeFeedDetail}
      />
      {deliveryTarget && !readOnly && targets.some((target) => deliveryTargetKey(target) === deliveryTargetKey(deliveryTarget)) && (
        <HostedDeliveryActivityDrawer
          key={`${deliveryTargetKey(deliveryTarget)}\t${deliveryTarget.head}`}
          target={deliveryTarget}
          readOnly={readOnly}
          onOpenIssue={onOpenIssue ? (issue) => {
            setDeliveryTarget(null);
            openIssue(issue);
          } : undefined}
          onClose={closeDelivery}
          onChange={() => {
            refreshDelivery(deliveryTarget);
            void resources.overview.revalidate();
          }}
        />
      )}
    </>
  );
}
