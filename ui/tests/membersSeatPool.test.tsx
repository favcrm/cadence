/** Settings -> Members seat pool, pay-first invite gate, and centered billing modals. */
import type * as HappyDom from "happy-dom";
import type * as ReactModule from "react";
import type * as ReactDomClient from "react-dom/client";
import type * as Locale from "../src/lib/locale";
import type * as PrivateSession from "../src/lib/privateSession";
import type * as MembersModule from "../src/features/settings/Members";

declare function require(name: string): unknown;

function assert(value: unknown, message: string): asserts value {
  if (!value) throw new Error(message);
}

let act: typeof ReactModule.act;

async function settle(check: () => void) {
  for (let n = 0; n < 100; n++) {
    try {
      check();
      return;
    } catch (error) {
      if (n === 99) throw error;
      await act(async () => {
        await Promise.resolve();
      });
    }
  }
}

function setupDom() {
  const { Window } = require("happy-dom") as typeof HappyDom;
  const win = new Window({ url: "http://localhost/settings/members" });
  for (const name of [
    "window",
    "document",
    "Node",
    "Element",
    "HTMLElement",
    "HTMLInputElement",
    "HTMLSelectElement",
    "HTMLTextAreaElement",
    "SVGElement",
    "navigator",
    "MutationObserver",
    "ResizeObserver",
    "Event",
    "MouseEvent",
    "KeyboardEvent",
    "location",
    "history",
    "sessionStorage",
    "localStorage",
  ] as const) {
    Object.defineProperty(globalThis, name, {
      value: name === "window" ? win : win[name],
      configurable: true,
      writable: true,
    });
  }
  for (const name of ["addEventListener", "removeEventListener"] as const) {
    Object.defineProperty(globalThis, name, {
      value: win[name].bind(win),
      configurable: true,
      writable: true,
    });
  }
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true, configurable: true });
  Object.defineProperty(globalThis, "requestAnimationFrame", {
    value: (fn: FrameRequestCallback) => {
      fn(0);
      return 0;
    },
    configurable: true,
  });
}

