import { useTranslate } from "../../lib/locale";
import type { Connection } from "../../lib/types";

export interface RoutineActionFieldsProps {
  operator: boolean;
  newTrigger: "schedule" | "event";
  whatMode: "playbook" | "script";
  scriptPath: string;
  wakeWithPlaybook: boolean;
  markdownPath: string;
  connections: Connection[];
  newConnAccount: string;
  destThread: string;
  guardrailsActiveOnly: boolean;
  activeStart: string;
  activeEnd: string;
  idleOnly: boolean;
  maxRunsPerDay: string;
  maxRuns: string;
  onWhatModeChange: (value: "playbook" | "script") => void;
  onScriptPathChange: (value: string) => void;
  onWakeWithPlaybookChange: (value: boolean) => void;
  onMarkdownPathChange: (value: string) => void;
  onConnAccountChange: (value: string) => void;
  onDestThreadChange: (value: string) => void;
  onGuardrailsActiveOnlyChange: (value: boolean) => void;
  onActiveStartChange: (value: string) => void;
  onActiveEndChange: (value: string) => void;
  onIdleOnlyChange: (value: boolean) => void;
  onMaxRunsPerDayChange: (value: string) => void;
  onMaxRunsChange: (value: string) => void;
}

export function RoutineActionFields({
  operator,
  newTrigger,
  whatMode,
  scriptPath,
  wakeWithPlaybook,
  markdownPath,
  connections,
  newConnAccount,
  destThread,
  guardrailsActiveOnly,
  activeStart,
  activeEnd,
  idleOnly,
  maxRunsPerDay,
  maxRuns,
  onWhatModeChange,
  onScriptPathChange,
  onWakeWithPlaybookChange,
  onMarkdownPathChange,
  onConnAccountChange,
  onDestThreadChange,
  onGuardrailsActiveOnlyChange,
  onActiveStartChange,
  onActiveEndChange,
  onIdleOnlyChange,
  onMaxRunsPerDayChange,
  onMaxRunsChange,
}: RoutineActionFieldsProps) {
  const t = useTranslate();
  return (
    <>
      {operator && (
        <div className="rtn-field">
          <span className="rtn-field-label">{t("What runs")}</span>
          <div className="rtn-seg" role="radiogroup" aria-label={t("What runs")}>
            <button
              type="button"
              role="radio"
              aria-checked={whatMode === "playbook"}
              className="rtn-seg-btn"
              onClick={() => onWhatModeChange("playbook")}
            >
              <b>{t("Playbook (.md)")}</b>
              <small>{t("Context Markdown instructions")}</small>
            </button>
            <button
              type="button"
              role="radio"
              aria-checked={whatMode === "script"}
              className="rtn-seg-btn"
              onClick={() => onWhatModeChange("script")}
            >
              <b>{t("Custom script")}</b>
              <small>{t("SHA-256 pinned pre-check (0 LLM tokens when empty)")}</small>
            </button>
          </div>
        </div>
      )}

      {operator && whatMode === "script" && (
        <>
          <div className="rtn-field">
            <label htmlFor="rtn-script">{t("Script path")}</label>
            <input
              id="rtn-script"
              className="rtn-input num"
              value={scriptPath}
              onChange={(e) => onScriptPathChange(e.target.value)}
              placeholder="scripts/check.sh"
            />
          </div>
          <label className="rtn-check-row">
            <input
              type="checkbox"
              checked={wakeWithPlaybook}
              onChange={(e) => onWakeWithPlaybookChange(e.target.checked)}
            />
            <span>{t("Wake agent with Playbook (.md) only when script finds items")}</span>
          </label>
        </>
      )}

      {(!operator || whatMode === "playbook" || wakeWithPlaybook) && (
        <div className="rtn-field">
          <label htmlFor="rtn-md">{t("Playbook (.md) path")}</label>
          <input
            id="rtn-md"
            className="rtn-input num"
            value={markdownPath}
            onChange={(e) => onMarkdownPathChange(e.target.value)}
            placeholder="wiki:global/playbooks/triage.md"
          />
          <span className="text-micro text-ink-500">
            {t("Accepts wiki:<path>.md or workflows/<name>.md. Pinned by revision on owner approval.")}
          </span>
        </div>
      )}

      {operator && (
        <div className="rtn-field">
          <label htmlFor="rtn-conn-account">{t("Connection account")}</label>
          <select
            id="rtn-conn-account"
            className="rtn-input"
            value={newConnAccount}
            onChange={(e) => onConnAccountChange(e.target.value)}
          >
            <option value="">{t("Default account")}</option>
            {connections.map((conn) => (
              <option key={conn.id} value={conn.id}>
                {conn.provider} · {conn.account}
                {conn.policy?.visibility === "personal" ? ` (${t("Just me (Personal)")})` : ""}
                {conn.policy?.is_default ? ` · ${t("Default")}` : ""}
              </option>
            ))}
          </select>
          {newTrigger === "event" &&
            newConnAccount &&
            connections.find((conn) => conn.id === newConnAccount)?.policy
              ?.allow_external_triggers === false && (
              <p className="rtn-ep-warn" role="status">
                {t(
                  "Selected connection blocks external triggers (allow_external_triggers: false). Enable external triggers in Connections before external events can invoke it.",
                )}
              </p>
            )}
        </div>
      )}

      <div className="rtn-field">
        <label htmlFor="rtn-thread">{t("Destination thread (optional)")}</label>
        <input
          id="rtn-thread"
          className="rtn-input num"
          value={destThread}
          onChange={(e) => onDestThreadChange(e.target.value)}
          placeholder="thr_..."
        />
      </div>

      <details className="rc-adv rtn-guardrails">
        <summary>{t("Guardrails (optional)")}</summary>
        <div className="rtn-guardrails-body">
          {newTrigger === "schedule" && (
            <>
              <label className="rtn-check-row">
                <input
                  type="checkbox"
                  checked={guardrailsActiveOnly}
                  onChange={(e) => onGuardrailsActiveOnlyChange(e.target.checked)}
                />
                <span>{t("Limit to active hours")}</span>
              </label>
              {guardrailsActiveOnly && (
                <div className="rtn-guardrails-hours">
                  <div className="rtn-field">
                    <label htmlFor="rtn-active-start">{t("Start (HH:MM)")}</label>
                    <input
                      id="rtn-active-start"
                      type="time"
                      className="rtn-input num"
                      value={activeStart}
                      onChange={(e) => onActiveStartChange(e.target.value)}
                    />
                  </div>
                  <div className="rtn-field">
                    <label htmlFor="rtn-active-end">{t("End (HH:MM)")}</label>
                    <input
                      id="rtn-active-end"
                      type="time"
                      className="rtn-input num"
                      value={activeEnd}
                      onChange={(e) => onActiveEndChange(e.target.value)}
                    />
                  </div>
                </div>
              )}
              <label className="rtn-check-row">
                <input
                  type="checkbox"
                  checked={idleOnly}
                  onChange={(e) => onIdleOnlyChange(e.target.checked)}
                />
                <span>{t("Only run when session is idle")}</span>
              </label>
            </>
          )}
          <div className="rtn-guardrails-caps">
            <div className="rtn-field">
              <label htmlFor="rtn-max-per-day">{t("Max runs per day")}</label>
              <input
                id="rtn-max-per-day"
                type="number"
                min={1}
                step={1}
                className="rtn-input num"
                value={maxRunsPerDay}
                onChange={(e) => onMaxRunsPerDayChange(e.target.value)}
                placeholder={t("Unlimited")}
              />
            </div>
            <div className="rtn-field">
              <label htmlFor="rtn-max-runs">{t("Max total runs")}</label>
              <input
                id="rtn-max-runs"
                type="number"
                min={1}
                step={1}
                className="rtn-input num"
                value={maxRuns}
                onChange={(e) => onMaxRunsChange(e.target.value)}
                placeholder={t("Unlimited")}
              />
            </div>
          </div>
        </div>
      </details>
    </>
  );
}
