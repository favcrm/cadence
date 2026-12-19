import { useEffect, useState, type Dispatch, type SetStateAction } from "react";
import { connectionLabel } from "../../../lib/connections";
import { useTranslate } from "../../../lib/locale";
import type { Connection, HostedAccount } from "../../../lib/types";
import Button from "../../../ui/Button";
import DrawerShell from "../../app-shell/shared/DrawerShell";
import { ConnectionAssetPicker, isAssetPinningProvider } from "../ConnectionAssetPicker";
import {
  connectionNeedsAttention,
  hostedAccountLine,
  hostedTime,
  isSmtpSender,
  pinWord,
  readinessText,
  showsPolicyPanel,
  smtpErrorMessage,
  smtpSummary,
  visibilityBadge,
  type VerificationOutcome,
} from "../connectionsView";
import {
  ConnectionPolicyPanel,
  HostedAccountPanel,
} from "./HostedAccountAndPolicyPanels";
import { RevokeConfirm, RotateForm } from "./RotateAndRevokeForms";
import { SearchConsoleProperty } from "./SearchConsoleProperty";
import { connectionDisconnectHint } from "./shared";

export interface ConnectionDetailActionsState {
  rotating: boolean;
  setRotating: Dispatch<SetStateAction<boolean>>;
  revoking: boolean;
  setRevoking: Dispatch<SetStateAction<boolean>>;
  checking: boolean;
  testing: boolean;
  note: { ok: boolean; warn?: boolean; text: string; suffix?: string } | null;
  verifyNote: VerificationOutcome | null;
  managed: boolean;
  hosted: HostedAccount | null;
  shownCapabilities: string | null;
  verify: { supported: boolean; reason: string };
  testable: boolean;
  entryRequired: boolean;
  check: () => void;
  verifyViaEntry: () => void;
  rotateViaEntry: () => void;
}

