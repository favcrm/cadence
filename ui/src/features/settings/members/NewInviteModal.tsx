import { useId, useMemo, useRef, useState } from "react";
import { ApiError } from "../../../lib/apiError";
import { useTranslate } from "../../../lib/locale";
import Button from "../../../ui/Button";
import Select from "../../../ui/Select";
import { MembersModalShell } from "./MembersModalShell";
import {
  boardWrite,
  EMAIL,
  inviteFieldFailure,
  parseInvitePayload,
  projectDisplayName,
  type Invite,
  type InviteProjectGrant,
  type ProjectRole,
  type Role,
} from "./membersModel";
import type { SeatPool } from "../membersSeatPool";
import { seatGateMessage } from "./SeatPoolCard";

export function NewInviteModal({
  projects,
  projectNames,
  seatPool,
  onClose,
  onSent,
  onUndelivered,
  onBuySeats,
  onRefresh,
}: {
  projects: readonly { key: string; name: string }[];
  projectNames: ReadonlyMap<string, string>;
  seatPool: SeatPool | null;
  onClose: () => void;
  onSent: (invite: Invite) => void;
  onUndelivered: (failed: boolean) => void;
  onBuySeats: () => void;
  onRefresh: () => void;
}) {
  const t = useTranslate();
  const fieldId = useId();
  const errorId = `${fieldId}-error`;
  const emailRef = useRef<HTMLInputElement | null>(null);
  const [email, setEmail] = useState("");
  const [role, setRole] = useState<Role>("member");
  const [projectGrants, setProjectGrants] = useState<InviteProjectGrant[]>([]);
  const [draftProject, setDraftProject] = useState("");
  const [draftProjectRole, setDraftProjectRole] = useState<ProjectRole>("member");
  const [fieldError, setFieldError] = useState<string | null>(null);
  const [projectsError, setProjectsError] = useState<string | null>(null);
  const [seatError, setSeatError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const effectiveBlocked =
    seatPool === null
      ? null
      : seatPool.blockedCode ?? (seatPool.availableSeats === 0 ? "no_available_seats" : null);
  const seatBlockedText = seatError ?? seatGateMessage(effectiveBlocked, t);
  const canBuyFromGate =
    seatPool?.canBuySeats === true &&
    (effectiveBlocked === "no_available_seats" || effectiveBlocked === "seat_limit_reached");

  const availableProjects = useMemo(
    () => projects.filter((project) => !projectGrants.some((grant) => grant.project === project.key)),
    [projects, projectGrants],
  );
  const selectedDraftProject = availableProjects.some((project) => project.key === draftProject)
    ? draftProject
    : (availableProjects[0]?.key ?? "");

  const send = async () => {
    if (busy || effectiveBlocked !== null) return;
    const address = email.trim().toLowerCase();
    if (!EMAIL.test(address)) {
      setFieldError(t("Enter a valid email address."));
      emailRef.current?.focus();
      return;
    }
    setFieldError(null);
    setProjectsError(null);
    setSeatError(null);
    setBusy(true);
    try {
      const payload =
        projectGrants.length > 0 ? { email: address, role, project_grants: projectGrants } : { email: address, role };
      const result = await boardWrite("/api/team/invites", payload);
      const created = parseInvitePayload(result);
      // The board stamps what it recorded; a flagged invite is not "sent".
      if (created.emailStatus) {
        onUndelivered(created.emailStatus === "failed");
        onClose();
        return;
      }
      onSent(created);
      onClose();
    } catch (failure) {
      const code = failure instanceof ApiError ? failure.code : undefined;
      if (
        code === "no_available_seats" ||
        code === "seat_limit_reached" ||
        code === "billing_past_due" ||
        code === "billing_required"
      ) {
        onRefresh();
        setSeatError(
          seatGateMessage(code, t) ??
            t("No available seats remain in your workspace. Buy another seat to invite someone."),
        );
        return;
      }
      if (code === "validation_failed" && projectGrants.length > 0) {
        setProjectsError(t("One or more selected projects are no longer available."));
        return;
      }
      const field = inviteFieldFailure(code, t);
      if (field) {
        setFieldError(field);
        emailRef.current?.focus();
        return;
      }
      // Any other outcome may have committed a flagged invite, so read the
      // board's own list instead of guessing at it here.
      onUndelivered(code === "invite_email_failed");
      onClose();
    } finally {
      setBusy(false);
    }
  };

  const body = (
    <div className="members-drawer">
      <p className="members-lead">
        {t("They’ll get an email with a link that lasts 7 days, and can set up their name and password directly in the browser.")}
      </p>

      {seatBlockedText && (
        <div
          className="members-seat-notice"
          data-tone={effectiveBlocked === "billing_past_due" ? "fail" : "warn"}
          role="alert"
        >
          <span>{seatBlockedText}</span>
          {canBuyFromGate && (
            <Button variant="primary" size="sm" disabled={busy} onClick={onBuySeats}>
              {t("Buy additional seats")}
            </Button>
          )}
        </div>
      )}

      <div className="members-field">
        <label className="members-field-label" htmlFor={fieldId}>
          {t("Work email")}
        </label>
        <input
          ref={emailRef}
          id={fieldId}
          className="field"
          type="email"
          inputMode="email"
          autoComplete="off"
          value={email}
          disabled={busy}
          aria-invalid={fieldError ? true : undefined}
          aria-describedby={fieldError ? errorId : undefined}
          onChange={(event) => {
            setEmail(event.target.value);
            if (fieldError) setFieldError(null);
          }}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              void send();
            }
          }}
        />
        {fieldError && (
          <p id={errorId} className="members-field-error" role="alert">
            {fieldError}
          </p>
        )}
      </div>

      <div className="members-field">
        <label className="members-field-label" htmlFor={`${fieldId}-role`}>
          {t("Role")}
        </label>
        <Select
          id={`${fieldId}-role`}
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

      {projects.length > 0 && (
        <section className="members-projects-section" aria-label={t("Initial project access (optional)")}>
          <div className="members-projects-head">
            <span className="members-field-label">{t("Initial project access (optional)")}</span>
            <p className="members-field-note">
              {role === "owner"
                ? t("Workspace Owners already have full access to all projects.")
                : t("Choose projects and roles to apply as soon as they join.")}
            </p>
          </div>

          {availableProjects.length > 0 && (
            <div className="members-project-picker">
              <Select
                aria-label={t("Project")}
                size="sm"
                full
                value={selectedDraftProject}
                disabled={busy}
                options={availableProjects.map((project) => ({ value: project.key, label: project.name }))}
                onChange={(value) => {
                  setDraftProject(value);
                  if (projectsError) setProjectsError(null);
                }}
              />
              <Select
                aria-label={t("Project role")}
                size="sm"
                full
                value={draftProjectRole}
                disabled={busy}
                options={[
                  { value: "owner", label: t("Project Owner") },
                  { value: "member", label: t("Member") },
                  { value: "viewer", label: t("Viewer") },
                ]}
                onChange={(value) => setDraftProjectRole(value as ProjectRole)}
              />
              <Button
                variant="ghost"
                size="sm"
                disabled={busy || !selectedDraftProject}
                onClick={() => {
                  if (!selectedDraftProject) return;
                  setProjectGrants((current) =>
                    current.some((grant) => grant.project === selectedDraftProject)
                      ? current
                      : [...current, { project: selectedDraftProject, role: draftProjectRole }],
                  );
                  setDraftProject("");
                  if (projectsError) setProjectsError(null);
                }}
              >
                {t("Add")}
              </Button>
            </div>
          )}

          {projectGrants.length > 0 && (
            <ul className="members-project-list" aria-label={t("Assigned initial projects")}>
              {projectGrants.map((grant) => {
                const name = projectDisplayName(grant.project, projectNames);
                return (
                  <li key={grant.project} className="members-project-row">
                    <span className="members-project-name">{name}</span>
                    <div className="members-project-controls">
                      <Select
                        aria-label={t("Role for {project}").replace("{project}", () => name)}
                        size="sm"
                        value={grant.role}
                        disabled={busy}
                        options={[
                          { value: "owner", label: t("Project Owner") },
                          { value: "member", label: t("Member") },
                          { value: "viewer", label: t("Viewer") },
                        ]}
                        onChange={(value) => {
                          setProjectGrants((current) =>
                            current.map((item) =>
                              item.project === grant.project ? { ...item, role: value as ProjectRole } : item,
                            ),
                          );
                          if (projectsError) setProjectsError(null);
                        }}
                      />
                      <button
                        type="button"
                        className="members-project-remove"
                        disabled={busy}
                        aria-label={t("Remove {project}").replace("{project}", () => name)}
                        onClick={() => {
                          setProjectGrants((current) => current.filter((item) => item.project !== grant.project));
                          if (projectsError) setProjectsError(null);
                        }}
                      >
                        {t("Remove")}
                      </button>
                    </div>
                  </li>
                );
              })}
            </ul>
          )}

          {projectsError && (
            <p className="members-field-error" role="alert">
              {projectsError}
            </p>
          )}
        </section>
      )}
    </div>
  );

  return (
    <MembersModalShell
      title={t("Invite member")}
      subtitle={
        seatPool && seatPool.availableSeats !== null
          ? t("{count} seats available").replace("{count}", () => String(seatPool.availableSeats))
          : undefined
      }
      busy={busy}
      initialFocus={emailRef}
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" size="sm" disabled={busy} onClick={onClose}>
            {t("Cancel")}
          </Button>
          <Button
            variant="primary"
            size="sm"
            loading={busy}
            disabled={busy || effectiveBlocked !== null}
            onClick={() => void send()}
          >
            {busy ? t("Sending…") : t("Send invite")}
          </Button>
        </>
      }
    >
      {body}
    </MembersModalShell>
  );
}
