export {};
/**
 * CAD-2755: a staged custom MCP call is decided in the chat card: Approve,
 * Always allow (approve, then the tool's mode -> read) and Reject. Other kinds
 * keep the Review card. Checked in English and zh-TW.
 */
import type { DecisionsStore } from "../src/features/decisions/useDecisions";
declare function require(name: string): any;
declare const process: { cwd(): string };
function assert(value: unknown, why: string): asserts value {
  if (!value) throw new Error(why);
}

async function main() {
const { Window } = require("happy-dom");
const win = new Window({ url: "http://localhost/" });
for (const name of ["window", "document", "Node", "Element", "HTMLElement", "HTMLInputElement", "HTMLSelectElement", "HTMLTextAreaElement", "SVGElement", "navigator", "MutationObserver", "ResizeObserver", "Event", "MouseEvent", "KeyboardEvent", "location", "history", "sessionStorage", "localStorage"])
  Object.defineProperty(globalThis, name, { value: name === "window" ? win : win[name], configurable: true, writable: true });
for (const name of ["addEventListener", "removeEventListener"])
  Object.defineProperty(globalThis, name, { value: win[name].bind(win), configurable: true });
Object.defineProperty(globalThis, "crypto", { value: require("crypto").webcrypto, configurable: true });
Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });
const loader = require("module"), originalRequire = loader.prototype.require;
loader.prototype.require = function (this: unknown, id: string) {
  if (id.endsWith(".css")) return {};
  if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
  if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
  return originalRequire.apply(this, arguments);
};
const React = require("react") as typeof import("react");
const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
const ConversationDecisions = (require("../src/features/app-shell/chat/ConversationDecisions") as typeof import("../src/features/app-shell/chat/ConversationDecisions")).default;
const { LocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
const { createDecisionsStore } = require("../src/features/decisions/useDecisions") as typeof import("../src/features/decisions/useDecisions");

const mcpRow = (id: string) => ({
  id, tool: "custom_mcp_effect", status: "pending", createdAt: Date.now() - 60_000, decidedAt: null,
  externalApprovalReceipts: true,
  input: {
    connection_id: "conn_1", connection_name: "Acme Billing", endpoint_host: "mcp.acme.example",
    tool: "create_invoice", snapshot_revision: 3, args: JSON.stringify({ customer: "Marlow Books" }),
  },
  result: null,
});
const connectedRow = (id: string, account: string) => ({
  id, tool: "connected_effect", status: "pending", createdAt: Date.now() - 60_000, decidedAt: null,
  externalApprovalReceipts: true,
  input: { connection_id: id, slug: "send_message", toolkit: "mail", account, effect: "send", args: JSON.stringify({ body: "Hello" }), preview: { title: "Send message", toolkit_label: "Mail", account: "Shared name", kind: "message", fields: [] } },
  result: null,
});
const appRow = (id: string) => ({
  id, tool: "app_call", status: "pending", createdAt: Date.now() - 60_000, decidedAt: null,
  title: "Update Marlow Books", app: "CRM", target: null, changes: [], unchanged_count: 0, changes_complete: true,
  reason: null, consent: null, effects: [], args: "{}", origin: null, result: null,
});

let rows: Array<{ id: string; status: string; [k: string]: unknown }> = [];
const calls: string[] = [];
let toolsStatus = 200;
let losePost = false;
let denySettlement = false;
let uncertainExecution = false;
let omitPostReceipt = false;
let receiptsCapability: unknown = true;
let readStatus = 200;
let reads = 0;
let holdRead = false;
let releaseRead: (() => void) | undefined;
const readQueries: string[] = [];
const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status, headers: { "Content-Type": "application/json" } });
globalThis.fetch = (async (input: unknown, init?: RequestInit) => {
  const url = new URL(String(input), "http://localhost");
  if (url.pathname === "/api/assist/actions") {
    reads++;
    readQueries.push(url.search);
    if (holdRead) {
      holdRead = false;
      const snapshot = JSON.parse(JSON.stringify(rows));
      const capability = receiptsCapability;
      const gate = Promise.withResolvers<void>();
      releaseRead = gate.resolve;
      await gate.promise;
      return json({ actions: snapshot, external_approval_receipts: capability });
    }
    return json({ actions: rows, external_approval_receipts: receiptsCapability }, readStatus);
  }
  const m = /^\/api\/assist\/actions\/([^/]+)\/(approve|deny)$/.exec(url.pathname);
  if (m && init?.method === "POST") {
    calls.push(`${m[2]}:${m[1]}`);
    const row = rows.find((r) => r.id === m[1])!;
    row.status = m[2] === "approve" && !denySettlement ? "approved" : "denied";
    if (m[2] === "approve") row.result = uncertainExecution ? { ok: false, code: "uncertain" } : { ok: true };
    if (losePost) throw new Error("reply lost");
    if (omitPostReceipt) rows = rows.filter((candidate) => candidate !== row);
    return json({ ok: true });
  }
  if (url.pathname === "/api/connections/mcp/conn_1/tools" && init?.method === "POST") {
    calls.push(`tools:${init.body}`);
    return toolsStatus === 200 ? json({ connection: {} }) : json({ error: { code: "tool_changed" } }, toolsStatus);
  }
  return json({});
}) as typeof fetch;

