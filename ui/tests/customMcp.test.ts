/** CAD-2556: Custom MCP connectors view helpers, staged actions, and chat card contracts. */
import { parseConnectRef, parseRecordRef, recordLayout } from "../src/features/home/chatCards";
import type { ThreadEntry } from "../src/features/home/thread";
import {
  stagedAccount,
  stagedFields,
  stagedInTurn,
  stagedStatus,
} from "../src/features/home/turnCards";
import { api } from "../src/lib/api";
import { ApiError } from "../src/lib/apiError";
import { guardedMcpReadRequest } from "./custom-mcp-read-guard.fixture";
import {
  externalToolReceipt,
  failureReason,
  outcomeOf,
  parseStagedRow,
  titleOf,
} from "../src/features/decisions/stagedWrite";
import { serviceLabel } from "../src/features/settings/connectionsView";
import {
  customMcpAuthLabel,
  customMcpAuthOptionLabel,
  customMcpAuthorizationUrl,
  customMcpCheckedText,
  customMcpCheckOutcomeView,
  customMcpErrorText,
  customMcpPendingAnnotationRisk,
  customMcpPendingChangeLabel,
  customMcpReturn,
  customMcpStatusView,
  customMcpToolModeLabel,
  isSameSiteHost,
  mcpFocusParam,
  parseCustomHeadersInput,
  schemaParamSummary,
  validateCustomMcpUrlInput,
} from "../src/features/settings/customMcpView";
import { withoutConnectParams } from "../src/features/workspace-apps/socialConnect";
import type { CustomMcpConnectionSummary } from "../src/lib/types";

export {};

function equal(actual: unknown, expected: unknown, what: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`customMcp: ${what}: expected ${e}, got ${a}`);
}

function assert(cond: unknown, what: string): asserts cond {
  if (!cond) throw new Error(`customMcp: ${what}`);
}

// 1. SSRF URL validation UX pre-check.
assert(validateCustomMcpUrlInput("https://mcp.stripe.com/v1/mcp") === null, "public https accepted");
assert(validateCustomMcpUrlInput("mcp.stripe.com/v1/mcp") === null, "scheme-less public host auto-prepends https://");
assert(validateCustomMcpUrlInput("http://mcp.stripe.com/v1/mcp") !== null, "http rejected");
assert(validateCustomMcpUrlInput("javascript:alert(1)") !== null, "javascript rejected");
assert(validateCustomMcpUrlInput("https://user:pass@mcp.stripe.com/") !== null, "embedded creds rejected");
assert(validateCustomMcpUrlInput("https://localhost:8443/mcp") !== null, "localhost rejected");
assert(validateCustomMcpUrlInput("https://127.0.0.1/mcp") !== null, "loopback v4 rejected");
assert(validateCustomMcpUrlInput("https://10.0.0.5/mcp") !== null, "rfc1918 rejected");
assert(validateCustomMcpUrlInput("https://169.254.169.254/latest") !== null, "link-local rejected");
assert(validateCustomMcpUrlInput("https://[::1]/mcp") !== null, "loopback v6 rejected");
assert(validateCustomMcpUrlInput("https://[::ffff:127.0.0.1]/mcp") !== null, "mapped v4 rejected");
assert(validateCustomMcpUrlInput("https://[64:ff9b::127.0.0.1]/mcp") !== null, "nat64 private v4 rejected");
assert(validateCustomMcpUrlInput("https://[2002:7f00:1::]/mcp") !== null, "6to4 loopback rejected");
assert(validateCustomMcpUrlInput("https://127.1/mcp") !== null, "shorthand loopback rejected");
assert(validateCustomMcpUrlInput("https://0177.0.0.1/mcp") !== null, "octal loopback rejected");
assert(validateCustomMcpUrlInput("https://2130706433/mcp") !== null, "decimal loopback rejected");
assert(validateCustomMcpUrlInput("https://0x7f000001/mcp") !== null, "hex loopback rejected");
assert(validateCustomMcpUrlInput("https://[2606:4700:4700::1111]/mcp") === null, "public v6 accepted");
assert(validateCustomMcpUrlInput("https://api.fav-limited.cadencecloud.app/mcp") !== null, "platform origin rejected");
assert(validateCustomMcpUrlInput("https://mcp-internal/tools") !== null, "single-label host rejected");