async function main() {
  setupDom();

  const loader = require("module") as {
    prototype: { require: (this: unknown, id: string) => unknown };
  };
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string): unknown {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.call(this, id);
  };

  const React = require("react") as typeof ReactModule;
  act = React.act;
  const { createRoot } = require("react-dom/client") as typeof ReactDomClient;
  const { LocaleProvider } = require("../src/lib/locale") as typeof Locale;
  const { allowPrivateReads } = require("../src/lib/privateSession") as typeof PrivateSession;
  const Members = (require("../src/features/settings/Members") as typeof MembersModule).default;
  allowPrivateReads();

  const json = (value: unknown, status = 200) =>
    new Response(JSON.stringify(value), {
      status,
      headers: { "Content-Type": "application/json" },
    });

  type MockSeatPool = {
    planId: string | null;
    planLabel: string | null;
    provider: "stripe" | "apple" | "google" | "none" | "unknown";
    billingStatus: "active" | "past_due" | "trial" | "inactive" | "none" | "unknown";
    includedSeats: number | null;
    paidAddonSeats: number;
    totalSeats: number | null;
    activeMembers: number;
    pendingInvites: number;
    availableSeats: number | null;
    canBuySeats: boolean;
    seatUnitAmount: string | null;
    seatUnitCredit: string | null;
    seatPeriod: "month" | "year" | null;
    scheduledReductionSeats: number | null;
    pooledMonthlyCredits: string | null;
    blockedCode: "billing_past_due" | "billing_required" | "seat_limit_reached" | "no_available_seats" | null;
  };

  let seatPoolMode: "missing" | "pool" = "missing";
  let currentSeatPool: MockSeatPool = {
    planId: "starter",
    planLabel: "Starter",
    provider: "stripe",
    billingStatus: "active",
    includedSeats: 1,
    paidAddonSeats: 0,
    totalSeats: 1,
    activeMembers: 1,
    pendingInvites: 0,
    availableSeats: 0,
    canBuySeats: true,
    seatUnitAmount: "20.000000",
    seatUnitCredit: "15.000000",
    seatPeriod: "month",
    scheduledReductionSeats: null,
    pooledMonthlyCredits: "15.000000",
    blockedCode: "no_available_seats",
  };
  let previewSeq = 0;
  const previewTargets: number[] = [];
  let nextConfirmMode: "completed" | "requires_action_stripe" | "requires_action_unsafe" = "completed";
  let nextReduceFailSeatsInUse = false;
  let nextInviteError: { code: string; status: number } | null = null;
  const reducedTargets: number[] = [];

  globalThis.fetch = (async (input: unknown, init?: RequestInit) => {
    const url = new URL(
      typeof input === "string" ? input : String((input as Request).url),
      "http://localhost",
    );
    const method = init?.method ?? "GET";

    if (url.pathname === "/api/team/members" && method === "GET") {
      return json({
        members: [
          {
            userId: "usr_owner",
            name: "Ada Owner",
            email: "ada@example.test",
            role: "owner",
            joinedAt: "2026-01-01T00:00:00Z",
          },
        ],
      });
    }
    if (url.pathname === "/api/team/invites" && method === "GET") {
      return json({ invites: [] });
    }
    if (url.pathname === "/api/team/seat-pool" && method === "GET") {
      if (seatPoolMode === "missing") {
        return json({ error: { code: "not_found", message: "Not found" } }, 404);
      }
      return json({ seatPool: currentSeatPool });
    }
    if (url.pathname === "/api/account/billing/seats/preview" && method === "POST") {
      const body = JSON.parse(String(init?.body ?? "{}")) as { targetQuantity: number };
      previewTargets.push(body.targetQuantity);
      const id = `op_prev_${++previewSeq}`;
      const added = Math.max(0, body.targetQuantity - currentSeatPool.paidAddonSeats);
      return json({
        operationId: id,
        status: "previewed",
        fromQuantity: currentSeatPool.paidAddonSeats,
        toQuantity: body.targetQuantity,
        chargeNowMinor: added * 1000,
        proratedCredit: added === 1 ? "7.500000" : "15.000000",
        seatUnitAmount: "20.000000",
        seatUnitCredit: "15.000000",
        newMonthlyTotal: `${20 + body.targetQuantity * 20}.000000`,
        newMonthlyCredits: `${15 + body.targetQuantity * 15}.000000`,
        invoiceId: null,
        hostedInvoiceUrl: null,
        scheduleId: null,
        effectiveAt: null,
      });
    }
    if (url.pathname === "/api/account/billing/seats/confirm" && method === "POST") {
      const body = JSON.parse(String(init?.body ?? "{}")) as { operationId: string };
      const target = previewTargets[previewTargets.length - 1] ?? 1;
      if (nextConfirmMode === "requires_action_stripe") {
        return json({
          operationId: body.operationId,
          status: "requires_action",
          fromQuantity: currentSeatPool.paidAddonSeats,
          toQuantity: target,
          chargeNowMinor: 1000,
          proratedCredit: null,
          seatUnitAmount: "20.000000",
          seatUnitCredit: "15.000000",
          newMonthlyTotal: null,
          newMonthlyCredits: null,
          invoiceId: "in_3ds",
          hostedInvoiceUrl: "https://invoice.stripe.com/i/acct_1/test_3ds",
          scheduleId: null,
          effectiveAt: null,
        });
      }
      if (nextConfirmMode === "requires_action_unsafe") {
        return json({
          operationId: body.operationId,
          status: "requires_action",
          fromQuantity: currentSeatPool.paidAddonSeats,
          toQuantity: target,
          chargeNowMinor: 1000,
          proratedCredit: null,
          seatUnitAmount: "20.000000",
          seatUnitCredit: "15.000000",
          newMonthlyTotal: null,
          newMonthlyCredits: null,
          invoiceId: "in_bad",
          hostedInvoiceUrl: "https://evil.example.test/phish",
          scheduleId: null,
          effectiveAt: null,
        });
      }
      currentSeatPool = {
        ...currentSeatPool,
        paidAddonSeats: target,
        totalSeats: 1 + target,
        availableSeats: 1 + target - currentSeatPool.activeMembers - currentSeatPool.pendingInvites,
        pooledMonthlyCredits: `${15 + target * 15}.000000`,
        blockedCode: null,
      };
      return json({
        operationId: body.operationId,
        status: "completed",
        fromQuantity: 0,
        toQuantity: target,
        chargeNowMinor: target * 1000,
        proratedCredit: "15.000000",
        seatUnitAmount: "20.000000",
        seatUnitCredit: "15.000000",
        newMonthlyTotal: `${20 + target * 20}.000000`,
        newMonthlyCredits: `${15 + target * 15}.000000`,
        invoiceId: "in_paid",
        hostedInvoiceUrl: null,
        scheduleId: null,
        effectiveAt: null,
      });
    }
    if (url.pathname === "/api/account/billing/seats/reduce" && method === "POST") {
      if (nextReduceFailSeatsInUse) {
        nextReduceFailSeatsInUse = false;
        return json({ error: { code: "seats_in_use", message: "Seats are currently occupied." } }, 409);
      }
      const body = JSON.parse(String(init?.body ?? "{}")) as { targetQuantity: number };
      reducedTargets.push(body.targetQuantity);
      currentSeatPool = {
        ...currentSeatPool,
        scheduledReductionSeats: body.targetQuantity,
      };
      return json({
        operationId: "op_reduce_1",
        status: "scheduled",
        fromQuantity: currentSeatPool.paidAddonSeats,
        toQuantity: body.targetQuantity,
        chargeNowMinor: null,
        proratedCredit: null,
        seatUnitAmount: "20.000000",
        seatUnitCredit: "15.000000",
        newMonthlyTotal: null,
        newMonthlyCredits: null,
        invoiceId: null,
        hostedInvoiceUrl: null,
        scheduleId: "sub_sched_1",
        effectiveAt: 1798761600,
      });
    }
    if (url.pathname === "/api/team/invites" && method === "POST") {
      if (nextInviteError) {
        const err = nextInviteError;
        nextInviteError = null;
        return json({ error: { code: err.code, message: err.code } }, err.status);
      }
      return json({
        invite: {
          id: "inv_ok",
          email: "new@example.test",
          role: "member",
          expiresAt: "2027-01-01T00:00:00Z",
        },
      });
    }
    return json({ error: `Unexpected ${method} ${url.pathname}` }, 404);
  }) as typeof fetch;

  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);

  const rerender = async () => {
    await act(async () => {
      root.render(React.createElement("div"));
    });
    await act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(Members, { viewer: { operator: true, readOnly: false }, projects: [] }),
        ),
      );
    });
  };

  // 1) Graceful degradation when GET /api/team/seat-pool returns 404
  await rerender();
  await settle(() => {
    assert(container.textContent?.includes("Ada Owner"), "Members list should still render on 404 seat-pool");
    assert(!container.querySelector('[aria-label="Workspace seats"]'), "Seat pool card omitted when 404");
  });

  // 2) Seat pool card renders with 0 available seats + triggers Invite gate -> Buy seats modal
  seatPoolMode = "pool";
  await rerender();
  await settle(() => {
    const card = container.querySelector('[aria-label="Workspace seats"]');
    assert(card, "Seat pool card should render");
    assert(card.textContent?.includes("Starter"), "Plan label missing");
    assert(card.textContent?.includes("1 / 1"), "Occupied/total seats missing");
    assert(card.textContent?.includes("0 available"), "Available seats missing");
    assert(card.textContent?.includes("1,500"), "Pooled monthly credits missing");
  });

  const inviteBtn = Array.from(container.querySelectorAll<HTMLButtonElement>("button")).find(
    (b) => b.textContent?.includes("Invite"),
  )!;
  await act(async () => {
    inviteBtn.click();
  });
  await settle(() => {
    const dialog = document.querySelector('[role="dialog"]');
    assert(dialog, "NewInviteModal should open as dialog");
    const sendBtn = Array.from(dialog.querySelectorAll<HTMLButtonElement>("button")).find(
      (b) => b.textContent?.trim() === "Send invite",
    )!;
    assert(sendBtn.disabled, "Send invite must be disabled when availableSeats === 0");
    assert(
      Array.from(dialog.querySelectorAll<HTMLButtonElement>("button")).some(
        (b) => b.textContent?.trim() === "Buy additional seats",
      ),
      "Buy additional seats button should appear inside gated invite modal",
    );
  });

  // Click "Buy additional seats" inside NewInviteModal -> transitions to BuySeatsModal
  const buyFromGate = Array.from(document.querySelectorAll<HTMLButtonElement>("button")).find(
    (b) => b.textContent?.trim() === "Buy additional seats",
  )!;
  await act(async () => {
    buyFromGate.click();
  });
  await settle(() => {
    const dialog = document.querySelector('[role="dialog"]');
    assert(dialog?.textContent?.includes("Buy additional seats"), "BuySeatsModal should open");
    assert(previewTargets.includes(1), "Initial preview should request targetQuantity=1");
    assert(dialog?.textContent?.includes("$10"), "Prorated $10 preview amount missing");
    assert(dialog?.textContent?.includes("+750"), "Prorated +750 credits missing");
  });

  // Increment stepper to +2 seats
  const plusBtn = document.querySelector<HTMLButtonElement>('button[aria-label="Increase seats"]')!;
  await act(async () => {
    plusBtn.click();
  });
  await settle(() => {
    assert(previewTargets.includes(2), "Incremented preview should request targetQuantity=2");
    assert(document.body.textContent?.includes("$20"), "Updated $20 prorated amount missing");
    assert(document.body.textContent?.includes("+1,500"), "Updated +1,500 prorated credits missing");
  });

  // Confirm purchase -> refreshes seat pool & returns to NewInviteModal (now unblocked!)
  const confirmBtn = Array.from(document.querySelectorAll<HTMLButtonElement>("button")).find(
    (b) => b.textContent?.trim() === "Confirm & pay",
  )!;
  await act(async () => {
    confirmBtn.click();
  });
  await settle(() => {
    const dialog = document.querySelector('[role="dialog"]');
    assert(dialog && dialog.textContent?.includes("Invite member"), "Should return to NewInviteModal after seat purchase");
    const sendBtn = Array.from(dialog.querySelectorAll<HTMLButtonElement>("button")).find(
      (b) => b.textContent?.trim() === "Send invite",
    )!;
    assert(!sendBtn.disabled, "Send invite should now be enabled with 2 available seats");
    assert(container.textContent?.includes("1 / 3"), "Seat pool summary card should update to 1 / 3");
  });

  // 3) Server 409 no_available_seats refusal keeps NewInviteModal open and shows alert inline
  const emailInput = document.querySelector<HTMLInputElement>('input[type="email"]')!;
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await act(async () => {
    setter.call(emailInput, "race@example.test");
    emailInput.dispatchEvent(new Event("input", { bubbles: true }));
  });
  nextInviteError = { code: "no_available_seats", status: 409 };
  const sendBtnNow = Array.from(document.querySelectorAll<HTMLButtonElement>("button")).find(
    (b) => b.textContent?.trim() === "Send invite",
  )!;
  await act(async () => {
    sendBtnNow.click();
  });
  await settle(() => {
    const alert = document.querySelector('[role="dialog"] [role="alert"]');
    assert(alert?.textContent?.includes("All seats in your workspace plan"), "Expected 409 no_available_seats alert");
  });

  // Close modal via Escape
  await act(async () => {
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  });
  await settle(() => {
    assert(!document.querySelector('[role="dialog"]'), "Escape should close modal");
  });

  // 4) ReduceSeatsModal: test seats_in_use refusal then successful scheduled reduction
  const reduceBtn = Array.from(container.querySelectorAll<HTMLButtonElement>("button")).find(
    (b) => b.textContent?.trim() === "Reduce seats",
  )!;
  await act(async () => {
    reduceBtn.click();
  });
  await settle(() => {
    assert(document.querySelector('[role="dialog"]')?.textContent?.includes("Reduce paid seats"), "ReduceSeatsModal should open");
  });
  nextReduceFailSeatsInUse = true;
  const schedBtn = Array.from(document.querySelectorAll<HTMLButtonElement>("button")).find(
    (b) => b.textContent?.trim() === "Schedule reduction",
  )!;
  await act(async () => {
    schedBtn.click();
  });
  await settle(() => {
    assert(
      document.querySelector('[role="dialog"] [role="alert"]')?.textContent?.includes("Remove a member or revoke a pending invite"),
      "409 seats_in_use error should render inline",
    );
  });
  await act(async () => {
    schedBtn.click();
  });
  await settle(() => {
    assert(reducedTargets.includes(1), "Scheduled targetQuantity=1 expected");
    assert(!document.querySelector('[role="dialog"]'), "ReduceSeatsModal should close after scheduling");
    assert(container.textContent?.includes("Scheduled for next renewal"), "Scheduled reduction callout should appear");
  });

  // 5) BuySeatsModal requires_action: accepts Stripe invoice URL and rejects non-Stripe URL
  const buyBtn = Array.from(container.querySelectorAll<HTMLButtonElement>("button")).find(
    (b) => b.textContent?.trim() === "Buy seats",
  )!;
  await act(async () => {
    buyBtn.click();
  });
  await settle(() => {
    assert(document.querySelector('[role="dialog"]')?.textContent?.includes("Confirm & pay"), "BuySeatsModal should reopen");
  });
  nextConfirmMode = "requires_action_unsafe";
  await act(async () => {
    Array.from(document.querySelectorAll<HTMLButtonElement>("button"))
      .find((b) => b.textContent?.trim() === "Confirm & pay")!
      .click();
  });
  await settle(() => {
    assert(
      document.querySelector('[role="dialog"] [role="alert"]')?.textContent?.includes("Payment verification URL is unavailable"),
      "Unsafe non-Stripe URL must be refused",
    );
  });
  await act(async () => {
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  });
  await act(async () => {
    buyBtn.click();
  });
  await settle(() => {
    assert(document.querySelector('[role="dialog"]')?.textContent?.includes("Confirm & pay"), "BuySeatsModal ready for 3DS test");
  });
  nextConfirmMode = "requires_action_stripe";
  await act(async () => {
    Array.from(document.querySelectorAll<HTMLButtonElement>("button"))
      .find((b) => b.textContent?.trim() === "Confirm & pay")!
      .click();
  });
  await settle(() => {
    const link = document.querySelector<HTMLAnchorElement>('[role="dialog"] a');
    assert(link?.getAttribute("href") === "https://invoice.stripe.com/i/acct_1/test_3ds", "Safe Stripe 3DS link should render");
  });
  await act(async () => {
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  });

  // 6) Past-due + Mobile IAP card states render cleanly without crashing
  currentSeatPool = {
    ...currentSeatPool,
    provider: "apple",
    billingStatus: "past_due",
    canBuySeats: false,
    blockedCode: "billing_past_due",
    scheduledReductionSeats: null,
  };
  await rerender();
  await settle(() => {
    assert(container.textContent?.includes("Billing payment is past due"), "Past due warning should render");
  });
  currentSeatPool = {
    ...currentSeatPool,
    billingStatus: "active",
    blockedCode: "no_available_seats",
    availableSeats: 0,
  };
  await rerender();
  await settle(() => {
    assert(container.textContent?.includes("App Store / Google Play"), "IAP info notice should render");
  });

  await act(async () => {
    root.unmount();
  });
  console.log("membersSeatPool tests passed.");
}

main().catch((err) => {
  console.error(err);
  throw err;
});
