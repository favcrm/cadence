import { useEffect, useId, useState } from "react";
import { cache, resources } from "../../lib/resources";
import { EMAIL_CONNECTIONS_HREF } from "../../lib/router";
import type { Connection } from "../../lib/types";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import Select from "../../ui/Select";
import type { Viewer } from "../projects/work";
import ConfirmDialog from "../app-shell/shared/ConfirmDialog";
import { newAudienceId } from "../app-shell/segmentGrammar";
import {
  friendlySendError,
  parseOriginReceipt,
  parseSmtpBinding,
  readSmtpBinding,
  sendClient,
  type SmtpBinding,
} from "../app-shell/sendClient";
import type { HostScope } from "../app-shell/hostActions";
import { workspaceApps, type Installation } from "../workspace-apps/workspaceApps";
import {
  isHostedTransport,
  senderChoices,
  senderLine,
  sendingFrom,
} from "./emailSendingView";
import { useTranslate } from "../../lib/locale";

export interface Target {
  scope: HostScope;
  label: string;
}

/**
 * A disabled or soft-removed install keeps `smtp_custody` but its contexts
 * endpoint answers 404. Legacy/local responses omit the lifecycle fields and
 * mean active.
 */
function activeInstall(install: Installation): boolean {
  if (install.state === "disabled" || install.state === "removed") return false;
  if (install.disabled_at !== undefined && install.disabled_at !== null) return false;
  if (install.removed_at !== undefined && install.removed_at !== null) return false;
  if (install.removed !== undefined && install.removed !== null) return false;
  return true;
}

/** Every active context of an install that declares SMTP sending, flattened. */
async function loadTargets(): Promise<Target[]> {
  const installs = (await workspaceApps.installations()).filter(
    (i) => i.smtp_custody === true && activeInstall(i),
  );
  const out: Target[] = [];
  for (const install of installs) {
    const contexts = await workspaceApps.contexts(install.install_id);
    for (const ctx of contexts.filter((c) => c.state === "active")) {
      out.push({
        scope: { installId: install.install_id, contextId: ctx.id },
        label: appContextLabel(install.title || install.name, ctx.config.label || ctx.id),
      });
    }
  }
  return out;
}

export const targetsResource = cache.resource<Target[]>("email-targets", loadTargets, { freshMs: 5_000 });
const bindingByKey = cache.family("email-binding", (key: string) => {
  const [installId, contextId] = JSON.parse(key) as [string, string];
  return readSmtpBinding({ installId, contextId });
}, { freshMs: 5_000 });

export function bindingResource(scope: HostScope) {
  return bindingByKey(JSON.stringify([scope.installId, scope.contextId]));
}

export function invalidateAccounts() {
  resources.connections.markInvalid();
  cache.invalidate("email-binding");
  cache.invalidate("smtp-connections");
}

// Stored status note: a UI-owned key (plus data), translated at render.
type SendNote = { key: "chosen" | "changed" | "removed" | "origin-cleared" | "origin-set"; value?: string };
function renderNote(note: SendNote | null, t: (english: string) => string): string | null {
  if (!note) return null;
  switch (note.key) {
    case "chosen": return t("Sender chosen.");
    case "changed": return t("Sender changed.");
    case "removed": return t("Sender removed.");
    case "origin-cleared": return t("Your own address was cleared.");
    case "origin-set": return t("Unsubscribe links now use {origin}.").replace("{origin}", () => note.value ?? "");
  }
}

/** "CRM · CRM" says nothing twice; the second part earns its place only by differing. */
function appContextLabel(app: string, context: string): string {
  return app === context ? app : `${app} · ${context}`;
}

