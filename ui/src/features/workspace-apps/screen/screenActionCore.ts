import { ApiError } from "../../../lib/api";
import { workspaceApps, type AppContext, type Installation, type WorkspaceRun } from "../workspaceApps";
import { isPublishToolkit, type PublishToolkit } from "../socialConnect";
import type { ActionRefusal, ActionResult, GenerationScope } from "./screenProtocol";

/**
 * CAD-1123 HP3 — what the host does for a frame's verbs. Every verb is a
 * generic host primitive: it works from the installed bundle's own
 * declarations and the board's operator session, and names no app. The
 * daemon re-proves the operator and every bound on each write, so a verb
 * here is a convenience of the board, never the authority.
 */
export interface ActionContext {
  installation: Installation;
  installId: string;
  contextId: string;
  runs: WorkspaceRun[];
  /** Select a context after its defaults were successfully saved. */
  onSavedContext?: (saved: AppContext) => void;
  /** Reload the board's data after a write. */
  onChanged: () => void | Promise<void>;
  /** The board's own translator for host-authored slot text (never frame text);
   *  absent in tests, where the English key is the answer. */
  say?: (english: string) => string;
}

export const NO: ActionRefusal = { code: "denied", text: "Only the operator can do that." };
export const refuse = (code: string, text: string): ActionResult => ({ ok: false, refusal: { code, text } });

/** CAD-1177 — invoke one declared tool alias through the host broker.
 *  The mount's action token (`MountReceipt.action_token`) is the only
 *  mount-scoped proof the host holds; it is never sent to the frame.
 *  The daemon re-proves session + install/digest + declared alias→slot +
 *  read/draft effect before any broker/provider work. */
export async function invokeTool(
  actionToken: string,
  alias: string,
  input: Record<string, unknown>,
  requestId: string,
  generationScope?: GenerationScope,
): Promise<ActionResult> {
  try {
    const out = await workspaceApps.invokeTool({
      action_token: actionToken, alias, input, request_id: requestId,
      ...(generationScope?{generation_scope:generationScope}:{}),
    });
    return { ok: true, data: out };
  } catch (error) {
    return { ok: false, refusal: plainRefusal(error) };
  }
}

/** CAD-1177 — retire a mount's action handle when the host tears the
 *  frame down or remounts. Best-effort: the daemon's consume-time
 *  supersede already refuses a stale mount, so a failed revoke only
 *  leaves a handle its own TTL/session gate still bounds. */
export async function revokeTool(actionToken: string): Promise<void> {
  try {
    await workspaceApps.revokeTool({ action_token: actionToken });
  } catch {
    // Teardown is best-effort; the daemon still refuses stale mounts.
  }
}

export const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
export const exact = (value: Record<string, unknown>, keys: string[]) => Object.keys(value).sort().join() === [...keys].sort().join();

/** A daemon refusal, as a plain line. The daemon's wording never reaches the frame. */
export function plainRefusal(error: unknown): ActionRefusal {
  if (!(error instanceof ApiError)) return { code: "failed", text: "That didn't work. Nothing was started." };
  if (error.status === 401 || error.status === 403) return NO;
  if (error.code === "draft_in_use") return { code: "draft_in_use", text: "This draft is approved or published, so it can't be discarded." };
  if (error.code === "stale_revision") return { code: "stale_revision", text: "That changed somewhere else. Reload and try again." };
  if (error.code === "draft_not_found") return { code: "draft_not_found", text: "That draft is no longer here." };
  // SOC-54: the host keeps every retained read, so the remaining refusal is a
  // profile that left Settings. `stale_source` stays mapped for an older daemon
  // that still applies the latest-fetch-only rule.
  if (error.code === "source_not_saved") return { code: "source_not_saved", text: "That profile is no longer a saved source. Re-add it in Settings." };
  if (error.code === "stale_source") return { code: "stale_source", text: "That post was fetched again since; clone it as a new post." };
  // SOC-55: a paged source scan is a snapshot. A cursor the host rejects (or
  // one whose library moved) must reach the app as its own code so it can
  // restart the scan without discarding cards it already showed.
  if (error.code === "invalid_cursor" || error.code === "stale_cursor")
    return { code: error.code, text: "The source list changed while loading. Reload it to continue." };
  const text = error.message.toLowerCase();
  if (text.includes("320 pixels")) return { code: "image_too_small", text: "Use a photo at least 320 pixels on each side." };
  if (text.includes("4:5 to 1.91:1")) return { code: "image_aspect", text: "Use a photo between 4:5 and 1.91:1." };
  if (text.includes("must be jpeg or png") || text.includes("not an intact owned jpeg or png") || text.includes("no supported image signature")) return { code: "image_type", text: "Use a JPEG or PNG photo." };
  if (text.includes("outside the custody size") || text.includes("outside the size bound") || text.includes("does not fit the custody bound")) return { code: "image_too_large", text: "That photo is too large. Use one under 2 MB." };
  if (text.includes("cannot be decoded") || text.includes("invalid or exceed the decode")) return { code: "image_unreadable", text: "That photo can't be read. Try a different one." };
  if (text.includes("price_changed")) return { code: "price_changed", text: "Something changed. Please try again." };
  if (text.includes("no default team")) return { code: "team_missing", text: "Set this app's team in Settings first." };
  if (text.includes("worker")) return { code: "team_unavailable", text: "A team member is unavailable right now." };
  if (text.includes("stale")) return { code: "stale", text: "That changed somewhere else. Reload and try again." };
  // A missing binding is a setup problem the app can name, not a bad input.
  if (text.includes("capability binding is absent")) return { code: "binding_absent", text: "Finish setting this app up in Settings first." };
  // A zero-context install is a setup state, not a failed action.
  if (text.includes("mounted active context")) return { code: "context_missing", text: "Set up this app's workspace context first, then try again." };
  if (error.status === 409) return { code: "refused", text: "Cadence couldn't do that. Nothing was started." };
  return { code: "failed", text: "That didn't work. Nothing was started." };
}

