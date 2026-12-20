import { useTranslate } from "../../lib/locale";
import type { AgentEndpoint } from "../../lib/types";
import { formatEndpointEmail } from "./IncomingEndpointsSection";
import type { HeartbeatNotifyMode } from "./routineRunsView";
import type { FrequencyPreset } from "./routinesModel";

export interface RoutineScheduleFieldsProps {
  newTrigger: "schedule" | "event";
  preset: FrequencyPreset;
  heartbeatInterval: 15 | 30 | 60;
  notifyMode: HeartbeatNotifyMode;
  activeStart: string;
  activeEnd: string;
  customCron: string;
  customInterval: string;
  timezone: string;
  companyZone: string;
  endpoints: AgentEndpoint[];
  eventSource: string;
  onTriggerChange: (value: "schedule" | "event") => void;
  onPresetChange: (value: FrequencyPreset) => void;
  onHeartbeatIntervalChange: (value: 15 | 30 | 60) => void;
  onHeartbeatStartChange: (value: string) => void;
  onHeartbeatEndChange: (value: string) => void;
  onNotifyModeChange: (value: HeartbeatNotifyMode) => void;
  onCustomCronChange: (value: string) => void;
  onCustomIntervalChange: (value: string) => void;
  onTimezoneChange: (value: string) => void;
  onEventSourceChange: (value: string) => void;
}

