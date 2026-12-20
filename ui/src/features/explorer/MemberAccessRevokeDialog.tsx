import { useId } from "react";
import { useTranslate } from "../../lib/locale";
import { IconCheck, IconClose } from "../../ui/icons";
import {
  conversationOf,
  memberName,
  type MemberAccess,
  type MemberAccessConversation,
  type MemberAccessGrant,
} from "./memberAccess";
import { useModal } from "./shared";

/* -------------------------------- dialogs -------------------------------- */

export function RevokeDialog({
  access,
  grant,
  label,
  pending,
  onClose,
  onConfirm,
}: {
  access: MemberAccess;
  grant: MemberAccessGrant;
  /** Readable conversation name, or "an unavailable conversation"; ids stay in the disclosure. */
  label: string;
  pending: boolean;
  onClose: () => void;
  onConfirm: () => void;
}) {
  const t = useTranslate();
  const ref = useModal<HTMLDivElement>(true, onClose);
  const base = useId();
  const conversation = conversationOf(access, grant.conversation_id);
  const name =
    memberName(access, grant.member_sub) ??
    (access.members === null ? t("Member not shown") : t("Member unavailable"));
  return (
    <div className="scrim fixed inset-0 bg-black/50 z-50 grid place-items-center p-4" role="presentation" onClick={onClose}>
      <div
        ref={ref}
        tabIndex={-1}
        className="modal card p-5 max-w-lg w-full ma-dialog"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={`${base}-revoke-h`}
        aria-describedby={`${base}-revoke-d`}
        onClick={(event) => event.stopPropagation()}
      >
        <div className="ma-dialog-head">
          <h3 id={`${base}-revoke-h`}>
            {t("Revoke {name} from {conversation}?").replace("{name}", () => name).replace("{conversation}", () => label)}
          </h3>
          <span className="badge">{t("This conversation only")}</span>
        </div>
        <p id={`${base}-revoke-d`} className="ma-dialog-lead">
          {conversation === null
            ? t("The conversation is no longer listed for this app, but the grant is still recorded. Revoking removes only it; nothing they wrote is deleted.")
            : t("Their page stops showing this conversation at the next stream poll. Nothing they wrote is deleted.")}
        </p>
        <div className="ma-eff">
          <div>
            <h4>
              <IconClose size={12} /> {t("Stops")}
            </h4>
            <ul>
              <li>{t("{conversation} on their page.").replace("{conversation}", () => label)}</li>
              <li>{t("Its turn state and queue.")}</li>
            </ul>
          </div>
          <div>
            <h4>
              <IconCheck size={12} /> {t("Stays")}
            </h4>
            <ul>
              <li>{t("Other conversations of this app.")}</li>
              <li>{t("Project access and private jobs.")}</li>
            </ul>
          </div>
        </div>
        <TargetDisclosure
          access={access}
          conversation={conversation}
          memberSub={grant.member_sub}
          savedGrant={grant}
          dialog
        />
        <div className="ma-dialog-foot">
          <button type="button" className="btn" disabled={pending} onClick={onClose}>
            {t("Cancel")}
          </button>
          <button type="button" className="btn btn-danger" disabled={pending} onClick={onConfirm}>
            {pending ? (
              <>
                <span className="btn-spin" aria-hidden="true" /> {t("Revoking…")}
              </>
            ) : (
              t("Revoke access")
            )}
          </button>
        </div>
      </div>
    </div>
  );
}

/* --------------------------- evidence disclosure -------------------------- */

export function TargetDisclosure({
  access,
  conversation,
  memberSub,
  savedGrant = null,
  dialog = false,
}: {
  access: MemberAccess;
  conversation: MemberAccessConversation | null;
  memberSub?: string | null;
  /** The saved grant row, so an unlisted conversation still shows its exact ids. */
  savedGrant?: MemberAccessGrant | null;
  /** Dialog copy repeats readable effects first; the panel owns the boundaries. */
  dialog?: boolean;
}) {
  const t = useTranslate();
  return (
    <details className={`ma-details${dialog ? " ma-details-dialog" : ""}`}>
      <summary>{dialog ? t("Exact target") : t("Exact target and boundaries")}</summary>
      <div className="ma-details-body">
        <dl className="ma-ident" aria-label={t("Exact grant target")}>
          <div>
            <dt>{t("Install")}</dt>
            <dd className="num">{access.install_id}</dd>
          </div>
          <div>
            <dt>{t("Context")}</dt>
            <dd className="num">{conversation?.context_id ?? savedGrant?.context_id ?? t("none")}</dd>
          </div>
          <div>
            <dt>{t("Conversation")}</dt>
            <dd>
              <b>{conversation === null ? t("Unavailable") : conversation.title?.trim() || (conversation.general ? t("General") : t("Conversation"))}</b>{" "}
              <span className="num">{conversation?.id ?? savedGrant?.conversation_id ?? t("unavailable")}</span>
            </dd>
          </div>
          <div>
            <dt>{savedGrant ? t("Grant's pinned package") : t("Approved package")}</dt>
            <dd className="num">{savedGrant?.install_digest ?? access.digest ?? t("unreadable")}</dd>
          </div>
          {memberSub ? (
            <div>
              <dt>{t("Member subject")}</dt>
              <dd className="num">{memberSub}</dd>
            </div>
          ) : null}
        </dl>
        {!dialog && (
          <ul className="ma-boundaries">
            <li>
              <b>{t("Projects")}</b>
              <span>{t("A grant never implies a project role.")}</span>
            </li>
            <li>
              <b>{t("Private jobs")}</b>
              <span>{t("Stay hidden, even on an issue the member can read.")}</span>
            </li>
            <li className="blocked">
              <b>{t("Private projects")}</b>
              <span>
                {t(
                  "Unavailable in this build until the OS isolation boundary is verified. This page cannot enable them.",
                )}
              </span>
              <span className="badge">{t("Unavailable")}</span>
            </li>
          </ul>
        )}
      </div>
    </details>
  );
}
