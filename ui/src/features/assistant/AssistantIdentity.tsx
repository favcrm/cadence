/** CAD-1817 / AOS-378: identity chrome for the pane's admitted actor.
 *  Native Master panes retain the workspace coordinator; hosted panes use
 *  their conversation-bound personal/workspace projection. Every heading,
 *  sender, composer and About panel reads that actor, never a global
 *  translation, Home's cached profile or another user's identity.
 *
 *  Editing stays inside existing authority: a personal avatar change is
 *  an ordinary explicit chat request (the model records `profile.look`
 *  through the current-turn ACK), so the picker never claims the change
 *  was saved; the workspace identity is the operator's proven
 *  `POST /api/master/identity`, and the saved labels come only from the
 *  response identity plus `applies`. */

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import { api, ApiError } from "../../lib/api";
import { useLocaleTag, useTranslate } from "../../lib/locale";
import { sessionKey } from "../../lib/sessionKey";
import { privateSessionGeneration } from "../../lib/privateSession";
import { resources } from "../../lib/resources";
import { useQuery } from "../../lib/useResource";
import type { MasterState } from "../../lib/types";
import type { ResourceState } from "../../lib/cache";
import Button from "../../ui/Button";
import DrawerShell from "../app-shell/shared/DrawerShell";
import { IconInfo } from "../../ui/icons";
import AgentAvatar from "../agents/AgentAvatar";
import {
  decodeIdentity,
  displayName,
  identityLook,
  messageLabel,
  messagePlaceholder,
  readConversationIdentity,
  scopeDescriptor,
  WORKSPACE_ALIAS,
  type AssistantScope,
  type AvatarLook,
  type IdentityRead,
  type ConversationIdentityRead,
  type IdentityRecord,
} from "./identity";
import {
  postPersonalProfile,
  toPersonalUpdateMutation,
  type PersonalProfileSaveChange,
  type PersonalProfileSaveResult,
} from "./AssistantBootstrap";
import {
  WorkspaceIdentityDetails,
  type WorkspaceIdentityChange,
  type WorkspaceSaveResult,
} from "./WorkspaceIdentityEditor";
import "./assistant-identity.css";

export {
  AssistantBootstrapCard,
  LOOK_LABEL,
  postPersonalProfile,
  toPersonalCompleteMutation,
  toPersonalStage1Mutation,
  toPersonalUpdateMutation,
  useHostedPersonalBootstrap,
  type HostedPersonalBootstrap,
  type PersonalProfileSaveChange,
  type PersonalProfileSaveResult,
} from "./AssistantBootstrap";
export {
  type WorkspaceIdentityChange,
  type WorkspaceSaveResult,
} from "./WorkspaceIdentityEditor";

/** Personal identity controls. Hosted boards carry `saveProfile` (`POST /api/member-assistant/profile`);
 *  native boards (or boards predating AOS-570) use `requestLook` chat turns.
 *  `pendingLook` never becomes the displayed identity before a committed read. */
export interface PersonalLookRequest {
  requestLook: (look: AvatarLook) => Promise<{ ok: boolean; error?: string }>;
  pendingLook: AvatarLook | null;
  saveProfile?: (change: PersonalProfileSaveChange) => Promise<PersonalProfileSaveResult>;
}

export interface AssistantActorValue {
  scope: AssistantScope | null;
  /** Avatar fallback key only; it never chooses the actor's profile or scope. */
  alias: string;
  read: IdentityRead;
  /** The model this pane's own conversation reports, for About. */
  model?: string;
  personal: PersonalLookRequest | null;
  workspace: {
    canEdit: boolean;
    save: (change: WorkspaceIdentityChange) => Promise<WorkspaceSaveResult>;
  } | null;
}

/** Outside a provider (e.g. a human thread's bubbles) the historical
 *  generic role label stands; nothing claims a personal name there. */
const FALLBACK_ACTOR: AssistantActorValue = {
  scope: null,
  alias: "",
  read: { state: "unavailable" },
  personal: null,
  workspace: null,
};

const AssistantActorContext = createContext<AssistantActorValue>(FALLBACK_ACTOR);

