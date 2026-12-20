import { useEffect, useRef, useState } from "react";
import { ApiError } from "../../../lib/apiError";
import { useTranslate } from "../../../lib/locale";
import Button from "../../../ui/Button";
import {
  formatCredits,
  formatUsdFromMinor,
  formatUsdFromScaled,
  minimumAddonSeats,
  parseSeatChangeResult,
  safeStripeCheckoutUrl,
  type SeatChangeResult,
  type SeatPool,
} from "../membersSeatPool";
import { MembersModalShell } from "./MembersModalShell";
import { boardWrite, sharedFailure, type Translate } from "./membersModel";

function seatPurchaseErrorMessage(error: unknown, t: Translate): string {
  const code = error instanceof ApiError ? error.code : null;
  if (code === "stale_preview") return t("That quote expired. Refreshing with the latest amount.");
  if (code === "payment_failed") return t("Card charge failed. Update your payment method in Settings → Account and try again.");
  if (code === "billing_past_due") return t("Billing payment is past due. Update your payment method before adding seats.");
  if (code === "unsupported_provider") return t("Extra seat purchases on web are not available for mobile store subscriptions.");
  return sharedFailure(error, t) ?? t("Couldn’t complete the seat purchase. Try again.");
}

export function BuySeatsModal({
  seatPool,
  returnToInvite,
  onClose,
  onPurchased,
  onRefresh,
}: {
  seatPool: SeatPool;
  returnToInvite: boolean;
  onClose: () => void;
  onPurchased: (result: SeatChangeResult, returnToInvite: boolean) => void;
  onRefresh: () => void;
}) {
  const t = useTranslate();
  const maxDelta = Math.max(1, 500 - seatPool.paidAddonSeats);
  const [delta, setDelta] = useState(1);
  const [previewSeq, setPreviewSeq] = useState(0);
  const [preview, setPreview] = useState<SeatChangeResult | null>(null);
  const [previewing, setPreviewing] = useState(true);
  const [confirming, setConfirming] = useState(false);
  const [actionUrl, setActionUrl] = useState<string | null>(null);
  const [needsAction, setNeedsAction] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const latestReq = useRef(0);

  const targetQuantity = seatPool.paidAddonSeats + delta;

  useEffect(() => {
    if (needsAction) return;
    const req = ++latestReq.current;
    setPreviewing(true);
    setError(null);
    boardWrite("/api/account/billing/seats/preview", { targetQuantity })
      .then(parseSeatChangeResult)
      .then((res) => {
        if (req !== latestReq.current) return;
        setPreview(res);
      })
      .catch((failure) => {
        if (req !== latestReq.current) return;
        setPreview(null);
        setError(seatPurchaseErrorMessage(failure, t));
      })
      .finally(() => {
        if (req === latestReq.current) setPreviewing(false);
      });
  }, [targetQuantity, previewSeq, needsAction, t]);

  const confirmPurchase = async () => {
    if (!preview || confirming || previewing) return;
    setConfirming(true);
    setError(null);
    try {
      const result = await boardWrite("/api/account/billing/seats/confirm", {
        operationId: preview.operationId,
      });
      const parsed = parseSeatChangeResult(result);
      if (parsed.status === "requires_action") {
        setNeedsAction(true);
        setActionUrl(safeStripeCheckoutUrl(parsed.hostedInvoiceUrl));
        onRefresh();
        return;
      }
      onPurchased(parsed, returnToInvite);
    } catch (failure) {
      const code = failure instanceof ApiError ? failure.code : null;
      setError(seatPurchaseErrorMessage(failure, t));
      if (code === "stale_preview") {
        setPreviewSeq((n) => n + 1);
      }
    } finally {
      setConfirming(false);
    }
  };

  const included = seatPool.includedSeats ?? 1;
  const newTotalSeats = included + targetQuantity;
  const unitPrice = seatPool.seatUnitAmount ? formatUsdFromScaled(seatPool.seatUnitAmount) : null;
  const unitCredit = seatPool.seatUnitCredit ? formatCredits(seatPool.seatUnitCredit) : null;
  const periodLabel = seatPool.seatPeriod === "year" ? t("yr") : t("mo");
  const dueNow = preview?.chargeNowMinor !== null && preview?.chargeNowMinor !== undefined
    ? formatUsdFromMinor(preview.chargeNowMinor)
    : null;
  const proratedCredits = preview?.proratedCredit ? formatCredits(preview.proratedCredit) : null;
  const newMonthlyTotal = preview?.newMonthlyTotal ? formatUsdFromScaled(preview.newMonthlyTotal) : null;
  const newMonthlyCredits = preview?.newMonthlyCredits ? formatCredits(preview.newMonthlyCredits) : null;

  return (
    <MembersModalShell
      title={t("Buy additional seats")}
      subtitle={
        unitPrice && unitCredit
          ? t("{price}/{period} per seat · +{credits} pooled credits/mo each")
              .replace("{price}", () => unitPrice)
              .replace("{period}", () => periodLabel)
              .replace("{credits}", () => unitCredit)
          : undefined
      }
      busy={confirming}
      onClose={onClose}
      footer={
        needsAction ? (
          <>
            <Button variant="ghost" size="sm" onClick={onClose}>
              {t("Close")}
            </Button>
            <Button
              variant="primary"
              size="sm"
              onClick={() => {
                onRefresh();
                onClose();
              }}
            >
              {t("Check status")}
            </Button>
          </>
        ) : (
          <>
            <Button variant="ghost" size="sm" disabled={confirming} onClick={onClose}>
              {t("Cancel")}
            </Button>
            <Button
              variant="primary"
              size="sm"
              loading={confirming}
              disabled={confirming || previewing || preview === null}
              onClick={() => void confirmPurchase()}
            >
              {confirming ? t("Processing…") : t("Confirm & pay")}
            </Button>
          </>
        )
      }
    >
      {needsAction ? (
        <div className="members-drawer">
          <p className="members-lead">
            {t("Your bank requires payment verification before these seats can be activated.")}
          </p>
          {actionUrl ? (
            <div className="members-seat-notice" data-tone="warn" role="status">
              <span>{t("Complete 3D Secure verification with Stripe, then return here and select Check status.")}</span>
              <a
                className="btn btn-primary btn-sm"
                href={actionUrl}
                target="_blank"
                rel="noopener noreferrer"
              >
                {t("Complete payment verification")}
              </a>
            </div>
          ) : (
            <p className="members-field-error" role="alert">
              {t("Payment verification URL is unavailable. Check Settings → Account or try again.")}
            </p>
          )}
        </div>
      ) : (
        <div className="members-drawer">
          <div className="members-stepper">
            <div className="members-stepper-label">
              <strong>{t("Additional seats to add")}</strong>
              <span>
                {t("New total: {total} seats").replace("{total}", () => String(newTotalSeats))}
              </span>
            </div>
            <div className="members-stepper-controls">
              <Button
                variant="ghost"
                size="sm"
                disabled={confirming || delta <= 1}
                aria-label={t("Decrease seats")}
                onClick={() => setDelta((n) => Math.max(1, n - 1))}
              >
                −
              </Button>
              <span className="members-stepper-value" aria-live="polite">
                +{delta}
              </span>
              <Button
                variant="ghost"
                size="sm"
                disabled={confirming || delta >= maxDelta}
                aria-label={t("Increase seats")}
                onClick={() => setDelta((n) => Math.min(maxDelta, n + 1))}
              >
                +
              </Button>
            </div>
          </div>

          <div className="members-preview-box" aria-busy={previewing || undefined}>
            {previewing && preview === null ? (
              <p className="members-field-note">{t("Calculating prorated invoice preview…")}</p>
            ) : (
              <>
                <div className="members-preview-row">
                  <span>{t("Due today (prorated)")}</span>
                  <strong>{previewing ? t("Updating…") : (dueNow ?? "—")}</strong>
                </div>
                <div className="members-preview-row">
                  <span>{t("Pooled credits added now")}</span>
                  <strong>
                    {previewing ? t("Updating…") : proratedCredits ? `+${proratedCredits}` : "—"}
                  </strong>
                </div>
                <div className="members-preview-row members-preview-divider">
                  <span>{t("New recurring total")}</span>
                  <strong>
                    {newMonthlyTotal ? `${newMonthlyTotal}/${periodLabel}` : "—"}
                  </strong>
                </div>
                <div className="members-preview-row">
                  <span>{t("New pooled monthly credits")}</span>
                  <strong>{newMonthlyCredits ?? "—"}</strong>
                </div>
              </>
            )}
          </div>

          {error && (
            <p className="members-field-error" role="alert">
              {error}
            </p>
          )}
        </div>
      )}
    </MembersModalShell>
  );
}