export function ConnectionDetailBody({
  row,
  canWrite,
  hostedBoard,
  providerMetaPending,
  toolsLoading = false,
  inDrawer,
  actions,
  onChanged,
  onVisibilityChange,
  onTargetChange,
}: {
  row: Connection;
  canWrite: boolean;
  hostedBoard: boolean;
  providerMetaPending: boolean;
  toolsLoading?: boolean;
  inDrawer: boolean;
  actions: ConnectionDetailActionsState;
  onChanged: () => void;
  onVisibilityChange?: (vis: "personal" | "shared") => void;
  onTargetChange?: (val: string | null) => void;
}) {
  const t = useTranslate();
  const {
    rotating,
    setRotating,
    note,
    verifyNote,
    managed,
    hosted,
    shownCapabilities,
    verify,
    entryRequired,
  } = actions;
  const smtpLine = smtpSummary(row);
  const smtpErr = smtpErrorMessage(row);

  return (
    <div className="conn-detail-stack">
      {!inDrawer && (
        <dl className="conn-tech-dl conn-tech-dl-inline">
          <dt>{t("Account")}</dt>
          <dd>{hosted ? hostedAccountLine(row, hosted) : `${row.provider} · ${row.account}`}</dd>
          {hosted && (
            <>
              <dt>{t("Access")}</dt>
              <dd>
                <span className="chip conn-chip-muted" data-hosted-visibility={hosted.visibility}>
                  {t(visibilityBadge(hosted))}
                </span>
                {hosted.connectedByYou && <> {t("Connected by you")}</>}
              </dd>
              {hosted.connectedAt !== null && (
                <>
                  <dt>{t("Connected")}</dt>
                  <dd>{hostedTime(hosted.connectedAt)}</dd>
                </>
              )}
              <dt>{t("Last used")}</dt>
              <dd>{hosted.lastUsedAt !== null ? hostedTime(hosted.lastUsedAt) : t("not used yet")}</dd>
            </>
          )}
          <dt>{t("Readiness")}</dt>
          <dd>{readinessText(row)}</dd>
          {shownCapabilities && (
            <>
              <dt>{t("Capabilities")}</dt>
              <dd>{shownCapabilities}</dd>
            </>
          )}
        </dl>
      )}

      {(smtpLine || smtpErr) && (
        <section className="conn-section">
          <span className="slabel">{t("Sender")}</span>
          <div className={smtpErr ? "conn-alert" : "conn-group"}>
            {smtpLine && <p className="text-label text-ink-200 break-words m-0">{smtpLine}</p>}
            {smtpErr && (
              <p className="text-label text-fail break-words m-0" role="alert" data-smtp-error={row.smtp_error ?? "unavailable"}>
                {smtpErr}
              </p>
            )}
          </div>
        </section>
      )}

      {hosted && (
        <HostedAccountPanel
          row={row}
          hosted={hosted}
          canWrite={canWrite}
          toolsLoading={toolsLoading}
          onChanged={onChanged}
          onVisibilityChange={onVisibilityChange}
        />
      )}

      {hostedBoard && row.provider === "google_search_console" && (
        <SearchConsoleProperty
          row={row}
          canWrite={canWrite}
          onChanged={onChanged}
          onSelectedChange={onTargetChange}
        />
      )}

      {hostedBoard && isAssetPinningProvider(row.provider) && (
        <ConnectionAssetPicker
          row={row}
          provider={row.provider}
          canWrite={canWrite}
          onSelectedChange={onTargetChange}
        />
      )}

      {note && (
        <p className={`text-label break-words ${note.ok ? "text-ink-300" : note.warn ? "text-warn" : "text-fail"}`} role={note.ok ? "status" : "alert"}>
          {t(note.text)}{note.suffix ? " " + t(note.suffix) : ""}
        </p>
      )}
      {verifyNote && (
        <p
          className={`text-label break-words ${verifyNote.ok ? "text-ink-300" : "text-fail"}`}
          role={verifyNote.ok ? "status" : "alert"}
          data-verify-status={verifyNote.ok ? "success" : verifyNote.stale ? "stale" : "failed"}
        >
          {t(verifyNote.text)}
        </p>
      )}

      {canWrite && managed && rotating && (hostedBoard || !entryRequired) && (
        <div className="conn-group">
          <RotateForm row={row} hostedBoard={hostedBoard} onDone={onChanged} onClose={() => setRotating(false)} />
        </div>
      )}

      {showsPolicyPanel(row, hostedBoard) && (
        <ConnectionPolicyPanel row={row} canWrite={canWrite} onChanged={onChanged} />
      )}

      <section className="conn-section">
        <details className="conn-tech-details">
          <summary>{t("Technical details")}</summary>
          <dl className="conn-tech-dl">
            <dt>{t("Provider")}</dt>
            <dd className="num">{row.provider}</dd>
            <dt>{t("Connection ID")}</dt>
            <dd className="num break-all">{row.id}</dd>
            <dt>{t("Readiness")}</dt>
            <dd>{readinessText(row)}</dd>
            {shownCapabilities && (
              <>
                <dt>{t("Capabilities")}</dt>
                <dd className="num">{shownCapabilities}</dd>
              </>
            )}
            <dt>{t("Credential")}</dt>
            <dd>{row.kind === "builtin" ? t("none — built-in") : `revision ${row.revision ?? "?"}`}</dd>
            {row.scopes.length > 0 && (
              <>
                <dt>{t("Scopes")}</dt>
                <dd className="num">{row.scopes.join(", ")}</dd>
              </>
            )}
            {row.registration_digest && (
              <>
                <dt>{t("Registration")}</dt>
                <dd className="num break-all">{row.registration_digest}</dd>
              </>
            )}
            {!hosted && row.status.reviewed_pin && (
              <>
                <dt>{t("Reviewed pin")}</dt>
                <dd className="num break-all">{row.status.reviewed_pin}</dd>
              </>
            )}
            {!hosted && row.status.reported_pin && (
              <>
                <dt>{t("Reported pin")}</dt>
                <dd className="num break-all">{row.status.reported_pin}</dd>
              </>
            )}
            {!hosted && (
              <>
                <dt>{t("Deployment")}</dt>
                <dd>{pinWord(row.status)}</dd>
                <dt>{t("Remote verification")}</dt>
                <dd>
                  {providerMetaPending
                    ? t("unknown — the service's metadata is still loading")
                    : verify.supported
                      ? t("available")
                      : `unsupported — ${verify.reason}`}
                </dd>
              </>
            )}
          </dl>
          {!hosted && (
            <p className="text-micro text-ink-500 mt-2 px-1 break-words">
              {t("Listing and local configuration reads never contact this account's network. Verification, when offered, is a separate explicit human action on the trusted entry page with a one-use nonce; its result is evidence only — it grants no execution permission and proves no message delivery or sender entitlement.")}
            </p>
          )}
        </details>
      </section>
    </div>
  );
}