export function SenderCard({
  target,
  rows,
  hostedSmtp,
  viewer,
  onClose,
}: {
  target: Target;
  rows: Connection[] | null;
  hostedSmtp: boolean;
  viewer: Viewer;
  onClose: () => void;
}) {
  const t = useTranslate();
  const selectId = useId();
  const canWrite = viewer.operator === true && !viewer.readOnly;
  const [binding, setBinding] = useState<SmtpBinding | null | undefined>(undefined);
  const [error, setError] = useState<string | null>(null);
  const [picked, setPicked] = useState("");
  const [pending, setPending] = useState(false);
  const [note, setNote] = useState<SendNote | null>(null);
  const [confirmRevoke, setConfirmRevoke] = useState(false);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    let live = true;
    setBinding(undefined);
    setError(null);
    const resource = bindingResource(target.scope);
    void resource.refresh().then(() => {
      if (!live) return;
      const state = resource.get();
      if (state.status === "ok") setBinding(state.data);
      else setError(state.error ?? "The sender could not be loaded.");
    });
    return () => { live = false; };
  }, [target.scope.installId, target.scope.contextId, attempt]);

  const { usable, unusable } = senderChoices(rows ?? []);
  const choice = usable.find((r) => r.id === picked) ?? usable.find((r) => binding && r.id === binding.connectionId) ?? usable[0];
  const chosenId = choice?.id ?? "";

  const run = (action: () => Promise<SmtpBinding | null>, ok: SendNote) => {
    setPending(true);
    setError(null);
    setNote(null);
    void action()
      .then((value) => {
        void bindingResource(target.scope).invalidate();
        setBinding(value);
        setNote(ok);
      })
      .catch((e: unknown) => setError(friendlySendError(e)))
      .finally(() => setPending(false));
  };

  const live = sendingFrom(binding);
  return (
    <article className="border-t border-ink-700 first:border-t-0 pt-3 first:pt-0 grid gap-2 min-w-0" aria-label={target.label}>
      {binding === undefined && error === null && (
        <p className="text-label text-ink-400" role="status">{t("Reading the sender…")}</p>
      )}
      {binding === null && (
        <p className="text-label text-ink-400" data-state="unbound">
          {hostedSmtp || rows === null ? t("No sender chosen yet.") : t("No sender chosen yet. Pick one below.")}
        </p>
      )}
      {binding && live !== null && (
        <p className="text-body text-ink-100 break-words" data-state="live">
          {isHostedTransport(binding)
            ? t("Sending via AgenticOS — {live}").replace("{live}", () => live)
            : t("Sending from {live}").replace("{live}", () => live)}{" "}
          <span aria-hidden="true">✓</span>
        </p>
      )}
      {binding && live === null && (
        <p className="text-label text-fail" role="alert" data-state="stale">{rows === null ? t("The chosen sender needs re-checking") : t("The chosen sender needs re-checking. Choose it again below to continue sending.")}</p>
      )}
      {error && (
        <p className="text-label text-fail break-words" role="alert">
          {error}{" "}
          <Button size="sm" disabled={pending} onClick={() => setAttempt((n) => n + 1)}>{t("Retry")}</Button>
        </p>
      )}
      {note && (
        <p className="text-label text-ok" role="status">
          {renderNote(note, t)}
        </p>
      )}
      {unusable.length > 0 && (
        <ul className="grid gap-1" aria-label={t("Senders that cannot be used")}>
          {unusable.map(({ row, reason }) => (
            <li key={row.id} className="text-label text-fail break-words" data-state="sender-unusable">
              {t("{account} can't be used yet. {reason}").replace("{account}", () => String(row.account ?? "")).replace("{reason}", () => String(reason ?? ""))} <Link href={EMAIL_CONNECTIONS_HREF} onClick={onClose}>{t("Manage email accounts")}</Link>.
            </li>
          ))}
        </ul>
      )}
      {rows !== null && usable.length === 0 && (
        <p className="text-label text-ink-500">
          {hostedSmtp ? t("No workspace email account is available.") : t("No email sender is available.")}{" "}
          <Link href={EMAIL_CONNECTIONS_HREF} onClick={onClose}>{t("Manage email accounts")}</Link>.
        </p>
      )}
      {canWrite && error === null && usable.length > 0 && (
        <div className="crm-field-row">
          <div className="crm-field">
            <label className="text-label text-ink-300" htmlFor={selectId}>{t("Send email from")}</label>
            <Select
              id={selectId}
              value={chosenId}
              onChange={setPicked}
              options={usable.map((r) => ({ value: r.id, label: senderLine(r) }))}
              aria-label={t("Send email from")}
              disabled={pending}
              full
            />
          </div>
          <div className="crm-toolbar" style={{ alignSelf: "end" }}>
            {binding === null ? (
              <Button
                size="sm"
                variant="primary"
                loading={pending}
                disabled={pending || chosenId === ""}
                onClick={() =>
                  run(
                    () => sendClient.smtpBind(target.scope, chosenId, newAudienceId("bind")).then(parseSmtpBinding),
                    { key: "chosen" },
                  )
                }
              >{t("Use this sender")}</Button>
            ) : (
              binding && (
                <>
                  {(live === null || chosenId !== binding.connectionId) && (
                  <Button
                    size="sm"
                    variant="primary"
                    loading={pending}
                    disabled={pending || chosenId === "" || (live !== null && chosenId === binding.connectionId)}
                    onClick={() =>
                      run(
                        () => sendClient.smtpRebind(target.scope, chosenId, binding.linkRevision).then(parseSmtpBinding),
                        { key: "changed" },
                      )
                    }
                  >
                    {t("Switch to this sender")}
                  </Button>
                  )}
                  <Button size="sm" variant="danger" disabled={pending} onClick={() => setConfirmRevoke(true)}>{t("Stop using")}</Button>
                </>
              )
            )}
          </div>
        </div>
      )}
      {binding && (
        <details className="text-label text-ink-400" data-details="sender">
          <summary className="cursor-pointer">{t("Details")}</summary>
          <p className="num break-all mt-1">
            {t("link r{linkRevision} · auth r{authRevision} · {state} ·").replace("{linkRevision}", String(binding.linkRevision ?? "")).replace("{authRevision}", String(binding.authRevision ?? "")).replace("{state}", () => String(binding.state ?? ""))} {binding.digest.slice(0, 18)}…
          </p>
        </details>
      )}
      {confirmRevoke && binding && rows !== null && canWrite && error === null && (
        <ConfirmDialog
          title={t("Stop using this sender?")}
          body={
            <p>
              {t("This app can't send or test-send from {address} until a sender is chosen again. A prepared send loses its approval.").replace("{address}", () => String(binding.sender.address ?? ""))}</p>
          }
          confirmLabel={t("Stop using")}
          pending={pending}
          error={null}
          onCancel={() => setConfirmRevoke(false)}
          onConfirm={() => {
            setConfirmRevoke(false);
            run(async () => {
              await sendClient.smtpRevoke(target.scope, binding.linkRevision);
              return null;
            }, { key: "removed" });
          }}
        />
      )}
    </article>
  );
}

