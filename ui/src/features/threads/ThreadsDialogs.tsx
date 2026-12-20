import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { ApiError } from "../../lib/api";
import { useTranslate } from "../../lib/locale";
import Button from "../../ui/Button";
import Select from "../../ui/Select";
import { IconClose } from "../../ui/icons";
import ConfirmDialog from "../app-shell/shared/ConfirmDialog";
import { isShareableAgent } from "../mentions/candidates";
import WorkContext, { type RosterRead } from "./WorkContext";
import { conversationAssignees, type OutputRead } from "./threadsContext";
import { changeSubscriber, createTopic, type ConversationRow } from "./threadsClient";
import { participantLabel } from "./threadsView";
import { initialOf, type IssueProjects } from "./ThreadsTimelineRows";

/** A native modal sheet (the repo's dialog pattern), closed by Escape or its button. Children stay mounted while closed, so form values survive a close and reopen. */
export function SheetDialog({
  open,
  title,
  className,
  onClose,
  children,
  busy = false,
}: {
  open: boolean;
  title: string;
  className: string;
  onClose: () => void;
  children: ReactNode;
  busy?: boolean;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  const t = useTranslate();
  useEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    if (open && !dialog.open) dialog.showModal();
    if (!open && dialog.open) dialog.close();
  }, [open]);
  return (
    <dialog
      ref={ref}
      className={className}
      aria-labelledby={titleId}
      onCancel={(event) => {
        event.preventDefault();
        if (busy || document.querySelector(".s-confirm-wrap") !== null) return;
        onClose();
      }}
    >
      <div className="threads-context-sheet-head">
        <h2 id={titleId}>{t(title)}</h2>
        <Button variant="ghost" size="sm" disabled={busy} onClick={onClose} aria-label={t(`Close ${title.toLowerCase()}`)} icon={<IconClose />} />
      </div>
      {children}
    </dialog>
  );
}

/** The participants rail / Context body: the single roster. */
export function ContextPanel({
  row,
  writeBlock,
  onChanged,
  roster,
  issueProjects,
  outputRead,
  composerKey,
  onBeforeOpen,
  onArtifactOpen,
}: {
  row: ConversationRow;
  writeBlock: string | null;
  onChanged: () => void;
  roster: RosterRead;
  issueProjects: IssueProjects;
  outputRead: OutputRead;
  composerKey: string | null;
  onBeforeOpen?: () => void;
  onArtifactOpen?: () => void;
}) {
  const t = useTranslate();
  const [error, setError] = useState<string | null>(null);
  const [alias, setAlias] = useState("");
  const [memberFilter, setMemberFilter] = useState("");
  const [pendingRemove, setPendingRemove] = useState<string | null>(null);
  const [removing, setRemoving] = useState(false);
  const [removeError, setRemoveError] = useState<string | null>(null);
  const isGroup = row.kind === "group";
  const act = async (fn: () => Promise<unknown>) => {
    setError(null);
    try {
      await fn();
      onChanged();
    } catch (e) {
      setError(e instanceof ApiError ? e.message : String(e));
    }
  };
  const confirmRemove = async () => {
    if (!pendingRemove) return;
    setRemoving(true);
    setRemoveError(null);
    try {
      await changeSubscriber(row.id, "unsubscribe", pendingRemove);
      setPendingRemove(null);
      onChanged();
    } catch (e) {
      setRemoveError(e instanceof ApiError ? e.message : String(e));
    } finally {
      setRemoving(false);
    }
  };
  const activeCount = row.participants.filter((p) => !p.removed).length;
  const query = memberFilter.trim().toLowerCase();
  const visibleParticipants = query === ""
    ? row.participants
    : row.participants.filter((p) => participantLabel(p, t).toLowerCase().includes(query));
  const subscribedAliases = new Set(
    row.participants
      .filter((p) => !p.removed && p.alias)
      .map((p) => p.alias as string),
  );
  const addableAgents = roster.status === "ready"
    ? (roster.agents ?? [])
        .filter((a) => isShareableAgent(a) && !subscribedAliases.has(a.alias))
        .map((a) => ({ value: a.alias, label: `@${a.alias}` }))
    : [];

  return (
    <div className="threads-context-body">
      <div className="threads-context-heading">
        <h3 className="threads-context-title">{t("Participants")}</h3>
        <span className="threads-context-count">{activeCount}</span>
      </div>
      {row.participants.length >= 5 && (
        <div className="threads-member-filter-wrap">
          <input
            type="search"
            className="field threads-member-filter"
            value={memberFilter}
            onChange={(e) => setMemberFilter(e.target.value)}
            placeholder={t("Filter members…")}
            aria-label={t("Filter members")}
          />
        </div>
      )}
      <ul className="threads-roster">
        {visibleParticipants.map((p) => (
          <li key={p.uid ?? p.alias ?? p.kind} data-kind={p.kind} data-removed={p.removed || undefined}>
            <span className="threads-person">
              <span aria-hidden className="threads-avatar" data-kind={p.kind}>{initialOf(participantLabel(p, t))}</span>
              <span>{participantLabel(p, t)}</span>
            </span>
            {isGroup && p.kind === "agent" && p.alias && !p.removed && (
              <Button
                variant="ghost"
                size="sm"
                disabled={writeBlock !== null}
                onClick={() => {
                  setRemoveError(null);
                  setPendingRemove(p.alias as string);
                }}
              >
                {t("Remove")}
              </Button>
            )}
          </li>
        ))}
        {visibleParticipants.length === 0 && query !== "" && (
          <li className="threads-note">{t("No members match “{query}”.").replace("{query}", memberFilter.trim())}</li>
        )}
      </ul>
      {isGroup && (
        <form noValidate
          className="threads-add"
          onSubmit={(e) => {
            e.preventDefault();
            const value = alias.trim();
            if (!value) return;
            void act(async () => {
              await changeSubscriber(row.id, "subscribe", value);
              setAlias("");
            });
          }}
        >
          <div className="threads-form-field">
            <span className="threads-field-label">{t("Add an agent")}</span>
            <Select
              full
              searchable
              size="sm"
              value={alias}
              onChange={setAlias}
              disabled={writeBlock !== null || addableAgents.length === 0}
              placeholder={
                roster.status === "loading"
                  ? t("Loading agents…")
                  : addableAgents.length === 0
                    ? t("No agents available")
                    : t("Choose an agent")
              }
              aria-label={t("Add an agent")}
              options={addableAgents}
            />
          </div>
          <Button variant="secondary" size="sm" type="submit" disabled={writeBlock !== null || alias.trim() === ""}>{t("Add")}</Button>
        </form>
      )}
      {error && <p className="threads-note" role="status">{error}</p>}
      <WorkContext
        assignees={conversationAssignees(row)}
        roster={roster}
        issueProjects={issueProjects}
        read={outputRead}
        composerKey={composerKey}
        conversationId={row.id}
        onBeforeOpen={onBeforeOpen}
        onArtifactOpen={onArtifactOpen}
      />
      <p className="threads-note">{t("Workspace access applies. Linking work does not grant access.")}</p>
      {pendingRemove && (
        <ConfirmDialog
          title={t("Remove agent")}
          role="alertdialog"
          initialFocus="cancel"
          body={
            <div className="threads-remove-card">
              <div className="threads-remove-target">
                <span aria-hidden className="threads-avatar" data-kind="agent">
                  {pendingRemove.trim().charAt(0).toUpperCase() || "?"}
                </span>
                <span className="threads-remove-target-copy">
                  <strong>@{pendingRemove}</strong>
                  <span className="threads-remove-role">{t("Shared agent")}</span>
                </span>
              </div>
              <p className="m-0">
                {t("Remove @{name} from this channel? They will stop receiving messages here.").replace(
                  "{name}",
                  pendingRemove,
                )}
              </p>
            </div>
          }
          confirmLabel={t(removing ? "Removing…" : "Remove")}
          confirmVariant="danger"
          pending={removing}
          error={removeError}
          onConfirm={() => void confirmRemove()}
          onCancel={() => {
            if (!removing) {
              setPendingRemove(null);
              setRemoveError(null);
            }
          }}
        />
      )}
    </div>
  );
}

