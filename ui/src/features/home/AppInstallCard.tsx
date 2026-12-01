import { useContext, useEffect, useState } from "react";
import { useTranslate } from "../../lib/locale";
import { resources } from "../../lib/resources";
import { useQuery } from "../../lib/useResource";
import Link from "../../ui/Link";
import { TurnCard, type CardDensity, type CardStatus } from "../../ui/TurnCard";
import { isActiveInstalledApp } from "../apps/appViewModel";
import { HireBlock, WriteGate } from "../auth/WriteGate";
import { APPS_CHANGED_EVENT } from "../workspace-apps/workspaceApps";
import AppInstallDrawer from "./AppInstallDrawer";
import { parseAppInstallRef, plainText } from "./chatCards";
import type { ThreadEntry } from "./thread";

/**
 * CAD-2936 / CAD-2939 (agenticos-v2 AOS-839): host-written `app_install_ref` Action Card.
 * Opens the in-chat owner-consent `AppInstallDrawer` (never auto-installs and
 * never redirects away from Home), reminds non-owners that owner approval is
 * required, and flips live to `Open app` once the app is installed.
 */
export default function AppInstallCard({
  entry,
  density = "full",
}: {
  entry: ThreadEntry;
  density?: CardDensity;
}) {
  const t = useTranslate();
  const writeBlock = useContext(WriteGate);
  const operatorBlock = useContext(HireBlock);
  const appsState = useQuery(resources.apps);
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [installedNow, setInstalledNow] = useState(false);
  const model = parseAppInstallRef(entry);

  useEffect(() => {
    const onAppsChanged = () => {
      void resources.apps.invalidate();
    };
    window.addEventListener(APPS_CHANGED_EVENT, onAppsChanged);
    return () => window.removeEventListener(APPS_CHANGED_EVENT, onAppsChanged);
  }, []);

  if (!model) {
    return (
      <p className="text-micro text-ink-500 break-words chatcard-line" data-kind="app_install_ref">
        · {plainText(entry.text, 500)}
      </p>
    );
  }

  const isOwner = writeBlock === null && operatorBlock === null;
  // WorkspaceApp.name is the canonical app_key (same matching key used in HireSheet.tsx).
  const isInstalled =
    installedNow ||
    appsState.data?.some(
      (app) => app.name === model.appKey && isActiveInstalledApp(app),
    ) === true;
  const catalogHref = `/apps/catalog/${encodeURIComponent(model.appKey)}`;
  const appHref = `/apps/${encodeURIComponent(model.appKey)}`;

  const status: CardStatus = isInstalled
    ? { text: t("Installed"), tone: "ok" }
    : { text: t("Not installed"), tone: "warn" };

  const bodyText = model.reason ?? plainText(entry.text, 500);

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
          isInstalled ? (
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
        {!isInstalled && !isOwner && (
          <p className="text-micro text-ink-400 break-words">
            {t("Only a workspace owner can install apps. Ask an owner to review it in Apps.")}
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