// The arming delay runs on a controlled clock: the card's ARM_MS timer is
// captured, and `arm()` advances Date.now and fires it. No wall-clock sleeps.
const { ARM_MS } = require("../src/features/decisions/StagedWriteDetail") as typeof import("../src/features/decisions/StagedWriteDetail");
const realNow = Date.now.bind(Date), realSetTimeout = globalThis.setTimeout;
let skew = 0;
Date.now = () => realNow() + skew;
const armTimers: Array<() => void> = [];
globalThis.setTimeout = ((fn: (...a: unknown[]) => void, ms?: number, ...rest: unknown[]) => {
  if (ms === ARM_MS) { armTimers.push(() => fn(...rest)); return 0; }
  return realSetTimeout(fn, ms, ...rest);
}) as typeof setTimeout;
async function arm() {
  skew += ARM_MS;
  await React.act(async () => { for (const fire of armTimers.splice(0)) fire(); });
}
/** Yield one macrotask so fetches resolve and React commits. */
const flush = () => React.act(async () => { await new Promise((resolve) => realSetTimeout(resolve, 0)); });
/** Wait for the condition; the iteration bound is only a loud failure safeguard. */
async function settle(check: () => void) {
  for (let i = 0; i < 200; i++) {
    try { check(); return; } catch { await flush(); }
  }
  check();
}
const text = (el: Element | null | undefined) => (el?.textContent ?? "").replace(/[\u2066-\u2069]/g, "").replace(/\s+/g, " ").trim();
const button = (host: Element, label: string) => Array.from(host.querySelectorAll("button")).find((b) => text(b) === label) as HTMLElement | undefined;
async function click(el: Element | undefined | null, quick = false) {
  assert(el, "click target exists");
  const label = text(el);
  if (!quick && (label === "Approve" || label === "Always allow" || label === "Create draft" || label === "Apply prices")) await arm();
  await React.act(async () => { el.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 } as any)); });
  await flush();
}
async function mount(owner: boolean, locale: "en" | "zh-TW", conversation: string, store?: DecisionsStore) {
  win.localStorage.setItem("cadence-locale", locale);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  await React.act(async () => {
    root.render(React.createElement(LocaleProvider, null, React.createElement(ConversationDecisions, { conversation, revision: 0, canAlwaysAllow: owner, store })));
  });
  return { host, root };
}

// English, owner: three buttons, no Review; Approve once.
rows = [mcpRow("a1")];
let { host, root } = await mount(true, "en", "c1");
await settle(() => assert(button(host, "Approve") && button(host, "Always allow") && button(host, "Reject"), "three buttons"));
assert(!button(host, "Review"), "no Review button");
assert(text(host).includes("Run create_invoice on Acme Billing?") && text(host).includes("customer: Marlow Books") && host.querySelector("details"), "title, operation line and collapsed input");
await click(button(host, "Approve"), true);
assert(calls.length === 0, "a click before arming does nothing");
await click(button(host, "Approve"));
await settle(() => assert(text(host).includes("Approval recorded · create_invoice") && text(host).includes("Applied") && !button(host, "Approve"), "separate approval and execution receipt"));
assert(calls.join("|") === "approve:a1", "approve called once, no tool-mode update");
await React.act(async () => { root.unmount(); });
// Identical connection names do not hide the actual endpoint or account.
rows = [
  mcpRow("same1"),
  { ...mcpRow("same2"), input: { ...mcpRow("same2").input, endpoint_host: "other.acme.example" } },
  connectedRow("connected1", "first@example.test"),
  connectedRow("connected2", "second@example.test"),
];
({ host, root } = await mount(true, "en", "destinations"));
await settle(() => assert(host.querySelectorAll("[data-inline-decision]").length === 4, "destination cards loaded"));
const destinationCards = Array.from(host.querySelectorAll("[data-inline-decision]"));
assert(destinationCards.some((card) => text(card).includes("Acme Billing") && text(card).includes("mcp.acme.example")) && destinationCards.some((card) => text(card).includes("Acme Billing") && text(card).includes("other.acme.example")), "same-name MCP cards show their own hosts");
assert(destinationCards.some((card) => text(card).includes("first@example.test")) && destinationCards.some((card) => text(card).includes("second@example.test")), "same-name connected cards show their own accounts");
await React.act(async () => { root.unmount(); });


