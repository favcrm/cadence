import { memo, useMemo } from "react";
import { useTranslate } from "../../lib/locale";
import { resources } from "../../lib/resources";
import type { ThreadRef } from "../../lib/types";
import Conversation from "../app-shell/chat/Conversation";
import { BrowserCard } from "../canvas/BrowserPanel";
import PlanCard from "./PlanCard";
import { StreamBanner, ThreadTurn, time } from "./ThreadView";
import {
  discardPending,
  inFlightTurnKey,
  planAnchors,
  unnamedTurnAnswered,
  visibleWindow,
  type PendingAttachment,
  type ThreadEntry,
  type ThreadItem,
} from "./thread";
import { activityAnchor, AssistantActivity, AssistantNameRow } from "./homeHelpers";

export const discard = (message: string) => resources.masterThread.write((s) => discardPending(s, message));

export interface ThreadListProps {
  items: ThreadItem[];
  /** The Home conversation this list shows (CAD-2228): its live preview
   *  text paints on the turn that is generating. */
  conversation: string | null;
  limit: number;
  moreBefore: boolean;
  loadingEarlier: boolean;
  onEarlier: () => void;
  readOnly: boolean;
  hosted: boolean;
  onOpenIssue: (id: string) => void;
  onRetry: (
    message: string,
    text: string,
    refs?: ThreadRef[],
    attachments?: PendingAttachment[],
    conversation?: string,
  ) => void;
  onReusePrompt?: (text: string, refs?: ThreadRef[]) => void;
  onRerunPrompt?: (text: string, refs?: ThreadRef[]) => void;
  turnBusy?: boolean;
  liveAfter: number;
  /** The live turn: its own `message` id picks the row the activity
   *  belongs to; `since` drives the elapsed clock. Null otherwise. */
  /** `unnamed`: the host verified a turn is working but gave no id for it. */
  working: { message: string | null; since: number | null; unnamed?: boolean } | null;
  /** Messages still queued behind the running turn: a run's send skips them. */
  queued: string[];
  /** CAD-1782: the thread stream is down, so these rows are a snapshot. */
  stale: boolean;
}

/**
 * The rendered thread: a bounded window of the newest items (a long
 * thread renders at most `limit`), with "load earlier" above it. Memoized
 * — it re-renders when the thread or the window changes, not on
 * unrelated Home state. Items arriving after `liveAfter` (the seq held
 * at mount) carry the enter animation; history paged in above it does
 * not fly in.
 */
