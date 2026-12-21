import type { AgentEndpoint, EndpointDelivery } from "../../lib/types";

const ENDPOINT_SLUG_RE = /^[a-z0-9](?:[a-z0-9-]{0,18}[a-z0-9])?$/;
const DEFAULT_WEBHOOK_BASE = "https://hooks.cadencecloud.app/e/";

export function validEndpointSlug(slug: string): boolean {
  return ENDPOINT_SLUG_RE.test(slug.trim().toLowerCase());
}

/**
 * Derive `<company>` and mail domain from the board host (`<slug>.cadencecloud.app`
 * or `<slug>-staging.cadencecloud.app`) so email previews match Cloudflare Email
 * Routing (`<endpoint>.<company>@cadencecloud.app`).
 */
export function companyEmailHost(hostname?: string): { company: string; domain: string } {
  const host = (hostname ?? (typeof window !== "undefined" ? window.location.hostname : ""))
    .trim()
    .toLowerCase();
  const domain = "cadencecloud.app";
  if (host.endsWith(`.${domain}`)) {
    const label = host.slice(0, -(domain.length + 1));
    if (label && !label.includes(".")) {
      return { company: label, domain };
    }
  }
  return { company: "company", domain };
}

export function formatEndpointEmail(slug: string, hostname?: string): string {
  const { company, domain } = companyEmailHost(hostname);
  const cleanSlug = slug.trim().toLowerCase() || "endpoint";
  return `${cleanSlug}.${company}@${domain}`;
}

export function parseSenderAllowlist(raw: string): string[] {
  return raw
    .split(/[\n,]/)
    .map((entry) => entry.trim().toLowerCase())
    .filter(Boolean);
}

export function buildWebhookCurlSnippet(
  endpoint: AgentEndpoint,
  revealedSecret: string | null,
): string {
  const url = endpoint.webhook_url || `${DEFAULT_WEBHOOK_BASE}${endpoint.id}`;
  if (endpoint.auth_mode === "hmac_sha256") {
    const secretValue = revealedSecret ?? "<HMAC_SECRET>";
    return [
      `TS=$(date +%s)`,
      `BODY='{"event":"order.paid","id":"evt_1"}'`,
      `SIG=$(printf '%s.%s' "$TS" "$BODY" | openssl dgst -sha256 -hmac '${secretValue}' -hex | sed 's/^.* //')`,
      `curl -X POST '${url}' \\`,
      `  -H 'Content-Type: application/json' \\`,
      `  -H "X-Timestamp: $TS" \\`,
      `  -H "X-Signature-256: sha256=$SIG" \\`,
      `  -H 'Idempotency-Key: evt_1' \\`,
      `  --data "$BODY"`,
    ].join("\n");
  }
  const tokenValue = revealedSecret ?? "<BEARER_TOKEN>";
  return [
    `curl -X POST '${url}' \\`,
    `  -H 'Content-Type: application/json' \\`,
    `  -H 'Authorization: Bearer ${tokenValue}' \\`,
    `  -H 'Idempotency-Key: evt_1' \\`,
    `  --data '{"event":"lead.created","id":"evt_1"}'`,
  ].join("\n");
}

export function endpointAddress(ep: AgentEndpoint): string {
  if (ep.kind === "email") return formatEndpointEmail(ep.slug);
  return ep.webhook_url || `${DEFAULT_WEBHOOK_BASE}${ep.id}`;
}

export function endpointStatusMeta(ep: AgentEndpoint): { label: string; tone: "ok" | "warn" | "ink" } {
  if (!ep.verified) return { label: "Disabled · Unverified", tone: "warn" };
  switch (ep.state) {
    case "enabled":
      return { label: "Active", tone: "ok" };
    case "paused":
      return { label: "Paused", tone: "warn" };
    default:
      return { label: "Disabled", tone: "ink" };
  }
}

export function deliveryOutcomeTone(outcome: EndpointDelivery["outcome"]): "ok" | "warn" | "ink" {
  switch (outcome) {
    case "admitted":
      return "ok";
    case "held":
    case "pending":
      return "warn";
    default:
      return "ink";
  }
}
