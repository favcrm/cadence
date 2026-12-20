import { useEffect, useRef, useState } from "react";
import { api } from "../../lib/api";
import { cache, resources } from "../../lib/resources";
import { useMaybeResource } from "../../lib/useResource";
import { EMAIL_CONNECTIONS_HREF, type ConnectionPage } from "../../lib/router";
import { navigate } from "../../lib/useLocation";
import type {
  CustomMcpConnectionSummary,
  TempChannelAuditCounts,
} from "../../lib/types";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import { ResourceGate, StaleChip } from "../../ui/ResourceStatus";
import PageState from "../../ui/PageState";
import {
  connectionCapabilities,
  hostedAccount,
  hostedReturn,
  returnedRow,
  serviceGroups,
  isSmtpSender,
} from "./connectionsView";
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
import { AddConnection } from "./connections/AddConnectionForm";
import { ConnectionsGroupedList } from "./connections/ConnectionsGroupedList";
import "./connections.css";

export { CustodyStatusPanel } from "./connections/CustodyStatusPanel";
export { ConnectionsGroupedList } from "./connections/ConnectionsGroupedList";
export { ConnectionDetail } from "./connections/ConnectionDetailPanels";
export { RotateForm, RevokeConfirm } from "./connections/RotateAndRevokeForms";
export { AddConnection } from "./connections/AddConnectionForm";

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