export function ConnectionDetailActions({
  row,
  canWrite,
  hostedBoard,
  inDrawer,
  actions,
  onRevoked,
}: {
  row: Connection;
  canWrite: boolean;
  hostedBoard: boolean;
  inDrawer: boolean;
  actions: ConnectionDetailActionsState;
  onRevoked: () => void;
}) {
  const t = useTranslate();
  const {
    setRotating,
    revoking,
    setRevoking,
    checking,
    testing,
    managed,
    testable,
    entryRequired,
    check,
    verifyViaEntry,
    rotateViaEntry,
  } = actions;

  if (canWrite && managed && revoking) {
    return (
      <RevokeConfirm
        row={row}
        onDone={onRevoked}
        onClose={() => setRevoking(false)}
        hostedPlatform={hostedBoard && !isSmtpSender(row)}
        inDrawer={inDrawer}
      />
    );
  }

  return (
    <div className="conn-foot-row">
      {canWrite && hostedBoard && !isSmtpSender(row) && (
        <>
          <Button
            variant="ghost"
            size="sm"
            className="conn-foot-danger"
            onClick={() => {
              setRotating(false);
              setRevoking(true);
            }}
          >
            {t("Disconnect…")}
          </Button>
          <span className="text-micro text-ink-500 break-words">
            {t(connectionDisconnectHint(row.provider))}
          </span>
        </>
      )}
      {canWrite && hostedBoard && isSmtpSender(row) && (
        <div className="flex flex-wrap items-center gap-2">
          <Button
            variant="secondary"
            size="sm"
            onClick={() => {
              setRevoking(false);
              setRotating((v) => !v);
            }}
          >
            {t("Update credentials…")}
          </Button>
          <Button
            variant="ghost"
            size="sm"
            className="conn-foot-danger"
            onClick={() => {
              setRotating(false);
              setRevoking(true);
            }}
          >
            {t("Disconnect…")}
          </Button>
        </div>
      )}
      {canWrite && !hostedBoard && (
        <div className="flex flex-wrap items-center gap-2">
          <Button variant="secondary" size="sm" onClick={check} loading={checking}>
            {checking ? t("Checking…") : t("Check configuration")}
          </Button>
          {testable && (
            <Button
              variant="secondary"
              size="sm"
              onClick={verifyViaEntry}
              loading={testing}
              disabled={testing || checking}
              title={t("Opens the trusted entry page; one explicit sign-in check, no email")}
            >
              {testing ? t("Opening…") : t("Verify sign-in…")}
            </Button>
          )}
          {managed && (
            <>
              <Button
                variant="primary"
                size="sm"
                onClick={rotateViaEntry}
                loading={testing}
                disabled={testing || checking}
              >
                {t("Replace via secure entry…")}
              </Button>
              {!entryRequired && (
                <Button
                  variant="secondary"
                  size="sm"
                  title={t("Legacy direct-input path — explicitly unprotected same-account transport")}
                  onClick={() => {
                    setRevoking(false);
                    setRotating((v) => !v);
                  }}
                >
                  {t("Update credentials…")}
                </Button>
              )}
              <Button
                variant="ghost"
                size="sm"
                className="conn-foot-danger"
                onClick={() => {
                  setRotating(false);
                  setRevoking(true);
                }}
              >
                {t("Disconnect…")}
              </Button>
            </>
          )}
        </div>
      )}
      {!canWrite && managed && (
        <p className="text-micro text-ink-500 m-0">
          {t("Updating credentials and disconnecting are the operator's on an editable board.")}
        </p>
      )}
      {!managed && (
        <p className="text-micro text-ink-500 m-0 break-words">
          {t("Built-in connections are always present — they carry no credential and cannot be edited or disconnected through credential management.")}
        </p>
      )}
    </div>
  );
}

