import { useContext, useEffect, useState } from "react";
import { api, ApiError } from "../../lib/api";
import { useTranslate } from "../../lib/locale";
import { navigate } from "../../lib/useLocation";
import { requestComposerFocus, setComposerDraft } from "../app-shell/chat/composerStore";
import Button from "../../ui/Button";
import { IconSettings } from "../../ui/icons";
import { HireBlock, WriteGate } from "../auth/WriteGate";
import RecommendedAppsReminder from "./RecommendedAppsReminder";
import type { Agent, AgentDetail, HiredProfile } from "../../lib/types";
import AgentAvatar, { agentLook } from "./AgentAvatar";
import { AgentChannels } from "./AgentChannels";
import { ConnectRuntime, ProfileDetails, workText } from "./ProfileSeat";
import type { ToastMsg } from "../../ui/Toast";
import { RecoveryBlock } from "./AgentProfile";
import { MASTER } from "../home/master";
import { useInstructionsDoc } from "./useInstructionsDoc";
import { instructionsKind } from "./instructionsDoc";
import AgentTabBody, { AgentSettingsDrawer, Work, type TabContext } from "./AgentTabs";
import {
  categoryLabel,
  durationText,
  hiredText,
  roleOf,
  roleOfProfile,
  runsOnText,
  type RolesState,
} from "./agentRoles";
import { AGENT_TABS, type AgentTab } from "./agentTabModel";
import { isShareableAgent } from "../mentions/candidates";
import {
  agentHoldsWorkButDead,
  agentLocation,
  conversationalOnlyCloud,
  lifecycleBadge,
  lifecycleOf,
  type ProfileWork,
} from "./agentView";
import "./agents.css";

/** CAD-1853: the daemon's truthful cloud-agent projection on an agent page.
 *  Remote ids are distinct from local ids; capabilities are the enforced
 *  ceiling (conversational only), never a claimed shell/git/effect grant. */
interface CloudAgentView {
  id: string;
  state: string;
  connected: boolean;
  principal?: { kind: string; label: string };
  remote_agent_id: string;
  runtime: string;
  model?: string | null;
  provider_session_id?: string | null;
  capabilities?: Record<string, boolean>;
  thread?: { id: string; link?: string | null } | null;
  sessions?: { remote_session_id: string; conversation_id: string; thread?: { id: string; link?: string | null } }[];
  operations?: { operation_id: string; status: string; reply?: { text: string } | null }[];
}

