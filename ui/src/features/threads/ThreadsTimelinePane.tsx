import { useEffect, useId, useRef, useState } from "react";
import { ApiError, api } from "../../lib/api";
import { useTranslate } from "../../lib/locale";
import type { Agent } from "../../lib/types";
import Button from "../../ui/Button";
import { IconPanelRight } from "../../ui/icons";
import { isCloudEntry, pageCloudWithheld, type ThreadEntry } from "../home/thread";
import { ChannelsBackButton } from "./HumanThreads";
import {
  earlierBoundary,
  readTopic,
  readWorkConversation,
  type ConversationListFilter,
  type ConversationRow,
  type ReadPageOptions,
  type ThreadMessage,
  type TopicPost,
} from "./threadsClient";
import {
  DmContext,
  OperatorComposer,
  PAGE,
  ReplyBar,
  mergeBySeq,
  oldestOf,
  threadEntries,
  type Pulled,
  type ReplyIntent,
} from "./ThreadsComposers";
import { type OutputRead } from "./threadsContext";
import { GroupComposer } from "./ThreadsDrafts";
import { EntryRow, KIND_LABEL, MessageRow, PostRow, type IssueProjects } from "./ThreadsTimelineRows";
import { conversationTitle, operatorDmAlias } from "./threadsView";

export function ConversationIdleArt() {
  const id = useId();
  return (
    <svg className="threads-idle-art" width="320" height="170" viewBox="0 0 320 170" aria-hidden="true">
      <defs>
        <pattern id={`${id}-dots`} width="12" height="12" patternUnits="userSpaceOnUse">
          <circle cx="2" cy="2" r=".8" fill="var(--threads-art-edge)" />
        </pattern>
        <radialGradient id={`${id}-fade`}>
          <stop offset=".35" stopColor="white" />
          <stop offset="1" stopColor="white" stopOpacity="0" />
        </radialGradient>
        <mask id={`${id}-mask`}>
          <ellipse cx="160" cy="82" rx="157" ry="79" fill={`url(#${id}-fade)`} />
        </mask>
      </defs>
      <rect width="320" height="170" fill={`url(#${id}-dots)`} mask={`url(#${id}-mask)`} opacity=".63" />
      <g fill="var(--color-ink-950)" stroke="var(--threads-art-edge)" opacity=".65">
        <path fill="none" d="M26 105h35l24-23h22m108-10h26l23-21h29M45 131h36l19-17h17m96 20h41l23-21h22" />
        <circle cx="26" cy="105" r="3" />
        <circle cx="293" cy="51" r="3" />
        <circle cx="45" cy="131" r="2" />
        <circle cx="299" cy="113" r="2" />
      </g>
      <path fill="var(--color-ink-850)" stroke="var(--color-ink-700)" strokeWidth="1.2" d="M142 63h78a12 12 0 0 1 12 12v26a12 12 0 0 1-12 12h-7v14l-19-14h-52a12 12 0 0 1-12-12V75a12 12 0 0 1 12-12Z" />
      <path fill="none" stroke="var(--threads-art-edge)" strokeWidth="1.6" strokeLinecap="round" d="M204 84h13m-18 10h18" />
      <g className="threads-empty-arrival">
        <path fill="var(--threads-art-fill)" stroke="var(--threads-art-edge)" strokeWidth="1.2" d="M93 37h96a13 13 0 0 1 13 13v35a13 13 0 0 1-13 13h-59l-24 17V98H93a13 13 0 0 1-13-13V50a13 13 0 0 1 13-13Z" />
        <rect x="98" y="55" width="26" height="26" rx="7" fill="var(--color-ink-800)" stroke="var(--threads-art-edge)" />
        <path fill="none" stroke="var(--viz-1)" strokeWidth="1.65" strokeLinecap="round" d="m109 61-3 14m9-14-3 14m-8-10h14m-15 6h14m20-8h43m-43 10h28" />
        <circle cx="241" cy="72" r="2.6" fill="var(--viz-1)" />
        <circle cx="61" cy="105" r="2.6" fill="var(--viz-1)" />
      </g>
    </svg>
  );
}

