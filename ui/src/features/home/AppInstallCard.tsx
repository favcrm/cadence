import { useContext, useEffect, useState } from "react";
import { ApiError } from "../../lib/api";
import type { Resource } from "../../lib/cacheCore";
import { useTranslate } from "../../lib/locale";
import { privateSessionGeneration } from "../../lib/privateSession";
import { cache, resources } from "../../lib/resources";
import { useMaybeResource, useQuery } from "../../lib/useResource";
import Link from "../../ui/Link";
import { TurnCard, type CardDensity, type CardStatus } from "../../ui/TurnCard";
import { isActiveInstalledApp } from "../apps/appViewModel";
import { HireBlock, WriteGate } from "../auth/WriteGate";
import { APPS_CHANGED_EVENT, appExplorer, type HostedAppRequestState } from "../workspace-apps/workspaceApps";
import AppInstallDrawer from "./AppInstallDrawer";
import { parseAppInstallRef, plainText, type AppInstallCardModel } from "./chatCards";
import type { ThreadEntry } from "./thread";

type AppRequestStatus = HostedAppRequestState | "unavailable" | "sending" | "unconfirmed";
const appRequest: (appId: string) => Resource<AppRequestStatus> = cache.family<string, AppRequestStatus>(
  "chat:app-install-request",
  async (appId) => {
    const current = appRequest(appId).get().data;
    // A second card mounting while the write is in flight must not let an
    // older status read re-enable either submit button.
    if (current === "sending") return current;
    try {
      return await appExplorer.hostedRequestStatus(appId);
    } catch (error) {
      if (error instanceof ApiError) {
        // An access refusal retires the receipt. A missing route or a
        // withdrawn listing can't invalidate a previously accepted request.
        if (error.status === 401 || error.status === 403) return "unavailable";
        if ([404, 405, 501].includes(error.status) && current !== "pending" && current !== "unconfirmed") return "unavailable";
      }
      throw error;
    }
  },
);

/** Host-written recommendation; only the existing owner drawer installs. */
export default function AppInstallCard({
  entry,
  density = "full",
}: {
  entry: ThreadEntry;
  density?: CardDensity;
}) {
  const model = parseAppInstallRef(entry);
  if (!model) {
    return (
      <p className="text-micro text-ink-500 break-words chatcard-line" data-kind="app_install_ref">
        · {plainText(entry.text, 500)}
      </p>
    );
  }
  return <InstallRecommendation key={model.appKey} model={model} density={density} text={entry.text} />;
}

