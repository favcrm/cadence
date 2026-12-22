import { fmtTime } from "../../lib/fmt";
import { useTranslate } from "../../lib/locale";
import { fmtInZone } from "../../lib/timeZone";
import type { Connection, Routine } from "../../lib/types";
import Button from "../../ui/Button";
import DrawerShell, { type DrawerMenuItem } from "../app-shell/shared/DrawerShell";
import { ReminderControls } from "../home/ReminderCard";
import { RoutineGuardrailsCard, type RoutineGuardrailEdits } from "./RoutineGuardrailsCard";
import { RoutineRunsPanel } from "./RoutineRunsPanel";
import {
  isEventReminder,
  reminderOutcome,
  routineTitle,
  scheduleSummary,
  statusMeta,
  targetSummary,
} from "./routinesModel";

export interface RoutineDetailDrawerProps {
  routine: Routine;
  operator: boolean;
  personalAssistant: boolean;
  writable: boolean;
  canMutate: boolean;
  busy: boolean;
  viewerZone: string;
  companyZone: string;
  connections: Connection[];
  detailRefreshing: boolean;
  detailRefreshFailed: boolean;
  actionErr: string | null;
  editConnAccount: string;
  repointThread: string;
  guardrailEdits: RoutineGuardrailEdits;
  guardrailErr: string | null;
  onClose: () => void;
  onApprove: () => void;
  onRunNow: () => void;
  onTogglePause: () => void;
  onRemove: () => void;
  onEditConnAccountChange: (value: string) => void;
  onRepointThreadChange: (value: string) => void;
  onSaveDelivery: () => void;
  onGuardrailEditChange: (patch: Partial<RoutineGuardrailEdits>) => void;
  onSaveGuardrails: () => void;
  onDecideRun: (runId: string, decision: "approve" | "dismiss") => void;
  onReminderChange: (routine: Routine | null, action: "edit" | "cancel" | "restore" | "repeat") => void;
  onCheckReminderStatus: () => void;
}

