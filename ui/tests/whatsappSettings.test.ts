export {};
import {
  WhatsAppActionUncertainError,
  isMarkedWhatsAppSettingsUnsupported,
  isWhatsAppSettingsUnsupported,
  markWhatsAppSettingsUnsupported,
  parseLinkedSnapshot,
  parseWhatsAppModeParam,
  readLinkedWhatsAppStatus,
  readWhatsAppSettings,
  resetLinkedConversations,
  runLinkedWhatsAppAction,
  runOfficialWhatsAppAction,
  saveWhatsAppProvider,
  sendLinkedResetCode,
  shouldShowLinkedIdleNudge,
  whatsappSettingsSummary,
  type WhatsAppSettingsSnapshot,
} from "../src/features/workspace-apps/whatsappSettings";
import { ApiError } from "../src/lib/apiError";
import { allowPrivateReads, resetPrivateSession } from "../src/lib/privateSession";

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(msg);
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

declare function require(name: string): any;

async function flushUi(turns = 10): Promise<void> {
  for (let i = 0; i < turns; i += 1) {
    await Promise.resolve();
    await new Promise((r) => setTimeout(r, 0));
  }
}

async function testPanelOAuthRedirectAndDisconnect(): Promise<void> {
  const { Window } = require("happy-dom");
  const win = new Window({ url: "http://localhost/apps/waba?mode=official" });
  const prevDescriptors = new Map<string, PropertyDescriptor | undefined>();
  for (const name of [
    "window", "document", "Node", "Element", "HTMLElement", "HTMLInputElement",
    "HTMLTextAreaElement", "HTMLButtonElement", "navigator", "MutationObserver",
    "Event", "MouseEvent", "KeyboardEvent", "MessageEvent", "FocusEvent", "location",
  ]) {
    prevDescriptors.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, {
      value: name === "window" ? win : win[name],
      configurable: true,
      writable: true,
    });
  }
  const prevActEnv = Object.getOwnPropertyDescriptor(globalThis, "IS_REACT_ACT_ENVIRONMENT");
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true, configurable: true, writable: true });

  const loader = require("module");
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.apply(this, arguments);
  };

  const originalFetch = globalThis.fetch;
  const originalAssign = win.location.assign;
  let getCount = 0;
  let officialBindingStatus: "none" | "active" | "revoked" = "none";
  let officialConnected = false;
  let settingsChangedCount = 0;
  let disconnectMode: "refused" | "partial" | "ok" = "refused";
  const assignCalls: string[] = [];
  let lastConnectBody: string | undefined;

  try {
    Object.defineProperty(win.location, "assign", {
      configurable: true,
      writable: true,
      value: (url: string | URL) => {
        assignCalls.push(String(url));
      },
    });

    const currentSnapshot = () => ({
      viewer_role: "owner",
      active_provider: "official",
      reply_mode: "copilot",
      settings_revision: 4,
      linked: { available: true, granted: true, state: "idle", connected: false, qr: null },
      official: {
        available: true,
        enabled: true,
        paused: false,
        connected: officialConnected,
        binding_status: officialBindingStatus,
        company_name: officialBindingStatus === "active" ? "Demo Business" : null,
        display_phone_number: officialConnected ? "+852 5555 0148" : null,
        verified_name: officialConnected ? "Demo Business" : null,
        waba_id: officialConnected ? "waba_1" : null,
        phone_number_id: officialConnected ? "pn_1" : null,
        webhook: null,
        observed_at: "2026-11-25T12:00:00Z",
      },
    });

    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
      if (url.endsWith("/api/apps/install_panel/whatsapp-settings")) {
        getCount += 1;
        return jsonResponse(currentSnapshot());
      }
      if (url.endsWith("/api/apps/install_panel/whatsapp-settings/official/connect")) {
        lastConnectBody = typeof init?.body === "string" ? init.body : undefined;
        return jsonResponse({ url: "https://portal.favcrm.example.test/wa/connect?token=ok", expires_at: "2026-11-25T13:00:00Z" });
      }
      if (url.endsWith("/api/apps/install_panel/whatsapp-settings/official/disconnect")) {
        if (disconnectMode === "refused") {
          return jsonResponse({
            disconnected: false,
            favcrm_revoked: false,
            official: currentSnapshot().official,
          });
        }
        if (disconnectMode === "partial") {
          return jsonResponse({
            disconnected: true,
            favcrm_revoked: false,
            official: { ...currentSnapshot().official, connected: false, binding_status: "revoked" },
          });
        }
        return jsonResponse({
          disconnected: true,
          favcrm_revoked: true,
          official: {
            available: true,
            enabled: true,
            paused: false,
            connected: false,
            binding_status: "revoked",
            company_name: null,
            display_phone_number: null,
            verified_name: null,
            waba_id: null,
            phone_number_id: null,
            webhook: null,
            observed_at: "2026-11-25T12:05:00Z",
          },
        });
      }
      return jsonResponse({}, 404);
    }) as typeof fetch;

    const React = require("react") as typeof import("react");
    const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
    const { LocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
    const WhatsAppSettingsPanel = (
      require("../src/features/workspace-apps/WhatsAppSettingsPanel") as typeof import("../src/features/workspace-apps/WhatsAppSettingsPanel")
    ).default;

    const container = document.createElement("div");
    document.body.appendChild(container);
    let root = createRoot(container);

    try {
      await React.act(async () => {
        root.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(WhatsAppSettingsPanel, {
              installId: "install_panel",
              initialMode: "official",
              onUnsupported: () => {},
              onSettingsChanged: () => {
                settingsChangedCount += 1;
              },
            }),
          ),
        );
        await flushUi();
      });

      const buttonWith = (text: string) =>
        [...container.querySelectorAll("button")].find((b) => b.textContent?.includes(text)) as HTMLButtonElement | undefined;

      assert(!container.querySelector("input[type='text']"), "no manual FavCRM Company ID input renders");
      const connectBtn = buttonWith("Connect with FavCRM");
      assert(connectBtn, "1-click Connect with FavCRM button renders for unlinked workspace");

      await React.act(async () => {
        connectBtn.click();
        await flushUi();
      });

      assert(
        assignCalls.length === 1 &&
          assignCalls[0] === "https://portal.favcrm.example.test/wa/connect?token=ok" &&
          lastConnectBody === JSON.stringify({ return_to: "http://localhost/apps/waba?mode=official" }),
        "Connect with FavCRM sends return_to and redirects current tab to validated HTTPS URL",
      );
      assert(container.textContent?.includes("Continue setup in FavCRM"), "auth fallback link renders after connect");

      // Retained fallback popup message/focus handlers reject untrusted origins and refresh on focus
      const getsBeforeEvil = getCount;
      await React.act(async () => {
        win.dispatchEvent(
          new win.MessageEvent("message", {
            origin: "https://evil.example.test",
            data: { type: "favcrm:whatsapp-connected" },
          }),
        );
        win.dispatchEvent(
          new win.MessageEvent("message", {
            origin: "https://portal.favcrm.example.test",
            data: { type: "favcrm:unrelated" },
          }),
        );
        await flushUi();
      });
      assert(getCount === getsBeforeEvil, "untrusted origins and unrelated messages are ignored");

      await React.act(async () => {
        win.dispatchEvent(new win.FocusEvent("focus"));
        await flushUi();
      });
      assert(getCount === getsBeforeEvil + 1, "window focus triggers silent snapshot re-read");

      officialBindingStatus = "active";
      officialConnected = true;
      const changedBeforeMessage = settingsChangedCount;
      await React.act(async () => {
        win.dispatchEvent(
          new win.MessageEvent("message", {
            origin: "https://portal.favcrm.example.test",
            data: { type: "favcrm:whatsapp-connected" },
          }),
        );
        await flushUi();
      });
      assert(
        container.textContent?.includes("Official WhatsApp connected.") &&
          !container.textContent?.includes("Continue setup in FavCRM") &&
          settingsChangedCount > changedBeforeMessage,
        "trusted favcrm:whatsapp-connected message flips connected state and clears auth banner",
      );

      // Re-mount simulating ?aos_connect=linked_needs_number + owner Linked · Needs number state
      officialBindingStatus = "active";
      officialConnected = false;
      win.history.replaceState(null, "", "/apps/waba?mode=official&aos_connect=linked_needs_number");
      const changedBeforeNeedsNum = settingsChangedCount;

      React.act(() => { root.unmount(); });
      root = createRoot(container);
      await React.act(async () => {
        root.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(WhatsAppSettingsPanel, {
              installId: "install_panel",
              initialMode: "official",
              onUnsupported: () => {},
              onSettingsChanged: () => {
                settingsChangedCount += 1;
              },
            }),
          ),
        );
        await flushUi();
      });
      assert(
        !win.location.search.includes("aos_connect") &&
          container.textContent?.includes("FavCRM workspace linked. Finish setting up your WhatsApp number in FavCRM.") &&
          settingsChangedCount > changedBeforeNeedsNum &&
          container.textContent?.includes("Set up your WhatsApp number"),
        "aos_connect=linked_needs_number shows notice, strips query, refreshes settings, and renders Needs number card",
      );
      const setupNumberBtn = buttonWith("Set up WhatsApp number in FavCRM");
      const needsNumRescopeBtn = buttonWith("Rescope");
      const needsNumDisconnectBtn = buttonWith("Disconnect");
      assert(
        setupNumberBtn && needsNumRescopeBtn && needsNumDisconnectBtn,
        "owner Linked · Needs number state renders setup link CTA, Rescope, and Disconnect",
      );
      await React.act(async () => {
        setupNumberBtn.click();
        await flushUi();
      });
      assert(
        assignCalls.at(1) === "https://portal.favcrm.example.test/wa/connect?token=ok" &&
          lastConnectBody === JSON.stringify({ return_to: "http://localhost/apps/waba?mode=official" }),
        "Set up WhatsApp number in FavCRM initiates OAuth redirect with return_to",
      );

      // Re-mount simulating ?aos_connect=cancelled
      officialBindingStatus = "none";
      officialConnected = false;
      win.history.replaceState(null, "", "/apps/waba?mode=official&aos_connect=cancelled");
      const changedBeforeCancelled = settingsChangedCount;
      React.act(() => { root.unmount(); });
      root = createRoot(container);
      await React.act(async () => {
        root.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(WhatsAppSettingsPanel, {
              installId: "install_panel",
              initialMode: "official",
              onUnsupported: () => {},
              onSettingsChanged: () => {
                settingsChangedCount += 1;
              },
            }),
          ),
        );
        await flushUi();
      });
      assert(
        !win.location.search.includes("aos_connect") &&
          container.textContent?.includes("FavCRM connection was cancelled.") &&
          settingsChangedCount === changedBeforeCancelled,
        "aos_connect=cancelled shows cancellation notice and strips query parameter",
      );

      // Re-mount simulating ?aos_connect=failed
      win.history.replaceState(null, "", "/apps/waba?mode=official&aos_connect=failed");
      const changedBeforeFailed = settingsChangedCount;
      React.act(() => { root.unmount(); });
      root = createRoot(container);
      await React.act(async () => {
        root.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(WhatsAppSettingsPanel, {
              installId: "install_panel",
              initialMode: "official",
              onUnsupported: () => {},
              onSettingsChanged: () => {
                settingsChangedCount += 1;
              },
            }),
          ),
        );
        await flushUi();
      });
      assert(
        !win.location.search.includes("aos_connect") &&
          container.textContent?.includes("Could not complete FavCRM connection. Please try again.") &&
          settingsChangedCount === changedBeforeFailed,
        "aos_connect=failed shows error notice and strips query parameter",
      );

      // Re-mount simulating OAuth callback return with ?aos_connect=connected
      officialBindingStatus = "active";
      officialConnected = true;
      win.history.replaceState(null, "", "/apps/waba?mode=official&aos_connect=connected");
      const changedBeforeMount = settingsChangedCount;

      React.act(() => { root.unmount(); });
      root = createRoot(container);
      await React.act(async () => {
        root.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(WhatsAppSettingsPanel, {
              installId: "install_panel",
              initialMode: "official",
              onUnsupported: () => {},
              onSettingsChanged: () => {
                settingsChangedCount += 1;
              },
            }),
          ),
        );
        await flushUi();
      });

      assert(
        !win.location.search.includes("aos_connect") &&
          container.textContent?.includes("Official WhatsApp connected.") &&
          settingsChangedCount > changedBeforeMount,
        "aos_connect=connected shows notice, refreshes settings, and strips query parameter",
      );

      // Disconnect with disconnected=false refuses rather than claiming success
      const openDisconnectConfirm = () => buttonWith("Disconnect");
      await React.act(async () => {
        openDisconnectConfirm()!.click();
        await flushUi();
      });
      const confirmRevoke = [...container.querySelectorAll("button")].find(
        (b) => b.textContent?.includes("Disconnect") && b.className.includes("danger"),
      ) as HTMLButtonElement | undefined;
      assert(confirmRevoke, "inline disconnect confirmation button renders");

      disconnectMode = "refused";
      await React.act(async () => {
        confirmRevoke.click();
        await flushUi();
      });
      assert(
        container.textContent?.includes("Could not disconnect Official WhatsApp connection."),
        "disconnect with disconnected=false surfaces failure notice",
      );

      // Disconnect with disconnected=true, favcrm_revoked=false reports partial revoke warning
      disconnectMode = "partial";
      await React.act(async () => {
        buttonWith("Disconnect")!.click();
        await flushUi();
      });
      const confirmPartial = [...container.querySelectorAll("button")].find(
        (b) => b.textContent?.includes("Disconnect") && b.className.includes("danger"),
      ) as HTMLButtonElement;
      await React.act(async () => {
        confirmPartial.click();
        await flushUi();
      });
      assert(
        container.textContent?.includes("upstream FavCRM revocation could not be confirmed"),
        "disconnect with favcrm_revoked=false surfaces explicit upstream revoke warning",
      );

      // Clean end-to-end disconnect
      disconnectMode = "ok";
      officialConnected = true;
      await React.act(async () => {
        buttonWith("Refresh")?.click();
        await flushUi();
      });
    } finally {
      React.act(() => { root.unmount(); });
      container.remove();
    }
  } finally {
    loader.prototype.require = originalRequire;
    globalThis.fetch = originalFetch;
    Object.defineProperty(win.location, "assign", { configurable: true, writable: true, value: originalAssign });
    for (const [name, desc] of prevDescriptors.entries()) {
      if (desc) Object.defineProperty(globalThis, name, desc);
      else delete (globalThis as Record<string, unknown>)[name];
    }
    if (prevActEnv) Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", prevActEnv);
    else delete (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT;
  }
}

