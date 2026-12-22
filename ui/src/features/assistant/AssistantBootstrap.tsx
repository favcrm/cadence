/** CAD-2269: personal assistant profile helpers, avatar look labels, hosted
 *  bootstrap hook, and minimal Stage 1 setup card. Extracted from
 *  AssistantIdentity.tsx to keep the module focused and acyclic. */

import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type FormEvent,
} from "react";
import { api } from "../../lib/api";
import { useTranslate } from "../../lib/locale";
import { sessionKey } from "../../lib/sessionKey";
import { privateSessionGeneration } from "../../lib/privateSession";
import { resources } from "../../lib/resources";
import Button from "../../ui/Button";
import AgentAvatar from "../agents/AgentAvatar";
import {
  AVATAR_LOOKS,
  mutatePersonalProfile,
  readPersonalBootstrap,
  readPersonalIdentity,
  type AvatarLook,
  type IdentityRecord,
  type PersonalProfileMutation,
  type PersonalProfileOutcome,
} from "./identity";

export type PersonalProfileSaveChange = {
  expected_revision: number;
  name?: string | null;
  tone?: string | null;
  look?: AvatarLook;
};

export type PersonalProfileSaveResult =
  | { ok: true; identity: IdentityRecord }
  | { ok: false; unsupported?: true; conflict?: true; error: string };

export function postPersonalProfile(req: PersonalProfileMutation): Promise<PersonalProfileOutcome> {
  return mutatePersonalProfile((body) => api.memberAssistProfileUpdate(body), req);
}

export function toPersonalUpdateMutation(change: PersonalProfileSaveChange): PersonalProfileMutation {
  return {
    expected_revision: change.expected_revision,
    action: "update",
    ...(change.name !== undefined ? { name: change.name ?? "" } : {}),
    ...(change.tone !== undefined ? { tone: change.tone ?? "" } : {}),
    ...(change.look !== undefined ? { look: change.look } : {}),
  };
}

/** Stage 1 onboarding saves Avatar + Name while keeping `bootstrap_state`
 *  `"pending"` when a name is supplied so Stage 2 conversation (`BOOTSTRAP-OWNER`
 *  / `BOOTSTRAP-MEMBER`) starts right away with the Stage 1 card hidden. */
export function toPersonalStage1Mutation(input: {
  expected_revision: number;
  name?: string;
  look: AvatarLook;
}): PersonalProfileMutation {
  const trimmedName = input.name?.trim();
  if (trimmedName) {
    return {
      expected_revision: input.expected_revision,
      action: "update",
      name: trimmedName,
      look: input.look,
    };
  }
  return toPersonalCompleteMutation(input);
}

export function toPersonalCompleteMutation(input: {
  expected_revision: number;
  name?: string;
  look: AvatarLook;
}): PersonalProfileMutation {
  return {
    expected_revision: input.expected_revision,
    action: "complete",
    ...(input.name !== undefined ? { name: input.name } : {}),
    look: input.look,
  };
}

export const LOOK_LABEL: Record<AvatarLook, string> = {
  builder: "Builder",
  guard: "Guard",
  bookkeeper: "Bookkeeper",
  content: "Content",
  designer: "Designer",
  reception: "Reception",
  operations: "Operations",
  support: "Support",
  tester: "Tester",
  robot: "Robot",
  custom: "Custom",
  "whatsapp-cs": "WhatsApp CS",
};

const QUICK_NAMES = ["Nova", "Atlas", "Kai", "Milo"] as const;

export interface HostedPersonalBootstrap {
  bootstrap: string | null;
  identity: IdentityRecord | null;
  resuming: boolean;
  complete: (input: {
    expected_revision: number;
    name?: string;
    look: AvatarLook;
  }) => Promise<PersonalProfileOutcome>;
  defer: (expected_revision: number) => Promise<PersonalProfileOutcome>;
  resume: () => Promise<void>;
}

/** CAD-2269: single-flight personal bootstrap read + fenced mutations for hosted
 *  MasterHome (where `GET /api/master/state` projects `identity` without
 *  `bootstrap_state`). Scoped by session and conversation; disabled on native boards. */
