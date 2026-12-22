import { useTranslate } from "../../lib/locale";
import type { Routine } from "../../lib/types";
import Button from "../../ui/Button";
import {
  isHeartbeatNotifyRoutine,
  notifyModeLabel,
  readNotifyMode,
  type HeartbeatNotifyMode,
} from "./routineRunsView";
import { HH_MM_RE } from "./routinesModel";

export interface RoutineGuardrailEdits {
  notifyMode: HeartbeatNotifyMode;
  activeEnabled: boolean;
  activeStart: string;
  activeEnd: string;
  idleOnly: boolean;
  maxPerDay: string;
  maxRuns: string;
}

export function guardrailsDirty(routine: Routine, edits: RoutineGuardrailEdits): boolean {
  if (isHeartbeatNotifyRoutine(routine) && edits.notifyMode !== readNotifyMode(routine)) return true;
  if (routine.trigger_kind === "schedule") {
    if (edits.activeEnabled !== Boolean(routine.active_hours)) return true;
    if (
      edits.activeEnabled &&
      (edits.activeStart.trim() !== (routine.active_hours?.start ?? "09:00") ||
        edits.activeEnd.trim() !== (routine.active_hours?.end ?? "18:00"))
    ) {
      return true;
    }
    if (edits.idleOnly !== Boolean(routine.idle_only)) return true;
  }
  if (edits.maxPerDay.trim() !== (routine.max_runs_per_day != null ? String(routine.max_runs_per_day) : "")) return true;
  if (edits.maxRuns.trim() !== (routine.max_runs != null ? String(routine.max_runs) : "")) return true;
  return false;
}

export function buildGuardrailsUpdate(
  routine: Routine,
  edits: RoutineGuardrailEdits,
  t: (s: string) => string,
): { ok: true; body: Record<string, unknown> } | { ok: false; error: string } {
  const body: Record<string, unknown> = {};
  if (routine.trigger_kind === "schedule") {
    if (edits.activeEnabled) {
      const start = edits.activeStart.trim();
      const end = edits.activeEnd.trim();
      if (!HH_MM_RE.test(start) || !HH_MM_RE.test(end)) {
        return { ok: false, error: t("Active hours must use 24-hour HH:MM start and end times.") };
      }
      if (start === end) {
        return { ok: false, error: t("Active hours start and end must differ.") };
      }
      body.active_hours = { start, end };
    } else {
      body.active_hours = null;
    }
    body.idle_only = edits.idleOnly;
  }
  if (edits.maxPerDay.trim()) {
    const n = Number(edits.maxPerDay.trim());
    if (!Number.isInteger(n) || n < 1) {
      return { ok: false, error: t("Max runs per day must be a whole number of at least 1.") };
    }
    body.max_runs_per_day = n;
  } else {
    body.max_runs_per_day = null;
  }
  if (edits.maxRuns.trim()) {
    const n = Number(edits.maxRuns.trim());
    if (!Number.isInteger(n) || n < 1) {
      return { ok: false, error: t("Max total runs must be a whole number of at least 1.") };
    }
    const used = routine.bound_runs_used ?? 0;
    if (n <= used) {
      return {
        ok: false,
        error: t("Max total runs must be greater than runs already used ({used}).").replace("{used}", String(used)),
      };
    }
    body.max_runs = n;
  } else {
    body.max_runs = null;
  }
  if (isHeartbeatNotifyRoutine(routine)) {
    body.inputs = { ...routine.inputs, notify_mode: edits.notifyMode };
  }
  return { ok: true, body };
}

export interface RoutineGuardrailsCardProps {
  routine: Routine;
  edits: RoutineGuardrailEdits;
  companyZone: string;
  canMutate: boolean;
  busy: boolean;
  guardrailErr: string | null;
  onEditChange: (patch: Partial<RoutineGuardrailEdits>) => void;
  onSave: () => void;
}