async function main() {
  allowPrivateReads();

  // 1. Mode param + QR owner/member normalization
  assert(parseWhatsAppModeParam("linked") === "linked", "linked param parses");
  assert(parseWhatsAppModeParam("official") === "official", "official param parses");
  assert(parseWhatsAppModeParam("other") === null, "unknown mode param rejected");
  assert(parseWhatsAppModeParam(null) === null, "null mode param stays null");

  const memberParsed = parseLinkedSnapshot(
    { available: true, granted: true, state: "pairing", connected: false, qr: "LEAKED_SECRET" },
    "member",
  );
  assert(memberParsed.available && memberParsed.qr === null, "member parser strips QR unconditionally");

  const ownerParsed = parseLinkedSnapshot(
    { available: true, granted: true, state: "pairing", connected: false, qr: "OWNER_SECRET_QR" },
    "owner",
  );
  assert(ownerParsed.available && ownerParsed.qr === "OWNER_SECRET_QR", "owner pairing keeps QR");

  let bogusStateRejected = false;
  try {
    parseLinkedSnapshot(
      { available: true, granted: true, state: "bogus_state", connected: false, qr: null },
      "owner",
    );
  } catch {
    bogusStateRejected = true;
  }
  assert(bogusStateRejected, "unknown linked state fails closed");

  let missingLinkedBooleansRejected = false;
  try {
    parseLinkedSnapshot({ available: true, state: "idle" }, "owner");
  } catch {
    missingLinkedBooleansRejected = true;
  }
  assert(missingLinkedBooleansRejected, "linked snapshot missing booleans fails closed");

  // 2. Host read/write transport guarantees + 404/501 detection + timeout uncertain recovery
  const seenRequests: Array<{ url: string; method: string; cache?: RequestCache; credentials?: RequestCredentials; contentType?: string; body?: string }> = [];
  const originalFetch = globalThis.fetch;

  try {
    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
      const headers = new Headers(init?.headers);
      seenRequests.push({
        url,
        method: init?.method ?? "GET",
        cache: init?.cache,
        credentials: init?.credentials,
        contentType: headers.get("Content-Type") ?? undefined,
        body: typeof init?.body === "string" ? init.body : undefined,
      });

      if (url.endsWith("/api/apps/install_waba/whatsapp-settings")) {
        return jsonResponse({
          viewer_role: "owner",
          active_provider: "linked",
          reply_mode: "copilot",
          settings_revision: 2,
          linked: {
            available: true,
            granted: true,
            state: "pairing",
            connected: false,
            qr: "OWNER_QR_PAYLOAD",
          },
          official: {
            available: true,
            enabled: true,
            paused: false,
            connected: false,
            binding_status: "none",
            company_name: null,
            display_phone_number: null,
            verified_name: null,
            waba_id: null,
            phone_number_id: null,
            webhook: null,
            observed_at: null,
          },
        });
      }
      if (url.endsWith("/api/apps/install_member/whatsapp-settings")) {
        return jsonResponse({
          viewer_role: "member",
          active_provider: "linked",
          reply_mode: "copilot",
          settings_revision: 2,
          linked: {
            available: true,
            granted: true,
            state: "pairing",
            connected: false,
            qr: "SHOULD_BE_STRIPPED",
          },
          official: { available: false, error_code: "not_found" },
        });
      }
      if (url.endsWith("/api/apps/install_old/whatsapp-settings")) {
        return jsonResponse({ error: "Not found" }, 404);
      }
      if (url.endsWith("/api/apps/install_waba/whatsapp-settings/provider")) {
        return jsonResponse({ error: { code: "revision_conflict", message: "Stale revision" } }, 409);
      }
      if (url.endsWith("/api/apps/install_waba/whatsapp-settings/linked/start")) {
        return await new Promise<Response>((_, reject) => {
          init?.signal?.addEventListener("abort", () => {
            reject(new DOMException("Aborted", "AbortError"));
          });
        });
      }
      if (url.endsWith("/api/apps/install_unsafe_official/whatsapp-settings/official/connect")) {
        return jsonResponse({ url: "javascript:alert(1)", expires_at: null });
      }
      if (url.endsWith("/api/apps/install_null_official/whatsapp-settings/official/connect")) {
        return jsonResponse({ url: null, expires_at: null });
      }
      if (url.endsWith("/api/apps/install_bad_role/whatsapp-settings")) {
        return jsonResponse({
          viewer_role: "admin",
          active_provider: "linked",
          reply_mode: "copilot",
          settings_revision: 1,
          linked: { available: false, error_code: "not_granted" },
          official: { available: false, error_code: "not_found" },
        });
      }
      if (url.endsWith("/api/apps/install_waba/whatsapp-settings/official/connect")) {
        return jsonResponse({ url: "https://portal.favcrm.example.test/wa/connect?token=ok", expires_at: "2026-11-23T12:00:00Z" });
      }
      if (url.endsWith("/api/apps/install_waba/whatsapp-settings/official/rescope")) {
        return jsonResponse({
          official: {
            available: true,
            enabled: true,
            paused: false,
            connected: true,
            binding_status: "active",
            company_name: "Demo Business",
          },
        });
      }
      if (url.endsWith("/api/apps/install_waba/whatsapp-settings/official/disconnect")) {
        return jsonResponse({
          disconnected: true,
          favcrm_revoked: true,
          official: {
            available: true,
            enabled: true,
            paused: false,
            connected: false,
            binding_status: "revoked",
            company_name: null,
          },
        });
      }
      return jsonResponse({}, 500);
    }) as typeof fetch;

    const ownerSnap = await readWhatsAppSettings("install_waba");
    assert(ownerSnap.viewer_role === "owner" && ownerSnap.linked.available && ownerSnap.linked.qr === "OWNER_QR_PAYLOAD", "owner read returns pairing QR");
    assert(seenRequests[0]?.cache === "no-store" && seenRequests[0]?.credentials === "same-origin", "read sends no-store + same-origin");

    const memberSnap = await readWhatsAppSettings("install_member");
    assert(memberSnap.viewer_role === "member" && memberSnap.linked.available && memberSnap.linked.qr === null, "member read strips QR defensively");

    let badPathRejected = false;
    try {
      await readWhatsAppSettings("../escape");
    } catch {
      badPathRejected = true;
    }
    assert(badPathRejected, "unsafe installId rejected before fetch");

    let unsupportedCaught = false;
    try {
      await readWhatsAppSettings("install_old");
    } catch (err) {
      unsupportedCaught = isWhatsAppSettingsUnsupported(err);
    }
    assert(unsupportedCaught, "404 triggers graceful older-board fallback detection");
    assert(isWhatsAppSettingsUnsupported(new ApiError("Not implemented", 501)), "501 also triggers fallback");

    let conflictCode: string | undefined;
    try {
      await saveWhatsAppProvider("install_waba", "official", 1);
    } catch (err) {
      conflictCode = err instanceof ApiError ? err.code : undefined;
    }
    assert(conflictCode === "revision_conflict", "provider conflict propagates revision_conflict");
    const putReq = seenRequests.find((r) => r.method === "PUT");
    assert(putReq?.contentType === "application/json" && putReq.body === JSON.stringify({ provider: "official", expected_revision: 1 }), "PUT sends exact Content-Type and expected_revision");

    let uncertainCaught = false;
    try {
      await runLinkedWhatsAppAction("install_waba", "start", { timeoutMs: 15 });
    } catch (err) {
      uncertainCaught = err instanceof WhatsAppActionUncertainError;
    }
    assert(uncertainCaught, "aborted timeout raises WhatsAppActionUncertainError");

    let unsafeUrlRejected = false;
    try {
      await runOfficialWhatsAppAction("install_unsafe_official", "connect");
    } catch {
      unsafeUrlRejected = true;
    }
    assert(unsafeUrlRejected, "non-HTTPS Official connect link is rejected");

    let nullUrlRejected = false;
    try {
      await runOfficialWhatsAppAction("install_null_official", "connect");
    } catch {
      nullUrlRejected = true;
    }
    assert(nullUrlRejected, "missing/null Official connect link fails closed");

    let badRoleRejected = false;
    try {
      await readWhatsAppSettings("install_bad_role");
    } catch {
      badRoleRejected = true;
    }
    assert(badRoleRejected, "malformed viewer_role fails closed");

    const officialOk = await runOfficialWhatsAppAction("install_waba", "connect", {
      returnTo: "https://demo.cadencecloud.app/apps/waba?mode=official",
    });
    const connectReq = [...seenRequests].reverse().find((r) => r.url.endsWith("/official/connect"));
    assert(
      officialOk.connect?.url === "https://portal.favcrm.example.test/wa/connect?token=ok" &&
        connectReq?.body === JSON.stringify({ return_to: "https://demo.cadencecloud.app/apps/waba?mode=official" }),
      "valid HTTPS Official connect URL accepted and forwards return_to",
    );

    const rescopeOk = await runOfficialWhatsAppAction("install_waba", "rescope");
    assert(rescopeOk.official?.available && rescopeOk.official.binding_status === "active", "Official rescope refreshes snapshot");

    const disconnectOk = await runOfficialWhatsAppAction("install_waba", "disconnect");
    assert(disconnectOk.disconnected === true && disconnectOk.favcrm_revoked === true && disconnectOk.official?.available && disconnectOk.official.binding_status === "revoked", "Official disconnect returns revoked snapshot");

    // 3. Idle nudge + ManageApp summary helpers + private session reset
    const runningLinkedOfficialFocus: WhatsAppSettingsSnapshot = {
      viewer_role: "owner",
      active_provider: "official",
      reply_mode: "copilot",
      settings_revision: 3,
      linked: { available: true, granted: true, state: "connected", connected: true, qr: null },
      official: {
        available: true,
        enabled: true,
        paused: false,
        connected: true,
        binding_status: "active",
        company_name: "Alpha Co",
        display_phone_number: "+852 5555 0148",
        verified_name: "Alpha Co",
        waba_id: "waba_1",
        phone_number_id: "pn_1",
        webhook: null,
        observed_at: null,
      },
    };
    assert(shouldShowLinkedIdleNudge(runningLinkedOfficialFocus, "official", false), "owner viewing official while linked connected sees idle pause nudge");
    assert(!shouldShowLinkedIdleNudge(runningLinkedOfficialFocus, "official", true), "dismissed nudge stays hidden");
    assert(!shouldShowLinkedIdleNudge({ ...runningLinkedOfficialFocus, viewer_role: "member" }, "official", false), "members do not see pause nudge");
    assert(!shouldShowLinkedIdleNudge(runningLinkedOfficialFocus, "linked", false), "linked view hides switch nudge");

    const sumOfficial = whatsappSettingsSummary(runningLinkedOfficialFocus);
    assert(sumOfficial.activeMode === "official" && sumOfficial.statusTone === "ok" && sumOfficial.statusLabel === "Connected", "summary projects connected official");
    const sumPausedLinked = whatsappSettingsSummary({
      ...runningLinkedOfficialFocus,
      active_provider: "linked",
      linked: { available: true, granted: true, state: "stopped", connected: false, qr: null },
    });
    assert(sumPausedLinked.activeMode === "linked" && sumPausedLinked.statusTone === "muted" && sumPausedLinked.statusLabel === "Paused", "summary projects stopped linked");
    const sumNeverLinked = whatsappSettingsSummary({
      ...runningLinkedOfficialFocus,
      active_provider: "linked",
      linked: { available: true, granted: true, state: "stopped", connected: false, qr: null, has_credentials: false },
    });
    assert(sumNeverLinked.activeMode === "linked" && sumNeverLinked.statusTone === "muted" && sumNeverLinked.statusLabel === "Not linked", "summary projects never-linked stopped as Not linked");

    markWhatsAppSettingsUnsupported("install_old");
    assert(isMarkedWhatsAppSettingsUnsupported("install_old"), "unsupported install cached");
    resetPrivateSession();
    allowPrivateReads();
    assert(!isMarkedWhatsAppSettingsUnsupported("install_old"), "private session reset clears unsupported install cache");
  } finally {
    globalThis.fetch = originalFetch;
  }

  await testLinkedQrAndResetConversationsPanel();
  await testPanelOAuthRedirectAndDisconnect();
  console.log("whatsappSettings tests passed");
}

