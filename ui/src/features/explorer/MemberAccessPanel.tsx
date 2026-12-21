import { useCallback, useEffect, useId, useRef, useState } from "react";
import { ApiError } from "../../lib/apiError";
import { useTranslate } from "../../lib/locale";
import { IconLock, IconRefresh, IconWarning } from "../../ui/icons";
import { appExplorer } from "../workspace-apps/workspaceApps";
import { appLoadErrorCopy } from "./appErrors";
import {
  activeGrant,
  activeGrants,
  conversationOf,
  grantBlocker,
  grantReceiptMatches,
  grantWriteRefusal,
  memberAccessErrorCopy,
  memberName,
  orphanActiveGrants,
  reasonCopy,
  reasonCopyFor,
  revokeReceiptMatches,
  revokeWriteRefusal,
  MemberAccessUnreadable,
  type MemberAccess,
  type MemberAccessConversation,
  type MemberAccessGrant,
  type RevokeReceipt,
} from "./memberAccess";
import { GrantDialog, GrantRow } from "./MemberAccessGrantDialog";
import { RevokeDialog, TargetDisclosure } from "./MemberAccessRevokeDialog";
import "./explorer.css";

/**
 * CAD-2215: the operator's exact-conversation member access on the Manage
 * page. One grant is one named workspace member plus one exact app
 * conversation; there is no app-wide or context-wide grant, and this panel
 * never claims one.
 *
 * The daemon is the authority. This panel:
 *  - renders only what `GET …/member-access` returned, validating it first
 *    (`memberAccess.ts`): an unreadable answer is an error, not an empty list;
 *  - offers a grant only when the answer carries the verified live roster and
 *    an approved digest, and re-reads that state immediately before writing;
 *  - sends the exact `(member_sub, conversation_id, expected_digest)` triple
 *    and treats a lost or malformed receipt as unconfirmed, never success;
 *  - cannot mutate anything for a viewer that is not an operator — Manage
 *    already refuses non-operators, and every control here re-checks.
 */

type Phase =
  | { kind: "loading" }
  | { kind: "readonly" }
  | { kind: "unsupported" }
  | { kind: "blocked"; message: string }
  | { kind: "error"; message: string }
  | { kind: "ready"; data: MemberAccess };

type Dialog =
  | { kind: "grant"; conversationId: string; digest: string }
  | { kind: "revoke"; grant: MemberAccessGrant; label: string };

type Notice = {
  tone: "ok" | "info" | "warn";
  text: string;
  /** Interrupt immediately (refusals); otherwise polite. */
  alert?: boolean;
};

type Pending = { kind: "grant" | "revoke"; conversationId: string; memberSub: string } | null;

type Unconfirmed = { kind: "grant" | "revoke"; conversationId: string; memberSub: string };

