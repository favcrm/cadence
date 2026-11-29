import { useEffect, useId, useRef, useState } from "react";
import type React from "react";
import { useLocale } from "../../lib/locale";
import { resources } from "../../lib/resources";
import type { TeamMember, WorkspaceAgentProfile } from "../../lib/teamRoster";
import { useQuery } from "../../lib/useResource";
import { IconAgents } from "../../ui/icons";
import type { ProjectMemberEntry, ProjectMemberRole } from "./policyContract";

const ROLE_OPTIONS: ReadonlyArray<{
  value: ProjectMemberRole;
  labelKey: string;
  descKey: string;
}> = [
  {
    value: "owner",
    labelKey: "Project Owner",
    descKey: "Manage team access, project details, and lifecycle.",
  },
  {
    value: "member",
    labelKey: "Member",
    descKey: "Create, edit, and move issues in this project.",
  },
  {
    value: "viewer",
    labelKey: "Viewer",
    descKey: "Read-only access to issues, activity, and settings.",
  },
];

export function memberInitials(name: string): string {
  const parts = name.trim().split(/\s+/).filter(Boolean);
  if (parts.length === 0) return "?";
  return parts
    .slice(0, 2)
    .map((part) => part[0]?.toUpperCase() ?? "")
    .join("");
}

function ModalShell({
  title,
  subtitle,
  busy = false,
  onClose,
  children,
  footer,
}: {
  title: string;
  subtitle?: string;
  busy?: boolean;
  onClose: () => void;
  children: React.ReactNode;
  footer: React.ReactNode;
}) {
  const { t } = useLocale();
  const titleId = useId();
  const dialogRef = useRef<HTMLElement | null>(null);
  const openerRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    const active = document.activeElement;
    openerRef.current = active instanceof HTMLElement ? active : null;
    requestAnimationFrame(() => {
      const firstInput = dialogRef.current?.querySelector<HTMLElement>(
        'input:not([disabled]), button:not([disabled])',
      );
      (firstInput ?? dialogRef.current)?.focus();
    });
    return () => {
      const opener = openerRef.current;
      if (opener?.isConnected) opener.focus();
    };
  }, []);

  const focusable = (): HTMLElement[] => {
    const root = dialogRef.current;
    if (!root) return [];
    return Array.from(
      root.querySelectorAll<HTMLElement>(
        'button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])',
      ),
    ).filter((el) => el.getAttribute("aria-hidden") !== "true");
  };

  const handleKeyDown = (event: React.KeyboardEvent<HTMLElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      if (!busy) onClose();
      return;
    }
    if (event.key !== "Tab") return;
    const items = focusable();
    if (items.length === 0) {
      event.preventDefault();
      dialogRef.current?.focus();
      return;
    }
    const first = items[0]!;
    const last = items[items.length - 1]!;
    const active = document.activeElement;
    if (event.shiftKey) {
      if (active === first || active === dialogRef.current) {
        event.preventDefault();
        last.focus();
      }
    } else if (active === last || active === dialogRef.current) {
      event.preventDefault();
      first.focus();
    }
  };

  return (
    <div className="s-confirm-wrap ps-modal-wrap" role="presentation">
      <div
        className="s-confirm-scrim"
        onClick={() => {
          if (!busy) onClose();
        }}
      />
      <section
        ref={dialogRef}
        tabIndex={-1}
        className="ps-modal-panel"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        onKeyDown={handleKeyDown}
      >
        <header className="ps-modal-head">
          <div className="min-w-0">
            <h3 id={titleId} className="ps-modal-title">
              {title}
            </h3>
            {subtitle && <p className="ps-modal-subtitle">{subtitle}</p>}
          </div>
          <button
            type="button"
            className="btn btn-ghost btn-sm"
            disabled={busy}
            onClick={() => {
              if (!busy) onClose();
            }}
            aria-label={t("Close")}
          >
            {t("Close")}
          </button>
        </header>
        <div className="ps-modal-body">{children}</div>
        <footer className="ps-modal-footer">{footer}</footer>
      </section>
    </div>
  );
}

