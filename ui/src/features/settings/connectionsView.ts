import type {
  Connection,
  ConnectionProvider,
  HostedAccount,
  HostedProvider,
  HostedTool,
} from "../../lib/types";
import { isLocalOutbox } from "../../lib/connections";
import { fmtTime } from "../../lib/fmt";

/**
 * The Settings Connections page's view of provider connections
 * (CAD-585) — the adapters between the `/api/connection-providers` and
 * `/api/connections` rows and what the page and the app pickers need,
 * kept pure so the rules are unit-tested in plain node
 * (tests/connections.test.ts).
 *
 * Every helper reads metadata only: rows never carry secret bytes, and
 * nothing here stores a token.
 */

/** Is this connection usable — registered, described or backed by a qualified
 *  connected read, and in custody? */
export function isAvailable(row: Connection): boolean {
  const described =
    row.status.descriptor_available === true || row.read?.qualified === true;
  return (
    row.status.adapter_registered === true &&
    described &&
    row.status.custody_available === true
  );
}

/** Can the operator rotate or revoke it — only enrolled credentials. */
export function canManage(row: Pick<Connection, "kind">): boolean {
  return row.kind === "enrolled";
}

/** The deployment pin in plain words — a declaration, never a probe. */
export function pinWord(status: Pick<Connection["status"], "manifest_status">): string {
  switch (status.manifest_status) {
    case "matched":
      return "reviewed contract matches the deployment";
    case "approved":
      return "approved for this board";
    case "missing":
      return "deployment has no reported contract to compare";
    default:
      return "deployment differs from the reviewed contract";
  }
}

/**
 * Can apps actually use this account? The same rule the daemon applies when it
 * binds one, so a row never looks healthy while apps are refused. A hosted board
 * reports its own email accounts as `approved`, which is its form of matched.
 */
export function connectionNeedsAttention(row: Connection): boolean {
  if (row.kind !== "enrolled") return false;
  if (!isAvailable(row)) return true;
  if (row.read?.qualified === true) return false;
  const status: string | undefined = row.status.manifest_status;
  return status !== "matched" && status !== "approved";
}

export function connectionsNeedingAttention(rows: readonly Connection[]): number {
  return rows.filter(connectionNeedsAttention).length;
}

/** The connection's readiness in one plain line. */
export function readinessText(row: Connection): string {
  if (isLocalOutbox(row)) return "Built-in — always present, no credential to manage.";
  if (!row.status.adapter_registered) return "Provider is not registered on this daemon.";
  if (row.kind === "enrolled" && !row.status.custody_available)
    return "Credential is missing from custody.";
  if (row.read?.qualified === true)
    return `Connected — ${row.read.slug} read is available.`;
  if (!row.status.descriptor_available)
    return "Provider has no reviewed descriptor — unavailable.";
  return pinWord(row.status);
}

/** The provider's capabilities in plain words — "blog.publish, social.post". */
export function capabilityWords(provider: ConnectionProvider): string | null {
  const caps = provider.descriptor?.capabilities ?? [];
  if (caps.length === 0) return null;
  return caps.map((c) => c.id).join(", ");
}

/** One connection's provider capabilities, or null when unknown. */
export function connectionCapabilities(
  providers: ConnectionProvider[],
  providerName: string,
): string | null {
  const found = providers.find((p) => p.provider === providerName);
  if (!found) return null;
  return capabilityWords(found) ?? (found.read?.qualified === true ? found.read.slug : null);
}

/** Can this provider enroll a token — one shape the wizard offers. */
export function acceptsToken(provider: ConnectionProvider): boolean {
  return (provider.descriptor?.enrollment_shapes ?? []).includes("token");
}

/** Can this provider enroll a typed SMTP sender (CAD-785). */
export function acceptsSmtp(provider: ConnectionProvider): boolean {
  return (provider.descriptor?.enrollment_shapes ?? []).includes("smtp");
}

/**
 * Can this provider connect through the deployment's hosted sign-in
 * (CAD-1839)? That flow is started by the tenant worker, which owns the
 * credential and the OAuth state — the board only opens the returned URL.
 * Host mode declares no hosted providers.
 */
