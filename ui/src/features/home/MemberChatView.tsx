import type { ComponentProps, RefObject } from "react";
import { api, ApiError } from "../../lib/api";
import type { ResourceState } from "../../lib/cache";
import { useTranslate } from "../../lib/locale";
import type { AgentsPayload, ThreadRef } from "../../lib/types";
import { displayUiNotice } from "../../lib/uiNotice";
import { IconCaret } from "../../ui/icons";
import AssistantComposer, { type AssistantModelPickerProps } from "../app-shell/chat/AssistantComposer";
import type { AttachDestination } from "../app-shell/chat/attach";
import Conversation from "../app-shell/chat/Conversation";
import {
  AssistantAboutButton,
  AssistantBootstrapCard,
  AssistantFace,
  type AssistantActorValue,
} from "../assistant/AssistantIdentity";
import {
  displayName,
  messageLabel,
  messagePlaceholder,
  personalAssistantProfileHref,
  type AvatarLook,
  type IdentityRead,
  type PersonalProfileOutcome,
} from "../assistant/identity";
import { BrowserCard, BrowserHeaderToggle } from "../canvas/BrowserPanel";
import { openWikiView } from "../canvas/canvasStore";
import { ImageConversation } from "../canvas/imageConversation";
import type { MentionCandidate } from "../mentions/mentions";
import ConversationIdCopy from "./ConversationIdCopy";
import { jumpLabel } from "./dock";
import { fmtCommandResult, helpSummary, SLASH_COMMANDS, type SlashCommand } from "./master";
import { sendToAssistant, type MemberHistory } from "./memberThread";
import { AgentSurfaceScopeContext } from "./surfaceCanvas";
import { newMessageId, type PendingAttachment, type ThreadItem } from "./thread";
import { StreamBanner, ThreadTurn } from "./ThreadView";
import type { ChatAutoScrollResult } from "./useChatAutoScroll";

/** The private surface's one state read: binding alias, conversation,
 *  bootstrap phase and the committed identity projection. */
export interface MemberSurface {
  ok: boolean;
  bootstrap: string | null;
  conversation: string | null;
  alias: string;
  identity: IdentityRead;
}

export interface MemberLiveTurn {
  conversation: string;
  message: string | null;
  sendMessage?: string;
  state: "working" | "reconnecting" | "stopped";
}

export interface MemberChatViewProps {
  scope: string;
  readOnly: boolean;
  supportWorkspaceId?: string;
  wikiEnabled: boolean;
  surface: MemberSurface | null;
  identity: IdentityRead;
  actor: AssistantActorValue;
  roster: ResourceState<AgentsPayload>;
  available: boolean;
  loaded: boolean;
  conversationId: string | null;
  threadConversation: string | null | undefined;
  canOpenReminders: boolean;
  resumingBootstrap: boolean;
  onResumeBootstrap: () => void;
  history: MemberHistory;
  onRefreshHistory: () => void;
  interrupted?: "reconnecting" | "stopped";
  onRetryActivity: () => void;
  scrollRef: RefObject<HTMLDivElement | null>;
  contentRef: RefObject<HTMLDivElement | null>;
  dockRef: RefObject<HTMLDivElement | null>;
  chatScroll: ChatAutoScrollResult;
  showBootstrapCard: boolean;
  onCompleteBootstrap: (input: {
    expected_revision: number;
    name?: string;
    look: AvatarLook;
  }) => Promise<PersonalProfileOutcome>;
  onDeferBootstrap: (expected_revision: number) => Promise<PersonalProfileOutcome>;
  empty: boolean;
  hidden: number;
  moreBefore: boolean;
  loadingEarlier: boolean;
  onEarlier: () => void;
  agentSurfaceScope: ComponentProps<typeof AgentSurfaceScopeContext.Provider>["value"];
  shown: ThreadItem[];
  running: string | null;
  runningUnnamed: boolean;
  openingItem: ThreadItem | null;
  legacyTranscript: boolean;
  liveAfter: number;
  onOpenIssue: (id: string) => void;
  onRetry: (
    message: string,
    text: string,
    refs?: ThreadRef[],
    attachments?: PendingAttachment[],
    conversation?: string,
  ) => void;
  onDiscard: (message: string) => void;
  sendNote: string | null;
  onSendNote: (note: string | null) => void;
  composerKey: string;
  memberCommands: readonly SlashCommand[];
  memberCanStop: boolean;
  refreshMemberModelState: () => void;
  memberMentionCandidates: MentionCandidate[];
  rememberViewRequest: (message: string) => void;
  onEngage: () => void;
  canAttach: boolean;
  attachDestination: AttachDestination | undefined;
  memberModelPicker: AssistantModelPickerProps;
  modelPickerLoading: boolean;
}

