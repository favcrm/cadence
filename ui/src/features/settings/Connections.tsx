import { useEffect, useId, useRef, useState } from "react";
import { api } from "../../lib/api";
import { cache, resources } from "../../lib/resources";
import { useMaybeResource } from "../../lib/useResource";
import { EMAIL_CONNECTIONS_HREF, type ConnectionPage } from "../../lib/router";
import { navigate } from "../../lib/useLocation";
import type {
  Connection,
  ConnectionProvider,
  CustomMcpConnectionSummary,
  TempChannelAuditCounts,
} from "../../lib/types";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import { ResourceGate, StaleChip } from "../../ui/ResourceStatus";
import { IconWarning } from "../../ui/icons";
import PageState from "../../ui/PageState";
import {
  capabilityWords,
  connectionCapabilities,
  hostedAccount,
  hostedReturn,
  returnedRow,
  serviceGroups,
  serviceLabel,
  isSmtpSender,
} from "./connectionsView";
import { PRESETS, portFor, type TlsMode } from "./hostedSmtpView";
import { RecentCredentialRequestList } from "../connections/CredentialRequestCard";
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
  customMcpReturn,
  mcpFocusParam,
  type CustomMcpReturn,
} from "./customMcpView";
import { withoutConnectParams } from "../workspace-apps/socialConnect";
import { useTranslate } from "../../lib/locale";
import CalendarSetup, { useCalendarSetup } from "./CalendarSetup";
import {
  connectionAddHref,
  emptyGate,
} from "./connections/shared";
import {
  ConnectionDetailDrawerContainer,
  ConnectionsDetail,
} from "./connections/ConnectionDetailPanels";
import {
  CustomMcpReturnBanner,
  CustomMcpServerList,
  HostedReturnBanner,
} from "./connections/ConnectionReturnBanners";
import { ConnectionsAdd } from "./connections/ConnectionsAddFlow";
import { ConnectionsGroupedList } from "./connections/ConnectionsGroupedList";
import { useAddConnectionForm } from "./connections/useAddConnectionForm";
import "./connections.css";

export { CustodyStatusPanel } from "./connections/CustodyStatusPanel";
export { ConnectionsGroupedList } from "./connections/ConnectionsGroupedList";
export { ConnectionDetail } from "./connections/ConnectionDetailPanels";
export { RotateForm, RevokeConfirm } from "./connections/RotateAndRevokeForms";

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
    return (
      <ConnectionsAdd
        viewer={provenViewer}
        canWrite={canWrite}
        page={page}
        renderAddConnection={(props) => <AddConnection key={props.preset} {...props} />}
      />
    );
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
            <ConnectionDetailDrawerContainer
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
  const providerId = useId();
  const accountId = useId();
  const tokenId = useId();
  const {
    protectedOnly,
    candidates,
    provider,
    chosen,
    hint,
    bothShapes,
    smtpShape,
    method,
    methodPending,
    smtpPreset,
    smtp,
    setSmtp,
    customSmtp,
    account,
    setAccount,
    token,
    setToken,
    scopePicks,
    acceptRisk,
    setAcceptRisk,
    riskNeeded,
    busy,
    error,
    unavailable,
    cannotSubmit,
    primaryLabel,
    chooseProvider,
    chooseMethod,
    choosePreset,
    toggleScope,
    submit,
    protectedEnroll,
  } = useAddConnectionForm({ providers, preset, submitLabel, onAdded });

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
