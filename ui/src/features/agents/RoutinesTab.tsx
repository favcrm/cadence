import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  api,
  type MemberAssistantMorningBrief,
  type MorningBriefScheduleDays,
} from "../../lib/api";
import { ApiError } from "../../lib/apiError";
import { useTranslate } from "../../lib/locale";
import { useTimeZones } from "../../lib/timeZone";
import type {
  AgentEndpoint,
  Connection,
  Routine,
  RoutineRun,
  StagedRoutineProposal,
} from "../../lib/types";
import Button from "../../ui/Button";
import type { TabContext } from "./AgentTabs";
import { IncomingEndpointsSection } from "./IncomingEndpointsSection";
import { MorningBriefCard } from "./MorningBriefCard";
import { RoutineCreateDrawer } from "./RoutineCreateDrawer";
import { RoutineDetailDrawer } from "./RoutineDetailDrawer";
import { buildGuardrailsUpdate, type RoutineGuardrailEdits } from "./RoutineGuardrailsCard";
import { RoutineListsSection, RoutineRow } from "./RoutineListsSection";
import { readNotifyMode } from "./routineRunsView";
import { routinesApi } from "./routinesApi";
import { HH_MM_RE, isEventReminder } from "./routinesModel";
import "./routines.css";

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
  const [guardrailEdits, setGuardrailEdits] = useState<RoutineGuardrailEdits>({
    notifyMode: "changes_only",
    activeEnabled: false,
    activeStart: "09:00",
    activeEnd: "18:00",
    idleOnly: false,
    maxPerDay: "",
    maxRuns: "",
  });
  const [guardrailErr, setGuardrailErr] = useState<string | null>(null);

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
    setGuardrailEdits({
      notifyMode: readNotifyMode(r),
      activeEnabled: Boolean(r.active_hours),
      activeStart: r.active_hours?.start ?? "09:00",
      activeEnd: r.active_hours?.end ?? "18:00",
      idleOnly: Boolean(r.idle_only),
      maxPerDay: r.max_runs_per_day != null ? String(r.max_runs_per_day) : "",
      maxRuns: r.max_runs != null ? String(r.max_runs) : "",
    });
  }, []);

  useEffect(() => {
    setActionErr(null);
    setGuardrailErr(null);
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

  const saveGuardrails = async (r: Routine) => {
    if (busy || !canMutate) return;
    const result = buildGuardrailsUpdate(r, guardrailEdits, t);
    if (!result.ok) {
      setGuardrailErr(result.error);
      return;
    }

    setBusy(true);
    setGuardrailErr(null);
    setActionErr(null);
    try {
      const res = await routinesApi.update(r.id, result.body);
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
            onClick={() => setCreating(true)}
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
        <MorningBriefCard
          brief={brief}
          briefEnabled={briefEnabled}
          briefTime={briefTime}
          briefDays={briefDays}
          briefDirty={briefDirty}
          briefSaving={briefSaving}
          briefErr={briefErr}
          canMutate={canMutate}
          viewerZone={viewerZone}
          onToggleEnabled={() => setBriefEnabled((v) => !v)}
          onTimeChange={setBriefTime}
          onDaysChange={setBriefDays}
          onSave={() => void saveBrief()}
        />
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
            {personalReminders.length ? <div className="ap-rows">{personalReminders.map((r) => (
              <RoutineRow key={r.id} routine={r} viewerZone={viewerZone} onOpen={setOpenId} />
            ))}</div> : <p className="text-label text-ink-500">{t("No reminders yet.")}</p>}
          </section>}
          <RoutineListsSection
            waitingRuns={waitingRuns}
            proposals={agentProposals}
            scheduled={scheduled}
            events={events}
            canMutate={canMutate}
            busy={busy}
            viewerZone={viewerZone}
            onOpenRoutine={setOpenId}
            onDecideRun={(runId, decision) => void decideRun(runId, decision)}
            onDecideProposal={(proposalId, decision) => void decideProposal(proposalId, decision)}
          />
        </>
      )}

      <RoutineCreateDrawer
        open={creating}
        alias={c.alias}
        agentLabel={agentLabel}
        operator={c.operator}
        companyZone={companyZone}
        connections={connections}
        endpoints={endpoints}
        busy={busy}
        onBusyChange={setBusy}
        onClose={() => setCreating(false)}
        onCreated={(routineId) => {
          setCreating(false);
          load();
          setOpenId(routineId);
          c.toast("ok", t("Routine created — review and approve to turn on."));
        }}
      />

      {activeRoutine && (
        <RoutineDetailDrawer
          routine={activeRoutine}
          operator={c.operator}
          personalAssistant={Boolean(c.personalAssistant)}
          writable={c.writable}
          canMutate={canMutate}
          busy={busy}
          viewerZone={viewerZone}
          companyZone={companyZone}
          connections={connections}
          detailRefreshing={detailRefreshing}
          detailRefreshFailed={detailRefreshFailed}
          actionErr={actionErr}
          editConnAccount={editConnAccount}
          repointThread={repointThread}
          guardrailEdits={guardrailEdits}
          guardrailErr={guardrailErr}
          onClose={() => {
            setOpenId(null);
            setDetail(null);
          }}
          onApprove={() => void approveRoutine(activeRoutine)}
          onRunNow={() => void runRoutineNow(activeRoutine)}
          onTogglePause={() => void togglePause(activeRoutine)}
          onRemove={() => void removeRoutine(activeRoutine)}
          onEditConnAccountChange={setEditConnAccount}
          onRepointThreadChange={setRepointThread}
          onSaveDelivery={() => void saveRepointThread(activeRoutine)}
          onGuardrailEditChange={(patch) => {
            setGuardrailEdits((cur) => ({ ...cur, ...patch }));
            setGuardrailErr(null);
          }}
          onSaveGuardrails={() => void saveGuardrails(activeRoutine)}
          onDecideRun={(runId, decision) => void decideRun(runId, decision)}
          onReminderChange={(routine, action) => {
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
          onCheckReminderStatus={() => {
            detailGeneration.current++;
            setDetailRefreshing(true);
            setDetailRefresh((n) => n + 1);
          }}
        />
      )}
    </div>
  );
}
