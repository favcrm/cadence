import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { api, ApiError } from "../../lib/api";
import { routinesApi } from "../agents/routinesApi";
import { cache, resources } from "../../lib/resources";
import { useMaybeResource } from "../../lib/useResource";
import { EMAIL_CONNECTIONS_HREF, routePath, type ConnectionPage } from "../../lib/router";
import { navigate } from "../../lib/useLocation";
import type {
  Connection,
  ConnectionProvider,
  ConnectionSite,
  CustomMcpConnectionSummary,
  HostedAccount,
  TempChannelAuditCounts,
} from "../../lib/types";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import { ResourceGate, StaleChip } from "../../ui/ResourceStatus";
import { IconCheck, IconLock, IconPin, IconRefresh, IconWarning } from "../../ui/icons";
import PageState from "../../ui/PageState";
import {
  acceptsHosted,
  acceptsSmtp,
  acceptsToken,
  canManage,
  capabilityWords,
  connectionCapabilities,
  connectionNeedsAttention,
  connectedBannerText,
  enrollmentSupport,
  hostedAccount,
  hostedAccountLine,
  hostedProvider,
  hostedReturn,
  type HostedReturn,
  hostedTime,
  isAvailable,
  pinWord,
  providerServiceLabel,
  readinessText,
  returnedRow,
  rowVisibility,
  scopeHint,
  serviceGroups,
  serviceLabel,
  showsPolicyPanel,
  smtpPortTlsError,
  smtpSummary,
  isSmtpSender,
  smtpUnreadable,
  smtpErrorMessage,
  toolAsksFirst,
  toolsSummary,
  verificationSupport,
  visibilityBadge,
  visibilityConfirmed,
  type VerificationOutcome,
} from "./connectionsView";
import { connectErrorText, PRESETS, portFor, type Preset, type TlsMode } from "./hostedSmtpView";
import { errorCopy, openTrustedEntry } from "../connections/credentialRequestView";
import { useProtectedEntry } from "../connections/useProtectedEntry";
import { RecentCredentialRequestList } from "../connections/CredentialRequestCard";
import SmtpAccountForm from "./SmtpAccountForm";
import Switch from "../../ui/Switch";
import DrawerShell from "../app-shell/shared/DrawerShell";
import TempChannelsTab from "./TempChannelsTab";
import {
  connectionsTabParam,
  tempChannelFocusParam,
  type ConnectionsTab,
} from "./tempChannelsView";
import {
  CustomMcpConnectDrawer,
  CustomMcpInspectDrawer,
  type CustomMcpDrawerTab,
} from "./CustomMcpDrawer";
import {
  customMcpAuthLabel,
  customMcpReturn,
  customMcpStatusView,
  mcpFocusParam,
  type CustomMcpReturn,
} from "./customMcpView";
import { withoutConnectParams } from "../workspace-apps/socialConnect";
import { connectionLabel } from "../../lib/connections";
import { hostedConnectError, hostedConnectUrl, UI_HOSTED_REFUSED } from "./hostedConnect";
import { useTranslate } from "../../lib/locale";
import { ConnectionAssetPicker, isAssetPinningProvider } from "./ConnectionAssetPicker";
import CalendarSetup, { useCalendarSetup } from "./CalendarSetup";
import "./connections.css";

/**
 * CAD-1013 safe enrollment errors. A provider/daemon refusal can carry
 * raw downstream text that echoes the credential the operator just
 * typed (SMTP host/password in a TLS or auth error). The UI never
 * renders `ApiError.message` on this path — it renders a stable, typed
 * `code` mapped to a safe reason + recovery, and falls back to a
 * generic message when the code is absent or unknown. New typed codes
 * land here as the backend (CAD-1014) supplies them; anything else is
 * deliberately non-specific.
 */
// UI-owned copy: kept as English keys, translated at render (never stored translated).
const UI_CUSTODY_UNPROTECTED = "The daemon cannot isolate this credential from agents using the same system account, so it refused to store it — nothing was stored. To save it anyway, tick the storage-consent box below, then retry — it is never pre-selected.";
const UI_ENROLL_UNCERTAIN = "Could not confirm the connection was added. Check your connections before retrying.";

const ENROLL_ERROR: Record<string, string> = {
  // The only stable code the daemon actually emits on this path
  // (platform_rpc enroll): custody_unprotected. It can truthfully say
  // nothing was stored — the daemon refused before custody took the
  // credential. Invented codes for non-emitted paths would only mask a
  // future fix under a false specific; the generic fallback below is the
  // honest answer until the backend emits a real code.
  custody_unprotected: UI_CUSTODY_UNPROTECTED,
};

/**
 * CAD-1013: the scopes an SMTP sender must enroll — exactly the reviewed
 * send-capability scopes on the provider descriptor, never the union of
 * every provider permission. Falls back to the reviewed-union hint only
 * when no send capability is declared (kept narrow, still reviewed).
 */
function smtpRequiredScopes(provider: ConnectionProvider | null): string[] {
  const caps = provider?.descriptor?.capabilities ?? [];
  // Only the reviewed send-capability scopes — a provider that declares
  // none cannot express an SMTP enrollment, so return empty rather than
  // falling back to the union of every permission it happens to list.
  const seen = new Set<string>();
  for (const cap of caps) {
    if (cap.effect === "send") for (const scope of cap.scopes ?? []) seen.add(scope);
  }
  return [...seen].sort();
}

function enrollErrorMessage(e: unknown): string {
  const err = e instanceof ApiError ? e : null;
  const code = err?.code;
  if (code !== undefined && code in ENROLL_ERROR) return ENROLL_ERROR[code];
  // Unknown or absent code: never surface the raw downstream text — it
  // can echo the credential. The network outcome may be uncertain (the
  // daemon can commit before a lost response), so do not claim 'nothing
  // was saved' — ask the operator to confirm before retrying instead.
  return UI_ENROLL_UNCERTAIN;
}

/** The add/setup/detail routes under the connections section. */
function connectionsIndexHref(): string {
  return routePath({ screen: "settings", section: "connections" });
}
function connectionAddHref(): string {
  return routePath({ screen: "settings", section: "connections", page: { kind: "add" } });
}
function connectionAddProviderHref(provider: string): string {
  return routePath({
    screen: "settings",
    section: "connections",
    page: { kind: "addProvider", provider },
  });
}
function connectionDetailHref(id: string): string {
  return routePath({
    screen: "settings",
    section: "connections",
    page: { kind: "detail", id },
  });
}

const emptyGate = {
  data: null,
  status: "loading" as const,
  error: null,
  asOf: null,
  inFlight: false,
};

/**
 * Settings → Connections (CAD-585, CAD-1319): the operator's view of
 * exact provider accounts — the reviewed providers, the always-present
 * Local outbox, enrolled credentials and their local configuration
 * check, rotation and revocation.
 *
 * Presentation is a small routed family, all under the existing
 * screen=settings / section=connections route object so the sidebar
 * and section tabs stay selected:
 *
 *   /settings/connections                  index of services + accounts
 *   /settings/connections/new              the service chooser
 *   /settings/connections/new/<provider>   one service's pinned setup
 *   /settings/connections/account/<id>     one connection's detail
 *
 * Reads and writes go through the existing strict HTTP APIs
 * (`/api/connection-providers`, `/api/connections…`), operator-only
 * like the daemon RPC they relay. A token exists only in the immediate
 * form state of the create/rotate request that carries it — it is
 * cleared the moment the request settles and is never stored, logged
 * or rendered. A non-operator or a read-only board never mounts the
 * form or the guarded detail actions — the fetch guards below mean no
 * resource request is even issued for them.
 */
export default function Connections({
  viewer,
  page,
  hostedBoard = false,
  emailAvailable = true,
}: {
  /** A hosted board manages keys for you, and only serves the actions it can do. */
  hostedBoard?: boolean;
  emailAvailable?: boolean;
  viewer: {
    operator: boolean | null;
    readOnly: boolean;
    /** CAD-1193: splits the `operator: null` unknown into checking
     *  vs a completed-but-unanswered check. */
    access?: "checking" | "unavailable" | null;
    onRetryAccess?: () => void;
  };
  page?: ConnectionPage;
}) {
  const canWrite = viewer.operator === true && !viewer.readOnly;
  // Unknown access grants nothing on any Connections route. Reuse the
  // index's checking/unavailable state until the bounded proof answers.
  if (viewer.operator === null) {
    return <ConnectionsIndex viewer={viewer} canWrite={false} hostedBoard={hostedBoard} emailAvailable={emailAvailable} />;
  }
  const provenViewer = { ...viewer, operator: viewer.operator };
  if (page?.kind === "add" || page?.kind === "addProvider") {
    return <ConnectionsAdd viewer={provenViewer} canWrite={canWrite} page={page} />;
  }
  if (page?.kind === "detail") {
    // Keyed to the id: an id change remounts the page so a stale
    // per-mount `answered` flag can never carry the proof across ids.
    return <ConnectionsDetail key={page.id} viewer={provenViewer} canWrite={canWrite} id={page.id} hostedBoard={hostedBoard} emailAvailable={emailAvailable} />;
  }
  return <ConnectionsIndex viewer={viewer} canWrite={canWrite} hostedBoard={hostedBoard} emailAvailable={emailAvailable} />;
}

/**
 * The connections index: every registered service and enrolled account,
 * grouped by provider. Accounts are compact links to their own detail
 * pages — nothing expands in place.
 */
/** The daemon's own custody facts, stated as reported — never inferred from
 *  a stored flag and never presented as protection when isolation is absent. */
export function CustodyStatusPanel({ canWrite }: { canWrite: boolean }) {
  const t = useTranslate();
  const [custody, setCustody] = useState<{
    configured: boolean;
    unlocked: boolean;
    fenced: boolean;
    isolation: string;
    protected: boolean;
  } | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let live = true;
    api
      .connectionCustodyStatus()
      .then((reply) => {
        if (live) setCustody(reply.custody);
      })
      .catch(() => {
        if (live) setFailed(true);
      });
    return () => {
      live = false;
    };
  }, []);
  const isolated = custody !== null && custody.isolation !== "none";
  return (
    <section className="card px-4 py-3.5 min-w-0" aria-labelledby="custody-title" data-custody-panel>
      <h2 id="custody-title" className="text-cardtitle font-medium text-ink-100">{t("Credential custody")}</h2>
      {custody === null ? (
        <p className="text-label text-ink-500 mt-2" role={failed ? "alert" : "status"}>
          {failed
            ? t("The daemon did not report custody state — treat protected entry as unavailable.")
            : t("Reading custody state…")}
        </p>
      ) : (
        <dl className="mt-2 space-y-1 text-label min-w-0">
          <div className="flex flex-wrap gap-x-2">
            <dt className="text-ink-500">{t("Encrypted store")}</dt>
            <dd className="text-ink-200">{custody.configured ? t("configured") : t("not configured")}</dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt className="text-ink-500">{t("Key session")}</dt>
            <dd className="text-ink-200">
              {custody.fenced ? t("fenced") : custody.unlocked ? t("unlocked") : t("locked")}
            </dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt className="text-ink-500">{t("Runtime isolation")}</dt>
            <dd className={isolated ? "text-ink-200" : "text-warn"}>
              {isolated ? custody.isolation : t("none — encrypted storage only, not isolated from same-account agents")}
            </dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt className="text-ink-500">{t("Protected entry")}</dt>
            <dd className={custody.protected && isolated ? "text-ink-200" : "text-warn"}>
              {custody.protected && isolated
                ? t("the daemon reports a protected profile")
                : t("unavailable — protected enrollment/verification will refuse")}
            </dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt className="text-ink-500">{t("Loaded runtime")}</dt>
            <dd className="text-ink-400">{t("not reported by this daemon")}</dd>
          </div>
        </dl>
      )}
      <p className="text-micro text-ink-500 mt-2 break-words">
        {t("These are the daemon's reported facts. Encryption alone does not isolate a same-account agent, and a stored flag is not a verified runtime.")}
        {canWrite ? "" : " " + t("Read-only access — nothing here can be changed.")}
      </p>
    </section>
  );
}

