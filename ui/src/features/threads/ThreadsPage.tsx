import { useCallback, useContext, useEffect, useId, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { ApiError, api } from "../../lib/api";
import { onPrivateSessionReset, withPrivateOperation } from "../../lib/privateSession";
import { resources } from "../../lib/resources";
import { useResource } from "../../lib/useResource";
import { navigate, useHref } from "../../lib/useLocation";
import { fmtTime } from "../../lib/fmt";
import { useWriteBlock } from "../auth/WriteGate";
import { useTranslate } from "../../lib/locale";
import { displayUiNotice, type UiNotice } from "../../lib/uiNotice";
import Button from "../../ui/Button";
import Select from "../../ui/Select";
import ConfirmDialog from "../app-shell/shared/ConfirmDialog";
import DrawerShell from "../app-shell/shared/DrawerShell";
import NewHumanConversation from "./NewHumanConversation";
import { isShareableAgent } from "../mentions/candidates";
import Link from "../../ui/Link";
import PageState from "../../ui/PageState";
import { issuePath } from "../issues/model";
import { IssueRefLink, OpenWorkItem } from "./IssueRefLink";
import WorkContext, { type RosterRead } from "./WorkContext";
import { canvasFollow, conversationAssignees, sameOutputRead, type OutputRead } from "./threadsContext";
import { canvasSnapshot, feedCanvas, resetCanvas } from "../canvas/canvasStore";
import { IconClose, IconPanelRight, IconRefresh, IconSearch, IconThreads } from "../../ui/icons";
import type { Agent } from "../../lib/types";
import Composer from "../app-shell/chat/Composer";
import { attachItems, removeAttach, setComposerContent } from "../app-shell/chat/composerStore";
import { asEntry, isCloudEntry, newMessageId, pageCloudWithheld, type ThreadEntry } from "../home/thread";
import AgentAvatar, { lookFor } from "../agents/AgentAvatar";
import { activeTasks } from "../agents/AgentBlocks";
import { lifecycleBadge, lifecycleOf } from "../agents/agentView";
import { StageLabel, ThreadComposerFrame, Turn } from "./ThreadChatParts";
import {
  changeSubscriber,
  createTopic,
  earlierBoundary,
  listWorkConversations,
  postToTopic,
  readTopic,
  readWorkConversation,
  requestFromTopic,
  type ConversationListFilter,
  type ConversationRow,
  type DeliveryState,
  type Participant,
  type PostDelivery,
  type ReadPageOptions,
  type ThreadMessage,
  type TopicPost,
  predatesThreads,
  subscribeThreadsChanged,
  threadsRevisionNow,
} from "./threadsClient";
import {
  boundedQuote,
  contextualReplyText,
  conversationTitle,
  dmExpectation,
  kindFilterMatches,
  operatorDmAlias,
  operatorDmParticipant,
  participantLabel,
  readThreadsUrl,
  rendersMarkdown,
  replyTarget,
  threadsUrlSearch,
  type ThreadsUrlState,
} from "./threadsView";
import {
  ChannelTimelineSkeleton,
  ChannelsBackButton,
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

/** Envelope ids per composer scope, surviving a remount: a draft DM that
 *  lands as a real row swaps components under the same `threads:<alias>`
 *  key, and a repeat submit of the same envelope must reuse its client id
 *  (the daemon's idempotency), not mint a new message. Bounded so a long
 *  session can't grow it without limit. */
const envelopeIds = new Map<string, { key: string; id: string }>();
onPrivateSessionReset(() => envelopeIds.clear());
function envelopeId(scope: string, contentKey: string): string {
  const held = envelopeIds.get(scope);
  if (held && held.key === contentKey) return held.id;
  const id = newMessageId();
  envelopeIds.delete(scope);
  envelopeIds.set(scope, { key: contentKey, id });
  if (envelopeIds.size > 64) {
    const oldest = envelopeIds.keys().next().value;
    if (oldest !== undefined) envelopeIds.delete(oldest);
  }
  return id;
}


/** CAD-1591 contextual "Reply as you" context: the recorded sender of one
 *  pair-transcript message the operator is answering as themselves. The
 *  captured uid is the recipient constraint (`expected_recipient_uid`) sent
 *  on every attempt, so a replaced participant is refused, never silently
 *  re-addressed. Held in page state — never the URL, so a reload or a
 *  copied link cannot fabricate a reply context. */
interface ReplyIntent {
  /** The recipient's DM route: the recorded sender's alias. */
  alias: string;
  /** The recorded sender's durable uid — the recipient constraint. */
  senderUid: string;
  /** The recorded sender's display label for the strip. */
  sender: string;
  /** The original message's id, quoted in the strip and the sent text. */
  messageId: string;
  created: number;
  /** The original body (the strip and the sent text bound it). */
  body: string;
  /** Back to the pair conversation under the list filters it was read
   *  with — the strip's backlink. */
  backHref: string;
  conversationTitle: string;
  /** Set when this intent's send was accepted; the context stays until an
   *  explicit cancel so post-submit edits keep their reply context. */
  sent?: boolean;
}

/** The composer scope of a contextual reply: the recorded sender uid and
 *  the original message id, so an in-flight or parked reply bundle can
 *  never land on the plain DM draft or another message's reply. */
function replyScope(intent: Pick<ReplyIntent, "senderUid" | "messageId">): string {
  return `threads-reply:${intent.senderUid}:${intent.messageId}`;
}

/** Drop one composer's draft bundle: text/refs and every queued row. Used
 *  only for a scoped reply the operator explicitly cancels. */
function clearScopedDraft(scope: string): void {
  setComposerContent(scope, "", []);
  for (const item of attachItems(scope)) removeAttach(scope, item.key);
}
export default function ThreadsPage({
  operator,
  onOpenWorkItem,
  workConversationsEnabled = true,
  humanThreadsEnabled = true,
}: {
  operator: boolean;
  onOpenWorkItem?: (id: string) => void;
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
  const issuesState = useResource(resources.issues);
  const issueProjects = useMemo(() => issueProjectMap(issuesState.data ?? []), [issuesState.data]);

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
            <Timeline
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
  return <OpenWorkItem.Provider value={onOpenWorkItem ?? null}>{page}</OpenWorkItem.Provider>;
}

function ConversationIdleArt() {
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

const KIND_LABEL: Record<ConversationRow["kind"], string> = {
  pair: "Agents",
  operator: "You ↔ agent",
  group: "Group",
  unknown: "Unknown sender",
};

/** A native modal sheet (the repo's dialog pattern), closed by Escape or its button. Children stay mounted while closed, so form values survive a close and reopen. */
function SheetDialog({
  open,
  title,
  className,
  onClose,
  children,
  busy = false,
}: {
  open: boolean;
  title: string;
  className: string;
  onClose: () => void;
  children: ReactNode;
  busy?: boolean;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  const t = useTranslate();
  useEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    if (open && !dialog.open) dialog.showModal();
    if (!open && dialog.open) dialog.close();
  }, [open]);
  return (
    <dialog
      ref={ref}
      className={className}
      aria-labelledby={titleId}
      onCancel={(event) => {
        event.preventDefault();
        if (busy || document.querySelector(".s-confirm-wrap") !== null) return;
        onClose();
      }}
    >
      <div className="threads-context-sheet-head">
        <h2 id={titleId}>{t(title)}</h2>
        <Button variant="ghost" size="sm" disabled={busy} onClick={onClose} aria-label={t(`Close ${title.toLowerCase()}`)} icon={<IconClose />} />
      </div>
      {children}
    </dialog>
  );
}

/** Issue id -> project key, from the board's issue cards (the app's join). */
type IssueProjects = Map<string, string>;
/** CAD-2387: the opener and known-id test for issue ids inside a Markdown
 *  turn. It is the refs row's path (OpenWorkItem + issueProjects), so an id
 *  the board has no card for stays plain text. Both are stable wrappers that
 *  read the latest values from refs: a new opener or a refreshed issue map
 *  must not change the Markdown component identity, or the turn would
 *  remount and drop focus, selection and scroll. */
function useIssueLinks(issueProjects: IssueProjects): {
  onOpenIssue: ((id: string) => void) | undefined;
  knownIssue: (id: string) => boolean;
} {
  const open = useContext(OpenWorkItem);
  const latest = useRef({ open, issueProjects });
  latest.current = { open, issueProjects };
  const onOpenIssue = useCallback((id: string) => latest.current.open?.(id), []);
  const knownIssue = useCallback((id: string) => latest.current.open !== null && latest.current.issueProjects.has(id), []);
  return { onOpenIssue: open ? onOpenIssue : undefined, knownIssue };
}
function issueProjectMap(issues: { id: string; project: string }[]): IssueProjects {
  return new Map(issues.map((i) => [i.id, i.project]));
}


/** A row's second line from real data only: the last preview; else a group's
 *  post and member counts; else a direct thread's label. */
function rowDescriptor(row: ConversationRow, t: (english: string) => string = (english) => english): string {
  if (row.last) {
    // A withheld cloud preview is empty on purpose; say so rather than
    // rendering a blank second line.
    return row.last.cloud_withheld
      ? t("Cloud content unavailable")
      : row.last.preview;
  }
  if (row.kind === "group") {
    const members = liveMembers(row).length;
    const parts = [`${members} ${t(members === 1 ? "member" : "members")}`];
    if (row.posts !== undefined) parts.unshift(`${row.posts} ${t(row.posts === 1 ? "post" : "posts")}`);
    return parts.join(" · ");
  }
  if (row.kind === "operator") return t("Direct thread");
  return t("No messages");
}

/** The initial shown in a participant's identity circle. */
function initialOf(label: string): string {
  return label.trim().charAt(0).toUpperCase() || "?";
}
function Timeline({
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

/** Parse a thread page's entries, dropping any the Home model rejects. */
function threadEntries(raw: unknown[]): ThreadEntry[] {
  return raw.map(asEntry).filter((e): e is ThreadEntry => e !== null);
}

/** Rows per read. */
const PAGE = 50;

/** One read: the rows of this conversation's kind, and its cursors. */
type Pulled = {
  entries?: ThreadEntry[];
  posts?: TopicPost[];
  messages?: ThreadMessage[];
  withheld?: string | null;
  /** The DM read's issue order, separate from entry sequence/cursors. */
  read?: number;
  cursor: number;
  /** Raw rows remain below the backward boundary. */
  more_before: boolean;
  /** The LOWEST seq this page scanned: the backward continuation, present
   *  even when the page kept nothing (the daemon's `scanned_before`). */
  scanned_before: number | null;
  /** The daemon scanned a full page: raw rows may remain past `cursor`.
   *  This is the continuation decision now that a projection can filter a
   *  whole page away — a page can be full without keeping a single row, and
   *  empty without being the end. Absent on an older daemon. */
  more_after?: boolean;
  /** A forward read may have rows past `cursor`. Fallback only, for a
   *  daemon that does not report `more_after`. */
  full: boolean;
};

/** The oldest row of a page (pages are ascending). A FALLBACK only: the
 *  `before` continuation is `scanned_before` (see `earlierBoundary`), which
 *  a page that kept no rows still carries. */
function oldestOf(p: Pulled): number | null {
  return p.entries?.[0]?.seq ?? p.posts?.[0]?.seq ?? p.messages?.[0]?.seq ?? null;
}

/** Merge rows by seq: dedupe, keep seq order, never drop a loaded row. */
function mergeBySeq<T extends { seq: number }>(cur: T[] | null, incoming: T[]): T[] {
  const bySeq = new Map<number, T>();
  for (const r of [...(cur ?? []), ...incoming]) bySeq.set(r.seq, r);
  return [...bySeq.values()].sort((a, b) => a.seq - b.seq);
}

/** Stages the daemon's `payload.delivery` may carry and the page shows. */
const STAGES = new Set<string>(["queued", "claimed", "available", "running", "completed", "failed", "unknown", "refused", "interrupted"]);

/** An operator DM entry from the agent's thread. Its stage is the daemon's
 *  `payload.delivery.state`, present only for a message-linked entry; an
 *  unlinked entry or an unknown state shows no stage. `payload.refs` are
 *  the cited subjects the send carried, and a verified `payload.human`
 *  the recorded owner behind an owner write — both shown, never inferred. */
export function EntryRow({ entry, issueProjects }: { entry: ThreadEntry; issueProjects: IssueProjects }) {
  const t = useTranslate();
  const issueLinks = useIssueLinks(issueProjects);
  const delivery = entry.payload?.delivery as { state?: unknown } | undefined;
  const stage = typeof delivery?.state === "string" && STAGES.has(delivery.state) ? delivery.state : null;
  const refs = Array.isArray(entry.payload?.refs)
    ? (entry.payload.refs as { kind?: unknown; id?: unknown }[]).filter(
        (r): r is { kind: string; id: string } => typeof r?.kind === "string" && typeof r?.id === "string",
      )
    : [];
  const human = entry.payload?.human as { display?: unknown } | null | undefined;
  const senderName =
    entry.role === "operator" && typeof human?.display === "string" && human.display.trim() !== ""
      ? human.display
      : null;
  const who = entry.role === "operator"
    ? senderName ?? t("Operator (name unknown)")
    : entry.role === "agent" ? t("Agent") : t("System");
  return (
    <article className="threads-msg" data-role={entry.role}>
      <Turn who={who} at={entry.created ? fmtTime(entry.created) : undefined} me={entry.role === "operator"} showName markdown={rendersMarkdown(entry)} {...issueLinks} state={stage}>
        {entry.text}
      </Turn>
      {refs.length > 0 && (
        <div className="threads-refs">
          {refs.map((r) => {
            const project = issueProjects.get(r.id);
            if (r.kind === "issue") return <IssueRefLink key={`issue:${r.id}`} id={r.id} project={project} />;
            return project ? (
              <Link key={`${r.kind}:${r.id}`} href={issuePath(project, r.id)} className="threads-ref">{r.id}</Link>
            ) : (
              <span key={`${r.kind}:${r.id}`} className="threads-ref">{`${r.kind}:${r.id}`}</span>
            );
          })}
        </div>
      )}
    </article>
  );
}

export function MessageRow({
  message,
  issueProjects,
  writeBlock,
  onReply,
}: {
  message: ThreadMessage;
  issueProjects: IssueProjects;
  writeBlock: string | null;
  /** Set only in a pair timeline: opens the contextual operator reply. */
  onReply?: () => void;
}) {
  const t = useTranslate();
  const issueLinks = useIssueLinks(issueProjects);
  const issueProject = message.issue ? issueProjects.get(message.issue) : undefined;
  const routed = (message.routed ?? []).filter((r) => typeof r.id === "string");
  const recipient =
    message.recipient && message.recipient.kind !== "unknown"
      ? participantLabel(message.recipient, t)
      : null;
  // CAD-1591: a contextual reply is offered only where the recorded sender
  // identity pins a real recipient (agent kind, non-removed, uid + alias).
  const replyTo = onReply ? replyTarget(message) : null;
  return (
    <article className="threads-msg" data-role={message.sender.kind} data-state={message.state}>
      <Turn
        who={participantLabel(message.sender, t)}
        at={fmtTime(message.created)}
        me={message.sender.kind === "operator"}
        markdown={message.sender.kind === "agent" || message.sender.kind === "daemon"}
        {...issueLinks}
        state={message.state}
      >
        {message.cloud_withheld ? (
          <span className="threads-note" role="status">
            {t("Cloud content unavailable")}
          </span>
        ) : (
          message.body
        )}
      </Turn>
      {(message.issue || message.task_id || message.origin || routed.length > 0 || recipient) && (
        <div className="threads-refs">
          {recipient && (
            <span className="threads-ref">
              {t("To {name}").replace("{name}", () => recipient)}
            </span>
          )}
          {message.origin && (
            <span className="threads-ref">
              {t("Reply to message {id}").replace("{id}", () => message.origin as string)}
            </span>
          )}
          {message.issue && <IssueRefLink id={message.issue} project={issueProject} />}
          {message.task_id && <span className="threads-ref">{t("task {task}").replace("{task}", () => String(message.task_id))}</span>}
          {routed.map((r) => (
            <span key={r.id} className="threads-ref">
              {t("Reply routed · {source}").replace("{source}", () => t(SOURCE_LABEL[r.source] ?? r.source))}
              {" — "}
              <StageLabel state={receiptState(r.state)} />
            </span>
          ))}
        </div>
      )}
      {replyTo && (
        <div className="threads-msg-actions">
          <Button
            variant="secondary"
            size="sm"
            disabled={writeBlock !== null}
            title={writeBlock ?? undefined}
            onClick={onReply}
          >
            {t("Reply as you")}
          </Button>
        </div>
      )}
      {message.error && <p className="threads-msg-error" role="status">{message.error}</p>}
    </article>
  );
}

/** A routed copy's `source` as a readable label; unknown values stay verbatim. */
const SOURCE_LABEL: Record<string, string> = {
  worker_result: "worker result",
  worker_notice: "worker notice",
  job_event: "job event",
  nudge: "nudge",
  topic_notice: "topic notice",
  kickoff: "kickoff",
  job_dispatch: "job dispatch",
};

/** Every delivery state, in display order: attention states first. */
const RECEIPT_ORDER: DeliveryState[] = ["failed", "refused", "interrupted", "unknown", "pending", "queued", "claimed", "running", "available", "completed"];

/** A receipt's state for display: an unsupported string shows as Unknown, never a guessed stage. */
function receiptState(state: string): DeliveryState {
  return (RECEIPT_ORDER as string[]).includes(state) ? (state as DeliveryState) : "unknown";
}

/** A topic post: its transcript body and each recipient's real receipt. */
function PostRow({ post }: { post: TopicPost }) {
  const t = useTranslate();
  const operator = post.sender.alias === "operator";
  return (
    <article className="threads-msg" data-role={operator ? "operator" : "agent"}>
      <Turn who={operator ? t("You") : post.sender.alias} at={fmtTime(post.created)} me={operator}>
        {post.body}
      </Turn>
      {post.deliveries.length > 0 && <DeliveryFeedback deliveries={post.deliveries} />}
    </article>
  );
}

/** Delivery feedback from the post's real receipts only. One receipt names its
 *  recipient and state. Several show a count summary by actual state, which
 *  expands natively into each recipient's own row. */
function DeliveryFeedback({ deliveries }: { deliveries: PostDelivery[] }) {
  const t = useTranslate();
  const counts = new Map<DeliveryState, number>();
  for (const d of deliveries) {
    const s = receiptState(d.state);
    counts.set(s, (counts.get(s) ?? 0) + 1);
  }
  const states = RECEIPT_ORDER.filter((s) => counts.has(s));
  const name = (d: PostDelivery) => (typeof d.alias === "string" && d.alias.trim() !== "" ? d.alias : t("Unknown recipient"));
  const removed = (d: PostDelivery) => (d.removed ? ` ${t("(removed)")}` : "");

  if (deliveries.length === 1) {
    const d = deliveries[0];
    return (
      <div className="threads-receipts" aria-label={t("Delivery to members")}>
        <span className="threads-receipt-name">{`${name(d)}${removed(d)} · `}</span>
        <StageLabel state={receiptState(d.state)} />
      </div>
    );
  }

  return (
    <div className="threads-receipts" aria-label={t("Delivery to members")}>
      <details className="threads-receipt-details">
        <summary>
          {states.map((s, i) => (
            <span key={s}>
              {i > 0 && " · "}
              <StageLabel state={s} /> {counts.get(s)}
            </span>
          ))}
        </summary>
        {states.includes("available") && (
          <p className="threads-note threads-receipt-note">{t("Available in the recipient’s inbox; not read or seen.")}</p>
        )}
        <ul className="threads-receipt-list">
          {deliveries.map((d) => (
            <li key={`${d.uid}:${d.message ?? ""}`} data-removed={d.removed || undefined}>
              <span className="threads-receipt-name">{`${name(d)}${removed(d)}`}</span>
              <StageLabel state={receiptState(d.state)} />
            </li>
          ))}
        </ul>
      </details>
    </div>
  );
}

function OperatorComposer({
  alias,
  agent,
  writeBlock,
  onSent,
  reply,
  onReplyCancel,
  onReplySent,
}: {
  alias: string;
  /** The recipient's roster row when it is live, else undefined. */
  agent?: Agent;
  writeBlock: string | null;
  onSent: () => void;
  /** The contextual reply this DM view is carrying, else null. */
  reply?: ReplyIntent | null;
  onReplyCancel?: () => void;
  onReplySent?: (intent: ReplyIntent) => void;
}) {
  // One client id per logical envelope: an exact retry after a failed
  // attempt reuses it (one DM, not two); any change to the submitted
  // body, refs or attachments mints a new id. The id lives in a module
  // map, so a draft→row remount of this composer keeps the same id.
  const t = useTranslate();
  const [notice, setNotice] = useState<UiNotice | null>(null);
  // A contextual reply owns its own composer scope (sender uid + original
  // message id): the plain DM draft is untouched, and a parked or
  // in-flight reply can never migrate into another conversation.
  const scope = reply ? replyScope(reply) : `threads:${alias}`;
  return (
    <ThreadComposerFrame
      showModes={false}
      allowAsk={false}
      helper={t(dmExpectation(agent))}
      notice={notice ? displayUiNotice(notice, t) : null}
    >
      {reply && onReplyCancel && <ReplyStrip reply={reply} onCancel={onReplyCancel} />}
      <Composer
        density="full"
        block={writeBlock}
        storeKey={scope}
        onSend={async ({ body, refs, attachments }) => {
          // A contextual reply sends the typed text plus the bounded quote
          // as ordinary message text — context, never a routing field.
          const text = reply
            ? contextualReplyText(body.trim(), { id: reply.messageId, body: reply.body })
            : body;
          const key = JSON.stringify({
            alias,
            body: text,
            refs,
            attachments: (attachments ?? []).map((a) => ({ id: a.id })),
            reply: reply?.messageId ?? null,
          });
          const id = envelopeId(scope, key);
          try {
            await withPrivateOperation(async (op) => {
              // The captured sender uid pins the recipient on every attempt
              // — plain sends carry no constraint.
              await api.threadSend(alias, text, id, refs, undefined, undefined, attachments, op, undefined, reply?.senderUid);
              op.assertCurrent();
              envelopeIds.delete(scope);
              onSent();
              // Only a contextual send completes a reply, and only the
              // exact intent this composer submitted — an older in-flight
              // send can never clear a newer reply to another message.
              if (reply) onReplySent?.(reply);
            });
            setNotice(null);
          } catch (e) {
            // A lost response cannot establish whether the server accepted it.
            setNotice({
              key: e instanceof ApiError && e.status >= 400 && e.status < 500
                ? "Send refused. Your draft is kept. "
                : "Delivery uncertain — check history before retrying. Your draft is kept. ",
              detail: e instanceof Error ? e.message : String(e),
            });
            throw e;
          }
        }}
        onNotice={setNotice}
        refocusAfterSend
        attach
        ariaLabel={reply
          ? t("Reply to {alias} as you").replace("{alias}", () => alias)
          : t("Message to {alias}").replace("{alias}", () => alias)}
        placeholder={reply
          ? t("Reply as you to {alias}…").replace("{alias}", () => alias)
          : t("Message {alias}…").replace("{alias}", () => alias)}
        className="card p-2.5 relative"
      />
    </ThreadComposerFrame>
  );
}

/** CAD-1591: the contextual reply banner above a DM composer. It names the
 *  operator-authored reply explicitly ("Replying as you"), shows the
 *  original message's id, time and a bounded excerpt, and links back to
 *  the pair conversation it came from. The quote travels inside the sent
 *  body as ordinary text — it is context, never a routing field. Cancel
 *  drops the scoped reply draft and the context. */
function ReplyStrip({ reply, onCancel }: { reply: ReplyIntent; onCancel: () => void }) {
  const t = useTranslate();
  return (
    <div className="threads-replyctx">
      <div className="threads-replyctx-head">
        <strong>
          {t("Replying as you to {alias}").replace("{alias}", () => reply.alias)}
        </strong>
        <Button variant="ghost" size="sm" onClick={onCancel}>
          {t("Cancel reply")}
        </Button>
      </div>
      <blockquote className="threads-replyctx-quote">
        {boundedQuote(reply.body)}
      </blockquote>
      <div className="threads-replyctx-meta">
        <span className="threads-ref">
          {t("{sender} · message {id} · {at}")
            .replace("{sender}", () => reply.sender)
            .replace("{id}", () => reply.messageId)
            .replace("{at}", () => fmtTime(reply.created))}
        </span>
        <Link href={reply.backHref} className="threads-ref">{reply.conversationTitle}</Link>
      </div>
      <p className="threads-note">
        {reply.sent
          ? t("Reply queued — the context stays until you cancel this reply.")
          : t("Your message and this quote go to {alias} — nothing is sent as an agent.")
              .replace("{alias}", () => reply.alias)}
      </p>
    </div>
  );
}


/** The DM's recipient context strip: the live roster's avatar, lifecycle
 *  badge and first active task as the recorded work context. An agent
 *  absent from a loaded roster — removed or otherwise unregistered —
 *  says so; while the roster is still loading nothing is claimed. */
function DmContext({
  alias,
  agents,
  issueProjects,
}: {
  alias: string;
  /** The live roster; null while it loads. */
  agents: Agent[] | null;
  issueProjects: IssueProjects;
}) {
  const t = useTranslate();
  const agent = agents?.find((a) => a.alias === alias);
  const badge = agent ? lifecycleBadge(agent, t) : null;
  const task = agent ? activeTasks(agent)[0] : undefined;
  const issueProject = task?.issue ? issueProjects.get(task.issue) : undefined;
  return (
    <div className="threads-recipient">
      {agent ? (
        <AgentAvatar
          slug={lookFor(agent.alias)}
          active={lifecycleOf(agent) === "active"}
          still={lifecycleOf(agent) !== "active"}
          size={26}
        />
      ) : (
        <span aria-hidden className="threads-avatar">{initialOf(alias)}</span>
      )}
      <span className="threads-recipient-line">
        <strong>{t("To {alias}").replace("{alias}", () => alias)}</strong>
        {badge && (
          <span className={`stateb tone-${badge.tone}`}>
            <i aria-hidden="true" />
            {badge.label}
          </span>
        )}
        {!agent && (
          <span className="threads-ref">
            {agents !== null
              ? t("Not in the live roster — removed or unavailable")
              : t("Loading roster…")}
          </span>
        )}
      </span>
      <span className="threads-recipient-work">
        {task ? (
          <>
            {task.issue ? <IssueRefLink id={task.issue} project={issueProject} /> : null}
            <span className="threads-ref">{task.title ?? task.task}</span>
          </>
        ) : agent ? (
          <span className="threads-ref">{t("No recorded work context")}</span>
        ) : null}
      </span>
    </div>
  );
}
/** Agent-to-agent conversations have no composer. The honest generic
 *  action opens a plain direct message to one chosen participant — no
 *  reply context, no quote. Contextual replies live on each transcript
 *  message ("Reply as you"), pinned to that message's recorded sender. */
function ReplyBar({
  row,
  openDm,
  writeBlock,
}: {
  row: ConversationRow;
  openDm: (alias: string) => void;
  writeBlock: string | null;
}) {
  const t = useTranslate();
  const agents = row.participants.filter((p) => p.kind === "agent" && !p.removed && p.alias);
  return (
    <div className="threads-reply">
      <span>{t("Agent conversation · read only.")}</span>
      {agents.map((p) => (
        <Button
          key={p.uid ?? p.alias ?? "agent"}
          variant="secondary"
          size="sm"
          disabled={writeBlock !== null}
          title={writeBlock ?? undefined}
          onClick={() => openDm(p.alias as string)}
        >
          {t("Message {alias}").replace("{alias}", () => p.alias as string)}
        </Button>
      ))}
    </div>
  );
}

/** New thread: choose a live agent and open its You ↔ agent conversation. */
function NewThread({ agents, current, onOpen, onCancel, writeBlock }: {
  agents: string[];
  current: string | null;
  onOpen: (alias: string) => void;
  onCancel: () => void;
  writeBlock: string | null;
}) {
  const [alias, setAlias] = useState("");
  const id = useId();
  const t = useTranslate();
  return (
    <form noValidate className="threads-create-form" aria-label={t("New thread")} onSubmit={(event) => {
      event.preventDefault();
      if (writeBlock === null && agents.includes(alias)) onOpen(alias);
    }}>
      <div className="threads-create-body">
        <p className="threads-note">{t("Start a focused thread with a current agent.")}</p>
        <div className="threads-form-field">
          <label className="threads-field-label" htmlFor={id}>{t("Agent for new thread")}</label>
          <Select id={id} full searchable value={alias} onChange={setAlias}
            options={agents.map((agent) => ({ value: agent, label: agent }))}
            placeholder={agents.length === 0 ? t("No live agents") : t("Choose an agent")}
            disabled={writeBlock !== null} />
        </div>
        {current && <p className="threads-note">{t("Draft with {alias}").replace("{alias}", () => current)}</p>}
        {writeBlock && <p className="threads-note" role="status">{writeBlock}</p>}
      </div>
      <div className="threads-create-footer"><span className="threads-note">{t("No message is sent until you write one.")}</span>
        <div><Button variant="secondary" onClick={onCancel}>{t("Cancel")}</Button>
          <Button variant="primary" type="submit" disabled={writeBlock !== null || !agents.includes(alias)}>{t("Start thread")}</Button></div>
      </div>
    </form>
  );
}

/** A local draft You ↔ agent conversation. Nothing exists on the server until
 *  the first valid send; the empty thread read creates nothing. The send
 *  creates the thread, and the list then offers its canonical row. */
function DraftDm({
  alias,
  writeBlock,
  threadsTick,
  liveStamp,
  issueProjects,
  agents,
  onBack,
  onSent,
  reply,
  onReplyCancel,
  onReplySent,
}: {
  alias: string;
  writeBlock: string | null;
  threadsTick: number;
  liveStamp: unknown;
  issueProjects: IssueProjects;
  /** The live roster; null while it loads. */
  agents: Agent[] | null;
  onBack?: () => void;
  onSent: () => void;
  /** The contextual reply this draft view is carrying, else null. */
  reply: ReplyIntent | null;
  onReplyCancel: () => void;
  onReplySent: (intent: ReplyIntent) => void;
}) {
  const [entries, setEntries] = useState<ThreadEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [withheld, setWithheld] = useState<string | null>(null);
  const t = useTranslate();
  useEffect(() => {
    setEntries(null);
    setWithheld(null);
    setError(null);
  }, [alias]);
  useEffect(() => {
    let live = true;
    // No `conversation` selector: the home read of an alias with no thread is empty.
    api
      .thread(alias, { tail: true, limit: 50 })
      .then((p) => {
        if (!live) return;
        setError(null);
        const status = pageCloudWithheld(p);
        setWithheld(status);
        setEntries(threadEntries(p.entries).filter((entry) => status === null || !isCloudEntry(entry)));
      })
      .catch((e: unknown) => {
        if (live) setError(e instanceof ApiError ? e.message : String(e));
      });
    return () => {
      live = false;
    };
  }, [alias, threadsTick, liveStamp]);
  return (
    <div className="threads-timeline">
      <header className="threads-head">
        <ChannelsBackButton onBack={onBack} />
        <div className="threads-kicker">{t(KIND_LABEL.operator)}</div>
        <h2>{t("You ↔ {alias}").replace("{alias}", () => alias)}</h2>
      </header>
      <DmContext alias={alias} agents={agents} issueProjects={issueProjects} />
      <div className="threads-messages" aria-live="polite">
        {withheld !== null && (
          <p className="threads-note" role="status">{t("Cloud content unavailable")}</p>
        )}
        {error ? (
          <p className="threads-note" role="status">This conversation could not load: {error}</p>
        ) : entries === null ? (
          <p className="threads-note">Loading…</p>
        ) : (
          <>
            {entries.map((e) => <EntryRow key={e.seq} entry={e} issueProjects={issueProjects} />)}
            {withheld === null && entries.length === 0 && <p className="threads-note">{t("No messages yet. Sending starts the thread.")}</p>}
          </>
        )}
      </div>
      <OperatorComposer
        alias={alias}
        agent={agents?.find((a) => a.alias === alias)}
        writeBlock={writeBlock}
        onSent={onSent}
        reply={reply}
        onReplyCancel={onReplyCancel}
        onReplySent={onReplySent}
      />
    </div>
  );
}

/** Live members of a group: current subscribers, not removed. */
function liveMembers(row: ConversationRow): Participant[] {
  return row.participants.filter((p) => p.kind === "agent" && !p.removed && p.alias);
}

/** Logical-envelope identity for a group send: the group composer forwards
 *  no refs or attachments, so the key is the mode, the target and the body.
 *  Same key → same client id on retry; a change mints a new id. */
function groupEnvelopeKey(mode: "post" | "ask", target: string, body: string): string {
  return JSON.stringify({ mode, target: mode === "ask" ? target : "", body: body.trim() });
}

/** Group posts notify; Ask agent sends one request to one selected member. */
function GroupComposer({
  row,
  writeBlock,
  onSent,
}: {
  row: ConversationRow;
  writeBlock: string | null;
  onSent: () => void;
}) {
  const [mode, setMode] = useState<"post" | "ask">("post");
  const members = liveMembers(row);
  const [target, setTarget] = useState("");
  const t = useTranslate();
  const [notice, setNotice] = useState<UiNotice | null>(null);
  const noMembers = members.length === 0;
  const askBlocked = mode === "ask" && (noMembers || !members.some((m) => m.alias === target));

  return (
    <ThreadComposerFrame
      modeLabel={t("Group message type")}
      allowAsk
      mode={mode}
      onMode={setMode}
      targetLabel={t("Member to ask")}
      target={target}
      onTarget={setTarget}
      targetOptions={members.map((m) => ({ id: m.alias as string, label: m.alias as string }))}
      targetPlaceholder={noMembers ? t("No current members") : t("Choose a member")}
      helper={mode === "post"
        ? t("A post notifies members. It does not start agents.")
        : t("One request, to the member you choose. Nothing else is sent.")}
      notice={notice ? displayUiNotice(notice, t) : null}
    >
      <Composer
        density="full"
        block={writeBlock !== null ? writeBlock : askBlocked ? "Choose a current member to ask" : null}
        storeKey={`threads-group:${row.id}`}
        onSend={async ({ body }) => {
          const scope = `threads-group:${row.id}`;
          const id = envelopeId(scope, groupEnvelopeKey(mode, target, body));
          try {
            if (mode === "ask") {
              await requestFromTopic(row.id, target, body, id);
            } else {
              await postToTopic(row.id, body, id);
            }
            envelopeIds.delete(scope);
            setNotice(null);
            onSent();
          } catch (e) {
            // The draft stays for an explicit same-id retry; say why it failed.
            setNotice(e instanceof Error ? e.message : String(e));
            throw e;
          }
        }}
        onNotice={setNotice}
        refocusAfterSend
        ariaLabel={mode === "post" ? t("Post to group") : t("Ask one member")}
        placeholder={mode === "post" ? t("Post to the group…") : t("Ask one member…")}
        className="card p-2.5 relative"
      />
    </ThreadComposerFrame>
  );
}

/** The participants rail / Context body: the single roster. */
function ContextPanel({
  row,
  writeBlock,
  onChanged,
  roster,
  issueProjects,
  outputRead,
  composerKey,
  onBeforeOpen,
  onArtifactOpen,
}: {
  row: ConversationRow;
  writeBlock: string | null;
  onChanged: () => void;
  roster: RosterRead;
  issueProjects: IssueProjects;
  outputRead: OutputRead;
  composerKey: string | null;
  onBeforeOpen?: () => void;
  onArtifactOpen?: () => void;
}) {
  const t = useTranslate();
  const [error, setError] = useState<string | null>(null);
  const [alias, setAlias] = useState("");
  const [memberFilter, setMemberFilter] = useState("");
  const [pendingRemove, setPendingRemove] = useState<string | null>(null);
  const [removing, setRemoving] = useState(false);
  const [removeError, setRemoveError] = useState<string | null>(null);
  const isGroup = row.kind === "group";
  const act = async (fn: () => Promise<unknown>) => {
    setError(null);
    try {
      await fn();
      onChanged();
    } catch (e) {
      setError(e instanceof ApiError ? e.message : String(e));
    }
  };
  const confirmRemove = async () => {
    if (!pendingRemove) return;
    setRemoving(true);
    setRemoveError(null);
    try {
      await changeSubscriber(row.id, "unsubscribe", pendingRemove);
      setPendingRemove(null);
      onChanged();
    } catch (e) {
      setRemoveError(e instanceof ApiError ? e.message : String(e));
    } finally {
      setRemoving(false);
    }
  };
  const activeCount = row.participants.filter((p) => !p.removed).length;
  const query = memberFilter.trim().toLowerCase();
  const visibleParticipants = query === ""
    ? row.participants
    : row.participants.filter((p) => participantLabel(p, t).toLowerCase().includes(query));
  const subscribedAliases = new Set(
    row.participants
      .filter((p) => !p.removed && p.alias)
      .map((p) => p.alias as string),
  );
  const addableAgents = roster.status === "ready"
    ? (roster.agents ?? [])
        .filter((a) => isShareableAgent(a) && !subscribedAliases.has(a.alias))
        .map((a) => ({ value: a.alias, label: `@${a.alias}` }))
    : [];

  return (
    <div className="threads-context-body">
      <div className="threads-context-heading">
        <h3 className="threads-context-title">{t("Participants")}</h3>
        <span className="threads-context-count">{activeCount}</span>
      </div>
      {row.participants.length >= 5 && (
        <div className="threads-member-filter-wrap">
          <input
            type="search"
            className="field threads-member-filter"
            value={memberFilter}
            onChange={(e) => setMemberFilter(e.target.value)}
            placeholder={t("Filter members…")}
            aria-label={t("Filter members")}
          />
        </div>
      )}
      <ul className="threads-roster">
        {visibleParticipants.map((p) => (
          <li key={p.uid ?? p.alias ?? p.kind} data-kind={p.kind} data-removed={p.removed || undefined}>
            <span className="threads-person">
              <span aria-hidden className="threads-avatar" data-kind={p.kind}>{initialOf(participantLabel(p, t))}</span>
              <span>{participantLabel(p, t)}</span>
            </span>
            {isGroup && p.kind === "agent" && p.alias && !p.removed && (
              <Button
                variant="ghost"
                size="sm"
                disabled={writeBlock !== null}
                onClick={() => {
                  setRemoveError(null);
                  setPendingRemove(p.alias as string);
                }}
              >
                {t("Remove")}
              </Button>
            )}
          </li>
        ))}
        {visibleParticipants.length === 0 && query !== "" && (
          <li className="threads-note">{t("No members match “{query}”.").replace("{query}", memberFilter.trim())}</li>
        )}
      </ul>
      {isGroup && (
        <form noValidate
          className="threads-add"
          onSubmit={(e) => {
            e.preventDefault();
            const value = alias.trim();
            if (!value) return;
            void act(async () => {
              await changeSubscriber(row.id, "subscribe", value);
              setAlias("");
            });
          }}
        >
          <div className="threads-form-field">
            <span className="threads-field-label">{t("Add an agent")}</span>
            <Select
              full
              searchable
              size="sm"
              value={alias}
              onChange={setAlias}
              disabled={writeBlock !== null || addableAgents.length === 0}
              placeholder={
                roster.status === "loading"
                  ? t("Loading agents…")
                  : addableAgents.length === 0
                    ? t("No agents available")
                    : t("Choose an agent")
              }
              aria-label={t("Add an agent")}
              options={addableAgents}
            />
          </div>
          <Button variant="secondary" size="sm" type="submit" disabled={writeBlock !== null || alias.trim() === ""}>{t("Add")}</Button>
        </form>
      )}
      {error && <p className="threads-note" role="status">{error}</p>}
      <WorkContext
        assignees={conversationAssignees(row)}
        roster={roster}
        issueProjects={issueProjects}
        read={outputRead}
        composerKey={composerKey}
        conversationId={row.id}
        onBeforeOpen={onBeforeOpen}
        onArtifactOpen={onArtifactOpen}
      />
      <p className="threads-note">{t("Workspace access applies. Linking work does not grant access.")}</p>
      {pendingRemove && (
        <ConfirmDialog
          title={t("Remove agent")}
          role="alertdialog"
          initialFocus="cancel"
          body={
            <div className="threads-remove-card">
              <div className="threads-remove-target">
                <span aria-hidden className="threads-avatar" data-kind="agent">
                  {pendingRemove.trim().charAt(0).toUpperCase() || "?"}
                </span>
                <span className="threads-remove-target-copy">
                  <strong>@{pendingRemove}</strong>
                  <span className="threads-remove-role">{t("Shared agent")}</span>
                </span>
              </div>
              <p className="m-0">
                {t("Remove @{name} from this channel? They will stop receiving messages here.").replace(
                  "{name}",
                  pendingRemove,
                )}
              </p>
            </div>
          }
          confirmLabel={t(removing ? "Removing…" : "Remove")}
          confirmVariant="danger"
          pending={removing}
          error={removeError}
          onConfirm={() => void confirmRemove()}
          onCancel={() => {
            if (!removing) {
              setPendingRemove(null);
              setRemoveError(null);
            }
          }}
        />
      )}
    </div>
  );
}

/** Operator creates a `fleet:` or `project:` topic (the CAD-810 allowlist). */
function NewGroup({ writeBlock, onCreated, onCancel, onBusy }: {
  writeBlock: string | null;
  onCreated: (id: string) => void;
  onCancel: () => void;
  onBusy: (busy: boolean) => void;
}) {
  const t = useTranslate();
  const id = useId();
  const [type, setType] = useState<"fleet" | "project">("project");
  const [source, setSource] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  return (
    <form noValidate className="threads-create-form" onSubmit={(event) => {
      event.preventDefault();
      if (pending || writeBlock !== null || source.trim() === "") return;
      setError(null);
      setPending(true);
      onBusy(true);
      void createTopic({ type, source: source.trim() })
        .then((out) => onCreated(out.topic))
        .catch((failure: unknown) => setError(failure instanceof Error ? failure.message : String(failure)))
        .finally(() => { setPending(false); onBusy(false); });
    }}>
      <div className="threads-create-body">
        <p className="threads-note">{t("Keep agent coordination connected to an existing project or fleet.")}</p>
        <div className="threads-form-field">
          <label className="threads-field-label" htmlFor={`${id}-scope`}>{t("Group scope")}</label>
          <Select id={`${id}-scope`} full value={type} disabled={pending || writeBlock !== null}
            onChange={(value) => { if (value === "project" || value === "fleet") setType(value); }}
            options={[{ value: "project", label: t("Project") }, { value: "fleet", label: t("Fleet") }]} />
        </div>
        <label className="threads-form-field" htmlFor={`${id}-source`}>
          <span className="threads-field-label">{type === "project" ? t("Project key") : t("Fleet name")}</span>
          <input className="field" id={`${id}-source`} value={source} disabled={pending || writeBlock !== null}
            onChange={(event) => setSource(event.target.value)} placeholder={type === "project" ? t("e.g. cadence") : t("Enter an existing fleet name")} />
        </label>
        {writeBlock && <p className="threads-note" role="status">{writeBlock}</p>}
        {error && <p className="threads-create-error" role="alert">{error}</p>}
      </div>
      <div className="threads-create-footer"><span className="threads-note">{t("Workspace access still applies.")}</span>
        <div><Button variant="secondary" onClick={onCancel} disabled={pending}>{t("Cancel")}</Button>
          <Button variant="primary" type="submit" disabled={pending || writeBlock !== null || source.trim() === ""}>{pending ? t("Creating…") : t("Create conversation")}</Button></div>
      </div>
    </form>
  );
}