export function acceptsHosted(provider: ConnectionProvider): boolean {
  return (provider.descriptor?.enrollment_shapes ?? []).includes("hosted");
}

/** The wizard's enrollment shapes for one provider, in stable order. */
export function enrollmentShapes(provider: ConnectionProvider): string[] {
  const shapes = provider.descriptor?.enrollment_shapes ?? [];
  return shapes.filter((s) => s === "token" || s === "smtp");
}

/**
 * Is this connection an SMTP sender? Decided from the daemon's shape
 * flag; `smtp` presence is only the fallback for an older daemon.
 */
export function isSmtpSender(row: Connection): boolean {
  return row.smtp_sender === true || (row.smtp ?? null) !== null;
}

/** An SMTP sender whose settings the daemon could not project. */
export function smtpUnreadable(row: Connection): boolean {
  return isSmtpSender(row) && (row.smtp ?? null) === null;
}

/** Plain-language reason and fix for an unreadable SMTP sender. */
export function smtpErrorMessage(row: Connection): string | null {
  if (!smtpUnreadable(row)) return null;
  if (row.smtp_error === "withheld_leak") {
    return "Settings are hidden: your password shares characters with the host, username or sender. Rotate it and choose a different password or app password.";
  }
  return "Settings can't be read. Rotate it to re-enter them.";
}

/** One enrolled SMTP sender in plain words — transport and verified sender, never the secret. */
export function smtpSummary(row: Connection): string | null {
  const smtp = row.smtp ?? null;
  if (!smtp) return null;
  const mode = smtp.tls_mode === "implicit" ? "implicit TLS" : "STARTTLS";
  const name = smtp.sender_name ? `"${smtp.sender_name}" ` : "";
  return `${smtp.host}:${smtp.port} · ${mode} · ${name}<${smtp.sender}> · login ${smtp.username}`;
}

/**
 * Mirrors the daemon's `validate_port_tls` (src/platform/smtp.rs):
 * a public host submits on exactly (465, implicit) or (587, starttls);
 * the isolated-test host `localhost` may bind any port — the rig uses
 * ephemeral loopback ports — but the TLS mode stays mandatory either
 * way. There is no plaintext mode on any host or port.
 */
export function smtpPortTlsError(host: string, port: string, tlsMode: string): string | null {
  if (tlsMode !== "implicit" && tlsMode !== "starttls") {
    return "SMTP submission requires implicit TLS or mandatory STARTTLS.";
  }
  if (!/^\d+$/.test(port)) {
    return "SMTP port is a number between 1 and 65535.";
  }
  const n = Number(port);
  if (n < 1 || n > 65535) {
    return "SMTP port is a number between 1 and 65535.";
  }
  const normalized = host.endsWith(".") ? host.slice(0, -1) : host;
  if (normalized === "localhost") return null;
  if ((n === 465 && tlsMode === "implicit") || (n === 587 && tlsMode === "starttls")) return null;
  return "Port 465 pairs with implicit TLS; port 587 pairs with STARTTLS.";
}

/** The wizard's scope hint: the union of the reviewed capability scopes. */
export function scopeHint(provider: ConnectionProvider): string[] {
  const seen = new Set<string>();
  for (const cap of provider.descriptor?.capabilities ?? []) {
    for (const scope of cap.scopes ?? []) seen.add(scope);
  }
  return [...seen].sort();
}

// CAD-1166 — mockup C grouping. Group identity is the canonical
// provider name; the label is presentation only.
export interface ServiceGroup {
  provider: string;
  label: string;
  info: ConnectionProvider | null;
  builtin: boolean;
  connections: Connection[];
}

// CAD-2428 — hosted platform accounts. `hosted` is an additive, untrusted wire
// field: every reader below narrows it strictly and treats a malformed value as
// absent, so an older platform (or a bad payload) renders exactly as before.

function isRecord(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === "object" && !Array.isArray(v);
}