async function testLinkedQrAndResetConversationsPanel(): Promise<void> {
  const { Window } = require("happy-dom");
  const win = new Window({ url: "http://localhost/apps/waba?mode=linked" });
  const prevDescriptors = new Map<string, PropertyDescriptor | undefined>();
  for (const name of [
    "window", "document", "Node", "Element", "HTMLElement", "HTMLInputElement",
    "HTMLTextAreaElement", "HTMLButtonElement", "navigator", "MutationObserver",
    "Event", "MouseEvent", "KeyboardEvent", "MessageEvent", "FocusEvent", "location",
  ]) {
    prevDescriptors.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, {
      value: name === "window" ? win : win[name],
      configurable: true,
      writable: true,
    });
  }
  const prevActEnv = Object.getOwnPropertyDescriptor(globalThis, "IS_REACT_ACT_ENVIRONMENT");
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true, configurable: true, writable: true });

  const loader = require("module");
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.apply(this, arguments);
  };

  const originalFetch = globalThis.fetch;
  let viewerRole: "owner" | "member" = "owner";
  let linkedState: "stopped" | "pairing" | "connected" | "disconnected" | "reauthorization_required" = "stopped";
  let hasCredentials = false;
  let qr: string | null = null;
  let qrSeq = 0;
  let legacy404Linked = false;
  const calledUrls: string[] = [];
  let resetPayload: string | undefined;
  let clearedCount = 3;
  let otpExpiresAt = Math.floor(Date.now() / 1000) + 600;

  try {
    const linkedSnapshot = () => ({
      available: true,
      granted: true,
      state: linkedState,
      connected: linkedState === "connected",
      qr: linkedState === "pairing" ? qr : null,
      has_credentials: hasCredentials,
      ...(linkedState === "pairing" ? { qr_seq: qrSeq, qr_updated_at: 1_700_000_000_000 } : {}),
    });

    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
      calledUrls.push(url);
      if (url.endsWith("/api/apps/install_linked/whatsapp-settings/linked")) {
        if (legacy404Linked) return jsonResponse({ error: { code: "not_found" } }, 404);
        return jsonResponse({ viewer_role: viewerRole, linked: linkedSnapshot() });
      }
      if (url.endsWith("/api/apps/install_linked/whatsapp-settings")) {
        return jsonResponse({
          viewer_role: viewerRole,
          active_provider: "linked",
          reply_mode: "copilot",
          settings_revision: 1,
          linked: linkedSnapshot(),
          official: { available: false, error_code: "not_configured" },
        });
      }
      if (url.endsWith("/api/apps/install_linked/whatsapp-settings/linked/start")) {
        linkedState = "pairing";
        hasCredentials = true;
        qrSeq += 1;
        qr = `2@TESTPAIRING${qrSeq},${"A".repeat(44)},${"B".repeat(44)},${"C".repeat(44)}`;
        return jsonResponse({ linked: linkedSnapshot() });
      }
      if (url.endsWith("/api/apps/install_linked/whatsapp-settings/linked/reset")) {
        linkedState = "stopped";
        hasCredentials = false;
        qr = null;
        return jsonResponse({ linked: linkedSnapshot() });
      }
      if (url.endsWith("/api/approvals/step-up/send")) {
        return jsonResponse({
          challenge_id: "ch_11111111-1111-4111-8111-111111111111",
          expires_at: otpExpiresAt,
          email_hint: "o***@example.test",
        });
      }
      if (url.endsWith("/api/apps/install_linked/whatsapp-settings/linked/reset-conversations")) {
        resetPayload = typeof init?.body === "string" ? init.body : undefined;
        const parsed = resetPayload ? JSON.parse(resetPayload) : {};
        if (parsed.code === "000000") {
          return jsonResponse({ error: { code: "otp_invalid", message: "Invalid code" } }, 403);
        }
        return jsonResponse({ ok: true, cleared_conversations: clearedCount });
      }
      throw new Error(`Unexpected fetch in linked panel test: ${url}`);
    }) as typeof fetch;

    // 1. Legacy 404 fallback on readLinkedWhatsAppStatus
    legacy404Linked = true;
    const fallbackRes = await readLinkedWhatsAppStatus("install_linked");
    assert(fallbackRes.linked.available && fallbackRes.linked.state === "stopped", "readLinkedWhatsAppStatus falls back cleanly on 404");
    legacy404Linked = false;

    const React = require("react");
    const { createRoot } = require("react-dom/client");
    const { LocaleProvider } = require("../src/lib/locale");
    const WhatsAppSettingsPanel = require("../src/features/workspace-apps/WhatsAppSettingsPanel").default;

    const container = win.document.createElement("div");
    win.document.body.appendChild(container);
    let root = createRoot(container);
    const buttonWith = (label: string) =>
      [...container.querySelectorAll("button")].find((b: HTMLButtonElement) =>
        b.textContent?.includes(label),
      ) as HTMLButtonElement | undefined;

    try {
      await React.act(async () => {
        root.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(WhatsAppSettingsPanel, {
              installId: "install_linked",
              initialMode: "linked",
              inboxHref: "/apps/install_linked",
              onUnsupported: () => {},
            }),
          ),
        );
        await flushUi();
      });

      // Never-linked stopped state displays idle ("No device linked yet") instead of Paused, and hides Danger zone
      assert(
        container.textContent?.includes("No device linked yet") &&
          !container.textContent?.includes("Linked device is paused") &&
          !container.textContent?.includes("Danger zone"),
        "never-linked workspace shows No device linked yet and hides Danger zone",
      );

      // Start pairing -> renders 256px EC-L QR without crispEdges and without double padding
      await React.act(async () => {
        buttonWith("Link a device")!.click();
        await flushUi();
      });
      const svg = container.querySelector("svg[aria-label='WhatsApp pairing QR code']") as SVGElement | null;
      assert(
        svg !== null &&
          svg.getAttribute("width") === "256" &&
          svg.getAttribute("shape-rendering") === null &&
          container.textContent?.includes("Live · QR #1") &&
          !container.textContent?.includes("Danger zone"),
        "pairing renders 256px crisp SVG QR with live seq label and hides Danger zone",
      );

      // Generate new QR chains reset -> start cleanly and produces QR #2
      await React.act(async () => {
        buttonWith("Generate new QR")!.click();
        await flushUi();
      });
      const confirmRelink = [...container.querySelectorAll("button")].find(
        (b: HTMLButtonElement) => b.textContent === "Generate new QR" && b.className.includes("primary"),
      ) as HTMLButtonElement | undefined;
      assert(confirmRelink, "relink confirmation button renders");
      await React.act(async () => {
        confirmRelink.click();
        await flushUi();
      });
      assert(
        container.textContent?.includes("Live · QR #2"),
        "Generate new QR chains reset -> start and renders QR #2",
      );

      // Transition to connected -> Danger zone accordion appears for owner, keeps connection card visible while expanding OTP reset
      linkedState = "connected";
      qr = null;
      await React.act(async () => {
        buttonWith("Refresh")!.click();
        await flushUi();
      });
      assert(
        buttonWith("Danger zone") !== undefined && !buttonWith("Reset all conversations"),
        "owner sees collapsed Danger zone accordion in connected state",
      );
      await React.act(async () => {
        buttonWith("Danger zone")!.click();
        await flushUi();
      });
      const dangerSection = container.querySelector(".wa-danger-rows");
      const resetConvBtn = buttonWith("Reset all conversations");
      assert(
        dangerSection !== null &&
          container.textContent?.includes("Danger zone") &&
          resetConvBtn !== undefined &&
          buttonWith("Disconnect device") !== undefined,
        "owner sees Danger zone rows after expanding accordion",
      );

      await React.act(async () => {
        resetConvBtn.click();
        await flushUi();
      });
      assert(
        container.textContent?.includes("Reset all conversations?") &&
          container.textContent?.includes("Active · Messages syncing"),
        "Reset all conversations expands inline inside Danger zone without replacing connection status card",
      );
      await React.act(async () => {
        buttonWith("Send 6-digit code")!.click();
        await flushUi();
      });
      const otpInput = container.querySelector("input[aria-label='6-digit verification code']") as HTMLInputElement | null;
      const resendBtn = buttonWith("Resend in ");
      assert(
        otpInput !== null &&
          container.textContent?.includes("o***@example.test") &&
          container.textContent?.includes("Expires in ") &&
          resendBtn !== undefined &&
          resendBtn.disabled === true,
        "6-digit OTP input, expiry countdown, and 30s disabled resend cooldown render",
      );

      // Confirm reset disabled until 6 digits are entered; wrong OTP keeps focus on re-enabled OTP input
      const confirmResetBtn = buttonWith("Confirm reset")!;
      assert(confirmResetBtn.disabled === true, "Confirm reset stays disabled before 6 digits");
      const firstNativeSetter = Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")!.set!;
      await React.act(async () => {
        firstNativeSetter.call(otpInput, "000000");
        otpInput.dispatchEvent(new win.Event("input", { bubbles: true }));
        await flushUi();
      });
      await React.act(async () => {
        buttonWith("Confirm reset")!.click();
        await flushUi();
      });
      assert(
        container.textContent?.includes("That 6-digit code did not match. Check your email and try again.") &&
          otpInput.disabled === false &&
          win.document.activeElement === otpInput,
        "invalid OTP renders error and restores focus onto re-enabled OTP input",
      );

      // Paste sanitizes formatted digits ("654-321" -> "654321")
      await React.act(async () => {
        const pasteEv = new win.Event("paste", { bubbles: true, cancelable: true });
        Object.defineProperty(pasteEv, "clipboardData", {
          value: { getData: () => "654-321" },
        });
        otpInput.dispatchEvent(pasteEv);
        await flushUi();
      });
      assert(otpInput.value === "654321", "paste handler strips hyphens/spaces and keeps 6 digits");
      await React.act(async () => {
        buttonWith("Confirm reset")!.click();
        await flushUi();
      });
      const inboxLink = container.querySelector(".wa-notice a") as HTMLAnchorElement | null;
      assert(
        resetPayload === JSON.stringify({ challenge_id: "ch_11111111-1111-4111-8111-111111111111", code: "654321" }) &&
          container.textContent?.includes("Cleared 3 Linked WhatsApp conversations.") &&
          inboxLink !== null &&
          inboxLink.textContent?.includes("Open Inbox"),
        "Confirm reset posts challenge_id + 6-digit code and shows count banner + Open Inbox link",
      );

      // Zero count & singular count messages
      for (const [n, expectedText] of [
        [0, "Inbox is already empty (0 synced conversations)."],
        [1, "Cleared 1 Linked WhatsApp conversation."],
      ] as const) {
        clearedCount = n;
        otpExpiresAt = Math.floor(Date.now() / 1000) + 600;
        await React.act(async () => {
          buttonWith("Reset all conversations")!.click();
          await flushUi();
        });
        await React.act(async () => {
          buttonWith("Send 6-digit code")!.click();
          await flushUi();
        });
        const nextOtpInput = container.querySelector("input[aria-label='6-digit verification code']") as HTMLInputElement;
        const nativeSetter = Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")!.set!;
        await React.act(async () => {
          nativeSetter.call(nextOtpInput, "111222");
          nextOtpInput.dispatchEvent(new win.Event("input", { bubbles: true }));
          await flushUi();
        });
        await React.act(async () => {
          buttonWith("Confirm reset")!.click();
          await flushUi();
        });
        assert(container.textContent?.includes(expectedText), `Expected notice '${expectedText}' for count=${n}`);
      }

      // Expired challenge disables Confirm reset and shows expired notice
      otpExpiresAt = Math.floor(Date.now() / 1000) - 5;
      await React.act(async () => {
        buttonWith("Reset all conversations")!.click();
        await flushUi();
      });
      await React.act(async () => {
        buttonWith("Send 6-digit code")!.click();
        await flushUi();
      });
      assert(
        container.textContent?.includes("Code expired — send a new code.") &&
          buttonWith("Confirm reset")!.disabled === true,
        "expired OTP shows expiry notice and keeps Confirm reset disabled",
      );
      await React.act(async () => {
        buttonWith("Cancel")!.click();
        await flushUi();
      });

      // Disconnect row expands inside Danger zone without replacing connection status card
      await React.act(async () => {
        buttonWith("Disconnect device")!.click();
        await flushUi();
      });
      assert(
        container.textContent?.includes("Disconnect and unlink this device?") &&
          container.textContent?.includes("Active · Messages syncing"),
        "Disconnect inline confirm renders inside Danger zone while connection status card remains visible",
      );
      await React.act(async () => {
        buttonWith("Cancel")!.click();
        await flushUi();
      });

      // Stopped (paused) and reauthorization_required keep Danger zone visible appropriately
      for (const stateCase of ["stopped", "reauthorization_required"] as const) {
        linkedState = stateCase;
        await React.act(async () => {
          root.unmount();
          root = createRoot(container);
          root.render(
            React.createElement(
              LocaleProvider,
              null,
              React.createElement(WhatsAppSettingsPanel, {
                installId: "install_linked",
                initialMode: "linked",
                onUnsupported: () => {},
              }),
            ),
          );
          await flushUi();
        });
        assert(
          buttonWith("Danger zone") !== undefined,
          `Danger zone accordion appears in ${stateCase}`,
        );
        await React.act(async () => {
          buttonWith("Danger zone")!.click();
          await flushUi();
        });
        assert(
          container.querySelector(".wa-danger-rows") !== null &&
            buttonWith("Reset all conversations") !== undefined &&
            (stateCase === "reauthorization_required"
              ? !buttonWith("Disconnect device")
              : buttonWith("Disconnect device") !== undefined),
          `Danger zone behaves accurately in ${stateCase}`,
        );
      }

      // Member view hides Danger zone & Reset all conversations even on Connection tab
      viewerRole = "member";
      linkedState = "connected";
      React.act(() => { root.unmount(); });
      root = createRoot(container);
      await React.act(async () => {
        root.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(WhatsAppSettingsPanel, {
              installId: "install_linked",
              initialMode: "linked",
              onUnsupported: () => {},
            }),
          ),
        );
        await flushUi();
      });
      await React.act(async () => {
        buttonWith("Connection")?.click();
        await flushUi();
      });
      assert(!container.querySelector(".wa-danger-rows") && !buttonWith("Danger zone") && !buttonWith("Reset all conversations"), "member does not see Danger zone or Reset all conversations");
    } finally {
      React.act(() => { root.unmount(); });
      container.remove();
    }
  } finally {
    loader.prototype.require = originalRequire;
    globalThis.fetch = originalFetch;
    for (const [name, desc] of prevDescriptors.entries()) {
      if (desc) Object.defineProperty(globalThis, name, desc);
      else delete (globalThis as Record<string, unknown>)[name];
    }
    if (prevActEnv) Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", prevActEnv);
    else delete (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT;
  }

  // Silence unused import lint if called via direct helpers check
  void sendLinkedResetCode;
  void resetLinkedConversations;
}

void main();