// Always allow: approve, then mode read.
calls.length = 0; rows = [mcpRow("a2")];
({ host, root } = await mount(true, "en", "c2"));
await settle(() => assert(button(host, "Always allow"), "loaded"));
await click(button(host, "Always allow"));
await settle(() => assert(text(host).includes("Approval recorded · create_invoice") && text(host).includes("Always allowed"), "standing permission note"));
assert(calls.length === 2 && calls[0] === "approve:a2" && calls[1] === `tools:${JSON.stringify({ tools: [{ tool_name: "create_invoice", mode: "read" }] })}`, "approve then read: " + calls.join("|"));
await React.act(async () => { root.unmount(); });

// A competing denial is a settled decision, not permission to update the tool.
calls.length = 0; rows = [mcpRow("denied-always")]; denySettlement = true;
({ host, root } = await mount(true, "en", "denied-always"));
await settle(() => assert(button(host, "Always allow"), "standing permission proposal loaded"));
await click(button(host, "Always allow"));
await settle(() => assert(text(host).includes("Denial recorded"), "competing denial is shown"));
assert(calls.join("|") === "approve:denied-always" && !text(host).includes("Always allowed"), "denial never grants standing permission");
denySettlement = false;
await React.act(async () => { root.unmount(); });

// A refused mode update leaves the call approved and says why.
calls.length = 0; rows = [mcpRow("a3")]; toolsStatus = 409;
({ host, root } = await mount(true, "en", "c3"));
await settle(() => assert(button(host, "Always allow"), "loaded"));
await click(button(host, "Always allow"));
await settle(() => assert(text(host).includes("Approval recorded · create_invoice") && !text(host).includes("Always allowed"), "approved only"));
assert(calls.join("|").startsWith("approve:a3") && text(host).length > "Approval recorded · create_invoice".length, "a reason line is shown");
toolsStatus = 200;
await React.act(async () => { root.unmount(); });

// Reject calls deny.
calls.length = 0; rows = [mcpRow("a4")];
({ host, root } = await mount(true, "en", "c4"));
await settle(() => assert(button(host, "Reject"), "loaded"));
await click(button(host, "Reject"));
await settle(() => assert(text(host).includes("Denial recorded · create_invoice"), "denial receipt"));
assert(calls.join("|") === "deny:a4", "deny called once");
await React.act(async () => { root.unmount(); });

// A non-owner has no Always allow.
rows = [mcpRow("a5")];
({ host, root } = await mount(false, "en", "c5"));
await settle(() => assert(button(host, "Approve"), "loaded"));
assert(!button(host, "Always allow"), "no Always allow for a non-owner");
await React.act(async () => { root.unmount(); });

// An app_call keeps today's card.
rows = [appRow("a6")];
({ host, root } = await mount(true, "en", "c6"));
await settle(() => assert(button(host, "Review") && !button(host, "Approve") && !button(host, "Always allow"), "app_call keeps Review"));
await React.act(async () => { root.unmount(); });

