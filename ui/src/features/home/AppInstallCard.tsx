import { useContext } from "react";
import { useTranslate } from "../../lib/locale";
import { resources } from "../../lib/resources";
import { useQuery } from "../../lib/useResource";
import Link from "../../ui/Link";
import { TurnCard, type CardDensity, type CardStatus } from "../../ui/TurnCard";
import { HireBlock, WriteGate } from "../auth/WriteGate";
import { parseAppInstallRef, plainText } from "./chatCards";
import type { ThreadEntry } from "./thread";

/**
 * CAD-2936 (agenticos-v2 AOS-839): host-written `app_install_ref` Action Card.
 * Routes owners to the existing `/apps/catalog/<app_key>` owner-consent release
 * review flow (never auto-installs), reminds non-owners that owner approval is
 * required, and switches to `Open app` once the app is installed.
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
  const model = parseAppInstallRef(entry);

  if (!model) {
    return (
      <p className="text-micro text-ink-500 break-words chatcard-line" data-kind="app_install_ref">
        · {plainText(entry.text, 500)}
      </p>
    );
  }

  const isOwner = writeBlock === null && operatorBlock === null;
  // WorkspaceApp.name is the canonical app_key (same matching key used in HireSheet.tsx).
  const isInstalled = appsState.data?.some((app) => app.name === model.appKey) === true;
  const catalogHref = `/apps/catalog/${encodeURIComponent(model.appKey)}`;
  const appHref = `/apps/${encodeURIComponent(model.appKey)}`;

  const status: CardStatus = isInstalled
    ? { text: t("Installed"), tone: "ok" }
    : { text: t("Not installed"), tone: "warn" };

  const bodyText = model.reason ?? plainText(entry.text, 500);

  return (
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
            <Link className="btn btn-primary" href={catalogHref} data-app-install-review={model.appKey}>
              {t("Review & install")}
            </Link>
            <Link className="btn btn-sm btn-ghost" href="/apps/explore">
              {t("Browse Apps")}
            </Link>
          </div>
        ) : (
          <div className="flex flex-wrap items-center gap-2">
            <Link className="btn btn-sm btn-ghost" href={catalogHref} data-app-install-view={model.appKey}>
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
  );
}
