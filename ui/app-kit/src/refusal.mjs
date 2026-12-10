/**
 * Refusal codes are the contract; text is for the person reading the screen.
 * A reply that is neither `ok` nor a well-formed `{code, text}` refusal is a
 * protocol error, never a guessed status.
 */
export const REFUSAL_STATUS = Object.freeze({
  invalid: 400,
  refused: 400,
  cancelled: 400,
  unauthorized: 401,
  auth_expired: 401,
  forbidden: 403,
  owner_required: 403,
  scope_missing: 403,
  not_found: 404,
  missing: 404,
  stale_revision: 409,
  conflict: 409,
  confirmation_required: 409,
  confirmation_invalid: 409,
  quote_changed: 409,
  grant_changed: 409,
  needs_review: 409,
  uncertain: 409,
  unavailable: 503,
  timeout: 504,
});

export const MCP_REFUSAL_KINDS = Object.freeze([
  "auth_expired",
  "needs_review",
  "scope_missing",
  "owner_required",
]);

const MCP_REFUSAL_KIND_SET = new Set(MCP_REFUSAL_KINDS);
const MOUNT_ACCESS_REVOKED_MESSAGE = "This app's access is no longer available.";

const CODE = /^[a-z][a-z0-9_]{0,63}$/;
const MAX_TEXT = 2000;

export class ScreenRefusalError extends Error {
  constructor(refusal, statuses = REFUSAL_STATUS) {
    const code = typeof refusal?.code === "string" ? refusal.code : "invalid";
    const text = typeof refusal?.text === "string" ? refusal.text : "";
    super(text || code);
    this.name = "ScreenRefusalError";
    this.code = CODE.test(code) ? code : "invalid";
    this.text = text;
    this.status = statuses[this.code] ?? 400;
  }
}

/** The port is closed: a refused mount, a torn-down identity, or a closed
 *  action channel. `code: "gone"` is the child-side counterpart of the host's
 *  refusal vocabulary; the app maps it to "reload the app", never to a retry. */
export class ScreenClosedError extends Error {
  constructor(message = "the screen bridge is closed") {
    super(message);
    this.name = "ScreenClosedError";
    this.code = "gone";
    this.status = 410;
  }
}

export class ScreenTimeoutError extends Error {
  constructor(id, timeoutMs) {
    super(`no reply for ${id} within ${timeoutMs}ms`);
    this.name = "ScreenTimeoutError";
    this.code = "timeout";
    this.status = 504;
    this.id = id;
  }
}

/** Structured application-level bridge error carrying HTTP-aligned status and
 *  optional refusal code without coupling `app-kit` to any UI package. */
export class ScreenBridgeError extends Error {
  constructor(message, status = 502, options = {}) {
    super(message);
    this.name = "ScreenBridgeError";
    this.status = status;
    this.code = typeof options?.code === "string" ? options.code : undefined;
  }
}

/** A refusal record the host sent, or `null` when the shape is malformed. */
export function readRefusal(value) {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  if (typeof value.code !== "string" || !CODE.test(value.code)) return null;
  if (typeof value.text !== "string" || value.text.length > MAX_TEXT) return null;
  return { code: value.code, text: value.text };
}

/**
 * Normalize structured non-fatal external MCP refusals (`auth_expired`,
 * `needs_review`, `scope_missing`, `owner_required`) for screen UI handling.
 * Fatal host mount revocations (`"This app's access is no longer available."`)
 * and unrelated bridge errors return `null`.
 */
export function classifyMcpRefusal(error) {
  if (!error || typeof error !== "object") return null;
  if (error.message === MOUNT_ACCESS_REVOKED_MESSAGE || error.text === MOUNT_ACCESS_REVOKED_MESSAGE) {
    return null;
  }
  const code = typeof error.code === "string" ? error.code : null;
  if (!code || !MCP_REFUSAL_KIND_SET.has(code)) return null;
  const status = typeof error.status === "number" ? error.status : (REFUSAL_STATUS[code] ?? 400);
  const text = typeof error.text === "string"
    ? error.text
    : (typeof error.message === "string" ? error.message : code);
  return Object.freeze({ kind: code, code, status, text });
}

export function isNonFatalMcpRefusal(error) {
  return classifyMcpRefusal(error) !== null;
}