export function AssistantActorProvider({ actor, children }: { actor: AssistantActorValue; children: ReactNode }) {
  return <AssistantActorContext.Provider value={actor}>{children}</AssistantActorContext.Provider>;
}

export function useAssistantActor(): AssistantActorValue {
  return useContext(AssistantActorContext);
}

/** The selected actor's committed identity. Native keeps its coordinator;
 *  hosted panes read their own conversation projection, never Home's cache.
 *  Personal avatar requests use the pane's existing send path. Only a proven
 *  owner viewing the workspace actor gets the guarded workspace editor. */
export function useConversationActor(
  master: ResourceState<MasterState>,
  canEdit: boolean,
  conversation: string | null,
  sendPersonalRequest: ((text: string) => Promise<void>) | null,
  canEditPersonal: boolean = sendPersonalRequest !== null,
  committedPersonal: IdentityRecord | null = null,
): AssistantActorValue {
  const hosted = master.data !== null && Object.hasOwn(master.data, "actor_identity");
  const source = hosted && conversation !== null ? resources.masterConversation(conversation) : resources.masterState;
  const current = useQuery(source);
  const view: ConversationIdentityRead = current.status === "failed" || current.status === "stale"
    ? { scope: null, read: { state: "unavailable" } }
    : current.data !== null
      ? readConversationIdentity(current.data, conversation)
      : { scope: null, read: { state: "loading" } };
  const live = view.read;
  const model = view.scope === null ? undefined : current.data?.model_label ?? current.data?.model;
  const [saved, setSaved] = useState<{ identity: IdentityRecord; before: string; scope: string } | null>(null);
  const [pending, setPending] = useState<{ look: AvatarLook; scope: string } | null>(null);
  const scopeKey = `${sessionKey() ?? ""}:${privateSessionGeneration()}:${conversation ?? ""}:${view.scope ?? ""}`;
  const scoped = saved !== null && saved.scope === scopeKey ? saved : null;
  const liveCommitted = scoped !== null && live.state === "ready" && String(live.identity.revision) !== scoped.before;
  const baseRead: IdentityRead = scoped !== null && live.state === "ready" && !liveCommitted
    ? { state: "ready", identity: scoped.identity }
    : live;
  const read: IdentityRead =
    view.scope === "personal" &&
    committedPersonal !== null &&
    baseRead.state === "ready" &&
    typeof committedPersonal.revision === "number" &&
    typeof baseRead.identity.revision === "number" &&
    committedPersonal.revision > baseRead.identity.revision
      ? { state: "ready", identity: committedPersonal }
      : baseRead;

  useEffect(() => {
    if (liveCommitted) setSaved(null);
  }, [liveCommitted]);
  useEffect(() => {
    if (pending?.scope === scopeKey && read.state === "ready" && read.identity.look === pending.look) setPending(null);
  }, [pending, scopeKey, read]);
  useEffect(() => {
    if (!hosted || conversation === null) return;
    const timer = window.setInterval(() => { void source.refresh(); }, 6000);
    return () => window.clearInterval(timer);
  }, [hosted, conversation, source]);

  const requestLook = useCallback(async (look: AvatarLook) => {
    if (view.scope !== "personal" || read.state !== "ready" || sendPersonalRequest === null) {
      return { ok: false, error: "The saved assistant identity could not be read." };
    }
    if (read.identity.look === look) return { ok: true };
    try {
      await sendPersonalRequest(`Use the ${look} avatar for yourself.`);
      setPending({ look, scope: scopeKey });
      void source.refresh();
      return { ok: true };
    } catch (error) {
      return { ok: false, error: error instanceof Error ? error.message : String(error) };
    }
  }, [view.scope, read, sendPersonalRequest, scopeKey, source]);

  const saveProfile = useCallback(
    async (change: PersonalProfileSaveChange): Promise<PersonalProfileSaveResult> => {
      if (!hosted || view.scope !== "personal" || !canEditPersonal || read.state !== "ready") {
        return { ok: false, error: "The saved assistant identity could not be read." };
      }
      const before = String(change.expected_revision);
      const outcome = await postPersonalProfile(toPersonalUpdateMutation(change));
      void source.refresh();
      if (source !== resources.masterState) void resources.masterState.refresh();
      if (!outcome.ok) return outcome;
      setSaved({ identity: outcome.identity, before, scope: scopeKey });
      return { ok: true, identity: outcome.identity };
    },
    [hosted, view.scope, canEditPersonal, read, source, scopeKey],
  );

  const save = useCallback(
    async (change: WorkspaceIdentityChange): Promise<WorkspaceSaveResult> => {
      if (view.scope !== "workspace" || !canEdit || read.state !== "ready") {
        return { ok: false, error: "The saved workspace identity could not be read." };
      }
      const before = change.expected_revision;
      try {
        const result = await api.masterIdentityUpdate({
          expected_revision: before,
          ...(change.name !== undefined ? { name: change.name ?? "" } : {}),
          ...(change.tone !== undefined ? { tone: change.tone ?? "" } : {}),
          ...(change.look !== undefined ? { look: change.look } : {}),
        });
        void source.refresh();
        if (source !== resources.masterState) void resources.masterState.refresh();
        try {
          if (result.applies !== "next_turn") throw new Error("The saved workspace identity response was not recognized.");
          const identity = decodeIdentity(result.identity, "workspace");
          setSaved({ identity, before, scope: scopeKey });
          return { ok: true, identity };
        } catch (error) {
          return { ok: false, error: String(error) };
        }
      } catch (error) {
        // A failed response cannot prove rollback. Reconcile, never auto-replay.
        void source.refresh();
        return { ok: false, error: error instanceof ApiError ? error.message : String(error) };
      }
    },
    [view.scope, canEdit, read, source, scopeKey],
  );

  return useMemo<AssistantActorValue>(() => ({
    scope: view.scope,
    alias: view.scope === "workspace" ? WORKSPACE_ALIAS : view.scope === "personal" && read.state === "ready" ? (current.data?.alias ?? "assistant") : "",
    read,
    ...(model ? { model } : {}),
    personal: view.scope === "personal" && read.state === "ready" && (sendPersonalRequest !== null || (hosted && canEditPersonal))
      ? {
          requestLook,
          pendingLook: pending?.scope === scopeKey ? pending.look : null,
          ...(hosted && canEditPersonal ? { saveProfile } : {}),
        }
      : null,
    workspace: view.scope === "workspace" ? { canEdit, save } : null,
  }), [view.scope, current.data?.alias, read, model, sendPersonalRequest, hosted, canEditPersonal, requestLook, saveProfile, pending, scopeKey, canEdit, save]);
}