function RoleSelector({
  value,
  lastOwnerProtected = false,
  disabled = false,
  onChange,
}: {
  value: ProjectMemberRole;
  lastOwnerProtected?: boolean;
  disabled?: boolean;
  onChange: (role: ProjectMemberRole) => void;
}) {
  const { t } = useLocale();
  return (
    <div className="sfield">
      <span className="sfield-label">{t("Project role")}</span>
      <div className="ps-modal-role-stack" role="radiogroup" aria-label={t("Project role")}>
        {ROLE_OPTIONS.map((opt) => {
          const selected = value === opt.value;
          const roleDisabled = disabled || (lastOwnerProtected && opt.value !== "owner");
          return (
            <button
              key={opt.value}
              type="button"
              role="radio"
              aria-checked={selected}
              disabled={roleDisabled}
              className={`ps-modal-role-card${selected ? " is-selected" : ""}`}
              onClick={() => onChange(opt.value)}
            >
              <span className="ps-modal-radio-dot" aria-hidden="true" />
              <span className="ps-entity-text">
                <span className="text-secondary text-ink-100 font-medium">{t(opt.labelKey)}</span>
                <span className="text-micro text-ink-400">{t(opt.descKey)}</span>
              </span>
            </button>
          );
        })}
      </div>
      {lastOwnerProtected && (
        <p className="sfield-hint">{t("A project must keep at least one Project Owner.")}</p>
      )}
    </div>
  );
}

export function AddMemberModal({
  roster,
  existingIds,
  busy,
  error,
  onAdd,
  onClose,
}: {
  roster: readonly TeamMember[];
  existingIds: ReadonlySet<string>;
  busy: boolean;
  error: string | null;
  onAdd: (userId: string, role: ProjectMemberRole) => Promise<boolean>;
  onClose: () => void;
}) {
  const { t } = useLocale();
  const searchId = useId();
  const available = roster.filter((row) => !existingIds.has(row.userId));
  const [query, setQuery] = useState("");
  const [selectedId, setSelectedId] = useState<string>(available[0]?.userId ?? "");
  const [role, setRole] = useState<ProjectMemberRole>("member");

  const needle = query.trim().toLowerCase();
  const filtered = available.filter(
    (row) =>
      !needle ||
      row.name.toLowerCase().includes(needle) ||
      (row.email ?? "").toLowerCase().includes(needle) ||
      row.userId.toLowerCase().includes(needle),
  );

  const effectiveSelectedId = filtered.some((row) => row.userId === selectedId)
    ? selectedId
    : (filtered[0]?.userId ?? "");

  return (
    <ModalShell
      title={t("Add project member")}
      subtitle={t("Select a workspace member and assign their role on this project.")}
      busy={busy}
      onClose={onClose}
      footer={
        <div className="ps-modal-footer-right">
          <button type="button" className="btn btn-ghost" disabled={busy} onClick={onClose}>
            {t("Cancel")}
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={busy || !effectiveSelectedId}
            onClick={() => {
              if (!effectiveSelectedId) return;
              void onAdd(effectiveSelectedId, role).then((ok) => {
                if (ok) onClose();
              });
            }}
          >
            {busy ? t("Adding…") : t("Add member")}
          </button>
        </div>
      }
    >
      <div className="sfield">
        <label className="sfield-label" htmlFor={searchId}>
          {t("Workspace member")}
        </label>
        <input
          id={searchId}
          type="search"
          className="field"
          value={query}
          disabled={busy}
          placeholder={t("Filter by name or email…")}
          onChange={(e) => setQuery(e.target.value)}
        />
        <div className="ps-modal-pick-list" role="listbox" aria-label={t("Grant a workspace member")}>
          {filtered.length === 0 ? (
            <div className="ps-empty-row">
              {available.length === 0
                ? t("Every workspace member is already listed")
                : t("No matching workspace members available.")}
            </div>
          ) : (
            filtered.map((row) => {
              const displayName = row.name.trim() || row.email || row.userId;
              const selected = effectiveSelectedId === row.userId;
              return (
                <button
                  key={row.userId}
                  type="button"
                  role="option"
                  aria-selected={selected}
                  disabled={busy}
                  className={`ps-modal-pick-row${selected ? " is-selected" : ""}`}
                  onClick={() => setSelectedId(row.userId)}
                >
                  <span className="ps-entity-main">
                    <span className="ps-avatar" aria-hidden="true">
                      {memberInitials(displayName)}
                    </span>
                    <span className="ps-entity-text">
                      <span className="text-secondary text-ink-100 font-medium truncate">
                        {displayName}
                      </span>
                      <span className="text-micro text-ink-500 break-all">
                        {row.email || row.userId}
                      </span>
                    </span>
                  </span>
                  <span className="ps-modal-radio-dot" aria-hidden="true" />
                </button>
              );
            })
          )}
        </div>
      </div>

      <RoleSelector value={role} disabled={busy} onChange={setRole} />

      {error && (
        <p className="sfield-error" role="alert">
          {error}
        </p>
      )}
    </ModalShell>
  );
}

