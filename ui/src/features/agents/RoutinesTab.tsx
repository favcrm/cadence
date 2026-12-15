import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  api,
  type MemberAssistantMorningBrief,
  type MorningBriefScheduleDays,
} from "../../lib/api";
import { ApiError } from "../../lib/apiError";
import { fmtTime } from "../../lib/fmt";
import { useTranslate } from "../../lib/locale";
import { fmtInZone, sameDayClock, useTimeZones } from "../../lib/timeZone";
import type {
  AgentEndpoint,
  Connection,
  Routine,
  RoutineRun,
  StagedRoutineProposal,
} from "../../lib/types";
import Button from "../../ui/Button";
import Switch from "../../ui/Switch";
import DrawerShell, { type DrawerMenuItem } from "../app-shell/shared/DrawerShell";
import { ticketReminderCondition } from "../decisions/reminderPreview";
import { ReminderControls, reminderStatus } from "../home/ReminderCard";
import type { TabContext } from "./AgentTabs";
import { IncomingEndpointsSection, formatEndpointEmail } from "./IncomingEndpointsSection";
import {
  describeRoutineRun,
  describeRunState,
  filterRoutineRuns,
  isHeartbeatNotifyRoutine,
  notifyModeLabel,
  readNotifyMode,
  summarizeRoutineRuns,
  type HeartbeatNotifyMode,
  type RunFilter,
} from "./routineRunsView";
import { routinesApi } from "./routinesApi";
import "./routines.css";

const HH_MM_RE = /^([01]\d|2[0-3]):[0-5]\d$/;

type FrequencyPreset = "daily" | "weekdays" | "weekly" | "hourly" | "heartbeat" | "custom";

const PRESET_CRON: Record<Exclude<FrequencyPreset, "hourly" | "heartbeat" | "custom">, string> = {
  daily: "0 9 * * *",
  weekdays: "0 9 * * 1-5",
  weekly: "0 9 * * 1",
};

const isEventReminder = (r: Routine) => r.target_kind === "reminder" && r.trigger_kind === "event";

function statusMeta(r: Routine): { label: string; tone: "ok" | "warn" | "ink" } {
  if (r.reminder_state) return reminderStatus(r.reminder_state);
  if (isEventReminder(r)) {
    switch (r.event_state) {
      case "waiting": return { label: "Waiting for event", tone: "ok" };
      case "delivering": return { label: "Delivering", tone: "warn" };
      case "completed": return { label: "Completed", tone: "ink" };
      case "stopped": return { label: "Stopped", tone: "ink" };
      default: return { label: "Unknown", tone: "warn" };
    }
  }
  if (r.target_kind === "reminder" && r.once_at && r.next_due_at === null && r.last_run_state !== null) {
    if (r.last_run_state === "completed") return { label: "Completed", tone: "ink" };
    if (r.last_run_state === "expired") return { label: "Expired", tone: "ink" };
  }
  switch (r.status) {
    case "on":
      return { label: "On", tone: "ok" };
    case "waiting_approval":
      return { label: "Waiting for you", tone: "warn" };
    case "repoint_required":
      return { label: "Choose thread", tone: "warn" };
    default:
      return { label: "Paused", tone: "ink" };
  }
}

function reminderOutcome(state: string | null): string {
  switch (state) {
    case "completed": return "Delivered";
    case "expired": return "Expired";
    case "destination_missing": return "Private destination unavailable";
    case "source_unavailable": return "Ticket unavailable";
    case null: return "Not yet delivered";
    default: return state;
  }
}

/** A preset's text with its 09:00 replaced by the viewer's clock, when the run keeps its day. */
function presetSummary(r: Routine, text: string, tz: string, viewer: string): string {
  if (viewer !== tz && r.next_due_at) {
    const clock = sameDayClock(r.next_due_at, tz, viewer);
    if (clock) return `${text.replace("09:00", clock.time)} ${clock.label}`;
  }
  return `${text} (${tz})`;
}

/** The schedule in the viewer's zone, labelled; a stored zone is never rewritten. */
function scheduleSummary(r: Routine, t: (s: string) => string, viewer: string): string {
  if (isEventReminder(r)) {
    return r.when?.kind === "ticket_status"
      ? `${t("Once")} · ${ticketReminderCondition(r.when, t)}`
      : t("Event details unavailable");
  }
  if (r.target_kind === "reminder") {
    const due = r.once_at ?? r.next_due_at;
    const zone = r.timezone ?? "UTC";
    return due ? `${r.once_at ? t("Once") : t("Next occurrence")} · ${fmtInZone(due, zone) ?? fmtTime(due)} (${zone})` : `${t("No upcoming occurrence")} (${zone})`;
  }
  if (r.trigger_kind === "event") {
    return `${t("On event:")} ${r.event_source ?? t("event")}`;
  }
  const tz = r.timezone ?? "UTC";
  if (r.cron === "0 9 * * *") return presetSummary(r, t("Every day · 09:00"), tz, viewer);
  if (r.cron === "0 9 * * 1-5") return presetSummary(r, t("Weekdays · 09:00"), tz, viewer);
  if (r.cron === "0 9 * * 1") return presetSummary(r, t("Weekly · Mon 09:00"), tz, viewer);
  if (r.cron) return `${r.cron} (${tz})`;
  if (r.interval_mins) {
    if (
      r.inputs?.preset === "heartbeat" ||
      r.inputs?.notify_mode === "changes_only" ||
      r.inputs?.notify_mode === "escalations_only"
    ) {
      const hours = r.active_hours ? ` · ${r.active_hours.start}-${r.active_hours.end}` : "";
      return `${t("Silent Heartbeat")} · ${t("Every")} ${r.interval_mins}m (${tz}${hours})`;
    }
    return `${t("Every")} ${r.interval_mins}m (${tz})`;
  }
  return tz;
}

function targetSummary(r: Routine, t: (s: string) => string): string {
  if (r.target_kind === "reminder") return t("Private reminder");
  if (r.target_kind === "script_then_markdown") {
    return `${t("Custom script")} → ${t("Playbook (.md)")}`;
  }
  if (r.target_kind === "script") {
    return t("Custom script");
  }
  return t("Playbook (.md)");
}

function routineTitle(r: Routine, t: (s: string) => string): string {
  return r.target_kind === "reminder" && r.name === "Reminder" ? t("Reminder") : r.name;
}

function targetPathLabel(r: Routine): string {
  if (r.target_kind === "reminder") return r.reminder_text ?? "";
  if (r.target_kind === "script_then_markdown") {
    return `${r.script_path ?? ""} → ${r.markdown_path ?? ""}`;
  }
  return r.markdown_path ?? r.script_path ?? "";
}

