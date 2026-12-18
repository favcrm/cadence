import { ApiError } from "../../../lib/api";
import { routePath } from "../../../lib/router";
import type { ConnectionProvider } from "../../../lib/types";
import { isAssetPinningProvider } from "../ConnectionAssetPicker";

/**
 * CAD-1013 safe enrollment errors. A provider/daemon refusal can carry
 * raw downstream text that echoes the credential the operator just
 * typed (SMTP host/password in a TLS or auth error). The UI never
 * renders `ApiError.message` on this path — it renders a stable, typed
 * `code` mapped to a safe reason + recovery, and falls back to a
 * generic message when the code is absent or unknown. New typed codes
 * land here as the backend (CAD-1014) supplies them; anything else is
 * deliberately non-specific.
 */
// UI-owned copy: kept as English keys, translated at render (never stored translated).
export const UI_CUSTODY_UNPROTECTED = "The daemon cannot isolate this credential from agents using the same system account, so it refused to store it — nothing was stored. To save it anyway, tick the storage-consent box below, then retry — it is never pre-selected.";
export const UI_ENROLL_UNCERTAIN = "Could not confirm the connection was added. Check your connections before retrying.";

export const ENROLL_ERROR: Record<string, string> = {
  // The only stable code the daemon actually emits on this path
  // (platform_rpc enroll): custody_unprotected. It can truthfully say
  // nothing was stored — the daemon refused before custody took the
  // credential. Invented codes for non-emitted paths would only mask a
  // future fix under a false specific; the generic fallback below is the
  // honest answer until the backend emits a real code.
  custody_unprotected: UI_CUSTODY_UNPROTECTED,
};

/**
 * CAD-1013: the scopes an SMTP sender must enroll — exactly the reviewed
 * send-capability scopes on the provider descriptor, never the union of
 * every provider permission. Falls back to the reviewed-union hint only
 * when no send capability is declared (kept narrow, still reviewed).
 */
export function smtpRequiredScopes(provider: ConnectionProvider | null): string[] {
  const caps = provider?.descriptor?.capabilities ?? [];
  // Only the reviewed send-capability scopes — a provider that declares
  // none cannot express an SMTP enrollment, so return empty rather than
  // falling back to the union of every permission it happens to list.
  const seen = new Set<string>();
  for (const cap of caps) {
    if (cap.effect === "send") for (const scope of cap.scopes ?? []) seen.add(scope);
  }
  return [...seen].sort();
}

export function enrollErrorMessage(e: unknown): string {
  const err = e instanceof ApiError ? e : null;
  const code = err?.code;
  if (code !== undefined && code in ENROLL_ERROR) return ENROLL_ERROR[code];
  // Unknown or absent code: never surface the raw downstream text — it
  // can echo the credential. The network outcome may be uncertain (the
  // daemon can commit before a lost response), so do not claim 'nothing
  // was saved' — ask the operator to confirm before retrying instead.
  return UI_ENROLL_UNCERTAIN;
}

/** The add/setup/detail routes under the connections section. */
export function connectionsIndexHref(): string {
  return routePath({ screen: "settings", section: "connections" });
}
export function connectionAddHref(): string {
  return routePath({ screen: "settings", section: "connections", page: { kind: "add" } });
}
export function connectionAddProviderHref(provider: string): string {
  return routePath({
    screen: "settings",
    section: "connections",
    page: { kind: "addProvider", provider },
  });
}
export function connectionDetailHref(id: string): string {
  return routePath({
    screen: "settings",
    section: "connections",
    page: { kind: "detail", id },
  });
}

export const emptyGate = {
  data: null,
  status: "loading" as const,
  error: null,
  asOf: null,
  inFlight: false,
};

export function connectionDisconnectHint(provider: string): string {
  if (provider === "google_search_console") return "Removes grants and default property.";
  if (isAssetPinningProvider(provider)) return "Removes grants and pinned account.";
  return "Removes workspace grants.";
}
