/**
 * CAD-2578: Settings -> Security in happy-dom against a synthetic board.
 * Verifies every endpoint contract, required CSRF headers, OTP-only vs
 * password-gated 2FA setup/regenerate/disable, org-required lock, reset email,
 * reauthRequired callback, session-reset secret scrubbing, and zh-TW i18n.
 */
declare function require(name: string): any;
export {};

function ok(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(msg);
}

function equal(actual: unknown, expected: unknown, why: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`${why}: expected ${e}, got ${a}`);
}

async function main() {
  const { Window } = require("happy-dom");
  const win = new Window({ url: "http://localhost/settings/security" });
  for (const name of [
    "window", "document", "Node", "Element", "HTMLElement", "HTMLInputElement", "HTMLButtonElement", "SVGElement",
    "navigator", "MutationObserver", "Event", "MouseEvent", "KeyboardEvent", "PointerEvent", "location", "history",
    "localStorage", "sessionStorage",
  ]) {
    Object.defineProperty(globalThis, name, { value: name === "window" ? win : win[name], configurable: true, writable: true });
  }
  for (const name of ["addEventListener", "removeEventListener", "dispatchEvent"]) {
    Object.defineProperty(globalThis, name, { value: win[name].bind(win), configurable: true, writable: true });
  }
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });

  const loader = require("module");
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.apply(this, arguments);
  };

  const React = require("react") as typeof import("react");
  const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
  const { act } = React;
  const { LocaleTextProvider } = require("../src/lib/localeText") as typeof import("../src/lib/localeText");
  const { translateUiText } = require("../src/lib/locale") as typeof import("../src/lib/locale");
  const { allowPrivateReads, resetPrivateSession } = require("../src/lib/privateSession") as typeof import("../src/lib/privateSession");
  const Security = (require("../src/features/settings/Security") as typeof import("../src/features/settings/Security")).default;
  const { isPersonalOwnerSession } = require("../src/features/settings/settingsNav") as typeof import("../src/features/settings/settingsNav");

  // Guard acceptance: fails closed on empty, null, undefined, read-only, non-operator, and operator-token subjects.
  equal(isPersonalOwnerSession({ operator: true }, false, "usr_owner"), true, "personal workspace owner allowed");
  equal(isPersonalOwnerSession({ operator: true }, false, ""), false, "empty subject fails closed");
  equal(isPersonalOwnerSession({ operator: true }, false, null), false, "null subject fails closed");
  equal(isPersonalOwnerSession({ operator: true }, false, undefined), false, "undefined subject fails closed");
  equal(isPersonalOwnerSession({ operator: true }, false, "operator-token:ops_1"), false, "operator-token subject fails closed");
  equal(isPersonalOwnerSession({ operator: true }, true, "usr_owner"), false, "readOnly viewer fails closed");
  equal(isPersonalOwnerSession({ operator: false }, false, "usr_owner"), false, "non-operator member fails closed");
  equal(isPersonalOwnerSession({ operator: null }, false, "usr_owner"), false, "null operator fails closed");

  allowPrivateReads();

  type Call = { method: string; path: string; body: unknown; headers: Record<string, string> };
  const calls: Call[] = [];
  let routeHandler: (method: string, path: string, body: unknown) => Response = () =>
    Response.json({ ok: false, error: { code: "unhandled", message: "unhandled" } }, { status: 500 });

  globalThis.fetch = (async (input: unknown, init?: RequestInit) => {
    const path = String(input);
    const method = init?.method ?? "GET";
    const body = typeof init?.body === "string" ? JSON.parse(init.body) : null;
    calls.push({ method, path, body, headers: { ...(init?.headers as Record<string, string> | undefined) } });
    return routeHandler(method, path, body);
  }) as typeof fetch;

  const json = (value: unknown, status = 200) =>
    new Response(JSON.stringify(value), { status, headers: { "Content-Type": "application/json" } });
  const fail = (status: number, code: string, message = code) => json({ ok: false, error: { code, message } }, status);

  const flush = async () => {
    for (let i = 0; i < 6; i += 1) {
      await act(async () => {
        await Promise.resolve();
      });
    }
  };

  const setInput = (el: HTMLInputElement, value: string) => {
    act(() => {
      const desc = Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value");
      desc?.set?.call(el, value);
      el.dispatchEvent(new win.Event("input", { bubbles: true }));
      el.dispatchEvent(new win.Event("change", { bubbles: true }));
    });
  };

  const submitForm = (form: HTMLFormElement) => {
    act(() => {
      form.dispatchEvent(new win.Event("submit", { bubbles: true, cancelable: true }));
    });
  };

  const buttonByText = (root: Element, label: string) =>
    Array.from(root.querySelectorAll("button")).find((b) => b.textContent?.trim() === label) as HTMLButtonElement | undefined;

  const mount = async (
    props: { onSessionInvalidated?: () => void; zh?: boolean; isOwner?: boolean } = {},
  ) => {
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    const secEl = React.createElement(Security, {
      onSessionInvalidated: props.onSessionInvalidated,
      ...(props.isOwner !== undefined ? { isOwner: props.isOwner } : {}),
    });
    const node = props.zh
      ? React.createElement(LocaleTextProvider, { value: (s: string) => translateUiText(s, "zh-TW") }, secEl)
      : secEl;
    act(() => { root.render(node); });
    await flush();
    return {
      host,
      unmount: () => { act(() => root.unmount()); host.remove(); },
    };
  };

  // 1. Initial load failure -> Retry recovers
  {
    let attempt = 0;
    routeHandler = (method, path) => {
      ok(method === "GET" && path === "/api/account/security", "expected initial security read");
      attempt += 1;
      if (attempt === 1) return fail(403, "operator_unsupported");
      return json({
        email: "member@example.com",
        hasPassword: false,
        twoFactorEnabled: false,
        backupCodesRemaining: 0,
        requiredByWorkspaces: [],
      });
    };
    const { host, unmount } = await mount();
    const loadAlert = host.querySelector('[role="alert"]');
    ok(loadAlert?.textContent?.includes("Account security settings are personal to a signed-in user."), "operator refusal mapped cleanly with role=alert");
    const retry = buttonByText(host, "Retry");
    ok(retry, "Retry button present");
    act(() => { retry.click(); });
    await flush();
    ok(host.textContent?.includes("member@example.com"), "retried read displays email");
    ok(host.textContent?.includes("No password set"), "shows passwordless status");
    unmount();
  }

  // 2. OTP-only account: set password + passwordless 2FA enable/verify/backup-codes
  {
    calls.length = 0;
    const state = {
      email: "otp.user@example.com",
      hasPassword: false,
      twoFactorEnabled: false,
      backupCodesRemaining: 0,
      requiredByWorkspaces: [] as { id: string; name: string }[],
    };
    const totpURI = "otpauth://totp/AgenticOS:otp.user%40example.com?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=AgenticOS&digits=6&period=30";
    const backupCodes = Array.from({ length: 10 }, (_, i) => `abcde-0000${i}`);

    let enableAttempts = 0;
    routeHandler = (method, path, body) => {
      if (method === "GET" && path === "/api/account/security") return json(state);
      if (path === "/api/account/security/password/set") {
        state.hasPassword = true;
        return json({ hasPassword: true });
      }
      if (path === "/api/account/security/two-factor/enable") {
        enableAttempts += 1;
        if (enableAttempts === 1) return fail(429, "rate_limited");
        return json({ totpURI, backupCodes });
      }
      if (path === "/api/account/security/two-factor/verify") {
        const b = body as { code?: string };
        if (b.code !== "654321") return fail(400, "invalid_totp_code");
        state.twoFactorEnabled = true;
        state.backupCodesRemaining = 10;
        return json({ twoFactorEnabled: true });
      }
      return fail(404, "not_found");
    };

    const { host, unmount } = await mount();

    // Passwordless 2FA enable failure surfaces visible alert while tfaPanel stays "none"
    const enableBtn = buttonByText(host, "Enable two-factor authentication");
    ok(enableBtn, "Enable 2FA button rendered");
    act(() => { enableBtn.click(); });
    await flush();
    const rateAlert = host.querySelector('[role="alert"]');
    ok(rateAlert?.textContent?.includes("Too many attempts. Please wait a moment and try again."), "passwordless 2FA enable error rendered in DOM");

    // Retry Enable 2FA directly without password prompt because !hasPassword
    act(() => { buttonByText(host, "Enable two-factor authentication")!.click(); });
    await flush();

    const enableCall = calls.find((c) => c.path === "/api/account/security/two-factor/enable");
    ok(enableCall, "enable called directly");
    equal(enableCall.body, {}, "no password sent for OTP-only account");
    ok(enableCall.headers["X-Cadence-Board"] === "1" && enableCall.headers["Content-Type"] === "application/json", "POST security headers enforced");

    ok(host.querySelector('svg[role="img"][aria-label="Authenticator QR code"] path'), "QR SVG rendered");
    ok(host.textContent?.includes("JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP"), "manual setup key shown");

    // Wrong verification code shows friendly error
    const codeInput = host.querySelector('input[inputmode="numeric"]') as HTMLInputElement;
    ok(codeInput, "6-digit input rendered");
    setInput(codeInput, "000000");
    submitForm(codeInput.closest("form")!);
    await flush();
    ok(host.textContent?.includes("That verification code didn’t match"), "invalid totp mapped");

    // Valid code verifies and shows 10 backup codes
    setInput(codeInput, "654321");
    submitForm(codeInput.closest("form")!);
    await flush();
    ok(host.textContent?.includes("abcde-00000") && host.textContent?.includes("Save your backup codes"), "backup codes revealed");
    ok(host.textContent?.includes("10 backup codes remaining"), "remaining count updated");

    // Set password -> mismatch guard -> success
    const setPwToggle = buttonByText(host, "Set password");
    ok(setPwToggle, "Set password toggle rendered");
    ok(!setPwToggle.hasAttribute("aria-expanded"), "Button does not emit dead aria-expanded attribute");
    act(() => { setPwToggle.click(); });
    await flush();
    const inputs = host.querySelectorAll('input[type="password"]');
    equal(inputs.length, 2, "new + confirm password inputs");
    setInput(inputs[0] as HTMLInputElement, "strong-pass-123");
    setInput(inputs[1] as HTMLInputElement, "mismatch-pass");
    submitForm((inputs[0] as HTMLInputElement).closest("form")!);
    await flush();
    ok(host.textContent?.includes("Passwords do not match."), "client mismatch validated");

    setInput(inputs[1] as HTMLInputElement, "strong-pass-123");
    submitForm((inputs[0] as HTMLInputElement).closest("form")!);
    await flush();
    const setCall = calls.find((c) => c.path === "/api/account/security/password/set");
    equal(setCall?.body, { newPassword: "strong-pass-123" }, "set password payload exact");
    ok(host.textContent?.includes("Password set"), "chip flips to Password set");

    unmount();
  }

  // 3. Password user: change password + forgot reset email + reauthRequired + regen/disable + org policy lock
  {
    calls.length = 0;
    let invalidated = 0;
    const state = {
      email: "owner@example.com",
      hasPassword: true,
      twoFactorEnabled: true,
      backupCodesRemaining: 10,
      requiredByWorkspaces: [] as { id: string; name: string }[],
    };
    const regenCodes = Array.from({ length: 10 }, (_, i) => `zzzzz-1000${i}`);

    routeHandler = (method, path, body) => {
      if (method === "GET" && path === "/api/account/security") return json(state);
      if (path === "/api/account/security/password/reset-email") {
        return json({ sent: true, email: state.email });
      }
      if (path === "/api/account/security/password/change") {
        return json({ hasPassword: true, revokedOtherBoardSessions: 2, reauthRequired: true });
      }
      if (path === "/api/account/security/two-factor/backup-codes") {
        const b = body as { password?: string };
        if (b.password !== "pw-ok-123") return fail(400, "invalid_password");
        return json({ backupCodes: regenCodes });
      }
      if (path === "/api/account/security/two-factor/disable") {
        state.twoFactorEnabled = false;
        state.backupCodesRemaining = 0;
        return json({ twoFactorEnabled: false });
      }
      return fail(404, "not_found");
    };

    const { host, unmount } = await mount({ onSessionInvalidated: () => { invalidated += 1; } });

    // Open Change password & click Forgot password?
    act(() => { buttonByText(host, "Change password")!.click(); });
    await flush();
    act(() => { buttonByText(host, "Forgot password?")!.click(); });
    await flush();
    ok(host.textContent?.includes("Reset link sent to owner@example.com."), "inline reset email sent feedback");

    // Submit Change password with default revokeOtherSessions = true
    const pwInputs = host.querySelectorAll('input[type="password"]');
    equal(pwInputs.length, 3, "current + new + confirm inputs");
    setInput(pwInputs[0] as HTMLInputElement, "pw-ok-123");
    setInput(pwInputs[1] as HTMLInputElement, "new-pw-456");
    setInput(pwInputs[2] as HTMLInputElement, "new-pw-456");
    submitForm((pwInputs[0] as HTMLInputElement).closest("form")!);
    await flush();
    const changeCall = calls.find((c) => c.path === "/api/account/security/password/change");
    equal(changeCall?.body, { currentPassword: "pw-ok-123", newPassword: "new-pw-456", revokeOtherSessions: true }, "change password payload");
    ok(invalidated === 1, "reauthRequired triggers session refresh callback");
    ok(host.textContent?.includes("Because a workspace requires two-factor authentication, sign in again"), "reauth banner shown");

    // Regenerate backup codes (requires password)
    act(() => { buttonByText(host, "Regenerate backup codes")!.click(); });
    await flush();
    const regenInput = host.querySelector('input[type="password"]') as HTMLInputElement;
    setInput(regenInput, "pw-ok-123");
    submitForm(regenInput.closest("form")!);
    await flush();
    ok(host.textContent?.includes("zzzzz-10000"), "regenerated codes rendered");

    // Disable 2FA flow clears revealed codes and updates UI state
    act(() => { buttonByText(host, "Disable")!.click(); });
    await flush();
    ok(!host.textContent?.includes("zzzzz-10000"), "opening Disable clears prior revealed backup codes");
    const disableInput = host.querySelector('input[type="password"]') as HTMLInputElement;
    setInput(disableInput, "pw-ok-123");
    submitForm(disableInput.closest("form")!);
    await flush();
    ok(host.textContent?.includes("Not enabled"), "2FA disabled updates UI state");

    // Session reset scrubs visible state cleanly without triggering spurious reads while paused
    act(() => { resetPrivateSession(); });
    await flush();
    ok(!host.textContent?.includes("owner@example.com"), "session reset clears account state while paused");
    ok(!host.textContent?.includes("Session verification required"), "session reset does not trigger fetch while paused");
    allowPrivateReads();
    unmount();

    // Workspace policy locks Disable button (with id fallback for empty name)
    state.twoFactorEnabled = true;
    state.backupCodesRemaining = 1;
    state.requiredByWorkspaces = [{ id: "ws_1", name: "Acme Corp" }, { id: "ws_fallback", name: "" }];
    const lockedMount = await mount();
    const disableLocked = buttonByText(lockedMount.host, "Disable");
    ok(disableLocked?.disabled === true, "Disable button locked by org policy");
    ok(lockedMount.host.textContent?.includes("Acme Corp, ws_fallback"), "workspace name and id fallback displayed");
    ok(lockedMount.host.textContent?.includes("1 backup code remaining"), "singular backup code grammar rendered");
    lockedMount.unmount();
  }

  // 4. zh-TW localization renders properly
  {
    routeHandler = () => json({
      email: "tw@example.com",
      hasPassword: true,
      twoFactorEnabled: false,
      backupCodesRemaining: 0,
      requiredByWorkspaces: [],
      passkeys: [],
      passkeyRegisterUrl: "https://app-v2.agenticos.hk/security/passkey?to=https%3A%2F%2Ftw.cadencecloud.app%2Fsettings%2Fsecurity",
    });
    const { host, unmount } = await mount({ zh: true });
    ok(
      host.textContent?.includes("安全性") &&
        host.textContent?.includes("通行密鑰") &&
        host.textContent?.includes("新增通行密鑰") &&
        host.textContent?.includes("雙重驗證") &&
        host.textContent?.includes("變更密碼"),
      "zh-TW copy localized",
    );
    unmount();
  }

  // 5. Low backup codes + grace-period deadline banner + non-owner skips workspace policy
  {
    calls.length = 0;
    const futureIso = new Date(Date.now() + 5 * 86_400_000).toISOString();
    routeHandler = (_method, path) => {
      ok(path === "/api/account/security", "non-owner must not request workspace-policy");
      return json({
        email: "grace@example.com",
        hasPassword: true,
        twoFactorEnabled: false,
        backupCodesRemaining: 0,
        requiredByWorkspaces: [
          { id: "ws_grace", name: "Grace Org", mode: "required", enforcementStartsAt: futureIso },
        ],
      });
    };
    const graceMount = await mount({ isOwner: false });
    ok(graceMount.host.textContent?.includes("2FA enrollment required by"), "grace deadline banner shown");
    ok(graceMount.host.textContent?.includes("Grace Org"), "grace workspace named");
    ok(!graceMount.host.textContent?.includes("Workspace two-factor policy"), "non-owner hides workspace policy");
    graceMount.unmount();

    routeHandler = () =>
      json({
        email: "low@example.com",
        hasPassword: true,
        twoFactorEnabled: true,
        backupCodesRemaining: 2,
        requiredByWorkspaces: [],
      });
    const lowMount = await mount();
    ok(lowMount.host.textContent?.includes("Only 2 backup codes left."), "low backup-code warning shown");
    lowMount.unmount();
  }

  // 6. Owner workspace policy controls (CAD-3139) + graceful 404 hide
  {
    let policy = {
      requireTwoFactor: false,
      mode: "optional",
      gracePeriodDays: 0,
      enforcementStartsAt: null as string | null,
      revision: 2,
      updatedAt: null as string | null,
    };
    const readiness = {
      totalMembers: 2,
      enrolledMembers: 1,
      pendingMembers: [
        { userId: "usr_m1", name: "Sam Lee", email: "sam@example.com", role: "member", twoFactorEnabled: false },
      ],
      totalOwners: 1,
      enrolledOwners: 1,
      pendingOwners: [],
    };
    let ownerEnrolled = false;

    routeHandler = (method, path, body) => {
      if (method === "GET" && path === "/api/account/security") {
        return json({
          email: "owner@example.com",
          hasPassword: true,
          twoFactorEnabled: ownerEnrolled,
          backupCodesRemaining: ownerEnrolled ? 8 : 0,
          requiredByWorkspaces:
            policy.requireTwoFactor ? [{ id: "ws_1", name: "Acme Corp", mode: policy.mode, enforcementStartsAt: policy.enforcementStartsAt }] : [],
        });
      }
      if (method === "GET" && path === "/api/account/security/workspace-policy") {
        return json({ policy, readiness });
      }
      if (method === "PUT" && path === "/api/account/security/workspace-policy") {
        const b = body as { mode?: string; gracePeriodDays?: number; expectedRevision?: number };
        if (!ownerEnrolled) {
          return fail(409, "owner_two_factor_required", "Enroll 2FA first.");
        }
        policy = {
          requireTwoFactor: b.mode !== "optional",
          mode: b.mode ?? "optional",
          gracePeriodDays: b.gracePeriodDays ?? 0,
          enforcementStartsAt:
            b.gracePeriodDays && b.gracePeriodDays > 0
              ? new Date(Date.now() + b.gracePeriodDays * 86_400_000).toISOString()
              : null,
          revision: (b.expectedRevision ?? policy.revision) + 1,
          updatedAt: new Date().toISOString(),
        };
        return json({ policy, readiness });
      }
      return fail(404, "not_found");
    };

    const ownerMount = await mount({ isOwner: true });
    ok(ownerMount.host.textContent?.includes("Workspace two-factor policy"), "owner sees workspace policy section");
    ok(ownerMount.host.textContent?.includes("1 of 1 owners enrolled"), "owner readiness shown");
    ok(ownerMount.host.textContent?.includes("Sam Lee"), "pending member shown");

    // Select "Owners only" -> shows single-owner warning -> Apply policy -> Confirm policy change
    const ownersOnlyBtn = buttonByText(ownerMount.host, "Owners only");
    ok(ownersOnlyBtn !== undefined, "Owners only radio rendered");
    act(() => { ownersOnlyBtn.click(); });
    await flush();
    ok(ownerMount.host.textContent?.includes("Single-owner lockout risk"), "single-owner warning shown when enforcing");

    const applyBtn = buttonByText(ownerMount.host, "Apply policy");
    ok(applyBtn !== undefined, "Apply policy button rendered");
    act(() => { applyBtn.click(); });
    await flush();
    const confirmBtn = buttonByText(ownerMount.host, "Confirm policy change");
    ok(confirmBtn !== undefined, "Confirm policy change button rendered");
    act(() => { confirmBtn.click(); });
    await flush();
    ok(ownerMount.host.textContent?.includes("Enable and verify two-factor authentication on your own account first"), "owner_two_factor_required translated");

    // Now owner is enrolled: applying owners_only succeeds, sends X-Cadence-Board: 1, updates chip, and refreshes security state
    ownerEnrolled = true;
    act(() => { buttonByText(ownerMount.host, "Apply policy")?.click(); });
    await flush();
    act(() => { buttonByText(ownerMount.host, "Confirm policy change")?.click(); });
    await flush();
    const putCall = calls.find((c) => c.method === "PUT" && c.path === "/api/account/security/workspace-policy");
    ok(putCall !== undefined, "PUT workspace-policy called");
    ok(putCall.headers["X-Cadence-Board"] === "1", "PUT workspace-policy includes X-Cadence-Board");
    ok(JSON.stringify(putCall.body) === JSON.stringify({ mode: "owners_only", gracePeriodDays: 0, expectedRevision: 2 }), "PUT workspace-policy sends mode and revision");
    ok(ownerMount.host.textContent?.includes("Workspace security policy updated."), "success toast shown");
    ownerMount.unmount();

    // Older backend returning 404 hides Workspace two-factor policy silently
    routeHandler = (_method, path) => {
      if (path === "/api/account/security") {
        return json({
          email: "owner@example.com",
          hasPassword: true,
          twoFactorEnabled: false,
          backupCodesRemaining: 0,
          requiredByWorkspaces: [],
        });
      }
      return fail(404, "not_found");
    };
    const oldMount = await mount({ isOwner: true });
    ok(!oldMount.host.textContent?.includes("Workspace two-factor policy"), "404 hides workspace policy cleanly");
    ok(!oldMount.host.textContent?.includes("Could not load"), "404 shows no error banner");
    oldMount.unmount();
  }

  // 7. Passkeys: 1-click add, quiet cancel, Added/Rename modals, Remove confirmation modal, and org 2FA policy locks
  {
    calls.length = 0;
    const secState = {
      email: "passkey@example.com",
      hasPassword: false,
      twoFactorEnabled: true,
      backupCodesRemaining: 5,
      requiredByWorkspaces: [{ id: "ws_1", name: "Acme Corp" }],
      passkeyRegisterUrl: null,
      passkeys: [
        {
          credentialId: "cred_1",
          label: "MacBook Touch ID",
          deviceType: "multiDevice",
          backedUp: true,
          transports: ["internal"],
          createdAt: "2026-12-01T00:00:00.000Z",
          lastUsedAt: "2026-12-10T00:00:00.000Z",
        },
        {
          credentialId: "cred_2",
          label: "YubiKey 5C",
          deviceType: "singleDevice",
          backedUp: false,
          transports: ["usb"],
          createdAt: "2026-12-05T00:00:00.000Z",
          lastUsedAt: null,
        },
      ],
    };

    let nextVerifyError: { status: number; code: string } | null = null;
    routeHandler = (method, path, body) => {
      if (method === "GET" && path === "/api/account/security") return json(secState);
      if (method === "POST" && path === "/api/account/security/passkeys/register/options") {
        return json({
          challengeId: "chal_inline_1",
          options: {
            rp: { id: "cadencecloud.app", name: "Cadence" },
            user: { id: "dXNyXzE", name: "passkey@example.com", displayName: "Passkey User" },
            challenge: "AQIDBA",
            pubKeyCredParams: [{ type: "public-key", alg: -7 }],
          },
        });
      }
      if (method === "POST" && path === "/api/account/security/passkeys/register/verify") {
        if (nextVerifyError) {
          const err = nextVerifyError;
          nextVerifyError = null;
          return fail(err.status, err.code);
        }
        const b = body as { challengeId?: string; label?: string; credential?: { id?: string } };
        const created = {
          credentialId: b.credential?.id || "cred_3",
          label: b.label || "iCloud Keychain",
          deviceType: "multiDevice",
          backedUp: true,
          transports: ["internal"],
          createdAt: "2026-12-16T00:00:00.000Z",
          lastUsedAt: null,
        };
        secState.passkeys = [created, ...secState.passkeys];
        return json(created);
      }
      if (method === "POST" && path === "/api/account/security/passkeys/rename") {
        const b = body as { credentialId?: string; label?: string };
        secState.passkeys = secState.passkeys.map((p) =>
          p.credentialId === b.credentialId ? { ...p, label: String(b.label || p.label) } : p,
        );
        const updated = secState.passkeys.find((p) => p.credentialId === b.credentialId);
        return updated ? json(updated) : fail(404, "not_found");
      }
      if (method === "POST" && path === "/api/account/security/passkeys/revoke") {
        const b = body as { credentialId?: string };
        secState.passkeys = secState.passkeys.filter((p) => p.credentialId !== b.credentialId);
        return json({ credentialId: b.credentialId, revoked: true });
      }
      return fail(404, "not_found");
    };

    const mounted = await mount();
    ok(mounted.host.textContent?.includes("2 registered"), "passkey count chip renders");
    ok(mounted.host.textContent?.includes("MacBook Touch ID"), "first passkey label renders");
    ok(mounted.host.textContent?.includes("Synced"), "synced badge renders");
    ok(mounted.host.textContent?.includes("YubiKey 5C"), "second passkey label renders");
    ok(mounted.host.textContent?.includes("This device"), "device badge renders");

    const addAnchor = Array.from(mounted.host.querySelectorAll("a")).find(
      (a) => a.textContent?.trim() === "Add passkey",
    );
    ok(addAnchor === undefined, "Add passkey must not render a redirect link");

    // Clicking Add passkey when browser lacks WebAuthn shows clear error without navigating
    const prevPkc = (globalThis as Record<string, unknown>).PublicKeyCredential;
    const prevNav = (globalThis as Record<string, unknown>).navigator;
    delete (globalThis as Record<string, unknown>).PublicKeyCredential;
    const unsupportedAddBtn = buttonByText(mounted.host, "Add passkey");
    ok(unsupportedAddBtn !== undefined, "Add passkey button rendered");
    act(() => { unsupportedAddBtn.click(); });
    await flush();
    ok(
      mounted.host.textContent?.includes("Passkeys are not supported in this browser."),
      "shows unsupported browser alert when PublicKeyCredential is missing",
    );

    // Enable mocked WebAuthn and test quiet cancel, server error, and 1-click add -> Added modal
    let nextCredOutcome: "ok" | "cancel" = "cancel";
    Object.defineProperty(globalThis, "PublicKeyCredential", {
      value: function PublicKeyCredential() {},
      configurable: true,
      writable: true,
    });
    Object.defineProperty(globalThis, "navigator", {
      value: {
        ...win.navigator,
        credentials: {
          create: async () => {
            if (nextCredOutcome === "cancel") {
              throw Object.assign(new Error("User cancelled"), { name: "NotAllowedError" });
            }
            return {
              id: "cred_3",
              rawId: new Uint8Array([7, 8, 9]).buffer,
              type: "public-key",
              authenticatorAttachment: "platform",
              response: {
                clientDataJSON: new Uint8Array([1, 2, 3]).buffer,
                attestationObject: new Uint8Array([4, 5, 6]).buffer,
                getTransports: () => ["internal"],
              },
              getClientExtensionResults: () => ({}),
            };
          },
        },
      },
      configurable: true,
      writable: true,
    });

    try {
      const addBtn = buttonByText(mounted.host, "Add passkey");
      ok(addBtn !== undefined, "Add passkey button rendered");

      // 1-click Add passkey -> cancel dismisses quietly (no alert banner!)
      act(() => { addBtn.click(); });
      await flush();
      ok(
        mounted.host.querySelector('[role="alert"]') === null,
        "cancelling OS passkey prompt dismisses quietly without an error alert",
      );

      // Server error mapping (passkey_already_registered)
      nextCredOutcome = "ok";
      nextVerifyError = { status: 409, code: "passkey_already_registered" };
      act(() => { addBtn.click(); });
      await flush();
      ok(
        mounted.host.textContent?.includes("That passkey is already registered to your account."),
        "maps passkey_already_registered error code",
      );

      // Successful 1-click registration -> AAGUID auto-named ("iCloud Keychain") + Passkey added modal
      act(() => { addBtn.click(); });
      await flush();

      const optCall = calls.find((c) => c.path === "/api/account/security/passkeys/register/options");
      const verifyCall = calls.filter((c) => c.path === "/api/account/security/passkeys/register/verify").at(-1);
      ok(optCall !== undefined, "calls register/options immediately on Add passkey click");
      ok(optCall?.headers["X-Cadence-Board"] === "1", "register/options sends X-Cadence-Board header");
      equal(
        verifyCall?.body && {
          challengeId: (verifyCall.body as { challengeId: string }).challengeId,
          credId: (verifyCall.body as { credential: { id: string } }).credential.id,
        },
        { challengeId: "chal_inline_1", credId: "cred_3" },
        "register/verify sends challengeId and credential cleanly",
      );
      ok(verifyCall?.headers["X-Cadence-Board"] === "1", "register/verify sends X-Cadence-Board header");
      ok(mounted.host.textContent?.includes("Passkey added"), "Passkey added modal opens");
      ok(mounted.host.textContent?.includes("3 registered"), "passkey count updates to 3 registered");

      const addedDialog = mounted.host.querySelector('[role="dialog"]');
      ok(addedDialog !== null, "added modal uses role=dialog");
      const nameInput = addedDialog.querySelector("input") as HTMLInputElement | null;
      ok(nameInput?.value === "iCloud Keychain", "Added modal prefills AAGUID-detected label");
      setInput(nameInput, "Work MacBook Pro");
      const saveNameBtn = buttonByText(mounted.host, "Save name");
      ok(saveNameBtn !== undefined, "button updates to Save name when edited");
      act(() => { saveNameBtn.click(); });
      await flush();

      const renameCall = calls.find((c) => c.path === "/api/account/security/passkeys/rename");
      equal(
        renameCall?.body,
        { credentialId: "cred_3", label: "Work MacBook Pro" },
        "Added modal rename saves via /passkeys/rename",
      );
      ok(mounted.host.textContent?.includes("Work MacBook Pro"), "renamed passkey renders in list");
      ok(mounted.host.textContent?.includes("Passkey renamed."), "rename toast shown");
    } finally {
      if (prevPkc !== undefined) {
        Object.defineProperty(globalThis, "PublicKeyCredential", { value: prevPkc, configurable: true, writable: true });
      } else {
        delete (globalThis as Record<string, unknown>).PublicKeyCredential;
      }
      Object.defineProperty(globalThis, "navigator", { value: prevNav, configurable: true, writable: true });
    }

    // Row Rename modal works directly too
    const rowRenameBtn = buttonByText(mounted.host, "Rename");
    ok(rowRenameBtn !== undefined, "row Rename button rendered");
    act(() => { rowRenameBtn.click(); });
    await flush();
    const renameDialog = mounted.host.querySelector('[role="dialog"]');
    ok(renameDialog !== null && renameDialog.textContent?.includes("Rename passkey"), "row Rename modal opens");
    const rowInput = renameDialog.querySelector("input") as HTMLInputElement | null;
    ok(rowInput !== null, "row Rename input exists");
    setInput(rowInput, "Office Key");
    const saveBtn = buttonByText(mounted.host, "Save");
    ok(saveBtn !== undefined, "Save button rendered in Rename modal");
    act(() => { saveBtn.click(); });
    await flush();
    ok(mounted.host.textContent?.includes("Office Key"), "row Rename updates label in list");

    // Org requires 2FA, user has both TOTP and passkey -> TOTP Disable button stays enabled
    const tfaDisableWhilePasskeyPresent = buttonByText(mounted.host, "Disable");
    ok(tfaDisableWhilePasskeyPresent?.disabled === false, "Disable TOTP stays enabled when passkey satisfies workspace policy");

    // Remove button opens ConfirmDialog first (Cancel leaves row untouched; Confirm revokes)
    const firstRemove = buttonByText(mounted.host, "Remove");
    ok(firstRemove !== undefined, "Remove passkey button rendered");
    act(() => { firstRemove.click(); });
    await flush();
    const removeDialog = mounted.host.querySelector('[role="alertdialog"]');
    ok(removeDialog !== null, "Remove opens alertdialog confirmation modal");
    ok(removeDialog.textContent?.includes("Office Key"), "Remove dialog names target passkey");
    const cancelRemove = Array.from(removeDialog.querySelectorAll("button")).find(
      (b) => b.textContent?.trim() === "Cancel",
    );
    ok(cancelRemove !== undefined, "Remove dialog renders Cancel button");
    act(() => { cancelRemove.click(); });
    await flush();
    ok(calls.every((c) => c.path !== "/api/account/security/passkeys/revoke"), "Cancel does not revoke");

    act(() => { firstRemove.click(); });
    await flush();
    const confirmRemove = buttonByText(mounted.host, "Remove passkey");
    ok(confirmRemove !== undefined, "Remove dialog renders Remove passkey confirm button");
    act(() => { confirmRemove.click(); });
    await flush();

    const revokeCall = calls.find((c) => c.path === "/api/account/security/passkeys/revoke");
    equal(revokeCall?.body, { credentialId: "cred_3" }, "revoke payload contains credentialId");
    ok(revokeCall?.headers["X-Cadence-Board"] === "1", "revoke sends X-Cadence-Board header");
    ok(revokeCall?.headers["Content-Type"] === "application/json", "revoke sends exact JSON content-type");
    ok(!mounted.host.textContent?.includes("Office Key"), "revoked passkey removed from DOM");
    ok(mounted.host.textContent?.includes("2 registered"), "passkey count updates to 2 registered");
    ok(mounted.host.textContent?.includes("Passkey removed."), "revocation toast shown");
    mounted.unmount();

    // Org requires 2FA + 1 passkey + no TOTP -> Remove passkey locked, enrollment warning suppressed
    secState.twoFactorEnabled = false;
    secState.backupCodesRemaining = 0;
    secState.passkeys = [secState.passkeys[0]!];
    const lastFactorMount = await mount();
    const lockedRemove = buttonByText(lastFactorMount.host, "Remove");
    ok(lockedRemove?.disabled === true, "last remaining passkey Remove button disabled when TOTP is off under org policy");
    ok(
      !lastFactorMount.host.textContent?.includes("Enable two-factor authentication to keep access"),
      "enrollment warning suppressed when active passkey satisfies org policy",
    );
    lastFactorMount.unmount();
  }

  console.log("settingsSecurity tests passed");
}

main().catch((err) => {
  console.error(err);
  require("process").exit(1);
});
