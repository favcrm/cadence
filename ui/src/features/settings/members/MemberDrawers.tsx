import { useState } from "react";
import { ApiError } from "../../../lib/apiError";
import { useLocale, useTranslate } from "../../../lib/locale";
import Button from "../../../ui/Button";
import Select from "../../../ui/Select";
import DrawerShell from "../../app-shell/shared/DrawerShell";
import {
  boardWrite,
  displayName,
  expiryText,
  initials,
  inviteFailure,
  isRecord,
  joinedText,
  parseInvitePayload,
  parseMember,
  projectDisplayName,
  projectRoleLabel,
  removeFailure,
  revokeFailure,
  roleFailure,
  roleName,
  useConfirmEscape,
  type Invite,
  type Member,
  type Role,
} from "./membersModel";

export function MemberDrawer({
  member,
  soleOwner,
  onClose,
  onSaved,
  onRemoved,
}: {
  member: Member;
  soleOwner: boolean;
  onClose: () => void;
  onSaved: (member: Member) => void;
  onRemoved: (member: Member) => void;
}) {
  const t = useTranslate();
  const { formatDate } = useLocale();
  const [role, setRole] = useState<Role>(member.role);
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const name = displayName(member, t);
  const dirty = role !== member.role;
  const joined = joinedText(member.joinedAt, formatDate);

  useConfirmEscape(confirming, () => setConfirming(false));

  const save = async () => {
    if (!dirty || busy) return;
    setBusy(true);
    setError(null);
    try {
      const result = await boardWrite("/api/team/members/role", { user_id: member.userId, role });
      if (!isRecord(result)) throw new Error("unexpected role answer");
      const updated = parseMember(result.member);
      onSaved(updated);
      onClose();
    } catch (failure) {
      setError(roleFailure(failure, t));
    } finally {
      setBusy(false);
    }
  };

  const remove = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const result = await boardWrite("/api/team/members/remove", { user_id: member.userId });
      // The board names who it removed; anything else is not this removal.
      if (!isRecord(result) || result.removed !== member.userId)
        throw new Error("unexpected removal answer");
      onRemoved(member);
      onClose();
    } catch (failure) {
      setError(removeFailure(failure, t));
    } finally {
      setBusy(false);
    }
  };

  const body = (
    <div className="members-drawer">
      <dl className="members-dl">
        <dt>{t("Email")}</dt>
        <dd>{member.email ?? t("Not recorded")}</dd>
        <dt>{t("Joined")}</dt>
        <dd>
          {joined ? <time dateTime={member.joinedAt}>{joined}</time> : t("Not recorded")}
        </dd>
      </dl>

      {soleOwner ? (
        <div className="members-field">
          <p className="slabel">{t("Role")}</p>
          <p className="members-role-text">{t("Owner")}</p>
          <p className="members-field-note">{t("The only owner. Make someone else an owner before changing this.")}</p>
        </div>
      ) : (
        <div className="members-field">
          <label className="members-field-label" htmlFor="member-role">
            {t("Role")}
          </label>
          <Select
            id="member-role"
            full
            value={role}
            disabled={busy}
            aria-label={t("Role")}
            options={[
              { value: "member", label: t("Member: works on the board") },
              { value: "owner", label: t("Owner: also manages members and settings") },
            ]}
            onChange={(value) => setRole(value as Role)}
          />
        </div>
      )}

      {error && (
        <p className="members-field-error" role="alert">
          {error}
        </p>
      )}

      {!soleOwner && !confirming && (
        <button type="button" className="members-danger" onClick={() => setConfirming(true)}>
          {t("Remove from workspace")}
        </button>
      )}
    </div>
  );

  const foot = confirming ? (
    <div className="members-confirm">
      <span className="members-confirm-text">
        {t("Remove {name}? They lose access straight away. Their work stays on the board.").replace(
          "{name}",
          () => name,
        )}
      </span>
      <div className="members-confirm-actions">
        <Button variant="ghost" size="sm" disabled={busy} onClick={() => setConfirming(false)}>
          {t("Cancel")}
        </Button>
        <Button variant="danger" size="sm" loading={busy} onClick={() => void remove()}>
          {t("Remove")}
        </Button>
      </div>
    </div>
  ) : dirty ? (
    <div className="members-foot-actions">
      <Button variant="ghost" size="sm" disabled={busy} onClick={onClose}>
        {t("Discard")}
      </Button>
      <Button variant="primary" size="sm" loading={busy} onClick={() => void save()}>
        {busy ? t("Saving…") : t("Save")}
      </Button>
    </div>
  ) : null;

  return (
    <DrawerShell
      kind="member"
      scrim="board"
      modal
      trapFocus
      size="md"
      preventClose={busy}
      label={name}
      title={name}
      avatar={initials(member.name, member.email)}
      foot={foot}
      onClose={onClose}
    >
      {body}
    </DrawerShell>
  );
}