// An ambient read can invalidate the admission snapshot before the list is redrawn.
const stageRow = mcpRow("refresh-blocked");
calls.length = 0;
rows = [{ ...stageRow, input: {
  ...stageRow.input, connection_name: "EMW Wines", endpoint_host: "emw-mcp.simplebuild.site", tool: "execute_tool",
  args: JSON.stringify({ tool_id: "catalog.spreadsheet.stage", input: { mode: "rows", rows: [{ sku: "WINE-1" }, { sku: "WINE-2" }] } }),
} }];
const refreshStore = createDecisionsStore("refresh-blocked");
({ host, root } = await mount(true, "en", "refresh-blocked", refreshStore));
await settle(() => assert(button(host, "Create draft") && text(host).includes("No live prices or stock are updated."), "the inline request describes staging before approval"));
assert(text(host).includes("EMW Wines · emw-mcp.simplebuild.site"), "staging shows the selected connection as well as its host");
holdRead = true;
let refreshing!: ReturnType<typeof refreshStore.reloadDecisions>;
await React.act(async () => { refreshing = refreshStore.reloadDecisions(); });
await settle(() => assert(releaseRead, "the ambient read is pending"));
await click(button(host, "Create draft"));
assert(text(host).includes("Refreshing request…") && button(host, "Create draft")?.getAttribute("aria-disabled") === "true" && calls.length === 0, "the pending read explains why approval is paused");
await React.act(async () => { releaseRead?.(); await refreshing; });
releaseRead = undefined;
assert(calls.length === 0, "finishing the read never replays the click");
readStatus = 500;
await React.act(async () => { await refreshStore.reloadDecisions(); });
assert(text(host).includes("No decision was sent.") && button(host, "Refresh request"), "a failed inline refresh offers a read-only retry");
readStatus = 200;
await click(button(host, "Refresh request"));
await settle(() => assert(button(host, "Create draft") && !button(host, "Refresh request") && !text(host).includes("No decision was sent.") && !button(host, "Create draft")?.hasAttribute("aria-disabled"), "the retry clears the stale warning and restores approval"));
assert(calls.length === 0, "retry sends no decision");
await click(button(host, "Create draft"));
await settle(() => assert(text(host).includes("Draft created") && !text(host).includes("Applied"), "a new explicit decision shows the draft receipt, not a live update"));
assert(calls.join("|") === "approve:refresh-blocked", "the explicit decision sends exactly once");
await React.act(async () => { root.unmount(); });

const liveRow = mcpRow("live-prices");
calls.length = 0;
rows = [{ ...liveRow, input: {
  ...liveRow.input, connection_name: "EMW Wines", endpoint_host: "emw-mcp.simplebuild.site", tool: "execute_tool",
  args: JSON.stringify({ tool_id: "catalog.pricing.apply", idempotency_key: "price-review-001", input: {
    digest: "a".repeat(64), expiresAt: Math.floor(Date.now() / 1000) + 1800,
    changes: [["A-1", "RETAIL", 23800, 23900], ["A-1", "BRONZE", null, 22100], ["B-2", "RETAIL", 39500, 39650]],
  } }),
} }];
({ host, root } = await mount(true, "en", "live-prices"));
await settle(() => assert(button(host, "Apply prices"), "the owner can apply the batch in one decision"));
const comparison = host.querySelector("table");
assert(comparison?.querySelectorAll("tbody tr").length === 3 && text(comparison).includes("Unset") && text(comparison).includes("396.50"), "all prices including unset tiers and cents are shown");
assert(!button(host, "Always allow") && !button(host, "Create draft") && !host.querySelector("details[open]"), "no standing shortcut or draft confusion");
await click(button(host, "Apply prices"));
await settle(() => assert(text(host).includes("Prices updated"), "an acknowledged execution has a price-specific receipt"));
assert(calls.join("|") === "approve:live-prices", "one decision covers both SKUs and the tier");
await React.act(async () => { root.unmount(); });
const liveStore = createDecisionsStore("price-drawer");
calls.length = 0;
rows = [{ ...rows[0], status: "pending", result: null }, appRow("other-app")];
({ host, root } = await mount(true, "en", "price-drawer", liveStore));
await settle(() => assert(button(host, "Apply prices"), "the price proposal is loaded"));
await React.act(async () => { liveStore.requestReview("live-prices", host); });
const priceDrawer = document.querySelector<HTMLElement>('[data-drawer="staged"]')!;
assert(priceDrawer.querySelector("table") && !text(priceDrawer).includes("of 2"), "conversation price drawer has only the exact comparison");
await click(button(priceDrawer, "Reject"));
await settle(() => assert(text(priceDrawer).includes("Rejected") && !text(priceDrawer).includes("Marlow Books"), "denial stays on the price transaction in a conversation"));
assert(calls.join("|") === "deny:live-prices", "only the selected comparison is rejected");
await React.act(async () => { root.unmount(); });