// 2. OAuth authorization_url check & callback return parsing.
equal(
  customMcpAuthorizationUrl({ authorization_url: "https://auth.example.com/authorize?state=abc" }),
  "https://auth.example.com/authorize?state=abc",
  "https authorization_url accepted",
);
equal(customMcpAuthorizationUrl({ authorization_url: "javascript:alert(1)" }), null, "non-https refused");
equal(customMcpAuthorizationUrl(null), null, "null refused");

equal(
  customMcpReturn("?aos_connect=connected&toolkit=custom_mcp&connection_id=conn_mcp_12345678"),
  { outcome: "connected", connectionId: "conn_mcp_12345678" },
  "connected Custom MCP return parsed",
);
equal(
  customMcpReturn("?aos_connect=cancelled&toolkit=custom_mcp"),
  { outcome: "cancelled", connectionId: null },
  "cancelled Custom MCP return parsed",
);
equal(
  customMcpReturn("?aos_connect=connected&toolkit=custom_mcp&connection_id=bad"),
  { outcome: "connected", connectionId: null },
  "invalid connection_id dropped",
);
equal(customMcpReturn("?aos_connect=connected&toolkit=gmail"), null, "other toolkit ignored");
equal(mcpFocusParam("?mcp_focus=Linear%20MCP"), "Linear MCP", "mcp_focus parsed");
equal(
  withoutConnectParams("?aos_connect=connected&toolkit=custom_mcp&connection_id=conn_mcp_12345678&tab=1"),
  "?tab=1",
  "connect return params stripped while other query params remain",
);
equal(withoutConnectParams("?mcp_focus=Linear"), "", "mcp_focus stripped");
equal(serviceLabel("custom_mcp"), "Custom MCP", "serviceLabel custom_mcp");

// 3. Headers parser, labels, status summary, and typed error mapping.
equal(
  parseCustomHeadersInput("X-API-Key: secret-1\nX-Tenant: acme"),
  {
    headers: [
      { name: "X-API-Key", value: "secret-1" },
      { name: "X-Tenant", value: "acme" },
    ],
    error: null,
  },
  "valid headers parse",
);
assert(parseCustomHeadersInput("Host: evil.com").error !== null, "forbidden Host header blocked");
assert(parseCustomHeadersInput("NoColonLine").error !== null, "malformed header rejected");
assert(parseCustomHeadersInput("X-A: 1\nx-a: 2").error !== null, "case-insensitive duplicates blocked");

const summaryBase: CustomMcpConnectionSummary = {
  id: "conn_mcp_abcdefgh",
  name: "Acme Billing",
  endpoint_url: "https://mcp.acme.example/v1",
  endpoint_host: "mcp.acme.example",
  auth_kind: "oauth",
  auth_hint: "OAuth 2.1",
  oauth_issuer: "https://auth.acme.example",
  oauth_scopes: ["mcp:read"],
  oauth_account: null,
  visibility: "shared",
  status: "needs_review",
  snapshot_revision: 2,
  pending_revision: 3,
  server_name: "acme-mcp",
  server_version: "1.0.0",
  server_instructions_digest: null,
  has_server_instructions: true,
  instructions_drifted: true,
  has_agent_guide: true,
  agent_guide_source: "https://docs.acme.example/llms.txt",
  last_synced_at: 1_795_000_000_000,
  last_used_at: null,
  created_at: 1_795_000_000_000,
  updated_at: 1_795_000_000_000,
  tools_summary: { total: 3, read: 1, approval: 1, off: 1, drifted: 1 },
};
equal(customMcpAuthLabel("oauth"), "OAuth 2.1", "auth label");
equal(customMcpAuthOptionLabel("oauth_static"), "OAuth client ID", "auth option label");
equal(customMcpAuthOptionLabel("bearer"), "Bearer token", "auth bearer option label");
equal(customMcpToolModeLabel("approval"), "Ask approval", "mode label");
equal(customMcpToolModeLabel("read"), "Always allow", "read mode label");
const statusView = customMcpStatusView(summaryBase);
assert(statusView.tone === "warn" && statusView.detail.includes("1 tool drifted") && statusView.detail.includes("server instructions changed"), "drift status summary");
assert(
  customMcpErrorText(new ApiError("raw backend secret leak", 400, { code: "ssrf_redirect_blocked" })).includes("blocked destination"),
  "typed error maps without leaking raw message",
);
equal(
  schemaParamSummary({ type: "object", properties: { invoice_id: { type: "string" }, memo: { type: "string" } }, required: ["invoice_id"] }),
  ["invoice_id*", "memo"],
  "schema params summarize required marker",
);

