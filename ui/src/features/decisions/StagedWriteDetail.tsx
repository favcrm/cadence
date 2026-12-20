import { useEffect, useMemo, useRef, useState } from "react";
import DrawerShell from "../app-shell/shared/DrawerShell";
import PriceReviewDrawer from "./PriceReviewDrawer";
import { useWriteBlock } from "../auth/WriteGate";
import { READ_ONLY_COPY } from "../home/AnswerForm";
import { useTranslate } from "../../lib/localeText";
import { mcpActivityTitle } from "./mcpActivity";
import { ageText, approvable, askedBy, isExternalToolDecision, isLegacyExternalRequest, knowledgeConflictChange, stagedDomain, stagedDomainLabel, titleOf, visible, type ReminderInput } from "./stagedWrite";
import type { DecideResult, DecisionsState, DecisionsStore, Verb } from "./useDecisions";
import { partitionGroupQueue } from "./stagedBatchSelect";
import AccessRequestDrawer from "./AccessRequestDrawer";
import { isBatchActive } from "./actionBatch";
import ActionBatchDrawer, { BatchDetailPane } from "./ActionBatchDrawer";
import ShareRequestDrawer from "./ShareRequestDrawer";
import CheckActionStatus from "./CheckActionStatus";
import { fmtInZone } from "../../lib/timeZone";
import { reminderNextOccurrence, ticketReminderCondition } from "./reminderPreview";
import { ApprovalsTab } from "./StagedWriteApprovalsTab";
import { StagedWriteGroupDrawer } from "./StagedWriteGroupDrawer";
import { AuditTab, EvidenceTab, OverviewTab, toolReceipt } from "./StagedWriteInfoTabs";
import { B, safeLink, type DetailTabId } from "./stagedWriteDetailHelpers";
import "../agents/routines.css";
import "./decisions.css";

export { noticeText } from "./stagedWriteDetailHelpers";

/** How long a newly shown inline item ignores Approve and Always allow. */
export const ARM_MS = 800;
/** Shorter visible arming delay in StagedWriteDetail so accidental double-clicks are blocked without feeling broken. */
const DRAWER_ARM_MS = 400;

/**
 * CAD-2186: one staged write in the shared DrawerShell, with the queue of
 * what is waiting. The shell is mounted once per opening: deciding advances
 * the queue by changing props, so the drawer never re-opens, and Show raw is
 * state inside the body, so opening it touches nothing else.
 */
