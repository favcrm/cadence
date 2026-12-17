/** Pure unit tests for Cloudflare-style permission grouping/diff/presets & Stripe-style popup OAuth bridge. */
declare function require(name: string): any;

import {
  applyPermissionPreset,
  computePermissionSelectionDiff,
  computePreConsentScopes,
  groupOAuthScopes,
  humanizeOAuthScope,
  openOAuthPopup,
  setModulePermissionLevel,
} from "../src/features/settings/oauthPermissions";

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(`oauthPermissions: ${msg}`);
}

function sameMembers(actual: readonly string[], expected: readonly string[]): boolean {
  if (actual.length !== expected.length) return false;
  const set = new Set(expected);
  return actual.every((item) => set.has(item));
}

function runPureTests() {
  // 1. Humanization of known FavCRM scopes + generic external MCP fallback
  const bookingsRead = humanizeOAuthScope("bookings:read");
  assert(bookingsRead.moduleKey === "bookings" && bookingsRead.verb === "read", "bookings:read parses as read");
  assert(bookingsRead.moduleLabel === "Bookings & Schedules", "bookings uses friendly label");

  const customScope = humanizeOAuthScope("billing_ledger.manage");
  assert(customScope.moduleKey === "billing_ledger" && customScope.verb === "write", "dot-notation write parses cleanly");
  assert(customScope.moduleLabel === "Billing Ledger", "unknown module falls back to Title Case");

  // 2. Grouping pairs read/write/extra into one module row and hides identity-only scopes
  const supported = [
    "openid",
    "profile",
    "bookings:read",
    "bookings:write",
    "bookings:cancel",
    "blog:read",
    "blog:write",
    "campaigns:read",
  ];
  const granted = ["openid", "profile", "bookings:read", "blog:read", "blog:write"];
  const groups = groupOAuthScopes(supported, granted);
  assert(groups.length === 3, "identity scopes omitted from module rows");
  assert(groups[0]?.moduleKey === "bookings" && groups[0].level === "read", "bookings starts at read");
  assert(groups[1]?.moduleKey === "blog" && groups[1].level === "write", "blog starts at write");
  assert(groups[2]?.moduleKey === "campaigns" && groups[2].level === "off", "campaigns starts off");

  // 3. Presets & module toggles
  const readOnlyAll = applyPermissionPreset(groups, "read_all", granted);
  assert(
    sameMembers(readOnlyAll, ["openid", "profile", "bookings:read", "blog:read", "campaigns:read"]),
    "read_all includes read scope per module + preserves identity scopes",
  );

  const readWriteAll = applyPermissionPreset(groups, "read_write_all", granted);
  assert(
    sameMembers(readWriteAll, supported),
    "read_write_all enables all module read/write/cancel scopes + preserves identity scopes",
  );

  const toggled = setModulePermissionLevel(groups, granted, "campaigns", "read");
  assert(toggled.includes("campaigns:read"), "turning campaigns on adds campaigns:read");
  const downgraded = setModulePermissionLevel(groups, toggled, "blog", "off");
  assert(!downgraded.includes("blog:read") && !downgraded.includes("blog:write"), "turning blog off removes all blog scopes");

  // 4. Diff calculation
  const diff = computePermissionSelectionDiff(granted, downgraded);
  assert(diff.dirty === true, "diff marked dirty when scopes change");
  assert(sameMembers(diff.added, ["campaigns:read"]), "diff records added scopes");
  assert(sameMembers(diff.removed, ["blog:read", "blog:write"]), "diff records removed scopes");

  // 5. Stripe-style pre-consent batching
  const batchedRead = computePreConsentScopes({
    existingScopes: ["campaigns:read"],
    requestedScopes: ["blog:read"],
    supportedScopes: supported,
    includeAllRead: true,
    includeWrite: false,
  });
  assert(
    sameMembers(batchedRead, ["campaigns:read", "blog:read", "bookings:read"]),
    "pre-consent read-all batches remaining read modules without adding writes",
  );

  const batchedWrite = computePreConsentScopes({
    existingScopes: ["campaigns:read"],
    requestedScopes: ["blog:read"],
    supportedScopes: supported,
    includeAllRead: false,
    includeWrite: true,
  });
  assert(
    sameMembers(batchedWrite, ["campaigns:read", "blog:read", "blog:write"]),
    "pre-consent write adds write scopes only for requested module when includeAllRead=false",
  );
}

function runPopupTests() {
  const { Window } = require("happy-dom");
  const win = new Window({ url: "https://demo.cadencecloud.app/settings/connections" });
  Object.defineProperty(globalThis, "window", { value: win, configurable: true, writable: true });

  // 1. Blocked popup invokes onBlocked immediately
  let blocked = false;
  win.open = () => null;
  openOAuthPopup("https://api.favcrm.io/oauth/authorize", {
    expectedOrigin: "https://demo.cadencecloud.app",
    onComplete: () => { throw new Error("should not complete when blocked"); },
    onBlocked: () => { blocked = true; },
  });
  assert(blocked, "null window.open invokes onBlocked callback");

  // 2. Ignores untrusted postMessage origins; accepts exact workspace origin and closes popup
  let popupClosed = false;
  const fakePopup = { closed: false, close: () => { popupClosed = true; } };
  win.open = () => fakePopup;
  let completed: { outcome: string; connectionId: string | null } | null = null;
  const cleanup = openOAuthPopup("https://api.favcrm.io/oauth/authorize", {
    expectedOrigin: "https://demo.cadencecloud.app",
    onComplete: (res) => { completed = res; },
  });

  win.dispatchEvent(new win.MessageEvent("message", {
    origin: "https://evil.example",
    data: { type: "agenticos:mcp-oauth-complete", toolkit: "custom_mcp", outcome: "connected", connection_id: "conn_mcp_1" },
  }));
  assert(completed === null, "postMessage from untrusted origin is ignored");

  win.dispatchEvent(new win.MessageEvent("message", {
    origin: "https://demo.cadencecloud.app",
    data: { type: "agenticos:mcp-oauth-complete", toolkit: "custom_mcp", outcome: "connected", connection_id: "conn_mcp_1" },
  }));
  assert(completed !== null && (completed as { outcome: string; connectionId: string | null }).outcome === "connected", "trusted same-origin message resolves popup");
  assert(popupClosed, "popup window closed after completion message");
  cleanup();
}

runPureTests();
runPopupTests();
console.log("oauthPermissions: ok");