export const ThreadList = memo(function ThreadList({
  items,
  conversation,
  limit,
  moreBefore,
  loadingEarlier,
  onEarlier,
  readOnly,
  hosted,
  onOpenIssue,
  liveAfter,
  onRetry,
  onReusePrompt,
  onRerunPrompt,
  turnBusy = false,
  working,
  queued,
  stale,
}: ThreadListProps) {
  const t = useTranslate();
  const { shown, hidden } = useMemo(() => visibleWindow(items, limit), [items, limit]);
  const anchors = useMemo(() => planAnchors(items), [items]);
  // The name-row activity's row: this turn's own last item only — a
  // newer pending message or a plan card's anchor never steals it, and
  // it renders independently of PlanCard (separate slots).
  const anchorKey = working ? activityAnchor(shown, working.message) : null;
  // The item the anchored key names: its entry's own timestamp drives
  // the standalone name row (the turn's newest in-flight moment).
  const anchorItem = anchorKey === null ? null : shown.find((i) => i.key === anchorKey) ?? null;
  const anchorEntry: ThreadEntry | null =
    anchorItem === null
      ? null
      : anchorItem.type === "tools"
        ? anchorItem.entries[anchorItem.entries.length - 1] ?? null
        : anchorItem.type === "pending"
          ? null
          : anchorItem.entry;
  // A daemon that cannot name its running turn's message still owes an
  // honest Working signal, and so does a named turn whose first stored
  // entry has not landed yet: the bounded fallback rides the tail item —
  // including an answer tail that belongs to an EARLIER turn (a stale or
  // failed reply). That answer keeps its own header slot, and the
  // running turn gets a standalone row after it, so a turn is never
  // invisible in the transcript while the dock counts it working
  // (CAD-1533).
  const fallbackItem =
    working && anchorItem === null && shown.length > 0 ? shown[shown.length - 1] : null;
  const activityItem = anchorItem ?? fallbackItem;
  // Once this send already has reasoning or tool rows, those rows ARE the
  // turn. A second empty assistant (face, "now", dots) under them is the
  // splash: hosted agent entries often carry no message id, so the anchor
  // misses them and the fallback used to append another head.
  const flightKey = inFlightTurnKey(shown, working?.message ?? null, working?.unnamed === true);
  // A hire proposal paints as flat rows, never as a ThreadTurn, so the
  // suppression below would leave that still-working turn with no
  // indicator at all. Keep the fallback activity for a flat run.
  const flightFlat = (() => {
    if (flightKey === null) return false;
    const start = shown.findIndex((item) => item.key === flightKey);
    if (start < 0) return false;
    for (let i = start; i < shown.length; i++) {
      const item = shown[i];
      if (item.type === "operator" || item.type === "pending") break;
      if (item.type === "hire") return true;
    }
    return false;
  })();
  if (items.length === 0 && !moreBefore) return null;
  return (
    <>
      {stale && <StreamBanner onRetry={() => window.location.reload()} />}
      {(hidden > 0 || moreBefore) && (
        <div className="flex justify-center">
          <button className="lnk text-label disabled:opacity-50" disabled={loadingEarlier} onClick={onEarlier}>
            {loadingEarlier ? t("Loading…") : t("Load earlier messages")}
          </button>
        </div>
      )}
      <Conversation
        mode={{ kind: "home" }}
        highlightSkillCommand={hosted}
        homeToolApprovals={hosted}
        items={shown}
        conversation={conversation}
        readOnly={readOnly}
        liveAfter={liveAfter}
        running={working?.message ?? null} /* null while a send is only submitting */
        runningUnnamed={working?.unnamed === true}
        queued={queued}
        legacyTranscript={!items.some((item) => item.type === "answer")}
        onOpenIssue={onOpenIssue}
        onRetry={onRetry}
        onReusePrompt={onReusePrompt}
        onRerunPrompt={onRerunPrompt}
        turnBusy={turnBusy}
        onDiscard={discard}
        activity={(item) => {
          if (flightKey !== null && !flightFlat) return null;
          if (working?.unnamed === true && unnamedTurnAnswered(shown)) return null;
          if (!working || activityItem === null || item.key !== activityItem.key) return null;
          const live = <AssistantActivity since={working.since} />;
          // The anchored row shows this turn's own newest entry time. A
          // fallback row rides the tail item, which may belong to an
          // EARLIER turn (a stale or failed reply), so it is stamped with
          // the running turn's start — never with that foreign time
          // (CAD-1533 review, finding 1).
          const at =
            anchorItem !== null
              ? anchorEntry
                ? time(anchorEntry.created)
                : undefined
              : working.since !== null
                ? time(new Date(working.since * 1000).toISOString())
                : undefined;
          // The answer bubble carries the indicator on its own name row;
          // a standalone row covers in-flight steps/commentary that have
          // none of their own, and the running turn when the row it would
          // anchor to is another turn's reply (CAD-1533). A turn with no
          // stored entry yet has nothing to anchor to, so it shows the
          // inline typing bubble after the operator's own message instead.
          if (item.type === "answer" && anchorItem !== null) return { kind: "header", node: live };
          const below = item.type === "operator" || item.type === "pending" || item.type === "answer";
          const needsTypingTurn =
            anchorItem === null || item.type === "operator" || item.type === "pending";
          return {
            kind: "row",
            // One assistant turn: face, "now", and the typing bubble. HomeList
            // paints it as its own row under the message, and keeps that row's
            // key when the real steps arrive, so the head does not splash.
            node: needsTypingTurn ? <ThreadTurn items={[]} running previewConversation={conversation} /> : <AssistantNameRow at={at} live={live} />,
            position: below ? "after" : "before",
            ...(anchorItem === null ? { fallback: true as const } : {}),
          };
        }}
        after={(item) =>
          anchors.has(item.key) ? (
            <div className="ml-8">
              <PlanCard epic={anchors.get(item.key)!} readOnly={readOnly} onOpenIssue={onOpenIssue} />
            </div>
          ) : null
        }
      />
      <BrowserCard />
    </>
  );
});
