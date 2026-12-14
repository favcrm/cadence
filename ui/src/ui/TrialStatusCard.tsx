import {
  trackUpgradeEvent,
  upgradeHref,
  type UpgradeSurface,
} from "../features/settings/upgradeTelemetry";
import type { TrialBannerState } from "../features/settings/useHostedTrialStatus";
import { useTranslate } from "../lib/locale";
import Link from "./Link";

/** Compact trial allowance meter placed in the desktop sidebar and mobile navigation drawer. */
export function TrialStatusCard({
  status,
  surface = "sidebar",
  onNavigate,
}: {
  status: TrialBannerState;
  surface?: Extract<UpgradeSurface, "sidebar" | "mobile_drawer">;
  onNavigate?: () => void;
}) {
  const t = useTranslate();
  const tone = status.exhausted ? "fail" : status.urgent ? "warn" : "info";
  const pctText = t("{pct}% used").replace("{pct}", String(status.usedPercent));
  const daysText =
    status.daysLeft !== null
      ? t("{days}d left").replace("{days}", String(status.daysLeft))
      : null;

  return (
    <div className="trial-status-card" data-trial-status-card data-tone={tone}>
      <div className="trial-status-head">
        <span>{status.exhausted ? t("Trial exhausted") : t("Free trial")}</span>
        <Link
          href={upgradeHref(surface)}
          className="trial-status-cta"
          onClick={() => {
            trackUpgradeEvent("upgrade_cta_clicked", surface);
            onNavigate?.();
          }}
        >
          {t("Upgrade →")}
        </Link>
      </div>
      <div className="trial-status-bar" aria-hidden="true">
        <div className="trial-status-fill" style={{ width: `${status.usedPercent}%` }} />
      </div>
      <div className="trial-status-meta">
        <span>{pctText}</span>
        {daysText !== null && <span>{daysText}</span>}
      </div>
    </div>
  );
}

/** Compact top-header trial indicator for narrow mobile viewports (`< lg`). */
export function MobileTrialPill({ status }: { status: TrialBannerState }) {
  const t = useTranslate();
  const tone = status.exhausted ? "fail" : status.urgent ? "warn" : "info";
  const label = status.exhausted
    ? t("0% left · Upgrade")
    : t("Trial {pct}% · Upgrade").replace("{pct}", String(status.usedPercent));

  return (
    <Link
      href={upgradeHref("mobile_header")}
      className="mobile-trial-pill lg:hidden"
      data-mobile-trial-pill
      data-tone={tone}
      onClick={() => trackUpgradeEvent("upgrade_cta_clicked", "mobile_header")}
    >
      {label}
    </Link>
  );
}