function InstallRecommendation({ model, density, text }: {
  model: AppInstallCardModel;
  density: CardDensity;
  text: string;
}) {
  const t = useTranslate();
  const writeBlock = useContext(WriteGate);
  const operatorBlock = useContext(HireBlock);
  const appsState = useQuery(resources.apps);
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [installedNow, setInstalledNow] = useState(false);
  const isOwner = writeBlock === null && operatorBlock === null;
  // Only the permission-scoped app list (or this owner's committed install)
  // proves the app can be opened. A member request receipt can prove presence.
  const canOpen = installedNow || appsState.data?.some(
    (app) => app.name === model.appKey && isActiveInstalledApp(app),
  ) === true;
  const requestStore = writeBlock === null && !isOwner && !canOpen ? appRequest(model.appKey) : null;
  const request = useMaybeResource(requestStore);
  useEffect(() => { void requestStore?.revalidate(); }, [requestStore]);

  useEffect(() => {
    const onAppsChanged = () => {
      void resources.apps.invalidate();
    };
    window.addEventListener(APPS_CHANGED_EVENT, onAppsChanged);
    return () => window.removeEventListener(APPS_CHANGED_EVENT, onAppsChanged);
  }, []);

  const requestState = request?.data;
  const isInstalled = canOpen || requestState === "installed";
  const pending = requestState === "pending";
  const failed = request?.status === "stale" || request?.status === "failed";
  const sending = requestState === "sending";
  const unconfirmed = requestState === "unconfirmed";
  const canSend = requestState === "not_requested" && !failed && !request?.inFlight;
  const canCheck = requestState !== "unavailable" && (pending || failed || unconfirmed);
  const actOnRequest = async () => {
    if (requestStore === null || requestStore.get().inFlight) return;
    // Keep the intent from the rendered control: a Check action never
    // becomes a submit, even if another card has just refreshed this app.
    if (!canSend) {
      if (canCheck) await requestStore.refresh();
      return;
    }
    const live = requestStore.get();
    if (live.status !== "ok" || live.data !== "not_requested") return;
    const generation = privateSessionGeneration();
    // Keep unresolved sends in the family even when Chat unmounts.
    // An authoritative read, successful submit, or session reset releases it.
    const release = requestStore.subscribe(() => {
      const status = requestStore.get().data;
      if (status !== "sending" && status !== "unconfirmed") release();
    });
    requestStore.write(() => "sending");
    try {
      const result = await appExplorer.requestHostedInstall(model.appKey);
      if (generation === privateSessionGeneration()) requestStore.write(() => result);
    } catch {
      // Every mounted copy now requires readback before offering another send.
      if (generation === privateSessionGeneration()) requestStore.write(() => "unconfirmed");
    }
  };
  const catalogHref = `/apps/catalog/${encodeURIComponent(model.appKey)}`;
  const appHref = `/apps/${encodeURIComponent(model.appKey)}`;

  const status: CardStatus = isInstalled
    ? { text: t("Installed"), tone: "ok" }
    : pending
      ? { text: t("Waiting on owner"), tone: "warn" }
      : unconfirmed
        ? { text: t("Request not confirmed"), tone: "warn" }
        : failed
          ? { text: t("Request status unavailable"), tone: "muted" }
          : request?.status === "loading"
            ? { text: t("Checking this board…"), tone: "muted" }
            : { text: t("Not installed"), tone: "warn" };

  const bodyText = model.reason ?? plainText(text, 500);

  return (
    <>
      <TurnCard
        kind="app_install"
        className="card chatcard"
        bodyClassName="chatcard-body"
        density={density}
        data-kind="app_install_ref"
        data-app-key={model.appKey}
        data-install-state={isInstalled ? "installed" : "missing"}
        label={`${t("Hosted App")}: ${model.appLabel}`}
        kindLabel={t("Hosted App")}
        subject={model.appLabel}
        status={status}
        footer={
          canOpen ? (
            <div className="flex flex-wrap items-center gap-2">
              <Link className="btn btn-primary" href={appHref}>
                {t("Open app")}
              </Link>
            </div>
          ) : isOwner ? (
            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                className="btn btn-primary"
                data-app-install-review={model.appKey}
                onClick={() => setDrawerOpen(true)}
              >
                {t("Review & install")}
              </button>
              <Link className="btn btn-sm btn-ghost" href="/apps/explore">
                {t("Browse Apps")}
              </Link>
            </div>
          ) : (
            <div className="flex flex-wrap items-center gap-2">
              {!isInstalled && (canSend || canCheck || sending) && (
                <button
                  type="button"
                  className={canSend || sending ? "btn btn-sm" : "btn btn-sm btn-ghost"}
                  aria-busy={sending || request?.inFlight || undefined}
                  aria-disabled={sending || request?.inFlight || undefined}
                  onClick={() => void actOnRequest()}
                >
                  {t(sending ? "Sending request…" : request?.inFlight ? "Checking…" : canSend ? "Request app" : "Check request")}
                </button>
              )}
              <Link
                className="btn btn-sm btn-ghost"
                href={catalogHref}
                data-app-install-view={model.appKey}
              >
                {t("View in Apps")}
              </Link>
            </div>
          )
        }
      >
        <p className="text-label text-ink-300 break-words">{bodyText}</p>
        {pending && failed && <p className="text-micro text-ink-400" role="status">{t("Request status unavailable")}</p>}
        {!isOwner && !canOpen && (
          <p className="text-micro text-ink-400 break-words">
            {t(isInstalled
              ? "An owner can grant access in Apps."
              : requestState == null || requestState === "unavailable"
                ? "Only a workspace owner can install apps. Ask an owner to review it in Apps."
                : "Only a workspace owner can install apps.")}
          </p>
        )}
      </TurnCard>
      {drawerOpen && isOwner && (
        <AppInstallDrawer
          appKey={model.appKey}
          appLabel={model.appLabel}
          isOwner={isOwner}
          onInstalled={() => {
            setInstalledNow(true);
            void resources.apps.invalidate();
          }}
          onClose={() => setDrawerOpen(false)}
        />
      )}
    </>
  );
}