function nonEmpty(v: unknown): v is string {
  return typeof v === "string" && v.trim() !== "";
}

function timeOrNull(v: unknown): number | null {
  return typeof v === "number" && Number.isFinite(v) && v > 0 ? v : null;
}

/** Valid tools only: an entry with an unknown effect is dropped, never shown as safe. */
function narrowTools(v: unknown): HostedTool[] | null {
  if (v === undefined) return [];
  if (!Array.isArray(v)) return null;
  const out: HostedTool[] = [];
  for (const item of v) {
    if (!isRecord(item) || !nonEmpty(item.slug)) continue;
    const effect = item.effect;
    if (effect !== "read" && effect !== "draft" && effect !== "send") continue;
    out.push({ slug: item.slug, label: nonEmpty(item.label) ? item.label : item.slug, effect });
  }
  return out;
}

/** The narrowed `hosted` of an enrolled connection row, or null (absent or malformed). */
export function hostedAccount(row: Pick<Connection, "hosted">): HostedAccount | null {
  const h = row.hosted;
  if (!isRecord(h) || !nonEmpty(h.label)) return null;
  if (h.visibility !== "personal" && h.visibility !== "shared") return null;
  const tools = narrowTools(h.tools);
  if (tools === null) return null;
  return {
    label: h.label,
    visibility: h.visibility,
    connectedByYou: h.connected_by_you === true,
    connectedAt: timeOrNull(h.connected_at),
    lastUsedAt: timeOrNull(h.last_used_at),
    canChangeVisibility: h.can_change_visibility === true,
    tools,
    defaultTarget: nonEmpty(h.default_target) ? h.default_target.trim() : null,
  };
}

/** The narrowed `hosted` of a provider row, or null (absent or malformed). */
export function hostedProvider(provider: Pick<ConnectionProvider, "hosted"> | null): HostedProvider | null {
  const h = provider?.hosted;
  if (!isRecord(h) || !nonEmpty(h.label)) return null;
  const tools = narrowTools(h.tools);
  return tools === null ? null : { label: h.label, tools };
}

/** The Personal / Shared badge text for a hosted account. */
export function visibilityBadge(h: Pick<HostedAccount, "visibility">): string {
  return h.visibility === "shared" ? "Shared" : "Personal";
}

/** The visibility that groups a row: the hosted account's, else the board policy's. */
export function rowVisibility(row: Connection): "personal" | "shared" {
  return hostedAccount(row)?.visibility ?? (row.policy?.visibility === "personal" ? "personal" : "shared");
}

/** A provider's service name: the hosted toolkit label, else the provider's. */
export function providerServiceLabel(provider: ConnectionProvider): string {
  return hostedProvider(provider)?.label ?? serviceLabel(provider.provider);
}

/** The account line for a hosted row: "Gmail · chris@example.com", or just the label
 *  when the account identity is not known (the platform then sends the label). */
export function hostedAccountLine(row: Connection, h: HostedAccount): string {
  return row.account === h.label || row.account.trim() === "" ? h.label : `${h.label} · ${row.account}`;
}

/** Draft and send tools always wait for the owner's approval. */
export function toolAsksFirst(tool: Pick<HostedTool, "effect">): boolean {
  return tool.effect !== "read";
}

/** One line for the Add page: "3 tools: 2 read, 1 asks you first". `tr` translates the
 *  English templates (identity by default). */
export function toolsSummary(
  tools: readonly HostedTool[],
  tr: (text: string) => string = (text) => text,
): string | null {
  if (tools.length === 0) return null;
  const ask = tools.filter(toolAsksFirst).length;
  const read = tools.length - ask;
  const parts: string[] = [];
  if (read > 0) parts.push(tr("{n} read").replace("{n}", String(read)));
  if (ask > 0) parts.push(tr("{n} ask you first").replace("{n}", String(ask)));
  return parts.join(" · ");
}

/**
 * Does the board-local "Who can use this account" panel apply? Its Personal switch
 * revokes the shared credential first, which for a hosted platform account would
 * disconnect it — so it is never offered for an account that carries `hosted`.
 */