/** The actor's real avatar (the canonical AgentAvatar artwork). While the
 *  binding alias is still unknown the face is a neutral glyph rather than
 *  a guessed look. */
export function AssistantFace({
  size = 30,
  active = false,
}: {
  size?: number;
  active?: boolean;
}) {
  const actor = useAssistantActor();
  if (actor.alias === "") {
    return (
      <span className="assistant-face assistant-face-empty" style={{ width: size, height: size }} aria-hidden>
        ✳
      </span>
    );
  }
  return (
    <span className="assistant-face">
      <AgentAvatar slug={identityLook(actor.read, actor.alias)} size={size} active={active} still={!active} />
    </span>
  );
}

/** Composer accessible label for the bound actor. */
export function useAssistantComposerLabels(): { placeholder: string; ariaLabel: string } {
  const actor = useAssistantActor();
  const t = useTranslate();
  return useMemo(
    () => ({
      placeholder: messagePlaceholder(actor.read, actor.scope, t),
      ariaLabel: messageLabel(actor.read, actor.scope, t),
    }),
    [actor.read, actor.scope, t],
  );
}

/** The info control beside or around the actor's identity. Opens the
 *  About drawer (read-only for personal scope; guarded editor for workspace). */
export function AssistantAboutButton({
  className = "",
  profileHref,
  contextUsage,
  children,
}: {
  className?: string;
  profileHref?: string;
  contextUsage?: MasterState["context"];
  children?: ReactNode;
}) {
  const t = useTranslate();
  const actor = useAssistantActor();
  const [open, setOpen] = useState(false);
  const label = actor.scope === null ? t("About the assistant") : actor.scope === "workspace" ? t("About the workspace assistant") : t("About your assistant");
  return (
    <>
      <button
        type="button"
        className={`assistant-about-trigger ${className}`.trim()}
        aria-label={label}
        title={label}
        aria-haspopup="dialog"
        aria-expanded={open}
        onClick={() => setOpen(true)}
      >
        {children ?? <IconInfo size={14} />}
      </button>
      {open && <AssistantAboutDialog actor={actor} profileHref={profileHref} contextUsage={contextUsage} onClose={() => setOpen(false)} />}
    </>
  );
}

