import {
  Fragment,
  cloneElement,
  isValidElement,
  useContext,
  useMemo,
  useRef,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import { useLocale } from "../../../lib/locale";
import { StagedSourceContext } from "../../../ui/StagedChip";
import { DayDivider, dayKey, itemCreated } from "../../home/DayDivider";
import { ThreadTurn, ThreadItemView, ToolDecisionDivider } from "../../home/ThreadView";
import { HomeToolFocusScope, HomeToolReceipt } from "../../home/TurnRichCards";
import {
  activeSendId,
  clockRuns,
  inFlightTurnKey,
  itemMessage,
  rowPaintKey,
  sendBefore,
  threadRuns,
  toolApprovalDecisionId,
  turnStartMs,
  type ThreadItem,
} from "../../home/thread";
import CorrectionReport from "../../wiki/CorrectionReport";
import {
  computeHomeToolState,
  emptyToolDecisions,
  noToolDecisions,
  noToolDecisionSubscription,
  visibleQuestion,
} from "./ConversationRowHelpers";
import type { HomeListProps } from "./conversationTypes";

/**
 * Home's rows. The flat items stay flat — the canvas feed, the working
 * state, plan anchors and the window all read them — and `threadRuns` only
 * says which contiguous ones paint as one assistant turn. A turn draws one
 * head, one folded trace, one answer surface and its artifact cards; every
 * other item keeps the row renderer unchanged.
 */
export function HomeList({
  items,
  highlightSkillCommand,
  homeToolApprovals = false,
  conversation = null,
  readOnly,
  liveAfter,
  running = null,
  runningUnnamed = false,
  queued = [],
  legacyTranscript,
  onOpenIssue,
  onRetry,
  onDiscard,
  onReusePrompt,
  onRerunPrompt,
  turnBusy = false,
  after,
  activity,
}: HomeListProps) {
  const { t } = useLocale();
  const transcript = useRef<HTMLOListElement>(null);
  const decisionSource = useContext(StagedSourceContext);
  const toolSource = homeToolApprovals ? decisionSource : null;
  const toolState = useSyncExternalStore(
    toolSource?.subscribe ?? noToolDecisionSubscription,
    toolSource?.currentDecisions ?? noToolDecisions,
    noToolDecisions,
  );
  const toolRows = toolState?.rows ?? emptyToolDecisions;
  const waiting = toolState?.pending ?? emptyToolDecisions;
  const runs = useMemo(() => threadRuns(items), [items]);
  const { toolNotes, toolsByRun, pendingIds, externalIds, decidedById } = useMemo(
    () => computeHomeToolState(items, runs, toolRows, waiting),
    [items, runs, toolRows, waiting],
  );
  const clocks = useMemo(() => clockRuns(runs), [runs]);
  // Only a transcript with no answer kind anywhere predates the mapper. A
  // current transcript may legitimately have answer-less runs (tool turns,
  // errors); those notes must stay in the trace, never become older answers.
  const allowLegacy = legacyTranscript;
  const flightKey = inFlightTurnKey(items, running, runningUnnamed);
  const queuedSet = useMemo(() => new Set(queued), [queued]);
  // The tail send: the newest user row that is not still queued. With the
  // daemon's id naming no user, this is the placeholder's only evidence.
  const tailSend = (() => {
    for (let i = items.length - 1; i >= 0; i--) {
      const item = items[i];
      if (item.type !== "operator" && item.type !== "pending") continue;
      if (item.type === "pending" && item.pending.state === "failed") continue;
      const id = itemMessage(item);
      if (id !== null && !queuedSet.has(id)) return id;
    }
    return null;
  })();
  // A run keeps the send it was first seen with. Queue membership changes
  // when a queued message starts or is cancelled; re-deriving the send then
  // would rename the stored run and steal the new send's placeholder.
  const stickySends = useRef(new Map<string, string>());
  // One key for the send, from the empty typing row through the finished
  // answer, so the assistant head does not unmount and splash when the
  // first step lands. Computed before the rows, so a turn that already
  // owns the message does not also grow a second typing row.
  const turnKey = new Map<string, string>();
  const claimedTurns = new Set<string>();
  // The run the daemon is working: the opener's run, else the newest run
  // without an answer. Its send is the evidence for the placeholder and for
  // every segment that continues it.
  const workingSend = activeSendId(items, running);
  const workingRunKey = (() => {
    if (flightKey !== null) {
      for (const run of runs) {
        if (run.turn && run.items.some((item) => item.key === flightKey)) return run.key;
      }
    }
    if (running === null) return null;
    // Without an opener, only a run whose send the working id names can be
    // the working one; a newer send with no rows yet is the placeholder's.
    if (workingSend === null) return null;
    for (let i = runs.length - 1; i >= 0; i--) {
      const run = runs[i];
      if (!run.turn) continue;
      if (run.items.some((item) => item.type === "answer")) continue;
      // A run explicitly tagged to another send is not the working one,
      // whatever user row physically precedes it.
      if (run.items.some((item) => { const t = itemMessage(item); return t !== null && t !== workingSend; })) continue;
      if (sendBefore(items, run.items, queuedSet) === workingSend) return run.key;
    }
    return null;
  })();
  const workingIndex = workingRunKey === null ? -1 : runs.findIndex((run) => run.key === workingRunKey);
  // A split turn's later segments continue the send the opening run proved;
  // a run before the working one must not take that send from it.
  let carry: string | null = null;
  runs.forEach((run, index) => {
    if (!run.turn) {
      if (run.item.type === "operator" || run.item.type === "pending") carry = null;
      return;
    }
    const isWorking = index === workingIndex;
    const remembered = stickySends.current.get(run.key);
    const certain = run.message ?? (isWorking ? workingSend : null) ?? carry;
    const send: string | null = run.message
      ?? remembered
      ?? (isWorking ? workingSend ?? carry : null)
      ?? carry
      ?? sendBefore(items, run.items, queuedSet, index < workingIndex ? workingSend : null);
    // Remember the send the transcript, the working move, or a continued
    // segment names. A value guessed from the queue could be wrong.
    // Retain a positional correction for a run before the working one: it
    // must not be reattributed to the working send once that turn clears.
    if (remembered === undefined && send !== null && (certain !== null || isWorking || index < workingIndex)) {
      stickySends.current.set(run.key, send);
    }
    if (send && !claimedTurns.has(send)) {
      claimedTurns.add(send);
      turnKey.set(run.key, `turn:${send}`);
    }
    carry = run.items.some((item) => item.type === "answer") ? null : send ?? carry;
  });
  const typingTail: { current: { key: string; node: ReactNode } | null } = { current: null };
  const row = (item: ThreadItem) => {
    // Live items (or the operator's pending ones) enter with the rise
    // animation; anything at or below the mount seq is history.
    const live = item.type === "pending" || Number(item.key.slice(1)) > liveAfter;
    const act = activity?.(item) ?? null;
    // A fallback row belongs to no carrier: hoist it into the stable list
    // whatever row it rides, including a system row, so the first step can
    // replace it in place instead of remounting the head.
    const hoist =
      act?.kind === "row" &&
      (act.fallback === true ||
        (act.position === "after" && (item.type === "operator" || item.type === "pending")));
    if (hoist) {
      const msg = itemMessage(item);
      // Only a live user row can name the send; a system carrier's message
      // id belongs to some other identity (a briefing, a notice).
      const live = (item.type === "operator" || item.type === "pending")
        && !(item.type === "pending" && item.pending.state === "failed")
        && msg !== null
        && !queuedSet.has(msg)
        ? msg
        : null;
      const send = activeSendId(items, running) ?? live ?? tailSend;
      if (!send || !claimedTurns.has(send)) {
        typingTail.current = { key: send ? `turn:${send}` : "typing-tail", node: act.node };
      }
    }
    const toolNote = toolNotes.get(item.key);
    const marker = item.type === "operator" && toolApprovalDecisionId(item.entry) !== null;
    const decisionId = marker ? toolApprovalDecisionId(item.entry) : null;
    const hideMarker = decisionId !== null && (pendingIds.has(decisionId) || externalIds.has(decisionId));
    if (marker && !toolNote && hideMarker && (act?.kind !== "row" || hoist)) return null;
    return (
      <li key={rowPaintKey(item)} data-item-key={item.key} className={`min-w-0 space-y-2${live ? " msg-in" : ""}`}>
        {act?.kind === "row" && act.position === "before" && !hoist ? act.node : null}
        {toolNote ? <HomeToolReceipt write={toolNote} /> :
          marker ? (!hideMarker && (
            <ToolDecisionDivider
              entry={item.entry}
              write={decisionId !== null ? decidedById.get(decisionId) : undefined}
              onInspect={toolSource ? (id, opener) => toolSource.requestReview(id, opener) : undefined}
            />
          )) :
          <ThreadItemView item={item} readOnly={readOnly} highlightSkillCommand={highlightSkillCommand} onOpenIssue={onOpenIssue} onRetry={onRetry} onDiscard={onDiscard} onReusePrompt={onReusePrompt} onRerunPrompt={onRerunPrompt} turnBusy={turnBusy} activity={act?.kind === "header" ? act.node : undefined} />}
        {item.type === "answer" && <CorrectionReport question={visibleQuestion(items, items.indexOf(item))} answer={item.entry.text} />}
        {act?.kind === "row" && act.position === "after" && !hoist ? act.node : null}
        {after?.(item)}
      </li>
    );
  };
  return (
    <HomeToolFocusScope.Provider value={homeToolApprovals ? transcript : null}>
    <ol ref={transcript} className="space-y-6 min-w-0" role="log" aria-live="polite" aria-relevant="additions" aria-label={t("messages")} data-rendered={items.length}>
      {(() => {
        const rows: ReactNode[] = [];
        let prevDay: string | null = null;
        for (const run of runs) {
        const first = run.turn ? run.items[0] : run.item;
        const created = itemCreated(first);
        const day = created === null ? null : dayKey(created);
        const dayMs = day !== null && day !== prevDay && created !== null ? created : null;
        if (day !== null) prevDay = day;
        // The day rule is its own keyed sibling, not the row fragment's
        // first child: a null-then-present first child remounts the row,
        // and the assistant head splashes when the first step lands.
        // The key includes the row, because a transcript can return to a
        // calendar day it already showed.
        const pushRow = (node: ReactNode, key: string) => {
          if (dayMs !== null) rows.push(<DayDivider key={`${key}-day`} ms={dayMs} />);
          // The row carries the key, not a keyed Fragment around it: a day
          // divider appearing as its sibling must not remount the row.
          rows.push(isValidElement(node) ? cloneElement(node, { key }) : <Fragment key={key}>{node}</Fragment>);
        };
        if (!run.turn) {
          const node = row(run.item);
          if (node !== null) pushRow(node, rowPaintKey(run.item));
          continue;
        }
        const acts = run.items.map((item) => activity?.(item) ?? null);
        // A hire proposal is its own card; keep the existing flat row
        // instead of folding it into a trace.
        if (run.items.some((item) => item.type === "hire")) {
          pushRow(<>{run.items.map(row)}</>, run.key);
          continue;
        }
        const hasFallback = acts.some((act) => act?.kind === "row" && act.fallback === true);
        // The turn's own live rows fold into the head and the typing dots;
        // an unnamed-turn fallback rides after a completed turn without
        // unfolding that earlier turn's answer. `flightKey` covers a run
        // whose agent rows never received the send's message id.
        const ownsFlight = flightKey !== null && run.items.some((item) => item.key === flightKey);
        // The run's adopted send is the same evidence the placeholder used:
        // a working id that names this run's send makes it the live turn,
        // even when an earlier answered run sits between the two.
        const adoptedRunning =
          run.key === workingRunKey || (running !== null && turnKey.get(run.key) === `turn:${running}`);
        const busy =
          ownsFlight ||
          adoptedRunning ||
          (!hasFallback && acts.some((act) => act !== null)) ||
          (running !== null && run.items.some((item) => itemMessage(item) === running));
        const live = Number(run.key.slice(1)) > liveAfter;
        const answer = run.items.find((item) => item.type === "answer");
        const tools = toolsByRun.get(run.key);
        if (hasFallback) {
          const fallback = acts.find((act) => act?.kind === "row" && act.fallback === true);
          if (fallback?.kind === "row") typingTail.current = { key: "typing-tail", node: fallback.node };
        }
        pushRow(
          <li className={`min-w-0 space-y-4${live && !turnKey.has(run.key) ? " msg-in" : ""}`}>
            <ThreadTurn
              items={run.items}
              startedAt={turnStartMs(items, run.items)}
              clock={clocks.has(run.key)}
              running={busy}
              readOnly={readOnly}
              allowLegacy={allowLegacy}
              onOpenIssue={onOpenIssue}
              previewConversation={conversation}
              homeTools={toolSource === null ? undefined : { source: toolSource, all: tools?.all ?? emptyToolDecisions, visible: tools?.visible ?? emptyToolDecisions, continuing: tools?.continuing ?? false }}
              after={
                <>
                  {answer && (
                    <CorrectionReport question={visibleQuestion(items, items.indexOf(answer))} answer={answer.entry.text} />
                  )}
                  {run.items.map((item) => (
                    <Fragment key={`after-${item.key}`}>{after?.(item)}</Fragment>
                  ))}
                </>
              }
            />
          </li>,
          turnKey.get(run.key) ?? run.key,
        );
        }
        // Same list as the runs, so a `turn:<send>` placeholder and the
        // run that adopts that send are one keyed row. A sibling after
        // the array remounts the head when the first step lands.
        if (typingTail.current) {
          rows.push(
            <li key={typingTail.current.key} className="min-w-0 space-y-4">{typingTail.current.node}</li>,
          );
        }
        return rows;
      })()}
    </ol>
    </HomeToolFocusScope.Provider>
  );
}
