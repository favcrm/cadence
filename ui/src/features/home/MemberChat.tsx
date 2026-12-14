import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { api, ApiError } from "../../lib/api";
import { resources } from "../../lib/resources";
import { useQuery, useResource } from "../../lib/useResource";
import { buildMentionCandidates } from "../mentions/candidates";
import { useWorkspaceTeammates } from "../mentions/useWorkspacePeople";
import { useTranslate } from "../../lib/locale";
import { onThreadReload } from "../../lib/masterChanged";
import { displayUiNotice } from "../../lib/uiNotice";
import { subscribeSse } from "../../lib/sse";
import type { MasterState, ThreadRef } from "../../lib/types";
import type { HostedTemplateList, HostedTemplateRail } from "../templates/HostedTemplateReview";
import AssistantComposer from "../app-shell/chat/AssistantComposer";
import { useAssistantModelState } from "../app-shell/chat/assistantModelState";
import type { AttachDestination } from "../app-shell/chat/attach";
import { composerDraftState, requestComposerFocus, setComposerDraft } from "../app-shell/chat/composerStore";
import Conversation from "../app-shell/chat/Conversation";
import { appendComposerDraft } from "./composerFill";
import ConversationIdCopy from "./ConversationIdCopy";
import { jumpLabel } from "./dock";
import { fmtCommandResult, helpSummary, SLASH_COMMANDS, WIKI_COMMAND } from "./master";
import NeedsRail, { type DocumentFollowUpState } from "./NeedsRail";
import { conversationDecisions, homeDecisions } from "../decisions/useDecisions";
import ConversationDecisions from "../app-shell/chat/ConversationDecisions";
import { StagedSourceContext } from "../../ui/StagedChip";
import { AttachmentNamesContext } from "./TurnRichCards";
import { PrivateRemindersContext, reminderDeliveryVersions } from "./ReminderCard";
import { PdfPageTarget } from "./PdfPageAction";
import { attachmentNames } from "./turnCards";
import { useChatAutoScroll } from "./useChatAutoScroll";
import { useDockHeight } from "./useDockHeight";
import {
  applyMemberEarlier,
  fetchMemberEarlier,
  memberHistory,
  memberThreadStore,
  memberWrite,
  sendToAssistant,
} from "./memberThread";
import { SurfaceSenderContext } from "./send";
import { AgentSurfaceScopeContext, useAgentSurfaceScope } from "./surfaceCanvas";
import { StreamBanner, ThreadTurn } from "./ThreadView";
import {
  inFlightTurnKey,
  itemMessage,
  lastSeq,
  newMessageId,
  threadItems,
  visibleWindow,
  WINDOW,
  type PendingAttachment,
} from "./thread";
import { ImageConversation } from "../canvas/imageConversation";
import { openWikiView } from "../canvas/canvasStore";
import { useCanvasFeed } from "../canvas/feed";
import { BrowserCard, BrowserHeaderToggle } from "../canvas/BrowserPanel";
import { useBrowserFeed } from "../canvas/browserStore";
import { IconCaret } from "../../ui/icons";
import {
  AssistantAboutButton,
  AssistantActorProvider,
  AssistantBootstrapCard,
  AssistantFace,
  postPersonalProfile,
  toPersonalStage1Mutation,
  toPersonalUpdateMutation,
  type AssistantActorValue,
  type PersonalProfileSaveChange,
  type PersonalProfileSaveResult,
} from "../assistant/AssistantIdentity";
import {
  displayName,
  messageLabel,
  messagePlaceholder,
  personalAssistantProfileHref,
  readPersonalIdentity,
  type AvatarLook,
  type IdentityRead,
  type PersonalProfileMutation,
  type PersonalProfileOutcome,
} from "../assistant/identity";

/**
 * CAD-1485: the member's own private-assistant chat, rendered inside the
 * existing Home screen in place of the Master workspace. The public
 * session cookie is the only credential; the board mints and verifies
 * the assistant envelope server-side, so this component holds no member
 * authority, no envelope and no signed SSO fragment — just the `sub`
 * and session the verified session already carries.
 *
 * History stays on the member's paged route. The bound conversation's
 * stream reports activity, not transcript content. Sends land an optimistic
 * row reconciled by `message` id. The store keys on the session-scoped
 * `scope`, so a member switch and a re-login never cross, and the Master
 * draft is never reused.
 * `key={scope}` on this component remounts it on any scope change, so
 * no local state, follow ref or scroll position leaks across.
 */
/** The private surface's one state read: binding alias, conversation,
 *  bootstrap phase and the committed identity projection. */
interface MemberSurface {
  ok: boolean;
  bootstrap: string | null;
  conversation: string | null;
  alias: string;
  identity: IdentityRead;
}

interface MemberLiveTurn {
  conversation: string;
  message: string | null;
  sendMessage?: string;
  state: "working" | "reconnecting" | "stopped";
}

const LOADING_IDENTITY: IdentityRead = { state: "loading" };


