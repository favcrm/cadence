import Link from "../../ui/Link";
import Button from "../../ui/Button";
import Switch from "../../ui/Switch";
import type {
  CatalogUpdateHint,
  HomeInstallation,
  Installation,
  UpgradeProposal,
} from "../workspace-apps/workspaceApps";
import type { WhatsAppProvider } from "../workspace-apps/whatsappSettings";
import { installationAppHref } from "../apps/appViewModel";
import { releaseChangesReach } from "./automaticUpdates";
import { useTranslate } from "../../lib/locale";
import { CompatibilityLines } from "./ManageAppDialogs";

export interface UpgradeProposalState {
  installId: string;
  source: string;
  expectedDigest: string;
  expectedGeneration: string;
  receipt: UpgradeProposal;
}

export interface WabaSummaryState {
  activeMode: WhatsAppProvider | null;
  statusTone: "ok" | "warn" | "bad" | "muted";
  statusLabel: string;
}

export interface ManageAppPackageCardProps {
  inst: Installation;
  removed: boolean;
  restorable: boolean;
  updateReady: boolean;
  home: HomeInstallation | null;
  homeUnavailable: boolean;
  catalogUpdate: CatalogUpdateHint | null;
  reviewCatalogId: string | null;
  catalogueHref: string;
  automatic: boolean;
  automaticReady: boolean;
  checking: boolean;
  applying: boolean;
  savingAutomatic: boolean;
  upgradeSource: string;
  upgradeProposal: UpgradeProposalState | null;
  proposalMatchesCurrent: boolean;
  onOpenPrivate: () => void;
  onToggleAutomatic: () => void;
  onUpgradeSourceChange: (value: string) => void;
  onCheckPackageUpdate: (source: string, mode: "automatic" | "manual") => void;
  onApplyKnown: (proposal: UpgradeProposalState, mode: "automatic" | "manual") => void;
}

export function ManageAppPackageCard({
  inst,
  removed,
  restorable,
  updateReady,
  home,
  homeUnavailable,
  catalogUpdate,
  reviewCatalogId,
  catalogueHref,
  automatic,
  automaticReady,
  checking,
  applying,
  savingAutomatic,
  upgradeSource,
  upgradeProposal,
  proposalMatchesCurrent,
  onOpenPrivate,
  onToggleAutomatic,
  onUpgradeSourceChange,
  onCheckPackageUpdate,
  onApplyKnown,
}: ManageAppPackageCardProps) {
  const t = useTranslate();
  return (
    <div className="card mcard">
      <h3>{t("App package")}</h3>
      {inst.source_kind === "private" ? (
        <>
          <p className="mt-2">{t("This private app is installed only in this workspace.")}</p>
          <p className="mt-1">{t("Installed version {version}.").replace("{version}", () => inst.version)}</p>
          <Button className="btn-sm mt-3" disabled={removed || inst.state === "removed"} onClick={onOpenPrivate}>{t("Update private app")}</Button>
        </>
      ) : <>
      <div className="swrow">
        <div>
          <p>{t("Automatic updates")}</p>
          {automatic && <p className="hint">{t("Updates that change what this app can reach still ask you.")}</p>}
        </div>
        <Switch
          checked={automatic}
          label={t("Automatic updates for {title}").replace("{title}", () => inst.title)}
          disabled={!automaticReady || removed || checking || applying || savingAutomatic}
          onToggle={onToggleAutomatic}
        />
      </div>
      <p className="mt-3">{removed
        ? t(restorable ? "Removed — restore it to review published updates." : "Removed — updates are unavailable.")
        : updateReady ? t("An update is ready to review.")
        : home === null
          ? t(homeUnavailable ? "Update status unavailable." : "Checking update status…")
          : t(reviewCatalogId === null ? "No update is currently flagged." : "Check the catalogue for published updates.")}</p>
      <p className="mt-1">
        {t("Installed version {version}.").replace("{version}", () => inst.version)}
        {catalogUpdate ? ` (v${inst.version} → v${catalogUpdate.latestVersion})` : ""}
      </p>
      {!removed && (
        <div className="mt-3">
          <Link className={catalogUpdate ? "btn btn-primary btn-sm" : "btn btn-sm"} href={catalogueHref}>
            {t(catalogUpdate ? "Review update" : reviewCatalogId === null ? "Browse published apps" : "Review published versions")}
          </Link>
        </div>
      )}
      {inst.source?.kind === "builtin" && (
        <p className="hint mt-2">{t("This install came from the retired built-in catalog — name the app's detached repository (a path or Git URL) to update it.")}</p>
      )}
      <label className="block mt-3 text-label text-ink-400">
        <span className="block mb-1">{t("App package path or Git URL")}</span>
        <input className="update-source" type="text" value={upgradeSource}
          onChange={(event) => onUpgradeSourceChange(event.target.value)}
          placeholder="/absolute/path or Git URL" autoComplete="off" />
      </label>
      <div className="mt-3">
        <Button className="btn-sm" disabled={checking || applying || !upgradeSource.trim()} onClick={() => onCheckPackageUpdate(upgradeSource.trim(), "manual")}>{checking ? t("Checking…") : t("Check update")}</Button>
      </div>
      {proposalMatchesCurrent && upgradeProposal && <div className="mt-3" aria-live="polite">
        <p>{t("Proposed version {version} · {name}").replace("{version}", () => upgradeProposal.receipt.version).replace("{name}", () => upgradeProposal.receipt.name)}</p>
        <p className="hint mt-2">{t("New digest:")} <code className="break-all">{upgradeProposal.receipt.digest}</code></p>
        {(["added", "changed", "removed"] as const).map((kind) => <p className="hint mt-1" key={kind}>{kind}: {upgradeProposal.receipt.structural_diff[kind].join(", ") || "none"}</p>)}
        {upgradeProposal.receipt.compatibility != null && <CompatibilityLines receipt={upgradeProposal.receipt.compatibility} />}
        {!!upgradeProposal.receipt.notes?.length && <ul className="hint mt-2">{upgradeProposal.receipt.notes.map((note, index) => <li key={index}>{note}</li>)}</ul>}
        {!!upgradeProposal.receipt.secret_warnings?.length && <p className="alert warn mt-2">{t("Package validation reported secret warnings; review the source before applying.")}</p>}
        {automatic && releaseChangesReach(upgradeProposal.receipt.access_diff) && <p className="hint mt-2">{t("This release changes what {title} can reach.").replace("{title}", () => inst.title)}</p>}
        <div className="mt-3"><Button className="btn-primary btn-sm" disabled={!proposalMatchesCurrent || applying || !!upgradeProposal.receipt.secret_warnings?.length} onClick={() => onApplyKnown(upgradeProposal, "manual")}>{applying ? t("Applying…") : t("Apply checked update")}</Button></div>
      </div>}
      </>}
    </div>
  );
}

