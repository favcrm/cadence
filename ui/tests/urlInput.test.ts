import { normalizeUrlInput, validateWebUrl } from "../src/lib/urlInput";

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(`urlInput: ${msg}`);
}

function equal<T>(actual: T, expected: T, msg: string): void {
  if (JSON.stringify(actual) !== JSON.stringify(expected)) {
    throw new Error(`urlInput: ${msg}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
  }
}

equal(normalizeUrlInput(""), "", "empty string stays empty");
equal(normalizeUrlInput("   "), "", "whitespace-only string becomes empty");
equal(normalizeUrlInput("favcrm.io"), "https://favcrm.io", "auto-prepends https:// to bare domain");
equal(normalizeUrlInput("  docs.favcrm.io/guides?tab=1#top  "), "https://docs.favcrm.io/guides?tab=1#top", "preserves path, query, and fragment");
equal(normalizeUrlInput("//favcrm.io/app"), "https://favcrm.io/app", "auto-prepends https: to protocol-relative URL");
equal(normalizeUrlInput("https://favcrm.io"), "https://favcrm.io", "keeps explicit https://");
equal(normalizeUrlInput("http://favcrm.io"), "http://favcrm.io", "keeps explicit http:// unchanged");
equal(normalizeUrlInput("javascript:alert(1)"), "javascript:alert(1)", "does not mask javascript: scheme with https://");
equal(normalizeUrlInput("example.com:8443/mcp"), "https://example.com:8443/mcp", "auto-prepends https:// to dotted host:port");

equal(
  validateWebUrl("example.com:8443/mcp", { allowHttp: true }),
  { ok: true, url: "https://example.com:8443/mcp" },
  "accepts dotted host:port normalized to https://",
);
equal(
  validateWebUrl("favcrm.io", { allowHttp: true }),
  { ok: true, url: "https://favcrm.io" },
  "allowHttp accepts normalized bare domain",
);
equal(
  validateWebUrl("http://example.com", { allowHttp: true }),
  { ok: true, url: "http://example.com" },
  "allowHttp permits explicit http://",
);
equal(
  validateWebUrl("http://example.com", { allowHttp: false }).ok,
  false,
  "https-only rejects explicit http://",
);
equal(
  validateWebUrl("github.com/favcrm/cadence/pull/1", { allowHttp: false }),
  { ok: true, url: "https://github.com/favcrm/cadence/pull/1" },
  "https-only accepts normalized scheme-less PR URL",
);
assert(!validateWebUrl("javascript:alert(1)", { allowHttp: true }).ok, "rejects javascript: scheme");
assert(!validateWebUrl("javascript:123", { allowHttp: true }).ok, "rejects javascript:123 scheme");
assert(!validateWebUrl("data:text/html,<script>", { allowHttp: true }).ok, "rejects data: scheme");
assert(!validateWebUrl("file:///etc/passwd", { allowHttp: true }).ok, "rejects file: scheme");
assert(!validateWebUrl("hello", { allowHttp: true }).ok, "rejects single-label non-host string");
assert(!validateWebUrl("foo bar", { allowHttp: true }).ok, "rejects spaces inside URL");
assert(!validateWebUrl(`https://${"a".repeat(2050)}.com`, { allowHttp: true }).ok, "rejects URL > 2048 chars");

console.log("urlInput tests passed");
export {};
