import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "../../lib/api";
import { cache, resources } from "../../lib/resources";
import { EnsureLocaleProvider, useTranslate } from "../../lib/locale";
import type { ThreadRef } from "../../lib/types";
import { useQuery, useResource } from "../../lib/useResource";
import { IconCaret } from "../../ui/icons";
import { StagedSourceContext } from "../../ui/StagedChip";
import { AssistantAboutButton, AssistantActorProvider, AssistantFace, useConversationActor } from "../assistant/AssistantIdentity";
import { displayName, scopeDescriptor } from "../assistant/identity";
import { isActiveInstalledApp } from "../apps/appViewModel";
import AssistantComposer from "../app-shell/chat/AssistantComposer";
import Conversation from "../app-shell/chat/Conversation";
import ConversationDecisions from "../app-shell/chat/ConversationDecisions";
import { useThreadStream } from "../app-shell/chat/conversationThread";
import { ensureArtifactTab, openArtifact, type ArtifactRef } from "../canvas/canvasStore";
import { artifactRef, useCanvasFeed } from "../canvas/feed";
import { ImageConversation } from "../canvas/imageConversation";
import { conversationDecisions } from "../decisions/useDecisions";
import { useHomeSkillReview } from "../home/HomeSkillReview";
import { SurfaceSenderContext } from "../home/send";
import { AgentSurfaceScopeContext, useAgentSurfaceScope } from "../home/surfaceCanvas";
import { addPending, lastSeq, loadThread, newMessageId, settlePending, threadItems, threadRuns, type PendingAttachment, type ThreadState } from "../home/thread";
import { attachmentNames } from "../home/turnCards";
import { AttachmentNamesContext, SkillDraftReviewContext } from "../home/TurnRichCards";
import { useInstallations } from "../workspace-apps/useInstallations";
import type { Installation } from "../workspace-apps/workspaceApps";
import { HireGate } from "./RecruitCards";

export const GUIDED_BOT_CREATOR_PROMPT = "Help me design and create a new agent for this workspace";

export interface SuggestedBotPrompt {
  id: string;
  label: string;
  prompt: string;
}

/**
 * Derive up to 3 workspace-aware Bot Creator prompt chips from installed apps,
 * always including the SOP/PDF upload option and falling back cleanly when
 * installations have not loaded yet.
 */
export function suggestedBotPrompts(
  installations: readonly Pick<Installation, "name" | "title" | "state" | "removed" | "approved">[] | null | undefined,
): SuggestedBotPrompt[] {
  const active = (installations ?? []).filter((app) => isActiveInstalledApp(app));
  const labels = active.map((app) => `${app.name ?? ""} ${app.title ?? ""}`.toLowerCase());
  const hasApp = (re: RegExp) => labels.some((entry) => re.test(entry));

  const out: SuggestedBotPrompt[] = [];
  if (hasApp(/\b(?:waba|whatsapp)\b/i)) {
    out.push({
      id: "whatsapp-crm-support",
      label: "WhatsApp & CRM customer support bot",
      prompt: "Help me create a WhatsApp & CRM customer support bot that triages inbound customer messages, checks CRM context, and drafts grounded replies for approval.",
    });
  }
  if (hasApp(/\b(?:accounting|invoic(?:e|es|ing)?)\b/i)) {
    out.push({
      id: "weekly-invoice-chaser",
      label: "Weekly client invoice & bill chaser",
      prompt: "Help me create a weekly client invoice & bill chaser bot that tracks overdue accounts and drafts follow-ups for owner review.",
    });
  }
  out.push({
    id: "sop-to-custom-bot",
    label: "Turn an uploaded SOP / PDF into a custom bot",
    prompt: "Help me turn an uploaded SOP or PDF into a custom bot with clear instructions, knowledge files, and reviewable skill drafts.",
  });
  if (out.length < 3 && hasApp(/\bcrm\b/i) && !out.some((p) => p.id === "whatsapp-crm-support")) {
    out.push({
      id: "crm-lead-qualifier",
      label: "CRM lead qualifier & follow-up assistant",
      prompt: "Help me create a CRM lead qualifier and follow-up assistant that summarizes new inquiries and stages follow-up drafts.",
    });
  }
  if (out.length < 3 && hasApp(/\bmeeting[-_ ]?minutes\b/i)) {
    out.push({
      id: "meeting-action-tracker",
      label: "Meeting notes & action-item tracker bot",
      prompt: "Help me create a meeting notes and action-item tracker bot that turns call summaries into clear follow-ups.",
    });
  }
  if (out.length < 3) {
    out.push({
      id: "ops-triage-bot",
      label: "Daily operations & ticket triage assistant",
      prompt: "Help me create a daily operations and ticket triage assistant tailored to this workspace.",
    });
  }
  return out.slice(0, 3);
}

