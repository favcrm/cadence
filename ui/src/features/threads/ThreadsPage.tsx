import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { onPrivateSessionReset } from "../../lib/privateSession";
import { resources } from "../../lib/resources";
import { useResource } from "../../lib/useResource";
import { navigate, useHref } from "../../lib/useLocation";
import { useWriteBlock } from "../auth/WriteGate";
import { useTranslate } from "../../lib/locale";
import Button from "../../ui/Button";
import DrawerShell from "../app-shell/shared/DrawerShell";
import NewHumanConversation from "./NewHumanConversation";
import Link from "../../ui/Link";
import PageState from "../../ui/PageState";
import { OpenWorkItem } from "./IssueRefLink";
import { type RosterRead } from "./WorkContext";
import { canvasFollow, sameOutputRead, type OutputRead } from "./threadsContext";
import { canvasSnapshot, feedCanvas, resetCanvas } from "../canvas/canvasStore";
import { IconRefresh, IconSearch, IconThreads } from "../../ui/icons";
import {
  listWorkConversations,
  type ConversationRow,
  type ThreadMessage,
  predatesThreads,
  subscribeThreadsChanged,
  threadsRevisionNow,
} from "./threadsClient";
import {
  conversationTitle,
  kindFilterMatches,
  operatorDmAlias,
  operatorDmParticipant,
  participantLabel,
  readThreadsUrl,
  replyTarget,
  threadsUrlSearch,
  type ThreadsUrlState,
} from "./threadsView";
import { ContextPanel, NewGroup, SheetDialog } from "./ThreadsDialogs";
import { KIND_LABEL, rowDescriptor } from "./ThreadsTimelineRows";
import { ObserveIssue } from "../../ui/IssueReference";
import { useThreadIssueProjects } from "./useThreadIssueProjects";
export { EntryRow, MessageRow } from "./ThreadsTimelineRows";
import {
  clearScopedDraft,
  replyScope,
  type ReplyIntent,
} from "./ThreadsComposers";
import { DraftDm, NewThread } from "./ThreadsDrafts";
import { ConversationIdleArt, ThreadsTimelinePane } from "./ThreadsTimelinePane";
import {
  ChannelTimelineSkeleton,
  ConversationListSkeleton,
  DetailsPanelSkeleton,
  HumanContextPanel,
  HumanRoomRows,
  HumanRoomTimeline,
  useHumanAgents,
  useHumanMe,
  useHumanPeople,
  useHumanRooms,
  type HumanRoomState,
} from "./HumanThreads";
import "./threads.css";

/**
 * Threads (CAD-818): one board page for agent, operator and group
 * conversations: floating borderless channel list + spacious conversation
 * pane + shared full-height DrawerShell for details/participants.
 *
 * Authority is the daemon's. The page only issues operator requests and
 * shows what the daemon answers. Agent pairs are read-only; a per-message
 * "Reply as you" (CAD-1591) opens the operator's own DM pinned to that
 * message's recorded sender, and the plain Message buttons open a generic
 * DM with no context. A group post notifies; Ask agent sends one request
 * to one selected member.
 */