export function ThreadsTimelinePane({
  row,
  scope,
  writeBlock,
  liveStamp,
  threadsTick,
  issueProjects,
  agents,
  onBack,
  onOpenContext,
  detailsOpen = false,
  onChanged,
  openDm,
  reply,
  onReplyStart,
  onReplyCancel,
  onReplySent,
  onOutputRead,
}: {
  row: ConversationRow;
  /** The list's filter context: the timeline reads the same scope. */
  scope: ConversationListFilter;
  writeBlock: string | null;
  issueProjects: IssueProjects;
  /** The live roster (null while it loads): the DM's recipient context
   *  strip reads it; a missing alias after load is honestly absent. */
  agents: Agent[] | null;
  /** The live `agents` payload: a new object on every stream frame. */
  liveStamp: unknown;
  /** The `threads` frame revision: a topic or message change on any thread. */
  threadsTick: number;
  openDm: (alias: string) => void;
  onBack?: () => void;
  onOpenContext: () => void;
  detailsOpen?: boolean;
  onChanged: () => void;
  /** The page's contextual reply when this view is its recipient DM. */
  reply: ReplyIntent | null;
  onReplyStart: (message: ThreadMessage) => void;
  onReplyCancel: () => void;
  onReplySent: (intent: ReplyIntent) => void;
  /** Artifact cards the context panel can show for this conversation. */
  onOutputRead?: (conversationId: string, read: OutputRead) => void;
}) {
  const isGroup = row.kind === "group";
  const dm = operatorDmAlias(row);
  const t = useTranslate();
  const [messages, setMessages] = useState<ThreadMessage[] | null>(null);
  const [entries, setEntries] = useState<ThreadEntry[] | null>(null);
  const [posts, setPosts] = useState<TopicPost[] | null>(null);
  const [before, setBefore] = useState<number | null>(null);
  const [more, setMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [withheld, setWithheld] = useState<string | null>(null);
  const cloudStatus = useRef<string | null>(null);
  const cloudRead = useRef(0);
  const cloudAppliedRead = useRef(0);
  // Retain the window start so clean refreshes can restore evicted rows.
  const cloudWindowStart = useRef<number | null>(null);
  const [tick, setTick] = useState(0);
  const scopeKey = `${scope.project ?? ""}|${scope.agent ?? ""}|${scope.include_system ? 1 : 0}`;

  /** One read of this conversation in its kind's shape, ascending by seq. */
  const pull = async (at: ReadPageOptions): Promise<Pulled> => {
    if (dm) {
      // Operator DM: the agent's home thread, read by its conversation id.
      const read = ++cloudRead.current;
      const p = await api.thread(dm, { ...at, limit: PAGE, conversation: row.id });
      return {
        entries: threadEntries(p.entries),
        withheld: pageCloudWithheld(p),
        read,
        cursor: p.cursor ?? at.after ?? 0,
        more_before: p.more_before === true,
        // The backward continuation the daemon SCANNED past its projection.
        scanned_before: p.scanned_before ?? null,
        // Raw row count: a malformed row dropped by threadEntries is still a row the daemon sent.
        more_after: p.more_after,
        full: p.entries.length >= PAGE,
      };
    }
    if (isGroup) {
      const p = await readTopic(row.id, { ...at, limit: PAGE });
      return { posts: p.posts, cursor: p.cursor, more_before: p.more_before, scanned_before: null, full: p.posts.length >= PAGE };
    }
    const p = await readWorkConversation(row.id, { ...at, limit: PAGE }, scope);
    // The daemon filters system rows after computing `cursor`, so the raw
    // page length is unknown here: a forward read continues while the cursor advances.
    return {
      messages: p.messages,
      cursor: p.cursor,
      more_before: p.more_before,
      scanned_before: null,
      full: p.cursor > (at.after ?? 0),
    };
  };
  const absorb = ({ entries: e, posts: po, messages: m, withheld, read }: Pulled) => {
    if (e) {
      // Older history may overlap a refresh, but its status cannot undo a
      // newer observation. A pending read alone does not erase a denial.
      if (read !== undefined && read >= cloudAppliedRead.current) {
        cloudAppliedRead.current = read;
        cloudStatus.current = withheld ?? null;
        setWithheld(cloudStatus.current);
      }
      setEntries((cur) => {
        const merged = mergeBySeq(cur, e);
        if (cloudStatus.current !== null && merged.length > 0) {
          cloudWindowStart.current = Math.min(cloudWindowStart.current ?? merged[0].seq, merged[0].seq);
        }
        return cloudStatus.current === null ? merged : merged.filter((entry) => !isCloudEntry(entry));
      });
    }
    if (po) setPosts((cur) => mergeBySeq(cur, po));
    if (m) setMessages((cur) => mergeBySeq(cur, m));
  };

  // Epoch: one conversation and list scope. A change resets the timeline and
  // drops every read of the old epoch. `live` numbers this view's own reads:
  // only the newest one publishes, so two overlapping tail reads never merge.
  // `loadEarlier` is gated by the epoch only, so a live tick does not drop it.
  const epoch = useRef({ id: "", n: 0 });
  const live = useRef(0);
  useEffect(() => () => { epoch.current.n++; live.current++; }, []);
  const identity = `${row.id}|${scopeKey}`;
  useEffect(() => {
    const reset = epoch.current.id !== identity;
    if (reset) {
      epoch.current = { id: identity, n: epoch.current.n + 1 };
      setEntries(null);
      setPosts(null);
      setMessages(null);
      setBefore(null);
      setMore(false);
      setWithheld(null);
      cloudStatus.current = null;
      cloudAppliedRead.current = ++cloudRead.current;
      cloudWindowStart.current = null;
      setError(null);
    }
    const n = epoch.current.n;
    const g = ++live.current;
    const current = () => g === live.current && epoch.current.n === n;
    const loaded = reset ? null : dm ? entries : isGroup ? posts : messages;
    // Pages are ascending, so the window's first row is its oldest seq.
    const first = loaded && loaded.length > 0 ? loaded[0].seq : null;
    const oldest = !reset && cloudWindowStart.current !== null
      ? Math.min(first ?? cloudWindowStart.current, cloudWindowStart.current)
      : first;
    const fail = (e: unknown) => {
      if (current()) setError(e instanceof ApiError ? e.message : String(e));
    };
    const step = async (after: number): Promise<void> => {
      const p = await pull({ after });
      if (!current()) return;
      absorb(p);
      setError(null);
      // Continue while the daemon says it scanned more, not while rows came
      // back: a fully filtered page keeps nothing and is not the end.
      const more = p.more_after ?? p.full;
      if (more && p.cursor > after) await step(p.cursor);
    };
    if (!reset && oldest === null && before !== null) {
      // An empty window that already knows where it continues: every row it
      // holds was filtered out. Refreshing must not reopen the tail, because
      // that would throw away the backward progress the boundary carries —
      // continue forward from just below it instead.
      step(before - 1).catch(fail);
      return;
    }
    if (oldest === null) {
      pull({ tail: true })
        .then((p) => {
          if (!current()) return;
          absorb(p);
          // The newest page opens the backward window: the boundary it
          // SCANNED, so a fully filtered tail still lets "Load earlier"
          // reach the history below it.
          const backward = earlierBoundary(p, oldestOf(p));
          setBefore(backward.before);
          setMore(backward.more);
          setError(null);
        })
        .catch(fail);
      return;
    }
    // Refresh the loaded window: forward from just below its oldest row (the
    // `after` cursor is exclusive), to the current end. Rows already held are
    // replaced by seq, so a queued row's later state is seen. `before` and
    // `more_before` are left alone: they belong to earlier history.
    step(oldest - 1).catch(fail);
  }, [identity, liveStamp, threadsTick, tick]);

  useEffect(() => {
    if (!onOutputRead) return;
    if (!dm) {
      onOutputRead(row.id, { kind: "absent" });
      return;
    }
    if (error) {
      onOutputRead(row.id, { kind: "error", error });
      return;
    }
    if (withheld) {
      onOutputRead(row.id, { kind: "withheld" });
      return;
    }
    if (entries === null) {
      onOutputRead(row.id, { kind: "loading" });
      return;
    }
    onOutputRead(row.id, { kind: "ready", entries });
  }, [dm, entries, error, onOutputRead, row.id, withheld]);

  // (5) Earlier history: page backwards from the boundary the previous page
  // SCANNED — never from its oldest KEPT row, because a fully filtered page
  // keeps nothing and that cursor would re-fetch the same page forever. The
  // daemon's `more_before` is the exhaustion answer; the boundary must also
  // actually move, or the control would be offered with nothing to read. A
  // result from an old epoch is discarded.
  const loadEarlier = async () => {
    if (before === null) return;
    const n = epoch.current.n;
    try {
      const p = await pull({ before });
      if (epoch.current.n !== n) return;
      absorb(p);
      const backward = earlierBoundary(p, oldestOf(p));
      const next = Math.min(before, backward.before ?? before);
      setBefore(next);
      setMore(backward.more && next < before);
    } catch (e) {
      if (epoch.current.n === n) setError(e instanceof ApiError ? e.message : String(e));
    }
  };

  const reload = () => {
    setTick((t) => t + 1);
    onChanged();
  };

  return (
    <div className="threads-timeline">
      <header className="threads-head">
        <ChannelsBackButton onBack={onBack} />
        <div className="threads-kicker">{t(KIND_LABEL[row.kind])}</div>
        <h2>{conversationTitle(row, t)}</h2>
        <div className="threads-head-actions">
          <Button
            variant="ghost"
            size="sm"
            icon={<IconPanelRight size={14} />}
            onClick={onOpenContext}
            aria-expanded={detailsOpen}
            className="threads-context-toggle"
          >
            {t("Context")}
          </Button>
        </div>
      </header>
      {dm && <DmContext alias={dm} agents={agents} issueProjects={issueProjects} />}
      <div className="threads-messages" aria-live="polite">
        {withheld !== null && (
          <p className="threads-note" role="status">{t("Cloud content unavailable")}</p>
        )}
        {error ? (
          <p className="threads-note" role="status">{t("This conversation could not load:")} {error}</p>
        ) : (dm ? entries : isGroup ? posts : messages) === null ? (
          <p className="threads-note">{t("Loading…")}</p>
        ) : (
          <>
            {more && (
              <Button variant="ghost" size="sm" onClick={() => void loadEarlier()}>{t("Load earlier")}</Button>
            )}
            {dm
              ? (entries ?? []).map((e) => <EntryRow key={e.seq} entry={e} issueProjects={issueProjects} />)
              : isGroup
                ? (posts ?? []).map((p) => <PostRow key={p.id} post={p} />)
                : (messages ?? []).map((m) => (
                    <MessageRow
                      key={m.id}
                      message={m}
                      issueProjects={issueProjects}
                      writeBlock={writeBlock}
                      onReply={row.kind === "pair" ? () => onReplyStart(m) : undefined}
                    />
                  ))}
            {isGroup
              ? (posts ?? []).length === 0 && <p className="threads-note">{t("No posts yet.")}</p>
              : withheld === null && (dm ? entries ?? [] : messages ?? []).length === 0 && <p className="threads-note">{t("No messages yet.")}</p>}
          </>
        )}
      </div>
      {row.kind === "operator" && dm && (
        <OperatorComposer
          alias={dm}
          agent={agents?.find((a) => a.alias === dm)}
          writeBlock={writeBlock}
          onSent={reload}
          reply={reply}
          onReplyCancel={onReplyCancel}
          onReplySent={onReplySent}
        />
      )}
      {row.kind === "pair" && <ReplyBar row={row} openDm={openDm} writeBlock={writeBlock} />}
      {isGroup && (
        <GroupComposer
          row={row}
          writeBlock={writeBlock}
          onSent={reload}
        />
      )}
    </div>
  );
}