export function RoutineGuardrailsCard({
  routine,
  edits,
  companyZone,
  canMutate,
  busy,
  guardrailErr,
  onEditChange,
  onSave,
}: RoutineGuardrailsCardProps) {
  const t = useTranslate();
  return (
    <div className="rtn-card-box" data-routine-guardrails>
      <span className="slabel">{t("Proactivity & guardrails")}</span>
      {canMutate ? (
        <>
          {isHeartbeatNotifyRoutine(routine) && (
            <div className="rtn-field">
              <label htmlFor="rtn-edit-notify">{t("Notification mode")}</label>
              <select
                id="rtn-edit-notify"
                className="rtn-input"
                value={edits.notifyMode}
                disabled={busy}
                onChange={(e) => {
                  onEditChange({ notifyMode: e.target.value as HeartbeatNotifyMode });
                }}
              >
                <option value="changes_only">{t("Only when changed (0-token skip)")}</option>
                <option value="escalations_only">{t("Only @guard escalations")}</option>
                <option value="always">{t("Always notify")}</option>
              </select>
            </div>
          )}
          {routine.trigger_kind === "schedule" && (
            <>
              <label className="rtn-check-row">
                <input
                  type="checkbox"
                  checked={edits.activeEnabled}
                  disabled={busy}
                  onChange={(e) => {
                    onEditChange({ activeEnabled: e.target.checked });
                  }}
                />
                <span>
                  {t("Limit to active hours")} ({routine.timezone ?? companyZone})
                </span>
              </label>
              {edits.activeEnabled && (
                <div className="rtn-guardrails-hours">
                  <div className="rtn-field">
                    <label htmlFor="rtn-edit-active-start">{t("Start (HH:MM)")}</label>
                    <input
                      id="rtn-edit-active-start"
                      type="time"
                      className="rtn-input num"
                      value={edits.activeStart}
                      disabled={busy}
                      onChange={(e) => {
                        onEditChange({ activeStart: e.target.value });
                      }}
                    />
                  </div>
                  <div className="rtn-field">
                    <label htmlFor="rtn-edit-active-end">{t("End (HH:MM)")}</label>
                    <input
                      id="rtn-edit-active-end"
                      type="time"
                      className="rtn-input num"
                      value={edits.activeEnd}
                      disabled={busy}
                      onChange={(e) => {
                        onEditChange({ activeEnd: e.target.value });
                      }}
                    />
                  </div>
                </div>
              )}
              <label className="rtn-check-row">
                <input
                  type="checkbox"
                  checked={edits.idleOnly}
                  disabled={busy}
                  onChange={(e) => {
                    onEditChange({ idleOnly: e.target.checked });
                  }}
                />
                <span>{t("Only run when session is idle")}</span>
              </label>
            </>
          )}
          <div className="rtn-guardrails-caps">
            <div className="rtn-field">
              <label htmlFor="rtn-edit-max-day">{t("Max runs per day")}</label>
              <input
                id="rtn-edit-max-day"
                type="number"
                min={1}
                step={1}
                className="rtn-input num"
                value={edits.maxPerDay}
                disabled={busy}
                placeholder={t("Unlimited")}
                onChange={(e) => {
                  onEditChange({ maxPerDay: e.target.value });
                }}
              />
            </div>
            <div className="rtn-field">
              <label htmlFor="rtn-edit-max-total">{t("Max total runs")}</label>
              <input
                id="rtn-edit-max-total"
                type="number"
                min={1}
                step={1}
                className="rtn-input num"
                value={edits.maxRuns}
                disabled={busy}
                placeholder={t("Unlimited")}
                onChange={(e) => {
                  onEditChange({ maxRuns: e.target.value });
                }}
              />
              {(routine.bound_runs_used ?? 0) > 0 && (
                <span className="text-micro text-ink-500 num">
                  {t("Used {used} runs").replace("{used}", String(routine.bound_runs_used ?? 0))}
                </span>
              )}
            </div>
          </div>
          {guardrailErr && (
            <p className="text-label text-fail" role="alert">
              {guardrailErr}
            </p>
          )}
          <div className="rtn-guardrails-foot">
            <Button
              size="sm"
              variant="primary"
              disabled={busy || !guardrailsDirty(routine, edits)}
              loading={busy}
              onClick={onSave}
            >
              {t("Save guardrails")}
            </Button>
          </div>
        </>
      ) : (
        <dl className="space-y-1">
          {isHeartbeatNotifyRoutine(routine) && (
            <div className="rtn-kv">
              <dt>{t("Notification mode")}</dt>
              <dd>{t(notifyModeLabel(readNotifyMode(routine)))}</dd>
            </div>
          )}
          {routine.trigger_kind === "schedule" && (
            <>
              <div className="rtn-kv">
                <dt>{t("Active hours")}</dt>
                <dd className="num">
                  {routine.active_hours
                    ? `${routine.active_hours.start}–${routine.active_hours.end}`
                    : t("Any time")}
                </dd>
              </div>
              <div className="rtn-kv">
                <dt>{t("Idle only")}</dt>
                <dd>{routine.idle_only ? t("On") : t("Off")}</dd>
              </div>
            </>
          )}
          <div className="rtn-kv">
            <dt>{t("Max runs per day")}</dt>
            <dd className="num">
              {routine.max_runs_per_day != null ? routine.max_runs_per_day : t("Unlimited")}
            </dd>
          </div>
          <div className="rtn-kv">
            <dt>{t("Max total runs")}</dt>
            <dd className="num">
              {routine.max_runs != null ? routine.max_runs : t("Unlimited")}
            </dd>
          </div>
        </dl>
      )}
    </div>
  );
}
