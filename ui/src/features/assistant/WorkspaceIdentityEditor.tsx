/** Workspace assistant identity editor and read-only note extracted from
 *  AssistantIdentity.tsx. Depends only on AssistantBootstrap for LOOK_LABEL. */

import { useState, type FormEvent } from "react";
import { useTranslate } from "../../lib/locale";
import Button from "../../ui/Button";
import AgentAvatar from "../agents/AgentAvatar";
import { LOOK_LABEL } from "./AssistantBootstrap";
import { AVATAR_LOOKS, type AvatarLook, type IdentityRecord } from "./identity";

export type WorkspaceIdentityChange = {
  expected_revision: string;
  name?: string | null;
  tone?: string | null;
  look?: AvatarLook;
};

export type WorkspaceSaveResult =
  | { ok: true; identity: IdentityRecord }
  /** Failed responses do not prove rollback across files and params. Read
   *  persisted state before another attempt; never retry automatically. */
  | { ok: false; error: string };

type WorkspaceHandle = {
  canEdit: boolean;
  save: (change: WorkspaceIdentityChange) => Promise<WorkspaceSaveResult>;
} | null;

export function WorkspaceIdentityDetails({
  workspace,
  identity,
}: {
  workspace: WorkspaceHandle;
  identity: IdentityRecord | null;
}) {
  const t = useTranslate();
  return (
    <>
      <p className="assistant-about-note">
        {t("This identity belongs to the workspace, not to its current owner. Changing it never changes permissions.")}
      </p>
      {workspace?.canEdit === true && identity !== null ? (
        <WorkspaceIdentityEditor workspace={workspace} identity={identity} />
      ) : identity === null ? null : (
        <p className="assistant-about-note">{t("Only an operator can change the workspace identity.")}</p>
      )}
    </>
  );
}

export function WorkspaceIdentityEditor({
  workspace,
  identity,
}: {
  workspace: WorkspaceHandle;
  identity: IdentityRecord;
}) {
  const t = useTranslate();
  const [base, setBase] = useState(identity);
  const [name, setName] = useState(identity.name ?? "");
  const [tone, setTone] = useState(identity.tone ?? "");
  const [look, setLook] = useState<AvatarLook>(identity.look);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  // Keep the editor's revision with its draft. A live resource update must
  // never discard unsaved text or silently authorize it against a newer base.
  const stale = String(identity.revision) !== String(base.revision);

  const nextName = name.trim() === "" ? null : name.trim();
  const nextTone = tone.trim() === "" ? null : tone.trim();
  const dirty = nextName !== base.name || nextTone !== base.tone || look !== base.look;

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (workspace === null || pending || !dirty) return;
    setPending(true);
    setError(null);
    setNotice(null);
    const result = await workspace.save({
      expected_revision: String(base.revision),
      ...(nextName !== base.name ? { name: nextName ?? "" } : {}),
      ...(nextTone !== base.tone ? { tone: nextTone ?? "" } : {}),
      ...(look !== base.look ? { look } : {}),
    });
    setPending(false);
    if (!result.ok) {
      setError(result.error);
      return;
    }
    setBase(result.identity);
    setName(result.identity.name ?? "");
    setTone(result.identity.tone ?? "");
    setLook(result.identity.look);
    setNotice(t("Saved. The new identity applies to the next turn."));
  };

  return (
    <form noValidate className="assistant-edit" onSubmit={(event) => void submit(event)}>
      <p className="text-label text-ink-400">
        {t("Operator-only edit. Your personal assistant keeps its own name and preferences.")}
      </p>
      <label className="assistant-field">
        <span>{t("Personality")}</span>
        <textarea
          className="field"
          value={tone}
          rows={3}
          maxLength={240}
          disabled={pending}
          onChange={(event) => setTone(event.target.value)}
          placeholder={t("Neutral, clear and practical")}
        />
      </label>
      <fieldset className="assistant-looks" disabled={pending}>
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
      {stale && (
        <>
          <p className="assistant-about-pending" role="status">
            {t("The workspace identity changed elsewhere. Your draft has been kept. Reload the saved identity before editing again.")}
          </p>
          <Button type="button" size="sm" disabled={pending} onClick={() => {
            setBase(identity);
            setName(identity.name ?? "");
            setTone(identity.tone ?? "");
            setLook(identity.look);
            setError(null);
            setNotice(null);
          }}>
            {t("Reload identity")}
          </Button>
        </>
      )}
      {error !== null && (
        <p className="assistant-about-error" role="alert">
          {`${t("The save could not be confirmed. Refresh to check the saved identity; it was not retried.")} ${error}`}
        </p>
      )}
      {notice !== null && (
        <p className="assistant-about-pending" role="status">
          {notice}
        </p>
      )}
      <div className="assistant-name-row">
        <label className="assistant-field">
          <span>{t("Display name")}</span>
          <input
            className="field"
            value={name}
            maxLength={80}
            disabled={pending}
            autoComplete="off"
            onChange={(event) => setName(event.target.value)}
            placeholder={t("Not named yet")}
          />
        </label>
        <Button type="submit" variant="primary" loading={pending} disabled={pending || !dirty}>
          {pending ? t("Saving…") : t("Save identity")}
        </Button>
      </div>
    </form>
  );
}
