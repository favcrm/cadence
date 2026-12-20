import type {
  MemberAssistantMorningBrief,
  MorningBriefScheduleDays,
} from "../../lib/api";
import { fmtTime } from "../../lib/fmt";
import { useTranslate } from "../../lib/locale";
import { fmtInZone } from "../../lib/timeZone";
import Button from "../../ui/Button";
import Switch from "../../ui/Switch";

export interface MorningBriefCardProps {
  brief: MemberAssistantMorningBrief;
  briefEnabled: boolean;
  briefTime: string;
  briefDays: MorningBriefScheduleDays;
  briefDirty: boolean;
  briefSaving: boolean;
  briefErr: string | null;
  canMutate: boolean;
  viewerZone: string;
  onToggleEnabled: () => void;
  onTimeChange: (value: string) => void;
  onDaysChange: (value: MorningBriefScheduleDays) => void;
  onSave: () => void;
}

export function MorningBriefCard({
  brief,
  briefEnabled,
  briefTime,
  briefDays,
  briefDirty,
  briefSaving,
  briefErr,
  canMutate,
  viewerZone,
  onToggleEnabled,
  onTimeChange,
  onDaysChange,
  onSave,
}: MorningBriefCardProps) {
  const t = useTranslate();
  return (
    <section className="rtn-brief-card" data-morning-brief aria-label={t("Daily Morning Brief")}>
      <div className="rtn-brief-head">
        <div className="min-w-0">
          <h3>{t("Daily Morning Brief")}</h3>
          <p className="text-label text-ink-400">
            {t("A private daily summary of your tickets, blockers, and routine alerts.")}
          </p>
        </div>
        <div className="rtn-brief-toggle">
          <span className="text-label text-ink-300">{briefEnabled ? t("On") : t("Off")}</span>
          <Switch
            checked={briefEnabled}
            onToggle={onToggleEnabled}
            label={t("Enable Daily Morning Brief")}
            disabled={!canMutate || briefSaving}
          />
        </div>
      </div>
      <div className="rtn-brief-controls">
        <div className="rtn-brief-field">
          <label htmlFor="rtn-brief-time">{t("Time")}</label>
          <input
            id="rtn-brief-time"
            type="time"
            className="rtn-input num rtn-brief-time"
            value={briefTime}
            disabled={!canMutate || briefSaving}
            onChange={(e) => onTimeChange(e.target.value)}
          />
        </div>
        <div className="rtn-brief-field">
          <span className="rtn-field-label">{t("Days")}</span>
          <div className="rtn-brief-days" role="radiogroup" aria-label={t("Days")}>
            {(
              [
                ["weekdays", "Weekdays"],
                ["daily", "Every day"],
              ] as const
            ).map(([value, label]) => (
              <button
                key={value}
                type="button"
                role="radio"
                aria-checked={briefDays === value}
                className="rtn-preset"
                aria-pressed={briefDays === value}
                disabled={!canMutate || briefSaving}
                onClick={() => onDaysChange(value)}
              >
                {t(label)}
              </button>
            ))}
          </div>
        </div>
        <span className="rtn-brief-tz num">{brief.timezone}</span>
        <span className="ap-doc-spacer" />
        <Button
          size="sm"
          variant="primary"
          disabled={!canMutate || !briefDirty || briefSaving}
          loading={briefSaving}
          onClick={onSave}
        >
          {t("Save")}
        </Button>
      </div>
      {briefErr && (
        <p className="text-label text-fail" role="alert">
          {briefErr}
        </p>
      )}
      {(brief.next_due_at != null || brief.last_sent_date != null) && (
        <div className="rtn-brief-meta" data-brief-schedule-status>
          {brief.enabled && brief.next_due_at != null ? (
            <span>
              {t("Next brief")}:{" "}
              <strong className="num">
                {fmtInZone(brief.next_due_at, viewerZone) ?? fmtTime(brief.next_due_at)}
              </strong>
            </span>
          ) : (
            <span>
              {t("Next brief")}: <strong className="num">{t("Paused")}</strong>
            </span>
          )}
          <span>
            {t("Last sent")}:{" "}
            <strong className="num">{brief.last_sent_date ?? t("Not sent yet")}</strong>
          </span>
        </div>
      )}
    </section>
  );
}