export function EditMemberModal({
  member,
  rosterMatch,
  rosterKnown,
  lastOwnerProtected,
  busy,
  onSaveRole,
  onRemove,
  onClose,
}: {
  member: ProjectMemberEntry;
  rosterMatch: TeamMember | null;
  rosterKnown: boolean;
  lastOwnerProtected: boolean;
  busy: boolean;
  onSaveRole: (userId: string, role: ProjectMemberRole) => void;
  onRemove: (userId: string) => void;
  onClose: () => void;
}) {
  const { t } = useLocale();
  const [role, setRole] = useState<ProjectMemberRole>(member.role);
  const displayName = rosterMatch?.name.trim() || rosterMatch?.email || member.userId;
  const subLabel = rosterMatch?.email || member.userId;
  const protectedOwner = lastOwnerProtected && member.role === "owner";

  return (
    <ModalShell
      title={t("Edit member access")}
      subtitle={t("Update this member's role or remove them from the project.")}
      busy={busy}
      onClose={onClose}
      footer={
        <>
          <button
            type="button"
            className="btn btn-danger"
            disabled={busy || protectedOwner}
            onClick={() => {
              onRemove(member.userId);
              onClose();
            }}
          >
            {t("Remove from project")}
          </button>
          <div className="ps-modal-footer-right">
            <button type="button" className="btn btn-ghost" disabled={busy} onClick={onClose}>
              {t("Cancel")}
            </button>
            <button
              type="button"
              className="btn btn-primary"
              disabled={busy}
              onClick={() => {
                onSaveRole(member.userId, role);
                onClose();
              }}
            >
              {t("Save changes")}
            </button>
          </div>
        </>
      }
    >
      <div className="ps-modal-entity-header">
        <span className="ps-avatar" aria-hidden="true">
          {memberInitials(displayName)}
        </span>
        <div className="ps-entity-text">
          <div className="ps-entity-title">
            <span className="truncate">{displayName}</span>
            {rosterKnown && !rosterMatch && (
              <span className="chip bg-warn/10 text-warn">{t("not a current member")}</span>
            )}
          </div>
          <div className="num text-micro text-ink-500 break-all">{subLabel}</div>
        </div>
      </div>

      <RoleSelector
        value={role}
        lastOwnerProtected={protectedOwner}
        disabled={busy}
        onChange={setRole}
      />
    </ModalShell>
  );
}

export function AddAgentModal({
  agents,
  grantedIds,
  busy,
  error,
  onGrant,
  onClose,
}: {
  agents: readonly WorkspaceAgentProfile[];
  grantedIds: ReadonlySet<string>;
  busy: boolean;
  error: string | null;
  onGrant: (agentIds: string[]) => Promise<boolean>;
  onClose: () => void;
}) {
  const { t } = useLocale();
  const searchId = useId();
  const [query, setQuery] = useState("");
  const [selectedIds, setSelectedIds] = useState<string[]>([]);

  const available = agents.filter((agent) => !grantedIds.has(agent.id));
  const needle = query.trim().toLowerCase();
  const filtered = available.filter(
    (agent) =>
      !needle ||
      agent.name.toLowerCase().includes(needle) ||
      agent.role.toLowerCase().includes(needle) ||
      agent.id.toLowerCase().includes(needle),
  );

  const selectedSet = new Set(selectedIds);
  const toggleAgent = (id: string) => {
    setSelectedIds((prev) =>
      prev.includes(id) ? prev.filter((item) => item !== id) : [...prev, id],
    );
  };

  return (
    <ModalShell
      title={t("Grant agent access")}
      subtitle={t("Choose active workspace agent profiles to allow on this private project.")}
      busy={busy}
      onClose={onClose}
      footer={
        <div className="ps-modal-footer-right">
          <button type="button" className="btn btn-ghost" disabled={busy} onClick={onClose}>
            {t("Cancel")}
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={busy || selectedIds.length === 0}
            onClick={() => {
              if (selectedIds.length === 0) return;
              void onGrant(selectedIds).then((ok) => {
                if (ok) onClose();
              });
            }}
          >
            {busy
              ? t("Adding…")
              : selectedIds.length <= 1
                ? t("Grant agent")
                : `${t("Grant")} ${selectedIds.length} ${t("agents")}`}
          </button>
        </div>
      }
    >
      <div className="sfield">
        <label className="sfield-label" htmlFor={searchId}>
          {t("Active workspace agent profiles")}
        </label>
        <input
          id={searchId}
          type="search"
          className="field"
          value={query}
          disabled={busy}
          placeholder={t("Filter by name, role, or ap_ id…")}
          onChange={(e) => setQuery(e.target.value)}
        />
        <div
          className="ps-modal-pick-list"
          role="listbox"
          aria-multiselectable="true"
          aria-label={t("Grant a workspace agent profile")}
        >
          {filtered.length === 0 ? (
            <div className="ps-empty-row">
              {available.length === 0
                ? t("Every active agent profile is already granted.")
                : t("No matching active agent profiles left to grant.")}
            </div>
          ) : (
            filtered.map((agent) => {
              const selected = selectedSet.has(agent.id);
              return (
                <button
                  key={agent.id}
                  type="button"
                  role="option"
                  aria-selected={selected}
                  disabled={busy}
                  className={`ps-modal-pick-row${selected ? " is-selected" : ""}`}
                  onClick={() => toggleAgent(agent.id)}
                >
                  <span className="ps-entity-main">
                    <span className="ps-agent-badge" aria-hidden="true">
                      <IconAgents size={15} />
                    </span>
                    <span className="ps-entity-text">
                      <span className="ps-entity-title">
                        <span className="truncate">{agent.name}</span>
                        {agent.role && <span className="ps-role-pill">{agent.role}</span>}
                      </span>
                      <span className="num text-micro text-ink-500 break-all">{agent.id}</span>
                    </span>
                  </span>
                  <span className="ps-modal-check" aria-hidden="true">
                    {selected ? "✓" : ""}
                  </span>
                </button>
              );
            })
          )}
        </div>
        <p className="sfield-hint">
          {t("Only active profiles can be granted. Changes commit when you click Save policy.")}
        </p>
      </div>

      {error && (
        <p className="sfield-error" role="alert">
          {error}
        </p>
      )}
    </ModalShell>
  );
}