export function useHostedPersonalBootstrap(
  enabled: boolean,
  conversation: string | null,
  observedRevision: number | null,
): HostedPersonalBootstrap {
  const scopeKey = `${sessionKey() ?? ""}:${privateSessionGeneration()}:${conversation ?? ""}`;
  const [state, setState] = useState<{
    scope: string;
    bootstrap: string | null;
    identity: IdentityRecord | null;
  } | null>(null);
  const [resuming, setResuming] = useState(false);
  const gate = useRef<{ inflight: boolean; again: boolean; scope: string }>({
    inflight: false,
    again: false,
    scope: "",
  });
  const alive = useRef(true);
  const current = state !== null && state.scope === scopeKey ? state : null;

  const refreshMaster = useCallback(() => {
    void resources.masterState.refresh();
    if (conversation !== null) void resources.masterConversation(conversation).refresh();
  }, [conversation]);

  const load = useCallback(() => {
    if (!enabled) return;
    const g = gate.current;
    if (g.inflight && g.scope === scopeKey) {
      g.again = true;
      return;
    }
    g.inflight = true;
    g.scope = scopeKey;
    api
      .memberAssistState()
      .then((next) => {
        if (!alive.current || gate.current.scope !== scopeKey) return;
        const parsed = readPersonalIdentity(next);
        const bootstrap = readPersonalBootstrap(next);
        setState({
          scope: scopeKey,
          bootstrap,
          identity: parsed.state === "ready" ? parsed.identity : null,
        });
      })
      .catch(() => undefined)
      .finally(() => {
        if (gate.current.scope !== scopeKey) return;
        gate.current.inflight = false;
        if (gate.current.again && alive.current) {
          gate.current.again = false;
          load();
        }
      });
  }, [enabled, scopeKey]);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (!enabled) return;
    load();
  }, [enabled, load, observedRevision]);

  const runMutation = useCallback(
    async (req: PersonalProfileMutation): Promise<PersonalProfileOutcome> => {
      const outcome = await postPersonalProfile(req);
      if (outcome.ok) {
        setState({
          scope: scopeKey,
          bootstrap: outcome.bootstrap,
          identity: outcome.identity,
        });
        refreshMaster();
        return outcome;
      }
      if (outcome.conflict) {
        load();
        refreshMaster();
      }
      return outcome;
    },
    [scopeKey, refreshMaster, load],
  );

  const complete = useCallback(
    (input: { expected_revision: number; name?: string; look: AvatarLook }) =>
      runMutation(toPersonalStage1Mutation(input)),
    [runMutation],
  );

  const defer = useCallback(
    (expected_revision: number) => runMutation({ expected_revision, action: "defer" }),
    [runMutation],
  );

  const resume = useCallback(async () => {
    if (current === null || current.identity === null || resuming) return;
    setResuming(true);
    await runMutation({ expected_revision: Number(current.identity.revision), action: "resume" });
    setResuming(false);
  }, [current, resuming, runMutation]);

  return useMemo<HostedPersonalBootstrap>(
    () => ({
      bootstrap: current?.bootstrap ?? null,
      identity: current?.identity ?? null,
      resuming,
      complete,
      defer,
      resume,
    }),
    [current, resuming, complete, defer, resume],
  );
}

/** CAD-2269: minimal first-entry setup card for the user's personal assistant.
 *  Avatar + Name + Skip for now — zero required chat turns. */
