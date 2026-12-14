import { sessionHeaders } from "../../lib/sessionKey";

export const UPGRADE_SURFACES = [
  "sidebar",
  "mobile_header",
  "mobile_drawer",
  "home_nudge",
  "turnbar_402",
  "account_menu",
  "billing_page",
  "email",
  "unknown",
] as const;

export type UpgradeSurface = (typeof UPGRADE_SURFACES)[number];

const SURFACE_SET = new Set<string>(UPGRADE_SURFACES);

/** Build the deep-link href to open subscription plans with source attribution. */
export function upgradeHref(surface: UpgradeSurface): string {
  return `/settings/account?open=plans&src=${surface}`;
}

/** Validate a query-string `src` parameter against known upgrade surfaces. */
export function parseUpgradeSurface(raw: string | null): UpgradeSurface | null {
  return raw && SURFACE_SET.has(raw) ? (raw as UpgradeSurface) : null;
}

/**
 * Emit a fire-and-forget conversion funnel telemetry event to the tenant board
 * worker. Never throws or blocks navigation if offline or on an older worker.
 */
export function trackUpgradeEvent(
  event: "upgrade_cta_clicked" | "plans_modal_opened",
  surface: UpgradeSurface,
): void {
  try {
    if (typeof fetch !== "function") return;
    void fetch("/api/account/billing/events", {
      method: "POST",
      credentials: "same-origin",
      keepalive: true,
      headers: {
        ...sessionHeaders(),
        "Content-Type": "application/json",
        "X-Cadence-Board": "1",
      },
      body: JSON.stringify({ event, surface }),
    }).catch(() => {});
  } catch {
    // Telemetry is best-effort and must never interfere with billing navigation.
  }
}