export function RoutineScheduleFields({
  newTrigger,
  preset,
  heartbeatInterval,
  notifyMode,
  activeStart,
  activeEnd,
  customCron,
  customInterval,
  timezone,
  companyZone,
  endpoints,
  eventSource,
  onTriggerChange,
  onPresetChange,
  onHeartbeatIntervalChange,
  onHeartbeatStartChange,
  onHeartbeatEndChange,
  onNotifyModeChange,
  onCustomCronChange,
  onCustomIntervalChange,
  onTimezoneChange,
  onEventSourceChange,
}: RoutineScheduleFieldsProps) {
  const t = useTranslate();
  return (
    <>
      <div className="rtn-field">
        <span className="rtn-field-label">{t("When it runs")}</span>
        <div className="rtn-seg" role="radiogroup" aria-label={t("When it runs")}>
          <button
            type="button"
            role="radio"
            aria-checked={newTrigger === "schedule"}
            className="rtn-seg-btn"
            onClick={() => onTriggerChange("schedule")}
          >
            <b>{t("Scheduled")}</b>
            <small>{t("Fixed time or >= 15m interval")}</small>
          </button>
          <button
            type="button"
            role="radio"
            aria-checked={newTrigger === "event"}
            className="rtn-seg-btn"
            onClick={() => onTriggerChange("event")}
          >
            <b>{t("When something happens")}</b>
            <small>{t("Verified webhook or event")}</small>
          </button>
        </div>
      </div>

      {newTrigger === "schedule" ? (
        <>
          <div className="rtn-field">
            <span className="rtn-field-label">{t("Frequency")}</span>
            <div className="rtn-presets">
              {(
                [
                  ["weekdays", "Weekdays"],
                  ["daily", "Every day"],
                  ["weekly", "Weekly"],
                  ["hourly", "Every hour"],
                  ["heartbeat", "Silent Heartbeat"],
                  ["custom", "Custom"],
                ] as const
              ).map(([id, label]) => (
                <button
                  key={id}
                  type="button"
                  className="rtn-preset"
                  aria-pressed={preset === id}
                  onClick={() => onPresetChange(id)}
                >
                  {t(label)}
                </button>
              ))}
            </div>
          </div>
          {preset === "heartbeat" && (
            <div className="rtn-heartbeat-panel" data-heartbeat-panel>
              <div className="rtn-field">
                <span className="rtn-field-label">{t("Check interval")}</span>
                <div className="rtn-presets">
                  {([15, 30, 60] as const).map((mins) => (
                    <button
                      key={mins}
                      type="button"
                      className="rtn-preset num"
                      aria-pressed={heartbeatInterval === mins}
                      onClick={() => onHeartbeatIntervalChange(mins)}
                    >
                      {mins === 60 ? "1h" : `${mins}m`}
                    </button>
                  ))}
                </div>
              </div>
              <div className="rtn-field">
                <span className="rtn-field-label">
                  {t("Working hours")} ({timezone})
                </span>
                <div className="rtn-guardrails-hours">
                  <div className="rtn-field">
                    <label htmlFor="rtn-hb-start">{t("Start (HH:MM)")}</label>
                    <input
                      id="rtn-hb-start"
                      type="time"
                      className="rtn-input num"
                      value={activeStart}
                      onChange={(e) => onHeartbeatStartChange(e.target.value)}
                    />
                  </div>
                  <div className="rtn-field">
                    <label htmlFor="rtn-hb-end">{t("End (HH:MM)")}</label>
                    <input
                      id="rtn-hb-end"
                      type="time"
                      className="rtn-input num"
                      value={activeEnd}
                      onChange={(e) => onHeartbeatEndChange(e.target.value)}
                    />
                  </div>
                </div>
              </div>
              <div className="rtn-field">
                <label htmlFor="rtn-hb-notify">{t("Notification mode")}</label>
                <select
                  id="rtn-hb-notify"
                  className="rtn-input"
                  value={notifyMode}
                  onChange={(e) => onNotifyModeChange(e.target.value as HeartbeatNotifyMode)}
                >
                  <option value="changes_only">{t("Only when changed (0-token skip)")}</option>
                  <option value="escalations_only">{t("Only @guard escalations")}</option>
                  <option value="always">{t("Always notify")}</option>
                </select>
              </div>
            </div>
          )}
          {preset === "custom" && (
            <div className="rtn-field">
              <label htmlFor="rtn-cron">{t("Cron expression (or leave empty for interval)")}</label>
              <input
                id="rtn-cron"
                className="rtn-input num"
                value={customCron}
                onChange={(e) => onCustomCronChange(e.target.value)}
                placeholder="*/30 * * * *"
              />
              {!customCron.trim() && (
                <>
                  <label htmlFor="rtn-interval">{t("Interval (minutes, >= 15)")}</label>
                  <input
                    id="rtn-interval"
                    className="rtn-input num"
                    type="number"
                    min={15}
                    value={customInterval}
                    onChange={(e) => onCustomIntervalChange(e.target.value)}
                  />
                </>
              )}
            </div>
          )}
          <div className="rtn-field">
            <label htmlFor="rtn-tz">{t("Timezone (IANA)")}</label>
            <input
              id="rtn-tz"
              className="rtn-input num"
              value={timezone}
              onChange={(e) => onTimezoneChange(e.target.value)}
              placeholder="Asia/Hong_Kong"
            />
            <div className="rtn-presets">
              {[...new Set([companyZone, "UTC", "Asia/Hong_Kong", "America/New_York", "Europe/London"])].map((tz) => (
                <button
                  key={tz}
                  type="button"
                  className="rtn-preset num"
                  aria-pressed={timezone === tz}
                  onClick={() => onTimezoneChange(tz)}
                >
                  {tz}
                </button>
              ))}
            </div>
          </div>
        </>
      ) : (
        <>
          {endpoints.length > 0 && (
            <div className="rtn-field">
              <label htmlFor="rtn-endpoint-bind">{t("Incoming endpoint (optional)")}</label>
              <select
                id="rtn-endpoint-bind"
                className="rtn-input"
                value={
                  endpoints.find((ep) => {
                    const src =
                      ep.kind === "email"
                        ? `email:${formatEndpointEmail(ep.slug)}`
                        : `webhook:${ep.id}`;
                    return eventSource.trim() === src;
                  })?.id ?? ""
                }
                onChange={(e) => {
                  const picked = endpoints.find((ep) => ep.id === e.target.value);
                  if (!picked) return;
                  onEventSourceChange(
                    picked.kind === "email"
                      ? `email:${formatEndpointEmail(picked.slug)}`
                      : `webhook:${picked.id}`,
                  );
                }}
              >
                <option value="">{t("Custom event source below…")}</option>
                {endpoints.map((ep) => (
                  <option key={ep.id} value={ep.id}>
                    {ep.kind === "email"
                      ? `${ep.slug} · ${formatEndpointEmail(ep.slug)}`
                      : `${ep.slug} · webhook (${ep.id})`}
                  </option>
                ))}
              </select>
            </div>
          )}
          <div className="rtn-field">
            <label htmlFor="rtn-event">{t("Event source")}</label>
            <input
              id="rtn-event"
              className="rtn-input num"
              value={eventSource}
              onChange={(e) => onEventSourceChange(e.target.value)}
              placeholder="github.pull_request"
            />
          </div>
        </>
      )}
    </>
  );
}
