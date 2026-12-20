import { useId, useState } from "react";
import { useTranslate } from "../../lib/locale";
import { IconCheck, IconLock } from "../../ui/icons";
import {
  activeGrants,
  formatGrantedAt,
  initials,
  reasonCopy,
  rosterMember,
  type MemberAccess,
  type MemberAccessConversation,
  type MemberAccessGrant,
} from "./memberAccess";
import { TargetDisclosure } from "./MemberAccessRevokeDialog";
import { useModal } from "./shared";

/* ------------------------------- one grant ------------------------------- */

export function GrantRow({
  grant,
  name,
  grantedBy,
  conversationLabel,
  rosterKnown,
  operator,
  canRevoke,
  onRevoke,
}: {
  grant: MemberAccessGrant;
  name: string | null;
  grantedBy: string | null;
  /** The readable conversation label; exact ids stay in the disclosure. */
  conversationLabel: string;
  /** `members !== null`: the roster was proved, so an absent name is a fact. */
  rosterKnown: boolean;
  operator: boolean;
  canRevoke: boolean;
  onRevoke: () => void;
}) {
  const t = useTranslate();
  const when = formatGrantedAt(grant.granted_at);
  const label = name ?? (rosterKnown ? t("Member unavailable") : t("Member not shown"));
  const meta = when
    ? grantedBy
      ? t("Granted {date} by {name}").replace("{date}", () => when).replace("{name}", () => grantedBy)
      : t("Granted {date}").replace("{date}", () => when)
    : t("Granted earlier");
  return (
    <li className="ma-row">
      <span className="ma-avatar" aria-hidden="true">
        {initials(name)}
      </span>
      <span className="ma-row-main">
        <span className="ma-row-who">
          <b>{label}</b>
          {grant.usable ? (
            <span className="chip ok">{t("Grant recorded")}</span>
          ) : (
            <span className="chip warn" title={t(reasonCopy(grant.reason))}>
              {t("Unavailable")}
            </span>
          )}
        </span>
        <small className="ma-row-meta">{meta}</small>
        {name === null && (
          <small className="ma-row-meta">
            {rosterKnown
              ? t("The member's roster entry can't be read. Check the exact target before revoking.")
              : t("The workspace roster can't be read, so this grant's member isn't named here. The exact target shows who it is.")}
          </small>
        )}
      </span>
      {operator && (
        <span className="ma-row-actions">
          <button
            type="button"
            className="btn btn-sm btn-danger"
            disabled={!canRevoke}
            aria-label={t("Revoke {name}'s access to {conversation}")
              .replace("{name}", () => label)
              .replace("{conversation}", () => conversationLabel)}
            onClick={onRevoke}
          >
            {t("Revoke…")}
          </button>
        </span>
      )}
    </li>
  );
}

/* -------------------------------- dialogs -------------------------------- */