calls.length = 0; rows = [mcpRow("resolved-by-refresh")];
const resolvedStore = createDecisionsStore("resolved-by-refresh");
({ host, root } = await mount(true, "en", "resolved-by-refresh", resolvedStore));
await settle(() => assert(button(host, "Approve"), "the next external proposal is ready"));
rows = [{ ...rows[0], status: "approved", result: { ok: true } }];
holdRead = true;
let resolving!: ReturnType<typeof resolvedStore.reloadDecisions>;
await React.act(async () => { resolving = resolvedStore.reloadDecisions(); });
await settle(() => assert(releaseRead, "the receipt read is pending"));
await click(button(host, "Approve"));
assert(button(host, "Approve")?.getAttribute("aria-disabled") === "true" && calls.length === 0, "the pending refresh blocks the decision");
await React.act(async () => { releaseRead?.(); await resolving; });
releaseRead = undefined;
assert(text(host).includes("Applied") && !button(host, "Approve") && calls.length === 0, "a receipt from the refresh removes the approval without submitting");
await React.act(async () => { root.unmount(); });

// A fresh tab cannot know whether a legacy server already admitted this request.
for (const capability of [undefined, false, "true", 1]) {
  calls.length = 0; rows = [mcpRow("fresh-legacy")]; receiptsCapability = capability;
  const fresh = createDecisionsStore("fresh-legacy");
  ({ host, root } = await mount(true, "en", "fresh-legacy", fresh));
  await settle(() => assert(text(host).includes("External decisions require a newer board API."), "legacy proposal explains the upgrade"));
  assert(text(host).includes("create_invoice") && host.querySelector("details"), "legacy proposal remains visible");
  assert(!text(host).includes("Decision not confirmed") && !button(host, "Check again"), "untouched proposal does not invent an ambiguous decision");
  assert(!button(host, "Approve") && !button(host, "Always allow") && !button(host, "Reject"), "legacy proposal offers no external decisions");
  assert(await fresh.decide("fresh-legacy", "approve") === "unavailable" && await fresh.decide("fresh-legacy", "deny") === "unavailable", "central decision path also fails closed");
  assert(calls.length === 0, "fresh legacy mount and attempted decisions do not mutate");
  await React.act(async () => { root.unmount(); });
}

// An upgraded list does not fence rows staged before the upgrade.
for (const marker of [undefined, false, "true", 1]) {
  calls.length = 0; receiptsCapability = true;
  rows = [{ ...mcpRow("pre-upgrade"), externalApprovalReceipts: marker }];
  const store = createDecisionsStore("pre-upgrade");
  ({ host, root } = await mount(true, "en", "pre-upgrade", store));
  await settle(() => assert(text(host).includes("check its original outcome"), "pre-upgrade row explains safe redrafting"));
  assert(!button(host, "Approve") && !button(host, "Reject") && !button(host, "Always allow"), "unfenced row has no decisions");
  assert(await store.decide("pre-upgrade", "approve") === "unavailable" && await store.decide("pre-upgrade", "deny") === "unavailable", "central guard requires the literal row marker");
  assert(calls.length === 0, "pre-upgrade row never posts");
  await React.act(async () => { root.unmount(); });
}

// A request sent by an old client remains ambiguous after the API upgrades.
calls.length = 0; receiptsCapability = true; rows = [mcpRow("old-inflight")]; losePost = true;
({ host, root } = await mount(true, "en", "old-inflight"));
await settle(() => assert(button(host, "Approve"), "initial fenced proposal"));
await click(button(host, "Approve"));
await settle(() => assert(button(host, "Check again"), "lost reply needs a check"));
rows[0].status = "pending"; rows[0].result = null; delete rows[0].externalApprovalReceipts;
await click(button(host, "Check again"));
assert(button(host, "Check again") && !button(host, "Approve") && !button(host, "Reject"), "upgraded list cannot clear an unfenced ambiguous request");
assert(calls.join("|") === "approve:old-inflight", "checking does not replay the old request");
losePost = false;
await React.act(async () => { root.unmount(); });

receiptsCapability = undefined; rows = [mcpRow("legacy-zh")];
({ host, root } = await mount(true, "zh-TW", "legacy-zh", createDecisionsStore("legacy-zh")));
await settle(() => assert(text(host).includes("外部決定需要較新版本的看板 API。"), "legacy explanation is translated"));
await React.act(async () => { root.unmount(); });


