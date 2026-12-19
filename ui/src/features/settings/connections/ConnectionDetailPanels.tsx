import { useEffect, useState } from "react";
import { connectionLabel } from "../../../lib/connections";
import { useTranslate } from "../../../lib/locale";
import { cache, resources } from "../../../lib/resources";
import { EMAIL_CONNECTIONS_HREF } from "../../../lib/router";
import type { Connection, ConnectionProvider } from "../../../lib/types";
import { navigate } from "../../../lib/useLocation";
import { useMaybeResource } from "../../../lib/useResource";
import Button from "../../../ui/Button";
import { IconRefresh } from "../../../ui/icons";
import Link from "../../../ui/Link";
import PageState from "../../../ui/PageState";
import { ResourceGate, StaleChip } from "../../../ui/ResourceStatus";
import { connectionCapabilities, isSmtpSender } from "../connectionsView";
import {
  ConnectionDetailActions,
  ConnectionDetailBody,
  ConnectionDetailDrawer,
} from "./ConnectionDetailView";
import { connectionsIndexHref, emptyGate } from "./shared";
import { useConnectionDetailActions } from "./useConnectionDetailActions";

/**
 * One connection's dedicated detail page (CAD-1319). The id comes from
 * the route; only a fresh successful list answer may report it missing
 * — a loading, failed or stale read never becomes a false not-found.
 */
export function ConnectionsDetail({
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

export function ConnectionDetailDrawerContainer({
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
  const actions = useConnectionDetailActions({
    row,
    provider,
    capabilities,
    canWrite,
    providerMetaPending,
    onChanged,
  });
  return (
    <ConnectionDetailDrawer
      row={row}
      canWrite={canWrite}
      providerMetaPending={providerMetaPending}
      hostedBoard={hostedBoard}
      toolsLoading={toolsLoading}
      actions={actions}
      onClose={onClose}
      onChanged={onChanged}
      onRevoked={onRevoked}
    />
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