/** The unified agent page at `agents/<alias>`: overview, tabs, settings, and CTA to Channels or Home. */
export default function AgentPage({
  alias,
  observed,
  roles,
  profiles,
  selectedProfile,
  tab,
  routineAgent,
  onTab,
  onBack,
  onOpenIssue,
  hosted,
  groups,
  rosterLoaded,
  rosterFailed,
  rosterStale,
  onRetryRoster,
  operator,
  onRetryAccess,
  hostedBoard,
  scopedRoster = false,
  companyMaster,
  hiredWork,
  onToast,
}: {
  alias: string;
  observed?: Agent;
  roles: RolesState;
  profiles: HiredProfile[];
  selectedProfile?: HiredProfile;
  tab: AgentTab;
  routineAgent?: "assistant";
  onTab: (tab: AgentTab) => void;
  onBack: () => void;
  onOpenIssue: (id: string) => void;
  hosted: boolean;
  /** PM aliases a runtime can join on a native board. */
  groups: string[];
  /** The team list has answered, so a missing alias really is missing. */
  rosterLoaded: boolean;
  rosterFailed: boolean;
  /** The list shows its last answer because the board isn't answering now. */
  rosterStale: boolean;
  onRetryRoster: () => void;
  operator: boolean | null;
  onRetryAccess: () => void;
  hostedBoard: boolean;
  scopedRoster?: boolean;
  /** CAD-2353: this is the company Master. It has no chat yet, so an owner's page for it is the page. */
  companyMaster: boolean;
  /** What a runtime-less profile's card names, if anything. */
  hiredWork: ProfileWork | null;
  onToast: (kind: ToastMsg["kind"], text: string) => void;
}) {
  const boardBlock = useContext(WriteGate);
  const hireBlock = useContext(HireBlock);
  const t = useTranslate();
  const [detail, setDetail] = useState<AgentDetail | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [notServed, setNotServed] = useState(false);
  const [retry, setRetry] = useState(0);

  // The gear opens over the current section; `?tab=settings` opens over Instructions.
  const [gear, setGear] = useState(false);
  const hired = selectedProfile ?? (observed ? undefined : profiles.find((p) => p.alias === alias));
  const masterPage = companyMaster && operator === true;
  const boardIsHosted = hostedBoard || hosted;
  const section = tab === "settings" ? "instructions" : tab;
  const leave = section === "overview" || masterPage ? onBack : () => onTab("overview");
  // Returning to overview closes the gear drawer so subsequent tab visits start clean.
  useEffect(() => {
    if (tab === "overview") setGear(false);
  }, [tab]);
  useEffect(() => {
    // A runtime-less profile is not a registered agent: there is nothing to read.
    // Once the roster has answered, or failed, so a failed read still says so.
    if (hired || (!rosterLoaded && !rosterFailed)) return;
    // A reload after a save keeps what is on screen; only a new alias resets.
    if (retry === 0) setDetail(null);
    setErr(null);
    setNotServed(false);
    let live = true;
    api
      .agent(alias)
      .then((d) => live && setDetail(d))
      .catch((e) => {
        if (!live) return;
        // The board's own "not implemented" is permanent, not a failed read to
        // retry. Another 501, such as an outdated daemon, is an ordinary failure.
        if (e instanceof ApiError && e.status === 501 && e.code === "not_implemented") setNotServed(true);
        else setErr(String(e.message ?? e));
      });
    return () => {
      live = false;
    };
  }, [alias, retry, hired, rosterLoaded, rosterFailed]);

  // Esc leaves the page, unless it is closing something inside it.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      // An open drawer takes Esc for itself, wherever focus is.
      if (document.querySelector("[data-drawer]") !== null) return;
      const target = event.target;
      if (
        target instanceof HTMLElement &&
        (target.closest("input, textarea, select, dialog, [contenteditable]") !== null)
      )
        return;
      leave();
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [leave]);

  const a = detail?.agent;
  const served = a?.instructions ?? null;
  // A collection observation keeps evidence available during loading/failure.
  // Detail carries provider evidence, but not selection provenance or grouping.
  const profile: Agent | undefined = a
    ? {
        group: "",
        group_root: false,
        parked: 0,
        ...observed,
        ...a,
        tasks: observed?.tasks ?? [],
        running: detail.running.length,
        queued: detail.queued,
        unknown: detail.unknown,
        fenced: detail.fenced,
        on: detail.on ?? observed?.on ?? [],
      }
    : observed;
  const isCloud = conversationalOnlyCloud(profile);
  const mailbox = profile?.inbox === true || profile?.provider === "inbox";
  const fenced = detail?.fenced ?? observed?.fenced;
  const recovery = detail?.recovery ?? observed?.recovery;
  const resume = detail?.resume ?? observed?.resume;
  const lifecycle = profile ? lifecycleOf(profile) : "normal";
  const deadHolding = profile ? agentHoldsWorkButDead(profile) : false;
  const params = (a?.params ?? observed?.params) as Record<string, unknown> | undefined;
  const role = hired
    ? roleOfProfile(hired, roles.data)
    : profile
      ? roleOf({ alias }, roles.data, profiles)
      : null;
  const badge = profile ? lifecycleBadge(profile, t) : null;
  const where = isCloud
    ? t("a cloud runtime")
    : profile && agentLocation(profile) === "cloud"
      ? t("a cloud sandbox")
      : t(runsOnText(hosted));
  const categoryText = role ? `${role.title} · ${t(categoryLabel(roles.data, role.category))}` : null;
  const figures = detail?.stats ?? null;
  const cloud =
    (a as unknown as { cloud_agents?: CloudAgentView[] } | undefined)?.cloud_agents ?? [];
  const count = (n: number | null | undefined) => (n === null || n === undefined ? "—" : String(n));
  const stats: [string, string][] =
    role?.kind === "apps"
      ? [
          ["Reports", count(figures?.reports)],
          ["Drafts sent", count(figures?.drafts_sent)],
          ["Avg. turn", durationText(figures?.avg_turn_secs)],
          ["Hired", hiredText(figures?.hired_at)],
        ]
      : [
          ["Tickets done", count(figures?.tasks_done)],
          ["PRs merged", count(figures?.prs_merged)],
          ["Avg. turn", durationText(figures?.avg_turn_secs)],
          ["Hired", hiredText(figures?.hired_at)],
        ];

  // Hosted keeps a profile with a revision; native overwrites the runtime's text.
  // A master, or an agent whose job comes from a settings profile, is read-only.
  const docKind = instructionsKind({
    hired: hired !== undefined,
    hostedBoard: hostedBoard || hosted,
    served,
    master: alias === MASTER,
    profileBound: params?.profile !== undefined,
    // CAD-2354: an owner on the company Master's page edits its text.
    own: masterPage ? "workspace" : null,
  });
  const doc = useInstructionsDoc({
    alias,
    kind: docKind,
    profileId: hired?.id ?? null,
    nativeServed: served,
    writable: operator === true && boardBlock === null && !rosterStale,
    onSaved: () => setRetry((n) => n + 1),
    toast: onToast,
  });

  const unread = err !== null || (notServed && observed === undefined);
  const retryDetail = () => {
    setRetry((r) => r + 1);
    if (!observed) onRetryRoster();
  };
  const isMaster = companyMaster || alias === MASTER;
  const showHomeCta = isMaster && !hired && !mailbox;
  const showChannelsCta = !isMaster && !mailbox && Boolean(profile && isShareableAgent(profile));
  const showHandle = !isMaster && !mailbox && (hired !== undefined || Boolean(profile && isShareableAgent(profile)));
  const unknownOverview501 = section === "overview" && rosterLoaded && !hired && !profile && notServed;
  const writable = operator === true && boardBlock === null && !rosterStale;
  const guidedSetupPrompt = (doc.draft ?? doc.served ?? "").trim()
    ? t("Help me review and refine our Company Master instructions.")
    : t("Help me set up our Company Master instructions step by step — ask me about our business, tone, and approval boundaries.");
  const onGuidedSetup =
    showHomeCta && writable
      ? () => {
          setComposerDraft("home", guidedSetupPrompt);
          navigate("/");
          requestComposerFocus("home");
          if (typeof requestAnimationFrame === "function") {
            requestAnimationFrame(() => requestComposerFocus("home"));
          }
        }
      : undefined;

  const otherAliases = profiles
    .map((p) => p.alias)
    .filter((other) => other.trim().toLowerCase() !== alias.trim().toLowerCase());
  const ctx: TabContext = {
    alias,
    profile,
    observed,
    detail,
    role,
    hosted,
    hostedBoard: hostedBoard || hosted,
    scopedRoster,
    resume,
    onOpenIssue,
    hired,
    otherAliases,
    onRenamed: (nextAlias) => {
      setGear(false);
      navigate(`/agents/${encodeURIComponent(nextAlias)}`);
    },
    operator: operator === true,
    writable,
    // Why the page is read-only, from what it already knows; null when it isn't.
    readOnlyReason:
      operator === false
        ? "Only the operator can edit instructions."
        : operator === null
          ? "We couldn’t confirm your access"
          : (boardBlock ?? (rosterStale ? "The board isn’t answering, so instructions are read-only for now." : null)),
    toast: onToast,
    stats,
    // Without a roster row nothing is known about the agent, so this reads as
    // the failure it is: the board's "not recorded" is only about a known agent.
    detailFailed: unread,
    detailNotServed: notServed && observed !== undefined,
    retryDetail,
    roleRead: roles.data || (hired && !hired.catalogue) ? "read" : roles.error ? "failed" : "reading",
    retryRole: roles.retry,
    doc,
    instructionsPlaceholder: showHomeCta
      ? t("Write shared rules, tone, and approval boundaries for your workspace…")
      : t("Write role instructions, workflow steps, and boundaries for this agent…"),
    onGuidedSetup,
  };

  const cloudCards = (
    <>
      {cloud.length > 0 && (
        <section className="ap-cloud" aria-label={t("Cloud runtime")}>
          {cloud.map((c) => (
            <div key={c.id} className="ap-cloud-card">
              <div className="ap-sub">
                <strong>{t("Cloud runtime")}</strong>
                <span aria-hidden="true">·</span>
                <span>{c.runtime}</span>
                <span aria-hidden="true">·</span>
                <span>{c.state}</span>
                {c.principal && (
                  <>
                    <span aria-hidden="true">·</span>
                    <span>
                      {c.principal.kind === "agent"
                        ? `${t("enrolled peer")} ${c.principal.label}`
                        : t("operator connection")}
                    </span>
                  </>
                )}
              </div>
              <p className="text-micro text-ink-500">
                {t("Model:")} {c.model ?? t("gateway label pending")} · {t("Remote agent:")} {c.remote_agent_id}
              </p>
              <p className="text-micro text-ink-500">
                {t("Capabilities:")} {t("conversation")}
                {", "}
                {t("no tools, MCP, skills, approvals or shell")}
              </p>
              {(c.sessions ?? []).length > 1 && (
                <ul className="text-micro text-ink-500">
                  {(c.sessions ?? []).map((s) => (
                    <li key={s.conversation_id}>
                      {s.thread?.link ? (
                        <a href={s.thread.link}>{s.thread.id}</a>
                      ) : (
                        s.thread?.id ?? s.conversation_id
                      )}
                      {" · "}
                      {s.remote_session_id}
                    </li>
                  ))}
                </ul>
              )}
            </div>
          ))}
        </section>
      )}
    </>
  );

  const showUnreadNotice = unread && !(section === "overview" && !profile && notServed);
  const notices = (
    <>
      {!detail && !err && !notServed && (rosterLoaded || rosterFailed) && (
        <p role="status" className="text-label text-ink-500 mb-3">
          {t("Loading agent details…")}
        </p>
      )}
      {showUnreadNotice && (
        <p role="status" className="text-label text-ink-500 mb-3">
          {t("Some details aren’t available on this board.")}{" "}
          <button type="button" className="lnk" onClick={retryDetail}>
            {t("Retry")}
          </button>
        </p>
      )}
      {deadHolding && (
        <div className="agents-banner tone-fail mb-3" role="status">
          {t("Agent is dead but still holds work — release the claim or reassign before it stalls the ticket.")}
        </div>
      )}
      {lifecycle === "stale-inbox" && profile && (
        <div className="agents-banner tone-info mb-3" role="status">
          {t("Mailbox only — {count} unread, no live endpoint. Drain or archive.").replace("{count}", String(profile.queued))}
        </div>
      )}
      {lifecycle === "idle-holding" && (
        <div className="agents-banner tone-warn mb-3" role="status">
          {t("Not running but still holds a claim — resume it or release the work.")}
        </div>
      )}
      {fenced && (
        <section className="mb-3">
          <h3 className="text-cardtitle font-semibold text-fail">{t("Recovery required")}</h3>
          <p className="text-label text-ink-400 mt-1">
            {t("An operator must inspect the outcome before reconciling.")}
          </p>
          <RecoveryBlock
            text={
              recovery ??
              t("Recovery guidance unavailable. Refresh agent details before taking action.")
            }
          />
        </section>
      )}
    </>
  );

  const manageSubline = hired
    ? hiredWork
      ? workText(hiredWork, t)
      : t("Idle · no runtime")
    : [categoryText ?? a?.role ?? observed?.role ?? t("Agent"), badge?.label, t("runs on {where}").replace("{where}", () => where)]
        .filter(Boolean)
        .join(" · ");

  return (
    <main className="agents-page px-4 lg:px-8 pt-6 pb-9 w-full">
      <button type="button" className="rc-back" onClick={onBack}>
        ← {t("Agents")}
      </button>
      <header className="ap-hero">
        <AgentAvatar
          slug={hired ? "custom" : agentLook(alias, params)}
          look={hired ? (hired.look ?? undefined) : typeof params?.look === "string" ? params.look : undefined}
          still={lifecycle !== "active"}
          active={lifecycle === "active"}
          size={48}
        />
        <div className="min-w-0">
          {isMaster && boardIsHosted ? (
            <>
              <div className="ap-hero-title-row">
                <h1>{t("Company Master")}</h1>
                <span className="sk-owner-chip">{t("Company · Owners only")}</span>
                {lifecycle === "active" && (
                  <span className="ap-running-pill" role="status">
                    <span className="rc-dot" aria-hidden="true" />
                    {t("Running")}
                  </span>
                )}
              </div>
              <div className="ap-sub">
                <span>{t("Shared company rules, tone, and approval guardrails for your workspace.")}</span>
              </div>
            </>
          ) : (
            <>
              <h1>{alias}</h1>
              <div className="ap-sub">
                {showHandle && (
                  <>
                    <span className="num" data-agent-handle="">@{alias}</span>
                    <span aria-hidden="true">·</span>
                  </>
                )}
                <span>{manageSubline}</span>
              </div>
            </>
          )}
        </div>
        {(showHomeCta || showChannelsCta || (!boardIsHosted && !isCloud && !mailbox)) && (
          <div className="ap-acts">
            {showHomeCta && (
              <Button variant="primary" size="sm" href="/">
                {t("Open in Home")}
              </Button>
            )}
            {showChannelsCta && (
              <Button variant="primary" size="sm" href="/threads">
                {t("Mention in channel")}
              </Button>
            )}
            {!boardIsHosted && !isCloud && !mailbox && (
              <Button variant="ghost" size="sm" aria-label={t("Agent settings")} title={t("Settings")} onClick={() => setGear(true)}>
                <IconSettings />
              </Button>
            )}
          </div>
        )}
      </header>

      {cloudCards}

      {hired && !isMaster && (
        <RecommendedAppsReminder
          profile={hired}
          role={role}
          canManage={boardIsHosted && hireBlock === null && operator !== false}
        />
      )}

      {!hired && notices}

      {!rosterLoaded && !rosterFailed && !hired && !profile && (
        <p role="status" className="rc-note mb-3">
          {t("Loading agents…")}
        </p>
      )}

      {!rosterLoaded && rosterFailed && !hired && !profile && section === "overview" && (
        <div className="ap-now mb-3" role="status">
          <b>{t("Could not load agents")}</b>
          <div className="mt-2">
            <Button size="sm" onClick={onRetryRoster}>
              {t("Retry")}
            </Button>
          </div>
        </div>
      )}

      {rosterLoaded && !hired && !profile && (err !== null || notServed) && (
        <div className="ap-now mb-3" role="status">
          <b>{t("No agent named {alias}").replace("{alias}", () => alias)}</b>
          <p className="rc-note mt-1">{t("It may have been removed. Pick another agent from the list.")}</p>
        </div>
      )}

      {operator === null && section === "overview" && (
        <p role="status" className="rc-note mb-3">
          {t("We couldn’t confirm your access")}{" "}
          <button type="button" className="lnk" onClick={onRetryAccess}>
            {t("Retry")}
          </button>
        </p>
      )}

      {mailbox ? (
        <p className="rc-note">
          {t("This is a mailbox, not an agent")}. {t("Mail waits here until an agent reads it.")}
        </p>
      ) : !isCloud && !unknownOverview501 && (
        <>
          <nav className="ap-tabs" role="tablist" aria-label={t("Agent sections")}>
            {AGENT_TABS.map((entry) => (
              <button
                key={entry.id}
                type="button"
                role="tab"
                id={`ap-tab-${entry.id}`}
                aria-selected={section === entry.id}
                aria-controls="ap-panel"
                className="ap-tab"
                onClick={() => onTab(entry.id)}
              >
                {t(entry.label)}
              </button>
            ))}
          </nav>
          <div id="ap-panel" role="tabpanel" aria-labelledby={`ap-tab-${section}`}>
            {section === "overview" ? (
              hired ? (
                <div className="ap-body">
                  <ProfileDetails
                    profile={hired}
                    work={hiredWork}
                    onOpenIssue={onOpenIssue}
                  />
                  {boardIsHosted && !isMaster && <AgentChannels profileId={hired.id} />}
                  <ConnectRuntime profile={hired} hosted={boardIsHosted} groups={groups} />
                </div>
              ) : (
                <Work c={ctx} />
              )
            ) : section === "routines" && routineAgent ? (
              <>
                <p className="text-label text-ink-400">{t("Agent")}: {routineAgent}</p>
                <AgentTabBody key={`routine:${routineAgent}`} tab={section} c={{ ...ctx, alias: routineAgent }} />
              </>
            ) : (
              <AgentTabBody key={`${alias}:${section}`} tab={section} c={ctx} />
            )}
          </div>
          {!boardIsHosted && (gear || tab === "settings") && (
            <AgentSettingsDrawer
              c={ctx}
              onClose={() => {
                setGear(false);
                if (tab === "settings") onTab("instructions");
              }}
            />
          )}
        </>
      )}
    </main>
  );
}