function ConnectionsIndex({
  viewer,
  canWrite,
  hostedBoard,
  emailAvailable,
}: {
  hostedBoard: boolean;
  emailAvailable: boolean;
  viewer: {
    operator: boolean | null;
    readOnly: boolean;
    access?: "checking" | "unavailable" | null;
    onRetryAccess?: () => void;
  };
  canWrite: boolean;
}) {
  const t = useTranslate();
  // The board access proof resolves to false for a member and true for an owner.
  // Both can set up a personal connection; an unanswered proof grants neither.
  const verifiedMember = viewer.operator === false;
  const verifiedOwner = viewer.operator === true;
  const canUseHostedPersonalConnections = hostedBoard && !viewer.readOnly && (verifiedMember || verifiedOwner);
  const calendarSetup = useCalendarSetup(canUseHostedPersonalConnections);
  const listRes = viewer.operator
    ? (hostedBoard ? resources.connectionsSummary : resources.connections)
    : null;
  const listState = useMaybeResource(listRes);
  useEffect(() => {
    if (listRes) void listRes.revalidate();
  }, [listRes]);
  const rows = listState?.data ?? [];

  // CAD-2556: Custom MCP servers (hosted workspaces only; older deployments returning 404 degrade quietly).
  const [mcpRows, setMcpRows] = useState<CustomMcpConnectionSummary[]>([]);
  const [mcpLoaded, setMcpLoaded] = useState(false);
  const [mcpConnectOpen, setMcpConnectOpen] = useState(false);
  const [openMcpId, setOpenMcpId] = useState<string | null>(null);
  const [openMcpTab, setOpenMcpTab] = useState<CustomMcpDrawerTab>("tools");
  const [mcpReturned, setMcpReturned] = useState<CustomMcpReturn | null>(() =>
    typeof window === "undefined" || !hostedBoard ? null : customMcpReturn(window.location.search),
  );
  const [mcpFocus, setMcpFocus] = useState<string | null>(() =>
    typeof window === "undefined" || !hostedBoard ? null : mcpFocusParam(window.location.search),
  );
  const mcpAutoOpened = useRef(false);

  // CAD-2627 / AOS-693: Hosted board underline tabs (Connected services | Temp channels).
  const [activeTab, setActiveTab] = useState<ConnectionsTab>(() =>
    typeof window === "undefined" || !hostedBoard ? "services" : connectionsTabParam(window.location.search),
  );
  const [initialTempChannelId] = useState<string | null>(() =>
    typeof window === "undefined" || !hostedBoard ? null : tempChannelFocusParam(window.location.search),
  );
  const [tempCounts, setTempCounts] = useState<TempChannelAuditCounts | null>(null);
  const servicesTabRef = useRef<HTMLButtonElement | null>(null);
  const tempTabRef = useRef<HTMLButtonElement | null>(null);

  const visibleRows = rows.filter((row) => !(emailAvailable && isSmtpSender(row)) && (!mcpLoaded || row.provider !== "custom_mcp"));
  const [openId, setOpenId] = useState<string | null>(null);
  const open = visibleRows.find((row) => row.id === openId) ?? null;
  const openMcp = mcpRows.find((row) => row.id === openMcpId) ?? null;
  // CAD-2428: a hosted connect returns here with `?aos_connect=…&toolkit=…`. The URL is read once,
  // then dropped so a reload does not repeat the banner; the account shown comes from the list.
  const [returned, setReturned] = useState(() =>
    typeof window === "undefined" ? null : hostedReturn(window.location.search),
  );
  const calendarOutcome = hostedBoard && returned?.toolkit === "googlecalendar" ? returned.outcome : null;
  const calendarHandled = calendarOutcome !== null && calendarSetup.state !== "unsupported";
  const genericReturn =
    returned !== null && returned.toolkit !== "custom_mcp" &&
    returned.outcome !== "cancelled" && !calendarHandled
      ? returned
      : null;

  // On hosted boards the index renders directly from `/api/connections?view=summary`;
  // `/api/connection-providers` is loaded only on `+ Add`, native boards, or non-hosted details.
  const needProviders = Boolean(
    viewer.operator &&
      (!hostedBoard ||
        (open !== null && !hostedAccount(open)) ||
        genericReturn !== null),
  );
  const providersRes = needProviders ? resources.connectionProviders : null;
  const providersState = useMaybeResource(providersRes);
  useEffect(() => {
    if (providersRes) void providersRes.revalidate();
  }, [providersRes]);
  const providers = providersState?.data ?? [];
  const catalogUnavailable = providersRes !== null && providersState?.status === "empty";
  const partialRes = viewer.operator && hostedBoard ? resources.connectionsPartial : null;
  const partialState = useMaybeResource(partialRes);
  const partial = partialState?.data?.partial === true;

  const detailRes = viewer.operator && hostedBoard && open !== null ? resources.connectionDetail(open.id) : null;
  const detailState = useMaybeResource(detailRes);
  useEffect(() => {
    if (detailRes) void detailRes.revalidate();
  }, [detailRes]);
  const drawerRow = detailState?.data ?? open;
  const toolsLoading = Boolean(
    hostedBoard &&
      open !== null &&
      !detailState?.data &&
      (detailState?.status === "loading" || detailState?.inFlight) &&
      (hostedAccount(open)?.tools.length ?? 0) === 0,
  );

  useEffect(() => {
    if (!hostedBoard || viewer.operator === null) return;
    let alive = true;
    void api
      .tempChannelsList({ limit: 1 })
      .then((res) => {
        if (alive && res.counts) setTempCounts(res.counts);
      })
      .catch(() => {
        // Older servers return 404; degrade silently until user opens the tab or upgrades.
      });
    return () => {
      alive = false;
    };
  }, [hostedBoard, viewer.operator]);

  const loadCustomMcp = (stillMounted?: () => boolean) => {
    if (!hostedBoard || viewer.operator === null) return;
    api
      .customMcpList(false)
      .then((res) => {
        if (stillMounted && !stillMounted()) return;
        setMcpRows(res.connections ?? []);
        setMcpLoaded(true);
      })
      .catch(() => {
        if (!stillMounted || stillMounted()) setMcpLoaded(false);
      });
  };

  useEffect(() => {
    let alive = true;
    loadCustomMcp(() => alive);
    return () => {
      alive = false;
    };
  }, [hostedBoard, viewer.operator]);

  const invalidateConnections = () => {
    void resources.connectionsSummary.invalidate();
    void resources.connections.invalidate();
    if (detailRes) void detailRes.invalidate();
    cache.invalidate("smtp-connections");
  };
  const calendarProps = {
    state: calendarSetup.state,
    signInIncomplete: calendarOutcome === "failed" || calendarOutcome === "cancelled",
    onDismiss: () => setReturned(null),
    refresh: calendarSetup.refresh,
    onChanged: (connectionId: string) => {
      if (!viewer.operator) return;
      void resources.connectionsSummary.invalidate();
      if (open?.id === connectionId && detailRes) void detailRes.invalidate();
    },
  };

  const refresh = () => {
    if (listRes) void listRes.refresh();
    if (detailRes) void detailRes.refresh();
    if (providersRes) void providersRes.revalidate();
    loadCustomMcp();
  };
  const groups = serviceGroups(providers, visibleRows);
  useEffect(() => {
    if (returned === null && mcpReturned === null && mcpFocus === null) return;
    navigate(
      window.location.pathname + withoutConnectParams(window.location.search) + window.location.hash,
      { replace: true },
    );
  }, [returned, mcpReturned, mcpFocus]);

  useEffect(() => {
    if (!mcpLoaded || mcpAutoOpened.current) return;
    if (mcpReturned?.outcome === "connected" && mcpReturned.connectionId) {
      const hit = mcpRows.find((row) => row.id === mcpReturned.connectionId);
      if (hit) {
        mcpAutoOpened.current = true;
        setOpenMcpId(hit.id);
        setOpenMcpTab(hit.status === "auth_expired" ? "auth" : "tools");
      }
      return;
    }
    if (mcpFocus !== null) {
      const norm = mcpFocus.toLowerCase();
      const hit = mcpRows.find((row) => row.name.toLowerCase() === norm || row.id === mcpFocus);
      if (hit) {
        mcpAutoOpened.current = true;
        setOpenMcpId(hit.id);
        setOpenMcpTab(hit.status === "auth_expired" ? "auth" : "tools");
      }
    }
  }, [mcpLoaded, mcpRows, mcpReturned, mcpFocus]);

  const newRow =
    genericReturn?.outcome === "connected" && viewer.operator
      ? returnedRow(visibleRows, genericReturn.toolkit)
      : null;

  const onTabKeyDown = (e: React.KeyboardEvent<HTMLElement>) => {
    const order: { id: ConnectionsTab; ref: React.RefObject<HTMLButtonElement | null> }[] = [
      { id: "services", ref: servicesTabRef },
      { id: "temp-channels", ref: tempTabRef },
    ];
    const idx = order.findIndex((item) => item.id === activeTab);
    if (idx === -1) return;
    let nextIdx = idx;
    if (e.key === "ArrowRight") nextIdx = (idx + 1) % order.length;
    else if (e.key === "ArrowLeft") nextIdx = (idx - 1 + order.length) % order.length;
    else if (e.key === "Home") nextIdx = 0;
    else if (e.key === "End") nextIdx = order.length - 1;
    else return;
    e.preventDefault();
    const next = order[nextIdx];
    setActiveTab(next.id);
    next.ref.current?.focus();
  };

  return (
    <section className="px-4 lg:px-8 py-5 min-w-0" aria-labelledby="connections-title">
      <div className="flex flex-wrap items-start gap-3 mb-4">
        <div className="min-w-0 flex-1">
          <h1 id="connections-title" className="text-section font-medium text-ink-100">{t("Connections")}</h1>
          <p className="text-label text-ink-400 mt-1 break-words">{t("The accounts your apps use. Credentials stay here; each app chooses how it uses them.")}</p>
        </div>
        {(viewer.operator || (!viewer.readOnly && hostedBoard)) && (!hostedBoard || activeTab === "services") && (
          <div className="flex flex-wrap gap-1.5 shrink-0 items-center">
            {viewer.operator && <StaleChip state={listState ?? emptyGate} />}
            {providersRes && <StaleChip state={providersState ?? emptyGate} />}
            {!viewer.readOnly && hostedBoard && (
              <Button
                size="sm"
                variant="secondary"
                onClick={() => setMcpConnectOpen(true)}
              >
                {t("+ Connect custom MCP server")}
              </Button>
            )}
            {canWrite && (
              <Link href={connectionAddHref()} className="settings-quiet">{t("+ Add")}</Link>
            )}
          </div>
        )}
      </div>

      {hostedBoard && viewer.operator !== null && (
        <nav className="conn-tabs" role="tablist" aria-label={t("Connections sections")} onKeyDown={onTabKeyDown}>
          <button
            ref={servicesTabRef}
            id="conn-tab-services"
            type="button"
            role="tab"
            aria-selected={activeTab === "services"}
            aria-controls="conn-panel-services"
            className="conn-tab"
            onClick={() => setActiveTab("services")}
          >
            <span>{t("Connected services")}</span>
          </button>
          <button
            ref={tempTabRef}
            id="conn-tab-temp-channels"
            type="button"
            role="tab"
            aria-selected={activeTab === "temp-channels"}
            aria-controls="conn-panel-temp-channels"
            className="conn-tab"
            onClick={() => setActiveTab("temp-channels")}
          >
            <span>{t("Temp channels")}</span>
            {tempCounts !== null && <span className="conn-tabn">{tempCounts.all}</span>}
            {tempCounts !== null && tempCounts.needs_human > 0 && (
              <span className="conn-tabn conn-tabn-warn">
                {t("{n} needs human").replace("{n}", String(tempCounts.needs_human))}
              </span>
            )}
          </button>
        </nav>
      )}

      {viewer.operator === null ? (
        <PageState title={viewer.access === "unavailable" ? t("Access could not be confirmed") : t("Checking access…")}>
          {viewer.access === "unavailable" ? (
            <>
              {t("Connections are available to the operator; the board's access check did not answer, so nothing is shown.")}{" "}
              {viewer.onRetryAccess && (
                <Button size="sm" onClick={viewer.onRetryAccess}>{t("Retry access check")}</Button>
              )}
            </>
          ) : (
            t("Connections are available to the operator; the board is still proving this session.")
          )}
        </PageState>
      ) : hostedBoard && activeTab === "temp-channels" ? (
        <div id="conn-panel-temp-channels" role="tabpanel" aria-labelledby="conn-tab-temp-channels">
          <TempChannelsTab
            canWrite={!viewer.readOnly}
            initialOpenId={initialTempChannelId}
            onCountsChange={setTempCounts}
          />
        </div>
      ) : !viewer.operator ? (
        <div
          id={hostedBoard ? "conn-panel-services" : undefined}
          role={hostedBoard ? "tabpanel" : undefined}
          aria-labelledby={hostedBoard ? "conn-tab-services" : undefined}
          className="space-y-4 min-w-0"
        >
          {canUseHostedPersonalConnections ? (
            <>
              <p className="text-label text-ink-400 break-words">
                {t("Workspace-wide integrations are managed by the owner. Your personal Custom MCP servers appear below.")}
              </p>
              <CalendarSetup {...calendarProps} />
              {mcpRows.length > 0 ? (
                <CustomMcpServerList
                  rows={mcpRows}
                  highlightId={null}
                  readOnly={false}
                  onOpen={(row) => {
                    setOpenMcpTab("tools");
                    setOpenMcpId(row.id);
                  }}
                />
              ) : (
                <PageState title={t("No personal MCP servers yet")}>
                  {t("Connect a remote Streamable HTTP MCP server for your personal assistant turns.")}
                </PageState>
              )}
              {mcpConnectOpen && (
                <CustomMcpConnectDrawer
                  canShareWorkspace={false}
                  onClose={() => setMcpConnectOpen(false)}
                  onOAuthStarted={() => {}}
                  onConnected={(conn) => {
                    setMcpConnectOpen(false);
                    setMcpRows((cur) => [conn, ...cur.filter((item) => item.id !== conn.id)]);
                    setOpenMcpTab("tools");
                    setOpenMcpId(conn.id);
                    loadCustomMcp();
                  }}
                />
              )}
            </>
          ) : (
            <>
              <PageState title={t("Operator access required")}>{t("Connections are available to the operator. Use Sign in in the status bar if you have operator access.")}</PageState>
              {hostedBoard && mcpRows.length > 0 && (
                <CustomMcpServerList
                  rows={mcpRows}
                  highlightId={null}
                  readOnly
                  onOpen={(row) => {
                    setOpenMcpTab("tools");
                    setOpenMcpId(row.id);
                  }}
                />
              )}
            </>
          )}
          {hostedBoard && openMcp && (
            <CustomMcpInspectDrawer
              key={`${openMcp.id}:${openMcpTab}`}
              connection={openMcp}
              canWrite={false}
              initialTab={openMcpTab}
              onClose={() => setOpenMcpId(null)}
              onUpdated={(next) =>
                setMcpRows((cur) => cur.map((item) => (item.id === next.id ? next : item)))
              }
              onRevoked={(revokedId) => {
                setOpenMcpId(null);
                setMcpRows((cur) => cur.filter((item) => item.id !== revokedId));
              }}
            />
          )}
        </div>
      ) : (
        <div
          id={hostedBoard ? "conn-panel-services" : undefined}
          role={hostedBoard ? "tabpanel" : undefined}
          aria-labelledby={hostedBoard ? "conn-tab-services" : undefined}
        >
          {canUseHostedPersonalConnections && <CalendarSetup {...calendarProps} />}
          {mcpReturned !== null && (
            <CustomMcpReturnBanner
              returned={mcpReturned}
              connection={
                mcpReturned.connectionId
                  ? mcpRows.find((row) => row.id === mcpReturned.connectionId) ?? null
                  : null
              }
              onDismiss={() => setMcpReturned(null)}
            />
          )}
          {genericReturn !== null && (
            <HostedReturnBanner
              returned={genericReturn}
              row={newRow}
              provider={providers.find((p) => p.provider === genericReturn.toolkit) ?? null}
              onDismiss={() => setReturned(null)}
            />
          )}
          {!hostedBoard && (
            <div className="mb-3">
              <RecentCredentialRequestList />
            </div>
          )}
          {emailAvailable && <div className="space-y-1.5 min-w-0 mb-4">
            <h2 className="slabel">{t("Connectors")}</h2>
            <div className="settings-rows">
              <Link href={EMAIL_CONNECTIONS_HREF} className="settings-row">
                <span className="settings-row-text">
                  <b>{t("Email")}</b>
                  <small>{t("Sending accounts and app senders")}</small>
                </span>
              </Link>
            </div>
          </div>}
          <ResourceGate
            state={listState ?? emptyGate}
            loading="loading connections…"
            failed="could not load connections"
            onRetry={refresh}
          />
          {catalogUnavailable ? (
            <p className="text-label text-ink-500 break-words" data-state="catalogue-unavailable">
              {t("The service catalogue is not available on this board.")}
            </p>
          ) : providersRes ? (
            <ResourceGate
              state={providersState ?? emptyGate}
              loading="loading services…"
              failed="could not load the registered services"
              onRetry={refresh}
            />
          ) : null}
          {listState?.data && (
            <div className="space-y-4 min-w-0">
              {partial && (
                <p className="text-label text-fail flex flex-wrap items-center gap-2 mb-3" role="alert" data-state="connections-partial">
                  {t("Some connected accounts couldn't be loaded, so this list may be incomplete.")}
                  <Button size="sm" onClick={refresh}>{t("Retry")}</Button>
                </p>
              )}
              {visibleRows.length === 0 && mcpRows.length === 0 && partial ? null : visibleRows.length === 0 && mcpRows.length === 0 ? (
                <section className="settings-rows px-4 py-6 text-center" aria-label={t("connections")}>
                  <p className="text-secondary text-ink-300">{t("No accounts connected")}</p>
                  <p className="text-label text-ink-500 mt-1">{t("Connect an account so your apps can post or send email.")}</p>
                </section>
              ) : (
                <>
                  {visibleRows.length > 0 && (
                    <ConnectionsGroupedList
                      rows={visibleRows}
                      groups={groups}
                      highlightId={newRow?.id ?? null}
                      onOpen={(id) => setOpenId(id)}
                    />
                  )}
                  {hostedBoard && mcpRows.length > 0 && (
                    <CustomMcpServerList
                      rows={mcpRows}
                      highlightId={mcpReturned?.outcome === "connected" ? mcpReturned.connectionId : null}
                      readOnly={!canWrite}
                      onOpen={(row) => {
                        setOpenMcpTab(row.status === "auth_expired" ? "auth" : "tools");
                        setOpenMcpId(row.id);
                      }}
                    />
                  )}
                </>
              )}
            </div>
          )}
          {drawerRow && (
            // Keyed to the account: rows stay reachable by keyboard behind the drawer, and a
            // typed credential or armed Disconnect must never carry over to another account.
            <ConnectionDetailDrawer
              key={drawerRow.id}
              row={drawerRow}
              provider={providers.find((item) => item.provider === drawerRow.provider) ?? null}
              capabilities={connectionCapabilities(providers, drawerRow.provider)}
              canWrite={canWrite}
              hostedBoard={hostedBoard}
              toolsLoading={toolsLoading}
              providerMetaPending={
                providersRes !== null &&
                !providers.some((item) => item.provider === drawerRow.provider) &&
                providersState?.status !== "ok" &&
                !catalogUnavailable
              }
              onClose={() => setOpenId(null)}
              onChanged={() => {
                invalidateConnections();
                if (drawerRow.provider === "googlecalendar") calendarSetup.refresh();
              }}
              onRevoked={() => {
                setOpenId(null);
                invalidateConnections();
                if (drawerRow.provider === "googlecalendar") calendarSetup.refresh();
              }}
            />
          )}
          {hostedBoard && mcpConnectOpen && !viewer.readOnly && (
            <CustomMcpConnectDrawer
              canShareWorkspace={canWrite}
              onClose={() => setMcpConnectOpen(false)}
              onConnected={(created) => {
                setMcpConnectOpen(false);
                setMcpRows((cur) => [created, ...cur.filter((item) => item.id !== created.id)]);
                setMcpLoaded(true);
                setOpenMcpTab("tools");
                setOpenMcpId(created.id);
                refresh();
              }}
              onOAuthStarted={() => {
                loadCustomMcp();
              }}
            />
          )}
          {hostedBoard && openMcp && (
            <CustomMcpInspectDrawer
              key={`${openMcp.id}:${openMcpTab}`}
              connection={openMcp}
              canWrite={canWrite}
              initialTab={openMcpTab}
              onClose={() => {
                setOpenMcpId(null);
                setMcpFocus(null);
              }}
              onUpdated={(next) => {
                setMcpRows((cur) => cur.map((item) => (item.id === next.id ? next : item)));
                if (listRes) void listRes.invalidate();
              }}
              onRevoked={(revokedId) => {
                setOpenMcpId(null);
                setMcpRows((cur) => cur.filter((item) => item.id !== revokedId));
                refresh();
              }}
            />
          )}
        </div>
      )}
    </section>
  );
}

function CustomMcpReturnBanner({
  returned,
  connection,
  onDismiss,
}: {
  returned: CustomMcpReturn;
  connection: CustomMcpConnectionSummary | null;
  onDismiss: () => void;
}) {
  const t = useTranslate();
  const ok = returned.outcome === "connected";
  const label = connection?.name ?? t("Custom MCP server");
  const text = ok
    ? connection
      ? (connection.tools_summary.total === 1
          ? t("{label} connected · 1 pinned tool ready for review.")
          : t("{label} connected · {count} pinned tools ready for review.")
        )
          .replace("{label}", () => label)
          .replace("{count}", String(connection.tools_summary.total))
      : t("{label} sign-in finished — check your Custom MCP servers below.").replace("{label}", () => label)
    : returned.outcome === "cancelled"
      ? t("Custom MCP OAuth sign-in was cancelled. Nothing was changed.")
      : t("Couldn't complete Custom MCP OAuth sign-in. Nothing was changed.");
  return (
    <div
      className="card px-3 py-2 mb-3 flex flex-wrap items-center gap-2 min-w-0"
      role={ok ? "status" : "alert"}
      data-state={ok ? "hosted-connected" : "hosted-failed"}
    >
      <span className={`text-label break-words min-w-0 flex-1 ${ok ? "text-ok" : "text-fail"}`}>
        {text}
      </span>
      <Button size="sm" variant="ghost" onClick={onDismiss}>{t("Dismiss")}</Button>
    </div>
  );
}

