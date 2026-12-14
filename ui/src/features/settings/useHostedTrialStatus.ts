import { useEffect, useState } from "react";
import { privateFetch, privateReadsAllowed, withPrivateOperation } from "../../lib/privateSession";
import { sessionHeaders } from "../../lib/sessionKey";
import { parseHostedBilling, resolveUsageSummary, type HostedBillingSnapshot } from "./accountDisplay";
import { offersBilling, type SettingsMeta } from "./settingsNav";

const DAY_MS = 86_400_000;
const DEFER_FETCH_MS = 1200;

export interface TrialBannerState {
  usedPercent: number;
  daysLeft: number | null;
  exhausted: boolean;
  urgent: boolean;
  tokensUsed: number;
  tokenCap: number;
}

/** Derive compact trial status from a hosted billing snapshot, or null when not on a free trial. */
export function deriveHostedTrialStatus(
  snapshot: HostedBillingSnapshot,
  nowMs = Date.now(),
): TrialBannerState | null {
  if (!snapshot.canManage || !snapshot.account) return null;
  const { account, offer } = snapshot;
  if (account.plan?.status === "active" || account.plan?.status === "past_due") return null;

  const summary = resolveUsageSummary(account, offer);
  const trial = account.trial;
  if ((!trial || (trial.status !== "active" && trial.status !== "expired")) && summary.mode !== "trial") {
    return null;
  }

  const tokensUsed = trial?.tokensUsed ?? 0;
  const tokenCap = trial?.tokenCap ?? 0;
  const tokenPct = tokenCap > 0 ? Math.min(100, Math.round((tokensUsed * 100) / tokenCap)) : 0;
  const usedPercent = Math.min(100, Math.max(0, Math.max(summary.cycle?.usedPercent ?? 0, tokenPct)));

  let daysLeft: number | null = null;
  if (trial?.deadlineAt) {
    const deadlineMs = Date.parse(trial.deadlineAt);
    if (Number.isFinite(deadlineMs) && deadlineMs > 0) {
      daysLeft = Math.max(0, Math.ceil((deadlineMs - nowMs) / DAY_MS));
    }
  }

  const exhausted =
    trial?.status === "expired" || summary.mode === "depleted" || usedPercent >= 100;
  const urgent = exhausted || usedPercent >= 75 || (daysLeft !== null && daysLeft <= 3);

  return {
    usedPercent,
    daysLeft,
    exhausted,
    urgent,
    tokensUsed,
    tokenCap,
  };
}

/** Lazily loads owner trial status after initial board paint so Home boot stays uncontested. */
export function useHostedTrialStatus(
  meta: SettingsMeta,
  refreshKey = 0,
): TrialBannerState | null {
  const enabled = offersBilling(meta);
  const [status, setStatus] = useState<TrialBannerState | null>(null);

  useEffect(() => {
    if (!enabled || !privateReadsAllowed()) {
      setStatus(null);
      return;
    }

    let cancelled = false;
    const abort = new AbortController();
    const timer = window.setTimeout(() => {
      if (cancelled || !privateReadsAllowed()) return;
      void withPrivateOperation(async (op) => {
        const res = await privateFetch("/api/account/billing", { headers: sessionHeaders() }, op);
        op.assertCurrent();
        if (!res.ok) return;
        const payload: unknown = await res.json();
        op.assertCurrent();
        const parsed = parseHostedBilling(payload);
        if (!parsed || cancelled) return;
        setStatus(deriveHostedTrialStatus(parsed));
      }, abort.signal).catch(() => {
        // Non-blocking status surface: fail quietly on network/abort errors.
      });
    }, DEFER_FETCH_MS);

    return () => {
      cancelled = true;
      window.clearTimeout(timer);
      abort.abort();
    };
  }, [enabled, refreshKey]);

  return status;
}