export default function StagedWriteDetail({
  decisions,
  store,
  queue,
  at,
  readOnly,
  home = false,
  batchInPane = false,
  initialView = "single",
  onAt,
  onClose,
}: {
  decisions: DecisionsState;
  store: DecisionsStore;
  /** The ids that were waiting when the detail opened ("n of m" does not recount). */
  queue: readonly string[];
  at: number;
  readOnly: boolean;
  home?: boolean;
  batchInPane?: boolean;
  initialView?: "single" | "overview";
  onAt: (index: number) => void;
  onClose: () => void;
}) {
  const t = useTranslate();
  const block = useWriteBlock(readOnly);
  const id = queue[at] ?? "";
  const write = decisions.rows.find((r) => r.id === id) ?? null;
  const notice = decisions.notice?.actionId === id ? decisions.notice : null;
  const attempt = decisions.attempts.get(id);
  const busy = [...decisions.attempts.values()].find((a) => a.phase === "busy");
  const pending = write?.status === "pending";
  const activeBatch = write?.kind === "action_batch" && write.batch != null && isBatchActive(write.batch);
  const lost = decisions.phase === "unavailable" || attempt?.phase === "access";
  // Our own decision leaves "pending" a moment before the queue advances.
  const mine = useRef<string | null>(null);
  // This drawer may reopen while its own request from a previous mount settles.
  const resumed = useRef<string | null>(attempt?.phase === "busy" ? id : null);
  const receipt = toolReceipt(write);
  const providerUncertain = receipt?.execution === "Tool execution unconfirmed";
  const uncertain = providerUncertain || attempt?.phase === "unconfirmed";
  const legacyExternal = write !== null && isLegacyExternalRequest(write, decisions.externalApprovalReceipts);
  const approvalRefresh = write !== null && isExternalToolDecision(write) ? decisions.approvalRefresh : "idle";
  const showApprovalRefresh = approvalRefresh !== "idle" && pending && !uncertain && !legacyExternal && !lost && block === null && busy === undefined;
  const approveButton = useRef<HTMLButtonElement>(null);
  const legacyReview = home === true && legacyExternal && !uncertain && !lost;
  // Unsure of our own decision wins over "decided elsewhere": Check again reports the real outcome.
  const elsewhere = !lost && !uncertain && !pending && !activeBatch && mine.current !== id && resumed.current !== id;
  const idRef = useRef(id);
  const scope = useRef(0);
  if (idRef.current !== id) {
    scope.current++;
    mine.current = null;
    resumed.current = null;
  }
  idRef.current = id;
  const atRef = useRef(at);
  atRef.current = at;
  const [tab, setTab] = useState<DetailTabId>("approvals");
  const [denyOpen, setDenyOpen] = useState(false);
  const [denyReason, setDenyReason] = useState("");
  const [alwaysOpen, setAlwaysOpen] = useState(false);
  const [alwaysTtl, setAlwaysTtl] = useState(86_400);
  const retainedReminder = attempt?.phase === "busy" || attempt?.phase === "unconfirmed" ? attempt.reminder : undefined;
  const [reminderDraft, setReminder] = useState<ReminderInput | undefined>(retainedReminder ?? write?.reminder);
  const reminder = retainedReminder ?? reminderDraft;
  const [reminderError, setReminderError] = useState(false);
  const [previewAt, setPreviewAt] = useState(Date.now);
  const reminderDue = useMemo(
    () => reminder ? reminderNextOccurrence(reminder, previewAt) : null,
    [reminder, previewAt],
  );
  const editReminder = (draft: ReminderInput) => {
    setReminder(draft);
    setPreviewAt(Date.now());
    setReminderError(false);
  };
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const canShowGroupOverview = queue.length > 1 && !batchInPane;
  const groupSessionKey = `${initialView}:${batchInPane ? "pane" : "modal"}:${queue.join("\u0000")}`;
  const groupPartition = useMemo(
    () => (canShowGroupOverview ? partitionGroupQueue(queue, decisions) : { ready: [], guarded: [] }),
    [canShowGroupOverview, queue, decisions],
  );
  const canStartOverview = canShowGroupOverview && initialView === "overview" && groupPartition.ready.length > 0;
  const [batchView, setBatchView] = useState<"overview" | "single">(() =>
    canStartOverview ? "overview" : "single",
  );
  const [deselectedIds, setDeselectedIds] = useState<Set<string>>(() => new Set());
  const [batchRunning, setBatchRunning] = useState(false);
  const [batchOutcomes, setBatchOutcomes] = useState<Record<string, { verb: Verb; status: "running" | DecideResult }>>({});
  const [batchProgress, setBatchProgress] = useState<{
    verb: Verb;
    done: number;
    total: number;
    stoppedReason: string | null;
  } | null>(null);

  const canStartOverviewRef = useRef(canStartOverview);
  canStartOverviewRef.current = canStartOverview;
  const prevGroupSessionKey = useRef(groupSessionKey);
  useEffect(() => {
    if (prevGroupSessionKey.current === groupSessionKey) return;
    prevGroupSessionKey.current = groupSessionKey;
    setBatchView(canStartOverviewRef.current ? "overview" : "single");
    setDeselectedIds(new Set());
    setBatchRunning(false);
    setBatchOutcomes({});
    setBatchProgress(null);
  }, [groupSessionKey]);
  const readyRows = useMemo(() => {
    if (!canShowGroupOverview) return [];
    const out: typeof groupPartition.ready = [];
    const seen = new Set<string>();
    for (const item of groupPartition.ready) {
      seen.add(item.id);
      out.push(item);
    }
    for (const item of groupPartition.guarded) {
      if (batchOutcomes[item.id] !== undefined && !seen.has(item.id)) {
        out.push({ id: item.id, index: item.index, write: item.write });
      }
    }
    return out.sort((a, b) => a.index - b.index);
  }, [canShowGroupOverview, groupPartition, batchOutcomes]);
  const guardRows = useMemo(
    () => (canShowGroupOverview ? groupPartition.guarded.filter((item) => batchOutcomes[item.id] === undefined) : []),
    [canShowGroupOverview, groupPartition, batchOutcomes],
  );
  const pendingReadyRows = useMemo(
    () => readyRows.filter((item) => item.write?.status === "pending" && batchOutcomes[item.id] === undefined),
    [readyRows, batchOutcomes],
  );
  const selectedPending = useMemo(
    () => pendingReadyRows.filter((item) => !deselectedIds.has(item.id)),
    [pendingReadyRows, deselectedIds],
  );

  const toggleGroupItem = (itemId: string) => {
    if (block !== null || readOnly || batchRunning) return;
    setDeselectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(itemId)) next.delete(itemId);
      else next.add(itemId);
      return next;
    });
  };

  const selectAllReady = () => {
    if (block !== null || readOnly || batchRunning) return;
    setDeselectedIds(new Set());
  };

  const clearAllReady = () => {
    if (block !== null || readOnly || batchRunning) return;
    setDeselectedIds(new Set(pendingReadyRows.map((item) => item.id)));
  };

  const jumpToItem = (index: number) => {
    if (batchRunning) return;
    onAt(index);
    setBatchView("single");
  };

  const runGroupBatch = async (verb: Verb, clicks = 1) => {
    if (clicks > 1 || block !== null || readOnly || batchRunning || busy !== undefined) return;
    const targets = selectedPending.map((item) => ({
      id: item.id,
      label: item.write ? titleOf(item.write, t) : item.id,
    }));
    if (targets.length === 0) return;
    setBatchRunning(true);
    setBatchProgress({ verb, done: 0, total: targets.length, stoppedReason: null });
    let stopped: string | null = null;
    for (let i = 0; i < targets.length; i += 1) {
      if (!alive.current) return;
      const target = targets[i]!;
      setBatchOutcomes((prev) => ({ ...prev, [target.id]: { verb, status: "running" } }));
      const outcome = await store.decide(target.id, verb);
      if (!alive.current) return;
      setBatchOutcomes((prev) => ({ ...prev, [target.id]: { verb, status: outcome } }));
      if (outcome !== "decided") {
        stopped =
          outcome === "unconfirmed"
            ? t("Stopped on \"{title}\": outcome unconfirmed. Inspect it individually before continuing.").replace("{title}", target.label)
            : outcome === "elsewhere"
              ? t("Stopped on \"{title}\": already decided elsewhere.").replace("{title}", target.label)
              : outcome === "access"
                ? t("Only the workspace owner can decide this batch.")
                : outcome === "refused"
                  ? t("Stopped on \"{title}\": request was refused by the board.").replace("{title}", target.label)
                  : t("Decisions are currently unavailable.");
        setBatchProgress({ verb, done: i + 1, total: targets.length, stoppedReason: stopped });
        break;
      }
      setBatchProgress({ verb, done: i + 1, total: targets.length, stoppedReason: null });
    }
    if (alive.current) setBatchRunning(false);
  };
  useEffect(() => {
    if (!reminderDraft && write?.reminder) setReminder(write.reminder);
  }, [write?.reminder, reminderDraft]);

  // A new item is a new subject: land on its title (the first mount is the shell's), and reset tab + deny note.
  const first = useRef(true);
  useEffect(() => {
    setTab("approvals");
    setDenyOpen(false);
    setDenyReason("");
    setAlwaysOpen(false);
    setAlwaysTtl(write?.grantSuggestion?.default_ttl_seconds ?? 86_400);
    setReminder(retainedReminder ?? write?.reminder);
    setReminderError(false);
    setPreviewAt(Date.now());
    if (first.current) {
      first.current = false;
      return;
    }
    document.querySelector<HTMLElement>(batchInPane ? ".dx-batch-pane h3" : '.crm-drawer[data-drawer="staged"] .crm-drawer-title')?.focus();
  }, [id]);

  /** The next item that is still waiting, else close. Nothing is decided by moving on. */
  const advance = () => {
    scope.current++;
    mine.current = null;
    const s = store.currentDecisions();
    for (let j = atRef.current + 1; j < queue.length; j++) {
      if (s.pending.some((p) => p.id === queue[j])) {
        onAt(j);
        return;
      }
    }
    onClose();
  };

  const run = async (work: () => Promise<string>, mode?: "check") => {
    const activeId = idRef.current;
    const activeScope = scope.current;
    mine.current = activeId;
    const result = await work();
    if (!alive.current || idRef.current !== activeId || scope.current !== activeScope) return;
    if (result === "decided") {
      const latest = store.currentDecisions().rows.find((r) => r.id === activeId);
      if (latest?.customMcp?.activity?.priceReview !== undefined) return;
      if (
        (latest?.kind === "action_batch" && (latest.batch?.status === "running" || latest.batch?.status === "partial_failed")) ||
        (mode === "check" && toolReceipt(latest)?.execution === "Tool execution unconfirmed")
      ) {
        mine.current = null;
        return;
      }
      advance();
    } else {
      mine.current = null;
    }
  };
  // A queued advance is not armed at once so a rapid second click on the previous item
  // cannot land on this one; first open is immediately armed.
  const lastArmedId = useRef(id);
  const armedAt = useRef(0);
  const [armed, setArmed] = useState(true);
  const arming = !armed || lastArmedId.current !== id;
  useEffect(() => {
    if (lastArmedId.current === id) {
      armedAt.current = 0;
      setArmed(true);
      return;
    }
    lastArmedId.current = id;
    armedAt.current = Date.now() + DRAWER_ARM_MS;
    setArmed(false);
    const timer = window.setTimeout(() => setArmed(true), DRAWER_ARM_MS);
    return () => window.clearTimeout(timer);
  }, [id]);
  const toggleDenyOpen = () => {
    setDenyOpen((prev) => {
      if (prev) setDenyReason("");
      return !prev;
    });
  };
  const act = (verb: Verb, forId: string, clicks: number) => {
    if (clicks > 1 || arming || Date.now() < armedAt.current) return;
    // The click is for the row that was on screen when the handler was made.
    if (forId !== idRef.current) return;
    if (block !== null || !pending || busy !== undefined || lost || uncertain || legacyExternal || approvalRefresh !== "idle") return;
    if (verb === "approve" && write !== null && !approvable(write)) return;
    if (verb === "approve" && write?.kind === "reminder_propose") {
      const now = Date.now();
      if (reminder && !("when" in reminder) && reminderDue !== null && reminderDue * 1000 <= now) {
        setPreviewAt(now);
        return;
      }
      if (!reminder || (!("when" in reminder) && reminderDue === null) || !reminder.text.trim()) {
        setReminderError(true);
        return;
      }
      setReminderError(false);
    }
    const reason = verb === "deny" && denyOpen ? denyReason : undefined;
    setAlwaysOpen(false);
    void run(() => store.decide(forId, verb, reason, verb === "approve" ? reminder : undefined));
  };
  const confirmAlways = () => {
    if (!write || !write.canAlwaysGrant || !write.grantSuggestion) return;
    if (block !== null || !pending || busy !== undefined || lost || uncertain || legacyExternal || approvalRefresh !== "idle") return;
    if (!approvable(write)) return;
    const suggestion = write.grantSuggestion;
    setAlwaysOpen(false);
    void run(
      () =>
        store.decide(write.id, "approve", undefined, undefined, {
          consent_confirmed: true,
          scope: suggestion.scope,
          ...(suggestion.max_lines !== undefined ? { max_lines: suggestion.max_lines } : {}),
          ...(suggestion.max_amount_minor !== undefined ? { max_amount_minor: suggestion.max_amount_minor } : {}),
          ttl_seconds: alwaysTtl,
        }),
    );
  };
  const check = async () => {
    if (busy !== undefined) return;
    const control = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    await run(() => store.checkDecision(idRef.current), "check");
    if (control) document.defaultView?.requestAnimationFrame(() => {
      if (!control.isConnected && document.activeElement === document.body)
        document.querySelector<HTMLElement>(batchInPane ? ".dx-batch-pane h3" : '.crm-drawer[data-drawer="staged"] .crm-drawer-title')?.focus({ preventScroll: true });
    });
  };
  const skip = () => {
    if (busy !== undefined) return;
    store.clearNotice();
    advance();
  };

  const n = queue.length;
  const label = t("Decision");
  if (batchInPane && (!write || write.kind !== "action_batch" || !write.batch)) {
    const toldElsewhere = attempt?.phase === "elsewhere";
    return (
      <BatchDetailPane
        title={lost || toldElsewhere ? label : t("Receipt unavailable")}
        busy={busy !== undefined}
        onClose={onClose}
        foot={
          <div className="crm-drawer-actions">
            {!lost && !toldElsewhere && <CheckActionStatus key={id} onCheck={check} />}
            {!lost && <button type="button" className="btn btn-sm" disabled={busy !== undefined} onClick={advance}>{t("Continue")}</button>}
          </div>
        }
      >
        <p className="issue-peek-note warn m-0" role="alert">
          {lost
            ? t("Only the workspace owner can decide this request.")
            : toldElsewhere
              ? t("Already decided elsewhere.")
              : t("The latest list does not include this request. Its outcome is still unknown.")}
        </p>
      </BatchDetailPane>
    );
  }
  if (canShowGroupOverview && batchView === "overview") {
    return (
      <StagedWriteGroupDrawer
        label={label}
        queueLength={queue.length}
        home={home}
        write={write}
        readyRows={readyRows}
        guardRows={guardRows}
        pendingReadyRows={pendingReadyRows}
        selectedPending={selectedPending}
        deselectedIds={deselectedIds}
        block={block}
        readOnly={readOnly}
        busy={busy !== undefined}
        batchRunning={batchRunning}
        batchOutcomes={batchOutcomes}
        batchProgress={batchProgress}
        t={t}
        onRunBatch={(verb, clicks) => void runGroupBatch(verb, clicks)}
        onSetView={setBatchView}
        onSelectAll={selectAllReady}
        onClearAll={clearAllReady}
        onToggleItem={toggleGroupItem}
        onJumpToItem={jumpToItem}
        onClose={onClose}
      />
    );
  }
  if (write === null) {
    const toldElsewhere = attempt?.phase === "elsewhere";
    // Gone from the list: nothing to approve here.
    return (
      <DrawerShell
        kind="staged"
        modal
        trapFocus
        scrim="board"
        size="md"
        label={label}
        title={lost || toldElsewhere ? label : t("Receipt unavailable")}
        foot={
          <div className="crm-drawer-actions">
            {!lost && !toldElsewhere && <CheckActionStatus key={id} onCheck={check} />}
            <button type="button" className={`btn btn-sm${lost || toldElsewhere ? " btn-primary" : ""}`} onClick={lost ? onClose : advance}>
              {lost ? t("Close") : t("Continue")}
            </button>
          </div>
        }
        onClose={onClose}
      >
        <p className="issue-peek-note warn m-0" role="alert">
          {lost
            ? t("Only the workspace owner can decide this request.")
            : toldElsewhere
              ? t("Already decided elsewhere.")
              : t("The latest list does not include this request. Its outcome is still unknown.")}
        </p>
      </DrawerShell>
    );
  }

  // AOS-779: grouped ActionBatch drawer with sample preview, progress bar, and Retry Failed Only.
  if (write.kind === "action_batch" && write.batch) {
    const gone = elsewhere || attempt?.phase === "elsewhere";
    return (
      <ActionBatchDrawer
        write={write}
        conversation={store.conversation}
        attempt={attempt}
        notice={notice}
        busy={busy !== undefined}
        lost={lost}
        uncertain={uncertain}
        elsewhere={gone}
        block={block}
        at={at}
        inPane={batchInPane}
        total={n}
        onApprove={(clicks) => {
          if (clicks <= 1 && Date.now() >= armedAt.current && write.id === idRef.current) {
            void run(() => store.decide(write.id, "approve"));
          }
        }}
        onDeny={(reason, clicks) => {
          if (clicks <= 1 && Date.now() >= armedAt.current && write.id === idRef.current) {
            void run(() => store.decide(write.id, "deny", reason));
          }
        }}
        onRetryFailed={(clicks) => {
          if (clicks <= 1 && Date.now() >= armedAt.current && write.id === idRef.current) {
            void run(() => store.retryBatchFailed(write.id));
          }
        }}
        onRefresh={() => {
          void store.reloadDecisions();
        }}
        onCheck={check}
        onContinue={advance}
        onSkip={skip}
        onClose={onClose}
      />
    );
  }

  // AOS-711: a member's request for an owner-only report has its own drawer and its own routes.
  if (write.share) {
    const gone = elsewhere || attempt?.phase === "elsewhere";
    const open = (clicks: number) => clicks <= 1 && !arming && Date.now() >= armedAt.current && block === null && pending && busy === undefined && !lost && !uncertain && !gone;
    return (
      <ShareRequestDrawer
        write={write}
        attempt={attempt}
        busy={busy !== undefined}
        lost={lost}
        uncertain={uncertain}
        elsewhere={gone}
        block={block}
        at={at}
        total={n}
        onShare={(clicks) => { if (open(clicks)) void run(() => store.decideShare(write.id, "share")); }}
        onDecline={(note, clicks) => { if (open(clicks)) void run(() => store.decideShare(write.id, "decline", note)); }}
        onCheck={check}
        onContinue={advance}
        onSkip={skip}
        onClose={onClose}
      />
    );
  }

  // AOS-816: project & wiki access requests use AccessRequestDrawer + /api/access-requests/:id/{approve,decline}.
  if (write.access) {
    const gone = elsewhere || attempt?.phase === "elsewhere";
    const open = (clicks: number) => clicks <= 1 && !arming && Date.now() >= armedAt.current && block === null && pending && busy === undefined && !lost && !uncertain && !gone;
    return (
      <AccessRequestDrawer
        write={write}
        attempt={attempt}
        busy={busy !== undefined}
        lost={lost}
        uncertain={uncertain}
        elsewhere={gone}
        block={block}
        at={at}
        total={n}
        onApprove={(scope, duration, clicks) => {
          if (open(clicks)) void run(() => store.decideAccess(write.id, "approve", { scope, duration }));
        }}
        onDecline={(note, clicks) => {
          if (open(clicks)) void run(() => store.decideAccess(write.id, "decline", { note }));
        }}
        onCheck={check}
        onContinue={advance}
        onSkip={skip}
        onClose={onClose}
      />
    );
  }

  const state = lost ? (
    <p className="issue-peek-note err m-0" role="alert">
      {t("Only the workspace owner can decide this request.")}
    </p>
  ) : providerUncertain ? (
    <p className="issue-peek-note warn m-0" role="status">
      {receipt?.decision && <>{t(receipt.decision)} · </>}
      {t("Tool execution unconfirmed")} · {t("The provider may have acted.")}
    </p>
  ) : elsewhere || attempt?.phase === "elsewhere" ? (
    <p className="issue-peek-note warn m-0" role="alert">
      {t("This was already decided elsewhere. The list has been refreshed.")}
    </p>
  ) : uncertain ? (
    <p className="issue-peek-note warn m-0" role="alert">
      {t("We could not confirm the result. It may already have gone through, so do not approve again; check first.")}
      {legacyExternal && <> {t("External decisions require a newer board API.")} {t("For a request staged before the upgrade, check its original outcome before starting a fresh request.")}</>}
    </p>
  ) : legacyExternal && !legacyReview ? (
    <p className="issue-peek-note warn m-0" role="status">
      {t("External decisions require a newer board API.")}
      {" "}{t("For a request staged before the upgrade, check its original outcome before starting a fresh request.")}
    </p>
  ) : block !== null && !legacyReview ? (
    <p className="issue-peek-note warn m-0" role="status">
      {t(READ_ONLY_COPY)}
    </p>
  ) : null;

  const via = write.source ? t("from an incoming delivery")
    : write.origin === null ? t(store.conversation === null ? "in Home" : "in this conversation")
    : t("via {via}").replace("{via}", write.origin.via.toLowerCase() === "cli" ? "CLI" : write.origin.via);
  const link = safeLink(write.recordLink);
  const homeMcp = home ? write.customMcp : null;
  const activity = homeMcp?.activity;
  if (write.customMcp?.activity?.priceReview !== undefined && !legacyReview) {
    return <PriceReviewDrawer key={id} write={write} store={store} decisions={decisions}
      blocked={block !== null || lost || legacyExternal} busy={busy !== undefined}
      uncertain={uncertain} arming={arming} onDecide={act} onCheck={check} onClose={onClose} />;
  }
  const where = [homeMcp?.connectionName ?? write.app, write.target?.label].filter((p): p is string => !!p).join(" · ");
  const domain = stagedDomain(write);
  const off = block !== null || busy !== undefined || lost || uncertain || legacyExternal || !pending;
  // A read pauses submissions, not editing the note or standing approval scope.
  const decisionOff = off || approvalRefresh !== "idle";
  const homeTool = home && (write.kind === "connected_effect" || write.kind === "custom_mcp_effect");
  const previewTitle = write.customMcp?.preview?.title ?? write.connected?.preview?.title;
  const spin = (verb: Verb) => busy?.phase === "busy" && busy.verb === verb && attempt?.phase === "busy";
  const approvalPanel = (
    <ApprovalsTab
      key={write.id}
      write={write}
      notice={notice}
      state={state}
      pending={pending}
      notStarted={busy === undefined && !lost && !uncertain && !legacyExternal}
      off={off}
      decisionOff={decisionOff}
      denyOpen={denyOpen}
      onToggleDenyOpen={toggleDenyOpen}
      denyReason={denyReason}
      onDenyReasonChange={setDenyReason}
      alwaysOpen={alwaysOpen}
      alwaysTtl={alwaysTtl}
      onAlwaysTtlChange={setAlwaysTtl}
      onConfirmAlways={confirmAlways}
      onCancelAlways={() => setAlwaysOpen(false)}
      homeTool={homeTool}
      legacyReview={legacyReview}
      t={t}
    />
  );

  const queuePill = n > 1 ? <span className="dx-domain-chip num">{t("{n} of {m}").replace("{n}", String(at + 1)).replace("{m}", String(n))}</span> : null;

  return (
    <DrawerShell
      kind="staged"
      modal
      trapFocus
      scrim="board"
      size="md"
      preventClose={busy !== undefined}
      label={label}
      title={<B>{activity ? mcpActivityTitle(activity, t) : homeTool ? visible(previewTitle ?? write.customMcp?.tool ?? write.connected?.slug ?? write.title) : titleOf(write, t)}</B>}
      subtitle={
        <>
          <B>{where}</B>
          {write.target?.id ? <span className="dx-id">{where ? " · " : ""}<B>{write.target.id}</B></span> : null}
          {link && (
            <>
              {" · "}
              <a className="lnk" href={link}>
                {t("Open record")} ↗
              </a>
            </>
          )}
          <div className="dx-asked">
            {t("Asked by")}{" "}
            <B>{askedBy(write, t) ?? t("the assistant")}</B>
            , <B>{via}</B> · {ageText(write.createdAt, t)}
          </div>
        </>
      }
      pills={homeMcp || legacyReview ? (
        <>
          {pending && !uncertain && !legacyExternal && !lost && <span className="s-status-pill" data-tone="warn">{t("Awaiting approval")}</span>}
          {legacyReview && <span className="s-status-pill" data-tone="warn">{t("Outcome unconfirmed")}</span>}
          {activity?.impact && <span className="dx-domain-chip">{t(activity.impact)}</span>}
          {!legacyReview && queuePill}
        </>
      ) : (
        <>
          <span className="dx-domain-chip" data-domain={domain}>{t(stagedDomainLabel(domain))}</span>
          {queuePill}
        </>
      )}
      tab={tab}
      onTab={(next) => setTab(next as DetailTabId)}
      tabs={homeMcp ? undefined : [
        {
          id: "approvals",
          label: t("Approvals"),
          panel: (
            <>
              {canShowGroupOverview && initialView === "overview" && (
                <div className="dx-view-seg dx-view-seg-inline" role="group" aria-label={t("Review mode")}>
                  <button
                    type="button"
                    className="dx-view-btn"
                    data-batch-view="overview"
                    aria-pressed="false"
                    disabled={busy !== undefined || undefined}
                    onClick={() => setBatchView("overview")}
                  >
                    {t("Group summary")}
                  </button>
                  <button
                    type="button"
                    className="dx-view-btn"
                    data-batch-view="single"
                    aria-pressed="true"
                    onClick={() => setBatchView("single")}
                  >
                    {t("Step 1-by-1")}
                  </button>
                </div>
              )}
              {write.kind === "reminder_propose" && reminder && (
                <section className="dx-sec rtn-drawer-form" aria-label={t("Review reminder")}>
                  <h4 className="rv-h">{t("Review reminder")}</h4>
                  <div className="rtn-field">
                    <label htmlFor="reminder-text">{t("Reminder text")}</label>
                    <textarea id="reminder-text" className="rtn-input" maxLength={2000} value={reminder.text} disabled={off} onChange={(e) => editReminder({ ...reminder, text: e.target.value })} />
                  </div>
                  {"when" in reminder ? (
                    <>
                      <p className="text-label">{ticketReminderCondition(reminder.when, t)}</p>
                      <p className="text-label">{t("Once")}</p>
                      {reminder.already_at_target && <p className="text-label">{t("Already at this status. The reminder waits for the next change into it.")}</p>}
                    </>
                  ) : (<>
                  <div className="rtn-field">
                    <label htmlFor="reminder-zone">{t("Timezone (IANA)")}</label>
                    <input id="reminder-zone" className="rtn-input" value={reminder.timezone} disabled={off} onChange={(e) => editReminder({ ...reminder, timezone: e.target.value })} />
                  </div>
                  {"at" in reminder ? (
                    <div className="rtn-field">
                      <label htmlFor="reminder-at">{t("Date and time with offset")}</label>
                      <input id="reminder-at" className="rtn-input" value={reminder.at} disabled={off} onChange={(e) => editReminder({ ...reminder, at: e.target.value })} aria-describedby="reminder-at-hint" />
                      <small id="reminder-at-hint">{t("Use ISO local time with an explicit offset, for example 2030-02-01T09:00+08:00.")}</small>
                    </div>
                  ) : (
                    <>
                      <div className="rtn-field">
                        <label htmlFor="reminder-day">{t("Every week on")}</label>
                        <select id="reminder-day" className="rtn-input" value={reminder.weekday} disabled={off} onChange={(e) => editReminder({ ...reminder, weekday: Number(e.target.value) })}>
                          {["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"].map((day, i) => <option key={day} value={i}>{t(day)}</option>)}
                        </select>
                      </div>
                      <div className="rtn-field">
                        <label htmlFor="reminder-time">{t("Time")}</label>
                        <input id="reminder-time" type="time" className="rtn-input" value={`${String(reminder.hour).padStart(2, "0")}:${String(reminder.minute).padStart(2, "0")}`} disabled={off} onChange={(e) => {
                          const match = /^(\d\d):(\d\d)$/.exec(e.target.value);
                          if (match) editReminder({ ...reminder, hour: Number(match[1]), minute: Number(match[2]) });
                        }} />
                      </div>
                    </>
                  )}
                  </>)}
                  <p className="text-label">
                    {t("Delivers to this private chat.")}
                  </p>
                  {pending && !("when" in reminder) && (
                    <p className="text-label" role="status">
                      {reminderDue === null
                        ? t("Enter a valid future schedule to preview the next occurrence.")
                        : <>{t("Next occurrence:")} {fmtInZone(reminderDue, reminder.timezone)} ({reminder.timezone})</>}
                    </p>
                  )}
                  {reminderError && <p className="text-label text-fail" role="alert">{t("when" in reminder ? "Enter reminder text." : "Enter reminder text and a valid IANA timezone. A one-time reminder must be in the future and its offset must match that timezone.")}</p>}
                  {!reminderError && attempt?.phase === "refused" && (
                    <p className="text-label text-fail" role="alert">{t(attempt.message)}</p>
                  )}
                </section>
              )}
              {approvalPanel}
            </>
          ),
        },
        {
          id: "overview",
          label: t("Overview"),
          panel: <OverviewTab write={write} domain={domain} via={via} t={t} />,
        },
        {
          id: "evidence",
          label: t("Evidence"),
          panel: <EvidenceTab key={write.id} write={write} t={t} onClose={onClose} />,
        },
        {
          id: "audit",
          label: t("Audit"),
          panel: <AuditTab key={write.id} write={write} t={t} />,
        },
      ]}
      foot={
        <>
          {showApprovalRefresh && (
            <p className={`issue-peek-note ${approvalRefresh === "failed" ? "warn" : ""} m-0`} role="status">
              {t(approvalRefresh === "refreshing" ? "Refreshing request…" : "Could not refresh this request. No decision was sent.")}
            </p>
          )}
          <div className="crm-drawer-actions">
            {legacyReview ? null : !providerUncertain && (elsewhere || attempt?.phase === "elsewhere") ? (
              <button type="button" className="btn btn-sm btn-primary" onClick={advance}>
                {t("Continue")}
              </button>
            ) : uncertain ? (
              <CheckActionStatus key={id} onCheck={check} />
            ) : legacyExternal ? null : (
              <>
                <button
                  ref={approveButton}
                  type="button"
                  className="btn btn-sm btn-primary"
                  aria-disabled={decisionOff || arming || !approvable(write) || (write.kind === "reminder_propose" && (!reminder || (!("when" in reminder) && reminderDue === null))) || undefined}
                  data-arming={arming || undefined}
                  aria-busy={spin("approve") || undefined}
                  title={block !== null ? t(READ_ONLY_COPY) : !approvable(write) ? t("This request cannot be reviewed, so it cannot be approved.") : undefined}
                  onClick={(e) => act("approve", write.id, e.detail)}
                >
                  {spin("approve") ? (
                    <>
                      <span className="btn-spin" aria-hidden="true" />
                      {t("Approving…")}
                    </>
                  ) : arming ? (
                    t("Arming…")
                  ) : (
                    t(
                      knowledgeConflictChange(write) !== null
                        ? "Keep New (Approve)"
                        : homeTool
                          ? activity?.approveLabel ?? "Allow once"
                          : "Approve",
                    )
                  )}
                </button>
                {showApprovalRefresh && approvalRefresh === "failed" && (
                  <CheckActionStatus purpose="request" onCheck={() => store.reloadDecisions()} returnFocusTo={approveButton} />
                )}
                {activity?.priceReview === undefined && write.canAlwaysGrant && write.grantSuggestion && (
                  <button
                    type="button"
                    className="btn btn-sm"
                    data-always-grant
                    aria-expanded={alwaysOpen}
                    aria-disabled={decisionOff || arming || !approvable(write) || undefined}
                    onClick={() => {
                      if (!decisionOff && !arming && approvable(write)) setAlwaysOpen((prev) => !prev);
                    }}
                  >
                    {t("Always…")}
                  </button>
                )}
                <button
                  type="button"
                  className="btn btn-sm"
                  aria-disabled={decisionOff || arming || undefined}
                  data-arming={arming || undefined}
                  aria-busy={spin("deny") || undefined}
                  title={block !== null ? t(READ_ONLY_COPY) : undefined}
                  onClick={(e) => act("deny", write.id, e.detail)}
                >
                  {spin("deny") ? (
                    <>
                      <span className="btn-spin" aria-hidden="true" />
                      {t("Denying…")}
                    </>
                  ) : (
                    t(
                      knowledgeConflictChange(write) !== null
                        ? "Keep Old (Deny)"
                        : homeTool
                          ? activity?.priceReview !== undefined ? "Reject" : "Don’t allow"
                          : "Deny",
                    )
                  )}
                </button>
              </>
            )}
            <button type="button" className="btn btn-sm btn-ghost" aria-disabled={busy !== undefined || undefined} onClick={legacyReview ? onClose : skip}>
              {t(legacyReview ? "Close" : homeMcp ? "Decide later" : "Not now")}
            </button>
          </div>
          {!legacyReview && (
            <span className="crm-drawer-note" aria-live="polite">
              {t("{n} of {m}").replace("{n}", String(at + 1)).replace("{m}", String(n))}
            </span>
          )}
        </>
      }
      onClose={onClose}
    >
      {homeMcp ? (
        <>
          {canShowGroupOverview && initialView === "overview" && (
            <div className="dx-view-seg dx-view-seg-inline" role="group" aria-label={t("Review mode")}>
              <button
                type="button"
                className="dx-view-btn"
                data-batch-view="overview"
                aria-pressed="false"
                disabled={busy !== undefined || undefined}
                onClick={() => setBatchView("overview")}
              >
                {t("Group summary")}
              </button>
              <button
                type="button"
                className="dx-view-btn"
                data-batch-view="single"
                aria-pressed="true"
                onClick={() => setBatchView("single")}
              >
                {t("Step 1-by-1")}
              </button>
            </div>
          )}
          {approvalPanel}
        </>
      ) : null}
    </DrawerShell>
  );
}