/** The master's Recruit conversation store (CAD-1772), one per conversation id. */
const recruitThread = cache.family<string, ThreadState>("recruitThread", (key) => {
  const [conversation] = key.split(":");
  return loadThread(
    {
      after: (after, limit) => api.thread("master", { after, limit, conversation }),
      tail: (limit) => api.thread("master", { tail: true, limit, conversation }),
      before: (before, limit) => api.thread("master", { before, limit, conversation }),
    },
    cache.peek<ThreadState>(`recruitThread:${key}`)?.get().data ?? null,
  );
});

/** Ask Master to recruit / Bot Creator: a chat on the master's dedicated
 *  Recruit conversation supporting A2UI surfaces, Canvas artifact drafts,
 *  skill drafts, Connect cards, and owner-staged `agent_profile_propose_create`
 *  or legacy `hire_proposal` cards. */
export default function RecruitChat({
  hireBlock,
  onBack,
  showDecisions,
  hosted,
  onOpenIssue,
}: {
  hireBlock: string | null;
  onBack: () => void;
  showDecisions: boolean;
  hosted?: boolean;
  onOpenIssue?: (id: string) => void;
}) {
  const t = useTranslate();
  const [conversation, setConversation] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const master = useQuery(resources.masterState);
  // Reuse the proven operator-only recruitment gate; the write endpoint
  // independently revalidates current owner authority and profile revision.
  const actor = useConversationActor(master, hireBlock === null, conversation, null);
  const isHosted = hosted ?? showDecisions;

  useEffect(() => {
    if (hireBlock) return;
    let live = true;
    api
      .recruitConversation()
      .then((r) => live && setConversation(r.conversation.id))
      .catch((e: unknown) => live && setError(e instanceof Error ? e.message : String(e)));
    return () => {
      live = false;
    };
  }, [hireBlock]);

  return (
    <EnsureLocaleProvider>
      <AssistantActorProvider actor={actor}>
      <main className="agents-page px-4 lg:px-8 pt-6 pb-9 w-full">
        <button type="button" className="rc-back" onClick={onBack}>
          ← {t("Agents")}
        </button>
        <div className="rc-head">
          <div>
            <h1>{t("Recruit")}</h1>
            <AssistantAboutButton className="assistant-identity-trigger">
              <AssistantFace size={24} />
              <span className="assistant-identity-text">
                <span className="assistant-identity-name" data-assistant-name>{displayName(actor.read, actor.scope, t)}</span>
                <span className="assistant-scope">{scopeDescriptor(actor.scope, t)}</span>
              </span>
              <IconCaret size={11} className="assistant-identity-chevron" />
            </AssistantAboutButton>
          </div>
        </div>
        <HireGate reason={hireBlock} />
        {error && (
          <div className="card px-3.5 py-3 text-label text-fail break-words" role="alert">
            {error}
          </div>
        )}
        {conversation && !hireBlock && (
          <Chat
            key={conversation}
            conversation={conversation}
            showDecisions={showDecisions}
            isHosted={isHosted}
            onOpenIssue={onOpenIssue}
          />
        )}
      </main>
    </AssistantActorProvider>
    </EnsureLocaleProvider>
  );
}

