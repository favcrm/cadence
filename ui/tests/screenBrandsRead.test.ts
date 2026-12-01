import { parseChild, RECORD_CALL_VERBS, RECORD_SLOT_VERBS, type RecordCallVerb, type ScreenPush } from "../src/features/workspace-apps/screen/screenProtocol";
import { parseMount, ScreenChannel, type MountReceipt } from "../src/features/workspace-apps/screen/screenLifecycle";
import { recordServices } from "../src/features/workspace-apps/screen/screenServices";
import { readOnlyReceipt } from "../src/features/workspace-apps/screen/screenReadOnly";

// CAD-2958: exercise the receipt, frame bridge and service together. Fetch is
// the synthetic hosted API boundary; no Planner or mutation is involved.
const assert = {
  equal(actual: unknown, expected: unknown, why: string): void {
    if (actual !== expected) throw new Error(`${why}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
  },
  ok(value: unknown, why: string): void {
    if (!value) throw new Error(why);
  },
};
const verbs = ["brands.list", "brands.show"] as const;
const token = "a".repeat(64);
const digest = `sha256:${"d".repeat(64)}`;
const receipt: MountReceipt = {
  mount: `/api/app-screen/${"b".repeat(64)}`,
  bridge_nonce: "c".repeat(64), generation: 1, tag: "app", action_token: token,
  tools: [], host_contract: "screen-records.v1", operations: [...verbs, "records.create"], navigation: null,
  install_id: "inst-1", context_id: "ctx-1", digest,
  display_scope_key: "e".repeat(64), display_session_key: "f".repeat(64), remote_images: [],
};
const projection: ScreenPush = {
  v: 1, op: "screen", install_id: "inst-1", digest, tag: "app", context_id: "ctx-1",
  installation: { install_id: "inst-1", digest, title: "App", name: "app", version: "1", summary: "" },
  contexts: [{ id: "ctx-1", label: "context" }], runs: [], outbox: [], now: 1,
  publish_intents: { status: "loading", withheld: 0, rows: [] },
};
type Reply = { id?: string; ok?: boolean; data?: unknown; refusal?: { code?: string; text?: string } };
class Port {
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onmessageerror: (() => void) | null = null;
  closed = false;
  private sent: Reply[] = [];
  private waiters = new Map<string, { resolve: (reply: Reply) => void; reject: (error: Error) => void }>();
  start(): void {}
  close(): void {
    this.closed = true;
    for (const waiter of this.waiters.values()) waiter.reject(new Error("Frame closed before reply"));
    this.waiters.clear();
  }
  postMessage(value: unknown): void {
    if (!value || typeof value !== "object" || !("id" in value) || typeof value.id !== "string") return;
    // Messages originate from the in-process bridge under test.
    const reply = value as Reply;
    this.sent.push(reply);
    const waiter = this.waiters.get(value.id);
    if (waiter) { this.waiters.delete(value.id); waiter.resolve(reply); }
  }
  receive(value: unknown): void { this.onmessage?.({ data: value }); }
  reply(id: string): Promise<Reply> {
    const found = this.sent.find(value => value.id === id);
    if (found) return Promise.resolve(found);
    if (this.closed) return Promise.reject(new Error("Frame closed before reply"));
    // The tests target ES2023, which does not declare Promise.withResolvers.
    return new Promise((resolve, reject) => { this.waiters.set(id, { resolve, reject }); });
  }
}

async function main(): Promise<void> {
  const savedFetch = globalThis.fetch;
  const requests: { operation: string; args: unknown; action_token: string }[] = [];
  const brand = { slug: "acme", name: "Acme" };
  const list = { brands: [brand], mapping: { acme: "acme" } };
  const show = { found: true, slug: "acme", brand };
  const privateText = "private upstream authorization detail";
  let deny = false;
  let planners = 0;
  let retired = 0;
  globalThis.fetch = (async (url: RequestInfo | URL, init?: RequestInit) => {
    assert.equal(String(url), "/api/app-screen-services/call", "read uses only the call endpoint");
    assert.equal(init?.method, "POST", "read is forwarded as a service call");
    const body = JSON.parse(String(init?.body));
    requests.push(body);
    const response = deny ? { code: "owner_required", error: privateText }
      : body.operation === "brands.list" ? list : show;
    return new Response(JSON.stringify(response), { status: deny ? 403 : 200, headers: { "Content-Type": "application/json" } });
  }) as typeof fetch;
  try {
    for (const verb of verbs) {
      assert.ok((RECORD_CALL_VERBS as readonly string[]).includes(verb), `${verb} is a call`);
      assert.equal((RECORD_SLOT_VERBS as readonly string[]).includes(verb), false, `${verb} is not a Planner slot`);
    }
    const parsed = parseMount(receipt, "app");
    if (!parsed) throw new Error("the granted records receipt must mount");
    const readOnly = readOnlyReceipt(parsed);
    assert.equal(JSON.stringify(readOnly.operations), JSON.stringify(verbs), "Canvas advertises both brand reads but not the granted write");
    const services = recordServices(readOnly, "brands-read-test", {
      current: () => true, refused: () => { retired++; }, command: () => {},
    });
    const source = {} as Window;
    function mount(grant: MountReceipt): Port {
      const port = new Port();
      const channel = new ScreenChannel(source, grant, projection, () => {}, () => {}, () => {}, async () => null, {
        call: (verb, args) => services.call(verb as RecordCallVerb, args),
        planner: async () => { planners++; return { code: "forbidden", text: "not a slot" }; },
        onSlot: () => {}, onLink: () => {},
      });
      channel.receive({ source, origin: "null", data: { v: 1, op: "init", tag: "app", bridge_nonce: grant.bridge_nonce, generation: 1 }, ports: [port as unknown as MessagePort] });
      port.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-records.v1"] });
      return port;
    }
    const port = mount(readOnly);
    for (const [id, verb, args, expected] of [
      ["list", "brands.list", {}, list],
      ["show", "brands.show", { slug: "acme" }, show],
    ] as const) {
      port.receive({ v: 2, op: "call", id, verb, args });
      const reply = await port.reply(id);
      assert.equal(reply.ok, true, `${verb} succeeds in the frame`);
      assert.equal(JSON.stringify(reply.data), JSON.stringify(expected), `${verb} returns the API result to the frame`);
      const request = requests[requests.length - 1];
      assert.equal(request.operation, verb, `${verb} reaches the API unchanged`);
      assert.equal(JSON.stringify(request.args), JSON.stringify(args), `${verb} preserves arguments`);
      assert.equal(request.action_token, token, `${verb} uses the mount receipt token`);
    }
    assert.equal(requests.length, 2, "each read makes one service request");
    assert.equal(port.closed, false, "successful reads keep the frame mounted");

    for (const verb of verbs) {
      const other = verbs.filter(value => value !== verb);
      assert.equal(parseChild({ v: 2, op: "call", id: "missing", verb, args: {} }, other), null, `${verb} is refused without its receipt grant`);
      const ungranted = mount({ ...readOnly, operations: other });
      const before = requests.length;
      ungranted.receive({ v: 2, op: "call", id: "missing", verb, args: {} });
      assert.equal(ungranted.closed, true, `${verb} without a grant closes the frame`);
      assert.equal(requests.length, before, `${verb} without a grant is not forwarded`);
    }

    deny = true;
    // Compare against the established read path rather than duplicating its wording.
    const referenceServices = recordServices({ ...receipt, operations: ["records.list"] }, "brands-read-test", {
      current: () => true, refused: () => { retired++; }, command: () => {},
    });
    const beforeReference = requests.length;
    const reference = await referenceServices.call("records.list", {});
    assert.equal(requests.length, beforeReference + 1, "the reference read reaches the server");
    assert.equal(reference.ok, false, "the established read receives the server refusal");
    if (reference.ok) throw new Error("expected read refusal");
    assert.equal(reference.refusal.code, "owner_required", "the reference is the owner-specific read refusal");
    for (const verb of verbs) {
      const id = `denied-${verb.replace(".", "-")}`;
      port.receive({ v: 2, op: "call", id, verb, args: {} });
      const reply = await port.reply(id);
      assert.equal(reply.ok, false, `${verb} returns the server refusal`);
      assert.equal(reply.refusal?.code, "owner_required", `${verb} keeps the authorization code`);
      assert.equal(reply.refusal?.text, reference.refusal.text, `${verb} uses the existing read-specific wording`);
      assert.equal(reply.refusal?.text?.includes(privateText), false, `${verb} does not expose private server text`);
    }
    assert.equal(port.closed, false, "owner-required reads do not close the frame");
    assert.equal(retired, 0, "owner-required reads do not invalidate the mount");
    assert.equal(planners, 0, "no read enters the Planner");
  } finally {
    globalThis.fetch = savedFetch;
  }
}
void main().catch(error => { throw error; });