export default function MemberAccessPanel({
  installId,
  operator,
}: {
  installId: string;
  /** `ManageApp`'s own operator gate: `viewer.operator === true && !readOnly`. */
  operator: boolean;
}) {
  const t = useTranslate();
  const [phase, setPhase] = useState<Phase>({ kind: "loading" });
  const [attempt, setAttempt] = useState(0);
  const [conversationId, setConversationId] = useState<string | null>(null);
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const [pending, setPending] = useState<Pending>(null);
  const [notice, setNotice] = useState<Notice | null>(null);
  const [unconfirmed, setUnconfirmed] = useState<Unconfirmed | null>(null);
  const busy = useRef(false);
  const panelRef = useRef<HTMLElement>(null);
  const dialogOpen = useRef(false);
  const titleId = `${useId()}-member-access-title`;

  const retry = useCallback(() => setAttempt((n) => n + 1), []);

  useEffect(() => {
    if (!operator) {
      setPhase({ kind: "readonly" });
      return;
    }
    const controller = new AbortController();
    let live = true;
    setPhase({ kind: "loading" });
    setNotice(null);
    setDialog(null);
    setPending(null);
    setUnconfirmed(null);
    busy.current = false;
    void appExplorer.memberAccess(installId, controller.signal)
      .then((data) => {
        if (!live || controller.signal.aborted) return;
        if (data.install_id !== installId) {
          setPhase({ kind: "error", message: "The board answered about a different app. Nothing was changed." });
          return;
        }
        setPhase({ kind: "ready", data });
        setConversationId((prev) =>
          prev && data.conversations.some((row) => row.id === prev) ? prev : data.conversations[0]?.id ?? null,
        );
      })
      .catch((cause: unknown) => {
        if (!live || controller.signal.aborted) return;
        if (cause instanceof ApiError && cause.status === 501) {
          setPhase({ kind: "unsupported" });
          return;
        }
        const denied = cause instanceof ApiError && (cause.status === 401 || cause.status === 403);
        const known = cause instanceof ApiError ? reasonCopyFor(cause.code) : null;
        setPhase(
          denied
            ? { kind: "blocked", message: "This session can't read member access. Nothing was changed." }
            : {
                kind: "error",
                message:
                  known !== null
                    ? t(known)
                    : appLoadErrorCopy(cause, "Couldn't read the member access list. Try again in a moment."),
              },
        );
      });
    return () => {
      live = false;
      controller.abort();
    };
  }, [installId, attempt, operator]);

  // Closing a dialog whose opener row is gone must not leave focus on <body>.
  useEffect(() => {
    if (dialog !== null) {
      dialogOpen.current = true;
      return;
    }
    if (!dialogOpen.current) return;
    dialogOpen.current = false;
    const active = document.activeElement;
    if (active === null || active === document.body) {
      panelRef.current?.querySelector<HTMLButtonElement>("[data-ma-add]")?.focus();
    }
  }, [dialog]);

  const adopt = useCallback((data: MemberAccess) => {
    setPhase({ kind: "ready", data });
    setConversationId((prev) =>
      prev && data.conversations.some((row) => row.id === prev) ? prev : data.conversations[0]?.id ?? null,
    );
  }, []);

  /** Post-write read: null when the list could not be read, so nothing is assumed. */
  const readBack = useCallback(async (): Promise<MemberAccess | null> => {
    try {
      const data = await appExplorer.memberAccess(installId);
      return data.install_id === installId ? data : null;
    } catch {
      return null;
    }
  }, [installId]);

  const canWrite = operator && phase.kind === "ready" && pending === null && unconfirmed === null;
  const data = phase.kind === "ready" ? phase.data : null;
  const blocker = data ? grantBlocker(data) : null;
  const orphans = data ? orphanActiveGrants(data) : [];
  const selected = data && conversationId ? conversationOf(data, conversationId) : null;
  const convLabel = (conversation: MemberAccessConversation | null): string =>
    conversation === null
      ? t("this conversation")
      : conversation.title?.trim() || (conversation.general ? t("General") : t("Conversation"));

  /* ------------------------------- grants -------------------------------- */

  const performGrant = async (memberSub: string) => {
    if (busy.current || phase.kind !== "ready" || dialog?.kind !== "grant") return;
    const { conversationId: conv, digest } = dialog;
    busy.current = true;
    setPending({ kind: "grant", conversationId: conv, memberSub });
    setNotice(null);
    const who =
      memberName(phase.data, memberSub) ??
      (phase.data.members === null ? t("the member on this grant") : t("the unavailable member"));
    try {
      // Authoritative re-read immediately before the write: the exact
      // conversation, the still-current roster entry and the pinned digest
      // must all still hold.
      let fresh: MemberAccess;
      try {
        fresh = await appExplorer.memberAccess(installId);
      } catch {
        setDialog(null);
        setNotice({
          tone: "warn",
          alert: true,
          text: t("The access list couldn't be re-read, so nothing was granted. Try again."),
        });
        return;
      }
      if (fresh.install_id !== installId) {
        setDialog(null);
        setNotice({ tone: "warn", alert: true, text: t("The board answered about a different app. Nothing was granted.") });
        return;
      }
      adopt(fresh);
      const refusal = grantWriteRefusal(fresh, { conversationId: conv, memberSub, digest });
      if (refusal !== null) {
        setDialog(null);
        setNotice({ tone: "warn", alert: true, text: t(refusal) });
        return;
      }

      let receipt: MemberAccessGrant | null = null;
      let receiptUnreadable = false;
      let failure: unknown = null;
      try {
        receipt = await appExplorer.grantMemberAccess(installId, {
          member_sub: memberSub,
          conversation_id: conv,
          expected_digest: digest,
        });
      } catch (cause) {
        if (cause instanceof MemberAccessUnreadable) receiptUnreadable = true;
        else failure = cause;
      }
      // The receipt must name THIS request before it counts as evidence.
      const bound = receipt !== null && grantReceiptMatches(receipt, { installId, conversationId: conv, memberSub, digest });
      const confirmed = await readBack();
      setDialog(null);
      if (confirmed === null) {
        setUnconfirmed({ kind: "grant", conversationId: conv, memberSub });
        setNotice({
          tone: "warn",
          text: t(
            "The write's outcome couldn't be confirmed, so nothing is assumed. Read the access list again before acting.",
          ),
        });
        return;
      }
      adopt(confirmed);
      const row = activeGrant(confirmed, conv, memberSub);
      const refused = failure instanceof ApiError && failure.status >= 400 && failure.status < 500;
      const where = convLabel(conversationOf(confirmed, conv));
      const unavailableRecorded = {
        tone: "warn" as const,
        alert: true,
        text: t(
          "{name} is recorded on {conversation}, but the grant is unavailable: {reason} Review the row and revoke it if it should not stay.",
        )
          .replace("{name}", () => who)
          .replace("{conversation}", () => where)
          .replace("{reason}", () => t(reasonCopy(row?.reason ?? ""))),
      };

      // A receipt for another target is never success, even if a concurrent
      // actor changed the list while the write was in flight.
      if (receipt !== null && !bound) {
        setUnconfirmed({ kind: "grant", conversationId: conv, memberSub });
        setNotice({
          tone: "warn",
          alert: true,
          text: t(
            "The board's receipt for this grant named a different target, so nothing is assumed. Read the access list again before acting.",
          ),
        });
        return;
      }
      if (bound) {
        if (row !== null && row.usable) {
          setNotice({
            tone: "ok",
            text: t("Grant recorded for {name} on {conversation}. Other conversations, projects, and jobs are unchanged.")
              .replace("{name}", () => who)
              .replace("{conversation}", () => where),
          });
          return;
        }
        if (row !== null) {
          setNotice(unavailableRecorded);
          return;
        }
        setUnconfirmed({ kind: "grant", conversationId: conv, memberSub });
        setNotice({
          tone: "warn",
          text: t(
            "The grant was recorded but the list doesn't show it. Nothing is assumed — read the list again before retrying.",
          ),
        });
        return;
      }
      if (receiptUnreadable) {
        if (row !== null && row.usable) {
          setNotice({
            tone: "warn",
            text: t("The receipt couldn't be read, but re-reading shows an active grant for {name} on {conversation}.")
              .replace("{name}", () => who)
              .replace("{conversation}", () => where),
          });
          return;
        }
        if (row !== null) {
          setNotice(unavailableRecorded);
          return;
        }
        setUnconfirmed({ kind: "grant", conversationId: conv, memberSub });
        setNotice({
          tone: "warn",
          text: t(
            "The receipt couldn't be read and the list doesn't show the grant. Nothing is assumed — read the list again before retrying.",
          ),
        });
        return;
      }
      if (refused) {
        setNotice(
          row !== null
            ? {
                tone: "warn",
                alert: true,
                text: t(
                  "The grant was refused. The list does show {name} on {conversation} — that may be a separate change; review it before relying on it.",
                )
                  .replace("{name}", () => who)
                  .replace("{conversation}", () => where),
              }
            : { tone: "warn", alert: true, text: t(memberAccessErrorCopy(failure, "The grant was refused. Nothing was granted.")) },
        );
        return;
      }
      if (row !== null) {
        setNotice({
          tone: "warn",
          alert: true,
          text: row.usable
            ? t("The answer was lost, but re-reading shows an active grant for {name} on {conversation}. Whether this request caused it is unconfirmed.")
                .replace("{name}", () => who)
                .replace("{conversation}", () => where)
            : t("The answer was lost, but re-reading shows a grant for {name} on {conversation} that is unavailable: {reason} Whether this request caused it is unconfirmed.")
                .replace("{name}", () => who)
                .replace("{conversation}", () => where)
                .replace("{reason}", () => t(reasonCopy(row.reason))),
        });
        return;
      }
      setUnconfirmed({ kind: "grant", conversationId: conv, memberSub });
      setNotice({
        tone: "warn",
        text: t("The answer was lost, and re-reading shows no grant for {name} on {conversation}. Whether this request reached the board is unconfirmed.")
          .replace("{name}", () => who)
          .replace("{conversation}", () => where),
      });
    } finally {
      busy.current = false;
      setPending(null);
    }
  };

  const performRevoke = async () => {
    if (busy.current || phase.kind !== "ready" || dialog?.kind !== "revoke") return;
    const { grant, label: where } = dialog;
    const conv = grant.conversation_id;
    const memberSub = grant.member_sub;
    busy.current = true;
    setPending({ kind: "revoke", conversationId: conv, memberSub });
    setNotice(null);
    const who =
      memberName(phase.data, memberSub) ??
      (phase.data.members === null ? t("the member on this grant") : t("the unavailable member"));
    try {
      // Revoke needs no roster and no listed conversation: the exact saved
      // active grant is what must still exist. That is the only way an
      // archived or detached conversation's grant can be withdrawn.
      let fresh: MemberAccess;
      try {
        fresh = await appExplorer.memberAccess(installId);
      } catch {
        setDialog(null);
        setNotice({
          tone: "warn",
          alert: true,
          text: t("The access list couldn't be re-read, so nothing was revoked. Try again."),
        });
        return;
      }
      if (fresh.install_id !== installId) {
        setDialog(null);
        setNotice({ tone: "warn", alert: true, text: t("The board answered about a different app. Nothing was revoked.") });
        return;
      }
      adopt(fresh);
      const refusal = revokeWriteRefusal(fresh, { conversationId: conv, memberSub });
      if (refusal !== null) {
        setDialog(null);
        setNotice({ tone: "warn", alert: true, text: t(refusal) });
        return;
      }

      let receipt: RevokeReceipt | null = null;
      let receiptUnreadable = false;
      let failure: unknown = null;
      try {
        receipt = await appExplorer.revokeMemberAccess(installId, { member_sub: memberSub, conversation_id: conv });
      } catch (cause) {
        if (cause instanceof MemberAccessUnreadable) receiptUnreadable = true;
        else failure = cause;
      }
      // The receipt must name THIS member and THIS conversation's tombstone.
      const bound = receipt !== null && revokeReceiptMatches(receipt, { installId, conversationId: conv, memberSub });
      const confirmed = await readBack();
      setDialog(null);
      if (confirmed === null) {
        setUnconfirmed({ kind: "revoke", conversationId: conv, memberSub });
        setNotice({
          tone: "warn",
          text: t(
            "The revoke's outcome couldn't be confirmed, so nothing is assumed. Read the access list again before acting.",
          ),
        });
        return;
      }
      adopt(confirmed);
      const stillThere = activeGrant(confirmed, conv, memberSub) !== null;
      const refused = failure instanceof ApiError && failure.status >= 400 && failure.status < 500;

      if (receipt !== null && !bound) {
        setUnconfirmed({ kind: "revoke", conversationId: conv, memberSub });
        setNotice({
          tone: "warn",
          alert: true,
          text: t(
            "The board's receipt for this revoke named a different target, so nothing is assumed. Read the access list again before acting.",
          ),
        });
        return;
      }
      if (bound) {
        if (!stillThere) {
          setNotice({
            tone: "info",
            text: t(
              "Revoked {name} from {conversation}. Their page stops showing it at the next poll, and nothing they wrote was deleted.",
            )
              .replace("{name}", () => who)
              .replace("{conversation}", () => where),
          });
          return;
        }
        setUnconfirmed({ kind: "revoke", conversationId: conv, memberSub });
        setNotice({
          tone: "warn",
          text: t(
            "The revoke was recorded but the list still shows that active grant. Nothing is assumed — read the list again before retrying.",
          ),
        });
        return;
      }
      if (receiptUnreadable) {
        if (!stillThere) {
          setNotice({
            tone: "warn",
            text: t("The receipt couldn't be read, but re-reading shows no active grant for {name} on {conversation}.")
              .replace("{name}", () => who)
              .replace("{conversation}", () => where),
          });
          return;
        }
        setUnconfirmed({ kind: "revoke", conversationId: conv, memberSub });
        setNotice({
          tone: "warn",
          text: t(
            "The receipt couldn't be read and the list still shows that active grant. Nothing is assumed — read the list again before retrying.",
          ),
        });
        return;
      }
      if (refused) {
        setNotice(
          stillThere
            ? { tone: "warn", alert: true, text: t(memberAccessErrorCopy(failure, "The revoke was refused. Nothing was changed.")) }
            : {
                tone: "warn",
                alert: true,
                text: t(
                  "The revoke was refused, but the list no longer shows an active grant for {name} on {conversation}. Review it before relying on it.",
                )
                  .replace("{name}", () => who)
                  .replace("{conversation}", () => where),
              },
        );
        return;
      }
      // Lost or 5xx answer: state what the re-read actually shows; the
      // request's own effect stays unconfirmed either way.
      if (stillThere) {
        setUnconfirmed({ kind: "revoke", conversationId: conv, memberSub });
        setNotice({
          tone: "warn",
          alert: true,
          text: t(
            "The answer was lost, and re-reading still shows an active grant for {name} on {conversation}. Whether this request reached the board is unconfirmed.",
          )
            .replace("{name}", () => who)
            .replace("{conversation}", () => where),
        });
        return;
      }
      setNotice({
        tone: "warn",
        text: t(
          "The answer was lost, but re-reading shows no active grant for {name} on {conversation}. Whether this request caused that is unconfirmed.",
        )
          .replace("{name}", () => who)
          .replace("{conversation}", () => where),
      });
    } finally {
      busy.current = false;
      setPending(null);
    }
  };

  /* ------------------------------- markup -------------------------------- */

  return (
    <section className="card ma-panel" aria-labelledby={titleId} ref={panelRef}>
      <div className="ma-head">
        <div>
          <p className="slabel ma-operator">
            <IconLock size={12} /> {t("Operator only")}
          </p>
          <h2 id={titleId}>{t("Member access")}</h2>
          <p className="ma-lead">
            {t("Each grant is one member and one conversation. Projects and private jobs are not affected.")}
          </p>
        </div>
        {operator && phase.kind !== "unsupported" && (
          <div className="ma-head-actions">
            <button
              type="button"
              className="btn btn-primary btn-sm"
              data-ma-add
              disabled={!canWrite || blocker !== null || selected === null}
              title={
                blocker !== null
                  ? t(reasonCopy(blocker))
                  : !canWrite
                    ? t("Wait for the access list to be checked")
                    : undefined
              }
              onClick={() => {
                if (!data || !selected || data.digest === null || !canWrite) return;
                setDialog({ kind: "grant", conversationId: selected.id, digest: data.digest });
              }}
            >
              {t("Add member…")}
            </button>
          </div>
        )}
      </div>

      {phase.kind === "readonly" && (
        <p className="ma-lead mt-2">{t("Only a workspace operator can view or change member access.")}</p>
      )}

      {notice && (
        <div className={`alert ${notice.tone} ma-notice`} role={notice.alert ? "alert" : "status"}>
          <IconWarning size={14} />
          <div>{notice.text}</div>
        </div>
      )}
      {unconfirmed && (
        <div className="alert warn ma-notice" role="status">
          <IconWarning size={14} />
          <div>
            <b>{t("Checking the outcome.")}</b>{" "}
            {t("The last write is unconfirmed. Read the access list again before changing anything else.")}{" "}
            <button type="button" className="btn btn-sm" onClick={retry}>
              {t("Read again")}
            </button>
          </div>
        </div>
      )}

      {phase.kind === "loading" && (
        <div className="ma-toolbar">
          <p className="ma-count" role="status">
            {t("Reading the member access list…")}
          </p>
        </div>
      )}

      {phase.kind === "unsupported" && (
        <p className="ma-count" role="status">{t("This workspace does not support managing app conversation access here.")}</p>
      )}

      {phase.kind === "blocked" && (
        <div className="ma-blocked-note" role="status">
          <IconWarning size={14} />
          <div>
            <b>{t("Member access is unavailable right now.")}</b>
            <ul>
              <li>{t(phase.message)}</li>
              <li>{t("Nothing was changed. Existing grants keep whatever the board last confirmed.")}</li>
            </ul>
            <button type="button" className="btn btn-sm" onClick={retry}>
              <IconRefresh size={12} /> {t("Retry the access check")}
            </button>
          </div>
        </div>
      )}

      {phase.kind === "error" && (
        <div className="ma-error" role="alert">
          <h4>
            <IconWarning size={14} /> {t("Couldn't read the member access list")}
          </h4>
          <p>{t(phase.message)}</p>
          <p>{t("Nothing was changed — an unreadable answer is not an empty list.")}</p>
          <button type="button" className="btn btn-sm" onClick={retry}>
            <IconRefresh size={12} /> {t("Try again")}
          </button>
        </div>
      )}

      {data && (
        <>
          <fieldset className="ma-target">
            <legend className="slabel">{t("Conversation")}</legend>
            <div className="ma-convs" role="radiogroup" aria-label={t("Conversation to manage")}>
              {data.conversations.map((conversation, index) => {
                const checked = conversation.id === conversationId;
                const count = activeGrants(data, conversation.id).length;
                return (
                  <button
                    key={conversation.id}
                    type="button"
                    role="radio"
                    aria-checked={checked}
                    tabIndex={checked ? 0 : -1}
                    className="ma-conv"
                    disabled={pending !== null}
                    onClick={() => {
                      if (pending !== null) return;
                      setConversationId(conversation.id);
                      setNotice(null);
                    }}
                    onKeyDown={(event) => {
                      if (pending !== null) return;
                      const total = data.conversations.length;
                      let next: number | null = null;
                      if (event.key === "ArrowRight" || event.key === "ArrowDown") next = (index + 1) % total;
                      else if (event.key === "ArrowLeft" || event.key === "ArrowUp") next = (index - 1 + total) % total;
                      else if (event.key === "Home") next = 0;
                      else if (event.key === "End") next = total - 1;
                      if (next === null) return;
                      event.preventDefault();
                      setConversationId(data.conversations[next].id);
                      const group = event.currentTarget.parentElement;
                      group?.querySelectorAll<HTMLButtonElement>("[role='radio']")[next]?.focus();
                    }}
                  >
                    <span className="ma-conv-name">{convLabel(conversation)}</span>
                    <span className="ma-conv-meta">
                      {(count === 1 ? t("{count} active grant") : t("{count} active grants")).replace(
                        "{count}",
                        String(count),
                      )}{" "}
                      ·{" "}
                      {conversation.context_id ? t("app context") : t("no context")}
                    </span>
                  </button>
                );
              })}
            </div>
          </fieldset>

          {blocker !== null && (
            <p className="ma-blocked-inline" role="status">
              {t(reasonCopy(blocker))}
            </p>
          )}

          <div className="ma-toolbar">
            <p className="ma-count" role="status">
              {selected === null
                ? t("No conversation to manage.")
                : activeGrants(data, selected.id).length === 0
                  ? t("No active grants for {conversation}.").replace("{conversation}", () => convLabel(selected))
                  : activeGrants(data, selected.id).length === 1
                    ? t("{count} active grant for {conversation}.")
                        .replace("{count}", "1")
                        .replace("{conversation}", () => convLabel(selected))
                    : t("{count} active grants for {conversation}.")
                        .replace("{count}", String(activeGrants(data, selected.id).length))
                        .replace("{conversation}", () => convLabel(selected))}
            </p>
          </div>

          {selected === null ? (
            <div className="ma-empty" role="status">
              <p className="ma-empty-title">{t("This app has no conversation yet.")}</p>
              <p>{t("Member access needs an app conversation to name.")}</p>
            </div>
          ) : activeGrants(data, selected.id).length === 0 ? (
            <div className="ma-empty" role="status">
              <p className="ma-empty-title">
                {t("No active grants for {conversation} yet.").replace("{conversation}", () => convLabel(selected))}
              </p>
              <p>{t("Only you, the operator, can open it.")}</p>
              {operator && (
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  disabled={!canWrite || blocker !== null}
                  onClick={() => {
                    if (!data || !selected || data.digest === null || !canWrite) return;
                    setDialog({ kind: "grant", conversationId: selected.id, digest: data.digest });
                  }}
                >
                  {t("Add the first member…")}
                </button>
              )}
            </div>
          ) : (
            <ul className="ma-list" aria-label={t("Saved member grants for {conversation}").replace("{conversation}", () => convLabel(selected))}>
              {activeGrants(data, selected.id).map((grant) => (
                <GrantRow
                  key={`${grant.conversation_id}\u0000${grant.member_sub}`}
                  grant={grant}
                  name={memberName(data, grant.member_sub)}
                  grantedBy={memberName(data, grant.granted_by)}
                  conversationLabel={convLabel(selected)}
                  rosterKnown={data.members !== null}
                  operator={operator}
                  canRevoke={canWrite}
                  onRevoke={() => setDialog({ kind: "revoke", grant, label: convLabel(selected) })}
                />
              ))}
            </ul>
          )}

          {orphans.length > 0 && (
            <section className="ma-orphans" aria-labelledby={`${titleId}-orphans`}>
              <h3 id={`${titleId}-orphans`}>{t("Grants for unavailable conversations")}</h3>
              <p className="ma-lead">
                {t(
                  "These conversations are no longer listed for this app, but these grants are still recorded. Revoking one removes only that saved grant; nothing else changes.",
                )}
              </p>
              <ul className="ma-list" aria-label={t("Grants for unavailable conversations")}>
                {orphans.map((grant) => (
                  <GrantRow
                    key={`orphan-${grant.conversation_id}\u0000${grant.member_sub}`}
                    grant={grant}
                    name={memberName(data, grant.member_sub)}
                    grantedBy={memberName(data, grant.granted_by)}
                    conversationLabel={t("an unavailable conversation")}
                    rosterKnown={data.members !== null}
                    operator={operator}
                    canRevoke={canWrite}
                    onRevoke={() => setDialog({ kind: "revoke", grant, label: t("an unavailable conversation") })}
                  />
                ))}
              </ul>
            </section>
          )}

          <p className="ma-foot">
            {t(
              "Revoking removes this conversation from their page without deleting their messages or changing their projects. A grant works only while the member is signed in. Private projects stay unavailable in this build.",
            )}
          </p>

          <TargetDisclosure access={data} conversation={selected} dialog={false} />
        </>
      )}

      {dialog?.kind === "grant" && data && (
        <GrantDialog
          access={data}
          conversation={conversationOf(data, dialog.conversationId)}
          pending={pending !== null}
          onClose={() => setDialog(null)}
          onConfirm={(memberSub) => void performGrant(memberSub)}
        />
      )}
      {dialog?.kind === "revoke" && data && (
        <RevokeDialog
          access={data}
          grant={dialog.grant}
          label={dialog.label}
          pending={pending !== null}
          onClose={() => setDialog(null)}
          onConfirm={() => void performRevoke()}
        />
      )}
    </section>
  );
}