// 4. Staged custom_mcp_effect row parsing, turn matching, card display & failure codes.
const ACTION_ID = "a1b2c3d4e5f678901234567890abcdef";
const rawRow = {
  id: ACTION_ID, tool: "custom_mcp_effect", status: "pending", createdAt: 1_795_000_000_000,
  externalApprovalReceipts: true,
  input: {
    connection_id: "conn_mcp_abcdefgh", connection_name: "Acme Billing", endpoint_host: "mcp.acme.example",
    tool: "create_invoice", snapshot_revision: 2, args: JSON.stringify({ customer_id: "cus_1", amount: 2500 }),
    preview: {
      title: "create_invoice", toolkit_label: "Acme Billing", account: "mcp.acme.example", kind: "fields",
      fields: [{ role: "target", label: "customer_id", value: "cus_1" }, { role: "amount", label: "amount", value: "2500" }],
    },
  },
};
const parsed = parseStagedRow(rawRow);
assert(parsed !== null && parsed.customMcp != null, "custom_mcp_effect parses");
equal(parsed.customMcp.snapshotRevision, 2, "snapshot_revision preserved");
equal(titleOf(parsed, (s) => s), "Run tool · create_invoice", "titleOf custom_mcp_effect");
equal(stagedAccount(parsed), "mcp.acme.example", "stagedAccount returns endpoint_host");
equal(stagedFields(parsed).fields.map((f) => f.label), ["customer_id", "amount"], "stagedFields uses preview");
equal(stagedStatus(parsed, "pending", "Waiting"), "Waiting", "pending keeps rail word");

const appliedRow = parseStagedRow({ ...rawRow, status: "approved", decidedAt: 1_795_000_010_000, result: { ok: true } })!;
equal(outcomeOf(appliedRow), "applied", "approved + ok:true is applied");
equal(stagedStatus(appliedRow, "applied", "Applied"), "Ran", "applied custom_mcp_effect reads Ran");
const legacyApplied = parseStagedRow({ ...rawRow, externalApprovalReceipts: undefined, status: "approved", result: { ok: true } })!;
equal(outcomeOf(legacyApplied), "unconfirmed", "legacy MCP ok:true does not prove provider success");
equal(externalToolReceipt(legacyApplied), { decision: "Approval recorded", execution: "Tool execution unconfirmed" }, "legacy success remains an unconfirmed execution receipt");

const driftFailed = parseStagedRow({ ...rawRow, status: "approved", decidedAt: 1_795_000_010_000, result: { ok: false, code: "stale_revision" } })!;
equal(outcomeOf(driftFailed), "failed", "ok:false is failed");
equal(stagedStatus(driftFailed, "failed", "Did not apply"), "Couldn't run", "failed reads Couldn't run");
assert(failureReason(driftFailed).includes("changed since it was staged"), "stale_revision failure explained");

equal(parseStagedRow({ ...rawRow, input: { ...rawRow.input, snapshot_revision: 0 } }), null, "zero snapshot_revision refused");
equal(parseStagedRow({ ...rawRow, input: { ...rawRow.input, args: "{bad json" } }), null, "invalid args JSON refused");