export default function MemberChatView({
  scope,
  readOnly,
  supportWorkspaceId,
  wikiEnabled,
  surface,
  identity,
  actor,
  roster,
  available,
  loaded,
  conversationId,
  threadConversation,
  canOpenReminders,
  resumingBootstrap,
  onResumeBootstrap,
  history,
  onRefreshHistory,
  interrupted,
  onRetryActivity,
  scrollRef,
  contentRef,
  dockRef,
  chatScroll,
  showBootstrapCard,
  onCompleteBootstrap,
  onDeferBootstrap,
  empty,
  hidden,
  moreBefore,
  loadingEarlier,
  onEarlier,
  agentSurfaceScope,
  shown,
  running,
  runningUnnamed,
  openingItem,
  legacyTranscript,
  liveAfter,
  onOpenIssue,
  onRetry,
  onDiscard,
  sendNote,
  onSendNote,
  composerKey,
  memberCommands,
  memberCanStop,
  refreshMemberModelState,
  memberMentionCandidates,
  rememberViewRequest,
  onEngage,
  canAttach,
  attachDestination,
  memberModelPicker,
  modelPickerLoading,
}: MemberChatViewProps) {
  const t = useTranslate();

  return (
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
            {available && loaded && conversationId && threadConversation === conversationId && supportWorkspaceId && (
              <ConversationIdCopy key={conversationId} id={conversationId} workspaceId={supportWorkspaceId} supportOnly />
            )}
            {!readOnly && surface?.bootstrap === "deferred" && identity.state === "ready" && (
              <button
                type="button"
                className="lnk text-label"
                disabled={resumingBootstrap}
                onClick={onResumeBootstrap}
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
            <button className="lnk" onClick={onRefreshHistory}>{t("Retry")}</button>
          </div>
        )}
        {history.error?.kind === "stale" && (
          <div className="card px-3.5 py-3 mt-3 text-label text-warn break-words" role="alert">
            {t("The latest refresh failed — showing the last history it read.")} {history.error.text}{" "}
            <button className="lnk" onClick={onRefreshHistory}>{t("Retry")}</button>
          </div>
        )}
        {interrupted && (
          <div className="pt-2">
            <StreamBanner progress={interrupted} onRetry={onRetryActivity} />
          </div>
        )}

        <div className="chat-scroll-wrap">
          <div className="chat-scroll min-h-0 flex-1 overflow-y-auto pt-3" ref={scrollRef} onScroll={chatScroll.onScroll} data-chat-scroll>
            <div className="chat-scroll-content" ref={contentRef} data-scroll-content>
              {!loaded && history.error?.kind !== "failed" && (
                <p className="text-label text-ink-500">{t("Reading the thread…")}</p>
              )}
              {showBootstrapCard && identity.state === "ready" && (
                <AssistantBootstrapCard
                  identity={identity.identity}
                  onComplete={onCompleteBootstrap}
                  onDefer={onDeferBootstrap}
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
                legacyTranscript={legacyTranscript}
                readOnly={readOnly}
                liveAfter={liveAfter}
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
                onSendNote(helpSummary(memberCommands));
                return arg ? false : undefined;
              }
              if (name === "wiki") {
                if (!wikiEnabled) {
                  onSendNote(t("This command isn't available in this workspace. `/help` lists what is."));
                  return arg ? false : undefined;
                }
                const query = arg.trim();
                onSendNote(null);
                openWikiView({
                  mode: "search",
                  query,
                  title: query ? `“${query}”` : t("Wiki search"),
                });
                return;
              }
              if (name === "skills") {
                onSendNote(t("Choose a skill from the /skills menu."));
                return false;
              }
              if (name === "new") {
                onSendNote(t("This command isn't available in this workspace. `/help` lists what is."));
                return arg ? false : undefined;
              }
              const knownSlash = SLASH_COMMANDS.find((c) => c.name === name);
              if (!knownSlash) {
                onSendNote(t("Unknown command — `/help` lists what is available."));
                return false;
              }
              const known = memberCommands.find((c) => c.name === name);
              if (!known) {
                onSendNote(t("This command isn't available in this workspace. `/help` lists what is."));
                return arg ? false : undefined;
              }
              if (arg && known.arg === undefined) {
                onSendNote(t("This command takes nothing after its name, so it did not run."));
                return false;
              }
              if (conversationId === null) {
                onSendNote(t("Your assistant conversation must be ready before running commands."));
                return false;
              }
              void api
                .masterCommand(name, arg || undefined, undefined, undefined, conversationId)
                .then((r) => {
                  refreshMemberModelState();
                  const formatted = fmtCommandResult(r);
                  onSendNote(formatted.text ?? (formatted.value !== undefined ? JSON.stringify(formatted.value) : t("Done")));
                })
                .catch((e: unknown) => {
                  onSendNote(e instanceof ApiError ? e.message : String(e));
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
                          if (text) onSendNote(text);
                        })
                        .catch((e: unknown) => {
                          onSendNote(e instanceof ApiError ? e.message : String(e));
                        });
                    },
                  }
                : null
            }
            mentionCandidates={memberMentionCandidates}
            allowNote
            onNotice={(notice) => onSendNote(displayUiNotice(notice, t))}
            onSend={({ body, attachments }) => {
              const message = newMessageId();
              rememberViewRequest(message);
              return sendToAssistant(scope, body, message, undefined, attachments).then((receipt) => {
                // The actual receipt decides the note: a queued-but-
                // unlaunched send names its cause, never a fake reply.
                onSendNote(
                  receipt.ok && receipt.attention
                    ? `${t("Sent")} — ${receipt.attention}`
                    : null,
                );
                onEngage();
              });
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
              loading: modelPickerLoading,
            }}
            className="card p-2.5 relative"
            placeholder={messagePlaceholder(identity, "personal", t)}
            ariaLabel={messageLabel(identity, "personal", t)}
            formProps={{ "data-composer": "" }}
          />
        </div>
      </div>
    </section>
  );
}