export default function MemberChat({
  scope,
  viewerSub = null,
  readOnly,
  supportWorkspaceId,
  onOpenIssue,
  decisions = false,
  documentFollowUps,
  wikiEnabled = false,
  templateRail,
  templateCount,
  templateList,
  streamHealthy = false,
  deepLinkActionId = null,
  onClearDeepLinkAction,
  onToast,
}: {
  /** The session-scoped store/draft key — `${sessionId}:${sub}`. */
  scope: string;
  viewerSub?: string | null;
  readOnly: boolean;
  supportWorkspaceId?: string;
  onOpenIssue: (id: string) => void;
  decisions?: boolean;
  documentFollowUps?: DocumentFollowUpState;
  wikiEnabled?: boolean;
  templateRail?: HostedTemplateRail;
  templateCount?: number;
  templateList?: HostedTemplateList;
  streamHealthy?: boolean;
  deepLinkActionId?: string | null;
  onClearDeepLinkAction?: () => void;
  onToast?: (msg: string) => void;
}) {
  const t = useTranslate();
  const roster = useQuery(resources.agents);
  const teammates = useWorkspaceTeammates(true, viewerSub);
  const store = memberThreadStore(scope);
  const thread = useResource(store);
  // The member scope is never named in stream-resource invalidations
  // (`memberThread` is not in RESOURCE_NAMES) and `useResource` only
  // subscribes — so nothing else starts the first `loadThread`. This
  // mount revalidate is the same stale-while-revalidate entry the
  // Master thread's `useQuery` uses; without it the store stays
  // `loading` forever and no history truth can ever record.
  useEffect(() => {
    void store.revalidate();
  }, [store]);
  const [surface, setSurface] = useState<MemberSurface | null>(null);
  const [activityFeed, setActivityFeed] = useState<{ revision: number; turn: MemberLiveTurn | null }>({
    revision: 0,
    turn: null,
  });
  const { revision: feedRevision, turn: liveTurn } = activityFeed;
  const retryActivity = useRef<(() => void) | null>(null);
  const resumeActivity = useRef<{ conversation: string; after: string } | null>(null);
  const [pendingLook, setPendingLook] = useState<AvatarLook | null>(null);
  const alive = useRef(true);
  const identityGate = useRef<{ inflight: boolean; again: boolean; timer: number | null }>({
    inflight: false,
    again: false,
    timer: null,
  });
  const loadSurfaceRef = useRef<() => void>(() => {});
  const [limit, setLimit] = useState(WINDOW);
  const [loadingEarlier, setLoadingEarlier] = useState(false);
  const [sendNote, setSendNote] = useState<string | null>(null);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const contentRef = useRef<HTMLDivElement | null>(null);
  const liveAfter = useRef<number | null>(null);

  const items = useMemo(() => threadItems(thread.data), [thread.data]);
  // Keep the history position the member had revealed even if the reload
  // also appends messages that would otherwise push an older card off-screen.
  const reloadWindow = useRef<{ scope: string; hidden: number } | null>(null);
  useEffect(
    () =>
      onThreadReload(() => {
        const data = store.get().data;
        if (data) {
          if (reloadWindow.current?.scope !== scope)
            reloadWindow.current = { scope, hidden: Math.max(0, threadItems(data).length - limit) };
          memberWrite(store, (cur) => ({ ...cur!, tailReload: true }));
        }
        void store.invalidate();
      }),
    [limit, scope, store],
  );
  useLayoutEffect(() => {
    const window = reloadWindow.current;
    if (window?.scope !== scope || !thread.data || thread.data.tailReload) return;
    reloadWindow.current = null;
    const keep = items.length - window.hidden;
    setLimit((current) => Math.max(current, keep));
  }, [items.length, scope, thread.data]);
  // History truth is carried in the member payload (round 3): a
  // `Resource.write` stamps ok/error=null/asOf on every optimistic
  // mutation, so `data !== null`/`status` can never prove a read
  // succeeded. `memberHistory` reads the payload's loader-stamped
  // `history` metadata plus the Resource's own retained `error` — a
  // genuine accepted refresh is the only thing that flips `loaded`.
  const history = memberHistory(thread);
  const loaded = history.loaded;
  // The seq watermark for the enter animation: set before the first loaded
  // render paints its rows, so history stays still. A later first message in
  // an empty thread still rises in.
  if (liveAfter.current === null && loaded) {
    liveAfter.current = lastSeq(thread.data) ?? 0;
  }
  const moreBefore = thread.data?.moreBefore === true;

  // The assistant's surface state — the bound conversation, whether
  // BOOTSTRAP onboarding is still pending, the stable alias and the
  // committed identity. One read at a time: a scheduled refresh waits
  // behind an in-flight read instead of racing it, and this component is
  // keyed by scope, so an answer from another session/user cannot land.
  const loadSurface = useCallback(() => {
    const gate = identityGate.current;
    if (gate.inflight) {
      gate.again = true;
      return;
    }
    gate.inflight = true;
    api
      .memberAssistState()
      .then((next) => {
        if (!alive.current) return;
        const identity = readPersonalIdentity(next);
        setSurface({
          ok: true,
          bootstrap: next.assistant.bootstrap_state ?? null,
          conversation: next.conversation_id,
          alias: next.assistant.alias,
          identity,
        });
        // The picker's request clears only when the committed identity
        // actually carries the chosen look.
        setPendingLook((requested) =>
          requested !== null && identity.state === "ready" && identity.identity.look === requested
            ? null
            : requested,
        );
      })
      .catch(() => {
        if (!alive.current) return;
        setSurface((prev) =>
          prev === null
            ? { ok: false, bootstrap: null, conversation: null, alias: "", identity: { state: "unavailable" } }
            : { ...prev, ok: false, identity: { state: "unavailable" } },
        );
      })
      .finally(() => {
        gate.inflight = false;
        if (gate.again && alive.current) {
          gate.again = false;
          loadSurfaceRef.current();
        }
      });
  }, []);
  loadSurfaceRef.current = loadSurface;

  const scheduleSurface = useCallback((delay = 0) => {
    const gate = identityGate.current;
    if (gate.timer !== null) window.clearTimeout(gate.timer);
    gate.timer = window.setTimeout(() => {
      gate.timer = null;
      loadSurfaceRef.current();
    }, delay);
  }, []);

  useEffect(() => {
    alive.current = true;
    scheduleSurface(0);
    return () => {
      alive.current = false;
      const gate = identityGate.current;
      if (gate.timer !== null) window.clearTimeout(gate.timer);
      gate.timer = null;
      gate.again = false;
    };
  }, [scheduleSurface]);

  // Accepted history activity — a reply or completed turn landed — is
  // when a committed profile change can become visible. Refresh then,
  // coalesced behind the single-flight read; no second interval starts.
  const identitySeq = lastSeq(thread.data);
  const seenIdentitySeq = useRef<number | null | undefined>(undefined);
  useEffect(() => {
    if (!loaded) return;
    if (seenIdentitySeq.current === undefined) {
      seenIdentitySeq.current = identitySeq;
      return;
    }
    if (identitySeq !== null && identitySeq !== seenIdentitySeq.current) {
      seenIdentitySeq.current = identitySeq;
      scheduleSurface(600);
    }
  }, [loaded, identitySeq, scheduleSurface]);

  // Paged history is authoritative even if the private stream is unavailable.
  useEffect(() => {
    if (!loaded) return;
    const timer = setInterval(() => void store.refresh(), 6000);
    return () => clearInterval(timer);
  }, [loaded, store]);

  // CAD-2103: this surface does not feed the canvas by itself, so the
  // assistant's conversation (the same id the image provider below uses) is
  // wired to the canvas and the Browser tab explicitly.
  const conversationId = surface?.conversation ?? null;
  const available = surface?.ok === true;
  const requestedViews = useRef<{ conversation: string; turns: Set<string> } | null>(null);
  const rememberViewRequest = useCallback((message: string) => {
    if (!conversationId) return;
    const current = requestedViews.current;
    if (current?.conversation === conversationId) {
      current.turns.add(message);
    } else {
      requestedViews.current = { conversation: conversationId, turns: new Set([message]) };
    }
  }, [conversationId]);
  const agentSurfaceScope = useAgentSurfaceScope(
    available && loaded && thread.data?.conversation === conversationId && thread.data?.cloudWithheld == null ? conversationId : null,
    true,
  );
  // Member Home has no workspace approval rail. Its private reminders still
  // use the chat's decision drawer, scoped to the server-proven conversation.
  const reminders = useMemo(
    () => !decisions && !readOnly && available && conversationId
      ? conversationDecisions(conversationId, "reminder_propose")
      : null,
    [available, conversationId, decisions, readOnly],
  );
  const composerKey = `member-assist:${scope}`;
  const {
    state: memberModelState,
    offered: rawMemberCommands,
    canStop: memberCanStop,
    refresh: refreshMemberModelState,
    applyStreamSnapshot: applyMemberStreamSnapshot,
    modelPicker: memberModelPicker,
  } = useAssistantModelState({
    hosted: true,
    conversationId,
    enabled: available,
    scopeKey: scope,
    readOnly,
    requireLoaded: true,
    requireConversation: true,
    excludeCommands: ["new"],
  });
  const memberCommands = useMemo(
    () => (wikiEnabled ? [...rawMemberCommands, WIKI_COMMAND] : rawMemberCommands),
    [rawMemberCommands, wikiEnabled],
  );

  const attachDestination: AttachDestination | undefined =
    !readOnly && conversationId !== null ? { conversation: conversationId } : undefined;
  const canAttach = attachDestination !== undefined;
  const memberAttachmentNames = useMemo(
    () => attachmentNames(thread.data?.entries ?? []),
    [thread.data?.entries],
  );
  useEffect(() => {
    const updateTurn = (update: (turn: MemberLiveTurn | null) => MemberLiveTurn | null) => {
      setActivityFeed((current) => {
        // A retired stream may still have state updates queued in React.
        if (current.revision !== feedRevision) return current;
        const turn = update(current.turn);
        return turn === current.turn ? current : { revision: feedRevision, turn };
      });
    };
    const resume = resumeActivity.current;
    if (resume?.conversation !== conversationId) resumeActivity.current = null;
    updateTurn((turn) => {
      if (turn === null || turn.conversation !== conversationId) return null;
      return !available && turn.state === "working" ? { ...turn, state: "reconnecting" } : turn;
    });
    if (conversationId === null || !available) return;
    // Null names a verified but unnamed turn. Undefined means no verified turn.
    let previous: string | null | undefined;
    const publish = (message?: string | null) => {
      if (previous !== message) {
        previous = message;
        void store.invalidate();
      }
      updateTurn((turn) => {
        if (message === undefined) return null;
        if (turn?.conversation === conversationId && turn.message === message) {
          return turn.state === "working" ? turn : { ...turn, state: "working" };
        }
        return { conversation: conversationId, message, state: "working" };
      });
    };
    const interrupt = (state: "reconnecting" | "stopped") => {
      updateTurn((turn) =>
        turn?.conversation === conversationId && turn.state !== state ? { ...turn, state } : turn,
      );
    };
    const connect = (lastEventId?: string | null) => subscribeSse({
      url: `/api/threads/master/stream?${new URLSearchParams({ conversation: conversationId })}`,
      // Entry ids advance the reconnect cursor, but member history keeps
      // its own opaque cursor. Don't merge entries or subscribe to previews.
      lastEventId,
      events: ["master", "entry"],
      onEvent: ({ type, data }) => {
        if (type !== "master") return;
        try {
          const snapshot = JSON.parse(data) as MasterState | null;
          if (snapshot?.session?.id === conversationId &&
              (!Object.hasOwn(snapshot, "actor_identity") || snapshot.actor_identity?.conversation_id === conversationId)) {
            applyMemberStreamSnapshot(snapshot);
            const turn = snapshot.turn;
            if (turn?.conversation === conversationId && turn.state === "working") {
              publish(typeof turn.message === "string" && turn.message !== "" ? turn.message : null);
            } else {
              publish();
            }
            return;
          }
        } catch {
          // An unusable frame is not evidence that the agent is working.
        }
        // Don't resume on an unusable frame. Keep the notice until a
        // conversation snapshot or the saved result can settle it.
        interrupt("reconnecting");
      },
      onError: (state) => interrupt(state === "stopped" ? "stopped" : "reconnecting"),
    });
    let stream = connect(resumeActivity.current?.after);
    retryActivity.current = () => {
      const after = stream.lastEventId();
      stream.close();
      interrupt("reconnecting");
      stream = connect(after);
    };
    return () => {
      retryActivity.current = null;
      const after = stream.lastEventId();
      if (after !== null) resumeActivity.current = { conversation: conversationId, after };
      stream.close();
    };
  }, [conversationId, store, available, feedRevision, applyMemberStreamSnapshot]);
  // Browser activity still follows the last stored item when the feed is down.
  const tail = [...items].reverse().find((i) => !["system", "artifact", "image", "video", "hire", "share", "context_receipt"].includes(i.type));
  const turnOpen = tail !== undefined && tail.type !== "answer" && !(tail.type === "pending" && tail.pending.state === "failed");
  useBrowserFeed(conversationId, turnOpen, `${lastSeq(thread.data) ?? 0}:${thread.data?.pending?.length ?? 0}`);

  const memberStreaming =
    (liveTurn?.conversation === conversationId && liveTurn.state === "working") ||
    items.some((item) => item.type === "pending" && item.pending.state !== "failed");
  const chatScroll = useChatAutoScroll({
    scrollRef,
    contentRef,
    items,
    resetKey: `${scope}:${conversationId ?? ""}`,
    streaming: memberStreaming,
    layoutKey: limit,
  });

  // Publish `--dock-h` so the narrow-viewport Needs-you button clears the dock.
  const dockRef = useRef<HTMLDivElement | null>(null);
  const memberMentionCandidates = useMemo(
    () =>
      buildMentionCandidates(
        roster.data?.agents,
        teammates,
        "",
        surface?.alias,
        roster.data?.profiles,
      ),
    [roster.data?.agents, roster.data?.profiles, teammates, surface?.alias],
  );
  const noopDockTail = useCallback(() => {}, []);
  useDockHeight(dockRef, scrollRef, noopDockTail);
  const engage = useCallback(() => {
    chatScroll.engage();
  }, [chatScroll]);

  // Reveal held rows first, then continue with the server's opaque
  // backward cursor without changing the forward continuation.
  const onEarlier = useCallback(() => {
    const data = store.get().data;
    if (!data) return;
    const hidden = Math.max(0, threadItems(data).length - limit);
    if (hidden > 0) {
      chatScroll.captureAnchor();
      setLimit((l) => l + WINDOW);
      return;
    }
    const page = fetchMemberEarlier(data);
    if (!page) return;
    setLoadingEarlier(true);
    void page
      .then((older) => {
        chatScroll.captureAnchor();
        memberWrite(store, (s) => applyMemberEarlier(s ?? data, older));
        setLimit((l) => l + WINDOW);
      })
      .catch(() => undefined)
      .finally(() => setLoadingEarlier(false));
  }, [store, limit, chatScroll]);

  const onRetry = useCallback(
    (message: string, text: string, refs?: ThreadRef[], attachments?: PendingAttachment[], conversation?: string) => {
      if (refs?.some((ref) => ref.kind === "surface")) {
        if (readOnly || !available || !conversation || conversation !== conversationId) return;
        rememberViewRequest(message);
        void sendToAssistant(scope, text, message, undefined, attachments, { refs, conversation }).then(() => engage());
      } else {
        rememberViewRequest(message);
        void sendToAssistant(scope, text, message, undefined, attachments).then(() => engage());
      }
    },
    [scope, engage, readOnly, available, conversationId, rememberViewRequest],
  );
  const surfaceSender = useMemo(() => ({
    canSend: !readOnly && available && conversationId !== null && thread.data?.conversation === conversationId,
    draftScope: scope,
    send: (text: string, message: string, ref: ThreadRef) => {
      if (readOnly || !available || !conversationId || store.get().data?.conversation !== conversationId) return;
      rememberViewRequest(message);
      void sendToAssistant(scope, text, message, undefined, undefined, { refs: [ref], conversation: conversationId }).then(() => engage());
    },
  }), [readOnly, available, conversationId, thread.data?.conversation, store, scope, engage, rememberViewRequest]);
  const onDiscard = useCallback(
    (message: string) => memberWrite(store, (s) => ({ ...(s ?? { exists: true, entries: [], pending: [] }), pending: (s?.pending ?? []).filter((p) => p.message !== message) })),
    [store],
  );

  const identity = surface?.identity ?? LOADING_IDENTITY;
  const [resumingBootstrap, setResumingBootstrap] = useState(false);

  const runProfileMutation = useCallback(
    async (req: PersonalProfileMutation): Promise<PersonalProfileOutcome> => {
      const outcome = await postPersonalProfile(req);
      if (outcome.ok) {
        setSurface((prev) => ({
          ok: true,
          bootstrap: outcome.bootstrap,
          conversation: outcome.conversation ?? prev?.conversation ?? null,
          alias: outcome.alias,
          identity: { state: "ready", identity: outcome.identity },
        }));
      } else if (outcome.conflict) {
        scheduleSurface(0);
      }
      return outcome;
    },
    [scheduleSurface],
  );

  const saveProfile = useCallback(
    async (change: PersonalProfileSaveChange): Promise<PersonalProfileSaveResult> => {
      const outcome = await runProfileMutation(toPersonalUpdateMutation(change));
      if (!outcome.ok) return outcome;
      return { ok: true, identity: outcome.identity };
    },
    [runProfileMutation],
  );

  const completeBootstrap = useCallback(
    (input: { expected_revision: number; name?: string; look: AvatarLook }) =>
      runProfileMutation(toPersonalStage1Mutation(input)),
    [runProfileMutation],
  );

  const deferBootstrap = useCallback(
    (expected_revision: number) => runProfileMutation({ expected_revision, action: "defer" }),
    [runProfileMutation],
  );

  const resumeBootstrap = useCallback(async () => {
    if (identity.state !== "ready" || resumingBootstrap) return;
    setResumingBootstrap(true);
    await runProfileMutation({ expected_revision: Number(identity.identity.revision), action: "resume" });
    setResumingBootstrap(false);
  }, [identity, resumingBootstrap, runProfileMutation]);

  // CAD-1817: an avatar pick fallback through the existing private send
  // when a board predates `POST /api/member-assistant/profile`.
  const requestLook = useCallback(
    async (look: AvatarLook) => {
      if (identity.state === "ready" && identity.identity.look === look) return { ok: true };
      try {
        const receipt = await sendToAssistant(scope, `Use the ${look} avatar for yourself.`);
        if (!receipt.ok) return { ok: false, error: receipt.error };
        setPendingLook(look);
        engage();
        scheduleSurface(4000);
        return { ok: true };
      } catch (error) {
        return { ok: false, error: error instanceof Error ? error.message : String(error) };
      }
    },
    [identity, scope, engage, scheduleSurface],
  );

  const actor = useMemo<AssistantActorValue>(
    () => ({
      scope: "personal",
      alias: surface?.alias ?? "",
      read: identity,
      // A read-only board cannot mutate or send, so it offers no editor.
      personal: readOnly ? null : { requestLook, pendingLook, saveProfile },
      workspace: null,
    }),
    [surface?.alias, identity, requestLook, pendingLook, saveProfile, readOnly],
  );

  const { shown, hidden } = useMemo(() => visibleWindow(items, limit), [items, limit]);
  const activity = liveTurn?.conversation === conversationId ? liveTurn : null;
  const followedMessage = activity?.message ?? activity?.sendMessage ?? null;
  const sendIndex = activity === null ? -1 : shown.findLastIndex((item) => {
    if (item.type === "operator") {
      return followedMessage === null
        ? available && activity.state === "working"
        : itemMessage(item) === followedMessage;
    }
    return item.type === "pending" && item.pending.state !== "failed" &&
      activity.message !== null && item.pending.message === activity.message;
  });
  const send = sendIndex < 0 ? null : shown[sendIndex];
  const message = followedMessage ?? (send === null ? null : itemMessage(send));
  // A saved result wins even outside the display window. Legacy untagged
  // results can only settle work when they follow its visible send.
  const replied =
    (message !== null && items.some((item) => item.type === "answer" && item.entry.message === message)) ||
    (sendIndex >= 0 && shown.some((item, index) =>
      index > sendIndex && item.type === "answer" && item.entry.message == null,
    ));
  const activeItem = replied ? null : send;
  const progress = activity?.state === "working" && !available ? "reconnecting" : activity?.state;
  const workingItem = progress === "working" ? activeItem : null;
  const interrupted = activeItem !== null && progress !== "working" ? progress : undefined;
  if (replied && followedMessage !== null) {
    // An unnamed working frame may have described the successor before
    // history reported this reply. Ask the same feed for a fresh snapshot
    // instead of attaching that ambiguous frame to the next stored send.
    const recheck = available && activity?.message === null && activity.state === "working";
    setActivityFeed({ revision: recheck ? feedRevision + 1 : feedRevision, turn: null });
  } else if (workingItem?.type === "operator" && activity?.message === null && activity.sendMessage === undefined && message) {
    // The saved message id survives even when member history renumbers rows.
    setActivityFeed({ revision: feedRevision, turn: { ...activity, sendMessage: message } });
  }
  const running = workingItem === null ? null : itemMessage(workingItem);
  // A requested view can open beside the chat on a wide layout. All
  // other cards, and all narrow layouts, keep the explicit Open action.
  const localViewRequests = requestedViews.current?.conversation === conversationId ? requestedViews.current?.turns : undefined;
  const autoOpenViews = !readOnly && localViewRequests && typeof window !== "undefined" && window.matchMedia?.("(min-width: 1024px)").matches;
  const verifiedCanvasTurn = localViewRequests && !replied && activity?.state === "working" ? activity.message : null;
  useCanvasFeed({ conversation: conversationId, surface: "home", composerKey, items, loaded, running: verifiedCanvasTurn, localViewRequests, wikiEnabled, autoOpen: autoOpenViews ? "views" : false });
  const runningUnnamed = workingItem !== null && running === null;
  const openingItem = workingItem !== null && inFlightTurnKey(shown, running, runningUnnamed) === null
    ? workingItem
    : null;
  // A confirmed-empty greeting only when a real history read succeeded
  // and the last read was clean: a failed first read or a stale refresh
  // is unknown history, never "empty" — the greeting waits for an
  // actual successful refresh, and a pending send/discard cannot
  // produce it.
  const empty = loaded && history.error === undefined && items.length === 0;
  const showBootstrapCard =
    !readOnly &&
    surface?.bootstrap === "pending" &&
    identity.state === "ready" &&
    identity.identity.name === null;
  const agents = roster.data?.agents ?? [];
  const hasLiveAgents = agents.some((a) => a.running > 0);
  const hasRail =
    decisions ||
    documentFollowUps != null ||
    templateRail != null ||
    templateList != null ||
    agents.length > 0 ||
    (roster.data?.feed_items?.length ?? 0) > 0;
  const handledNoRailActionRef = useRef<string | null>(null);
  const rosterSettled = roster.data !== null || roster.status === "failed";
  useEffect(() => {
    if (!deepLinkActionId) {
      handledNoRailActionRef.current = null;
      return;
    }
    if (decisions || hasRail || !rosterSettled || handledNoRailActionRef.current === deepLinkActionId) {
      return;
    }
    handledNoRailActionRef.current = deepLinkActionId;
    onToast?.(t("Staged approvals are not available in this view."));
    onClearDeepLinkAction?.();
  }, [decisions, deepLinkActionId, hasRail, rosterSettled, onClearDeepLinkAction, onToast, t]);
  // The bound private conversation, not the assistant profile roster, owns this shortcut.
  const canOpenReminders = !readOnly && available && !!conversationId;
  const canManageReminders = canOpenReminders && thread.data?.conversation === conversationId;
  const reminderDeliveries = useMemo(
    () => canManageReminders ? reminderDeliveryVersions(thread.data?.entries ?? []) : null,
    [canManageReminders, thread.data?.entries],
  );

  return (
    <AssistantActorProvider actor={actor}>
    <PrivateRemindersContext.Provider value={reminderDeliveries}>
    <PdfPageTarget.Provider value={attachDestination ? { key: composerKey, destination: attachDestination } : null}>
    <StagedSourceContext.Provider value={decisions ? homeDecisions : reminders}>
    <AttachmentNamesContext.Provider value={memberAttachmentNames}>
    <SurfaceSenderContext.Provider value={surfaceSender}>
    <main className={`home-workspace px-4 lg:px-8 pt-5 pb-3 w-full min-w-0 flex-1 min-h-0 grid gap-5 grid-rows-[minmax(0,1fr)] ${
      hasRail ? "rail:grid-cols-[minmax(0,1fr)_minmax(0,24rem)]" : ""
    }`}>
      <section className="min-w-0 flex flex-col min-h-0 gap-4" aria-label={t("assistant thread")}>
        <div className="relative flex-1 min-h-0 flex flex-col" data-chat-panel>
          <div
            className="master-heading assistant-heading pb-2.5 border-b border-ink-700/70"
            data-assistant-identity="personal"
            data-identity-state={identity.state}
          >
            <div className="assistant-heading-text">
              <div className="assistant-heading-name">
                <h1 className="text-section font-semibold text-ink-100" data-assistant-name>
                  <AssistantAboutButton className="assistant-identity-trigger" profileHref={personalAssistantProfileHref(actor.scope, actor.read, roster)}>
                    <AssistantFace size={30} />
                    <span className="assistant-identity-name">{displayName(identity, "personal", t)}</span>
                    <IconCaret size={11} className="assistant-identity-chevron" />
                  </AssistantAboutButton>
                </h1>
                {surface?.ok === false && (
                  <span className="chip bg-warn/10 text-warn">{t("unavailable")}</span>
                )}
                {surface?.bootstrap === "pending" && (
                  <span className="text-micro text-ink-500">{t("first-time setup")}</span>
                )}
              </div>
            </div>
            {canOpenReminders && <a className="lnk text-label" href="/agents/assistant?tab=routines#reminders">{t("Reminders")}</a>}
            <div className="assistant-heading-actions">
              {available && loaded && conversationId && thread.data?.conversation === conversationId && supportWorkspaceId && (
                <ConversationIdCopy key={conversationId} id={conversationId} workspaceId={supportWorkspaceId} supportOnly />
              )}
              {!readOnly && surface?.bootstrap === "deferred" && identity.state === "ready" && (
                <button
                  type="button"
                  className="lnk text-label"
                  disabled={resumingBootstrap}
                  onClick={() => void resumeBootstrap()}
                >
                  {t("Finish setup")}
                </button>
              )}
              <BrowserHeaderToggle />
            </div>
          </div>

          {history.error?.kind === "failed" && (
            <div className="card px-3.5 py-3 mt-3 text-label text-fail break-words" role="alert">
              {t("The thread could not be read —")} {history.error.text}{" "}
              <button className="lnk" onClick={() => void store.refresh()}>{t("Retry")}</button>
            </div>
          )}
          {history.error?.kind === "stale" && (
            <div className="card px-3.5 py-3 mt-3 text-label text-warn break-words" role="alert">
              {t("The latest refresh failed — showing the last history it read.")} {history.error.text}{" "}
              <button className="lnk" onClick={() => void store.refresh()}>{t("Retry")}</button>
            </div>
          )}
          {!loaded && history.error?.kind !== "failed" && (
            <p className="text-label text-ink-500 pt-3">{t("Reading the thread…")}</p>
          )}
          {interrupted && (
            <div className="pt-2">
              <StreamBanner
                progress={interrupted}
                onRetry={() => {
                  if (available) retryActivity.current?.();
                  else loadSurface();
                }}
              />
            </div>
          )}

          <div className="chat-scroll-wrap">
            <div className="chat-scroll min-h-0 flex-1 overflow-y-auto pt-3" ref={scrollRef} onScroll={chatScroll.onScroll} data-chat-scroll>
              <div className="chat-scroll-content" ref={contentRef} data-scroll-content>
                {showBootstrapCard && identity.state === "ready" && (
                  <AssistantBootstrapCard
                    identity={identity.identity}
                    onComplete={completeBootstrap}
                    onDefer={deferBootstrap}
                  />
                )}
                {empty && !showBootstrapCard && (
                  <div className="chat-empty">
                    <p className="text-label text-ink-400">
                      {t("This is your private assistant — say hello to begin.")}
                    </p>
                  </div>
                )}
                {hidden > 0 || moreBefore ? (
                  <div className="flex justify-center">
                    <button className="lnk text-label disabled:opacity-50" disabled={loadingEarlier} onClick={onEarlier}>
                      {loadingEarlier ? t("Loading…") : t("Load earlier messages")}
                    </button>
                  </div>
                ) : null}
                <ImageConversation.Provider value={surface?.conversation ?? null}>
                <AgentSurfaceScopeContext.Provider value={agentSurfaceScope}>
                <Conversation
                  mode={{ kind: "home" }}
                  highlightSkillCommand
                  items={shown}
                  running={running}
                  runningUnnamed={runningUnnamed}
                  activity={(item) => item === openingItem
                    ? { kind: "row", position: "after", node: <ThreadTurn items={[]} running /> }
                    : null}
                  legacyTranscript={!items.some((item) => item.type === "answer")}
                  readOnly={readOnly}
                  liveAfter={liveAfter.current ?? 0}
                  onOpenIssue={onOpenIssue}
                  onRetry={onRetry}
                  onDiscard={onDiscard}
                />
                </AgentSurfaceScopeContext.Provider>
                <BrowserCard />
                </ImageConversation.Provider>
              </div>
            </div>

            {chatScroll.pill.show && (
              <button
                type="button"
                className="newpill"
                onClick={chatScroll.jumpToLatest}
                data-jump-to-latest
                data-kind={chatScroll.pill.kind}
              >
                {chatScroll.pill.kind === "streaming" && <span className="newpill-dot" aria-hidden="true" />}
                <span aria-hidden="true">↓</span>{" "}
                {chatScroll.pill.kind === "unseen"
                  ? jumpLabel(chatScroll.unseen, t)
                  : chatScroll.pill.kind === "streaming"
                    ? t("Generating…")
                    : t("Jump to latest")}
              </button>
            )}
          </div>

          <div className="chatdock" ref={dockRef} data-chat-dock>
            {/* Inside the dock: it is absolutely placed, so a note before it
                would sit behind the composer. */}
            {sendNote !== null && (
              <div className="text-micro text-ink-500 px-1 pb-1" role="status">{sendNote}</div>
            )}
            <AssistantComposer
              density="full"
              storeKey={composerKey}
              preparing={surface === null && !readOnly}
              block={readOnly ? t("The board is read-only.") : null}
              commands={memberCommands}
              onCommand={(name, arg) => {
                if (name === "help") {
                  setSendNote(helpSummary(memberCommands));
                  return arg ? false : undefined;
                }
                if (name === "wiki") {
                  if (!wikiEnabled) {
                    setSendNote(t("This command isn't available in this workspace. `/help` lists what is."));
                    return arg ? false : undefined;
                  }
                  const query = arg.trim();
                  setSendNote(null);
                  openWikiView({
                    mode: "search",
                    query,
                    title: query ? `“${query}”` : t("Wiki search"),
                  });
                  return;
                }
                if (name === "skills") {
                  setSendNote(t("Choose a skill from the /skills menu."));
                  return false;
                }
                if (name === "new") {
                  setSendNote(t("This command isn't available in this workspace. `/help` lists what is."));
                  return arg ? false : undefined;
                }
                const knownSlash = SLASH_COMMANDS.find((c) => c.name === name);
                if (!knownSlash) {
                  setSendNote(t("Unknown command — `/help` lists what is available."));
                  return false;
                }
                const known = memberCommands.find((c) => c.name === name);
                if (!known) {
                  setSendNote(t("This command isn't available in this workspace. `/help` lists what is."));
                  return arg ? false : undefined;
                }
                if (arg && known.arg === undefined) {
                  setSendNote(t("This command takes nothing after its name, so it did not run."));
                  return false;
                }
                if (conversationId === null) {
                  setSendNote(t("Your assistant conversation must be ready before running commands."));
                  return false;
                }
                void api
                  .masterCommand(name, arg || undefined, undefined, undefined, conversationId)
                  .then((r) => {
                    refreshMemberModelState();
                    const formatted = fmtCommandResult(r);
                    setSendNote(formatted.text ?? (formatted.value !== undefined ? JSON.stringify(formatted.value) : t("Done")));
                  })
                  .catch((e: unknown) => {
                    setSendNote(e instanceof ApiError ? e.message : String(e));
                  });
                return true;
              }}
              stop={
                running !== null && !readOnly && conversationId !== null && memberCanStop
                  ? {
                      onStop: () => {
                        void api
                          .masterCommand("stop", undefined, undefined, running, conversationId)
                          .then((r) => {
                            refreshMemberModelState();
                            const text = fmtCommandResult(r).text;
                            if (text) setSendNote(text);
                          })
                          .catch((e: unknown) => {
                            setSendNote(e instanceof ApiError ? e.message : String(e));
                          });
                      },
                    }
                  : null
              }
              mentionCandidates={memberMentionCandidates}
              allowNote
              onNotice={(notice) => setSendNote(displayUiNotice(notice, t))}
              onSend={({ body, attachments }) => {
                const message = newMessageId();
                rememberViewRequest(message);
                return sendToAssistant(scope, body, message, undefined, attachments).then((receipt) => {
                  // The actual receipt decides the note: a queued-but-
                  // unlaunched send names its cause, never a fake reply.
                  setSendNote(
                    receipt.ok && receipt.attention
                      ? `${t("Sent")} — ${receipt.attention}`
                      : null,
                  );
                  engage();
                })
              }}
              refocusAfterSend
              attach={{
                enabled: canAttach,
                reason: readOnly
                  ? t("The board is read-only.")
                  : t("Your assistant conversation must be ready before attaching files."),
                destination: attachDestination,
              }}
              modelPicker={{
                ...memberModelPicker,
                loading: surface === null || (available && conversationId !== null && memberModelState.data === null && memberModelState.status !== "failed"),
              }}
              className="card p-2.5 relative"
              placeholder={messagePlaceholder(identity, "personal", t)}
              ariaLabel={messageLabel(identity, "personal", t)}
              formProps={{ "data-composer": "" }}
            />
          </div>
        </div>
      </section>
      {hasRail && (
        <aside className="absolute rail:static min-w-0 rail:h-full rail:min-h-0">
          <NeedsRail
            documentFollowUps={documentFollowUps}
            templateRail={templateRail}
            templateCount={templateCount}
            templateList={templateList}
            hasLiveAgents={hasLiveAgents}
            streamHealthy={streamHealthy}
            onOpenIssue={onOpenIssue}
            onAskFeedItem={!readOnly ? (item) => {
              const text = `Check in with ${item.alias}${item.ticket_id ? ` on ${item.ticket_id}` : ""}. Latest update (${item.state_label}): ${item.latest_action}. What is the current progress, and does anything need my input?`;
              const composerKey = `member-assist:${scope}`;
              setComposerDraft(composerKey, appendComposerDraft(composerDraftState(composerKey).text, text));
              requestComposerFocus(composerKey);
            } : undefined}
            readOnly={readOnly}
            decisions={decisions}
            deepLinkActionId={deepLinkActionId}
            onClearDeepLinkAction={onClearDeepLinkAction}
            onToast={onToast}
          />
        </aside>
      )}
    </main>
    {reminders && conversationId && (
      <ConversationDecisions
        key={conversationId}
        conversation={conversationId}
        revision={`${feedRevision}:${lastSeq(thread.data) ?? 0}`}
        store={reminders}
        showActivity={false}
      />
    )}
    </SurfaceSenderContext.Provider>
    </AttachmentNamesContext.Provider>
    </StagedSourceContext.Provider>
    </PdfPageTarget.Provider>
    </PrivateRemindersContext.Provider>
    </AssistantActorProvider>
  );
}