const matched = stagedInTurn(
  [{ seq: 1, role: "agent", kind: "tool_result", text: JSON.stringify({ action: ACTION_ID, sent: false, note: "Staged, not sent." }), message: "m1", payload: null }],
  [parsed],
);
equal(matched.map((m) => m.id), [ACTION_ID], "stagedInTurn matches custom_mcp sent:false action receipt");

const recordEntry: ThreadEntry = {
  seq: 2, role: "agent", kind: "record_ref", text: "Acme Billing: 1 result (mcp.acme.example)", message: "m1",
  payload: {
    v: 1, toolkit: "custom_mcp", tool: "list_invoices", items: [{ id: "inv_101", status: "open" }],
    fields: [{ key: "id", label: "id", type: "string", untrusted: true }, { key: "status", label: "status", type: "string", untrusted: true }],
    view: "table", truncated: false, tool_label: "list_invoices", toolkit_label: "Acme Billing", account: "mcp.acme.example", total: 1,
  },
};
const parsedRecord = parseRecordRef(recordEntry);
assert(parsedRecord !== null && parsedRecord.toolkit === "custom_mcp", "custom_mcp record_ref parses");
equal(recordLayout(parsedRecord), { view: "table", pairs: [{ label: "id", value: "inv_101" }, { label: "status", value: "open" }] }, "custom_mcp table layout renders cleanly");

const connectEntry: ThreadEntry = {
  seq: 3, role: "agent", kind: "connect_ref", text: "Acme Billing needs reconnection.", message: "m1",
  payload: { v: 1, toolkit: "custom_mcp", toolkit_label: "Acme Billing" },
};
equal(parseConnectRef(connectEntry), { toolkit: "custom_mcp", label: "Acme Billing" }, "custom_mcp connect_ref parses");

// 5. AOS-738 / CAD-2759 per-tool drift labels, Last checked outcomes, and annotation risks.
equal(customMcpCheckedText(null), "Not checked yet", "null last_checked_at text");
assert(customMcpCheckedText(1_795_000_000_000) !== "Not checked yet", "timestamp formatted");
equal(customMcpCheckOutcomeView("ok"), { label: "Up to date", tone: "ok" }, "ok outcome");
equal(customMcpCheckOutcomeView("changes_found"), { label: "Changes found", tone: "warn" }, "changes_found outcome");
equal(customMcpCheckOutcomeView("auth_needed"), { label: "Auth needed", tone: "fail" }, "auth_needed outcome");
equal(customMcpCheckOutcomeView("error"), { label: "Check failed", tone: "fail" }, "error outcome");
equal(customMcpCheckOutcomeView(null), null, "null outcome");
equal(customMcpPendingChangeLabel("new"), "New", "new change chip");
equal(customMcpPendingChangeLabel("changed"), "Changed", "changed change chip");
equal(customMcpPendingChangeLabel("removed"), "Removed upstream", "removed change chip");
equal(customMcpPendingChangeLabel(null), "Drifted", "fallback drifted chip");
equal(
  customMcpPendingAnnotationRisk({
    tool_name: "t1",
    description: "",
    input_schema: {},
    annotations: { readOnlyHint: true },
    tool_digest: "sha256:a",
    mode: "approval",
    drifted: true,
    pending_description: null,
    pending_tool_digest: "sha256:b",
    pending_annotations: { destructiveHint: true },
    updated_at: 1,
  }),
  "Pending annotations mark this tool destructive.",
  "destructive hint warning",
);
equal(
  customMcpPendingAnnotationRisk({
    tool_name: "t2",
    description: "",
    input_schema: {},
    annotations: { readOnlyHint: true },
    tool_digest: "sha256:a",
    mode: "approval",
    drifted: true,
    pending_description: null,
    pending_tool_digest: "sha256:b",
    pending_annotations: { readOnlyHint: false },
    updated_at: 1,
  }),
  "Pending annotations remove the read-only hint.",
  "removed readOnlyHint warning",
);