// A legacy list cannot clear an ambiguous POST; checks never grant standing permission.
calls.length = 0; rows = [mcpRow("lost")]; losePost = true; receiptsCapability = true;
({ host, root } = await mount(true, "en", "lost-conversation"));
await settle(() => assert(button(host, "Always allow"), "lost POST card loaded"));
const lostDetails = host.querySelector("details")!;
lostDetails.open = true;
assert(text(lostDetails.querySelector("summary")) === "Show input" && text(lostDetails).includes("Marlow Books"), "input can be inspected before deciding");
await click(button(host, "Always allow"));
await settle(() => assert(text(host).includes("Decision not confirmed") && button(host, "Check again"), "unconfirmed decision offers a check"));
assert(!button(host, "Approve") && !button(host, "Reject") && !button(host, "Always allow"), "unconfirmed decision cannot be resubmitted");
assert(host.querySelector("details") === lostDetails && lostDetails.open && text(lostDetails).includes("Marlow Books") && text(host).includes("mcp.acme.example"), "lost response keeps the exact input disclosure open and destination visible");
assert(!text(host).includes("Approval recorded") && !text(host).includes("Tool execution unconfirmed") && host.querySelectorAll("summary").length === 1, "local unknown does not invent an outcome or duplicate the disclosure");
const beforeCheck = reads;
rows[0].status = "pending";
rows[0].result = null;
receiptsCapability = undefined;
await click(button(host, "Check again"));
assert(text(host).includes("Decision not confirmed") && !button(host, "Approve") && !button(host, "Always allow") && !button(host, "Reject"), "a pending reread does not establish that the previous POST cannot complete");
rows[0].status = "approved";
rows[0].result = { ok: true };
losePost = false;
await click(button(host, "Check again"));
await settle(() => assert(text(host).includes("Approval recorded") && text(host).includes("Applied"), "check updates the same receipt"));
assert(reads === beforeCheck + 2 && calls.join("|") === "approve:lost", "both checks only read; no standing permission write");
await React.act(async () => { root.unmount(); });

// A 2xx inline decision doesn't prove its outcome if the next list omits the receipt.
calls.length = 0; rows = [mcpRow("absent-after-approval")]; omitPostReceipt = true; receiptsCapability = true;
const [eventualReceipt] = rows;
const missingSettlementStore = createDecisionsStore("absent-after-approval");
({ host, root } = await mount(true, "en", "absent-after-approval", missingSettlementStore));
await settle(() => assert(button(host, "Always allow"), "approvable compact proposal"));
await click(button(host, "Always allow"));
await settle(() => assert(text(host).includes("Its outcome is still unknown.") && button(host, "Check again"), "omitted inline settlement remains visible and unconfirmed"));
assert(!button(host, "Approve") && !button(host, "Always allow") && !button(host, "Reject"), "missing compact receipt has no decision actions");
const missingCheck = button(host, "Check again")!;
missingCheck.focus();
holdRead = true;
await click(missingCheck);
assert(missingCheck.getAttribute("aria-busy") === "true", "the missing receipt check is held in flight");
rows = [eventualReceipt]; omitPostReceipt = false;
await React.act(async () => { await missingSettlementStore.reloadDecisions(); });
await settle(() => assert(text(host).includes("Approval recorded") && text(host).includes("Applied") && !button(host, "Check again"), "a confirmed provider receipt replaces the local unknown state"));
await settle(() => assert(document.activeElement === host.querySelector("summary"), "ambient confirmation moves focus to the receipt disclosure before the check settles"));
rows = [];
await React.act(async () => { await missingSettlementStore.reloadDecisions(); });
assert(!button(host, "Check again") && !text(host).includes("Its outcome is still unknown."), "later omission does not bring back the old unknown state during a held check");
await React.act(async () => { releaseRead!(); });
assert(!button(host, "Check again") && !text(host).includes("Its outcome is still unknown."), "the superseded check cannot restore the retired fallback");
assert(calls.join("|") === "approve:absent-after-approval", "no replay or standing grant after an unconfirmed POST");
await React.act(async () => { root.unmount(); });

// The current API permits explicit review after a plain pending check, but never resends.
calls.length = 0; rows = [mcpRow("recover")]; losePost = true; receiptsCapability = true;
({ host, root } = await mount(true, "en", "recover-conversation"));
await settle(() => assert(button(host, "Always allow"), "proposal loaded with server receipt capability"));
await click(button(host, "Always allow"));
await settle(() => assert(button(host, "Check again"), "lost response requires check"));
rows[0].status = "pending"; rows[0].result = null;
receiptsCapability = "true";
await click(button(host, "Check again"));
assert(!button(host, "Approve") && button(host, "Check again"), "malformed capability cannot clear ambiguity");
receiptsCapability = true;
button(host, "Check again")!.focus();
await click(button(host, "Check again"));
await settle(() => assert(button(host, "Approve") && button(host, "Always allow") && button(host, "Reject"), "capable plain pending check restores explicit review"));
await settle(() => assert(document.activeElement === host.querySelector("summary"), "focus returns to the input disclosure when Check disappears"));
assert(!text(host).includes("nothing ran") && !text(host).includes("Nothing was submitted"), "pending check makes no claim about a racing request");
assert(calls.join("|") === "approve:recover" && readQueries[readQueries.length - 1] === "?conversation=recover-conversation", "checks are scoped reads, not resends or standing grants");
losePost = false;
await React.act(async () => { root.unmount(); });

