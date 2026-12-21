import { useState } from "react";
import { ApiError } from "../../lib/apiError";
import { useTranslate } from "../../lib/locale";
import type { AgentEndpoint, Connection } from "../../lib/types";
import Button from "../../ui/Button";
import DrawerShell from "../app-shell/shared/DrawerShell";
import { RoutineActionFields } from "./RoutineActionFields";
import { RoutineScheduleFields } from "./RoutineScheduleFields";
import type { HeartbeatNotifyMode } from "./routineRunsView";
import { routinesApi } from "./routinesApi";
import { HH_MM_RE, PRESET_CRON, type FrequencyPreset } from "./routinesModel";

export interface RoutineCreateDrawerProps {
  open: boolean;
  alias: string;
  agentLabel: string;
  operator: boolean;
  companyZone: string;
  connections: Connection[];
  endpoints: AgentEndpoint[];
  busy: boolean;
  onBusyChange: (busy: boolean) => void;
  onClose: () => void;
  onCreated: (routineId: string) => void;
}

export function RoutineCreateDrawer({
  open,
  alias,
  agentLabel,
  operator,
  companyZone,
  connections,
  endpoints,
  busy,
  onBusyChange,
  onClose,
  onCreated,
}: RoutineCreateDrawerProps) {
  const t = useTranslate();

  const [newName, setNewName] = useState("");
  const [newTrigger, setNewTrigger] = useState<"schedule" | "event">("schedule");
  const [preset, setPreset] = useState<FrequencyPreset>("weekdays");
  const [heartbeatInterval, setHeartbeatInterval] = useState<15 | 30 | 60>(30);
  const [notifyMode, setNotifyMode] = useState<HeartbeatNotifyMode>("changes_only");
  const [customCron, setCustomCron] = useState("0 9 * * 1-5");
  const [customInterval, setCustomInterval] = useState("60");
  // null follows the company zone: a new routine runs in it, never in the browser's.
  const [timezoneEdit, setTimezone] = useState<string | null>(null);
  const timezone = timezoneEdit ?? companyZone;
  const [eventSource, setEventSource] = useState("github.pull_request");
  const [whatMode, setWhatMode] = useState<"playbook" | "script">("playbook");
  const [wakeWithPlaybook, setWakeWithPlaybook] = useState(true);
  const [markdownPath, setMarkdownPath] = useState("wiki:global/playbooks/triage.md");
  const [scriptPath, setScriptPath] = useState("scripts/check.sh");
  const [destThread, setDestThread] = useState("");
  const [newConnAccount, setNewConnAccount] = useState("");
  const [guardrailsActiveOnly, setGuardrailsActiveOnly] = useState(false);
  const [activeStart, setActiveStart] = useState("09:00");
  const [activeEnd, setActiveEnd] = useState("18:00");
  const [idleOnly, setIdleOnly] = useState(false);
  const [maxRunsPerDay, setMaxRunsPerDay] = useState("");
  const [maxRuns, setMaxRuns] = useState("");
  const [createErr, setCreateErr] = useState<string | null>(null);

  const resetCreateForm = () => {
    setNewName("");
    setNewTrigger("schedule");
    setPreset("weekdays");
    setHeartbeatInterval(30);
    setNotifyMode("changes_only");
    setCustomCron("0 9 * * 1-5");
    setCustomInterval("60");
    setTimezone(null);
    setEventSource("github.pull_request");
    setWhatMode("playbook");
    setWakeWithPlaybook(true);
    setMarkdownPath("wiki:global/playbooks/triage.md");
    setScriptPath("scripts/check.sh");
    setDestThread("");
    setNewConnAccount("");
    setGuardrailsActiveOnly(false);
    setActiveStart("09:00");
    setActiveEnd("18:00");
    setIdleOnly(false);
    setMaxRunsPerDay("");
    setMaxRuns("");
    setCreateErr(null);
  };

  const handleClose = () => {
    if (busy) return;
    resetCreateForm();
    onClose();
  };

  const submitCreate = async () => {
    if (busy) return;
    const trimmedName = newName.trim();
    if (!trimmedName) {
      setCreateErr(t("Enter a routine name."));
      return;
    }
    const targetKind = !operator
      ? "markdown"
      : whatMode === "playbook"
        ? "markdown"
        : wakeWithPlaybook
          ? "script_then_markdown"
          : "script";
    const body: Record<string, unknown> = {
      name: trimmedName,
      agent_alias: alias,
      trigger_kind: newTrigger,
      target_kind: targetKind,
    };
    if (newTrigger === "schedule") {
      const tz = timezone.trim();
      if (!tz) {
        setCreateErr(t("Enter an explicit IANA timezone (for example UTC or Asia/Hong_Kong)."));
        return;
      }
      body.timezone = tz;
      if (preset === "hourly") {
        body.interval_mins = 60;
      } else if (preset === "heartbeat") {
        body.interval_mins = heartbeatInterval;
        body.inputs = { preset: "heartbeat", notify_mode: notifyMode };
      } else if (preset === "custom") {
        if (customCron.trim()) {
          body.cron = customCron.trim();
        } else {
          const mins = Number.parseInt(customInterval, 10);
          if (!Number.isFinite(mins) || mins < 15) {
            setCreateErr(t("Recurring interval must be at least 15 minutes."));
            return;
          }
          body.interval_mins = mins;
        }
      } else {
        body.cron = PRESET_CRON[preset];
      }
    } else {
      if (!eventSource.trim()) {
        setCreateErr(t("Enter an event source."));
        return;
      }
      body.event_source = eventSource.trim();
    }
    if (targetKind === "markdown" || targetKind === "script_then_markdown") {
      if (!markdownPath.trim()) {
        setCreateErr(t("Enter a Playbook (.md) path."));
        return;
      }
      body.markdown_path = markdownPath.trim();
    }
    if (targetKind === "script" || targetKind === "script_then_markdown") {
      if (!scriptPath.trim()) {
        setCreateErr(t("Enter a script path."));
        return;
      }
      body.script_path = scriptPath.trim();
    }
    if (destThread.trim()) {
      body.destination_thread = destThread.trim();
    }
    if (operator && newConnAccount.trim()) {
      body.connection_account = newConnAccount.trim();
    }
    if (newTrigger === "schedule" && guardrailsActiveOnly) {
      const start = activeStart.trim();
      const end = activeEnd.trim();
      if (!HH_MM_RE.test(start) || !HH_MM_RE.test(end)) {
        setCreateErr(t("Active hours must use 24-hour HH:MM start and end times."));
        return;
      }
      if (start === end) {
        setCreateErr(t("Active hours start and end must differ."));
        return;
      }
      body.active_hours = { start, end };
    }
    if (newTrigger === "schedule" && idleOnly) {
      body.idle_only = true;
    }
    if (maxRunsPerDay.trim()) {
      const n = Number(maxRunsPerDay.trim());
      if (!Number.isInteger(n) || n < 1) {
        setCreateErr(t("Max runs per day must be a whole number of at least 1."));
        return;
      }
      body.max_runs_per_day = n;
    }
    if (maxRuns.trim()) {
      const n = Number(maxRuns.trim());
      if (!Number.isInteger(n) || n < 1) {
        setCreateErr(t("Max total runs must be a whole number of at least 1."));
        return;
      }
      body.max_runs = n;
    }

    onBusyChange(true);
    setCreateErr(null);
    try {
      const res = await routinesApi.create(body);
      resetCreateForm();
      onCreated(res.routine.id);
    } catch (e: unknown) {
      setCreateErr(e instanceof ApiError ? e.message : t("Could not create routine."));
    } finally {
      onBusyChange(false);
    }
  };

  if (!open) return null;

  return (
    <DrawerShell
      kind="routine-new"
      scrim="board"
      modal
      trapFocus
      size="md"
      preventClose={busy}
      label={t("New routine")}
      title={t("New routine")}
      subtitle={`${t("Agent")}: ${agentLabel}`}
      onClose={handleClose}
      secondary={
        <Button size="sm" variant="ghost" onClick={handleClose} disabled={busy}>
          {t("Cancel")}
        </Button>
      }
      primary={
        <Button size="sm" variant="primary" onClick={() => void submitCreate()} loading={busy}>
          {t("Create routine")}
        </Button>
      }
    >
      <div className="rtn-drawer-form">
        <div className="rtn-field">
          <label htmlFor="rtn-name">{t("Name")}</label>
          <input
            id="rtn-name"
            className="rtn-input"
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
            placeholder={t("Morning PR & support triage")}
          />
        </div>

        <RoutineScheduleFields
          newTrigger={newTrigger}
          preset={preset}
          heartbeatInterval={heartbeatInterval}
          notifyMode={notifyMode}
          activeStart={activeStart}
          activeEnd={activeEnd}
          customCron={customCron}
          customInterval={customInterval}
          timezone={timezone}
          companyZone={companyZone}
          endpoints={endpoints}
          eventSource={eventSource}
          onTriggerChange={setNewTrigger}
          onPresetChange={(id) => {
            setPreset(id);
            if (id === "heartbeat") {
              setGuardrailsActiveOnly(true);
              setIdleOnly(true);
            }
          }}
          onHeartbeatIntervalChange={setHeartbeatInterval}
          onHeartbeatStartChange={(value) => {
            setActiveStart(value);
            setGuardrailsActiveOnly(true);
          }}
          onHeartbeatEndChange={(value) => {
            setActiveEnd(value);
            setGuardrailsActiveOnly(true);
          }}
          onNotifyModeChange={setNotifyMode}
          onCustomCronChange={setCustomCron}
          onCustomIntervalChange={setCustomInterval}
          onTimezoneChange={setTimezone}
          onEventSourceChange={setEventSource}
        />

        <RoutineActionFields
          operator={operator}
          newTrigger={newTrigger}
          whatMode={whatMode}
          scriptPath={scriptPath}
          wakeWithPlaybook={wakeWithPlaybook}
          markdownPath={markdownPath}
          connections={connections}
          newConnAccount={newConnAccount}
          destThread={destThread}
          guardrailsActiveOnly={guardrailsActiveOnly}
          activeStart={activeStart}
          activeEnd={activeEnd}
          idleOnly={idleOnly}
          maxRunsPerDay={maxRunsPerDay}
          maxRuns={maxRuns}
          onWhatModeChange={setWhatMode}
          onScriptPathChange={setScriptPath}
          onWakeWithPlaybookChange={setWakeWithPlaybook}
          onMarkdownPathChange={setMarkdownPath}
          onConnAccountChange={setNewConnAccount}
          onDestThreadChange={setDestThread}
          onGuardrailsActiveOnlyChange={setGuardrailsActiveOnly}
          onActiveStartChange={setActiveStart}
          onActiveEndChange={setActiveEnd}
          onIdleOnlyChange={setIdleOnly}
          onMaxRunsPerDayChange={setMaxRunsPerDay}
          onMaxRunsChange={setMaxRuns}
        />

        {createErr && (
          <p className="text-label text-fail" role="alert">
            {createErr}
          </p>
        )}
      </div>
    </DrawerShell>
  );
}