export default function ThreadsPage({
  operator,
  onOpenWorkItem,
  drawerId,
  onDrawerTarget,
  workConversationsEnabled = true,
  humanThreadsEnabled = true,
}: {
  operator: boolean;
  onOpenWorkItem?: (id: string) => void;
  drawerId?: string | null;
  onDrawerTarget?: (target: { id: string; project: string } | null) => void;
  workConversationsEnabled?: boolean;
  humanThreadsEnabled?: boolean;
}) {
  const href = useHref();
  const search = href.includes("?") ? href.slice(href.indexOf("?")) : "";
  const url = useMemo(() => readThreadsUrl(search), [search]);
  const draftAlias = useMemo(() => readDmParam(search), [search]);
  const humanId = useMemo(() => readHumanParam(search), [search]);
  const writeBlock = useWriteBlock(!operator);
  const t = useTranslate();
  const agentsState = useResource(resources.agents);
  const { observe, issueProjects } = useThreadIssueProjects(resources.issues, drawerId, onDrawerTarget);

  const [list, setList] = useState<{ rows: ConversationRow[] | null; scope: string | null; error: string | null; legacy: boolean }>({
    rows: null,
    scope: null,
    error: null,
    legacy: false,
  });
  const [query, setQuery] = useState("");
  const [searchOpen, setSearchOpen] = useState(false);
  const searchInputRef = useRef<HTMLInputElement>(null);
  const [detailsOpen, setDetailsOpen] = useState(false);
  const toggleContext = useCallback(() => setDetailsOpen((v) => !v), []);
  const [createOpen, setCreateOpen] = useState(false);
  const [createMode, setCreateMode] = useState<"direct" | "group" | "project" | "agent">("direct");
  const [createBusy, setCreateBusy] = useState(false);
  const threadsTick = useSyncExternalStore(subscribeThreadsChanged, threadsRevisionNow);
  // Human discovery is the server's `me`, independent of the operator flag:
  // a verified member sees human rooms; agent conversations stay operator-only.
  const human = useHumanMe(humanThreadsEnabled);
  const humanRooms = useHumanRooms(human.me !== null);
  const people = useHumanPeople(human.me !== null && humanId !== null);
  const agents = useHumanAgents(human.me !== null);
  const [humanState, setHumanState] = useState<HumanRoomState | null>(null);
  const [humanRefresh, setHumanRefresh] = useState(0);
  // CAD-1591: the one contextual reply in progress, bound to the recorded
  // sender uid and original message id. Only rendered while its DM is the
  // view, so a stale intent can never attach to another conversation.
  const [replyIntent, setReplyIntent] = useState<ReplyIntent | null>(null);
  // Late callbacks (a delayed draft-send landing on the canonical row)
  // read the current intent through the ref, never a captured render.
  const replyIntentRef = useRef<ReplyIntent | null>(null);
  useEffect(() => {
    replyIntentRef.current = replyIntent;
  }, [replyIntent]);
  // A private-session reset drops composer state page-wide; the reply
  // context clears with it rather than pointing at a vanished draft.
  useEffect(() => onPrivateSessionReset(() => setReplyIntent(null)), []);
  const onHumanState = useCallback((s: HumanRoomState) => setHumanState(s), []);
  const existingDmPeers = useMemo(() => {
    const set = new Set<string>();
    for (const room of humanRooms.rooms ?? []) {
      if (room.kind !== "dm") continue;
      const title = room.title.trim().toLowerCase();
      if (title) set.add(title);
    }
    return set;
  }, [humanRooms.rooms]);
  const humanRoom = humanId ? humanRooms.rooms?.find((r) => r.id === humanId) ?? null : null;
  const humanContext = humanId ? (
    human.me && humanRoom && humanState !== null && humanState.id === humanId ? (
      <HumanContextPanel
        room={humanRoom}
        me={human.me}
        members={humanState.members}
        denied={humanState.denied}
        canManage={humanState.canManage}
        agentChainCount={humanState.agentChainCount}
        agentChainLimit={humanState.agentChainLimit}
        activeAgents={humanState.activeAgents}
        people={people.people}
        peopleError={people.error}
        agents={agents.agents}
        boardAgents={agentsState.data?.agents ?? null}
        hideRoomHeader
        onMentionInserted={() => setDetailsOpen(false)}
        onChanged={() => {
          setHumanRefresh((n) => n + 1);
          void humanRooms.reload();
        }}
        onOpened={(id) => {
          setDetailsOpen(false);
          void humanRooms.reload();
          navigate(humanHref(id), { replace: true });
        }}
      />
    ) : human.loading || (human.me !== null && humanRooms.error === null && !humanState?.denied) ? (
      <DetailsPanelSkeleton hideRoomHeader />
    ) : null
  ) : null;

  // Only the newest list request for the current scope may publish. A slow
  // earlier request, or one started under a scope the page has since left,
  // is dropped and resolves to null.
  const listRequest = useRef(0);
  const listLegacyRef = useRef(false);
  const listScope = `${operator}|${workConversationsEnabled}|${url.project ?? ""}|${url.agent ?? ""}|${url.includeSystem}`;
  const listScopeNow = useRef(listScope);
  const loadList = useCallback(async (foreground = false): Promise<ConversationRow[] | null> => {
    if (!operator || !workConversationsEnabled || listLegacyRef.current) {
      setList({ rows: [], scope: listScope, error: null, legacy: listLegacyRef.current });
      return [];
    }
    // Keep visible rows, but don't offer first-run from a result being refreshed.
    if (foreground) setList((s) => s.scope === null ? s : { ...s, scope: null });
    const n = ++listRequest.current;
    // Publish only the newest request; a rows result is still returned to a
    // caller in the same scope (the send that opened a draft needs it).
    const sameScope = () => listScope === listScopeNow.current;
    const latest = () => n === listRequest.current && sameScope();
    try {
      const out = await listWorkConversations({
        project: url.project ?? undefined,
        agent: url.agent ?? undefined,
        include_system: url.includeSystem,
      });
      if (latest()) setList({ rows: out.conversations, scope: listScope, error: null, legacy: false });
      return sameScope() ? out.conversations : null;
    } catch (e) {
      if (predatesThreads(e)) listLegacyRef.current = true;
      if (latest()) {
        if (predatesThreads(e)) setList({ rows: [], scope: listScope, error: null, legacy: true });
        else setList((s) => ({ ...s, error: e instanceof Error ? e.message : String(e) }));
      }
      return sameScope() ? [] : null;
    }
  }, [operator, workConversationsEnabled, url.project, url.agent, url.includeSystem, listScope]);

  // (1) Live: the existing SSE feed invalidates `agents` on every agent,
  // job and message change, and the `threads` frame names every topic and
  // message change (App.tsx). Reload the list on either.
  const agentsTick = agentsState.data;
  useEffect(() => {
    listScopeNow.current = listScope;
    void loadList();
  }, [loadList, agentsTick, threadsTick, listScope]);

  const rows = list.rows ?? [];
  const visible = rows
    .filter((r) => kindFilterMatches(url.kind, r.kind))
    .filter((r) => (query.trim() === "" ? true : conversationTitle(r).toLowerCase().includes(query.trim().toLowerCase())));

  const open = rows.find((r) => r.id === url.conversation) ?? null;
  const openConversation = open?.id ?? null;
  useEffect(() => {
    setDetailsOpen(false);
  }, [humanId, openConversation]);
  const [outputRead, setOutputRead] = useState<{ forId: string | null; read: OutputRead }>({
    forId: null,
    read: { kind: "loading" },
  });
  if (outputRead.forId !== openConversation) {
    setOutputRead({ forId: openConversation, read: { kind: "loading" } });
  }
  const onOutputRead = useCallback((forId: string, read: OutputRead) => {
    setOutputRead((cur) => {
      if (cur.forId !== forId) return cur;
      if (sameOutputRead(cur.read, read)) return cur;
      return { forId, read };
    });
  }, []);
  // The agents on the board: the live roster the filter and chooser name. A
  // removed agent is absent from it.
  const agentNames = (agentsState.data?.agents ?? []).map((a) => a.alias).sort();
  // A draft needs a live agent, and is dropped when a real operator row for
  // that alias already exists, so the canonical row is the one opened.
  const draftLive = draftAlias !== null && agentNames.includes(draftAlias);
  const existingDm = draftAlias !== null ? rows.find((r) => r.kind === "operator" && operatorDmAlias(r) === draftAlias) ?? null : null;
  const draft = draftLive && !existingDm && !open ? draftAlias : null;
  // The user's selection from the URL: the draft alias while no conversation
  // is open, else null. A late send callback reads it, so it does not follow
  // list changes such as a newly created row.
  const currentSelection = useRef<string | null>(null);
  useEffect(() => {
    currentSelection.current = url.conversation ? null : draftAlias;
  }, [draftAlias, url.conversation]);

  const setUrl = (next: Partial<typeof url>) =>
    navigate(`/threads${threadsUrlSearch({ ...url, ...next })}`, { replace: true });

  // A `?dm=<alias>` deep link (from the Agents catalog) lands on the
  // existing You ↔ agent row when one already exists: the draft state is
  // only the not-yet-created case. The replace keeps the link copyable.
  useEffect(() => {
    if (existingDm && url.conversation === null) {
      setUrl({ conversation: existingDm.id });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [existingDm, url.conversation]);
  // Open a You ↔ agent conversation: the existing row if one exists for
  // this participant, else the local draft (`?dm=`), so the page never
  // creates an empty server row. A `uid` (CAD-1591 contextual reply) pins
  // the recorded sender's durable identity — a same-alias row recorded
  // for a different uid is a different agent and is never chosen.
  const openDm = (alias: string, uid?: string) => {
    const row = rows.find((r) => {
      const p = operatorDmParticipant(r);
      return p !== null && p.alias === alias && (uid === undefined || p.uid === uid);
    });
    if (row) setUrl({ conversation: row.id });
    else navigate(draftHref(url, alias), { replace: true });
  };

  // CAD-1591 "Reply as you": open the existing operator DM to the message's
  // recorded sender with the original context held for the composer. A
  // sender without a complete recorded identity is unreachable here — the
  // row action is not even offered. The intent's draft is keyed by sender
  // uid + message id, so an unrelated DM draft is never touched.
  const startReply = (row: ConversationRow, message: ThreadMessage) => {
    const target = replyTarget(message);
    if (!target) return;
    setReplyIntent({
      alias: target.alias,
      senderUid: target.uid,
      sender: participantLabel(message.sender, t),
      messageId: message.id,
      created: message.created,
      body: message.body,
      // The backlink keeps the list filters the conversation was read
      // under, so it resolves to the same row on the way back.
      backHref: `/threads${threadsUrlSearch({ ...url, conversation: message.conversation || row.id })}`,
      conversationTitle: conversationTitle(row, t),
    });
    openDm(target.alias, target.uid);
  };
  const cancelReply = () => {
    if (replyIntent) clearScopedDraft(replyScope(replyIntent));
    setReplyIntent(null);
  };
  // A contextual send completed: mark THAT intent sent — never a newer
  // reply the operator started to another message while this one was in
  // flight, and never a plain DM send. The intent (and its context) stays
  // visible until an explicit cancel, so edits made after the submission
  // keep their reply context in the scoped composer key.
  const sentReply = (sent: ReplyIntent) => {
    setReplyIntent((cur) => (cur !== null && cur === sent ? { ...cur, sent: true } : cur));
  };

  // The intent binds one recipient: the recorded sender's uid AND alias.
  // A real `c=` row must be its operator DM — a same-alias row recorded
  // for a different uid (a replaced participant) never shows the context.
  // A `?dm=` draft of the matching alias still carries the captured uid
  // through every send, so the daemon fences a replacement. Any other
  // selection parks the intent invisibly.
  const dmParticipant = open && open.kind === "operator" ? operatorDmParticipant(open) : null;
  const dmReplyIntent =
    replyIntent !== null &&
    (open ? dmParticipant?.alias === replyIntent.alias && dmParticipant.uid === replyIntent.senderUid : draft === replyIntent.alias)
      ? replyIntent
      : null;

  const dmAlias = open ? operatorDmAlias(open) : null;
  const composerKey = dmAlias
    ? (dmReplyIntent ? replyScope(dmReplyIntent) : `threads:${dmAlias}`)
    : null;
  const previousConversation = useRef<string | null>(null);
  const threadsOwnsCanvas = useRef(false);
  useEffect(() => {
    const previous = previousConversation.current;
    const next = open?.id ?? null;
    previousConversation.current = next;
    const canvas = canvasSnapshot();
    const owned = threadsOwnsCanvas.current && canvas.conversation === previous;
    const action = canvasFollow(canvas, previous, next, composerKey, owned);
    if (action === "reset") {
      threadsOwnsCanvas.current = false;
      resetCanvas(next, composerKey, canvas.surface);
    } else if (action === "rebind" && next) {
      feedCanvas({
        conversation: next,
        surface: canvas.surface,
        composerKey,
        cards: [],
        working: canvas.working,
        turn: null,
      });
    }
  }, [open?.id, composerKey]);

  const onBackToList = useCallback(
    () => navigate(`/threads${threadsUrlSearch({ ...url, conversation: null })}`, { replace: true }),
    [url],
  );
  const visibleHumanRooms = useMemo(() => {
    if (!human.me || url.kind !== "all" || humanRooms.rooms === null) return [];
    const q = query.trim().toLowerCase();
    return humanRooms.rooms.filter((r) => q === "" || r.title.toLowerCase().includes(q));
  }, [human.me, url.kind, humanRooms.rooms, query]);

  if (!operator && human.me === null && human.loading) {
    return (
      <section className="threads-page px-4 lg:px-8 py-5" aria-labelledby="threads-title">
        <h1 id="threads-title" className="sr-only">{t("Channels")}</h1>
        <p className="threads-note" role="status">{t("Checking your access…")}</p>
      </section>
    );
  }

  if (!operator && human.me === null) {
    return (
      <section className="threads-page px-4 lg:px-8 py-5" aria-labelledby="threads-title">
        <h1 id="threads-title" className="sr-only">{t("Channels")}</h1>
        <PageState title={t("Operator access required")}>
          {t("Channels is available to the operator. Use Sign in in the status bar if you have operator access.")}
        </PageState>
      </section>
    );
  }

  const roster: RosterRead = agentsState.data
    ? { status: "ready", agents: agentsState.data.agents }
    : agentsState.status === "failed"
      ? { status: "error", error: agentsState.error ?? t("The roster could not load.") }
      : { status: "loading" };
  const context = humanId ? humanContext : open ? (
    <ContextPanel
      row={open}
      writeBlock={writeBlock}
      onChanged={() => void loadList()}
      roster={roster}
      issueProjects={issueProjects}
      outputRead={outputRead.forId === open.id ? outputRead.read : { kind: "loading" }}
      composerKey={composerKey}
      onBeforeOpen={() => {
        setDetailsOpen(false);
      }}
      onArtifactOpen={() => { threadsOwnsCanvas.current = true; }}
    />
  ) : null;

  const workLoading =
    operator && workConversationsEnabled && list.scope !== listScope && !list.legacy && list.error === null;
  const humanLoading =
    humanThreadsEnabled &&
    (human.loading || (human.me !== null && (humanRooms.refreshing || (humanRooms.rooms === null && humanRooms.error === null))));
  const hasVisibleRows = visible.length > 0 || visibleHumanRooms.length > 0;
  const sidebarLoading = (workLoading || humanLoading) && !hasVisibleRows;
  const hasSelection = Boolean(humanId || open || draft);
  const hasFilters =
    query.trim() !== "" ||
    url.kind !== "all" ||
    url.project !== null ||
    url.agent !== null ||
    url.includeSystem;
  const legacyList = list.legacy && operator && workConversationsEnabled;
  const listFailed = list.error !== null || human.error !== null || humanRooms.error !== null;
  const firstRun = !hasVisibleRows && !sidebarLoading && !hasFilters && !legacyList && !listFailed;
  const searchVisible = searchOpen || query.trim() !== "";
  const detailsTitle = humanId && humanRoom
    ? humanRoom.title.trim() || (humanRoom.kind === "dm" ? t("Direct message") : t("Channel"))
    : open
      ? conversationTitle(open, t)
      : t("Details");
  const detailsAvatar = humanId && humanRoom
    ? (humanRoom.kind === "dm" ? "@" : "#")
    : open
      ? "#"
      : undefined;
  const detailsSubtitle = humanId && humanRoom
    ? humanRoom.kind === "dm"
      ? t("Direct message")
      : humanState?.members
        ? `${humanState.members.length} ${t(humanState.members.length === 1 ? "member" : "members")}`
        : t("Channel")
    : open
      ? t(KIND_LABEL[open.kind])
      : undefined;

  const page = (
    <section className="threads-page" aria-labelledby="threads-title">
      <div className="threads-layout" data-open={hasSelection ? "1" : "0"}>
        <aside className="threads-list" aria-label={t("Conversations")}>
          <div className="threads-list-top" data-first-run={firstRun ? "" : undefined}>
            <div className="threads-list-head">
              <h1 id="threads-title">{t("Channels")}</h1>
              <Button
                variant="ghost"
                size="sm"
                icon={<IconSearch size={13} />}
                className={searchVisible ? "threads-list-icon-btn is-open" : "threads-list-icon-btn"}
                aria-expanded={searchVisible}
                aria-label={t("Search conversations")}
                onClick={() => {
                  if (searchOpen && query.trim() === "") {
                    setSearchOpen(false);
                  } else {
                    setSearchOpen(true);
                    window.requestAnimationFrame(() => searchInputRef.current?.focus());
                  }
                }}
              />
              <Button
                variant="ghost"
                size="sm"
                className="threads-list-icon-btn"
                onClick={() => {
                  if (operator && workConversationsEnabled) void loadList(true);
                  if (human.me) void humanRooms.reload();
                }}
                aria-label={t("Refresh conversations")}
              >
                <IconRefresh size={12} />
              </Button>
            </div>
            {searchVisible && (
              <label className="threads-search">
                <IconSearch size={13} />
                <input
                  ref={searchInputRef}
                  type="search"
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Escape" && query.trim() === "") setSearchOpen(false);
                  }}
                  placeholder={t("Search conversations")}
                  aria-label={t("Search conversations")}
                />
              </label>
            )}
            {firstRun && (
              <div className="threads-starter">
                <svg className="threads-starter-glyph" width="32" height="32" viewBox="0 0 32 32" aria-hidden="true">
                  <rect x=".6" y=".6" width="30.8" height="30.8" rx="7" />
                  <path className="threads-empty-arrival" d="m14 10-2.5 12m8.5-12-2.5 12M11 14h12m-13 4h12" />
                </svg>
                <div>
                  <h2>{t("No channels yet")}</h2>
                  <p>{human.me
                    ? t("Create a channel or start a direct message.")
                    : t("Start a conversation to see it in this list.")}</p>
                </div>
              </div>
            )}
            <Button
              className="threads-list-add"
              variant="secondary"
              size={firstRun ? "md" : "sm"}
              icon={firstRun ? (
                <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" aria-hidden="true">
                  <path d="M12 5v14M5 12h14" />
                </svg>
              ) : undefined}
              onClick={() => {
                setCreateMode(human.me ? "direct" : "agent");
                setCreateOpen(true);
              }}
            >
              {firstRun ? t("New conversation") : t("Add")}
            </Button>
          </div>
          {legacyList ? (
            <p className="threads-note">{t("This daemon predates Channels. Update it to see agent conversations.")}</p>
          ) : list.error ? (
            <p className="threads-note" role="status">{t("Conversations could not load:")} {list.error}</p>
          ) : null}
          {sidebarLoading ? (
            <ConversationListSkeleton />
          ) : (
            <>
              {visible.length > 0 && (
                <ul className="threads-rows">
                  {visible.map((row) => (
                    <li key={row.id}>
                      <Link
                        href={`/threads${threadsUrlSearch({ ...url, conversation: row.id })}`}
                        aria-current={row.id === open?.id ? "true" : undefined}
                        className={row.id === open?.id ? "threads-row on" : "threads-row"}
                      >
                        <span className="threads-row-top">
                          <span className="threads-row-title">{conversationTitle(row, t)}</span>
                          <span className="threads-row-kind">{t(KIND_LABEL[row.kind])}</span>
                        </span>
                        <span className="threads-row-meta">{rowDescriptor(row, t)}</span>
                      </Link>
                    </li>
                  ))}
                </ul>
              )}
              {human.error !== null && <p className="threads-note">{t("Channels are unavailable for this sign-in.")}</p>}
              {humanRooms.error !== null && <p className="threads-note" role="status">{humanRooms.error}</p>}
              {visibleHumanRooms.length > 0 && (
                <ul className="threads-rows" aria-label={t("Channels")}>
                  <HumanRoomRows
                    rooms={visibleHumanRooms}
                    openId={humanId}
                    hrefFor={humanHref}
                  />
                </ul>
              )}
              {!firstRun && !hasVisibleRows && !listFailed ? (
                <p className="threads-note">
                  {hasFilters ? t("No conversations match these filters.") : t("No channels yet.")}
                </p>
              ) : null}
            </>
          )}
        </aside>

        <main className="threads-main" aria-label={t("Conversation")}>
          {humanId ? (
            human.me ? (
              <HumanRoomTimeline
                key={humanId}
                id={humanId}
                me={human.me}
                refresh={humanRefresh}
                onState={onHumanState}
                onBack={onBackToList}
                onOpenContext={toggleContext}
                detailsOpen={detailsOpen}
                onChanged={humanRooms.reload}
                isDm={humanRoom?.kind === "dm"}
                roomTitle={humanRoom?.title}
                initialUnread={
                  humanRoom
                    ? humanRoom.unread
                    : humanRooms.rooms !== null || humanRooms.error !== null
                      ? 0
                      : null
                }
                people={people.people}
                boardAgents={agentsState.data?.agents ?? null}
              />
            ) : human.loading ? (
              <div className="threads-timeline">
                <div className="threads-messages">
                  <ChannelTimelineSkeleton />
                </div>
              </div>
            ) : (
              <div className="threads-empty">
                <p>{t("Channels are unavailable for this sign-in.")}</p>
              </div>
            )
          ) : open ? (
            <ThreadsTimelinePane
              key={open.id}
              row={open}
              scope={{ project: url.project ?? undefined, agent: url.agent ?? undefined, include_system: url.includeSystem }}
              writeBlock={writeBlock}
              liveStamp={agentsTick}
              threadsTick={threadsTick}
              issueProjects={issueProjects}
              agents={agentsState.data?.agents ?? null}
              onBack={onBackToList}
              onOpenContext={toggleContext}
              detailsOpen={detailsOpen}
              onChanged={() => void loadList()}
              openDm={openDm}
              reply={dmReplyIntent}
              onReplyStart={(m) => startReply(open, m)}
              onReplyCancel={cancelReply}
              onReplySent={sentReply}
              onOutputRead={onOutputRead}
            />
          ) : draft ? (
            <DraftDm
              key={draft}
              alias={draft}
              writeBlock={writeBlock}
              threadsTick={threadsTick}
              liveStamp={agentsTick}
              issueProjects={issueProjects}
              agents={agentsState.data?.agents ?? null}
              onBack={onBackToList}
              reply={dmReplyIntent}
              onReplyCancel={cancelReply}
              onReplySent={sentReply}
              onSent={() => {
                // The send created the thread: open its canonical row once listed.
                void loadList().then((fresh) => {
                  // Only if the user is still on this draft: a late reply must not
                  // pull them off a conversation or draft they chose since.
                  if (currentSelection.current !== draft) return;
                  // A contextual send also must not retarget a newer intent:
                  // if the current reply binds another recipient or message
                  // this draft's canonical navigation stays quiet.
                  const intent = replyIntentRef.current;
                  if (intent !== null && intent.alias !== draft) return;
                  // A contextual draft names the recorded uid, so only the
                  // canonical row of THAT participant is opened — a row
                  // recorded for a same-alias replacement is not it.
                  const row = fresh?.find((r) => {
                    const p = operatorDmParticipant(r);
                    return p !== null && p.alias === draft && (intent === null || p.uid === intent.senderUid);
                  });
                  if (row) setUrl({ conversation: row.id });
                });
              }}
            />
          ) : draftAlias !== null ? (
            <div className="threads-empty">
              <span aria-hidden><IconThreads size={28} /></span>
              <p>
                {agentsState.data === null
                  ? t("Checking the agent roster…")
                  : t("No registered agent named {alias} — the draft link may be stale.")
                      .replace("{alias}", () => draftAlias)}
              </p>
            </div>
          ) : hasVisibleRows || firstRun ? (
            <div className="threads-empty">
              <div className="threads-idle">
                <ConversationIdleArt />
                <h2>{hasVisibleRows ? t("Select a conversation") : t("Conversations will appear here")}</h2>
                <p>
                  {visibleHumanRooms.length > 0 ? t("Choose a channel or direct message from the list to read and reply.")
                    : hasVisibleRows ? t("Choose a conversation from the list to read and reply.")
                    : t("Start a conversation from Channels to read and reply here.")}
                </p>
              </div>
            </div>
          ) : null}
        </main>
      </div>
      {(open || humanId) && detailsOpen && (
        <DrawerShell
          kind="threads-details"
          label={detailsTitle}
          scrim="board"
          size="sm"
          modal
          avatar={detailsAvatar}
          title={detailsTitle}
          subtitle={detailsSubtitle}
          onClose={() => setDetailsOpen(false)}
        >
          {context}
        </DrawerShell>
      )}
      <SheetDialog open={createOpen} title="New conversation" className="threads-create-sheet"
        busy={createBusy} onClose={() => setCreateOpen(false)}>
        {createOpen && <>
          <div className="threads-create-modes" aria-label={t("Conversation type")}>
            {([
              ...(human.me ? [{ value: "direct" as const, label: "Direct message" }, { value: "group" as const, label: "Channel" }] : []),
              ...(operator || createMode === "project" || createMode === "agent" ? [{ value: "project" as const, label: "Project" }, { value: "agent" as const, label: "Agent" }] : []),
            ]).map((mode) => <Button key={mode.value} variant="ghost"
              disabled={createBusy || (!operator && (mode.value === "project" || mode.value === "agent"))}
              aria-pressed={createMode === mode.value} onClick={() => setCreateMode(mode.value)}>{t(mode.label)}</Button>)}
          </div>
          {human.me && (createMode === "direct" || createMode === "group") && (
            <NewHumanConversation key={createMode} mode={createMode} me={human.me}
              agents={agents.agents} agentsError={agents.error} existingDmPeers={existingDmPeers} onBusy={setCreateBusy}
              onCancel={() => setCreateOpen(false)} onCreated={(id) => {
                setCreateOpen(false);
                void humanRooms.reload();
                navigate(humanHref(id), { replace: true });
              }} />
          )}
          {createMode === "project" && <NewGroup writeBlock={writeBlock}
            onCancel={() => setCreateOpen(false)} onBusy={setCreateBusy} onCreated={(id) => {
              setCreateOpen(false);
              void loadList(true);
              setUrl({ conversation: id });
            }} />}
          {createMode === "agent" && <NewThread agents={agentNames} current={draft}
            writeBlock={writeBlock} onCancel={() => setCreateOpen(false)} onOpen={(alias) => {
              setCreateOpen(false);
              openDm(alias);
            }} />}
        </>}
      </SheetDialog>
    </section>
  );
  return (
    <OpenWorkItem.Provider value={onOpenWorkItem ?? null}>
      <ObserveIssue.Provider value={observe}>{page}</ObserveIssue.Provider>
    </OpenWorkItem.Provider>
  );
}

/** `?h=<room>`: an open human room (CAD-1412). */
function readHumanParam(search: string): string | null {
  const v = new URLSearchParams(search).get("h");
  return v === null || v.trim() === "" ? null : v;
}

function humanHref(id: string): string {
  return `/threads?h=${encodeURIComponent(id)}`;
}

/** `?dm=<alias>`: a local draft You ↔ agent conversation (no server row yet). */
function readDmParam(search: string): string | null {
  const v = new URLSearchParams(search).get("dm");
  return v === null || v.trim() === "" ? null : v;
}

/** A draft's URL: the page's list state plus `dm=<alias>`. */
function draftHref(state: Partial<ThreadsUrlState>, alias: string): string {
  const base = threadsUrlSearch({ ...state, conversation: null });
  return `/threads${base ? `${base}&` : "?"}dm=${encodeURIComponent(alias)}`;
}
