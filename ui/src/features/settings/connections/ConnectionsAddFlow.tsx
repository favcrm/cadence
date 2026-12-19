import { useEffect, useState, type ReactNode } from "react";
import { api } from "../../../lib/api";
import { useTranslate } from "../../../lib/locale";
import { cache, resources } from "../../../lib/resources";
import type { ConnectionPage } from "../../../lib/router";
import type { Connection, ConnectionProvider } from "../../../lib/types";
import { navigate } from "../../../lib/useLocation";
import { useMaybeResource } from "../../../lib/useResource";
import Button from "../../../ui/Button";
import Link from "../../../ui/Link";
import PageState from "../../../ui/PageState";
import { ResourceGate, StaleChip } from "../../../ui/ResourceStatus";
import { useProtectedEntry } from "../../connections/useProtectedEntry";
import SmtpAccountForm from "../SmtpAccountForm";
import {
  acceptsHosted,
  capabilityWords,
  enrollmentSupport,
  hostedProvider,
  providerServiceLabel,
  serviceLabel,
  toolsSummary,
} from "../connectionsView";
import {
  hostedConnectError,
  hostedConnectUrl,
  UI_HOSTED_REFUSED,
} from "../hostedConnect";
import {
  connectionAddHref,
  connectionAddProviderHref,
  connectionDetailHref,
  connectionsIndexHref,
  emptyGate,
} from "./shared";

export type AddConnectionRenderProps = {
  providers: ConnectionProvider[];
  existing: Connection[];
  preset: string;
  hideProviderPicker: boolean;
  submitLabel: string;
  onClose: () => void;
  onAdded: (id: string) => void;
};

/**
 * The dedicated Add pages (CAD-1319): `/new` is the backend-driven
 * service chooser; `/new/<provider>` is that one service's pinned
 * setup. A non-operator or a read-only board gets the shared blocked
 * state and no resource requests or forms — the guards below are the
 * same as the index's.
 */
export function ConnectionsAdd({
  viewer,
  canWrite,
  page,
  renderAddConnection,
}: {
  viewer: { operator: boolean; readOnly: boolean };
  canWrite: boolean;
  page: ConnectionPage & { kind: "add" | "addProvider" };
  renderAddConnection: (props: AddConnectionRenderProps) => ReactNode;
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
                  renderAddConnection({
                    // The draft (secret + consent) lives only in this
                    // component; keying on the provider means a route
                    // change to another service can never reuse it.
                    providers: addProviders,
                    existing: rows,
                    preset: chosen.provider,
                    hideProviderPicker: true,
                    submitLabel: t("Save connection"),
                    onClose: () => navigate(connectionsIndexHref()),
                    onAdded: (id) => {
                      refresh();
                      navigate(connectionDetailHref(id));
                    },
                  })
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
export function ServiceChooser({ providers }: { providers: ConnectionProvider[] }) {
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
 * CAD-1839: connect a provider whose reviewed descriptor declares the
 * `hosted` enrollment shape. The tenant deployment's worker starts the
 * provider sign-in and returns an https URL; this board only opens it in
 * a new tab and never sees the credential or the OAuth state. Host mode
 * declares no hosted providers, so this page exists only on a tenant
 * deployment.
 */
export function HostedConnect({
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