// Fail-closed exact-host detection for skipping redundant intermediate OAuth confirmation.
assert(isSameSiteHost("https://mcp.acme.example/v1/mcp", "https://mcp.acme.example/oauth/authorize"), "exact host is same-host");
assert(isSameSiteHost("https://MCP.ACME.EXAMPLE./v1/mcp", "https://mcp.acme.example/oauth/authorize"), "normalized exact host is same-host");
assert(!isSameSiteHost("https://mcp.acme.example/v1/mcp", "https://auth.acme.example/authorize"), "different subdomain requires host confirmation");
assert(!isSameSiteHost("https://mcp.acme.example/v1/mcp", "https://accounts.google.com/o/oauth2/v2/auth"), "different apex is cross-host");
assert(!isSameSiteHost("https://foo.workers.dev/mcp", "https://bar.workers.dev/auth"), "shared workers.dev subdomains are cross-host");
assert(!isSameSiteHost("https://foo.github.io/mcp", "https://bar.github.io/auth"), "shared github.io subdomains are cross-host");
assert(!isSameSiteHost("https://foo.cadencecloud.app/mcp", "https://bar.cadencecloud.app/auth"), "shared cadencecloud.app subdomains are cross-host");
assert(!isSameSiteHost("https://mcp.shop.com.hk/mcp", "https://auth.shop.com.hk/auth"), "different subdomains on ccTLD are cross-host");
assert(!isSameSiteHost("https://foo.com.br/mcp", "https://bar.com.br/auth"), "different domains on multi-part ccTLD are cross-host");
assert(!isSameSiteHost("http://mcp.acme.example/v1/mcp", "https://mcp.acme.example/oauth/authorize"), "non-https endpoint fails closed");

async function testReviewedReadWireContract(): Promise<void> {
  const realFetch = globalThis.fetch;
  let capturedPath = "";
  let capturedMethod = "";
  let capturedBody: unknown = null;
  let rejectStale = false;
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const rawUrl = input instanceof Request ? input.url : String(input);
    capturedPath = new URL(rawUrl, "http://localhost").pathname;
    capturedMethod = init?.method ?? "GET";
    capturedBody = init?.body ? JSON.parse(String(init.body)) : null;
    if (rejectStale) {
      return new Response(
        JSON.stringify({ error: "Tool catalog changed before approval", code: "stale_revision" }),
        { status: 409, headers: { "Content-Type": "application/json" } },
      );
    }
    return new Response(JSON.stringify({ connection: { id: "conn_mcp_12345678" } }), {
      status: 200,
      headers: { "Content-Type": "application/json" },
    });
  }) as typeof fetch;

  try {
    await api.customMcpEnableReviewedRead(
      "conn_mcp_12345678",
      guardedMcpReadRequest.tools[0].tool_name,
      guardedMcpReadRequest.read_guard,
    );
    equal(capturedMethod, "POST", "reviewed read enable uses POST");
    equal(capturedPath, "/api/connections/mcp/conn_mcp_12345678/tools", "reviewed read enable hits tools endpoint");
    equal(capturedBody, guardedMcpReadRequest, "reviewed read enable matches shared wire fixture");

    rejectStale = true;
    let staleErr: unknown = null;
    try {
      await api.customMcpEnableReviewedRead(
        "conn_mcp_12345678",
        guardedMcpReadRequest.tools[0].tool_name,
        guardedMcpReadRequest.read_guard,
      );
    } catch (e: unknown) {
      staleErr = e;
    }
    assert(staleErr instanceof ApiError, "stale_revision throws ApiError");
    equal(staleErr.status, 409, "stale_revision preserves 409 status");
    equal(staleErr.code, "stale_revision", "stale_revision preserves error code");
  } finally {
    globalThis.fetch = realFetch;
  }
}

void testReviewedReadWireContract().then(() => {
  console.log("customMcp: ok");
});