function CustomMcpServerList({
  rows,
  highlightId,
  readOnly,
  onOpen,
}: {
  rows: CustomMcpConnectionSummary[];
  highlightId: string | null;
  readOnly: boolean;
  onOpen: (row: CustomMcpConnectionSummary) => void;
}) {
  const t = useTranslate();
  return (
    <div className="space-y-1.5 min-w-0" data-connections-group="custom-mcp">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="slabel">
          {readOnly ? t("Shared Custom MCP servers (read-only)") : t("Custom MCP servers")}
        </h2>
      </div>
      <ul className="settings-rows" aria-label={t("Custom MCP servers")}>
        {rows.map((row) => {
          const status = customMcpStatusView(row);
          const statusClass =
            status.tone === "ok"
              ? "custmcp-chip-ok"
              : status.tone === "warn"
                ? "custmcp-chip-warn"
                : status.tone === "fail"
                  ? "custmcp-chip-fail"
                  : "bg-ink-800 text-ink-400";
          const toolCountLabel =
            row.tools_summary.total === 1
              ? t("{n} tool").replace("{n}", "1")
              : t("{n} tools").replace("{n}", String(row.tools_summary.total));
          return (
            <li key={row.id}>
              <button
                type="button"
                className="settings-row"
                data-record-id={row.id}
                data-new={row.id === highlightId ? "true" : undefined}
                onClick={() => onOpen(row)}
              >
                <span className="settings-row-text">
                  <b>{row.name}</b>
                  <small className="num">
                    {row.endpoint_host} · {t(customMcpAuthLabel(row.auth_kind))} · {toolCountLabel}
                  </small>
                </span>
                <span className="conn-row-chips">
                  <span className="chip bg-ink-800 text-ink-300">
                    {t(visibilityBadge({ visibility: row.visibility }))}
                  </span>
                  <span className={`chip ${statusClass}`}>{t(status.label)}</span>
                </span>
              </button>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

/** CAD-2428: the return from a hosted connect — what happened, in the owner's words. */
function HostedReturnBanner({
  returned,
  row,
  provider,
  onDismiss,
}: {
  returned: HostedReturn;
  row: Connection | null;
  provider: ConnectionProvider | null;
  onDismiss: () => void;
}) {
  const t = useTranslate();
  const label =
    (row ? hostedAccount(row)?.label : null) ??
    (provider ? providerServiceLabel(provider) : serviceLabel(returned.toolkit));
  const ok = returned.outcome === "connected";
  return (
    <div
      className="card px-3 py-2 mb-3 flex flex-wrap items-center gap-2 min-w-0"
      role={ok ? "status" : "alert"}
      data-state={ok ? "hosted-connected" : "hosted-failed"}
    >
      <span className={`text-label break-words min-w-0 flex-1 ${ok ? "text-ok" : "text-fail"}`}>
        {ok
          ? connectedBannerText(label, row, t)
          : t("Couldn't connect {label}. Nothing was changed.").replace("{label}", () => label)}
      </span>
      {!ok && (
        <Link href={connectionAddProviderHref(returned.toolkit)} className="settings-quiet">
          {t("Retry")}
        </Link>
      )}
      <Button size="sm" variant="ghost" onClick={onDismiss}>{t("Dismiss")}</Button>
    </div>
  );
}

/**
 * The dedicated Add pages (CAD-1319): `/new` is the backend-driven
 * service chooser; `/new/<provider>` is that one service's pinned
 * setup. A non-operator or a read-only board gets the shared blocked
 * state and no resource requests or forms — the guards below are the
 * same as the index's.
 */
function ConnectionsAdd({
  viewer,
  canWrite,
  page,
}: {
  viewer: { operator: boolean; readOnly: boolean };
  canWrite: boolean;
  page: ConnectionPage & { kind: "add" | "addProvider" };
}) {
  const t = useTranslate();
  const protectedEntry = useProtectedEntry();
  const protectedOnly =
    protectedEntry.status === "ready" && protectedEntry.entry.configured;
  const providersRes = viewer.operator ? resources.connectionProviders : null;
  const listRes = viewer.operator ? resources.connections : null;
  const providersState = useMaybeResource(providersRes);
  const listState = useMaybeResource(listRes);
  useEffect(() => {
    if (providersRes) void providersRes.revalidate();
  }, [providersRes]);
  useEffect(() => {
    if (listRes) void listRes.revalidate();
  }, [listRes]);
  const providers = providersState?.data ?? [];
  const rows = listState?.data ?? [];
  const refresh = () => {
    if (providersRes) void providersRes.revalidate();
    // The list is re-read after an enrollment: bypass the freshness
    // window so a just-created row is not reported missing.
    if (listRes) void listRes.invalidate();
    cache.invalidate("smtp-connections");
  };
  // The chooser/setup candidates: the reviewed enrollment shapes only.
  // Provider "local" (the built-in outbox) is never offered for setup.
  const addProviders = providers.filter((p) => p.provider !== "local");
  const pinned = page.kind === "addProvider" ? page.provider : null;
  const chosen = pinned ? addProviders.find((p) => p.provider === pinned) ?? null : null;
  const catalogUnavailable = providersState?.status === "empty";
  const smtpFallback = catalogUnavailable && (page.kind === "add" || (page.kind === "addProvider" && page.provider === "smtp"));

  let title = t("Add connection");
  if (page.kind === "addProvider") title = t("Set up {label}").replace("{label}", () => serviceLabel(chosen?.provider ?? pinned ?? ""));
  if (smtpFallback && page.kind === "addProvider") title = t("Add email account");

  return (
    <section className="px-4 lg:px-8 py-5 min-w-0" aria-labelledby="connections-add-title">
      <p className="text-label mb-3">
        <Link href={connectionsIndexHref()} className="lnk">{t("← Connections")}</Link>
      </p>
      <div className="conn-add-head conn-form">
        <h1 id="connections-add-title" className="text-section font-medium text-ink-100 break-words">
          {title}
        </h1>
        {viewer.operator && canWrite && chosen !== null && (
          <p className="text-micro text-ink-500 break-words">
            <Link href={connectionAddHref()} className="lnk">{t("← Choose a different service")}</Link>
          </p>
        )}
      </div>
      <p className="text-label text-ink-400 mt-1 break-words">{t("Creating a connection grants no worker, app or run permissions.")}</p>

      {!viewer.operator ? (
        <PageState title={t("Operator access required")}>{t("Connections are available to the operator. Use Sign in in the status bar if you have operator access.")}</PageState>
      ) : (
        <div className="conn-form mt-4">
          {!canWrite ? (
            <PageState title={t("Read-only board")}>
              {t("This board is read-only — connections cannot be added or changed here.")}
              <span className="block mt-3">
                <Link href={connectionsIndexHref()} className="lnk">{t("Back to connections")}</Link>
              </span>
            </PageState>
          ) : smtpFallback ? (
            <>
              <p className="text-label text-ink-400 break-words" data-state="smtp-fallback">
                {t("The service catalogue is not available on this board. You can still manage the workspace email account here.")}
              </p>
              <ResourceGate
                state={listState ?? emptyGate}
                loading="loading connections…"
                failed="could not load connections"
                onRetry={refresh}
              />
              {listState?.data && protectedOnly ? (
                <PageState title={t("Protected entry")}>
                  {t("This protected profile collects credentials only on its separately served trusted entry page. Use `cadence connection enroll smtp` to create the request, complete it there, then return here.")}
                </PageState>
              ) : listState?.data ? (
                <SmtpAccountForm
                  rows={rows}
                  onSaved={(id) => {
                    refresh();
                    navigate(connectionDetailHref(id));
                  }}
                />
              ) : null}
            </>
          ) : (
            <>
              <StaleChip state={providersState ?? emptyGate} />
              <ResourceGate
                state={providersState ?? emptyGate}
                loading="loading services…"
                failed="could not load the registered services"
                onRetry={refresh}
              />
              {providersState?.data && page.kind === "add" ? (
                <ServiceChooser providers={addProviders} />
              ) : providersState?.data && page.kind === "addProvider" ? (
                chosen === null ? (
                  <PageState title={t("Service unavailable")}>
                    {t("That service is not available for setup — it may have been removed or its reviewed enrollment metadata could not be read.")}
                    <span className="block mt-3">
                      <Link href={connectionAddHref()} className="lnk">{t("Choose a different service")}</Link>
                    </span>
                  </PageState>
                ) : acceptsHosted(chosen) ? (
                  // CAD-1839: a hosted provider has no token/SMTP form —
                  // the deployment runs the sign-in and the board only
                  // opens the returned URL. Returning to Connections
                  // revalidates the list like any other enrollment.
                  <HostedConnect
                    key={chosen.provider}
                    provider={chosen}
                    onClose={() => navigate(connectionsIndexHref())}
                  />
                ) : (
                  <>
                    <AddConnection
                      // The draft (secret + consent) lives only in this
                      // component; keying on the provider means a route
                      // change to another service can never reuse it.
                      key={chosen.provider}
                      providers={addProviders}
                      existing={rows}
                      preset={chosen.provider}
                      hideProviderPicker
                      submitLabel={t("Save connection")}
                      onClose={() => navigate(connectionsIndexHref())}
                      onAdded={(id) => {
                        refresh();
                        navigate(connectionDetailHref(id));
                      }}
                    />
                  </>
                )
              ) : null}
            </>
          )}
        </div>
      )}
    </section>
  );
}

/** The `/new` chooser: every registered service that offers a reviewed
 *  enrollment, with truthful reasons on the ones that do not. No fake
 *  services and no invented OAuth/API capabilities. */
function ServiceChooser({ providers }: { providers: ConnectionProvider[] }) {
  const t = useTranslate();
  const enrollable = providers.filter((p) => enrollmentSupport(p).shapes.length > 0);
  const unsupported = providers.filter((p) => enrollmentSupport(p).shapes.length === 0);
  return (
    <div className="space-y-4">
      <p className="text-label text-ink-400 break-words">{t("Choose a registered service to connect. Only the enrollment methods the service's reviewed descriptor declares are offered.")}</p>
      {enrollable.length === 0 ? (
        <p className="text-label text-ink-500 break-words">{t("No registered service currently offers a reviewed enrollment.")}</p>
      ) : (
        <ul className="space-y-1.5">
          {enrollable.map((p) => (
            <li key={p.provider}>
              <Link href={connectionAddProviderHref(p.provider)} className="conn-row">
                <span className="conn-row-main">
                  <span className="text-label font-medium text-ink-100 break-words">
                    {providerServiceLabel(p)}
                  </span>
                  {(toolsSummary(hostedProvider(p)?.tools ?? [], t) ?? capabilityWords(p)) && (
                    <span className="text-micro text-ink-500 break-words">
                      {toolsSummary(hostedProvider(p)?.tools ?? [], t) ?? capabilityWords(p)}
                    </span>
                  )}
                </span>
                <span className="conn-row-sub text-micro text-ink-500 break-words">
                  {t("Connects with {shapes}").replace("{shapes}", () =>
                    enrollmentSupport(p)
                      .shapes.map((shape) => (shape === "hosted" ? t("a hosted sign-in") : shape))
                      .join(" or "),
                  )}
                </span>
              </Link>
            </li>
          ))}
        </ul>
      )}
      {unsupported.length > 0 && (
        <div>
          <h2 className="slabel mb-2">{t("Not available to connect")}</h2>
          <ul className="space-y-1.5">
            {unsupported.map((p) => (
              <li key={p.provider} className="px-3 py-2 rounded border border-ink-700 bg-ink-850">
                <span className="text-label text-ink-300 break-words">{providerServiceLabel(p)}</span>
                <span className="block text-micro text-ink-500 mt-0.5 break-words">
                  {enrollmentSupport(p).reason}
                </span>
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}

/**
 * One connection's dedicated detail page (CAD-1319). The id comes from
 * the route; only a fresh successful list answer may report it missing
 * — a loading, failed or stale read never becomes a false not-found.
 */
function ConnectionsDetail({
  viewer,
  canWrite,
  id,
  hostedBoard,
  emailAvailable,
}: {
  hostedBoard: boolean;
  emailAvailable: boolean;
  viewer: { operator: boolean; readOnly: boolean };
  canWrite: boolean;
  id: string;
}) {
  const t = useTranslate();
  const listRes = viewer.operator ? resources.connections : null;
  const providersRes = viewer.operator ? resources.connectionProviders : null;
  const listState = useMaybeResource(listRes);
  const providersState = useMaybeResource(providersRes);
  // CAD-1319 review: a row missing from a previously cached answer is
  // never a 404 — the entry forces one fetch for this mount (bypassing
  // revalidate's freshness skip) and only a completed successful answer
  // with no request in flight may call the id unknown. A failed or
  // stale fetch keeps its own state; it is never misread as missing.
  const [answered, setAnswered] = useState(false);
  useEffect(() => {
    setAnswered(false);
    if (!listRes) return;
    let live = true;
    void listRes.refresh().then(() => {
      if (live) setAnswered(true);
    });
    return () => {
      live = false;
    };
  }, [listRes, id]);
  useEffect(() => {
    if (providersRes) void providersRes.revalidate();
  }, [providersRes]);
  const rows = listState?.data ?? [];
  const providers = providersState?.data ?? [];
  const refresh = () => {
    if (listRes) void listRes.invalidate();
    cache.invalidate("smtp-connections");
    if (providersRes) void providersRes.revalidate();
  };
  const row = rows.find((r) => r.id === id) ?? null;
  const emailSender = emailAvailable && row !== null && isSmtpSender(row);
  const backHref = emailSender ? EMAIL_CONNECTIONS_HREF : connectionsIndexHref();
  const provider = row ? providers.find((p) => p.provider === row.provider) ?? null : null;
  // The provider's descriptor is unknown while its resource is still
  // loading or failed — distinct from a loaded answer that genuinely
  // does not contain the provider. Metadata unknown is never shown as
  // "unsupported verification": verification reads unsupported only on
  // a loaded answer.
  const providersPending = providersState === null || providersState.status === "loading";
  const providersFailed = providersState?.status === "failed";
  const providerUnknown = row !== null && provider === null && (providersPending || providersFailed === true);
  // Settled-and-empty: this mount's fetch completed and the id is not
  // in the answer. An in-flight or stale/failed answer never qualifies.
  const notFound =
    row === null && answered && !listState?.inFlight &&
    (listState?.status === "ok" || listState?.status === "empty");

  return (
    <section className="px-4 lg:px-8 py-5 min-w-0" aria-labelledby="connection-detail-title">
      <div className="flex flex-wrap gap-2 items-center justify-between mb-4">
        <Link href={backHref} className="lnk text-label">
          {emailSender ? t("← Email") : t("← Connections")}
        </Link>
        {viewer.operator && (
          <div className="flex flex-wrap gap-2 items-center ms-auto">
            <StaleChip state={listState ?? emptyGate} />
            <StaleChip state={providersState ?? emptyGate} />
            <Button
              variant="ghost"
              icon={<IconRefresh />}
              loading={Boolean(listState?.inFlight || providersState?.inFlight)}
              onClick={refresh}
            >{t("Refresh")}</Button>
          </div>
        )}
      </div>

      {!viewer.operator ? (
        <PageState title={t("Operator access required")}>{t("Connections are available to the operator. Use Sign in in the status bar if you have operator access.")}</PageState>
      ) : (
        <>
          <ResourceGate
            state={listState ?? emptyGate}
            loading="loading connection…"
            failed="could not load the connection"
            onRetry={refresh}
          />
          {row !== null ? (
            <>
              {providerUnknown && (
                <p className="text-micro text-ink-500 mb-2 break-words" role="status">
                  {providersPending ? t("Loading this connection's service metadata…") : t("This connection's service metadata could not be loaded — capabilities and remote-verification status are unknown until it loads. The account below is intact.")}
                  {providersFailed === true && (
                    <>
                      {" "}
                      <button className="lnk" onClick={() => providersRes && void providersRes.revalidate()}>{t("retry")}</button>
                    </>
                  )}
                </p>
              )}
              <ConnectionDetail
                // Keyed to the exact account: a route change to another
                // id remounts the detail, so rotation/revoke drafts and
                // check/test generations can never carry across.
                key={row.id}
                row={row}
                provider={provider}
                capabilities={connectionCapabilities(providers, row.provider)}
                canWrite={canWrite}
                standalone
                providerMetaPending={providerUnknown}
                hostedBoard={hostedBoard}
                onChanged={refresh}
                onRevoked={() => {
                  refresh();
                  navigate(backHref);
                }}
              />
            </>
          ) : notFound ? (
            <PageState title={t("Connection not found")}>
              {t("This connection is not on this board — it may have been disconnected or the link is out of date.")}
              <span className="block mt-3">
                <Link href={connectionsIndexHref()} className="lnk">{t("Back to connections")}</Link>
              </span>
            </PageState>
          ) : listState?.data || listState?.status === "stale" || listState?.status === "failed" ? (
            // The list answered once but is refreshing or failed over:
            // the missing row may simply be stale — never a 404.
            <div className="card px-4 py-5 text-secondary text-ink-400" role="status">{t("Checking this connection against the latest account list…")}</div>
          ) : null}
        </>
      )}
    </section>
  );
}

/** A property permission that may be set as default. Static strings, exact match. */
const SITE_SELECTABLE: Record<string, true> = {
  siteOwner: true,
  siteFullUser: true,
  siteRestrictedUser: true,
};

function sitePermissionLabel(permission: string): string {
  if (permission === "siteOwner") return "Owner";
  if (permission === "siteFullUser") return "Full access";
  if (permission === "siteRestrictedUser") return "Restricted (read-only)";
  if (permission === "siteUnverifiedUser") return "Unverified";
  return "Unknown";
}

function siteKind(siteUrl: string): string {
  return siteUrl.startsWith("sc-domain:") ? "Domain property" : "URL-prefix property";
}

/**
 * The Search Console default property. A hosted Search Console account can
 * expose several exact properties; one can be set as the default when reports
 * omit `site_url`, while other accessible properties remain queryable by name.
 */
function SearchConsoleProperty({
  row,
  canWrite,
  onChanged,
  onSelectedChange,
}: {
  row: Connection;
  canWrite: boolean;
  onChanged?: () => void;
  onSelectedChange?: (siteUrl: string | null) => void;
}) {
  const t = useTranslate();
  const headingId = useId();
  const filterId = useId();
  const [sites, setSites] = useState<ConnectionSite[] | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [draft, setDraft] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [reload, setReload] = useState(0);

  useEffect(() => {
    let alive = true;
    setLoading(true);
    setError(null);
    setActionError(null);
    setNote(null);
    setFilter("");
    setSites(null);
    setSelected(null);
    setDraft(null);
    api
      .connectionSites(row.id)
      .then((reply) => {
        if (!alive) return;
        setSites(reply.sites);
        setSelected(reply.selected);
        setDraft(reply.selected);
        onSelectedChange?.(reply.selected ?? null);
      })
      .catch((e: unknown) => {
        if (!alive) return;
        setError(e instanceof ApiError && e.message ? e.message : "The property list is unavailable.");
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [row.id, reload]);

  const selectableSites = (sites ?? []).filter(
    (site) => SITE_SELECTABLE[site.permission_level] === true,
  );
  const normalizedFilter = filter.trim().toLowerCase();
  const visibleSites = (sites ?? []).filter(
    (site) => !normalizedFilter || site.site_url.toLowerCase().includes(normalizedFilter),
  );
  const restrictedOnly = sites !== null && sites.length > 0 && selectableSites.length === 0;
  const changed = draft !== null && draft !== selected;

  const save = () => {
    if (!draft || !changed || saving) return;
    setSaving(true);
    setActionError(null);
    setNote(null);
    api
      .connectionSelectSite(row.id, { site_url: draft })
      .then((reply) => {
        setSelected(reply.site.site_url);
        setDraft(reply.site.site_url);
        onSelectedChange?.(reply.site.site_url);
        setNote(
          t("Default updated. Search Console reports without site_url now use {siteUrl}.").replace(
            "{siteUrl}",
            () => reply.site.site_url,
          ),
        );
        onChanged?.();
      })
      .catch((e: unknown) => {
        setActionError(
          e instanceof ApiError && e.message ? e.message : "The default property could not be updated.",
        );
      })
      .finally(() => setSaving(false));
  };

  const clearDefault = () => {
    if (selected === null || saving) return;
    setSaving(true);
    setActionError(null);
    setNote(null);
    api
      .connectionClearSite(row.id)
      .then(() => {
        setSelected(null);
        setDraft(null);
        onSelectedChange?.(null);
        setNote(t("Default cleared. Search Console reports now require site_url until a default is set."));
        onChanged?.();
      })
      .catch((e: unknown) => {
        setActionError(
          e instanceof ApiError && e.message ? e.message : "The default property could not be cleared.",
        );
      })
      .finally(() => setSaving(false));
  };

  return (
    <section className="conn-section" aria-labelledby={headingId}>
      <div className="slabel">{t("Default property")}</div>
      <div className="conn-group">
        <div className="conn-target-head">
          <div className="min-w-0 flex-1">
            <h3 id={headingId} className="text-cardtitle font-medium text-ink-100">
              {t("Search Console property")}
            </h3>
            <p className="text-label text-ink-400 mt-0.5 max-w-[36rem] break-words">
              {t(
                "Used automatically when a report omits site_url. Other accessible properties on this account can still be queried by name.",
              )}
            </p>
          </div>
          <div className="conn-target-actions">
            {!loading && !error && canWrite && selected !== null && (
              <Button variant="ghost" size="sm" onClick={clearDefault} disabled={saving}>
                {t("Clear default")}
              </Button>
            )}
            <Button
              variant="ghost"
              size="sm"
              onClick={() => setReload((value) => value + 1)}
              loading={loading}
              disabled={saving}
              icon={<IconRefresh />}
            >
              {t("Refresh")}
            </Button>
          </div>
        </div>

        <div className="conn-inline-status">
          <span className="flex flex-wrap items-center gap-1.5 min-w-0">
            <span className={`chip ${selected ? "conn-chip-accent" : "conn-chip-muted"}`}>
              {selected ? <IconCheck size={11} /> : <IconPin size={11} />}
              {selected ? t("Default") : t("No default")}
            </span>
            {selected ? (
              <code className="num text-ink-200 break-all min-w-0">{selected}</code>
            ) : (
              <span className="text-ink-400">{t("No default property")}</span>
            )}
          </span>
          <span className="break-words">
            {selected
              ? t("Used when site_url is omitted")
              : t("Optional — reports can name any accessible property")}
          </span>
        </div>

        {loading && (
          <div className="grid gap-1.5" aria-label={t("Loading properties")} aria-busy="true">
            {[0, 1, 2].map((index) => (
              <div key={index} className="conn-skeleton animate-pulse" />
            ))}
          </div>
        )}

        {!loading && error && (
          <div className="conn-alert" role="alert">
            <p className="text-label text-ink-200 break-words">{t(error)}</p>
            <Button
              variant="secondary"
              size="sm"
              className="mt-2"
              onClick={() => setReload((value) => value + 1)}
              icon={<IconRefresh />}
            >
              {t("Try again")}
            </Button>
          </div>
        )}

        {!loading && !error && sites !== null && sites.length === 0 && (
          <div className="conn-empty-card">
            <p className="text-label text-ink-200 font-medium">{t("No properties found")}</p>
            <p className="text-label text-ink-400 mt-1 break-words">
              {t(
                "This account has no Search Console property it can read. Add the account to a property in Google Search Console, then refresh.",
              )}
            </p>
            <Button
              variant="secondary"
              size="sm"
              className="mt-2"
              onClick={() => setReload((value) => value + 1)}
              icon={<IconRefresh />}
            >
              {t("Refresh")}
            </Button>
          </div>
        )}

        {!loading && !error && sites !== null && sites.length > 4 && (
          <div className="conn-filter-row">
            <label htmlFor={filterId} className="sr-only">
              {t("Filter properties")}
            </label>
            <input
              id={filterId}
              type="search"
              value={filter}
              onChange={(event) => setFilter(event.target.value)}
              placeholder={t("Filter properties…")}
              className="conn-filter-input"
            />
            {normalizedFilter && (
              <span className="text-micro text-ink-500 shrink-0">
                {t("Showing {shown} of {total}")
                  .replace("{shown}", String(visibleSites.length))
                  .replace("{total}", String(sites.length))}
              </span>
            )}
          </div>
        )}

        {!loading && !error && sites !== null && sites.length > 0 && visibleSites.length === 0 && (
          <p className="text-label text-ink-400">{t("No matching properties.")}</p>
        )}

        {!loading && !error && sites !== null && visibleSites.length > 0 && (
          <div
            className="conn-asset-list"
            role="radiogroup"
            aria-labelledby={headingId}
            aria-label={t("Search Console properties")}
          >
            {visibleSites.map((site, index) => {
              const usable = SITE_SELECTABLE[site.permission_level] === true;
              const checked = draft === site.site_url;
              const isDefault = selected === site.site_url;
              const isRestricted = site.permission_level === "siteRestrictedUser";
              const inputId = `${headingId}-site-${index}`;
              return (
                <label
                  key={site.site_url}
                  htmlFor={inputId}
                  className="conn-asset-row"
                  data-selected={checked ? "true" : "false"}
                  data-disabled={!usable || !canWrite || saving ? "true" : "false"}
                >
                  <input
                    id={inputId}
                    type="radio"
                    name={`${headingId}-property`}
                    value={site.site_url}
                    checked={checked}
                    disabled={!usable || !canWrite || saving}
                    onChange={() => {
                      setDraft(site.site_url);
                      setActionError(null);
                      setNote(null);
                    }}
                  />
                  <span className="conn-asset-main">
                    <span className="conn-asset-name" title={site.site_url}>
                      {site.site_url}
                    </span>
                    <span className="conn-asset-meta">
                      {t(siteKind(site.site_url))}
                      {!usable ? ` · ${t("Verified access required")}` : ""}
                    </span>
                  </span>
                  {isDefault && (
                    <span className="chip conn-chip-accent shrink-0">{t("Default")}</span>
                  )}
                  {isRestricted && (
                    <span className="chip conn-chip-muted shrink-0">
                      {t(sitePermissionLabel(site.permission_level))}
                    </span>
                  )}
                  {!usable && (
                    <span className="chip conn-chip-warn shrink-0" title={t("Verified access required")}>
                      <IconLock size={11} />
                      {t(sitePermissionLabel(site.permission_level))}
                    </span>
                  )}
                </label>
              );
            })}
          </div>
        )}

        {!loading && !error && restrictedOnly && (
          <p className="flex items-start gap-1.5 text-label text-warn break-words" role="status">
            <IconLock className="mt-0.5 shrink-0" />
            <span>
              {t(
                "No property can be set as default. Every property on this account is unverified; verify ownership or access in Google Search Console, then refresh.",
              )}
            </span>
          </p>
        )}

        {!loading && !error && canWrite && changed && (
          <div className="conn-save-bar">
            <span className="conn-save-copy">
              <strong>{t("Unsaved default")}:</strong>{" "}
              <code className="num">{draft}</code>
            </span>
            <div className="conn-save-btns">
              <Button
                variant="ghost"
                size="sm"
                onClick={() => {
                  setDraft(selected);
                  setActionError(null);
                  setNote(null);
                }}
                disabled={saving}
              >
                {t("Cancel")}
              </Button>
              <Button variant="primary" size="sm" onClick={save} loading={saving}>
                {t("Set default")}
              </Button>
            </div>
          </div>
        )}

        {!loading && !error && canWrite && !changed && selectableSites.length > 0 && selected === null && (
          <p className="text-micro text-ink-500 break-words">
            {t("Select a property above to set a default.")}
          </p>
        )}

        {!loading && !error && !canWrite && selectableSites.length > 0 && (
          <p className="text-micro text-ink-500">
            {t("Only the workspace owner can change the default property.")}
          </p>
        )}

        {actionError && (
          <p className="conn-alert text-label text-ink-200 break-words" role="alert">
            {t(actionError)}
          </p>
        )}

        {note && (
          <p className="flex items-start gap-1.5 text-label text-accent break-words" role="status">
            <IconCheck className="mt-0.5 shrink-0" />
            <span>{note}</span>
          </p>
        )}

        <p className="flex items-start gap-1.5 text-micro text-ink-500 break-words">
          <IconLock className="mt-0.5 shrink-0" />
          <span>
            {t(
              "Verified properties (Owner, Full access, Restricted) can be set as default. Refreshing reads the provider; it sends no report and makes no change.",
            )}
          </span>
        </p>
      </div>
    </section>
  );
}

function connectionDisconnectHint(provider: string): string {
  if (provider === "google_search_console") return "Removes grants and default property.";
  if (isAssetPinningProvider(provider)) return "Removes grants and pinned account.";
  return "Removes workspace grants.";
}

function useConnectionDetailActions({
  row,
  provider,
  capabilities,
  canWrite,
  providerMetaPending,
  onChanged,
}: {
  row: Connection;
  provider?: ConnectionProvider | null;
  capabilities: string | null;
  canWrite: boolean;
  providerMetaPending: boolean;
  onChanged: () => void;
}) {
  // CAD-1085: a protected profile collects secrets only on the pinned
  // trusted origin. The legacy direct-input controls are absent there.
  const protectedEntry = useProtectedEntry();
  const entryRequired =
    protectedEntry.status === "ready" && protectedEntry.entry.configured;
  const [rotating, setRotating] = useState(false);
  const [revoking, setRevoking] = useState(false);
  const [checking, setChecking] = useState(false);
  const [testing, setTesting] = useState(false);
  const [note, setNote] = useState<{ ok: boolean; warn?: boolean; text: string; suffix?: string } | null>(null);
  const [verifyNote, setVerifyNote] = useState<VerificationOutcome | null>(null);
  const managed = canManage(row);
  const hosted = hostedAccount(row);
  const shownCapabilities =
    capabilities ?? (row.read?.qualified === true ? row.read.slug : null);
  const verify = providerMetaPending
    ? { supported: false, reason: "" }
    : verificationSupport(provider ?? null);
  // The broker's test is admissible only for a writable operator on an
  // enrolled SMTP sender whose provider advertises the reviewed
  // smtp-login-no-send-v1 operation and whose live row is available — a
  // built-in, a read-only viewer, an unadvertised provider or a
  // manifest-mismatched/unreadable sender never sees an enabled Test.
  const testable =
    canWrite &&
    managed &&
    isSmtpSender(row) &&
    verify.supported &&
    isAvailable(row) &&
    row.status.manifest_status === "matched";
  // Each check/test is bound to a monotonically increasing generation and
  // the exact live context it was issued against — the connection's id,
  // credential revision and registration digest, plus the caller's
  // authority and the provider's advertised support. A rotation,
  // provider re-registration, a registry/support change, a sign-out or a
  // disconnect/selection change produces a new context: it bumps the
  // generation and clears the note so a late response can never
  // overwrite newer state, and a response that does not match the live
  // context is treated as stale, not as evidence about the current
  // account.
  const checkGen = useRef(0);
  const latestCtx = useRef("");
  const context = `${row.id}:${row.revision ?? "x"}:${row.registration_digest ?? "x"}:${provider?.registration_digest ?? "x"}:${canWrite}:${verify.supported}:${isAvailable(row)}:${row.status.manifest_status}`;
  useEffect(() => {
    latestCtx.current = context;
  }, [context]);
  useEffect(() => {
    checkGen.current += 1;
    latestCtx.current = context;
    setNote(null);
    setVerifyNote(null);
    setChecking(false);
    setTesting(false);
  }, [context]);
  useEffect(() => {
    return () => {
      checkGen.current += 1; // unmount invalidates any in-flight check
    };
  }, []);

  const check = () => {
    if (checking) return;
    const gen = ++checkGen.current;
    const want = { id: row.id, revision: row.revision ?? null, registration_digest: row.registration_digest ?? null };
    setChecking(true);
    setNote(null);
    api
      .connectionCheck(row.id)
      .then((out) => {
        if (gen !== checkGen.current) return; // a newer context superseded this
        // No fallback to the request's row: an absent or malformed
        // connection, or one whose identity/revision/registration no
        // longer matches what was checked, is a fixed secret-safe
        // configuration error — never the old row re-shown as healthy.
        const c = out && typeof out === "object" ? out.connection : null;
        const identityMatches =
          c !== null &&
          c.id === want.id &&
          (c.revision ?? null) === want.revision &&
          (c.registration_digest ?? null) === want.registration_digest;
        if (c == null || typeof c !== "object" || !identityMatches) {
          setNote({
            ok: false,
            text: "The check did not return this connection's current state — treat this as a configuration problem, not a connection that works.",
          });
          return;
        }
        const smtpErr = smtpErrorMessage(c);
        if (!isAvailable(c) || smtpErr !== null) {
          setNote({
            ok: false,
            text: readinessText(c) + (smtpErr ? " " + smtpErr : ""),
            suffix: "Fix the configuration, then check again.",
          });
        } else if (c.status.manifest_status !== "matched") {
          setNote({
            ok: false,
            warn: true,
            text: pinWord(c.status),
            suffix: "— the local configuration is present but its deployment does not match the reviewed contract, so this is not a verified connection.",
          });
        } else {
          setNote({
            ok: true,
            text: "Configuration available — local inspection only. No provider effect was sent and this proves no upstream connectivity.",
          });
        }
        onChanged();
      })
      .catch(() => {
        if (gen !== checkGen.current) return;
        setNote({
          ok: false,
          text: "The local configuration could not be read — treat this as a configuration problem, not a connection that works.",
        });
      })
      .finally(() => {
        if (gen === checkGen.current) setChecking(false);
      });
  };

  // CAD-1085 r3: verification is the human's explicit act on the trusted
  // entry page, bound to a stable request ID and a one-use nonce. This
  // button only creates that metadata request; the page performs exactly
  // one AUTH and never sends mail.
  const verifyViaEntry = () => {
    if (testing) return;
    setTesting(true);
    setVerifyNote(null);
    api
      .credentialRequestCreate({
        provider: row.provider,
        verb: "verify",
        connection_id: row.id,
        ...(row.revision !== null ? { expected_credential_revision: row.revision } : {}),
      })
      .then(({ request }) => {
        if (!openTrustedEntry(request)) {
          setVerifyNote({
            ok: false,
            stale: false,
            checkedAt: null,
            text: errorCopy("unsupported_deployment"),
          });
        }
      })
      .catch((error: unknown) => {
        const code = error instanceof ApiError ? error.code : null;
        setVerifyNote({
          ok: false,
          stale: false,
          checkedAt: null,
          text: errorCopy(code),
        });
      })
      .finally(() => setTesting(false));
  };

  // Rotation's secret also belongs on the trusted page, never in this form.
  const rotateViaEntry = () => {
    if (testing) return;
    setTesting(true);
    setVerifyNote(null);
    api
      .credentialRequestCreate({
        provider: row.provider,
        verb: "rotate",
        connection_id: row.id,
        ...(row.revision !== null ? { expected_credential_revision: row.revision } : {}),
      })
      .then(({ request }) => {
        if (!openTrustedEntry(request)) {
          setVerifyNote({
            ok: false,
            stale: false,
            checkedAt: null,
            text: errorCopy("unsupported_deployment"),
          });
        }
      })
      .catch((error: unknown) => {
        const code = error instanceof ApiError ? error.code : null;
        setVerifyNote({
          ok: false,
          stale: false,
          checkedAt: null,
          text: errorCopy(code),
        });
      })
      .finally(() => setTesting(false));
  };

  return {
    rotating,
    setRotating,
    revoking,
    setRevoking,
    checking,
    testing,
    note,
    verifyNote,
    managed,
    hosted,
    shownCapabilities,
    verify,
    testable,
    entryRequired,
    check,
    verifyViaEntry,
    rotateViaEntry,
  };
}

function ConnectionDetailBody({
  row,
  canWrite,
  hostedBoard,
  providerMetaPending,
  toolsLoading = false,
  inDrawer,
  actions,
  onChanged,
  onVisibilityChange,
  onTargetChange,
}: {
  row: Connection;
  canWrite: boolean;
  hostedBoard: boolean;
  providerMetaPending: boolean;
  toolsLoading?: boolean;
  inDrawer: boolean;
  actions: ReturnType<typeof useConnectionDetailActions>;
  onChanged: () => void;
  onVisibilityChange?: (vis: "personal" | "shared") => void;
  onTargetChange?: (val: string | null) => void;
}) {
  const t = useTranslate();
  const {
    rotating,
    setRotating,
    note,
    verifyNote,
    managed,
    hosted,
    shownCapabilities,
    verify,
    entryRequired,
  } = actions;
  const smtpLine = smtpSummary(row);
  const smtpErr = smtpErrorMessage(row);

  return (
    <div className="conn-detail-stack">
      {!inDrawer && (
        <dl className="conn-tech-dl conn-tech-dl-inline">
          <dt>{t("Account")}</dt>
          <dd>{hosted ? hostedAccountLine(row, hosted) : `${row.provider} · ${row.account}`}</dd>
          {hosted && (
            <>
              <dt>{t("Access")}</dt>
              <dd>
                <span className="chip conn-chip-muted" data-hosted-visibility={hosted.visibility}>
                  {t(visibilityBadge(hosted))}
                </span>
                {hosted.connectedByYou && <> {t("Connected by you")}</>}
              </dd>
              {hosted.connectedAt !== null && (
                <>
                  <dt>{t("Connected")}</dt>
                  <dd>{hostedTime(hosted.connectedAt)}</dd>
                </>
              )}
              <dt>{t("Last used")}</dt>
              <dd>{hosted.lastUsedAt !== null ? hostedTime(hosted.lastUsedAt) : t("not used yet")}</dd>
            </>
          )}
          <dt>{t("Readiness")}</dt>
          <dd>{readinessText(row)}</dd>
          {shownCapabilities && (
            <>
              <dt>{t("Capabilities")}</dt>
              <dd>{shownCapabilities}</dd>
            </>
          )}
        </dl>
      )}

      {(smtpLine || smtpErr) && (
        <section className="conn-section">
          <span className="slabel">{t("Sender")}</span>
          <div className={smtpErr ? "conn-alert" : "conn-group"}>
            {smtpLine && <p className="text-label text-ink-200 break-words m-0">{smtpLine}</p>}
            {smtpErr && (
              <p className="text-label text-fail break-words m-0" role="alert" data-smtp-error={row.smtp_error ?? "unavailable"}>
                {smtpErr}
              </p>
            )}
          </div>
        </section>
      )}

      {hosted && (
        <HostedAccountPanel
          row={row}
          hosted={hosted}
          canWrite={canWrite}
          toolsLoading={toolsLoading}
          onChanged={onChanged}
          onVisibilityChange={onVisibilityChange}
        />
      )}

      {hostedBoard && row.provider === "google_search_console" && (
        <SearchConsoleProperty
          row={row}
          canWrite={canWrite}
          onChanged={onChanged}
          onSelectedChange={onTargetChange}
        />
      )}

      {hostedBoard && isAssetPinningProvider(row.provider) && (
        <ConnectionAssetPicker
          row={row}
          provider={row.provider}
          canWrite={canWrite}
          onSelectedChange={onTargetChange}
        />
      )}

      {note && (
        <p className={`text-label break-words ${note.ok ? "text-ink-300" : note.warn ? "text-warn" : "text-fail"}`} role={note.ok ? "status" : "alert"}>
          {t(note.text)}{note.suffix ? " " + t(note.suffix) : ""}
        </p>
      )}
      {verifyNote && (
        <p
          className={`text-label break-words ${verifyNote.ok ? "text-ink-300" : "text-fail"}`}
          role={verifyNote.ok ? "status" : "alert"}
          data-verify-status={verifyNote.ok ? "success" : verifyNote.stale ? "stale" : "failed"}
        >
          {t(verifyNote.text)}
        </p>
      )}

      {canWrite && managed && rotating && (hostedBoard || !entryRequired) && (
        <div className="conn-group">
          <RotateForm row={row} hostedBoard={hostedBoard} onDone={onChanged} onClose={() => setRotating(false)} />
        </div>
      )}

      {showsPolicyPanel(row, hostedBoard) && (
        <ConnectionPolicyPanel row={row} canWrite={canWrite} onChanged={onChanged} />
      )}

      <section className="conn-section">
        <details className="conn-tech-details">
          <summary>{t("Technical details")}</summary>
          <dl className="conn-tech-dl">
            <dt>{t("Provider")}</dt>
            <dd className="num">{row.provider}</dd>
            <dt>{t("Connection ID")}</dt>
            <dd className="num break-all">{row.id}</dd>
            <dt>{t("Readiness")}</dt>
            <dd>{readinessText(row)}</dd>
            {shownCapabilities && (
              <>
                <dt>{t("Capabilities")}</dt>
                <dd className="num">{shownCapabilities}</dd>
              </>
            )}
            <dt>{t("Credential")}</dt>
            <dd>{row.kind === "builtin" ? t("none — built-in") : `revision ${row.revision ?? "?"}`}</dd>
            {row.scopes.length > 0 && (
              <>
                <dt>{t("Scopes")}</dt>
                <dd className="num">{row.scopes.join(", ")}</dd>
              </>
            )}
            {row.registration_digest && (
              <>
                <dt>{t("Registration")}</dt>
                <dd className="num break-all">{row.registration_digest}</dd>
              </>
            )}
            {!hosted && row.status.reviewed_pin && (
              <>
                <dt>{t("Reviewed pin")}</dt>
                <dd className="num break-all">{row.status.reviewed_pin}</dd>
              </>
            )}
            {!hosted && row.status.reported_pin && (
              <>
                <dt>{t("Reported pin")}</dt>
                <dd className="num break-all">{row.status.reported_pin}</dd>
              </>
            )}
            {!hosted && (
              <>
                <dt>{t("Deployment")}</dt>
                <dd>{pinWord(row.status)}</dd>
                <dt>{t("Remote verification")}</dt>
                <dd>
                  {providerMetaPending
                    ? t("unknown — the service's metadata is still loading")
                    : verify.supported
                      ? t("available")
                      : `unsupported — ${verify.reason}`}
                </dd>
              </>
            )}
          </dl>
          {!hosted && (
            <p className="text-micro text-ink-500 mt-2 px-1 break-words">
              {t("Listing and local configuration reads never contact this account's network. Verification, when offered, is a separate explicit human action on the trusted entry page with a one-use nonce; its result is evidence only — it grants no execution permission and proves no message delivery or sender entitlement.")}
            </p>
          )}
        </details>
      </section>
    </div>
  );
}

function ConnectionDetailActions({
  row,
  canWrite,
  hostedBoard,
  inDrawer,
  actions,
  onRevoked,
}: {
  row: Connection;
  canWrite: boolean;
  hostedBoard: boolean;
  inDrawer: boolean;
  actions: ReturnType<typeof useConnectionDetailActions>;
  onRevoked: () => void;
}) {
  const t = useTranslate();
  const {
    setRotating,
    revoking,
    setRevoking,
    checking,
    testing,
    managed,
    testable,
    entryRequired,
    check,
    verifyViaEntry,
    rotateViaEntry,
  } = actions;

  if (canWrite && managed && revoking) {
    return (
      <RevokeConfirm
        row={row}
        onDone={onRevoked}
        onClose={() => setRevoking(false)}
        hostedPlatform={hostedBoard && !isSmtpSender(row)}
        inDrawer={inDrawer}
      />
    );
  }

  return (
    <div className="conn-foot-row">
      {canWrite && hostedBoard && !isSmtpSender(row) && (
        <>
          <Button
            variant="ghost"
            size="sm"
            className="conn-foot-danger"
            onClick={() => {
              setRotating(false);
              setRevoking(true);
            }}
          >
            {t("Disconnect…")}
          </Button>
          <span className="text-micro text-ink-500 break-words">
            {t(connectionDisconnectHint(row.provider))}
          </span>
        </>
      )}
      {canWrite && hostedBoard && isSmtpSender(row) && (
        <div className="flex flex-wrap items-center gap-2">
          <Button
            variant="secondary"
            size="sm"
            onClick={() => {
              setRevoking(false);
              setRotating((v) => !v);
            }}
          >
            {t("Update credentials…")}
          </Button>
          <Button
            variant="ghost"
            size="sm"
            className="conn-foot-danger"
            onClick={() => {
              setRotating(false);
              setRevoking(true);
            }}
          >
            {t("Disconnect…")}
          </Button>
        </div>
      )}
      {canWrite && !hostedBoard && (
        <div className="flex flex-wrap items-center gap-2">
          <Button variant="secondary" size="sm" onClick={check} loading={checking}>
            {checking ? t("Checking…") : t("Check configuration")}
          </Button>
          {testable && (
            <Button
              variant="secondary"
              size="sm"
              onClick={verifyViaEntry}
              loading={testing}
              disabled={testing || checking}
              title={t("Opens the trusted entry page; one explicit sign-in check, no email")}
            >
              {testing ? t("Opening…") : t("Verify sign-in…")}
            </Button>
          )}
          {managed && (
            <>
              <Button
                variant="primary"
                size="sm"
                onClick={rotateViaEntry}
                loading={testing}
                disabled={testing || checking}
              >
                {t("Replace via secure entry…")}
              </Button>
              {!entryRequired && (
                <Button
                  variant="secondary"
                  size="sm"
                  title={t("Legacy direct-input path — explicitly unprotected same-account transport")}
                  onClick={() => {
                    setRevoking(false);
                    setRotating((v) => !v);
                  }}
                >
                  {t("Update credentials…")}
                </Button>
              )}
              <Button
                variant="ghost"
                size="sm"
                className="conn-foot-danger"
                onClick={() => {
                  setRotating(false);
                  setRevoking(true);
                }}
              >
                {t("Disconnect…")}
              </Button>
            </>
          )}
        </div>
      )}
      {!canWrite && managed && (
        <p className="text-micro text-ink-500 m-0">
          {t("Updating credentials and disconnecting are the operator's on an editable board.")}
        </p>
      )}
      {!managed && (
        <p className="text-micro text-ink-500 m-0 break-words">
          {t("Built-in connections are always present — they carry no credential and cannot be edited or disconnected through credential management.")}
        </p>
      )}
    </div>
  );
}

function ConnectionDetailDrawer({
  row,
  provider,
  capabilities,
  canWrite,
  providerMetaPending = false,
  hostedBoard = false,
  toolsLoading = false,
  onClose,
  onChanged,
  onRevoked,
}: {
  row: Connection;
  provider?: ConnectionProvider | null;
  capabilities: string | null;
  canWrite: boolean;
  providerMetaPending?: boolean;
  hostedBoard?: boolean;
  toolsLoading?: boolean;
  onClose: () => void;
  onChanged: () => void;
  onRevoked: () => void;
}) {
  const t = useTranslate();
  const actions = useConnectionDetailActions({
    row,
    provider,
    capabilities,
    canWrite,
    providerMetaPending,
    onChanged,
  });
  const { hosted, managed } = actions;
  const [liveVisibility, setLiveVisibility] = useState<"personal" | "shared" | null>(null);
  const [liveTarget, setLiveTarget] = useState<string | null | undefined>(undefined);

  useEffect(() => {
    setLiveVisibility(null);
  }, [row.id, hosted?.visibility]);

  useEffect(() => {
    setLiveTarget(undefined);
  }, [row.id, hosted?.defaultTarget]);

  const title =
    isSmtpSender(row) && row.smtp?.sender
      ? row.smtp.sender
      : (hosted?.label ?? connectionLabel(row));
  const kicker = isSmtpSender(row)
    ? t("Sending account")
    : !managed
      ? t("Built-in connection")
      : t("Connected service");
  const monogram = (title.trim().charAt(0) || row.provider.charAt(0) || "?").toUpperCase();

  const subtitle = hosted
    ? [
        hosted.connectedAt !== null ? t("Connected {date}").replace("{date}", hostedTime(hosted.connectedAt)) : null,
        hosted.connectedByYou ? t("Connected by you") : null,
        hosted.lastUsedAt !== null ? t("Last used {time}").replace("{time}", hostedTime(hosted.lastUsedAt)) : t("not used yet"),
        row.account.trim() !== "" && row.account !== hosted.label ? row.account : null,
      ]
        .filter(Boolean)
        .join(" · ")
    : `${row.provider} · ${row.account}`;

  const needsAttention = connectionNeedsAttention(row);
  const effectiveVisibility = liveVisibility ?? hosted?.visibility ?? null;
  const activeTarget = liveTarget !== undefined ? liveTarget : (hosted?.defaultTarget ?? null);
  const targetPrefix =
    row.provider === "google_search_console"
      ? t("Default")
      : isAssetPinningProvider(row.provider)
        ? t("Pinned")
        : null;

  return (
    <DrawerShell
      kind="connection-detail"
      scrim="board"
      modal
      trapFocus
      size="md"
      className="conn-drawer"
      label={title}
      kicker={kicker}
      avatar={monogram}
      title={title}
      subtitle={subtitle}
      pills={
        <>
          <span className={`chip ${needsAttention ? "conn-chip-warn" : "conn-chip-ok"}`}>
            <span className="conn-chip-dot" aria-hidden="true" />
            {needsAttention ? t("Needs attention") : t("Connected")}
          </span>
          {effectiveVisibility && (
            <span className="chip conn-chip-muted" data-hosted-visibility={effectiveVisibility}>
              {t(effectiveVisibility === "shared" ? "Shared" : "Personal")}
            </span>
          )}
          {activeTarget && targetPrefix && (
            <span
              className="chip conn-chip-accent num truncate max-w-[16rem]"
              title={`${targetPrefix}: ${activeTarget}`}
            >
              {targetPrefix}: {activeTarget}
            </span>
          )}
        </>
      }
      foot={
        <ConnectionDetailActions
          row={row}
          canWrite={canWrite}
          hostedBoard={hostedBoard}
          inDrawer
          actions={actions}
          onRevoked={onRevoked}
        />
      }
      onClose={onClose}
    >
      <ConnectionDetailBody
        row={row}
        canWrite={canWrite}
        hostedBoard={hostedBoard}
        providerMetaPending={providerMetaPending}
        toolsLoading={toolsLoading}
        inDrawer
        actions={actions}
        onChanged={onChanged}
        onVisibilityChange={setLiveVisibility}
        onTargetChange={setLiveTarget}
      />
    </DrawerShell>
  );
}

/** One connection's detail: metadata, local check, rotate and revoke. */
export function ConnectionDetail({
  row,
  provider,
  capabilities,
  canWrite,
  standalone = false,
  providerMetaPending = false,
  hostedBoard = false,
  onChanged,
  onRevoked,
}: {
  row: Connection;
  provider?: ConnectionProvider | null;
  capabilities: string | null;
  canWrite: boolean;
  /** Only what this board serves: its own email accounts can be updated or removed. */
  hostedBoard?: boolean;
  /** Standalone page: the card owns the heading; skip the inner title. */
  standalone?: boolean;
  /** Provider metadata is still loading or failed — its absence is not
   *  evidence the provider is gone, so verification/support copy reads
   *  unknown rather than unsupported. */
  providerMetaPending?: boolean;
  onChanged: () => void;
  onRevoked: () => void;
}) {
  const t = useTranslate();
  const actions = useConnectionDetailActions({
    row,
    provider,
    capabilities,
    canWrite,
    providerMetaPending,
    onChanged,
  });

  return (
    <section
      className="card conn-detail-surface px-4 py-3.5 min-w-0"
      aria-label={t("{connectionLabel} detail").replace("{connectionLabel}", () => String(connectionLabel(row) ?? ""))}
    >
      {standalone ? (
        <h1 id="connection-detail-title" className="text-section font-medium text-ink-100 break-words mb-3">
          {connectionLabel(row)}
        </h1>
      ) : (
        <h2 className="text-cardtitle font-medium text-ink-100 break-words mb-3">
          {connectionLabel(row)}
        </h2>
      )}
      <ConnectionDetailBody
        row={row}
        canWrite={canWrite}
        hostedBoard={hostedBoard}
        providerMetaPending={providerMetaPending}
        inDrawer={false}
        actions={actions}
        onChanged={onChanged}
      />
      <div className="mt-4">
        <ConnectionDetailActions
          row={row}
          canWrite={canWrite}
          hostedBoard={hostedBoard}
          inDrawer={false}
          actions={actions}
          onRevoked={onRevoked}
        />
      </div>
    </section>
  );
}

export function ConnectionsGroupedList({
  rows,
  groups,
  highlightId = null,
  onOpen,
}: {
  rows: Connection[];
  groups: { provider: string; label: string }[];
  /** The account a hosted connect just returned with. */
  highlightId?: string | null;
  onOpen: (id: string) => void;
}) {
  const t = useTranslate();
  const personal = rows.filter((r) => rowVisibility(r) === "personal");
  const shared = rows.filter((r) => rowVisibility(r) !== "personal");

  const renderItem = (row: Connection) => {
    const flagged = connectionNeedsAttention(row);
    const hosted = hostedAccount(row);
    const service = hosted?.label ?? groups.find((group) => group.provider === row.provider)?.label ?? row.provider;
    return (
      <li key={row.id}>
        <button
          type="button"
          className="settings-row"
          data-record-id={row.id}
          data-new={row.id === highlightId ? "true" : undefined}
          onClick={() => onOpen(row.id)}
        >
          <span className="settings-row-text">
            <b>{service.charAt(0).toUpperCase() + service.slice(1)}</b>
            <small>{isSmtpSender(row) && row.smtp?.sender ? row.smtp.sender : row.account}</small>
          </span>
          <span className="conn-row-chips">
            {hosted?.defaultTarget && (
              <span
                className="chip bg-ink-800 text-ink-300 font-mono truncate max-w-[14rem]"
                data-default-target={hosted.defaultTarget}
                title={hosted.defaultTarget}
              >
                {hosted.defaultTarget}
              </span>
            )}
            {hosted && (
              <span className="chip bg-ink-800 text-ink-300" data-hosted-visibility={hosted.visibility}>
                {t(visibilityBadge(hosted))}
              </span>
            )}
            {row.policy?.visibility === "personal" && row.policy?.is_default && (
              <span className="chip bg-ink-800 text-ink-300">{t("Default")}</span>
            )}
            {row.policy?.write_mode === "read_only" && (
              <span className="chip bg-ink-800 text-ink-300">{t("Read only")}</span>
            )}
            {flagged && <span className="chip bg-warn/10 text-warn">{t("Needs attention")}</span>}
          </span>
        </button>
      </li>
    );
  };

  return (
    <div className="space-y-4 min-w-0">
      {personal.length > 0 && (
        <div className="space-y-1.5 min-w-0" data-connections-group="personal">
          <h2 className="slabel">{t("Your accounts")}</h2>
          <ul className="settings-rows" aria-label={t("Your accounts")}>
            {personal.map(renderItem)}
          </ul>
        </div>
      )}
      {shared.length > 0 && (
        <div className="space-y-1.5 min-w-0" data-connections-group="shared">
          <h2 className="slabel">{t("Shared workspace accounts")}</h2>
          <ul className="settings-rows" aria-label={t("connections")}>
            {shared.map(renderItem)}
          </ul>
        </div>
      )}
    </div>
  );
}

/**
 * CAD-2428: what a hosted platform account lets the assistant do, and who in the company
 * can use it. The visibility switch only widens or narrows who may use the account — it
 * never revokes or clears the credential, unlike the board-local Personal switch.
 */
function HostedAccountPanel({
  row,
  hosted,
  canWrite,
  toolsLoading = false,
  onChanged,
  onVisibilityChange,
}: {
  row: Connection;
  hosted: HostedAccount;
  canWrite: boolean;
  toolsLoading?: boolean;
  onChanged: () => void;
  onVisibilityChange?: (vis: "personal" | "shared") => void;
}) {
  const t = useTranslate();
  const switchId = useId();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The list answer is the truth; this only bridges the moment between a saved change and it.
  const [saved, setSaved] = useState<"personal" | "shared" | null>(null);
  useEffect(() => {
    setSaved(null);
    setError(null);
  }, [row.id, hosted.visibility]);
  const shared = (saved ?? hosted.visibility) === "shared";
  const toggle = () => {
    if (saving) return;
    const next = shared ? "personal" : "shared";
    setSaving(true);
    setError(null);
    api
      .connectionVisibility(row.id, { visibility: next })
      .then((reply) => {
        if (!visibilityConfirmed(reply, next)) {
          setError("Could not confirm the change. Refresh to see who can use this account.");
          return;
        }
        setSaved(next);
        onVisibilityChange?.(next);
        onChanged();
      })
      .catch((e: unknown) =>
        setError(
          e instanceof ApiError && e.status === 403
            ? "Only the workspace owner can change who uses this account."
            : e instanceof ApiError && e.status === 404
              ? "This account was not found. Refresh and try again."
              : "Could not change who can use this account. Nothing was changed.",
        ),
      )
      .finally(() => setSaving(false));
  };
  return (
    <>
      <section className="conn-section" data-hosted-account>
        <span className="slabel">{t("What Nova can do")}</span>
        {toolsLoading ? (
          <div className="conn-group">
            <p className="text-micro text-ink-500 break-words m-0" role="status">{t("Loading tools…")}</p>
          </div>
        ) : hosted.tools.length === 0 ? (
          <div className="conn-group">
            <p className="text-micro text-ink-500 break-words m-0">{t("No tools are available for this account right now.")}</p>
          </div>
        ) : (
          <div className="conn-group conn-group-list">
            <ul className="conn-cap-list" aria-label={t("What Nova can do")}>
              {hosted.tools.map((tool) => (
                <li key={tool.slug} className="conn-cap-row" data-tool-effect={tool.effect}>
                  <span className="conn-cap-name">{tool.label}</span>
                  <span className={`chip shrink-0 ${toolAsksFirst(tool) ? "conn-chip-warn" : "conn-chip-muted"}`}>
                    {toolAsksFirst(tool) ? t("asks you first") : t("Read")}
                  </span>
                </li>
              ))}
            </ul>
          </div>
        )}
      </section>
      {hosted.canChangeVisibility && canWrite && (
        <section className="conn-section">
          <span className="slabel">{t("Who can use this account")}</span>
          <div className="conn-group conn-group-row">
            <label htmlFor={switchId} className="conn-share-row">
              <span className="conn-share-copy">
                <strong>{t("Shared with company")}</strong>
                <small>
                  {t("Everyone in the company can use this account. Turning it off keeps the account connected, for you only.")}
                </small>
              </span>
              <Switch
                id={switchId}
                checked={shared}
                pending={saving}
                label={t("Shared with company")}
                onToggle={toggle}
              />
            </label>
            {error && (
              <p className="text-label text-fail break-words m-0" role="alert">{t(error)}</p>
            )}
          </div>
        </section>
      )}
    </>
  );
}

function ConnectionPolicyPanel({
  row,
  canWrite,
  onChanged,
}: {
  row: Connection;
  canWrite: boolean;
  onChanged: () => void;
}) {
  const t = useTranslate();
  const baseVis = row.policy?.visibility ?? "shared";
  const baseMode = row.policy?.write_mode ?? "ask_approval";
  const baseExt = row.policy?.allow_external_triggers ?? false;
  const baseDef = row.policy?.is_default ?? false;
  const baseAgents = row.policy?.allowed_agents ?? [];

  const [visibility, setVisibility] = useState<"shared" | "personal">(baseVis);
  const [writeMode, setWriteMode] = useState<"ask_approval" | "read_only">(baseMode);
  const [allowExternal, setAllowExternal] = useState(baseExt);
  const [isDefault, setIsDefault] = useState(baseDef);
  const [allowedAgents, setAllowedAgents] = useState<string[]>(baseAgents);
  const [saving, setSaving] = useState(false);
  const [statusMsg, setStatusMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const agentsState = useMaybeResource(resources.agents);

  useEffect(() => {
    setVisibility(row.policy?.visibility ?? "shared");
    setWriteMode(row.policy?.write_mode ?? "ask_approval");
    setAllowExternal(row.policy?.allow_external_triggers ?? false);
    setIsDefault(row.policy?.is_default ?? false);
    setAllowedAgents(row.policy?.allowed_agents ?? []);
    setStatusMsg(null);
  }, [
    row.id,
    row.policy?.visibility,
    row.policy?.write_mode,
    row.policy?.allow_external_triggers,
    row.policy?.is_default,
    row.policy?.policy_revision,
  ]);

  useEffect(() => {
    if (visibility === "personal") {
      void resources.agents.revalidate();
    }
  }, [visibility]);

  const effectiveExt = visibility === "shared" ? allowExternal : false;
  const effectiveDef = visibility === "personal" ? isDefault : false;
  const effectiveAgents = visibility === "personal" ? allowedAgents : [];
  const baseAgentsKey = [...baseAgents].sort().join(",");
  const currAgentsKey = [...effectiveAgents].sort().join(",");
  const dirty =
    visibility !== baseVis ||
    writeMode !== baseMode ||
    effectiveExt !== baseExt ||
    effectiveDef !== baseDef ||
    currAgentsKey !== baseAgentsKey;
  const clearsShared = baseVis === "shared" && visibility === "personal";
  const rosterAgents = agentsState?.data?.agents ?? [];

  const toggleAllowedAgent = (alias: string) => {
    setAllowedAgents((prev) =>
      prev.includes(alias) ? prev.filter((item) => item !== alias) : [...prev, alias],
    );
  };

  const savePolicy = async () => {
    if (saving || !canWrite) return;
    setSaving(true);
    setStatusMsg(null);
    try {
      const res = await routinesApi.connectionPolicySet(row.id, {
        visibility,
        write_mode: writeMode,
        allow_external_triggers: effectiveExt,
        is_default: effectiveDef,
        allowed_agents: effectiveAgents,
      });
      setStatusMsg({
        ok: true,
        text: res.shared_credential_cleared
          ? "Shared credential cleared and account switched to Personal."
          : "Access settings saved.",
      });
      onChanged();
    } catch {
      setStatusMsg({
        ok: false,
        text: "Could not save access settings.",
      });
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="conn-policy" data-connection-policy>
      <div className="conn-policy-group">
        <span className="slabel">{t("Who can use this account")}</span>
        <div className="conn-policy-grid" role="radiogroup" aria-label={t("Who can use this account")}>
          <button
            type="button"
            role="radio"
            aria-checked={visibility === "shared"}
            disabled={!canWrite || saving}
            className="conn-policy-opt"
            onClick={() => setVisibility("shared")}
          >
            <b>{t("Shared with workspace")}</b>
            <small>{t("Team members and assigned routines can use this connection.")}</small>
          </button>
          <button
            type="button"
            role="radio"
            aria-checked={visibility === "personal"}
            disabled={!canWrite || saving}
            className="conn-policy-opt"
            onClick={() => setVisibility("personal")}
          >
            <b>{t("Just me (Personal)")}</b>
            <small>{t("Only your turns and routines pinned to this account can use it.")}</small>
          </button>
        </div>
        {clearsShared && (
          <p className="text-micro text-warn mt-1 break-words" role="status">
            {t(
              "Switching a shared workspace account to Personal clears the stored shared credential first so you can connect your own account.",
            )}
          </p>
        )}
        {visibility === "personal" && (
          <>
            <button
              type="button"
              role="checkbox"
              aria-checked={isDefault}
              disabled={!canWrite || saving}
              className="conn-policy-toggle mt-1"
              onClick={() => setIsDefault((v) => !v)}
            >
              <span className="conn-policy-box" aria-hidden>
                {isDefault ? "✓" : ""}
              </span>
              <span className="min-w-0 break-words">
                {t("Default personal account for this service")}
              </span>
            </button>
            {rosterAgents.length > 0 && (
              <div className="mt-2 space-y-1.5 min-w-0">
                <span className="slabel">{t("Agent access")}</span>
                <p className="text-micro text-ink-400 break-words">
                  {allowedAgents.length === 0
                    ? t("All workspace agents can use this personal account on your turns. Select specific agents to restrict access.")
                    : t("Only checked agents may call this personal account.")}
                </p>
                <div className="space-y-1">
                  {rosterAgents.map((agentRow) => {
                    const checked = allowedAgents.includes(agentRow.alias);
                    return (
                      <button
                        key={agentRow.alias}
                        type="button"
                        role="checkbox"
                        aria-checked={checked}
                        disabled={!canWrite || saving}
                        className="conn-policy-toggle"
                        onClick={() => toggleAllowedAgent(agentRow.alias)}
                      >
                        <span className="conn-policy-box" aria-hidden>
                          {checked ? "✓" : ""}
                        </span>
                        <span className="min-w-0 break-words num">{agentRow.alias}</span>
                      </button>
                    );
                  })}
                </div>
              </div>
            )}
          </>
        )}
      </div>

      <div className="conn-policy-group">
        <span className="slabel">{t("Action safety")}</span>
        <div className="conn-policy-grid" role="radiogroup" aria-label={t("Action safety")}>
          <button
            type="button"
            role="radio"
            aria-checked={writeMode === "ask_approval"}
            disabled={!canWrite || saving}
            className="conn-policy-opt"
            onClick={() => setWriteMode("ask_approval")}
          >
            <b>{t("Ask for approval first")}</b>
            <small>{t("Drafts and external writes wait for approval.")}</small>
          </button>
          <button
            type="button"
            role="radio"
            aria-checked={writeMode === "read_only"}
            disabled={!canWrite || saving}
            className="conn-policy-opt"
            onClick={() => setWriteMode("read_only")}
          >
            <b>{t("Read only")}</b>
            <small>{t("Agents can read data; external writes are blocked.")}</small>
          </button>
        </div>
      </div>

      {visibility === "shared" && (
        <div className="conn-policy-group">
          <span className="slabel">{t("Incoming triggers")}</span>
          <button
            type="button"
            role="checkbox"
            aria-checked={allowExternal}
            disabled={!canWrite || saving}
            className="conn-policy-toggle"
            onClick={() => setAllowExternal((v) => !v)}
          >
            <span className="conn-policy-box" aria-hidden>
              {allowExternal ? "✓" : ""}
            </span>
            <span className="min-w-0 break-words">
              {t("Allow incoming emails or webhooks to trigger actions")}
            </span>
          </button>
        </div>
      )}

      {statusMsg && (
        <p
          className={`text-label break-words ${statusMsg.ok ? "text-ink-300" : "text-fail"}`}
          role={statusMsg.ok ? "status" : "alert"}
        >
          {t(statusMsg.text)}
        </p>
      )}

      {canWrite && dirty && (
        <div>
          <Button size="sm" variant="primary" onClick={() => void savePolicy()} loading={saving}>
            {t("Save access settings")}
          </Button>
        </div>
      )}
    </div>
  );
}

/** Replace an enrolled credential. The token clears the moment the request settles. */
export function RotateForm({
  row,
  onDone,
  onClose,
  hostedBoard = false,
}: {
  /** A hosted board replaces the settings whole, so a blank field must send the live value. */
  hostedBoard?: boolean;
  row: Connection;
  onDone: () => void;
  onClose: () => void;
}) {
  const t = useTranslate();
  const tokenId = useId();
  const scopesId = useId();
  const [token, setToken] = useState("");
  const [scopes, setScopes] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // SMTP senders rotate the password under the same identity; the
  // password is primary and the optional server details sit collapsed
  // behind human labels. Blank fields inherit the live custody values;
  // the port/security selector is a PAIRED transport choice — "keep
  // current", or the valid (465 implicit) / (587 STARTTLS) pair — never
  // a raw, independently-editable tls_mode field. SMTP keeps its live
  // scopes (the rotation never narrows or widens them); token providers
  // still expose their own scopes box.
  const isSmtp = isSmtpSender(row);
  // CAD-1064: when the live settings can't be read there is nothing to
  // inherit — the operator re-enters every transport field.
  const unreadable = smtpUnreadable(row);
  // transport: "" = keep the live host/port/tls pairing; otherwise the
  // operator picks a paired submission transport.
  const [smtpTransport, setSmtpTransport] = useState("");
  const [smtp, setSmtp] = useState({ host: "", username: "", sender: "", sender_name: "" });

  const submit = () => {
    if (busy) return;
    const wanted = scopes.split(/[\s,]+/).map((s) => s.trim()).filter(Boolean);
    // SMTP never touches scopes — omitting them preserves the live grant.
    // Token providers only carry a scopes override when one was typed.
    const base = !isSmtp && wanted.length > 0 ? { scopes: wanted } : {};
    // Resolve the effective host/port/tls: a chosen transport pair, else
    // the live custody values, else any typed host.
    const liveHost = row.smtp?.host ?? "";
    const livePort = row.smtp?.port ?? 0;
    const liveTls = row.smtp?.tls_mode ?? "";
    const effHost = smtp.host.trim() !== "" ? smtp.host.trim() : liveHost;
    const effPort = smtpTransport === "" ? livePort : smtpTransport === "implicit" ? 465 : 587;
    const effTls = smtpTransport === "" ? liveTls : smtpTransport;
    const hostChanged = smtp.host.trim() !== "";
    const transportChanged = smtpTransport !== "";
    if (unreadable) {
      const missing =
        smtp.host.trim() === "" ? "server host"
        : smtpTransport === "" ? "port & security"
        : smtp.username.trim() === "" ? "username"
        : smtp.sender.trim() === "" ? "sender address"
        : null;
      if (missing) { setError(`Enter the ${missing} — the saved settings can't be read, so none are kept.`); return; }
    }
    if (isSmtp && (hostChanged || transportChanged)) {
      // Validate the EFFECTIVE inherited host/port/TLS before the request
      // — a changed piece must still form a valid (465 implicit) /
      // (587 starttls) submission against the live or new host.
      const bad = smtpPortTlsError(effHost, String(effPort), effTls);
      if (bad) { setError(bad); return; }
    }
    const senderName = smtp.sender_name.trim() || row.smtp?.sender_name?.trim() || "";
    const body = isSmtp && hostedBoard
      ? {
          secret: token.trim(),
          host: effHost,
          port: effPort,
          tls_mode: effTls,
          username: smtp.username.trim() || (row.smtp?.username ?? ""),
          sender: smtp.sender.trim() || (row.smtp?.sender ?? ""),
          ...(senderName ? { sender_name: senderName } : {}),
        }
      : isSmtp
      ? {
          ...base,
          secret: token.trim(),
          ...(smtp.host.trim() ? { host: smtp.host.trim() } : {}),
          ...(transportChanged ? { port: effPort, tls_mode: effTls } : {}),
          ...(smtp.username.trim() ? { username: smtp.username.trim() } : {}),
          ...(smtp.sender.trim() ? { sender: smtp.sender.trim() } : {}),
          ...(smtp.sender_name.trim() ? { sender_name: smtp.sender_name.trim() } : {}),
        }
      : { ...base, token: token.trim() };
    if (!isSmtp && token.trim() === "") return;
    if (isSmtp && token.trim() === "") {
      setError("Enter the fresh SMTP password — rotation always replaces it.");
      return;
    }
    setBusy(true);
    setError(null);
    api
      .connectionRotate(row.id, body)
      .then(() => {
        onDone();
        onClose();
      })
      // CAD-1013: rotate also carries the fresh SMTP password — same
      // typed-code safe reason, never the raw downstream message.
      .catch((e: ApiError) => setError(hostedBoard ? connectErrorText(e) : enrollErrorMessage(e)))
      .finally(() => {
        // The credential crossed this one request into daemon custody.
        // It must not survive in the form, whatever the outcome.
        setToken("");
        setBusy(false);
      });
  };

  return (
    <form noValidate
      className="mt-3 space-y-2 border-t border-ink-700 pt-3"
      aria-label={t("rotate {connectionLabel}").replace("{connectionLabel}", () => String(connectionLabel(row) ?? ""))}
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
    >
      <p className="text-label text-ink-300 break-words">
        {t("Replace the credential. The connection keeps its identity and moves to a new revision; re-enrolling the same account later creates a new connection instead.")}
        {isSmtp && (
          <> {t("Rotating an SMTP sender invalidates its installation bindings until the operator rebinds them.")}</>
        )}
      </p>
      <div>
        <label htmlFor={tokenId} className="text-label font-medium text-ink-200">
          {isSmtp ? t("New SMTP password") : t("New token")}
        </label>
        <input
          id={tokenId}
          type="password"
          autoComplete="off"
          spellCheck={false}
          value={token}
          onChange={(e) => setToken(e.target.value)}
          className="field w-full mt-1"
          disabled={busy}
        />
      </div>
      {unreadable && smtpErrorMessage(row) && (
        <p className="text-label text-fail break-words" role="alert">{smtpErrorMessage(row)}</p>
      )}
      {isSmtp && (
        <details className="space-y-2" open={unreadable}>
          <summary className="text-label font-medium text-ink-300 cursor-pointer select-none">
            {t("Server & sender details")}{" "}
            <span className="text-ink-500 font-normal">
              {unreadable ? t("(required — enter every field)") : t("(optional — blank keeps the current values)")}
            </span>
          </summary>
          <fieldset className="space-y-2 mt-2">
            <legend className="sr-only">{t("SMTP server and sender")}</legend>
            <p className="text-micro text-ink-500 break-words">
              {unreadable ? t("Nothing is kept from the unreadable settings. Enter the server, port, username and sender address; the sender name is optional.") : t("Leave everything blank to keep the live server and sender. Only fill a field you intend to change.")}
            </p>
            <div>
              <label htmlFor={`${scopesId}-host`} className="text-label text-ink-300">{t("Server host")}</label>
              <input
                id={`${scopesId}-host`}
                type="text"
                autoComplete="off"
                spellCheck={false}
                value={smtp.host}
                onChange={(e) => setSmtp((cur) => ({ ...cur, host: e.target.value }))}
                placeholder={row.smtp?.host ?? ""}
                className="field w-full mt-1"
                disabled={busy}
              />
            </div>
            <div>
              <label htmlFor={`${scopesId}-transport`} className="text-label text-ink-300">{t("Port & security")}</label>
              <select
                id={`${scopesId}-transport`}
                value={smtpTransport}
                onChange={(e) => setSmtpTransport(e.target.value)}
                className="field w-full mt-1"
                disabled={busy}
              >
                {row.smtp ? (
                  <option value="">{t("Keep current — {port} ({mode})").replace("{port}", String(row.smtp.port ?? "")).replace("{mode}", () => row.smtp!.tls_mode === "implicit" ? t("implicit TLS") : t("STARTTLS"))}</option>
                ) : (
                  <option value="">{t("Choose…")}</option>
                )}
                <option value="implicit">{t("465 — implicit TLS")}</option>
                <option value="starttls">{t("587 — STARTTLS")}</option>
              </select>
            </div>
            <div>
              <label htmlFor={`${scopesId}-username`} className="text-label text-ink-300">{t("Username")}</label>
              <input
                id={`${scopesId}-username`}
                type="text"
                autoComplete="off"
                spellCheck={false}
                value={smtp.username}
                onChange={(e) => setSmtp((cur) => ({ ...cur, username: e.target.value }))}
                placeholder={row.smtp?.username ?? ""}
                className="field w-full mt-1"
                disabled={busy}
              />
            </div>
            <div>
              <label htmlFor={`${scopesId}-sender`} className="text-label text-ink-300">{t("Sender address (verified)")}</label>
              <input
                id={`${scopesId}-sender`}
                type="text"
                autoComplete="off"
                spellCheck={false}
                value={smtp.sender}
                onChange={(e) => setSmtp((cur) => ({ ...cur, sender: e.target.value }))}
                placeholder={row.smtp?.sender ?? ""}
                className="field w-full mt-1"
                disabled={busy}
              />
            </div>
            <div>
              <label htmlFor={`${scopesId}-sender_name`} className="text-label text-ink-300">{t("Sender name")}</label>
              <input
                id={`${scopesId}-sender_name`}
                type="text"
                autoComplete="off"
                spellCheck={false}
                value={smtp.sender_name}
                onChange={(e) => setSmtp((cur) => ({ ...cur, sender_name: e.target.value }))}
                placeholder={row.smtp?.sender_name ?? ""}
                className="field w-full mt-1"
                disabled={busy}
              />
            </div>
          </fieldset>
        </details>
      )}
      {/* Scopes only exist for token providers — SMTP rotation preserves
         the live scopes and never exposes a raw scopes box. */}
      {!isSmtp && (
        <div>
          <label htmlFor={scopesId} className="text-label font-medium text-ink-200">
            {t("Scopes")} <span className="text-ink-500 font-normal">{t("(optional — blank keeps the current scopes)")}</span>
          </label>
          <input
            id={scopesId}
            type="text"
            autoComplete="off"
            spellCheck={false}
            value={scopes}
            onChange={(e) => setScopes(e.target.value)}
            placeholder={row.scopes.join(", ")}
            className="field w-full mt-1"
            disabled={busy}
          />
        </div>
      )}
      {error && (
        <p className="text-label text-fail break-words" role="alert">
          {t(error)}
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        <Button variant="primary" size="sm" type="submit" loading={busy} disabled={token.trim() === ""}>
          {busy ? t("Replacing…") : t("Replace credential")}
        </Button>
        <Button variant="ghost" size="sm" onClick={onClose} disabled={busy}>{t("Cancel")}</Button>
      </div>
    </form>
  );
}

/** Revoke with an explicit confirmation — nothing happens on the first click. */
export function RevokeConfirm({
  row,
  onDone,
  onClose,
  hostedPlatform = false,
  hostedSmtp = false,
  inDrawer = false,
}: {
  row: Connection;
  onDone: () => void;
  onClose: () => void;
  /** A hosted platform account: revoke disables the provider account and
   *  removes its selected property, not a local SMTP binding. */
  hostedPlatform?: boolean;
  /** The hosted SMTP store refuses disconnect while there is a live app binding. */
  hostedSmtp?: boolean;
  inDrawer?: boolean;
}) {
  const t = useTranslate();
  const [armed, setArmed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // CAD-1319 review: a revoke is bound to the exact mounted row context —
  // id + credential revision + registration digest. A row swap (route or
  // refresh), a close, a rotation or an unmount invalidates the request,
  // so a late success can never navigate away from a newer view and a
  // late failure never reports on a different account.
  const revokeGen = useRef(0);
  const ctx = `${row.id}:${row.revision ?? "x"}:${row.registration_digest ?? "x"}`;
  const ctxRef = useRef(ctx);
  ctxRef.current = ctx;
  // Commit-phase cleanup (see AddConnection): an unmount driven by a
  // synchronous store change invalidates the in-flight revoke before the
  // next view commits, so a late success never navigates away.
  useLayoutEffect(() => {
    return () => {
      revokeGen.current += 1; // unmount/close invalidates any in-flight revoke
    };
  }, []);

  const submit = () => {
    if (busy || !armed) return;
    setBusy(true);
    setError(null);
    const gen = ++revokeGen.current;
    const want = ctxRef.current;
    api
      .connectionRevoke(row.id)
      .then(() => {
        if (gen !== revokeGen.current || ctxRef.current !== want) return;
        onDone();
      })
      .catch((e: ApiError) => {
        if (gen !== revokeGen.current || ctxRef.current !== want) return;
        setError(e.message ?? String(e));
      })
      .finally(() => {
        if (gen === revokeGen.current) setBusy(false);
      });
  };

  return (
    <div
      className={inDrawer ? "conn-revoke-panel" : "mt-3 space-y-2 border-t border-ink-700 pt-3"}
      aria-label={t("disconnect {connectionLabel}").replace("{connectionLabel}", () => String(connectionLabel(row) ?? ""))}
    >
      <p className="text-label text-ink-200 break-words">
        {hostedPlatform
          ? row.provider === "google_search_console"
            ? t("Disconnecting disables this provider account and revokes its connection grants. The default Search Console property is removed. This cannot be undone — connecting the account again creates a new connection.")
            : isAssetPinningProvider(row.provider)
              ? t("Disconnecting disables this provider account and revokes its connection grants. Any pinned ad account is removed. This cannot be undone — connecting the account again creates a new connection.")
              : t("Disconnecting disables this provider account and revokes its connection grants. This cannot be undone — connecting the account again creates a new connection.")
          : hostedSmtp
            ? t("Disconnecting removes this sending account. This cannot be undone.")
            : t("Disconnecting removes this connection's grants and its bindings and defaults, and closes its pending effects. This cannot be undone — re-enrolling the same account creates a new connection.")}
      </p>
      <label className="flex items-start gap-2 text-label text-ink-300">
        <input
          type="checkbox"
          checked={armed}
          onChange={(e) => setArmed(e.target.checked)}
          disabled={busy}
          className="mt-0.5"
        />
        <span>
          {hostedPlatform
            ? row.provider === "google_search_console"
              ? t("I understand disconnecting {connectionLabel} disables the provider account and removes its default property.").replace("{connectionLabel}", () => connectionLabel(row))
              : isAssetPinningProvider(row.provider)
                ? t("I understand disconnecting {connectionLabel} disables the provider account and removes its pinned account.").replace("{connectionLabel}", () => connectionLabel(row))
                : t("I understand disconnecting {connectionLabel} disables the provider account and revokes its connection grants.").replace("{connectionLabel}", () => connectionLabel(row))
            : hostedSmtp
              ? t("I understand this sending account will be removed.")
              : t("I understand disconnecting {connectionLabel} removes its grants and bindings and closes pending effects.").replace("{connectionLabel}", () => connectionLabel(row))}
        </span>
      </label>
      {error && (
        <p className="text-label text-fail break-words" role="alert">
          {t(error)}
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        <Button variant="danger" size="sm" onClick={submit} loading={busy} disabled={!armed}>
          {busy
            ? t("Disconnecting…")
            : hostedPlatform
              ? t("Disconnect account")
              : t("Disconnect")}
        </Button>
        <Button variant="ghost" size="sm" onClick={onClose} disabled={busy}>{t("Cancel")}</Button>
      </div>
    </div>
  );
}

/**
 * CAD-1839: connect a provider whose reviewed descriptor declares the
 * `hosted` enrollment shape. The tenant deployment's worker starts the
 * provider sign-in and returns an https URL; this board only opens it in
 * a new tab and never sees the credential or the OAuth state. Host mode
 * declares no hosted providers, so this page exists only on a tenant
 * deployment.
 */
function HostedConnect({
  provider,
  onClose,
}: {
  provider: ConnectionProvider;
  onClose: () => void;
}) {
  const t = useTranslate();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const connect = () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    api
      .connectionProviderConnect(provider.provider)
      .then((reply) => {
        const url = hostedConnectUrl(reply);
        if (url === null) {
          setError(UI_HOSTED_REFUSED);
          return;
        }
        // `noopener,noreferrer` keeps the sign-in tab from reaching back
        // into the board; the board keeps its own operator session.
        window.open(url, "_blank", "noopener,noreferrer");
      })
      .catch((e: unknown) => setError(hostedConnectError(e)))
      .finally(() => setBusy(false));
  };
  return (
    <section className="min-w-0" aria-label={t("hosted connection")}>
      <p className="text-label text-ink-400 break-words">
        {t("This service connects through a secure sign-in on your deployment — no credential is entered on this board.")}
      </p>
      {capabilityWords(provider) && (
        <p className="text-micro text-ink-500 mt-1 break-words">
          {t("Permissions")}: {capabilityWords(provider)}
        </p>
      )}
      {error && (
        <p className="text-label text-fail break-words mt-3" role="alert">
          {t(error)}
        </p>
      )}
      <div className="flex flex-wrap gap-2 mt-4">
        <Button variant="primary" loading={busy} onClick={connect}>
          {busy
            ? t("Opening sign-in…")
            : t("Connect {label}").replace("{label}", () => providerServiceLabel(provider))}
        </Button>
        <Button variant="ghost" onClick={onClose} disabled={busy}>{t("Cancel")}</Button>
      </div>
      <p className="text-micro text-ink-500 mt-3 break-words">
        {t("Finish the sign-in in the new tab, then return here — connections refresh when you come back.")}
      </p>
    </section>
  );
}

/** Enroll a scoped token or SMTP sender for a supported provider. The
 *  credential clears the moment the request settles. When `preset`
 *  pins the provider (the dedicated `/new/<provider>` page) the
 *  redundant Service dropdown is omitted (`hideProviderPicker`) and the
 *  heading comes from the page, not this card. */
export function AddConnection({
  providers,
  existing,
  preset,
  hideProviderPicker = false,
  submitLabel,
  onClose,
  onAdded,
}: {
  providers: ConnectionProvider[];
  existing: Connection[];
  preset?: string | null;
  /** Pinned presentation: omit the Service dropdown — the page names the service. */
  hideProviderPicker?: boolean;
  /** Primary action label — "Add connection" on the generic card. */
  submitLabel?: string;
  onClose: () => void;
  onAdded: (id: string) => void;
}) {
  const t = useTranslate();
  // CAD-1085: on a protected profile the trusted entry page is the only
  // credential collector; the legacy typed token/SMTP form is withheld.
  const protectedEntry = useProtectedEntry();
  const protectedOnly =
    protectedEntry.status === "ready" && protectedEntry.entry.configured;
  const providerId = useId();
  const accountId = useId();
  const tokenId = useId();
  const candidates = providers.filter(
    (p) => p.descriptor_available && (acceptsToken(p) || acceptsSmtp(p)),
  );
  // The providers load behind the resource: the canonical selection is
  // captured ONCE at mount — the preset, else the first candidate, else
  // "" (choose-service). It never re-reads a later candidate as a
  // fallback, so a refresh that removes the default can never silently
  // retarget a typed credential at a different provider.
  const [explicit, setExplicit] = useState<string>(preset ?? candidates[0]?.provider ?? "");
  const provider = explicit;
  const [account, setAccount] = useState("");
  const [token, setToken] = useState("");
  const [acceptRisk, setAcceptRisk] = useState(false);
  const [riskNeeded, setRiskNeeded] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const chosen = providers.find((p) => p.provider === provider) ?? null;
  const hint = chosen ? scopeHint(chosen) : [];
  // Token setup is an explicit per-scope choice, never the union.
  const [scopePicks, setScopePicks] = useState<Set<string>>(new Set());
  // When a provider offers both shapes the method is an explicit choice;
  // there is no automatic combination.
  const bothShapes = chosen !== null && acceptsToken(chosen) && acceptsSmtp(chosen);
  const [method, setMethod] = useState<"token" | "smtp" | null>(null);
  const smtpShape =
    chosen !== null &&
    acceptsSmtp(chosen) &&
    (!acceptsToken(chosen) || (bothShapes && method === "smtp"));
  const methodPending = bothShapes && method === null;
  // SMTP senders enroll typed transport material instead of an
  // opaque token; the shape follows the chosen provider.
  const [smtpPreset, setSmtpPreset] = useState<Preset>(PRESETS[0]);
  const [smtp, setSmtp] = useState({
    host: PRESETS[0].host,
    port: "465",
    tls_mode: "implicit" as TlsMode,
    username: "",
    sender: "",
    sender_name: "",
  });
  const customSmtp = smtpShape && smtpPreset.id === "other";

  // CAD-1319 review: every in-flight enroll request is bound to a draft
  // generation. Any draft-context change — reset, provider, method,
  // preset, descriptor fingerprint or unmount — bumps it, so a late
  // completion can never navigate, set an error/risk state on a newer
  // draft, clear a newer secret or release a newer request's `busy`.
  // An invalidated success is still a real enrollment on the daemon —
  // the response is dropped silently here, never claimed "not stored".
  const requestGen = useRef(0);
  const live = (gen: number) => gen === requestGen.current;
  // Commit-phase cleanup: an unmount driven by a synchronous store
  // change (or an operator-loss meta swap) invalidates in-flight enroll
  // before the blocked view commits — a passive cleanup would leave a
  // window where the old completion still reads as live.
  useLayoutEffect(() => {
    return () => {
      requestGen.current += 1; // unmount invalidates any in-flight enroll
    };
  }, []);

  const resetDraft = () => {
    requestGen.current += 1; // an in-flight request's settle can no longer act
    setToken("");
    setScopePicks(new Set());
    setAccount("");
    setAcceptRisk(false);
    setRiskNeeded(false);
    setError(null);
    setBusy(false); // release the superseded request's busy — it stays ignored
    setMethod(null);
    setSmtpPreset(PRESETS[0]);
    setSmtp({
      host: PRESETS[0].host,
      port: "465",
      tls_mode: "implicit",
      username: "",
      sender: "",
      sender_name: "",
    });
  };

  // The selection's semantic fingerprint: provider + registration digest
  // + descriptor revision + enrollment shapes. A refresh that changes any
  // of them (registration rolled, descriptor re-reviewed, shapes gained
  // or lost) invalidates the in-flight draft — secret, method, account
  // and consent reset — while the canonical provider stays selected.
  const fingerprint = chosen
    ? `${chosen.provider}:${chosen.registration_digest ?? "x"}:${chosen.descriptor?.revision ?? "x"}:${(chosen.descriptor?.enrollment_shapes ?? []).join(",")}`
    : provider === "" ? "none" : `gone:${provider}`;
  const prevFingerprint = useRef<string | null>(null);
  useEffect(() => {
    if (prevFingerprint.current !== null && prevFingerprint.current !== fingerprint) {
      resetDraft();
    }
    prevFingerprint.current = fingerprint;
  }, [fingerprint]);

  const chooseProvider = (next: string) => {
    setExplicit(next);
    resetDraft();
  };

  const chooseMethod = (next: "token" | "smtp") => {
    // A method change discards the whole prior draft — the SMTP
    // transport/login/sender, the token, the account hint and the
    // consent never carry across.
    resetDraft();
    setMethod(next);
  };

  const choosePreset = (next: Preset) => {
    // A preset change retargets the SMTP service: a different mail
    // server is a different draft context — an in-flight request's
    // completion, the password and the custody consent never carry into
    // it. The non-secret account/sender fields may stay; transport
    // follows the new preset's paired host/port/TLS.
    requestGen.current += 1;
    setSmtpPreset(next);
    setToken("");
    setAcceptRisk(false);
    setRiskNeeded(false);
    setBusy(false); // release the superseded request's busy — it stays ignored
    setSmtp((cur) => ({ ...cur, host: next.host, tls_mode: next.tls, port: String(next.port) }));
    setError(null);
  };

  const toggleScope = (scope: string) => {
    setScopePicks((cur) => {
      const next = new Set(cur);
      if (next.has(scope)) next.delete(scope);
      else next.add(scope);
      return next;
    });
  };

  const submit = () => {
    if (busy || provider === "" || unavailable || methodPending) return;
    setRiskNeeded(false);
    const cleanedAccount = account.trim();
    // CAD-1013 SMTP simplification: an SMTP sender enrolls exactly the
    // send capability's reviewed scope — not operator-typed, and never
    // the union of every provider permission. Token providers take the
    // operator's explicit per-scope choice, not a typed union.
    const wanted = smtpShape
      ? smtpRequiredScopes(chosen)
      : hint.filter((s) => scopePicks.has(s));
    if (smtpShape && wanted.length === 0) {
      // No reviewed send capability on this provider — SMTP enrollment is
      // unsupported here; do not widen the grant to unrelated permissions.
      setError(
        "This provider does not offer SMTP sending — it has no reviewed send permission to enroll.",
      );
      return;
    }
    if (!provider || cleanedAccount === "" || wanted.length === 0) {
      setError(
        smtpShape
          ? "Name this email account and fill in the SMTP details below."
          : "Choose a provider, fill in the account and tick at least one permission.",
      );
      return;
    }
    if (smtpShape) {
      const port = smtp.port.trim();
      if (
        smtp.host.trim() === "" || port === "" || !/^\d+$/.test(port) ||
        smtp.username.trim() === "" || token.trim() === "" || smtp.sender.trim() === ""
      ) {
        setError("Fill in the host, port, login, password and sender address for the SMTP sender.");
        return;
      }
      const portTlsError = smtpPortTlsError(smtp.host.trim(), port, smtp.tls_mode);
      if (portTlsError) {
        setError(portTlsError);
        return;
      }
      setBusy(true);
      setError(null);
      const gen = requestGen.current;
      api
        .connectionCreate({
          provider,
          account: cleanedAccount,
          shape: "smtp",
          host: smtp.host.trim(),
          port: Number(port),
          tls_mode: smtp.tls_mode,
          username: smtp.username.trim(),
          secret: token.trim(),
          sender: smtp.sender.trim(),
          ...(smtp.sender_name.trim() ? { sender_name: smtp.sender_name.trim() } : {}),
          scopes: wanted,
          ...(acceptRisk ? { accept_same_uid_risk: true } : {}),
        })
        .then((out) => {
          // Only a completion on the exact draft context that issued the
          // request may navigate. An obsolete/unmounted draft drops the
          // result — it may still be a real enrollment; it is simply not
          // this draft's to claim.
          if (!live(gen)) return;
          onAdded(out.connection.id);
        })
        // CAD-1013: typed-code safe reason — never the raw downstream
        // message, which can echo the SMTP host/password just typed.
        // custody_unprotected surfaces the risk toggle near Save.
        .catch((e: ApiError) => {
          if (!live(gen)) return; // never clobber a newer draft's state
          setRiskNeeded(e instanceof ApiError && e.code === "custody_unprotected");
          setError(enrollErrorMessage(e));
        })
        .finally(() => {
          if (!live(gen)) return;
          // The password crossed this one request into daemon
          // custody. It must not survive in the form, whatever the
          // outcome.
          setToken("");
          setBusy(false);
        });
      return;
    }
    if (methodPending) {
      setError("Choose how to connect this service — token or SMTP.");
      return;
    }
    if (token.trim() === "") {
      setError("Fill in the account, tick at least one permission and enter the token.");
      return;
    }
    setBusy(true);
    setError(null);
    const gen = requestGen.current;
    api
      .connectionCreate({
        provider,
        account: cleanedAccount,
        shape: "token",
        token: token.trim(),
        scopes: wanted,
        ...(acceptRisk ? { accept_same_uid_risk: true } : {}),
      })
      .then((out) => {
        if (!live(gen)) return; // obsolete/unmounted draft — never navigate
        onAdded(out.connection.id);
      })
      // CAD-1013: typed-code safe reason — never raw downstream text.
      .catch((e: ApiError) => {
        if (!live(gen)) return;
        setRiskNeeded(e instanceof ApiError && e.code === "custody_unprotected");
        setError(enrollErrorMessage(e));
      })
      .finally(() => {
        if (!live(gen)) return;
        // The credential crossed this one request into daemon custody.
        // It must not survive in the form, whatever the outcome.
        setToken("");
        setBusy(false);
      });
  };

  // CAD-1085: the protected path. It creates a metadata-only request and
  // opens the trusted entry page; the operator types the credential,
  // account handle and (for SMTP) transport there, never in this form.
  const protectedEnroll = () => {
    if (busy || provider === "" || unavailable || methodPending) return;
    const wanted = smtpShape
      ? smtpRequiredScopes(chosen)
      : hint.filter((s) => scopePicks.has(s));
    if (wanted.length === 0) {
      setError(
        smtpShape
          ? "This provider does not offer SMTP sending — it has no reviewed send permission to enroll."
          : "Tick at least one reviewed permission before requesting protected enrollment.",
      );
      return;
    }
    setBusy(true);
    setError(null);
    const gen = requestGen.current;
    api
      .credentialRequestCreate({
        provider,
        verb: "enroll",
        shape: smtpShape ? "smtp" : "token",
        scopes: wanted,
      })
      .then(({ request }) => {
        if (!live(gen)) return;
        setToken("");
        if (!openTrustedEntry(request)) {
          setError(errorCopy("unsupported_deployment"));
        }
      })
      .catch((e: ApiError) => {
        if (!live(gen)) return;
        setError(errorCopy(e.code));
      })
      .finally(() => {
        if (!live(gen)) return;
        setBusy(false);
      });
  };

  // provider === "" is the choose-service placeholder; a selected
  // provider that is not currently enrollable (removed from the
  // registry, or its descriptor/shapes gone) is `unavailable`. Either
  // disables submission and never sends a draft.
  const unavailable = provider !== "" && !candidates.some((p) => p.provider === provider);
  const cannotSubmit = busy || provider === "" || unavailable || methodPending;
  const primaryLabel = submitLabel ?? "Add connection";

  return (
    <section className={hideProviderPicker ? "min-w-0" : "card px-4 py-3.5 min-w-0"} aria-label={t("add connection")}>
      {!hideProviderPicker && (
        <h2 className="text-cardtitle font-medium text-ink-100">
          {chosen ? `Set up ${chosen.provider}` : t("Add connection")}
        </h2>
      )}
      {candidates.length === 0 ? (
        <p className="text-label text-ink-400 mt-2 break-words">
          {t("No provider currently offers enrollment.")} {existing.length > 0 && (
            <>{t("Existing connections are listed below.")}</>
          )}
        </p>
      ) : (
        <form noValidate
          className="mt-2 space-y-4"
          onSubmit={(e) => {
            e.preventDefault();
            submit();
          }}
        >
          {!hideProviderPicker && (
            <div>
              <label htmlFor={providerId} className="text-label font-medium text-ink-200">{t("Service")}</label>
              <select
                id={providerId}
                value={provider}
                onChange={(e) => chooseProvider(e.target.value)}
                className="field w-full mt-1"
                disabled={busy}
              >
                {provider === "" && (
                  <option value="" disabled>{t("Choose a service…")}</option>
                )}
                {unavailable && (
                  <option value={provider}>{t("{provider} — unavailable now").replace("{provider}", () => String(provider ?? ""))}</option>
                )}
                {candidates.map((p) => (
                  <option key={p.provider} value={p.provider}>
                    {serviceLabel(p.provider)}
                    {capabilityWords(p) ? ` — ${capabilityWords(p)}` : ""}
                  </option>
                ))}
              </select>
              {provider === "" && (
                <p className="text-micro text-ink-500 mt-1 break-words">{t("Choose a service to connect.")}</p>
              )}
            </div>
          )}
          {unavailable && (
            <p className="text-micro text-warn mt-1 break-words" role="alert">{t("That service is no longer available — pick another service to connect, or cancel. Nothing typed here can go to a different service.")}</p>
          )}
          {provider === "" || unavailable ? null : (
          <>
          {bothShapes && (
            <div role="group" aria-label={t("How to connect")} className="flex flex-wrap gap-2">
              <Button
                size="sm"
                variant={method === "token" ? "primary" : "secondary"}
                aria-pressed={method === "token"}
                disabled={busy}
                onClick={() => chooseMethod("token")}
              >{t("API token")}</Button>
              <Button
                size="sm"
                variant={method === "smtp" ? "primary" : "secondary"}
                aria-pressed={method === "smtp"}
                disabled={busy}
                onClick={() => chooseMethod("smtp")}
              >{t("Email (SMTP)")}</Button>
            </div>
          )}
          {methodPending && (
            <p className="text-micro text-ink-500 break-words">
              {t("Choose how to connect {serviceLabel} — a scoped API token, or an SMTP sender.").replace("{serviceLabel}", () => serviceLabel(provider))}</p>
          )}
          {!methodPending && protectedOnly && (
            <div className="card px-3 py-2.5 space-y-2" data-protected-enroll>
              <p className="text-label font-medium text-ink-200">{t("Protected enrollment")}</p>
              <p className="text-micro text-ink-500 break-words">
                {t("This protected profile collects the account handle, SMTP transport and credential on the separately served trusted entry page, then sends them once to protected custody. Nothing is typed on this board.")}
              </p>
              <div className="flex flex-wrap gap-2">
                <Button
                  type="button"
                  variant="primary"
                  size="sm"
                  onClick={protectedEnroll}
                  loading={busy}
                  disabled={busy}
                >
                  {t("Continue on secure entry…")}
                </Button>
              </div>
            </div>
          )}
          {!methodPending && !protectedOnly && (
          <>
          {smtpShape && (
          <fieldset className="space-y-2">
            <legend className="text-label font-medium text-ink-200">{t("Email provider")}</legend>
            <p className="text-micro text-ink-500 break-words">{t("SMTP server configuration — encrypted submission only.")}</p>
            <div role="group" aria-label={t("Email provider")} className="flex flex-wrap gap-2">
              {PRESETS.map((p) => (
                <Button
                  key={p.id}
                  variant={p.id === smtpPreset.id ? "primary" : "secondary"}
                  aria-pressed={p.id === smtpPreset.id}
                  disabled={busy}
                  onClick={() => choosePreset(p)}
                >
                  {p.label}
                </Button>
              ))}
            </div>
            <p className="text-micro text-ink-500 break-words" data-hint={smtpPreset.id}>
              {smtpPreset.hint}
            </p>
            {smtpPreset.id !== "other" && (
              <p className="text-micro text-ink-500 num break-words" data-server>
                {smtp.host} · {t("port")} {portFor(smtp.tls_mode)} · {smtp.tls_mode === "implicit" ? "SSL/TLS" : "STARTTLS"}
              </p>
            )}
            {smtpPreset.id === "other" && (
              <>
                <div>
                  <label htmlFor={`${tokenId}-host`} className="text-label text-ink-300">{t("Mail server")}</label>
                  <input
                    id={`${tokenId}-host`}
                    type="text"
                    autoComplete="off"
                    spellCheck={false}
                    value={smtp.host}
                    onChange={(e) => setSmtp((cur) => ({ ...cur, host: e.target.value }))}
                    placeholder="mail.example.com"
                    className="field w-full mt-1"
                    disabled={busy}
                  />
                </div>
                <div>
                  <label htmlFor={`${tokenId}-tls`} className="text-label text-ink-300">{t("Port & security")}</label>
                  <select
                    id={`${tokenId}-tls`}
                    value={smtp.tls_mode}
                    onChange={(e) =>
                      setSmtp((cur) => ({
                        ...cur,
                        tls_mode: e.target.value as TlsMode,
                        port: String(portFor(e.target.value as TlsMode)),
                      }))
                    }
                    className="field w-full mt-1"
                    disabled={busy}
                  >
                    <option value="implicit">{t("465 — SSL/TLS")}</option>
                    <option value="starttls">{t("587 — STARTTLS")}</option>
                  </select>
                </div>
              </>
            )}
          </fieldset>
          )}
          <fieldset className="space-y-2">
            <legend className="text-label font-medium text-ink-200">{t("Account")}</legend>
            <div>
              <label htmlFor={accountId} className="text-label text-ink-300">
                {smtpShape ? t("Email account name") : t("Account")}
              </label>
              <input
                id={accountId}
                type="text"
                autoComplete="off"
                spellCheck={false}
                value={account}
                onChange={(e) => setAccount(e.target.value)}
                placeholder={
                  provider === "agenticos_external"
                    ? "ws_…"
                    : smtpShape
                      ? "newsletter"
                      : "account name"
                }
                className="field w-full mt-1"
                disabled={busy}
              />
              {provider === "agenticos_external" && (
                <p className="text-micro text-ink-500 mt-1 break-words">
                  {t("The exact workspace ID from the device exchange —")} <span className="num">{t("ws_")}</span>
                  {t("followed by the lowercase UUID.")}
                </p>
              )}
            </div>
          </fieldset>
          <fieldset className="space-y-2">
            <legend className="text-label font-medium text-ink-200">{t("Credentials")}</legend>
            {!smtpShape && (
              <div>
                <p className="text-label text-ink-300">
                  {t("Permissions")}{" "}
                  <span className="text-ink-500 font-normal">{t("(declare only what the provider granted)")}</span>
                </p>
                {hint.length === 0 ? (
                  <p className="text-micro text-ink-500 mt-1 break-words">{t("This provider declares no reviewed permission scopes — there is nothing to enroll safely.")}</p>
                ) : (
                  <div className="mt-1 space-y-1">
                    {hint.map((s) => (
                      <label key={s} className="flex items-start gap-2 text-label text-ink-300">
                        <input
                          type="checkbox"
                          checked={scopePicks.has(s)}
                          onChange={() => toggleScope(s)}
                          disabled={busy}
                          className="mt-0.5"
                        />
                        <span className="num">{s}</span>
                      </label>
                    ))}
                  </div>
                )}
                <p className="text-micro text-ink-500 mt-1 break-words">{t("These declarations select which reviewed capabilities the account enrolls — they do not grant new upstream scopes.")}</p>
              </div>
            )}
            {smtpShape ? (
              <>
                <div>
                  <label htmlFor={`${tokenId}-username`} className="text-label text-ink-300">
                    {customSmtp ? t("SMTP username") : t("Your email address")}
                  </label>
                  <input
                    id={`${tokenId}-username`}
                    type="text"
                    autoComplete="off"
                    spellCheck={false}
                    value={smtp.username}
                    onChange={(e) => setSmtp((cur) => ({ ...cur, username: e.target.value }))}
                    placeholder={customSmtp ? "smtp username" : "you@yourcompany.com"}
                    className="field w-full mt-1"
                    disabled={busy}
                  />
                </div>
                <div>
                  <label htmlFor={tokenId} className="text-label text-ink-300">
                    {customSmtp ? t("SMTP password") : t("App password")}
                  </label>
                  <input
                    id={tokenId}
                    type="password"
                    autoComplete="off"
                    spellCheck={false}
                    value={token}
                    onChange={(e) => setToken(e.target.value)}
                    className="field w-full mt-1"
                    disabled={busy}
                  />
                  <p className="text-micro text-ink-500 mt-1 break-words">{t("The password travels inside this one request to daemon custody and is cleared from this form afterwards. Never paste a credential anywhere else on this board.")}</p>
                </div>
              </>
            ) : (
              <div>
                <label htmlFor={tokenId} className="text-label text-ink-300">{t("Token")}</label>
                <input
                  id={tokenId}
                  type="password"
                  autoComplete="off"
                  spellCheck={false}
                  value={token}
                  onChange={(e) => setToken(e.target.value)}
                  className="field w-full mt-1"
                  disabled={busy}
                />
                <p className="text-micro text-ink-500 mt-1 break-words">{t("The token travels inside this one request to daemon custody and is cleared from this form afterwards. Never paste a credential anywhere else on this board.")}</p>
              </div>
            )}
          </fieldset>
          {smtpShape && (
          <fieldset className="space-y-2">
            <legend className="text-label font-medium text-ink-200">{t("Sender")}</legend>
            <div>
              <label htmlFor={`${tokenId}-sender`} className="text-label text-ink-300">{t("Sender address")}</label>
              <input
                id={`${tokenId}-sender`}
                type="text"
                autoComplete="off"
                spellCheck={false}
                value={smtp.sender}
                onChange={(e) => setSmtp((cur) => ({ ...cur, sender: e.target.value }))}
                placeholder="news@example.com"
                className="field w-full mt-1"
                disabled={busy}
              />
            </div>
            <div>
              <label htmlFor={`${tokenId}-sender_name`} className="text-label text-ink-300">{t("Sender name (optional)")}</label>
              <input
                id={`${tokenId}-sender_name`}
                type="text"
                autoComplete="off"
                spellCheck={false}
                value={smtp.sender_name}
                onChange={(e) => setSmtp((cur) => ({ ...cur, sender_name: e.target.value }))}
                className="field w-full mt-1"
                disabled={busy}
              />
            </div>
          </fieldset>
          )}
          </>
          )}
          </>
          )}
          {/* CAD-1013: the storage consent stays collapsed while it is
             optional. When the daemon reports custody_unprotected it
             moves inline above Save so the required consent is visible
             at the point of action — and it is never pre-selected. */}
          {!riskNeeded && (
            <details className="text-label">
              <summary className="cursor-pointer select-none text-ink-400">{t("Advanced: custody risk acceptance")}</summary>
              <label className="flex items-start gap-2 text-ink-300 mt-2">
                <input
                  type="checkbox"
                  checked={acceptRisk}
                  onChange={(e) => setAcceptRisk(e.target.checked)}
                  disabled={busy}
                  className="mt-0.5"
                />
                <span>{t("This server cannot isolate saved credentials from agents using the same system account. I accept storing this credential here. Leave this off unless you knowingly accept it — it is never pre-selected.")}</span>
              </label>
            </details>
          )}
          {error && (
            <p className="text-label text-fail break-words" role="alert">
              {t(error)}
            </p>
          )}
          {riskNeeded && (
            <div
              className="conn-risk text-ink-200 border border-warn/40 rounded px-3 py-2 bg-warn/10"
              data-risk-needed
            >
              <div className="conn-risk-title">
                <IconWarning size={14} />
                <strong>{t("Storage consent required")}</strong>
              </div>
              <p className="conn-risk-desc">{t("This server cannot isolate saved SMTP passwords from agents using the same system account.")}</p>
              <label className="flex items-start gap-2">
                <input
                  type="checkbox"
                  checked={acceptRisk}
                  onChange={(e) => setAcceptRisk(e.target.checked)}
                  disabled={busy}
                  className="mt-0.5"
                />
                <span>{t("I accept storing this password here.")}</span>
              </label>
              <p className="conn-risk-hint">{t("This is never pre-selected.")}</p>
            </div>
          )}
          <div className="conn-actions flex flex-wrap gap-2">
            <Button variant="primary" type="submit" loading={busy} disabled={cannotSubmit}>
              {busy ? t("Saving…") : primaryLabel}
            </Button>
            <Button variant="ghost" onClick={onClose} disabled={busy}>{t("Cancel")}</Button>
          </div>
        </form>
      )}
      {candidates.length === 0 && (
        <div className="flex flex-wrap gap-2 mt-2">
          <Button variant="ghost" size="sm" onClick={onClose}>{t("Close")}</Button>
        </div>
      )}
    </section>
  );
}