export function ReduceSeatsModal({
  seatPool,
  onClose,
  onScheduled,
}: {
  seatPool: SeatPool;
  onClose: () => void;
  onScheduled: (result: SeatChangeResult) => void;
}) {
  const t = useTranslate();
  const minAddon = minimumAddonSeats(seatPool);
  const maxReducible = Math.max(minAddon, seatPool.paidAddonSeats - 1);
  const canReduce = seatPool.paidAddonSeats > minAddon;
  const [targetQty, setTargetQty] = useState(maxReducible);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const included = seatPool.includedSeats ?? 1;
  const newTotal = included + targetQty;
  const seatUnit = seatPool.seatUnitAmount ? formatUsdFromScaled(seatPool.seatUnitAmount) : null;
  const seatCredit = seatPool.seatUnitCredit ? formatCredits(seatPool.seatUnitCredit) : null;
  const periodLabel = seatPool.seatPeriod === "year" ? t("yr") : t("mo");

  const submit = async () => {
    if (!canReduce || busy) return;
    setBusy(true);
    setError(null);
    try {
      const result = await boardWrite("/api/account/billing/seats/reduce", {
        targetQuantity: targetQty,
      });
      const parsed = parseSeatChangeResult(result);
      onScheduled(parsed);
    } catch (failure) {
      const code = failure instanceof ApiError ? failure.code : null;
      if (code === "seats_in_use") {
        setError(t("Remove a member or revoke a pending invite before reducing seats below current usage."));
      } else {
        setError(sharedFailure(failure, t) ?? t("Couldn’t schedule seat reduction. Try again."));
      }
    } finally {
      setBusy(false);
    }
  };

  return (
    <MembersModalShell
      title={t("Reduce paid seats")}
      busy={busy}
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" size="sm" disabled={busy} onClick={onClose}>
            {t("Cancel")}
          </Button>
          {canReduce && (
            <Button variant="primary" size="sm" loading={busy} disabled={busy} onClick={() => void submit()}>
              {busy ? t("Scheduling…") : t("Schedule reduction")}
            </Button>
          )}
        </>
      }
    >
      <div className="members-drawer">
        {!canReduce ? (
          <div className="members-seat-notice" data-tone="warn" role="alert">
            <span>
              {t("All paid add-on seats are currently occupied ({active} active · {pending} pending). Remove a member or revoke a pending invite first.")
                .replace("{active}", () => String(seatPool.activeMembers))
                .replace("{pending}", () => String(seatPool.pendingInvites))}
            </span>
          </div>
        ) : (
          <>
            <p className="members-lead">
              {t("Reductions take effect at your next billing renewal. Current members and pooled credits stay unchanged until then.")}
            </p>
            <div className="members-stepper">
              <div className="members-stepper-label">
                <strong>{t("Add-on seats at next renewal")}</strong>
                <span>
                  {t("New total: {total} seats").replace("{total}", () => String(newTotal))}
                </span>
              </div>
              <div className="members-stepper-controls">
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={busy || targetQty <= minAddon}
                  aria-label={t("Decrease add-on seats")}
                  onClick={() => setTargetQty((n) => Math.max(minAddon, n - 1))}
                >
                  −
                </Button>
                <span className="members-stepper-value" aria-live="polite">
                  {targetQty}
                </span>
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={busy || targetQty >= maxReducible}
                  aria-label={t("Increase add-on seats")}
                  onClick={() => setTargetQty((n) => Math.min(maxReducible, n + 1))}
                >
                  +
                </Button>
              </div>
            </div>
            {seatUnit && seatCredit && (
              <p className="members-field-note">
                {t("Each removed add-on seat lowers future renewals by {price}/{period} and {credits} monthly pooled credits.")
                  .replace("{price}", () => seatUnit)
                  .replace("{period}", () => periodLabel)
                  .replace("{credits}", () => seatCredit)}
              </p>
            )}
          </>
        )}

        {error && (
          <p className="members-field-error" role="alert">
            {error}
          </p>
        )}
      </div>
    </MembersModalShell>
  );
}