export function GrantDialog({
  access,
  conversation,
  pending,
  onClose,
  onConfirm,
}: {
  access: MemberAccess;
  conversation: MemberAccessConversation | null;
  pending: boolean;
  onClose: () => void;
  onConfirm: (memberSub: string) => void;
}) {
  const t = useTranslate();
  const ref = useModal<HTMLDivElement>(true, onClose);
  const base = useId();
  const listId = `${base}-roster`;
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<string | null>(null);
  const [active, setActive] = useState<string | null>(null);

  const conversationLabel = conversation === null
    ? t("this conversation")
    : conversation.title?.trim() || (conversation.general ? t("General") : t("Conversation"));
  const roster = access.members ?? [];
  const granted = new Set(
    conversation === null ? [] : activeGrants(access, conversation.id).map((row) => row.member_sub),
  );
  const needle = query.trim().toLowerCase();
  const options = needle === ""
    ? roster
    : roster.filter(
        (row) => row.name.toLowerCase().includes(needle) || row.role.toLowerCase().includes(needle),
      );
  const grantable = options.filter((row) => !granted.has(row.subject_id));
  const activeInOptions =
    active !== null && options.some((row) => row.subject_id === active && !granted.has(row.subject_id))
      ? active
      : null;
  const activeId = activeInOptions ?? grantable[0]?.subject_id ?? null;
  const picked = selected === null ? null : rosterMember(access, selected);

  const choose = (subjectId: string) => {
    if (granted.has(subjectId)) return;
    setSelected(subjectId);
  };

  return (
    <div className="scrim fixed inset-0 bg-black/50 z-50 grid place-items-center p-4" role="presentation" onClick={onClose}>
      <div
        ref={ref}
        tabIndex={-1}
        className="modal card p-5 max-w-lg w-full ma-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby={`${base}-grant-h`}
        aria-describedby={`${base}-grant-d`}
        onClick={(event) => event.stopPropagation()}
      >
        <div className="ma-dialog-head">
          <h3 id={`${base}-grant-h`}>
            {t("Grant access to {conversation}").replace("{conversation}", () => conversationLabel)}
          </h3>
          <span className="badge">{t("This conversation only")}</span>
        </div>
        <p id={`${base}-grant-d`} className="ma-dialog-lead">
          {t(
            "They can read this conversation, and nothing else of this app. Their projects and private jobs are not affected.",
          )}
        </p>

        <label className="ma-field" htmlFor={`${base}-search`}>
          <span className="slabel">{t("Member")}</span>
        </label>
        <input
          id={`${base}-search`}
          className="field ma-search"
          type="text"
          role="combobox"
          autoComplete="off"
          spellCheck={false}
          aria-expanded="true"
          aria-controls={listId}
          aria-autocomplete="list"
          aria-activedescendant={activeId ? `${listId}-${encodeURIComponent(activeId)}` : undefined}
          aria-describedby={`${base}-search-hint`}
          placeholder={t("Search the current roster")}
          value={query}
          disabled={pending}
          onChange={(event) => {
            setQuery(event.target.value);
            setSelected(null);
          }}
          onKeyDown={(event) => {
            const pool = options.filter((row) => !granted.has(row.subject_id));
            if (event.key === "ArrowDown" || event.key === "ArrowUp") {
              event.preventDefault();
              if (pool.length === 0) return;
              const from = Math.max(0, pool.findIndex((row) => row.subject_id === activeId));
              const next = event.key === "ArrowDown" ? (from + 1) % pool.length : (from - 1 + pool.length) % pool.length;
              setActive(pool[next].subject_id);
              return;
            }
            if (event.key === "Home" || event.key === "End") {
              event.preventDefault();
              if (pool.length === 0) return;
              setActive((event.key === "Home" ? pool[0] : pool[pool.length - 1]).subject_id);
              return;
            }
            if (event.key === "Enter") {
              event.preventDefault();
              const row = activeId === null ? null : options.find((item) => item.subject_id === activeId) ?? null;
              if (row !== null && !granted.has(row.subject_id)) choose(row.subject_id);
            }
          }}
        />
        <p className="ma-hint" id={`${base}-search-hint`}>
          {t("Arrow keys move through the list; Enter picks the active row. Their own sign-in is checked when they read, not now.")}
        </p>

        <ul className="ma-options" id={listId} role="listbox" aria-label={t("Current workspace roster")}>
          {options.length === 0 ? (
            <li className="ma-noresult" role="presentation">
              {t("No member matches “{query}”.").replace("{query}", () => query.trim())}
            </li>
          ) : (
            options.map((row) => {
              const already = granted.has(row.subject_id);
              const isActive = row.subject_id === activeId;
              return (
                <li
                  key={row.subject_id}
                  id={`${listId}-${encodeURIComponent(row.subject_id)}`}
                  role="option"
                  aria-selected={selected === row.subject_id}
                  aria-disabled={already || pending ? true : undefined}
                  data-active={isActive ? "true" : undefined}
                  className="ma-opt"
                  onMouseEnter={() => {
                    if (!already) setActive(row.subject_id);
                  }}
                  onMouseDown={(event) => event.preventDefault()}
                  onClick={() => {
                    if (pending) return;
                    choose(row.subject_id);
                  }}
                >
                  <span className="ma-avatar" aria-hidden="true">
                    {initials(row.name)}
                  </span>
                  <span className="ma-opt-copy">
                    <b>{row.name.trim() === "" ? t("Member unavailable") : row.name}</b>
                    <small>{t(row.role === "owner" ? "Owner" : "Member")}</small>
                  </span>
                  {already && <span className="ma-opt-note">{t("Already granted here")}</span>}
                </li>
              );
            })
          )}
        </ul>

        {picked && conversation !== null && (
          <div className="ma-eff">
            <div>
              <h4>
                <IconCheck size={12} /> {t("{name} will be able to read").replace("{name}", () => picked.name.split(/\s+/)[0] || picked.name)}
              </h4>
              <ul>
                <li>{t("{conversation} on their Apps page.").replace("{conversation}", () => conversationLabel)}</li>
                <li>{t("Its turn state and queue.")}</li>
              </ul>
            </div>
            <div>
              <h4>
                <IconLock size={12} /> {t("Not changed")}
              </h4>
              <ul>
                <li>{t("Other conversations of this app.")}</li>
                <li>{t("Project access.")}</li>
                <li>{t("Private jobs.")}</li>
              </ul>
            </div>
          </div>
        )}

        <TargetDisclosure
          access={access}
          conversation={conversation}
          memberSub={picked?.subject_id ?? null}
          dialog
        />

        <div className="ma-dialog-foot">
          <button type="button" className="btn" disabled={pending} onClick={onClose}>
            {t("Cancel")}
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={pending || picked === null}
            onClick={() => {
              if (picked !== null) onConfirm(picked.subject_id);
            }}
          >
            {pending ? (
              <>
                <span className="btn-spin" aria-hidden="true" /> {t("Granting…")}
              </>
            ) : (
              t("Grant access")
            )}
          </button>
        </div>
      </div>
    </div>
  );
}