/** Operator creates a `fleet:` or `project:` topic (the CAD-810 allowlist). */
export function NewGroup({ writeBlock, onCreated, onCancel, onBusy }: {
  writeBlock: string | null;
  onCreated: (id: string) => void;
  onCancel: () => void;
  onBusy: (busy: boolean) => void;
}) {
  const t = useTranslate();
  const id = useId();
  const [type, setType] = useState<"fleet" | "project">("project");
  const [source, setSource] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  return (
    <form noValidate className="threads-create-form" onSubmit={(event) => {
      event.preventDefault();
      if (pending || writeBlock !== null || source.trim() === "") return;
      setError(null);
      setPending(true);
      onBusy(true);
      void createTopic({ type, source: source.trim() })
        .then((out) => onCreated(out.topic))
        .catch((failure: unknown) => setError(failure instanceof Error ? failure.message : String(failure)))
        .finally(() => { setPending(false); onBusy(false); });
    }}>
      <div className="threads-create-body">
        <p className="threads-note">{t("Keep agent coordination connected to an existing project or fleet.")}</p>
        <div className="threads-form-field">
          <label className="threads-field-label" htmlFor={`${id}-scope`}>{t("Group scope")}</label>
          <Select id={`${id}-scope`} full value={type} disabled={pending || writeBlock !== null}
            onChange={(value) => { if (value === "project" || value === "fleet") setType(value); }}
            options={[{ value: "project", label: t("Project") }, { value: "fleet", label: t("Fleet") }]} />
        </div>
        <label className="threads-form-field" htmlFor={`${id}-source`}>
          <span className="threads-field-label">{type === "project" ? t("Project key") : t("Fleet name")}</span>
          <input className="field" id={`${id}-source`} value={source} disabled={pending || writeBlock !== null}
            onChange={(event) => setSource(event.target.value)} placeholder={type === "project" ? t("e.g. cadence") : t("Enter an existing fleet name")} />
        </label>
        {writeBlock && <p className="threads-note" role="status">{writeBlock}</p>}
        {error && <p className="threads-create-error" role="alert">{error}</p>}
      </div>
      <div className="threads-create-footer"><span className="threads-note">{t("Workspace access still applies.")}</span>
        <div><Button variant="secondary" onClick={onCancel} disabled={pending}>{t("Cancel")}</Button>
          <Button variant="primary" type="submit" disabled={pending || writeBlock !== null || source.trim() === ""}>{pending ? t("Creating…") : t("Create conversation")}</Button></div>
      </div>
    </form>
  );
}