export function InviteDrawer({
  invite,
  projectNames,
  onClose,
  onRevoked,
  onResent,
  onUndelivered,
  onRefresh,
}: {
  invite: Invite;
  projectNames: ReadonlyMap<string, string>;
  onClose: () => void;
  onRevoked: (invite: Invite) => void;
  onResent: (invite: Invite) => void;
  onUndelivered: (failed: boolean) => void;
  onRefresh: () => void;
}) {
  const t = useTranslate();
  const { formatDate } = useLocale();
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const expires = expiryText(invite.expiresAt, formatDate);

  useConfirmEscape(confirming, () => setConfirming(false));

  const resend = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const result = await boardWrite("/api/team/invites/resend", { invite_id: invite.id });
      const resent = parseInvitePayload(result);
      // The board stamps the outcome it recorded; a flagged row is not "sent".
      if (resent.emailStatus) {
        onUndelivered(resent.emailStatus === "failed");
        onClose();
        return;
      }
      onResent(resent);
      onClose();
    } catch (failure) {
      const code = failure instanceof ApiError ? failure.code : null;
      if (code === "invite_email_uncertain" || code === "invite_email_failed") {
        onUndelivered(code === "invite_email_failed");
        onClose();
        return;
      }
      // A refused resend retires the old link, so the row behind must reload.
      onRefresh();
      setError(inviteFailure(failure, t));
    } finally {
      setBusy(false);
    }
  };

  const revoke = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const result = await boardWrite("/api/team/invites/revoke", { invite_id: invite.id });
      // The board answers with the invite it retired; nothing else is a revoke.
      const receipt = isRecord(result) ? result.invite : undefined;
      if (!isRecord(receipt) || receipt.status !== "revoked")
        throw new Error("unexpected revoke answer");
      onRevoked(invite);
      onClose();
    } catch (failure) {
      setError(revokeFailure(failure, t));
    } finally {
      setBusy(false);
    }
  };

  const body = (
    <div className="members-drawer">
      <p className="members-lead">
        {invite.emailStatus === "failed"
          ? t("The invitation email was refused, so nothing reached them. Send it again.")
          : invite.emailStatus === "uncertain"
            ? t("The invite email may not have arrived. You can invite them again.")
            : t("They haven’t joined yet.")}
      </p>
      <dl className="members-dl">
        <dt>{t("Role")}</dt>
        <dd>{roleName(invite.role, t)}</dd>
        <dt>{t("Expires")}</dt>
        <dd>
          {expires && <time dateTime={invite.expiresAt}>{expires}</time>}
          {!expires && t("Not recorded")}
        </dd>
      </dl>

      {invite.projectGrants.length > 0 && (
        <section className="members-drawer-projects" aria-label={t("Initial projects")}>
          <p className="members-field-label">{t("Initial projects")}</p>
          <ul className="members-project-list">
            {invite.projectGrants.map((grant) => (
              <li key={grant.project} className="members-project-row members-project-row-static">
                <span className="members-project-name">
                  {projectDisplayName(grant.project, projectNames)}
                </span>
                <span className="members-project-chip-role">{projectRoleLabel(grant.role, t)}</span>
              </li>
            ))}
          </ul>
        </section>
      )}

      {error && (
        <p className="members-field-error" role="alert">
          {error}
        </p>
      )}

      {!confirming && (
        <button type="button" className="members-danger" onClick={() => setConfirming(true)}>
          {t("Revoke invite")}
        </button>
      )}
    </div>
  );

  const foot = confirming ? (
    <div className="members-confirm">
      <span className="members-confirm-text">{t("Revoke this invite? The link stops working.")}</span>
      <div className="members-confirm-actions">
        <Button variant="ghost" size="sm" disabled={busy} onClick={() => setConfirming(false)}>
          {t("Cancel")}
        </Button>
        <Button variant="danger" size="sm" loading={busy} onClick={() => void revoke()}>
          {t("Revoke")}
        </Button>
      </div>
    </div>
  ) : invite.emailStatus ? (
    <div className="members-foot-actions">
      <Button variant="primary" size="sm" loading={busy} onClick={() => void resend()}>
        {busy ? t("Sending…") : t("Invite again")}
      </Button>
    </div>
  ) : null;

  return (
    <DrawerShell
      kind="invite"
      scrim="board"
      modal
      trapFocus
      size="md"
      preventClose={busy}
      label={invite.email}
      title={invite.email}
      foot={foot}
      onClose={onClose}
    >
      {body}
    </DrawerShell>
  );
}