export interface ManageAppConnectionsCardProps {
  inst: Installation;
  installs: Installation[] | null;
  hasCatalogSlots: boolean;
  wabaSummary: WabaSummaryState | null;
  removed: boolean;
  hosted: boolean;
}

export function ManageAppConnectionsCard({
  inst,
  installs,
  hasCatalogSlots,
  wabaSummary,
  removed,
  hosted,
}: ManageAppConnectionsCardProps) {
  const t = useTranslate();
  return (
    <div className="card mcard">
      <h3>{t("Connections and setup")}</h3>
      <p>{t("The accounts and helpers {title} uses.").replace("{title}", () => inst.title)}</p>
      {(inst.connection_slots ?? []).length === 0 ? (
        !hasCatalogSlots && !wabaSummary && <p className="hint mt-2">{t("No outside accounts.")}</p>
      ) : (
        <ul className="mt-2">
          {inst.connection_slots.map((s) => (
            <li key={s} className="conn"><span>◦</span><span className="grow">{s}</span></li>
          ))}
        </ul>
      )}
      {wabaSummary && (
        <div className="wa-manage-summary">
          <div className="flex items-center gap-2 min-w-0">
            <span className="text-ink-400">{t("Active mode")}:</span>
            <strong className="text-ink-100 font-medium">
              {t(
                wabaSummary.activeMode === "official"
                  ? "Official API"
                  : wabaSummary.activeMode === "linked"
                    ? "Linked device"
                    : "Not set",
              )}
            </strong>
          </div>
          <span className={`wa-badge ${wabaSummary.statusTone}`}>
            {t(wabaSummary.statusLabel)}
          </span>
        </div>
      )}
      <div className="mt-3 flex flex-wrap gap-2">
        {removed ? null : (() => {
          const href = installationAppHref(installs, inst.install_id);
          return href === null ? (
            <span className="text-micro text-ink-500">{t("The app page is unavailable for this installation.")}</span>
          ) : (
            <>
              <Link className="btn btn-sm" href={href}>{t("Open its page")}</Link>
              {inst.name === "waba" && hosted && (
                <Link className="btn btn-sm" href={`${href}?waba=connection`}>
                  {t("Open Settings →")}
                </Link>
              )}
            </>
          );
        })()}
      </div>
    </div>
  );
}