function AssistantAboutDialog({
  actor,
  profileHref,
  contextUsage,
  onClose,
}: {
  actor: AssistantActorValue;
  profileHref?: string;
  contextUsage?: MasterState["context"];
  onClose: () => void;
}) {
  const model = actor.model;
  const t = useTranslate();
  const locale = useLocaleTag();
  const read = actor.read;
  const identity = read.state === "ready" ? read.identity : null;
  const title = actor.scope === null ? t("About the assistant") : actor.scope === "workspace" ? t("About the workspace assistant") : t("About your assistant");

  return (
    <DrawerShell
      kind="assistant-about"
      scrim="board"
      modal
      trapFocus
      size="sm"
      className="assistant-about"
      closeLabel={t("Close assistant details")}
      dataAttributes={{
        "data-assistant-identity": actor.scope ?? undefined,
        "data-identity-state": read.state,
      }}
      label={title}
      title={title}
      onClose={onClose}
    >
      <div className="assistant-about-body">
        <div className="assistant-about-who">
          <AssistantFace size={44} />
          <div className="min-w-0">
            <h3 className="assistant-about-name" data-assistant-name>
              {displayName(read, actor.scope, t)}
            </h3>
            <p className="assistant-scope">{scopeDescriptor(actor.scope, t)}</p>
          </div>
        </div>

        {read.state === "unavailable" && (
          <p className="assistant-about-warn" role="status">
            {t("The saved identity couldn’t be read. This is not the same as an unnamed assistant.")}
          </p>
        )}

        <dl className="assistant-about-facts">
          <div>
            <dt>{t("Display name")}</dt>
            <dd>{identity === null ? t("Unavailable") : identity.name ?? t("Not named yet")}</dd>
          </div>
          <div>
            <dt>{t("Personality")}</dt>
            <dd>{identity === null ? t("Unavailable") : identity.tone ?? t("Neutral, clear and practical")}</dd>
          </div>
          <div>
            <dt>{t("Belongs to")}</dt>
            <dd>{actor.scope === null ? t("Unavailable") : actor.scope === "workspace" ? t("This workspace") : t("You")}</dd>
          </div>
          {model && (
            <div data-assistant-model>
              <dt>{t("Model")}</dt>
              <dd className="break-words">{model}</dd>
            </div>
          )}
          {contextUsage?.percent != null && (
            <div>
              <dt>{t("Context usage")}</dt>
              <dd>
                {Math.round(contextUsage.percent)}%
                {contextUsage.tokens != null && contextUsage.window != null &&
                  ` · ${contextUsage.tokens.toLocaleString(locale)} ${t("of")} ${contextUsage.window.toLocaleString(locale)} ${t("tokens of context")}`}
              </dd>
            </div>
          )}
        </dl>

        {actor.scope === "personal" ? (
          <>
            <p className="assistant-about-note">
              {profileHref
                ? t("Private to you in this workspace. Edit avatar, name, tone, or instructions on your assistant’s profile page.")
                : t("Ask me in this conversation to change my name or how I communicate. Your history and access stay the same.")}
            </p>
            {profileHref && (
              <Button variant="primary" href={profileHref}>
                {t("View assistant profile")}
              </Button>
            )}
          </>
        ) : (
          <>
            {profileHref && <Button href={profileHref}>{t("View assistant profile")}</Button>}
            {actor.scope === "workspace" ? (
              <WorkspaceIdentityDetails workspace={actor.workspace} identity={identity} />
            ) : null}
          </>
        )}
      </div>
    </DrawerShell>
  );
}