export function showsPolicyPanel(
  row: Connection,
  hostedBoard: boolean,
): boolean {
  return canManage(row) && !hostedBoard && hostedAccount(row) === null;
}

/** Epoch milliseconds as the shared `17 Sep 18:27` text. */
export function hostedTime(ms: number): string {
  return fmtTime(new Date(ms).toISOString());
}

export type HostedReturn = { outcome: "connected" | "failed" | "cancelled"; toolkit: string };

/** The `?aos_connect=…&toolkit=…` a hosted connect returns with. Anything else is not ours. */
export function hostedReturn(search: string): HostedReturn | null {
  const query = new URLSearchParams(search);
  const outcome = query.get("aos_connect");
  const toolkit = query.get("toolkit");
  if (outcome === "cancelled" && toolkit === "googlecalendar") return { outcome, toolkit };
  if (outcome !== "connected" && outcome !== "failed") return null;
  return toolkit !== null && /^[a-z0-9][a-z0-9_-]{0,63}$/.test(toolkit) ? { outcome, toolkit } : null;
}

/** The row a connected return refers to: that toolkit's hosted account, newest first. */
export function returnedRow(rows: readonly Connection[], toolkit: string): Connection | null {
  let best: Connection | null = null;
  let bestAt = -1;
  for (const row of rows) {
    const h = hostedAccount(row);
    if (row.provider !== toolkit || h === null) continue;
    const at = h.connectedAt ?? 0;
    if (at > bestAt) {
      best = row;
      bestAt = at;
    }
  }
  return best;
}

/** The banner line: "Gmail connected · chris@example.com · Personal to you". The return URL is a
 *  report from another origin, not evidence, so "connected" is only said once the account list
 *  shows the account; until then the line is neutral. */
export function connectedBannerText(
  label: string,
  row: Connection | null,
  tr: (text: string) => string = (text) => text,
): string {
  const h = row === null ? null : hostedAccount(row);
  if (row === null || h === null) {
    return tr("{label} sign-in finished — check your accounts below").replace("{label}", label);
  }
  const parts = [tr("{label} connected").replace("{label}", label)];
  if (row.account !== h.label && row.account.trim() !== "") parts.push(row.account);
  parts.push(tr(h.visibility === "shared" ? "Shared with company" : "Personal to you"));
  return parts.join(" · ");
}

/** A visibility change is confirmed only by exactly `{ok:true, visibility:<asked>}`. */
export function visibilityConfirmed(reply: unknown, asked: "personal" | "shared"): boolean {
  return isRecord(reply) && reply.ok === true && reply.visibility === asked;
}

export function serviceLabel(providerName: string): string {
  if (providerName === "smtp") return "Email (SMTP)";
  if (providerName === "agenticos" || providerName === "agenticos_external")
    return "AgenticOS";
  if (providerName === "local") return "Local outbox";
  if (providerName === "custom_mcp") return "Custom MCP";
  if (providerName === "linkedin") return "LinkedIn";
  return providerName;
}

export function serviceGroups(
  providers: ConnectionProvider[],
  connections: Connection[],
): ServiceGroup[] {
  const registered = new Map(providers.map((p) => [p.provider, p]));
  const sorted = [...connections].sort(
    (a, b) => a.account.localeCompare(b.account) || a.id.localeCompare(b.id),
  );
  const groups = new Map<string, ServiceGroup>();
  const groupFor = (name: string): ServiceGroup => {
    const known = groups.get(name);
    if (known) return known;
    const info = registered.get(name) ?? null;
    const g: ServiceGroup = {
      provider: name,
      label: hostedProvider(info)?.label ?? serviceLabel(name),
      info,
      builtin: false,
      connections: [],
    };
    groups.set(name, g);
    return g;
  };
  for (const row of sorted) groupFor(row.provider).connections.push(row);
  for (const p of providers) groupFor(p.provider);
  const out = [...groups.values()];
  for (const g of out) {
    g.builtin =
      (g.info === null || enrollmentShapes(g.info).length === 0) &&
      g.connections.length > 0 &&
      g.connections.every((c) => c.kind === "builtin");
  }
  out.sort(
    (a, b) =>
      Number(a.provider === "local") - Number(b.provider === "local") ||
      a.provider.localeCompare(b.provider),
  );
  return out;
}