function Chat({
  conversation,
  showDecisions,
  isHosted,
  onOpenIssue,
}: {
  conversation: string;
  showDecisions: boolean;
  isHosted: boolean;
  onOpenIssue?: (id: string) => void;
}) {
  const t = useTranslate();
  const store = recruitThread(`${conversation}:`);
  const thread = useResource(store);
  const convMaster = useQuery(resources.masterConversation(conversation));
  const [streamRevision, setStreamRevision] = useState(0);
  const [seed, setSeed] = useState<{ text: string; n: number; refs?: ThreadRef[] }>({ text: "", n: 0 });
  const liveAfter = useRef<number | null>(null);
  if (liveAfter.current === null && thread.data !== null) {
    liveAfter.current = lastSeq(thread.data) ?? 0;
  }

  const onSnapshot = useCallback(() => setStreamRevision((revision) => revision + 1), []);
  useEffect(() => {
    void store.revalidate();
  }, [store]);

  // Live entries over the thread stream, as Home does - no polling.
  useThreadStream(
    store,
    `/api/threads/master/stream?conversation=${encodeURIComponent(conversation)}`,
    thread.data !== null,
    () => {},
    onSnapshot,
    undefined,
    conversation,
  );

  const items = useMemo(() => threadItems(thread.data, showDecisions), [thread.data, showDecisions]);
  const loaded = thread.data !== null;

  useCanvasFeed({
    conversation,
    surface: "home",
    composerKey: `recruit:${conversation}`,
    items,
    loaded,
    running: null,
    autoOpen: false,
  });

  const agentSurfaceScope = useAgentSurfaceScope(
    loaded && thread.data?.cloudWithheld == null ? conversation : null,
    isHosted,
  );
  const decisionsStore = useMemo(
    () => (showDecisions ? conversationDecisions(conversation) : null),
    [showDecisions, conversation],
  );
  const skillReview = useHomeSkillReview({
    enabled: isHosted,
    writable: isHosted && showDecisions,
  });
  const installations = useInstallations(true, conversation, "list", true);
  const promptChips = useMemo(() => suggestedBotPrompts(installations.list), [installations.list]);
  const recruitAttachmentNames = useMemo(
    () => attachmentNames(thread.data?.entries ?? []),
    [thread.data?.entries],
  );

  const send = useCallback(
    (
      text: string,
      message = newMessageId(),
      refs?: ThreadRef[],
      attachments?: PendingAttachment[],
    ) => {
      store.write((s) => addPending(s, message, text, Date.now(), refs, attachments, undefined, conversation));
      api
        .threadSend("master", text, message, refs, undefined, conversation, attachments)
        .then(() => store.write((s) => settlePending(s, message, { ok: true })))
        .catch((e: unknown) =>
          store.write((s) => settlePending(s, message, { ok: false, error: e instanceof Error ? e.message : String(e) })),
        );
    },
    [store, conversation],
  );

  const surfaceSender = useMemo(
    () => ({
      canSend: true,
      draftScope: `recruit:${conversation}`,
      refKind: "app" as const,
      send: (text: string, message: string, ref: ThreadRef) => {
        send(text, message, [ref]);
      },
    }),
    [conversation, send],
  );

  const onRetry = useCallback(
    (message: string, text: string, refs?: ThreadRef[], attachments?: PendingAttachment[]) =>
      send(text, message, refs, attachments),
    [send],
  );
  const onDiscard = useCallback(
    (message: string) =>
      store.write((s) => ({
        ...(s ?? { exists: true, entries: [], pending: [] }),
        pending: (s?.pending ?? []).filter((p) => p.message !== message),
      })),
    [store],
  );

  const turnArtifactsByLastKey = useMemo(() => {
    const map = new Map<string, ArtifactRef[]>();
    for (const run of threadRuns(items)) {
      if (!run.turn) continue;
      const refs: ArtifactRef[] = [];
      let lastKey: string | null = null;
      for (const item of run.items) {
        if (item.type !== "artifact") continue;
        const ref = artifactRef(item.entry.payload);
        if (!ref) continue;
        refs.push(ref);
        lastKey = item.key;
      }
      if (lastKey !== null && refs.length > 0) {
        map.set(lastKey, refs);
      }
    }
    return map;
  }, [items]);

  const hasUserPrompt = items.some((item) => item.type === "operator" || item.type === "pending");
  const activeTurn =
    convMaster.data?.turn?.conversation === conversation && convMaster.data.turn.state === "working"
      ? convMaster.data.turn
      : null;
  const runningMessage =
    activeTurn && typeof activeTurn.message === "string" && activeTurn.message !== ""
      ? activeTurn.message
      : null;

  return (
    <SkillDraftReviewContext.Provider value={skillReview.source}>
      <StagedSourceContext.Provider value={decisionsStore}>
        <AttachmentNamesContext.Provider value={recruitAttachmentNames}>
          <ImageConversation.Provider value={conversation}>
            <SurfaceSenderContext.Provider value={surfaceSender}>
              <AgentSurfaceScopeContext.Provider value={agentSurfaceScope}>
                <div className="rc-chat chat" data-chat-panel>
                  {loaded && !hasUserPrompt && (
                    <section className="rc-start-banner" data-recruit-start-banner aria-label={t("Bot Creator")}>
                      <div className="rc-start-head">
                        <h2>{t("Create a workspace agent")}</h2>
                        <p>{t("Start a guided build, pick a workspace workflow, or attach an SOP/PDF to turn into a custom bot.")}</p>
                      </div>
                      <div className="rc-start-actions">
                        <button
                          type="button"
                          className="btn btn-primary btn-sm"
                          data-guided-bot-creator
                          onClick={() => send(GUIDED_BOT_CREATOR_PROMPT)}
                        >
                          {t("Start guided Bot Creator")}
                        </button>
                      </div>
                      <div className="rc-sugs" role="group" aria-label={t("Suggested prompts")}>
                        {promptChips.map((chip) => (
                          <button
                            key={chip.id}
                            type="button"
                            className="rc-sug"
                            data-suggested-prompt={chip.id}
                            onClick={() => setSeed((s) => ({ text: chip.prompt, n: s.n + 1 }))}
                          >
                            {t(chip.label)}
                          </button>
                        ))}
                      </div>
                    </section>
                  )}

                  {!loaded && thread.status !== "failed" && (
                    <p className="text-label text-ink-500">{t("Reading the thread…")}</p>
                  )}

                  <Conversation
                    mode={{ kind: "home" }}
                    highlightSkillCommand={isHosted}
                    homeToolApprovals={showDecisions}
                    items={items}
                    conversation={conversation}
                    readOnly={false}
                    liveAfter={liveAfter.current ?? 0}
                    running={runningMessage}
                    runningUnnamed={activeTurn !== null && runningMessage === null}
                    legacyTranscript={!items.some((item) => item.type === "answer")}
                    onOpenIssue={onOpenIssue ?? (() => {})}
                    onRetry={onRetry}
                    onDiscard={onDiscard}
                    after={(item) => {
                      const turnArtifacts = turnArtifactsByLastKey.get(item.key);
                      if (!turnArtifacts) return null;
                      return (
                        <div className="rc-turn-canvas-actions">
                          <button
                            type="button"
                            className="btn btn-sm"
                            data-review-drafts-canvas
                            onClick={() => {
                              for (let i = 1; i < turnArtifacts.length; i += 1) {
                                ensureArtifactTab(turnArtifacts[i]!);
                              }
                              openArtifact(turnArtifacts[0]!);
                            }}
                          >
                            {t("Review drafts in Canvas")}
                          </button>
                        </div>
                      );
                    }}
                  />

                  {showDecisions && (
                    <ConversationDecisions
                      conversation={conversation}
                      revision={`${streamRevision}:${lastSeq(thread.data) ?? 0}`}
                      store={decisionsStore ?? undefined}
                    />
                  )}

                  {skillReview.drawer}

                  <AssistantComposer
                    density="full"
                    storeKey={`recruit:${conversation}`}
                    block={null}
                    seed={seed}
                    onSend={({ body, refs, attachments }) => {
                      send(body, newMessageId(), refs, attachments);
                    }}
                    allowEmptyWithAttachments
                    attach={{
                      enabled: true,
                      reason: t("Attach an SOP, PDF, or reference file."),
                      destination: { conversation },
                    }}
                    className="card p-2.5 relative"
                    placeholder={t("Describe who you need…")}
                    ariaLabel={t("Message to Master")}
                    formProps={{ "data-composer": "" }}
                  />
                </div>
              </AgentSurfaceScopeContext.Provider>
            </SurfaceSenderContext.Provider>
          </ImageConversation.Provider>
        </AttachmentNamesContext.Provider>
      </StagedSourceContext.Provider>
    </SkillDraftReviewContext.Provider>
  );
}