export function ConnectionDetailDrawer({
  row,
  canWrite,
  providerMetaPending = false,
  hostedBoard = false,
  toolsLoading = false,
  actions,
  onClose,
  onChanged,
  onRevoked,
}: {
  row: Connection;
  canWrite: boolean;
  providerMetaPending?: boolean;
  hostedBoard?: boolean;
  toolsLoading?: boolean;
  actions: ConnectionDetailActionsState;
  onClose: () => void;
  onChanged: () => void;
  onRevoked: () => void;
}) {
  const t = useTranslate();
  const { hosted, managed } = actions;
  const [liveVisibility, setLiveVisibility] = useState<"personal" | "shared" | null>(null);
  const [liveTarget, setLiveTarget] = useState<string | null | undefined>(undefined);

  useEffect(() => {
    setLiveVisibility(null);
  }, [row.id, hosted?.visibility]);

  useEffect(() => {
    setLiveTarget(undefined);
  }, [row.id, hosted?.defaultTarget]);

  const title =
    isSmtpSender(row) && row.smtp?.sender
      ? row.smtp.sender
      : (hosted?.label ?? connectionLabel(row));
  const kicker = isSmtpSender(row)
    ? t("Sending account")
    : !managed
      ? t("Built-in connection")
      : t("Connected service");
  const monogram = (title.trim().charAt(0) || row.provider.charAt(0) || "?").toUpperCase();

  const subtitle = hosted
    ? [
        hosted.connectedAt !== null ? t("Connected {date}").replace("{date}", hostedTime(hosted.connectedAt)) : null,
        hosted.connectedByYou ? t("Connected by you") : null,
        hosted.lastUsedAt !== null ? t("Last used {time}").replace("{time}", hostedTime(hosted.lastUsedAt)) : t("not used yet"),
        row.account.trim() !== "" && row.account !== hosted.label ? row.account : null,
      ]
        .filter(Boolean)
        .join(" · ")
    : `${row.provider} · ${row.account}`;

  const needsAttention = connectionNeedsAttention(row);
  const effectiveVisibility = liveVisibility ?? hosted?.visibility ?? null;
  const activeTarget = liveTarget !== undefined ? liveTarget : (hosted?.defaultTarget ?? null);
  const targetPrefix =
    row.provider === "google_search_console"
      ? t("Default")
      : isAssetPinningProvider(row.provider)
        ? t("Pinned")
        : null;

  return (
    <DrawerShell
      kind="connection-detail"
      scrim="board"
      modal
      trapFocus
      size="md"
      className="conn-drawer"
      label={title}
      kicker={kicker}
      avatar={monogram}
      title={title}
      subtitle={subtitle}
      pills={
        <>
          <span className={`chip ${needsAttention ? "conn-chip-warn" : "conn-chip-ok"}`}>
            <span className="conn-chip-dot" aria-hidden="true" />
            {needsAttention ? t("Needs attention") : t("Connected")}
          </span>
          {effectiveVisibility && (
            <span className="chip conn-chip-muted" data-hosted-visibility={effectiveVisibility}>
              {t(effectiveVisibility === "shared" ? "Shared" : "Personal")}
            </span>
          )}
          {activeTarget && targetPrefix && (
            <span
              className="chip conn-chip-accent num truncate max-w-[16rem]"
              title={`${targetPrefix}: ${activeTarget}`}
            >
              {targetPrefix}: {activeTarget}
            </span>
          )}
        </>
      }
      foot={
        <ConnectionDetailActions
          row={row}
          canWrite={canWrite}
          hostedBoard={hostedBoard}
          inDrawer
          actions={actions}
          onRevoked={onRevoked}
        />
      }
      onClose={onClose}
    >
      <ConnectionDetailBody
        row={row}
        canWrite={canWrite}
        hostedBoard={hostedBoard}
        providerMetaPending={providerMetaPending}
        toolsLoading={toolsLoading}
        inDrawer
        actions={actions}
        onChanged={onChanged}
        onVisibilityChange={setLiveVisibility}
        onTargetChange={setLiveTarget}
      />
    </DrawerShell>
  );
}
