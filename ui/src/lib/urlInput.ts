/** Shared UI helpers for forgiving URL normalization and inline validation. */

const HAS_SCHEME_RE = /^[a-zA-Z][a-zA-Z0-9+.-]*:/;
const HOST_PORT_RE = /^[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)+:\d+(?:[/?#]|$)/;
const CONTROL_OR_SPACE_RE = /[\u0000-\u0020\u007f]/;
const DNS_LABEL_RE = /^[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?$/;
const MAX_URL_LENGTH = 2048;

/**
 * Trim a URL string and prepend `https://` when no URL scheme was entered
 * (e.g. `favcrm.io` -> `https://favcrm.io`, `//example.com` -> `https://example.com`,
 * or dotted `example.com:8443/mcp` -> `https://example.com:8443/mcp`).
 * Explicit schemes (`http:`, `https:`, `javascript:`, `data:`, etc.) are kept untouched
 * so callers can validate or refuse disallowed protocols honestly.
 */
export function normalizeUrlInput(raw: string): string {
  const trimmed = raw.trim();
  if (trimmed === "") return "";
  if (trimmed.startsWith("//")) return `https:${trimmed}`;
  if (HOST_PORT_RE.test(trimmed) || !HAS_SCHEME_RE.test(trimmed)) return `https://${trimmed}`;
  return trimmed;
}

function hasValidWebHost(hostname: string): boolean {
  if (!hostname) return false;
  if (hostname.startsWith("[") && hostname.endsWith("]")) {
    return hostname.length > 2;
  }
  const bare = hostname.replace(/\.+$/, "");
  const labels = bare.split(".");
  if (labels.length < 2) return false;
  return labels.every((label) => DNS_LABEL_RE.test(label));
}

export function validateWebUrl(
  raw: string,
  opts: { allowHttp?: boolean } = {},
): { ok: true; url: string } | { ok: false; error: string } {
  const allowHttp = opts.allowHttp === true;
  const fallbackMsg = allowHttp
    ? "Enter a valid URL (for example, example.com or https://example.com)."
    : "Enter a valid https:// URL.";
  const normalized = normalizeUrlInput(raw);
  if (!normalized || normalized.length > MAX_URL_LENGTH || CONTROL_OR_SPACE_RE.test(normalized)) {
    return { ok: false, error: fallbackMsg };
  }
  let parsed: URL;
  try {
    parsed = new URL(normalized);
  } catch {
    return { ok: false, error: fallbackMsg };
  }
  const protocolOk = parsed.protocol === "https:" || (allowHttp && parsed.protocol === "http:");
  if (!protocolOk || parsed.username !== "" || parsed.password !== "") {
    return { ok: false, error: fallbackMsg };
  }
  if (!hasValidWebHost(parsed.hostname)) {
    return { ok: false, error: fallbackMsg };
  }
  return { ok: true, url: normalized };
}