export function AssistantBootstrapCard({
  identity,
  onComplete,
  onDefer,
}: {
  identity: IdentityRecord;
  onComplete: (input: {
    expected_revision: number;
    name?: string;
    look: AvatarLook;
  }) => Promise<PersonalProfileOutcome>;
  onDefer: (expected_revision: number) => Promise<PersonalProfileOutcome>;
}) {
  const t = useTranslate();
  const headingId = useId();
  const [base, setBase] = useState(identity);
  const [name, setName] = useState(identity.name ?? "");
  const [look, setLook] = useState<AvatarLook>(identity.look);
  const [busy, setBusy] = useState<"complete" | "defer" | null>(null);
  const [unsupported, setUnsupported] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const trimmed = name.trim();
  const dirty = (trimmed === "" ? null : trimmed) !== base.name || look !== base.look;
  const stale = Number(identity.revision) > Number(base.revision);

  useEffect(() => {
    if (stale && !dirty) {
      setBase(identity);
      setName(identity.name ?? "");
      setLook(identity.look);
    }
  }, [stale, dirty, identity]);

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (busy !== null || stale || unsupported) return;
    setBusy("complete");
    setError(null);
    const outcome = await onComplete({
      expected_revision: Number(base.revision),
      ...(trimmed !== "" ? { name: trimmed } : {}),
      look,
    });
    setBusy(null);
    if (!outcome.ok) {
      if (outcome.unsupported) setUnsupported(true);
      setError(t(outcome.error));
    }
  };

  const skip = async () => {
    if (busy !== null || unsupported) return;
    setBusy("defer");
    setError(null);
    const outcome = await onDefer(Number(identity.revision));
    setBusy(null);
    if (!outcome.ok) {
      if (outcome.unsupported) setUnsupported(true);
      setError(t(outcome.error));
    }
  };

  return (
    <section
      className="card assistant-bootstrap"
      aria-labelledby={headingId}
      data-assistant-bootstrap="pending"
    >
      <div className="assistant-bootstrap-head">
        <span className="assistant-face">
          <AgentAvatar slug={look} size={36} still />
        </span>
        <div className="min-w-0">
          <h2 id={headingId} className="assistant-bootstrap-title">
            {t("Name your assistant")}
          </h2>
          <p className="assistant-scope">{t("Private to you in this workspace.")}</p>
        </div>
      </div>

      <form noValidate className="assistant-edit" onSubmit={(event) => void submit(event)}>
        <fieldset className="assistant-looks" disabled={busy !== null || unsupported}>
          <legend className="text-label text-ink-300">{t("Avatar")}</legend>
          <div className="assistant-look-grid">
            {AVATAR_LOOKS.map((option) => (
              <button
                key={option}
                type="button"
                className="assistant-look"
                aria-pressed={look === option}
                aria-label={t(LOOK_LABEL[option])}
                title={t(LOOK_LABEL[option])}
                data-assistant-look={option}
                onClick={() => setLook(option)}
              >
                <span className="assistant-face">
                  <AgentAvatar slug={option} size={34} still />
                </span>
              </button>
            ))}
          </div>
        </fieldset>

        <div className="assistant-field">
          <label className="assistant-field">
            <span>{t("Name")}</span>
            <input
              className="field"
              value={name}
              maxLength={80}
              disabled={busy !== null || unsupported}
              autoComplete="off"
              placeholder={t("e.g. Nova")}
              onChange={(event) => setName(event.target.value)}
            />
          </label>
          <div className="assistant-name-chips">
            {QUICK_NAMES.map((preset) => (
              <button
                key={preset}
                type="button"
                className="chip assistant-name-chip"
                aria-pressed={trimmed === preset}
                disabled={busy !== null || unsupported}
                onClick={() => setName(preset)}
              >
                {preset}
              </button>
            ))}
          </div>
        </div>

        {stale && (
          <>
            <p className="assistant-about-pending" role="status">
              {t("Your assistant identity changed elsewhere. Reload before saving.")}
            </p>
            <div>
              <Button
                type="button"
                size="sm"
                disabled={busy !== null || unsupported}
                onClick={() => {
                  setBase(identity);
                  setName(identity.name ?? "");
                  setLook(identity.look);
                  setError(null);
                }}
              >
                {t("Reload identity")}
              </Button>
            </div>
          </>
        )}

        {error !== null && (
          <p className="assistant-about-error" role="alert">
            {error}
          </p>
        )}

        <div className="assistant-bootstrap-actions">
          <Button
            type="button"
            size="sm"
            variant="ghost"
            loading={busy === "defer"}
            disabled={busy !== null || unsupported}
            onClick={() => void skip()}
          >
            {t("Skip for now")}
          </Button>
          <Button
            type="submit"
            size="sm"
            variant="primary"
            loading={busy === "complete"}
            disabled={busy !== null || stale || unsupported}
          >
            {busy === "complete"
              ? t("Saving…")
              : trimmed !== ""
                ? t("Start with {name}").replace("{name}", trimmed)
                : t("Save assistant")}
          </Button>
        </div>
      </form>
    </section>
  );
}