// Why a provider cannot enroll, when it cannot.
export function enrollmentSupport(provider: ConnectionProvider | null): {
  shapes: string[];
  reason: string;
} {
  if (provider === null) {
    return {
      shapes: [],
      reason:
        "This provider's metadata could not be loaded — refresh services before assuming it was removed.",
    };
  }
  if (!provider.descriptor_available || provider.descriptor === null) {
    return {
      shapes: [],
      reason: "This provider has no reviewed descriptor — enrollment is unavailable.",
    };
  }
  const shapes = enrollmentShapes(provider);
  // CAD-1839: the deployment's hosted sign-in is its own setup path, not
  // a wizard shape — but it is still a reviewed enrollment this page can
  // offer, so it counts as support without joining the token/SMTP list.
  if (acceptsHosted(provider)) shapes.push("hosted");
  if (shapes.length === 0) {
    return {
      shapes,
      reason: "This provider declares no reviewed enrollment — there is nothing to set up.",
    };
  }
  return { shapes, reason: "" };
}

// CAD-1166: a provider offers the approved SMTP no-send login check only
// when its trusted `verification_support` metadata advertises the
// reviewed `smtp-login-no-send-v1` operation as supported (CAD-1065/
// CAD-1085 own that contract). Support is never inferred from the
// provider name, descriptor shape or a local configuration read — a
// missing, unknown or refused declaration stays unavailable with a
// fixed safe reason, never the raw reason_code.
export function verificationSupport(provider: ConnectionProvider | null): {
  supported: boolean;
  reason: string;
} {
  const vs = provider?.verification_support;
  if (
    provider !== null &&
    vs !== null &&
    typeof vs === "object" &&
    vs.operation === "smtp-login-no-send-v1" &&
    vs.supported === true
  ) {
    return { supported: true, reason: "" };
  }
  if (vs !== null && typeof vs === "object" && typeof vs.reason_code === "string") {
    const byReason: Record<string, string> = {
      unsupported_provider:
        "Remote login verification is not offered for this service — only reviewed SMTP senders can be tested.",
      unsupported_deployment:
        "Remote login verification is not offered for this deployment — it is unavailable on a hosted relay or image-composed workspace.",
      unsupported_custody:
        "Remote login verification is not offered for how this credential is stored — the credential's custody mode cannot be verified.",
      unavailable:
        "Remote login verification is not available on this daemon yet — the service's verification metadata could not be trusted.",
    };
    return {
      supported: false,
      reason: byReason[vs.reason_code] ??
        "Remote login verification is not offered for this service.",
    };
  }
  return {
    supported: false,
    reason:
      "Remote login verification is not available on this daemon yet — no reviewed verification operation is offered for this service.",
  };
}

// CAD-1065/CAD-1085: the closed failure code → a fixed, actionable,
// secret-free line. Raw provider/credential/tool/request text and
// diagnostic fragments never reach the result — only the reviewed
// mapping below is rendered.
const VERIFY_FAILURE_TEXT: Record<string, string> = {
  unsupported_provider:
    "This connection's service cannot be verified remotely — only reviewed SMTP senders support the login test.",
  unsupported_deployment:
    "This connection's deployment cannot be verified remotely — the login test is unavailable on a hosted relay or image-composed workspace.",
  unsupported_custody:
    "This credential's storage cannot be verified remotely — rotate it or check how the credential is stored.",
  stale_connection:
    "This connection changed since the check started — refresh it and test again.",
  configuration_unavailable:
    "This connection's saved configuration can't be read — fix the saved configuration or update credentials, then test again.",
  custody_unavailable:
    "This connection's credential is unavailable in custody — fix the credential storage or update credentials, then test again.",
  busy: "The verification service is busy — wait a moment and try the test again.",
  dns_failed:
    "The server address could not be resolved — check the server details and try the test again.",
  destination_refused:
    "The server refused the connection — check the server address and port, then test again.",
  connect_failed:
    "The server could not be reached — check the server details and network, then test again.",
  tls_failed:
    "The secure connection could not be established — check the security settings (port 465 / implicit TLS, or 587 / STARTTLS), then test again.",
  auth_failed:
    "The login was refused — check the username and password and update credentials, then test again.",
  timeout: "The check timed out — try the test again.",
  quit_failed:
    "The login did not complete cleanly — the connection could not be fully verified. Try the test again.",
  verification_failed:
    "The connection could not be verified — an unexpected error stopped the check. Try the test again.",
};