// A fresh store reads the durable provider marker without a browser receipt.
calls.length = 0;
const durableFixture = JSON.parse(require("fs").readFileSync(
  `${process.cwd()}/tests/fixtures/chat-cards/external-approval-receipt.json`, "utf8",
));
receiptsCapability = durableFixture.external_approval_receipts;
rows = JSON.parse(JSON.stringify(durableFixture.actions));
({ host, root } = await mount(true, "en", "reload-conversation", createDecisionsStore("reload-conversation")));
await settle(() => assert(button(host, "Check again") && !button(host, "Approve") && !button(host, "Reject") && !button(host, "Always allow"), "new store cannot decide a durable pending marker"));
await React.act(async () => { root.unmount(); });
const durableStore = createDecisionsStore("reload-conversation");
({ host, root } = await mount(true, "en", "reload-conversation", durableStore));
await settle(() => assert(button(host, "Check again") && !button(host, "Approve"), "durable fixture stays read-only in another fresh store"));
const durableCheck = button(host, "Check again")!;
durableCheck.focus();
holdRead = true;
const beforeDurableRead = reads;
const activate = () => durableCheck.dispatchEvent(new MouseEvent("click", { bubbles: true }));
await React.act(async () => { activate(); activate(); });
assert(reads === beforeDurableRead + 1 && releaseRead, "only one scoped check while the list is in flight");
assert(document.activeElement === durableCheck && durableCheck.getAttribute("aria-disabled") === "true", "the pending check stays focused and announces that it cannot be activated");
await React.act(async () => { releaseRead!(); });
await settle(() => assert(button(host, "Check again") === durableCheck && document.activeElement === durableCheck, "refreshing the unchanged receipt keeps focus on Check again"));
assert(calls.length === 0 && text(host).includes("Decision not confirmed"), "durable marker remains read-only");
const durableRows = rows;
rows = [];
await click(durableCheck);
await settle(() => assert(text(host).includes("Its outcome is still unknown.") && button(host, "Check again") === durableCheck && document.activeElement === durableCheck, "a missing receipt remains unknown and checkable without losing focus"));
assert(!button(host, "Approve") && !button(host, "Reject"), "a missing receipt cannot be decided");
holdRead = true;
await React.act(async () => { activate(); });
rows = durableRows;
await React.act(async () => { await durableStore.reloadDecisions(); });
rows = [];
await React.act(async () => { await durableStore.reloadDecisions(); });
assert(durableCheck.isConnected && document.activeElement === durableCheck, "ambient restore and omission cannot remove a focused check still in flight");
await React.act(async () => { releaseRead!(); });
await settle(() => assert(button(host, "Check again") === durableCheck && document.activeElement === durableCheck, "a superseded check still preserves focus"));
rows = durableRows;
rows[0].status = "approved";
rows[0].result = { ok: false, code: "uncertain" };
await click(button(host, "Check again"));
await settle(() => assert(text(host).includes("Approval recorded") && button(host, "Check again"), "confirmed decision does not imply execution succeeded"));
assert(calls.length === 0, "no approval or standing grant on status reads");
await React.act(async () => { root.unmount(); });

// Blocked browser storage does not prevent a normal server-fenced approval.
calls.length = 0;
rows = [mcpRow("storage-blocked")];
({ host, root } = await mount(true, "en", "storage-conversation"));
await settle(() => assert(button(host, "Approve"), "proposal visible before storage denial"));
const storageDescriptor = Object.getOwnPropertyDescriptor(win, "sessionStorage");
Object.defineProperty(win, "sessionStorage", {
  configurable: true,
  get: () => { throw new Error("storage denied"); },
});
try {
  await click(button(host, "Approve"));
  await settle(() => assert(calls.join("|") === "approve:storage-blocked" && text(host).includes("Approval recorded"), "approval works with blocked browser storage"));
} finally {
  if (storageDescriptor) Object.defineProperty(win, "sessionStorage", storageDescriptor);
  else Reflect.deleteProperty(win, "sessionStorage");
}
await React.act(async () => { root.unmount(); });