export const randomRequest = () => Array.from(crypto.getRandomValues(new Uint8Array(16)), b => b.toString(16).padStart(2, "0")).join("");

export const BOARD_LINK_PATHS: readonly string[] = ["/settings/connections"];
/** The visible target of an external link: its host plus path, which is what the confirm names. */
export const linkTarget = (href: string): string => { const url = new URL(href); return url.host + url.pathname + url.search; };

/** The owner-scoped publishing consent, exactly as the board reports it. Lines the board cannot
 *  prove — an older board without the endpoint, a refusal, a malformed answer — are unavailable,
 *  never "none": the app must be able to tell "no consent" from "unknown". `not_ready` names the
 *  visible accounts whose provider connection has not resolved yet; they have no consent row and
 *  the host offers no consent card for them. */
export type ConsentState = "allowed" | "none";
export interface ConsentStatus {
  available: boolean;
  consents: { destination_id: string; toolkit: PublishToolkit; state: ConsentState }[];
  not_ready: string[];
}
export const CONSENT_UNAVAILABLE: ConsentStatus = { available: false, consents: [], not_ready: [] };
export const CONSENT_DESTINATION = /^[A-Za-z0-9_.-]{1,128}$/;
export const CONSENT_ROWS_MAX = 100;

export function readConsentStatus(value: unknown): ConsentStatus | null {
  if (!isObject(value) || typeof value.available !== "boolean") return null;
  if (!value.available) return CONSENT_UNAVAILABLE;
  if (!Array.isArray(value.consents) || value.consents.length > CONSENT_ROWS_MAX) return null;
  const consents: ConsentStatus["consents"] = [];
  const seenDestinations = new Set<string>();
  for (const row of value.consents) {
    if (!isObject(row) || typeof row.destination_id !== "string" || !CONSENT_DESTINATION.test(row.destination_id) ||
        seenDestinations.has(row.destination_id) ||
        !isPublishToolkit(row.toolkit) || (row.state !== "allowed" && row.state !== "none")) return null;
    seenDestinations.add(row.destination_id);
    consents.push({ destination_id: row.destination_id, toolkit: row.toolkit, state: row.state });
  }
  // Only an ABSENT field is an old host's default; an explicit null or any other shape is
  // malformed authority and makes the whole answer unknown.
  const rawNotReady = "not_ready" in value ? value.not_ready : [];
  if (!Array.isArray(rawNotReady) || rawNotReady.length > CONSENT_ROWS_MAX) return null;
  const notReady: string[] = [];
  for (const id of rawNotReady) {
    if (typeof id !== "string" || !CONSENT_DESTINATION.test(id) || notReady.includes(id)) return null;
    notReady.push(id);
  }
  // A row and its not-ready marker are mutually exclusive; both at once is malformed authority.
  if (notReady.some(id => consents.some(row => row.destination_id === id))) return null;
  return { available: true, consents, not_ready: notReady };
}

/** The board's consent read, or unknown. Never throws: a missing capability degrades to the
 *  legacy post-connect page instead of failing a connect. */
export async function readConsent(installId: string, signal?: AbortSignal): Promise<ConsentStatus> {
  try { return readConsentStatus(await workspaceApps.consentStatus(installId, signal)) ?? CONSENT_UNAVAILABLE; }
  catch { return CONSENT_UNAVAILABLE; }
}
