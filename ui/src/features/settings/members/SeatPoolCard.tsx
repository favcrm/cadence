import { useTranslate } from "../../../lib/locale";
import Button from "../../../ui/Button";
import type { Translate } from "./membersModel";
import {
  formatCredits,
  formatUsdFromScaled,
  seatPoolUsagePercent,
  type SeatPool,
} from "../membersSeatPool";

function seatBillingStatusBadge(
  status: SeatPool["billingStatus"],
  t: Translate,
): { label: string; tone: "ok" | "warn" | "fail" | "muted" } {
  if (status === "active") return { label: t("Active"), tone: "ok" };
  if (status === "trial") return { label: t("Trial"), tone: "warn" };
  if (status === "past_due") return { label: t("Past due"), tone: "fail" };
  if (status === "inactive" || status === "none") return { label: t("Inactive"), tone: "warn" };
  return { label: t("Status unknown"), tone: "muted" };
}

export function seatGateMessage(blockedCode: SeatPool["blockedCode"], t: Translate): string | null {
  if (blockedCode === "billing_past_due") {
    return t("Billing payment is past due. Update billing in Settings → Account before inviting members or adding seats.");
  }
  if (blockedCode === "billing_required") {
    return t("An active workspace plan is required before inviting team members.");
  }
  if (blockedCode === "no_available_seats" || blockedCode === "seat_limit_reached") {
    return t("All seats in your workspace plan are currently used. Buy additional seats or revoke a pending invite to invite someone new.");
  }
  return null;
}

export function SeatPoolCard({
  seatPool,
  canManage,
  onBuySeats,
  onReduceSeats,
}: {
  seatPool: SeatPool;
  canManage: boolean;
  onBuySeats: () => void;
  onReduceSeats: () => void;
}) {
  const t = useTranslate();
  const occupied = seatPool.activeMembers + seatPool.pendingInvites;
  const pct = seatPoolUsagePercent(seatPool);
  const badge = seatBillingStatusBadge(seatPool.billingStatus, t);
  const pooledCredits = seatPool.pooledMonthlyCredits ? formatCredits(seatPool.pooledMonthlyCredits) : null;
  const unitAmount = seatPool.seatUnitAmount ? formatUsdFromScaled(seatPool.seatUnitAmount) : null;
  const unitCredit = seatPool.seatUnitCredit ? formatCredits(seatPool.seatUnitCredit) : null;
  const periodUnit = seatPool.seatPeriod === "year" ? t("yr") : t("mo");
  const isIap = (seatPool.provider === "apple" || seatPool.provider === "google") && !seatPool.canBuySeats;
  const meterTone =
    seatPool.billingStatus === "past_due"
      ? "fail"
      : seatPool.availableSeats === 0
        ? "warn"
        : "ok";

  return (
    <section className="members-seat-card" aria-label={t("Workspace seats")}>
      <div className="members-seat-head">
        <div className="members-seat-title-group">
          <div className="members-seat-title-row">
            <h2 className="members-seat-title">{seatPool.planLabel ?? t("Workspace seats")}</h2>
            <span className="members-seat-badge" data-tone={badge.tone}>
              {badge.label}
            </span>
          </div>
          <p className="members-seat-sub">
            {t("{active} active · {pending} pending")
              .replace("{active}", () => String(seatPool.activeMembers))
              .replace("{pending}", () => String(seatPool.pendingInvites))}
            {seatPool.includedSeats !== null && seatPool.paidAddonSeats > 0
              ? ` (${t("{included} included + {addon} add-on")
                  .replace("{included}", () => String(seatPool.includedSeats))
                  .replace("{addon}", () => String(seatPool.paidAddonSeats))})`
              : ""}
          </p>
        </div>
        {canManage && seatPool.canBuySeats && (
          <div className="members-seat-actions">
            {seatPool.paidAddonSeats > 0 && (
              <Button variant="ghost" size="sm" onClick={onReduceSeats}>
                {t("Reduce seats")}
              </Button>
            )}
            <Button variant="primary" size="sm" onClick={onBuySeats}>
              {t("Buy seats")}
            </Button>
          </div>
        )}
      </div>

      {seatPool.totalSeats !== null && (
        <div className="members-seat-meter">
          <div className="members-seat-meter-row">
            <span>
              <strong>
                {occupied} / {seatPool.totalSeats}
              </strong>{" "}
              {t("seats used")}
            </span>
            {seatPool.availableSeats !== null && (
              <span
                className="members-seat-avail"
                data-tone={seatPool.availableSeats === 0 ? "warn" : undefined}
              >
                {t("{count} available").replace("{count}", () => String(seatPool.availableSeats))}
              </span>
            )}
          </div>
          <div
            className="members-seat-track"
            role="progressbar"
            aria-label={t("Seat pool usage")}
            aria-valuemin={0}
            aria-valuemax={seatPool.totalSeats}
            aria-valuenow={occupied}
          >
            <div className="members-seat-fill" data-tone={meterTone} style={{ inlineSize: `${pct}%` }} />
          </div>
        </div>
      )}

      {(pooledCredits || (unitAmount && unitCredit)) && (
        <div className="members-seat-meta">
          {pooledCredits && (
            <span>
              {t("Pooled monthly credits")}: <strong>{pooledCredits}</strong>
            </span>
          )}
          {unitAmount && unitCredit && (
            <span>
              {t("Extra seat: {price}/{period} · +{credits} credits/mo")
                .replace("{price}", () => unitAmount)
                .replace("{period}", () => periodUnit)
                .replace("{credits}", () => unitCredit)}
            </span>
          )}
        </div>
      )}

      {seatPool.scheduledReductionSeats !== null && (
        <div className="members-seat-notice" role="status">
          <span>
            {t("Scheduled for next renewal: add-on seats will change to {count}. Current seats and credits stay active until then.")
              .replace("{count}", () => String(seatPool.scheduledReductionSeats))}
          </span>
        </div>
      )}

      {seatPool.blockedCode === "billing_past_due" && (
        <div className="members-seat-notice" data-tone="fail" role="alert">
          <span>
            {t("Billing payment is past due. Update your payment method in Settings → Account before adding seats or inviting members.")}
          </span>
        </div>
      )}

      {seatPool.blockedCode === "billing_required" && (
        <div className="members-seat-notice" data-tone="warn" role="status">
          <span>{t("An active workspace plan is required before inviting team members.")}</span>
        </div>
      )}

      {isIap && seatPool.blockedCode !== "billing_past_due" && seatPool.blockedCode !== "billing_required" && (
        <div className="members-seat-notice" role="status">
          <span>
            {t("This plan is billed through App Store / Google Play. Web seat add-ons are not available for mobile subscriptions yet.")}
          </span>
        </div>
      )}
    </section>
  );
}