// Acknowledgement and uncertain provider execution remain distinct, including after remount.
calls.length = 0; rows = [mcpRow("uncertain")]; uncertainExecution = true;
({ host, root } = await mount(true, "en", "uncertain-conversation"));
await settle(() => assert(button(host, "Approve"), "uncertain execution card loaded"));
await click(button(host, "Approve"));
await settle(() => assert(text(host).includes("Approval recorded") && text(host).includes("Tool execution unconfirmed"), "acknowledged approval is not execution success"));
await React.act(async () => { root.unmount(); });
({ host, root } = await mount(true, "en", "uncertain-conversation"));
await settle(() => assert(text(host).includes("Tool execution unconfirmed") && button(host, "Check again"), "history offers a check after remount"));
const updates = host.querySelector<HTMLDetailsElement>(".app-decision-history")!;
updates.open = true;
const historicInput = updates.querySelector<HTMLDetailsElement>("li details")!;
historicInput.open = true;
assert(text(updates).includes("mcp.acme.example") && text(historicInput.querySelector("pre")).includes("Marlow Books"), "a settled uncertain receipt still has the scoped host and exact input on remount");
assert([...host.querySelectorAll("button")].filter((b) => text(b) === "Check again").length === 1, "only one status check for the history receipt");
holdRead = true;
await React.act(async () => { win.dispatchEvent(new win.Event("focus")); });
assert(releaseRead, "older ambient read is in flight");
rows[0].result = { ok: true };
const beforeExecutionCheck = reads;
await click(button(host, "Check again"));
await settle(() => assert(text(host).includes("Approval recorded") && text(host).includes("Applied") && !text(host).includes("Tool execution unconfirmed"), "history updates to provider success"));
await React.act(async () => { releaseRead!(); });
await flush();
assert(text(host).includes("Applied") && !text(host).includes("Tool execution unconfirmed"), "older ambient response cannot overwrite the checked receipt");
assert(readQueries[readQueries.length - 1] === "?conversation=uncertain-conversation", "check retains conversation scope");
assert(reads === beforeExecutionCheck + 1 && calls.join("|") === "approve:uncertain", "execution check only reads");
uncertainExecution = false;
await React.act(async () => { root.unmount(); });

// A durable pending provider uncertainty survives remount and can only be checked.
calls.length = 0;
rows = [{ ...mcpRow("pending-uncertain"), result: { ok: false, code: "uncertain", retry: true } }];
({ host, root } = await mount(true, "en", "pending-uncertain-conversation"));
await settle(() => assert(text(host).includes("Decision not confirmed") && text(host).includes("Tool execution unconfirmed") && button(host, "Check again"), "durable pending uncertainty is not fresh approval"));
assert(!button(host, "Approve") && !button(host, "Always allow") && !button(host, "Reject"), "durable uncertainty blocks all mutations");
await React.act(async () => { root.unmount(); });
({ host, root } = await mount(true, "en", "pending-uncertain-conversation"));
await settle(() => assert(text(host).includes("Tool execution unconfirmed") && button(host, "Check again"), "pending uncertainty survives remount"));
assert(text(host).includes("mcp.acme.example") && text(host.querySelector("details")).includes("Marlow Books"), "pending uncertainty retains destination and input");
const pendingReads = reads;
await click(button(host, "Check again"));
assert(reads === pendingReads + 1 && calls.length === 0 && !button(host, "Approve") && !button(host, "Reject") && !button(host, "Always allow"), "still uncertain check performs only a GET");
rows[0].status = "approved";
rows[0].result = { ok: true };
await click(button(host, "Check again"));
await settle(() => assert(text(host).includes("Approval recorded") && text(host).includes("Applied"), "definitive reread shows authoritative outcome"));
assert(calls.length === 0 && readQueries[readQueries.length - 1] === "?conversation=pending-uncertain-conversation", "checks remain scoped and do not mutate");
await React.act(async () => { root.unmount(); });

// zh-TW render.
rows = [mcpRow("a7")];
({ host, root } = await mount(true, "zh-TW", "c7"));
await settle(() => assert(button(host, "一律允許") && button(host, "核准") && button(host, "拒絕"), "zh-TW buttons: " + text(host)));
assert(text(host).includes("要在 Acme Billing 執行 create_invoice 嗎？") && text(host).includes("顯示輸入內容"), "zh-TW title and Show input");
await React.act(async () => { root.unmount(); });
console.log("inlineToolDecision ok");
}
void main();