export function EditAgentModal({
  project,
  agentId,
  profile,
  rosterKnown,
  busy,
  onRemove,
  onClose,
}: {
  project: string;
  agentId: string;
  profile: WorkspaceAgentProfile | null;
  rosterKnown: boolean;
  busy: boolean;
  onRemove: (agentId: string) => void;
  onClose: () => void;
}) {
  const { t } = useLocale();
  const workflowState = useQuery(resources.projectReviewWorkflow(project));
  const displayName = profile?.name || agentId;
  const inactive = rosterKnown && !profile;
  const usedInPasses: string[] = [];
  if (workflowState.data && workflowState.data.state !== "unsupported") {
    workflowState.data.review_workflow?.stages.forEach((stage, stageIdx) => {
      stage.slots.forEach((slot) => {
        if (slot.profile === agentId) {
          usedInPasses.push(`${t("Stage")} ${stageIdx + 1} · ${slot.key}`);
        }
      });
    });
  }

  return (
    <ModalShell
      title={t("Agent access details")}
      subtitle={t("Inspect profile status and Review & Delivery dependencies.")}
      busy={busy}
      onClose={onClose}
      footer={
        <>
          <button
            type="button"
            className="btn btn-danger"
            disabled={busy}
            onClick={() => {
              onRemove(agentId);
              onClose();
            }}
          >
            {t("Remove access")}
          </button>
          <div className="ps-modal-footer-right">
            <button type="button" className="btn btn-ghost" disabled={busy} onClick={onClose}>
              {t("Close")}
            </button>
          </div>
        </>
      }
    >
      <div className="ps-modal-entity-header">
        <span className={`ps-agent-badge${inactive ? " is-archived" : ""}`} aria-hidden="true">
          <IconAgents size={15} />
        </span>
        <div className="ps-entity-text">
          <div className="ps-entity-title">
            <span className="truncate">{displayName}</span>
            {profile?.role && <span className="ps-role-pill">{profile.role}</span>}
            {inactive && (
              <span className="chip bg-warn/10 text-warn">{t("not an active profile")}</span>
            )}
          </div>
          <div className="num text-micro text-ink-500 break-all">{agentId}</div>
        </div>
      </div>

      {inactive && (
        <div className="ps-modal-callout is-warn" role="status">
          {t(
            "This profile is archived or inactive. The board rejects saving a policy while an inactive agent remains granted — remove access before saving.",
          )}
        </div>
      )}

      <div className="ps-modal-callout">
        <strong className="block text-ink-100 mb-0.5">{t("Review & Delivery impact")}</strong>
        {workflowState.status === "loading" && workflowState.data === null
          ? t("Checking Review & Delivery passes…")
          : workflowState.status === "failed" && workflowState.data === null
            ? t("Review & Delivery dependency status unavailable.")
            : usedInPasses.length > 0
              ? `${t("Assigned to")}: ${usedInPasses.join(", ")}. ${t("Removing project access will block saving or running those passes until updated.")}`
              : t("Not currently assigned to any Review & Delivery pass on this project.")}
      </div>
    </ModalShell>
  );
}