/** The daemon-wide unsubscribe origin — set once; every campaign uses it. */
export function OriginCard({ viewer }: { viewer: Viewer }) {
  const t = useTranslate();
  const canWrite = viewer.operator === true && !viewer.readOnly;
  const [origin, setOrigin] = useState<string | null | undefined>(undefined);
  const [stored, setStored] = useState(false);
  const [input, setInput] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<SendNote | null>(null);

  const apply = (value: unknown) => {
    const receipt = parseOriginReceipt(value);
    setOrigin(receipt.unsubscribeOrigin);
    setStored(receipt.stored);
    // The field holds only your own override: saving the default would pin it.
    setInput(receipt.stored ? receipt.unsubscribeOrigin ?? "" : "");
    return receipt;
  };
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    setError(null);
    sendClient.sendOriginShow().then(apply, (e: unknown) => setError(friendlySendError(e)));
  }, [attempt]);

  const save = (value: string | null) => {
    setPending(true);
    setError(null);
    setNote(null);
    // Re-read after writing: only the read says what is now stored, on every board.
    void Promise.resolve()
      .then(() => sendClient.sendOriginSet(value))
      .then(() =>
        // The write landed. A failed read mustn't report it as failed or show the old value.
        sendClient.sendOriginShow().catch(() => ({ unsubscribe_origin: value, stored: value !== null })),
      )
      .then((shown) => {
        const receipt = apply(shown);
        setNote(
          value === null || receipt.unsubscribeOrigin === null
            ? { key: "origin-cleared" }
            : { key: "origin-set", value: receipt.unsubscribeOrigin },
        );
      })
      .catch((e: unknown) => setError(friendlySendError(e)))
      .finally(() => setPending(false));
  };

  return (
    <section aria-label={t("Unsubscribe origin")} className="card px-4 py-4 grid gap-3 min-w-0">
      
      {origin === undefined && error === null ? (
        <p className="text-label text-ink-400" role="status">{t("Reading…")}</p>
      ) : (
        <p className="text-label text-ink-300 break-words">
          {t("Every email's unsubscribe link is built on")}{" "}
          <span className="num">{origin ?? t("nothing — sends refuse until one is set")}</span>
          {stored ? ` ${t("(set here)")}` : origin ? ` ${t("(server default)")}` : ""}.
        </p>
      )}
      {error && (
        <p className="text-label text-fail break-words" role="alert">
          {error}{" "}
          {origin === undefined && (
            <Button size="sm" onClick={() => setAttempt((n) => n + 1)}>{t("Retry")}</Button>
          )}
        </p>
      )}
      {note && (
        <p className="text-label text-ok" role="status">
          {renderNote(note, t)}
        </p>
      )}
      {canWrite && (
        <form noValidate
          className="crm-field-row"
          onSubmit={(e) => {
            e.preventDefault();
            if (input.trim() !== "") save(input);
          }}
        >
          <div className="crm-field">
            <label className="text-label text-ink-300" htmlFor="email-origin">{t("Use a different address (optional)")}</label>
            <input
              id="email-origin"
              className="field"
              value={input}
              onChange={(e) => setInput(e.target.value)}
              maxLength={200}
              autoComplete="off"
              disabled={pending}
              placeholder="https://cadence.example.com"
            />
          </div>
          <div className="crm-toolbar" style={{ alignSelf: "end" }}>
            {input.trim() !== "" && input.trim() !== (stored ? origin ?? "" : "") && (
              <Button type="submit" size="sm" loading={pending} disabled={pending}>{t("Save")}</Button>
            )}
            {stored && (
              <Button size="sm" disabled={pending} onClick={() => save(null)}>{t("Clear")}</Button>
            )}
          </div>
        </form>
      )}
    </section>
  );
}
