import { recordServices } from "../src/features/workspace-apps/screen/screenServices";
import type { MountReceipt } from "../src/features/workspace-apps/screen/screenLifecycle";
import type { ActionArgs, ActionResult } from "../src/features/workspace-apps/screen/screenProtocol";

const assert = {
  equal(actual: unknown, expected: unknown, why: string): void {
    if (actual !== expected) throw new Error(`${why}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
  },
  ok(value: unknown, why: string): void { if (!value) throw new Error(why); },
};

function field(value: unknown, key: string): unknown {
  return value !== null && typeof value === "object" ? (value as Record<string, unknown>)[key] : undefined;
}

type Request = { operation: string; args: ActionArgs; reply: (body: unknown, status?: number) => void };
type Fixture = {
  services: { call: (operation: "records.show", args: ActionArgs) => Promise<ActionResult> };
  requests: Request[];
  commands: unknown[];
  visited: string[];
  move: (href: string | null) => void;
  refused: () => number;
  retire: () => void;
};
const receipt: MountReceipt = {
  mount: `/api/app-screen/${"b".repeat(64)}`,
  bridge_nonce: "c".repeat(64), generation: 1, tag: "waba", action_token: "a".repeat(64),
  tools: [], host_contract: "screen-records.v1", operations: ["records.show", "records.update"], navigation: null,
  install_id: "inst-1", context_id: "ctx-1", digest: `sha256:${"d".repeat(64)}`,
  display_scope_key: "e".repeat(64), display_session_key: "f".repeat(64), remote_images: [],
};
const revision = "11111111-1111-4111-8111-111111111111";
const openArgs = { waba_crm: { action: "open", conversation_id: "cw_one", expected_revision: revision } };
const hostReply = {
  state: "opening",
  host_command: { operation: "crm.customer.open", conversation_id: "cw_one", args: { customer_id: "cus_one", install_id: "crm_inst_1" } },
};

function fixture(withNavigation = true): Fixture {
  const requests: Request[] = [];
  const commands: unknown[] = [];
  let current = true;
  let refused = 0;
  let location: string | null = "/apps/waba";
  const visited: string[] = [];
  globalThis.fetch = ((url: string, init?: RequestInit) => {
    assert.equal(url, "/api/app-screen-services/call", "only a screen service call reaches the wire");
    assert.ok(init, "request init is present");
    const body = JSON.parse(String(init!.body)) as { operation: string; args: ActionArgs };
    return new Promise<Response>(resolve => {
      requests.push({ operation: body.operation, args: body.args, reply: (response, status = 200) => resolve(new Response(JSON.stringify(response), { status, headers: { "Content-Type": "application/json" } })) });
    });
  }) as typeof fetch;
  const host = {
    current: () => current,
    refused: () => { refused++; },
    command: (command: unknown) => { commands.push(command); },
    ...(withNavigation ? { crmNavigation: {
      location: () => location,
      open: (href: string) => { visited.push(href); location = href; return true; },
    } } : {}),
  };
  const services = recordServices(receipt, "waba-navigation-test", host);
  return { services, requests, commands, visited, refused: () => refused, move: (href: string | null) => { location = href; }, retire: () => { current = false; } };
}

async function issue(fx: Fixture, response: unknown = hostReply): Promise<unknown> {
  const request = fx.services.call("records.show", openArgs);
  const wire = fx.requests[fx.requests.length - 1];
  assert.ok(wire, "open reaches the service");
  assert.equal(wire.operation, "records.show", "open uses the existing read operation");
  assert.equal(field(field(wire.args, "waba_crm"), "conversation_id"), "cw_one", "open identifies the selected conversation");
  assert.equal(field(field(wire.args, "waba_crm"), "expected_revision"), revision, "open pins the linked revision");
  wire.reply(response);
  return await request;
}

function receiptFrom(result: unknown): string {
  assert.equal(field(result, "ok"), true, "open succeeds");
  const data = field(result, "data");
  assert.equal(field(data, "state"), "opening", "open is pending until consumed");
  assert.equal(field(data, "host_command"), undefined, "trusted command is not exposed to the frame");
  const token = field(data, "navigation_receipt");
  assert.ok(typeof token === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(token), "frame receives an opaque UUID receipt");
  return token as string;
}

async function consume(fx: Fixture, token: string) {
  return fx.services.call("records.show", { waba_crm: { action: "navigate", navigation_receipt: token } });
}

async function run(): Promise<void> {
  const originalFetch = globalThis.fetch;
  const originalNow = Date.now;
  try {
    const fx = fixture();
    const token = receiptFrom(await issue(fx));
    assert.equal(fx.visited.length, 0, "the async open response does not navigate");
    assert.equal(fx.commands.length, 0, "the response is not dispatched as an immediate host command");
    const result = await consume(fx, token);
    assert.equal(result.ok, true, "current receipt is accepted");
    assert.equal(field(result.ok ? result.data : null, "state"), "opened", "consume acknowledges navigation");
    assert.equal(fx.visited.length, 1, "consume navigates once");
    assert.equal(fx.visited[0], "/apps/crm?install=crm_inst_1&record=cus_one", "navigation opens the linked customer in the trusted CRM installation");
    assert.equal(fx.requests.length, 1, "consumption never makes a network request");
    assert.equal((await consume(fx, token)).ok, false, "receipt cannot be reused");
    assert.equal(fx.visited.length, 1, "reuse does not navigate");
    assert.equal(fx.requests.length, 1, "reuse stays local");

    const member = fixture(false);
    const denied = await member.services.call("records.show", openArgs);
    assert.equal(denied.ok, false, "a host without CRM navigation refuses the opener");
    assert.equal(member.requests.length, 0, "member opener is refused before HTTP");
    assert.equal(member.refused(), 0, "member Inbox is not retired or revoked");
    assert.equal(member.commands.length, 0, "member opener dispatches no host command");
    const ordinaryRead = member.services.call("records.show", { record_id: "inbox_record" });
    assert.equal(member.requests.length, 1, "the admitted member can still make an ordinary read");
    member.requests[0].reply({ record: { id: "inbox_record" } });
    assert.equal((await ordinaryRead).ok, true, "ordinary Inbox read remains available");
    assert.equal(member.refused(), 0, "ordinary Inbox remains mounted");

    const wrong = fixture();
    const wrongToken = receiptFrom(await issue(wrong));
    assert.equal((await consume(wrong, "00000000-0000-4000-8000-000000000000")).ok, false, "unknown receipt is refused");
    assert.equal(wrong.visited.length, 0, "unknown receipt cannot navigate");
    assert.equal(wrong.requests.length, 1, "unknown receipt stays local");
    assert.equal((await consume(wrong, wrongToken)).ok, true, "an unrelated receipt does not consume the real one");

    const moved = fixture();
    const movedToken = receiptFrom(await issue(moved));
    moved.move("/apps/settings");
    assert.equal((await consume(moved, movedToken)).ok, false, "receipt is refused after leaving WABA");
    assert.equal(moved.visited.length, 0, "leaving WABA prevents navigation");
    assert.equal(moved.requests.length, 1, "moved context stays local");

    const retired = fixture();
    const retiredToken = receiptFrom(await issue(retired));
    retired.retire();
    assert.equal((await consume(retired, retiredToken)).ok, false, "retired mount cannot consume a receipt");
    assert.equal(retired.visited.length, 0, "retired mount cannot navigate");
    assert.equal(retired.requests.length, 1, "retired mount does not make another request");

    const late = fixture();
    const pending = late.services.call("records.show", openArgs);
    late.retire();
    late.requests[0].reply(hostReply);
    assert.equal((await pending).ok, false, "a response arriving after retirement is refused");
    assert.equal(late.visited.length, 0, "a late response cannot navigate");
    assert.equal(late.commands.length, 0, "a late response dispatches no command");

    const leftWhilePending = fixture();
    const pendingMove = leftWhilePending.services.call("records.show", openArgs);
    leftWhilePending.move("/apps/settings");
    leftWhilePending.requests[0].reply(hostReply);
    const movedReply = await pendingMove;
    const lateToken = field(field(movedReply, "data"), "navigation_receipt");
    if (typeof lateToken === "string") assert.equal((await consume(leftWhilePending, lateToken)).ok, false, "receipt from a stale context cannot navigate");
    assert.equal(leftWhilePending.visited.length, 0, "leaving while the response is pending cannot navigate");

    const malformed = [
      { state: "opening", host_command: { operation: "crm.customer.open", conversation_id: "cw_other", args: { customer_id: "cus_one", install_id: "crm_inst_1" } } },
      { state: "opening", host_command: { operation: "crm.customer.open", conversation_id: "cw_one", args: { customer_id: "../settings", install_id: "crm_inst_1" } } },
      { state: "opening", host_command: { operation: "crm.customer.open", conversation_id: "cw_one", args: { customer_id: "cus_one", install_id: "crm_inst_1", href: "/apps/settings" } } },
      { state: "opening", host_command: { operation: "crm.customer.open", args: { customer_id: "cus_one", install_id: "crm_inst_1" } } },
      { state: "opening", host_command: { operation: "connections.connect", args: { url: "https://example.invalid/" } } },
    ];
    for (const response of malformed) {
      const invalid = fixture();
      const reply = await issue(invalid, response);
      assert.ok(!field(field(reply, "data"), "navigation_receipt"), "malformed or wrong-conversation command issues no receipt");
      assert.equal(invalid.visited.length, 0, "malformed command never navigates");
      assert.equal(invalid.commands.length, 0, "malformed command never reaches a command sink");
    }

    let now = originalNow();
    Date.now = () => now;
    const expired = fixture();
    const expiredToken = receiptFrom(await issue(expired));
    now += 24 * 60 * 60 * 1000;
    assert.equal((await consume(expired, expiredToken)).ok, false, "expired receipt is refused");
    assert.equal(expired.visited.length, 0, "expired receipt cannot navigate");
    assert.equal(expired.requests.length, 1, "expiration is checked without network");
  } finally {
    globalThis.fetch = originalFetch;
    Date.now = originalNow;
  }
}

run().catch(error => { throw error; });