const VERIFY_FAILURE_CODES = new Set([
  "unsupported_provider", "unsupported_deployment", "unsupported_custody",
  "stale_connection", "configuration_unavailable", "custody_unavailable",
  "busy", "dns_failed", "destination_refused", "connect_failed", "tls_failed",
  "auth_failed", "timeout", "quit_failed", "verification_failed",
]);
const VERIFY_FAILURE_STEPS = new Set([
  "admission", "configuration", "dns", "connect", "tls", "auth", "quit",
]);
const VERIFY_STATUSES = new Set(["success", "failed", "unsupported", "stale"]);

// A canonical registration digest: `sha256:` + 64 lowercase hex, or null.
function canonicalDigest(v: unknown): v is string {
  return v === null || (typeof v === "string" && /^sha256:[0-9a-f]{64}$/.test(v));
}
// A valid credential revision: a positive integer, or null.
function positiveRevision(v: unknown): v is number {
  return v === null || (typeof v === "number" && Number.isInteger(v) && v > 0);
}
// A valid UTC RFC3339 timestamp — strict shape plus a parseable instant.
function validTimestamp(v: unknown): v is string {
  return (
    typeof v === "string" &&
    /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?Z$/.test(v) &&
    Number.isFinite(Date.parse(v))
  );
}

export interface VerificationOutcome {
  ok: boolean;
  stale: boolean;
  text: string;
  checkedAt: string | null;
}

/**
 * Validate a raw `POST /api/connections/<id>/test` body against the
 * closed CAD-1065 receipt schema and the identity it was requested for.
 * Anything that is not exactly the reviewed receipt — a partial/unknown
 * shape, a closed-enum violation, an email/delivery/sender/execution
 * flag that is not exactly `false`, or a receipt for a different
 * connection — returns null so a malformed response can never become a
 * shown success. A `stale` receipt carries the SERVER-current
 * revision/digest (which legitimately differs from the request), so the
 * tuple check is relaxed only for its own id and the text is a fixed
 * refresh-and-test-again line — the stale receipt never becomes
 * replacement-current evidence.
 */