export function RoutineDetailDrawer({
  routine,
  operator,
  personalAssistant,
  writable,
  canMutate,
  busy,
  viewerZone,
  companyZone,
  connections,
  detailRefreshing,
  detailRefreshFailed,
  actionErr,
  editConnAccount,
  repointThread,
  guardrailEdits,
  guardrailErr,
  onClose,
  onApprove,
  onRunNow,
  onTogglePause,
  onRemove,
  onEditConnAccountChange,
  onRepointThreadChange,
  onSaveDelivery,
  onGuardrailEditChange,
  onSaveGuardrails,
  onDecideRun,
  onReminderChange,
  onCheckReminderStatus,
}: RoutineDetailDrawerProps) {
  const t = useTranslate();
  const personalReminder = personalAssistant && routine.target_kind === "reminder";

  const reminderDetails = routine.target_kind === "reminder" && (
    <div className="space-y-3">
      <ReminderControls
        routine={canMutate ? routine : null}
        refreshing={detailRefreshing || detailRefreshFailed}
        onChange={onReminderChange}
      >
        <p className="text-base font-medium whitespace-pre-wrap break-words">{routine.reminder_text}</p>
        {personalReminder && routine.last_run_state && (
          <p className="text-secondary text-ink-400">{t("Last outcome")}: {t(reminderOutcome(routine.last_run_state))}</p>
        )}
      </ReminderControls>
      {routine.reminder_state && (routine.reminder_state === "posting" || detailRefreshFailed) && (
        <button type="button" className="lnk" disabled={detailRefreshing} onClick={onCheckReminderStatus}>
          {t("Check status")}
        </button>
      )}
    </div>
  );

  const drawerMenu: DrawerMenuItem[] =
    canMutate && !routine.reminder_state && !(routine.target_kind === "reminder" && ((isEventReminder(routine) && routine.event_state !== "waiting") || (routine.once_at && routine.next_due_at == null)))
      ? [
          {
            key: "delete",
            label: t(routine.target_kind === "reminder" ? "Cancel reminder" : "Delete routine"),
            destructive: true,
            disabled: busy,
            onSelect: onRemove,
          },
        ]
      : [];

  return (
    <DrawerShell
      key={routine.id}
      kind="routine"
      scrim="board"
      modal
      trapFocus
      size="md"
      preventClose={busy}
      label={routineTitle(routine, t)}
      title={routineTitle(routine, t)}
      subtitle={`${scheduleSummary(routine, t, viewerZone)} · ${targetSummary(routine, t)}`}
      pills={
        <span className="rtn-pill" data-tone={statusMeta(routine).tone}>
          <span className="rtn-pill-dot" aria-hidden />
          {t(statusMeta(routine).label)}
        </span>
      }
      warning={
        actionErr ? <span role="alert">{actionErr}</span> :
        routine.status === "waiting_approval"
          ? routine.approval_drift &&
            (routine.approved_rev !== null || routine.approved_sha256 !== null)
            ? t("Target file changed since approval — review the updated revision/digest and approve to resume.")
            : t("Owner approval of the live revision/digest is required before this routine runs.")
          : routine.status === "repoint_required"
            ? t("Destination thread was archived or deleted. Choose a live thread below to resume.")
            : routine.pause_reason === "auto_paused_failures"
              ? t("Auto-paused after 10 consecutive failures. Inspect recent runs before resuming.")
              : undefined
      }
      onClose={onClose}
      menu={drawerMenu}
      secondary={
        canMutate && !routine.reminder_state && routine.status === "on" && (routine.target_kind !== "reminder" || (!routine.once_at && !isEventReminder(routine))) ? (
          <Button
            size="sm"
            variant="secondary"
            onClick={onTogglePause}
            disabled={busy}
          >
            {t("Pause")}
          </Button>
        ) : undefined
      }
      primary={
        canMutate ? (
          (routine.reminder_state && routine.reminder_state !== "paused") ||
            (routine.target_kind === "reminder" && (routine.once_at || isEventReminder(routine))) ? undefined : routine.status === "waiting_approval" ? (
            <Button
              size="sm"
              variant="primary"
              onClick={onApprove}
              loading={busy}
            >
              {t("Approve")}
            </Button>
          ) : routine.status === "paused" ? (
            <Button
              size="sm"
              variant="primary"
              onClick={onTogglePause}
              loading={busy}
            >
              {t("Resume")}
            </Button>
          ) : routine.status === "on" && routine.target_kind !== "reminder" ? (
            <Button
              size="sm"
              variant="primary"
              onClick={onRunNow}
              loading={busy}
            >
              {t("Run now")}
            </Button>
          ) : undefined
        ) : undefined
      }
      tabs={personalReminder ? undefined : [
        {
          id: "overview",
          label: t("Overview"),
          panel: (
            <div className="rtn-drawer-form">
              <div className="rtn-card-box">
                <span className="slabel">{t(routine.target_kind === "reminder" ? "Reminder" : "What runs")}</span>
                {reminderDetails}
                {routine.markdown_path && (
                  <dl className="space-y-1">
                    <div className="rtn-kv">
                      <dt>{t("Playbook (.md)")}</dt>
                      <dd className="num">{routine.markdown_path}</dd>
                    </div>
                    <div className="rtn-kv">
                      <dt>{t("Live revision")}</dt>
                      <dd className="num">{routine.current_rev ?? t("missing")}</dd>
                    </div>
                    <div className="rtn-kv">
                      <dt>{t("Approved revision")}</dt>
                      <dd className="num">{routine.approved_rev ?? t("not approved")}</dd>
                    </div>
                  </dl>
                )}
                {routine.script_path && (
                  <dl className="space-y-1">
                    <div className="rtn-kv">
                      <dt>{t("Custom script")}</dt>
                      <dd className="num">{routine.script_path}</dd>
                    </div>
                    <div className="rtn-kv">
                      <dt>{t("Live SHA-256")}</dt>
                      <dd className="num break-all">
                        {routine.current_sha256
                          ? `${routine.current_sha256.slice(0, 16)}…`
                          : t("missing")}
                      </dd>
                    </div>
                    <div className="rtn-kv">
                      <dt>{t("Approved SHA-256")}</dt>
                      <dd className="num break-all">
                        {routine.approved_sha256
                          ? `${routine.approved_sha256.slice(0, 16)}…`
                          : t("not approved")}
                      </dd>
                    </div>
                  </dl>
                )}
              </div>

              <div className="rtn-card-box">
                <span className="slabel">{t("Schedule & delivery")}</span>
                <dl className="space-y-1">
                  <div className="rtn-kv">
                    <dt>{t("Trigger")}</dt>
                    <dd>{scheduleSummary(routine, t, viewerZone)}</dd>
                  </div>
                  {routine.target_kind === "reminder" && (
                    <div className="rtn-kv">
                      <dt>{t("Last outcome")}</dt>
                      <dd>{t(reminderOutcome(routine.last_run_state))}</dd>
                    </div>
                  )}
                  {routine.target_kind !== "reminder" && routine.next_due_at && (
                    <div className="rtn-kv">
                      <dt>{t("Next slot")}</dt>
                      <dd className="num">{fmtInZone(routine.next_due_at, viewerZone) ?? fmtTime(routine.next_due_at)}</dd>
                    </div>
                  )}
                  {routine.connection_account && (
                    <div className="rtn-kv">
                      <dt>{t("Pinned account")}</dt>
                      <dd className="num">{routine.connection_account}</dd>
                    </div>
                  )}
                </dl>
                {canMutate && routine.target_kind !== "reminder" && (
                  <div className="rtn-field mt-2">
                    {operator && (
                      <>
                        <label htmlFor="rtn-edit-conn">{t("Connection account")}</label>
                        <select
                          id="rtn-edit-conn"
                          className="rtn-input"
                          value={editConnAccount}
                          onChange={(e) => onEditConnAccountChange(e.target.value)}
                        >
                          <option value="">{t("Default account")}</option>
                          {editConnAccount &&
                            !connections.some((conn) => conn.id === editConnAccount) && (
                              <option value={editConnAccount}>{editConnAccount}</option>
                            )}
                          {connections.map((conn) => (
                            <option key={conn.id} value={conn.id}>
                              {conn.provider} · {conn.account}
                              {conn.policy?.visibility === "personal" ? ` (${t("Just me (Personal)")})` : ""}
                              {conn.policy?.is_default ? ` · ${t("Default")}` : ""}
                            </option>
                          ))}
                        </select>
                        {routine.trigger_kind === "event" &&
                          editConnAccount &&
                          connections.find((conn) => conn.id === editConnAccount)?.policy
                            ?.allow_external_triggers === false && (
                            <p className="rtn-ep-warn" role="status">
                              {t(
                                "Selected connection blocks external triggers (allow_external_triggers: false). Enable external triggers in Connections before external events can invoke it.",
                              )}
                            </p>
                          )}
                      </>
                    )}
                    <label htmlFor="rtn-repoint">{t("Destination thread")}</label>
                    <div className="flex flex-wrap gap-2">
                      <input
                        id="rtn-repoint"
                        className="rtn-input num flex-1"
                        value={repointThread}
                        onChange={(e) => onRepointThreadChange(e.target.value)}
                        placeholder={t("Default agent inbox")}
                      />
                      <Button
                        size="sm"
                        variant="secondary"
                        onClick={onSaveDelivery}
                        disabled={busy}
                      >
                        {t("Save delivery")}
                      </Button>
                    </div>
                  </div>
                )}
              </div>

              {routine.target_kind !== "reminder" && !routine.once_at && (
                <RoutineGuardrailsCard
                  routine={routine}
                  edits={guardrailEdits}
                  companyZone={companyZone}
                  canMutate={canMutate}
                  busy={busy}
                  guardrailErr={guardrailErr}
                  onEditChange={onGuardrailEditChange}
                  onSave={onSaveGuardrails}
                />
              )}

              {routine.target_kind !== "reminder" && routine.checklist.length > 0 && (
                <div className="rtn-card-box">
                  <span className="slabel">{t("Checklist")}</span>
                  <ul className="space-y-1.5 text-label">
                    {routine.checklist.map((step) => (
                      <li key={step.id} className="flex flex-wrap items-center justify-between gap-2">
                        <span className="text-ink-200">{step.label}</span>
                        {step.requires_approval && (
                          <span className="chip bg-warn/10 text-warn">
                            {t("Ask for approval first")}
                          </span>
                        )}
                      </li>
                    ))}
                  </ul>
                </div>
              )}
            </div>
          ),
        },
        {
          id: "runs",
          label: t("Recent runs"),
          panel: (
            <RoutineRunsPanel
              routineId={routine.id}
              runs={routine.runs ?? []}
              viewerZone={viewerZone}
              writable={writable}
              busy={busy}
              onDecideRun={onDecideRun}
            />
          ),
        },
      ]}
    >
      {personalReminder && reminderDetails}
    </DrawerShell>
  );
}