export default function RoutinesTab({ c }: { c: TabContext }) {
  const t = useTranslate();
  const zones = useTimeZones();
  const viewerZone = zones.effective;
  const companyZone = zones.company ?? "UTC";
  const canAccess = c.operator || Boolean(c.personalAssistant);
  const canMutate = c.writable && canAccess;
  const agentLabel = c.displayName?.trim() || c.alias;
  const [routines, setRoutines] = useState<Routine[] | null>(null);
  const [proposals, setProposals] = useState<StagedRoutineProposal[]>([]);
  const [waitingRuns, setWaitingRuns] = useState<RoutineRun[]>([]);
  const [connections, setConnections] = useState<Connection[]>([]);
  const [endpoints, setEndpoints] = useState<AgentEndpoint[]>([]);
  const [loadErr, setLoadErr] = useState<string | null>(null);
  const [notServed, setNotServed] = useState(false);

  const [creating, setCreating] = useState(false);
  const [openId, setOpenId] = useState<string | null>(null);
  const [detail, setDetail] = useState<Routine | null>(null);
  const [detailRefresh, setDetailRefresh] = useState(0);
  const [detailRefreshing, setDetailRefreshing] = useState(false);
  const [detailRefreshFailed, setDetailRefreshFailed] = useState(false);
  const detailGeneration = useRef(0);
  const [busy, setBusy] = useState(false);
  const [actionErr, setActionErr] = useState<string | null>(null);
  const [repointThread, setRepointThread] = useState("");
  const [editConnAccount, setEditConnAccount] = useState("");
  const [runFilter, setRunFilter] = useState<RunFilter>("all");
  const [editNotifyMode, setEditNotifyMode] = useState<HeartbeatNotifyMode>("changes_only");
  const [editActiveEnabled, setEditActiveEnabled] = useState(false);
  const [editActiveStart, setEditActiveStart] = useState("09:00");
  const [editActiveEnd, setEditActiveEnd] = useState("18:00");
  const [editIdleOnly, setEditIdleOnly] = useState(false);
  const [editMaxPerDay, setEditMaxPerDay] = useState("");
  const [editMaxRuns, setEditMaxRuns] = useState("");
  const [guardrailErr, setGuardrailErr] = useState<string | null>(null);

  // New routine drawer state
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

  // Daily Morning Brief state (personal assistant only)
  const [briefState, setBriefState] = useState<"idle" | "loading" | "ready" | "unsupported" | "error">("idle");
  const [brief, setBrief] = useState<MemberAssistantMorningBrief | null>(null);
  const [briefEnabled, setBriefEnabled] = useState(true);
  const [briefTime, setBriefTime] = useState("09:00");
  const [briefDays, setBriefDays] = useState<MorningBriefScheduleDays>("weekdays");
  const [briefSaving, setBriefSaving] = useState(false);
  const [briefErr, setBriefErr] = useState<string | null>(null);

  const loadBrief = useCallback(() => {
    if (!c.personalAssistant) return;
    setBriefState((cur) => (cur === "ready" ? cur : "loading"));
    setBriefErr(null);
    api
      .memberAssistMorningBriefGet()
      .then((res) => {
        const b = res?.brief;
        if (
          !b ||
          typeof b.enabled !== "boolean" ||
          typeof b.time !== "string" ||
          (b.days !== "weekdays" && b.days !== "daily")
        ) {
          setBrief(null);
          setBriefState("error");
          return;
        }
        setBrief(b);
        setBriefEnabled(b.enabled);
        setBriefTime(b.time);
        setBriefDays(b.days);
        setBriefState("ready");
      })
      .catch((e: unknown) => {
        if (e instanceof ApiError && (e.status === 404 || e.status === 405 || e.status === 501)) {
          setBrief(null);
          setBriefState("unsupported");
          return;
        }
        setBrief(null);
        setBriefState("error");
      });
  }, [c.personalAssistant]);

  const load = useCallback(() => {
    if (!canAccess) return;
    setLoadErr(null);
    routinesApi
      .list(c.alias)
      .then((res) => {
        setNotServed(false);
        setRoutines(res.routines);
        setProposals(res.staged_proposals ?? []);
        setWaitingRuns(res.waiting_runs ?? []);
      })
      .catch((e: unknown) => {
        if (e instanceof ApiError && (e.status === 501 || e.status === 404)) {
          setNotServed(true);
          setRoutines([]);
          return;
        }
        setLoadErr(e instanceof ApiError ? e.message : t("Could not load routines."));
      });
    if (c.operator) {
      api
        .connections()
        .then((res) => {
          setConnections((res.connections ?? []).filter((conn) => conn.kind === "enrolled"));
        })
        .catch(() => {});
    }
  }, [c.alias, c.operator, canAccess, t]);

  useEffect(() => {
    load();
  }, [load]);

  useEffect(() => {
    loadBrief();
  }, [loadBrief]);

  const syncRoutineEdits = useCallback((r: Routine) => {
    setRepointThread(r.destination_thread ?? "");
    setEditConnAccount(r.connection_account ?? "");
    setEditNotifyMode(readNotifyMode(r));
    setEditActiveEnabled(Boolean(r.active_hours));
    setEditActiveStart(r.active_hours?.start ?? "09:00");
    setEditActiveEnd(r.active_hours?.end ?? "18:00");
    setEditIdleOnly(Boolean(r.idle_only));
    setEditMaxPerDay(r.max_runs_per_day != null ? String(r.max_runs_per_day) : "");
    setEditMaxRuns(r.max_runs != null ? String(r.max_runs) : "");
  }, []);

  useEffect(() => {
    setActionErr(null);
    setGuardrailErr(null);
    setRunFilter("all");
  }, [openId]);

  useEffect(() => {
    if (!openId || !canAccess) {
      setDetail(null);
      setDetailRefreshing(false);
      setDetailRefreshFailed(false);
      return;
    }
    let live = true;
    let timer: number | undefined;
    let remaining = 3;
    const generation = detailGeneration.current;
    const refresh = () => {
      setDetailRefreshing(true);
      routinesApi.show(openId).then((res) => {
        if (!live || generation !== detailGeneration.current) return;
        setDetail(res.routine);
        setDetailRefreshing(false);
        setDetailRefreshFailed(false);
        if (res.routine.target_kind !== "reminder") syncRoutineEdits(res.routine);
        if (res.routine.reminder_state === "posting" && remaining-- > 0) {
          timer = window.setTimeout(refresh, 500);
        }
      }).catch(() => {
        if (!live || generation !== detailGeneration.current) return;
        const fallback = routines?.find((item) => item.id === openId) ?? null;
        if (fallback && fallback.target_kind !== "reminder") syncRoutineEdits(fallback);
        setDetail((current) => current?.id === openId && current.target_kind === "reminder" ? current : fallback);
        setDetailRefreshing(false);
        setDetailRefreshFailed(true);
      });
    };
    refresh();
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, [openId, canAccess, routines, detailRefresh, syncRoutineEdits]);

  const scheduled = useMemo(
    () => (routines ?? []).filter((r) => r.trigger_kind === "schedule" && !(c.personalAssistant && r.target_kind === "reminder")),
    [routines, c.personalAssistant],
  );
  const events = useMemo(
    () => (routines ?? []).filter((r) => r.trigger_kind === "event" && !(c.personalAssistant && r.target_kind === "reminder")),
    [routines, c.personalAssistant],
  );
  const endpointRoutines = useMemo(() => events.filter((r) => !isEventReminder(r)), [events]);
  const personalReminders = useMemo(() => (routines ?? []).filter((r) => r.target_kind === "reminder"), [routines]);
  useEffect(() => {
    if (c.personalAssistant && routines !== null && window.location.hash === "#reminders") {
      document.getElementById("reminders")?.scrollIntoView();
    }
  }, [c.personalAssistant, routines === null]);
  const agentProposals = useMemo(
    () => proposals.filter((p) => {
      if (p.state !== "pending") return false;
      const alias = p.payload?.agent_alias;
      if (!c.scopedRoster) return alias === undefined || alias === c.alias;
      return alias == null || (typeof alias === "string" && alias.trim() === c.alias);
    }),
    [proposals, c.alias, c.scopedRoster],
  );

  if (!canAccess) {
    return (
      <div className="rtn-wrap" data-routines-tab>
        <p className="text-label text-ink-500">
          {t("Routines and script approvals are managed by the workspace owner.")}
        </p>
      </div>
    );
  }

  if (notServed) {
    return (
      <div className="rtn-wrap" data-routines-tab>
        <p className="text-label text-ink-500">
          {t("This deployment does not host local routines on the board.")}
        </p>
      </div>
    );
  }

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

  const briefDirty =
    brief !== null &&
    (briefEnabled !== brief.enabled || briefTime.trim() !== brief.time || briefDays !== brief.days);

  const saveBrief = async () => {
    if (!c.personalAssistant || !brief || briefSaving || !canMutate) return;
    const trimmedTime = briefTime.trim();
    if (!HH_MM_RE.test(trimmedTime)) {
      setBriefErr(t("Enter a valid 24-hour time (HH:MM)."));
      return;
    }
    setBriefSaving(true);
    setBriefErr(null);
    try {
      const res = await api.memberAssistMorningBriefSet({
        enabled: briefEnabled,
        time: trimmedTime,
        days: briefDays,
      });
      if (res?.brief) {
        setBrief(res.brief);
        setBriefEnabled(res.brief.enabled);
        setBriefTime(res.brief.time);
        setBriefDays(res.brief.days);
      }
      c.toast("ok", t("Daily Morning Brief updated."));
    } catch (e: unknown) {
      setBriefErr(e instanceof ApiError ? e.message : t("Could not update Daily Morning Brief."));
    } finally {
      setBriefSaving(false);
    }
  };

  const submitCreate = async () => {
    if (busy) return;
    const trimmedName = newName.trim();
    if (!trimmedName) {
      setCreateErr(t("Enter a routine name."));
      return;
    }
    const targetKind = !c.operator
      ? "markdown"
      : whatMode === "playbook"
        ? "markdown"
        : wakeWithPlaybook
          ? "script_then_markdown"
          : "script";
    const body: Record<string, unknown> = {
      name: trimmedName,
      agent_alias: c.alias,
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
    if (c.operator && newConnAccount.trim()) {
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

    setBusy(true);
    setCreateErr(null);
    try {
      const res = await routinesApi.create(body);
      setCreating(false);
      resetCreateForm();
      load();
      setOpenId(res.routine.id);
      c.toast("ok", t("Routine created — review and approve to turn on."));
    } catch (e: unknown) {
      setCreateErr(e instanceof ApiError ? e.message : t("Could not create routine."));
    } finally {
      setBusy(false);
    }
  };

  const activeRoutine = (detail?.id === openId ? detail : null) ?? routines?.find((item) => item.id === openId) ?? null;

  const approveRoutine = async (r: Routine) => {
    if (busy) return;
    setBusy(true);
    setActionErr(null);
    try {
      const payload: { expect_rev?: string | null; digest?: string | null } = {};
      if (r.target_kind === "markdown" || r.target_kind === "script_then_markdown") {
        payload.expect_rev = r.current_rev;
      }
      if (r.target_kind === "script" || r.target_kind === "script_then_markdown") {
        payload.digest = r.current_sha256;
      }
      const res = await routinesApi.approve(r.id, payload);
      setDetail(res.routine);
      load();
      c.toast("ok", t("Routine approved and active."));
    } catch (e: unknown) {
      setActionErr(e instanceof ApiError ? e.message : t("Approval failed."));
    } finally {
      setBusy(false);
    }
  };

  const runRoutineNow = async (r: Routine) => {
    if (busy) return;
    setBusy(true);
    setActionErr(null);
    try {
      const res = await routinesApi.run(r.id, { trigger_source: "manual" });
      const refreshed = await routinesApi.show(r.id);
      setDetail(refreshed.routine);
      load();
      c.toast(
        "ok",
        res.run.state === "skipped_empty"
          ? t("Script found 0 items — agent was not woken.")
          : t("Routine started."),
      );
    } catch (e: unknown) {
      setActionErr(e instanceof ApiError ? e.message : t("Run refused."));
      if (openId) {
        routinesApi.show(openId).then((res) => setDetail(res.routine)).catch(() => {});
      }
      load();
    } finally {
      setBusy(false);
    }
  };

  const togglePause = async (r: Routine) => {
    if (busy) return;
    setBusy(true);
    setActionErr(null);
    try {
      const res =
        r.status === "paused" ? await routinesApi.resume(r.id) : await routinesApi.pause(r.id);
      setDetail(res.routine);
      load();
    } catch (e: unknown) {
      setActionErr(e instanceof ApiError ? e.message : t("Could not update routine status."));
    } finally {
      setBusy(false);
    }
  };

  const saveRepointThread = async (r: Routine) => {
    if (busy) return;
    setBusy(true);
    setActionErr(null);
    try {
      const res = await routinesApi.update(r.id, {
        destination_thread: repointThread.trim() ? repointThread.trim() : null,
        ...(c.operator
          ? { connection_account: editConnAccount.trim() ? editConnAccount.trim() : null }
          : {}),
      });
      setDetail(res.routine);
      syncRoutineEdits(res.routine);
      load();
      c.toast("ok", t("Delivery settings updated."));
    } catch (e: unknown) {
      setActionErr(e instanceof ApiError ? e.message : t("Could not update delivery settings."));
    } finally {
      setBusy(false);
    }
  };

  const guardrailsDirty = (r: Routine): boolean => {
    if (isHeartbeatNotifyRoutine(r) && editNotifyMode !== readNotifyMode(r)) return true;
    if (r.trigger_kind === "schedule") {
      if (editActiveEnabled !== Boolean(r.active_hours)) return true;
      if (
        editActiveEnabled &&
        (editActiveStart.trim() !== (r.active_hours?.start ?? "09:00") ||
          editActiveEnd.trim() !== (r.active_hours?.end ?? "18:00"))
      ) {
        return true;
      }
      if (editIdleOnly !== Boolean(r.idle_only)) return true;
    }
    if (editMaxPerDay.trim() !== (r.max_runs_per_day != null ? String(r.max_runs_per_day) : "")) return true;
    if (editMaxRuns.trim() !== (r.max_runs != null ? String(r.max_runs) : "")) return true;
    return false;
  };

  const saveGuardrails = async (r: Routine) => {
    if (busy || !canMutate) return;
    const body: Record<string, unknown> = {};
    if (r.trigger_kind === "schedule") {
      if (editActiveEnabled) {
        const start = editActiveStart.trim();
        const end = editActiveEnd.trim();
        if (!HH_MM_RE.test(start) || !HH_MM_RE.test(end)) {
          setGuardrailErr(t("Active hours must use 24-hour HH:MM start and end times."));
          return;
        }
        if (start === end) {
          setGuardrailErr(t("Active hours start and end must differ."));
          return;
        }
        body.active_hours = { start, end };
      } else {
        body.active_hours = null;
      }
      body.idle_only = editIdleOnly;
    }
    if (editMaxPerDay.trim()) {
      const n = Number(editMaxPerDay.trim());
      if (!Number.isInteger(n) || n < 1) {
        setGuardrailErr(t("Max runs per day must be a whole number of at least 1."));
        return;
      }
      body.max_runs_per_day = n;
    } else {
      body.max_runs_per_day = null;
    }
    if (editMaxRuns.trim()) {
      const n = Number(editMaxRuns.trim());
      if (!Number.isInteger(n) || n < 1) {
        setGuardrailErr(t("Max total runs must be a whole number of at least 1."));
        return;
      }
      const used = r.bound_runs_used ?? 0;
      if (n <= used) {
        setGuardrailErr(
          t("Max total runs must be greater than runs already used ({used}).").replace("{used}", String(used)),
        );
        return;
      }
      body.max_runs = n;
    } else {
      body.max_runs = null;
    }
    if (isHeartbeatNotifyRoutine(r)) {
      body.inputs = { ...r.inputs, notify_mode: editNotifyMode };
    }

    setBusy(true);
    setGuardrailErr(null);
    setActionErr(null);
    try {
      const res = await routinesApi.update(r.id, body);
      setDetail(res.routine);
      syncRoutineEdits(res.routine);
      load();
      c.toast("ok", t("Proactivity & guardrails updated."));
    } catch (e: unknown) {
      setGuardrailErr(e instanceof ApiError ? e.message : t("Could not update proactivity & guardrails."));
    } finally {
      setBusy(false);
    }
  };

  const decideProposal = async (id: string, decision: "approve" | "dismiss") => {
    if (busy) return;
    setBusy(true);
    setActionErr(null);
    try {
      const res = await routinesApi.proposalDecide(id, decision);
      load();
      if (decision === "approve" && res.routine) {
        setOpenId(res.routine.id);
      }
      c.toast("ok", decision === "approve" ? t("Proposal approved.") : t("Proposal dismissed."));
    } catch (e: unknown) {
      setLoadErr(e instanceof ApiError ? e.message : t("Could not record routine proposal decision."));
    } finally {
      setBusy(false);
    }
  };

  const decideRun = async (runId: string, decision: "approve" | "dismiss") => {
    if (busy) return;
    setBusy(true);
    setActionErr(null);
    try {
      await routinesApi.runDecide(runId, decision);
      if (openId) {
        routinesApi.show(openId).then((res) => setDetail(res.routine)).catch(() => {});
      }
      load();
      c.toast("ok", decision === "approve" ? t("Step approved.") : t("Step dismissed."));
    } catch (e: unknown) {
      setActionErr(e instanceof ApiError ? e.message : t("Could not record step decision."));
    } finally {
      setBusy(false);
    }
  };

  const removeRoutine = async (r: Routine) => {
    if (busy) return;
    setBusy(true);
    setActionErr(null);
    try {
      await routinesApi.remove(r.id);
      setOpenId(null);
      setDetail(null);
      load();
      c.toast("ok", t(r.target_kind === "reminder" ? "Reminder cancelled." : "Routine removed."));
    } catch (e: unknown) {
      if (isEventReminder(r) && e instanceof ApiError && e.status === 404 && e.code === "not_found") {
        setOpenId(null);
        setDetail(null);
        setRoutines((items) => items?.filter((item) => item.id !== r.id) ?? null);
        load();
        c.toast("warn", t("This reminder is no longer available."));
      } else if (e instanceof ApiError && e.status === 409 && (e.code === "delivery_in_progress" || e.code === "reminder_already_finished")) {
        setActionErr(t(e.code === "delivery_in_progress"
          ? "Delivery is in progress. This reminder can no longer be cancelled."
          : "This reminder has already finished and cannot be cancelled."));
        load();
      } else {
        setActionErr(e instanceof ApiError ? e.message : t("Could not remove routine."));
      }
    } finally {
      setBusy(false);
    }
  };

  const renderRow = (r: Routine) => {
    const meta = statusMeta(r);
    const guardrailChips: string[] = [];
    if (r.active_hours) {
      guardrailChips.push(
        t("Active {start}–{end}")
          .replace("{start}", () => r.active_hours!.start)
          .replace("{end}", () => r.active_hours!.end),
      );
    }
    if (r.idle_only) {
      guardrailChips.push(t("Idle only"));
    }
    if (r.max_runs_per_day != null) {
      guardrailChips.push(t("Max {n}/day").replace("{n}", String(r.max_runs_per_day)));
    }
    if (r.max_runs != null) {
      guardrailChips.push(t("Max {n} total").replace("{n}", String(r.max_runs)));
    }
    return (
      <button
        key={r.id}
        type="button"
        className="rtn-row"
        data-record-id={r.id}
        onClick={() => setOpenId(r.id)}
      >
        <span className="rtn-row-main">
          <b>{routineTitle(r, t)}</b>
          <small>
            {scheduleSummary(r, t, viewerZone)} · {targetSummary(r, t)}
          </small>
          {r.target_kind === "reminder" && (isEventReminder(r) || r.last_run_state !== null) && (
            <small>{t("Last outcome")}: {t(reminderOutcome(r.last_run_state))}</small>
          )}
          {r.target_kind !== "reminder" && r.last_run_state !== null && (
            <small className="rtn-row-outcome">
              {t("Last run")}: {t(describeRunState(r.last_run_state).label)}
            </small>
          )}
          <span className="rtn-row-path">{targetPathLabel(r)}</span>
          {guardrailChips.length > 0 && (
            <span className="rtn-guardrail-chips">
              {guardrailChips.map((chip) => (
                <span key={chip} className="rtn-guardrail-chip num">
                  {chip}
                </span>
              ))}
            </span>
          )}
        </span>
        <span className="rtn-pill" data-tone={meta.tone}>
          <span className="rtn-pill-dot" aria-hidden />
          {t(meta.label)}
        </span>
      </button>
    );
  };

  const personalReminder = c.personalAssistant && activeRoutine?.target_kind === "reminder";
  const reminderDetails = activeRoutine?.target_kind === "reminder" && (
    <div className="space-y-3">
      <ReminderControls
        routine={canMutate ? activeRoutine : null}
        refreshing={detailRefreshing || detailRefreshFailed}
        onChange={(routine, action) => {
          detailGeneration.current++;
          if (routine && action === "repeat") {
            if (routine.id !== activeRoutine.id) setRoutines((items) => items ? [...items.filter((item) => item.id !== routine.id), routine] : [routine]);
          } else if (routine) {
            setDetail(routine);
            setRoutines((items) => items?.map((item) => item.id === routine.id ? routine : item) ?? null);
          }
          setDetailRefreshing(true);
          setDetailRefresh((n) => n + 1);
        }}
      >
        <p className="text-base font-medium whitespace-pre-wrap break-words">{activeRoutine.reminder_text}</p>
        {personalReminder && activeRoutine.last_run_state && (
          <p className="text-secondary text-ink-400">{t("Last outcome")}: {t(reminderOutcome(activeRoutine.last_run_state))}</p>
        )}
      </ReminderControls>
      {activeRoutine.reminder_state && (activeRoutine.reminder_state === "posting" || detailRefreshFailed) && <button type="button" className="lnk" disabled={detailRefreshing} onClick={() => {
        detailGeneration.current++;
        setDetailRefreshing(true);
        setDetailRefresh((n) => n + 1);
      }}>{t("Check status")}</button>}
    </div>
  );

  const drawerMenu: DrawerMenuItem[] =
    activeRoutine && canMutate && !activeRoutine.reminder_state && !(activeRoutine.target_kind === "reminder" && ((isEventReminder(activeRoutine) && activeRoutine.event_state !== "waiting") || (activeRoutine.once_at && activeRoutine.next_due_at == null)))
      ? [
          {
            key: "delete",
            label: t(activeRoutine.target_kind === "reminder" ? "Cancel reminder" : "Delete routine"),
            destructive: true,
            disabled: busy,
            onSelect: () => {
              void removeRoutine(activeRoutine);
            },
          },
        ]
      : [];

  return (
    <div className="rtn-wrap" data-routines-tab>
      <div className="rtn-head">
        <div className="rtn-head-copy">
          <p className="text-label text-ink-400">
            {c.hostedBoard
              ? t("Run approved playbooks on a schedule or when an event happens.")
              : c.operator
                ? t(
                    "Run an owner-approved Playbook (.md) or SHA-256 pinned script on a recurring schedule or verified event.",
                  )
                : t(
                    "Run a Playbook (.md) routine on a recurring schedule or verified incoming event.",
                  )}
          </p>
        </div>
        {canMutate && (
          <Button
            size="sm"
            variant="primary"
            onClick={() => {
              resetCreateForm();
              setCreating(true);
            }}
          >
            {t("+ New routine")}
          </Button>
        )}
      </div>

      {c.personalAssistant && (
        <div className="rtn-callout" role="note">
          {t(
            "Personal routines run inside your private hosted assistant session under your own workspace role. Only you can view or manage them; incoming emails and webhooks are treated as untrusted data.",
          )}
        </div>
      )}

      {c.personalAssistant && briefState === "ready" && brief !== null && (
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
                onToggle={() => setBriefEnabled((v) => !v)}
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
                onChange={(e) => setBriefTime(e.target.value)}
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
                    onClick={() => setBriefDays(value)}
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
              onClick={() => void saveBrief()}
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
      )}
      {c.personalAssistant && briefState === "error" && (
        <p className="text-label text-ink-500" role="status">
          {t("Daily Morning Brief is currently unavailable.")}{" "}
          <button type="button" className="lnk" onClick={loadBrief}>
            {t("Retry")}
          </button>
        </p>
      )}

      <IncomingEndpointsSection
        c={c}
        eventRoutines={endpointRoutines}
        onEndpointsChange={setEndpoints}
      />

      {loadErr && (
        <p className="text-label text-fail" role="alert">
          {loadErr}{" "}
          <button type="button" className="lnk" onClick={load}>
            {t("Retry")}
          </button>
        </p>
      )}

      {routines === null && !loadErr ? (
        <p className="text-label text-ink-500">{t("Loading routines…")}</p>
      ) : (
        <>
          {c.personalAssistant && <section id="reminders" data-work-panel="personal-reminders">
            <div className="ap-panel-h"><h3>{t("Reminders")}</h3><span className="text-micro text-ink-500 num">{personalReminders.length}</span></div>
            {personalReminders.length ? <div className="ap-rows">{personalReminders.map(renderRow)}</div> : <p className="text-label text-ink-500">{t("No reminders yet.")}</p>}
          </section>}
          {waitingRuns.length > 0 && (
            <section data-work-panel="waiting-routine-steps">
              <div className="ap-panel-h">
                <h3>{t("Waiting step approvals")}</h3>
              </div>
              <div className="ap-rows">
                {waitingRuns.map((run) => {
                  const waitingStep =
                    (run.checklist_state ?? run.checklist ?? []).find(
                      (s) => s.state === "waiting_approval",
                    )?.label ?? t("Ask for approval first");
                  return (
                    <div key={run.id} className="ap-row flex-wrap gap-2">
                      <span className="min-w-0">
                        <b className="text-ink-100">{run.routine_name ?? run.routine_id}</b>{" "}
                        <span className="text-warn text-micro">({waitingStep})</span>
                      </span>
                      {canMutate ? (
                        <span className="flex flex-wrap items-center gap-1.5">
                          <Button
                            size="sm"
                            variant="primary"
                            onClick={() => void decideRun(run.id, "approve")}
                            disabled={busy}
                          >
                            {t("Approve & send")}
                          </Button>
                          <Button
                            size="sm"
                            variant="secondary"
                            onClick={() => void decideRun(run.id, "dismiss")}
                            disabled={busy}
                          >
                            {t("Dismiss")}
                          </Button>
                        </span>
                      ) : (
                        <small className="num text-warn">{t("Waiting for you")}</small>
                      )}
                    </div>
                  );
                })}
              </div>
            </section>
          )}

          {agentProposals.length > 0 && (
            <section data-work-panel="staged-routines">
              <div className="ap-panel-h">
                <h3>{t("Proposed by agents")}</h3>
              </div>
              <div className="ap-rows">
                {agentProposals.map((p) => (
                  <div key={p.id} className="ap-row flex-wrap gap-2">
                    <span className="min-w-0">
                      {p.title}{" "}
                      <span className="text-ink-500 text-micro">
                        ({p.kind === "wiki_propose" ? t("Playbook draft") : t("Routine draft")})
                      </span>
                    </span>
                    {canMutate ? (
                      <span className="flex flex-wrap items-center gap-1.5">
                        <Button
                          size="sm"
                          variant="primary"
                          onClick={() => void decideProposal(p.id, "approve")}
                          disabled={busy}
                        >
                          {t("Approve")}
                        </Button>
                        <Button
                          size="sm"
                          variant="secondary"
                          onClick={() => void decideProposal(p.id, "dismiss")}
                          disabled={busy}
                        >
                          {t("Dismiss")}
                        </Button>
                      </span>
                    ) : (
                      <small className="num text-warn">{t("Waiting for you")}</small>
                    )}
                  </div>
                ))}
              </div>
            </section>
          )}

          <section data-work-panel="scheduled-routines">
            <div className="ap-panel-h">
              <h3>{t("Scheduled")}</h3>
              <span className="text-micro text-ink-500 num">{scheduled.length}</span>
            </div>
            {scheduled.length === 0 ? (
              <p className="text-label text-ink-500">
                {t("No scheduled routines yet. Minimum interval is 15 minutes with an explicit IANA timezone.")}
              </p>
            ) : (
              <div className="ap-rows">{scheduled.map(renderRow)}</div>
            )}
          </section>

          <section data-work-panel="event-routines">
            <div className="ap-panel-h">
              <h3>{t("When something happens")}</h3>
              <span className="text-micro text-ink-500 num">{events.length}</span>
            </div>
            {events.length === 0 ? (
              <p className="text-label text-ink-500">
                {t("No event-triggered routines configured for this agent.")}
              </p>
            ) : (
              <div className="ap-rows">{events.map(renderRow)}</div>
            )}
          </section>
        </>
      )}

      {creating && (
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
          onClose={() => setCreating(false)}
          secondary={
            <Button size="sm" variant="ghost" onClick={() => setCreating(false)} disabled={busy}>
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

                  <div className="rtn-field">
                    <span className="rtn-field-label">{t("When it runs")}</span>
                    <div className="rtn-seg" role="radiogroup" aria-label={t("When it runs")}>
                      <button
                        type="button"
                        role="radio"
                        aria-checked={newTrigger === "schedule"}
                        className="rtn-seg-btn"
                        onClick={() => setNewTrigger("schedule")}
                      >
                        <b>{t("Scheduled")}</b>
                        <small>{t("Fixed time or >= 15m interval")}</small>
                      </button>
                      <button
                        type="button"
                        role="radio"
                        aria-checked={newTrigger === "event"}
                        className="rtn-seg-btn"
                        onClick={() => setNewTrigger("event")}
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
                              onClick={() => {
                                setPreset(id);
                                if (id === "heartbeat") {
                                  setGuardrailsActiveOnly(true);
                                  setIdleOnly(true);
                                }
                              }}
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
                                  onClick={() => setHeartbeatInterval(mins)}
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
                                  onChange={(e) => {
                                    setActiveStart(e.target.value);
                                    setGuardrailsActiveOnly(true);
                                  }}
                                />
                              </div>
                              <div className="rtn-field">
                                <label htmlFor="rtn-hb-end">{t("End (HH:MM)")}</label>
                                <input
                                  id="rtn-hb-end"
                                  type="time"
                                  className="rtn-input num"
                                  value={activeEnd}
                                  onChange={(e) => {
                                    setActiveEnd(e.target.value);
                                    setGuardrailsActiveOnly(true);
                                  }}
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
                              onChange={(e) => setNotifyMode(e.target.value as HeartbeatNotifyMode)}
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
                            onChange={(e) => setCustomCron(e.target.value)}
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
                                onChange={(e) => setCustomInterval(e.target.value)}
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
                          onChange={(e) => setTimezone(e.target.value)}
                          placeholder="Asia/Hong_Kong"
                        />
                        <div className="rtn-presets">
                          {[...new Set([companyZone, "UTC", "Asia/Hong_Kong", "America/New_York", "Europe/London"])].map((tz) => (
                            <button
                              key={tz}
                              type="button"
                              className="rtn-preset num"
                              aria-pressed={timezone === tz}
                              onClick={() => setTimezone(tz)}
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
                              setEventSource(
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
                          onChange={(e) => setEventSource(e.target.value)}
                          placeholder="github.pull_request"
                        />
                      </div>
                    </>
                  )}

                  {c.operator && (
                    <div className="rtn-field">
                      <span className="rtn-field-label">{t("What runs")}</span>
                      <div className="rtn-seg" role="radiogroup" aria-label={t("What runs")}>
                        <button
                          type="button"
                          role="radio"
                          aria-checked={whatMode === "playbook"}
                          className="rtn-seg-btn"
                          onClick={() => setWhatMode("playbook")}
                        >
                          <b>{t("Playbook (.md)")}</b>
                          <small>{t("Context Markdown instructions")}</small>
                        </button>
                        <button
                          type="button"
                          role="radio"
                          aria-checked={whatMode === "script"}
                          className="rtn-seg-btn"
                          onClick={() => setWhatMode("script")}
                        >
                          <b>{t("Custom script")}</b>
                          <small>{t("SHA-256 pinned pre-check (0 LLM tokens when empty)")}</small>
                        </button>
                      </div>
                    </div>
                  )}

                  {c.operator && whatMode === "script" && (
                    <>
                      <div className="rtn-field">
                        <label htmlFor="rtn-script">{t("Script path")}</label>
                        <input
                          id="rtn-script"
                          className="rtn-input num"
                          value={scriptPath}
                          onChange={(e) => setScriptPath(e.target.value)}
                          placeholder="scripts/check.sh"
                        />
                      </div>
                      <label className="rtn-check-row">
                        <input
                          type="checkbox"
                          checked={wakeWithPlaybook}
                          onChange={(e) => setWakeWithPlaybook(e.target.checked)}
                        />
                        <span>{t("Wake agent with Playbook (.md) only when script finds items")}</span>
                      </label>
                    </>
                  )}

                  {(!c.operator || whatMode === "playbook" || wakeWithPlaybook) && (
                    <div className="rtn-field">
                      <label htmlFor="rtn-md">{t("Playbook (.md) path")}</label>
                      <input
                        id="rtn-md"
                        className="rtn-input num"
                        value={markdownPath}
                        onChange={(e) => setMarkdownPath(e.target.value)}
                        placeholder="wiki:global/playbooks/triage.md"
                      />
                      <span className="text-micro text-ink-500">
                        {t("Accepts wiki:<path>.md or workflows/<name>.md. Pinned by revision on owner approval.")}
                      </span>
                    </div>
                  )}

                  {c.operator && (
                    <div className="rtn-field">
                      <label htmlFor="rtn-conn-account">{t("Connection account")}</label>
                      <select
                        id="rtn-conn-account"
                        className="rtn-input"
                        value={newConnAccount}
                        onChange={(e) => setNewConnAccount(e.target.value)}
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
                      onChange={(e) => setDestThread(e.target.value)}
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
                              onChange={(e) => setGuardrailsActiveOnly(e.target.checked)}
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
                                  onChange={(e) => setActiveStart(e.target.value)}
                                />
                              </div>
                              <div className="rtn-field">
                                <label htmlFor="rtn-active-end">{t("End (HH:MM)")}</label>
                                <input
                                  id="rtn-active-end"
                                  type="time"
                                  className="rtn-input num"
                                  value={activeEnd}
                                  onChange={(e) => setActiveEnd(e.target.value)}
                                />
                              </div>
                            </div>
                          )}
                          <label className="rtn-check-row">
                            <input
                              type="checkbox"
                              checked={idleOnly}
                              onChange={(e) => setIdleOnly(e.target.checked)}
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
                            onChange={(e) => setMaxRunsPerDay(e.target.value)}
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
                            onChange={(e) => setMaxRuns(e.target.value)}
                            placeholder={t("Unlimited")}
                          />
                        </div>
                      </div>
                    </div>
                  </details>

                  {createErr && (
                    <p className="text-label text-fail" role="alert">
                      {createErr}
                    </p>
                  )}
                </div>
        </DrawerShell>
      )}

      {activeRoutine && (
        <DrawerShell
          key={activeRoutine.id}
          kind="routine"
          scrim="board"
          modal
          trapFocus
          size="md"
          preventClose={busy}
          label={routineTitle(activeRoutine, t)}
          title={routineTitle(activeRoutine, t)}
          subtitle={`${scheduleSummary(activeRoutine, t, viewerZone)} · ${targetSummary(activeRoutine, t)}`}
          pills={
            <span className="rtn-pill" data-tone={statusMeta(activeRoutine).tone}>
              <span className="rtn-pill-dot" aria-hidden />
              {t(statusMeta(activeRoutine).label)}
            </span>
          }
          warning={
            actionErr ? <span role="alert">{actionErr}</span> :
            activeRoutine.status === "waiting_approval"
              ? activeRoutine.approval_drift &&
                (activeRoutine.approved_rev !== null || activeRoutine.approved_sha256 !== null)
                ? t("Target file changed since approval — review the updated revision/digest and approve to resume.")
                : t("Owner approval of the live revision/digest is required before this routine runs.")
              : activeRoutine.status === "repoint_required"
                ? t("Destination thread was archived or deleted. Choose a live thread below to resume.")
                : activeRoutine.pause_reason === "auto_paused_failures"
                  ? t("Auto-paused after 10 consecutive failures. Inspect recent runs before resuming.")
                  : undefined
          }
          onClose={() => {
            setOpenId(null);
            setDetail(null);
          }}
          menu={drawerMenu}
          secondary={
            canMutate && !activeRoutine.reminder_state && activeRoutine.status === "on" && (activeRoutine.target_kind !== "reminder" || (!activeRoutine.once_at && !isEventReminder(activeRoutine))) ? (
              <Button
                size="sm"
                variant="secondary"
                onClick={() => void togglePause(activeRoutine)}
                disabled={busy}
              >
                {t("Pause")}
              </Button>
            ) : undefined
          }
          primary={
            canMutate ? (
              (activeRoutine.reminder_state && activeRoutine.reminder_state !== "paused") ||
                (activeRoutine.target_kind === "reminder" && (activeRoutine.once_at || isEventReminder(activeRoutine))) ? undefined : activeRoutine.status === "waiting_approval" ? (
                <Button
                  size="sm"
                  variant="primary"
                  onClick={() => void approveRoutine(activeRoutine)}
                  loading={busy}
                >
                  {t("Approve")}
                </Button>
              ) : activeRoutine.status === "paused" ? (
                <Button
                  size="sm"
                  variant="primary"
                  onClick={() => void togglePause(activeRoutine)}
                  loading={busy}
                >
                  {t("Resume")}
                </Button>
              ) : activeRoutine.status === "on" && activeRoutine.target_kind !== "reminder" ? (
                <Button
                  size="sm"
                  variant="primary"
                  onClick={() => void runRoutineNow(activeRoutine)}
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
                    <span className="slabel">{t(activeRoutine.target_kind === "reminder" ? "Reminder" : "What runs")}</span>
                    {reminderDetails}
                    {activeRoutine.markdown_path && (
                      <dl className="space-y-1">
                        <div className="rtn-kv">
                          <dt>{t("Playbook (.md)")}</dt>
                          <dd className="num">{activeRoutine.markdown_path}</dd>
                        </div>
                        <div className="rtn-kv">
                          <dt>{t("Live revision")}</dt>
                          <dd className="num">{activeRoutine.current_rev ?? t("missing")}</dd>
                        </div>
                        <div className="rtn-kv">
                          <dt>{t("Approved revision")}</dt>
                          <dd className="num">{activeRoutine.approved_rev ?? t("not approved")}</dd>
                        </div>
                      </dl>
                    )}
                    {activeRoutine.script_path && (
                      <dl className="space-y-1">
                        <div className="rtn-kv">
                          <dt>{t("Custom script")}</dt>
                          <dd className="num">{activeRoutine.script_path}</dd>
                        </div>
                        <div className="rtn-kv">
                          <dt>{t("Live SHA-256")}</dt>
                          <dd className="num break-all">
                            {activeRoutine.current_sha256
                              ? `${activeRoutine.current_sha256.slice(0, 16)}…`
                              : t("missing")}
                          </dd>
                        </div>
                        <div className="rtn-kv">
                          <dt>{t("Approved SHA-256")}</dt>
                          <dd className="num break-all">
                            {activeRoutine.approved_sha256
                              ? `${activeRoutine.approved_sha256.slice(0, 16)}…`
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
                        <dd>{scheduleSummary(activeRoutine, t, viewerZone)}</dd>
                      </div>
                      {activeRoutine.target_kind === "reminder" && (
                        <div className="rtn-kv">
                          <dt>{t("Last outcome")}</dt>
                          <dd>{t(reminderOutcome(activeRoutine.last_run_state))}</dd>
                        </div>
                      )}
                      {activeRoutine.target_kind !== "reminder" && activeRoutine.next_due_at && (
                        <div className="rtn-kv">
                          <dt>{t("Next slot")}</dt>
                          <dd className="num">{fmtInZone(activeRoutine.next_due_at, viewerZone) ?? fmtTime(activeRoutine.next_due_at)}</dd>
                        </div>
                      )}
                      {activeRoutine.connection_account && (
                        <div className="rtn-kv">
                          <dt>{t("Pinned account")}</dt>
                          <dd className="num">{activeRoutine.connection_account}</dd>
                        </div>
                      )}
                    </dl>
                    {canMutate && activeRoutine.target_kind !== "reminder" && (
                      <div className="rtn-field mt-2">
                        {c.operator && (
                          <>
                            <label htmlFor="rtn-edit-conn">{t("Connection account")}</label>
                            <select
                              id="rtn-edit-conn"
                              className="rtn-input"
                              value={editConnAccount}
                              onChange={(e) => setEditConnAccount(e.target.value)}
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
                            {activeRoutine.trigger_kind === "event" &&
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
                            onChange={(e) => setRepointThread(e.target.value)}
                            placeholder={t("Default agent inbox")}
                          />
                          <Button
                            size="sm"
                            variant="secondary"
                            onClick={() => void saveRepointThread(activeRoutine)}
                            disabled={busy}
                          >
                            {t("Save delivery")}
                          </Button>
                        </div>
                      </div>
                    )}
                  </div>

                  {activeRoutine.target_kind !== "reminder" && !activeRoutine.once_at && (
                    <div className="rtn-card-box" data-routine-guardrails>
                      <span className="slabel">{t("Proactivity & guardrails")}</span>
                      {canMutate ? (
                        <>
                          {isHeartbeatNotifyRoutine(activeRoutine) && (
                            <div className="rtn-field">
                              <label htmlFor="rtn-edit-notify">{t("Notification mode")}</label>
                              <select
                                id="rtn-edit-notify"
                                className="rtn-input"
                                value={editNotifyMode}
                                disabled={busy}
                                onChange={(e) => {
                                  setEditNotifyMode(e.target.value as HeartbeatNotifyMode);
                                  setGuardrailErr(null);
                                }}
                              >
                                <option value="changes_only">{t("Only when changed (0-token skip)")}</option>
                                <option value="escalations_only">{t("Only @guard escalations")}</option>
                                <option value="always">{t("Always notify")}</option>
                              </select>
                            </div>
                          )}
                          {activeRoutine.trigger_kind === "schedule" && (
                            <>
                              <label className="rtn-check-row">
                                <input
                                  type="checkbox"
                                  checked={editActiveEnabled}
                                  disabled={busy}
                                  onChange={(e) => {
                                    setEditActiveEnabled(e.target.checked);
                                    setGuardrailErr(null);
                                  }}
                                />
                                <span>
                                  {t("Limit to active hours")} ({activeRoutine.timezone ?? companyZone})
                                </span>
                              </label>
                              {editActiveEnabled && (
                                <div className="rtn-guardrails-hours">
                                  <div className="rtn-field">
                                    <label htmlFor="rtn-edit-active-start">{t("Start (HH:MM)")}</label>
                                    <input
                                      id="rtn-edit-active-start"
                                      type="time"
                                      className="rtn-input num"
                                      value={editActiveStart}
                                      disabled={busy}
                                      onChange={(e) => {
                                        setEditActiveStart(e.target.value);
                                        setGuardrailErr(null);
                                      }}
                                    />
                                  </div>
                                  <div className="rtn-field">
                                    <label htmlFor="rtn-edit-active-end">{t("End (HH:MM)")}</label>
                                    <input
                                      id="rtn-edit-active-end"
                                      type="time"
                                      className="rtn-input num"
                                      value={editActiveEnd}
                                      disabled={busy}
                                      onChange={(e) => {
                                        setEditActiveEnd(e.target.value);
                                        setGuardrailErr(null);
                                      }}
                                    />
                                  </div>
                                </div>
                              )}
                              <label className="rtn-check-row">
                                <input
                                  type="checkbox"
                                  checked={editIdleOnly}
                                  disabled={busy}
                                  onChange={(e) => {
                                    setEditIdleOnly(e.target.checked);
                                    setGuardrailErr(null);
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
                                value={editMaxPerDay}
                                disabled={busy}
                                placeholder={t("Unlimited")}
                                onChange={(e) => {
                                  setEditMaxPerDay(e.target.value);
                                  setGuardrailErr(null);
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
                                value={editMaxRuns}
                                disabled={busy}
                                placeholder={t("Unlimited")}
                                onChange={(e) => {
                                  setEditMaxRuns(e.target.value);
                                  setGuardrailErr(null);
                                }}
                              />
                              {(activeRoutine.bound_runs_used ?? 0) > 0 && (
                                <span className="text-micro text-ink-500 num">
                                  {t("Used {used} runs").replace("{used}", String(activeRoutine.bound_runs_used ?? 0))}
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
                              disabled={busy || !guardrailsDirty(activeRoutine)}
                              loading={busy}
                              onClick={() => void saveGuardrails(activeRoutine)}
                            >
                              {t("Save guardrails")}
                            </Button>
                          </div>
                        </>
                      ) : (
                        <dl className="space-y-1">
                          {isHeartbeatNotifyRoutine(activeRoutine) && (
                            <div className="rtn-kv">
                              <dt>{t("Notification mode")}</dt>
                              <dd>{t(notifyModeLabel(readNotifyMode(activeRoutine)))}</dd>
                            </div>
                          )}
                          {activeRoutine.trigger_kind === "schedule" && (
                            <>
                              <div className="rtn-kv">
                                <dt>{t("Active hours")}</dt>
                                <dd className="num">
                                  {activeRoutine.active_hours
                                    ? `${activeRoutine.active_hours.start}–${activeRoutine.active_hours.end}`
                                    : t("Any time")}
                                </dd>
                              </div>
                              <div className="rtn-kv">
                                <dt>{t("Idle only")}</dt>
                                <dd>{activeRoutine.idle_only ? t("On") : t("Off")}</dd>
                              </div>
                            </>
                          )}
                          <div className="rtn-kv">
                            <dt>{t("Max runs per day")}</dt>
                            <dd className="num">
                              {activeRoutine.max_runs_per_day != null ? activeRoutine.max_runs_per_day : t("Unlimited")}
                            </dd>
                          </div>
                          <div className="rtn-kv">
                            <dt>{t("Max total runs")}</dt>
                            <dd className="num">
                              {activeRoutine.max_runs != null ? activeRoutine.max_runs : t("Unlimited")}
                            </dd>
                          </div>
                        </dl>
                      )}
                    </div>
                  )}

                  {activeRoutine.target_kind !== "reminder" && activeRoutine.checklist.length > 0 && (
                    <div className="rtn-card-box">
                      <span className="slabel">{t("Checklist")}</span>
                      <ul className="space-y-1.5 text-label">
                        {activeRoutine.checklist.map((step) => (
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
                <div className="rtn-drawer-form">
                  {!activeRoutine.runs || activeRoutine.runs.length === 0 ? (
                    <p className="text-label text-ink-500">{t("No runs recorded yet.")}</p>
                  ) : (() => {
                    const summary = summarizeRoutineRuns(activeRoutine.runs);
                    const visibleRuns = filterRoutineRuns(activeRoutine.runs, runFilter);
                    const pct = (n: number) => `${Math.round((n / Math.max(1, summary.total)) * 100)}%`;
                    return (
                      <>
                        <section className="rtn-digest-card" data-digest-breakdown aria-label={t("Digest breakdown")}>
                          <div className="rtn-digest-top">
                            <span className="rtn-digest-headline num">
                              {t("{total} runs · {raised} raised · {held} held back")
                                .replace("{total}", String(summary.total))
                                .replace("{raised}", String(summary.raised))
                                .replace("{held}", String(summary.held))}
                              {summary.errors > 0
                                ? ` · ${summary.errors} ${t("failed")}`
                                : ""}
                            </span>
                            {summary.zeroTokenCount > 0 && (
                              <span className="rtn-digest-savings num">
                                {t("{n} skipped · 0 LLM tokens").replace("{n}", String(summary.zeroTokenCount))}
                              </span>
                            )}
                          </div>
                          <div className="rtn-digest-bar" aria-hidden="true">
                            {summary.raised > 0 && (
                              <div className="rtn-digest-bar-seg raised" style={{ width: pct(summary.raised) }} />
                            )}
                            {summary.held > 0 && (
                              <div className="rtn-digest-bar-seg held" style={{ width: pct(summary.held) }} />
                            )}
                            {summary.errors > 0 && (
                              <div className="rtn-digest-bar-seg err" style={{ width: pct(summary.errors) }} />
                            )}
                          </div>
                          {summary.reasons.length > 0 && (
                            <div className="rtn-digest-reasons">
                              {summary.reasons.map((item) => (
                                <span key={item.key} className="rtn-digest-reason-chip num">
                                  {item.count} {t(item.label)}
                                </span>
                              ))}
                            </div>
                          )}
                        </section>

                        <div className="rtn-run-filters" data-run-filters role="group" aria-label={t("Filter recent runs")}>
                          <button
                            type="button"
                            className="rtn-filter-chip num"
                            data-run-filter="all"
                            aria-pressed={runFilter === "all"}
                            onClick={() => setRunFilter("all")}
                          >
                            {t("All")} {summary.total}
                          </button>
                          <button
                            type="button"
                            className="rtn-filter-chip num"
                            data-run-filter="raised"
                            aria-pressed={runFilter === "raised"}
                            onClick={() => setRunFilter("raised")}
                          >
                            {t("Raised")} {summary.raised}
                          </button>
                          <button
                            type="button"
                            className="rtn-filter-chip num"
                            data-run-filter="held"
                            aria-pressed={runFilter === "held"}
                            onClick={() => setRunFilter("held")}
                          >
                            {t("Held back")} {summary.held}
                          </button>
                          {summary.errors > 0 && (
                            <button
                              type="button"
                              className="rtn-filter-chip num"
                              data-run-filter="errors"
                              aria-pressed={runFilter === "errors"}
                              onClick={() => setRunFilter("errors")}
                            >
                              {t("Errors")} {summary.errors}
                            </button>
                          )}
                        </div>

                        {visibleRuns.length === 0 ? (
                          <p className="text-label text-ink-500">{t("No runs match this filter.")}</p>
                        ) : (
                          <div className="ap-rows">
                            {visibleRuns.map((run) => {
                              const disp = describeRoutineRun(run);
                              return (
                                <div key={run.id} className="ap-row rtn-run-row" data-run-id={run.id}>
                                  <span className="rtn-run-main min-w-0">
                                    <span className="rtn-run-head">
                                      <span className="rtn-pill" data-tone={disp.tone}>
                                        <span className="rtn-pill-dot" aria-hidden />
                                        {t(disp.label)}
                                      </span>
                                      <span className="text-ink-500 text-micro">({run.trigger_source})</span>
                                    </span>
                                    {disp.detail && (
                                      <span className="block text-micro text-ink-500">{t(disp.detail)}</span>
                                    )}
                                    {run.error && (
                                      <span className="block text-micro text-fail break-words">{run.error}</span>
                                    )}
                                  </span>
                                  <span className="rtn-run-side">
                                    {c.writable && run.state === "waiting_approval" && (
                                      <span className="flex flex-wrap items-center gap-1.5">
                                        <Button
                                          size="sm"
                                          variant="primary"
                                          onClick={() => void decideRun(run.id, "approve")}
                                          disabled={busy}
                                        >
                                          {t("Approve & send")}
                                        </Button>
                                        <Button
                                          size="sm"
                                          variant="secondary"
                                          onClick={() => void decideRun(run.id, "dismiss")}
                                          disabled={busy}
                                        >
                                          {t("Dismiss")}
                                        </Button>
                                      </span>
                                    )}
                                    <small className="num">
                                      {fmtInZone(run.started_at, viewerZone) ?? fmtTime(run.started_at)}
                                    </small>
                                  </span>
                                </div>
                              );
                            })}
                          </div>
                        )}
                      </>
                    );
                  })()}
                </div>
              ),
            },
          ]}
        >
          {personalReminder && reminderDetails}
        </DrawerShell>
      )}
    </div>
  );
}