export function verificationResult(
  input: unknown,
  expected: Pick<Connection, "id" | "revision" | "registration_digest">,
): VerificationOutcome | null {
  const v =
    input !== null && typeof input === "object"
      ? (input as { verification?: unknown }).verification
      : null;
  if (v === null || typeof v !== "object") return null;
  const r = v as Record<string, unknown>;
  // Exact closed shape — every required field present, no extras.
  const RECEIPT_KEYS = new Set([
    "schema", "operation", "connection_id", "revision", "registration_digest",
    "started_at", "completed_at", "status", "network_attempted",
    "authentication_verified", "email_sent", "delivery_verified",
    "sender_entitlement_verified", "execution_authority", "failure",
  ]);
  for (const k of Object.keys(r)) if (!RECEIPT_KEYS.has(k)) return null;
  if (
    r.schema !== 1 ||
    r.operation !== "smtp-login-no-send-v1" ||
    typeof r.connection_id !== "string" ||
    r.connection_id !== expected.id ||
    !VERIFY_STATUSES.has(r.status as string) ||
    r.network_attempted !== true && r.network_attempted !== false ||
    r.authentication_verified !== true && r.authentication_verified !== false ||
    r.email_sent !== false ||
    r.delivery_verified !== false ||
    r.sender_entitlement_verified !== false ||
    r.execution_authority !== false ||
    !validTimestamp(r.started_at) ||
    !validTimestamp(r.completed_at) ||
    !positiveRevision(r.revision) ||
    !canonicalDigest(r.registration_digest)
  ) {
    return null;
  }
  const failure = r.failure;
  if (failure !== null) {
    if (typeof failure !== "object" || Array.isArray(failure)) return null;
    const f = failure as Record<string, unknown>;
    const FAIL_KEYS = new Set(["code", "step"]);
    for (const k of Object.keys(f)) if (!FAIL_KEYS.has(k)) return null;
    if (!VERIFY_FAILURE_CODES.has(f.code as string) || !VERIFY_FAILURE_STEPS.has(f.step as string)) {
      return null;
    }
  }
  const status = r.status as "success" | "failed" | "unsupported" | "stale";
  const digest = r.registration_digest as string | null;
  const revision = r.revision as number | null;

  // Identity pinning: every non-stale status is evidence about the
  // captured tuple — a receipt for the right id but a different current
  // revision/digest can never pass as a non-stale outcome. `stale` is
  // the one status allowed to carry a server-current tuple that differs
  // from the request, because it explicitly reports the change.
  const sameTuple =
    revision === expected.revision && digest === expected.registration_digest;

  if (status === "success") {
    // Success is pinned to the exact captured tuple — a different
    // current identity makes the receipt stale, not a success. It also
    // requires a verified authentication, a network attempt and no
    // failure detail.
    if (
      r.authentication_verified !== true ||
      r.network_attempted !== true ||
      failure !== null ||
      !sameTuple
    ) {
      return null;
    }
    return {
      ok: true,
      stale: false,
      checkedAt: r.completed_at as string,
      text:
        `Login verified at ${fmtTime(r.completed_at as string)} — no email was sent. ` +
        "This does not confirm delivery, sender entitlement or execution authority.",
    };
  }
  const step = (failure as { step: string } | null)?.step ?? null;
  const code = (failure as { code: string } | null)?.code ?? null;

  if (status === "stale") {
    // Stale carries the server-current tuple, which legitimately
    // differs — validate its shape and identity (done above), never its
    // equality to the request, and never let it read as a success or as
    // replacement-current evidence. The real receipt always reports the
    // admission-stage stale_connection failure, never touches the
    // network and is never authenticated.
    if (
      failure === null ||
      code !== "stale_connection" ||
      step !== "admission" ||
      r.authentication_verified !== false ||
      r.network_attempted !== false
    ) {
      return null;
    }
    return {
      ok: false,
      stale: true,
      checkedAt: r.completed_at as string,
      text:
        "The connection changed while the check ran — refresh it and test again. This result is not proof of the current connection.",
    };
  }
  // failed / unsupported: also pinned to the captured tuple — a failure
  // against a different revision/digest is evidence about the wrong
  // incarnation, not this one. Every non-success status carries a closed
  // failure detail and is never authenticated.
  if (!sameTuple || failure === null || r.authentication_verified !== false) {
    return null;
  }
  if (status === "unsupported") {
    // Unsupported is refused at admission — the closed reason maps to
    // its reviewed, actionable line and no network is ever attempted.
    if (step !== "admission" || r.network_attempted !== false) return null;
    return {
      ok: false,
      stale: false,
      checkedAt: r.completed_at as string,
      text:
        VERIFY_FAILURE_TEXT[code as string] ??
        "Remote login verification is not supported for this connection.",
    };
  }
  // status === "failed": network_attempted correlates with the stage —
  // admission/configuration failures never reach the wire; dns..quit do.
  const attempted = !(step === "admission" || step === "configuration");
  if (r.network_attempted !== attempted) return null;
  return {
    ok: false,
    stale: false,
    checkedAt: r.completed_at as string,
    text:
      VERIFY_FAILURE_TEXT[code as string] ??
      "The connection could not be verified — an unexpected error stopped the check. Try the test again.",
  };
}
