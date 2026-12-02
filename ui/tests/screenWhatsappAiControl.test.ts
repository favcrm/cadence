import { parseChild, RECORD_CALL_VERBS, RECORD_SLOT_VERBS, type RecordCallVerb, type ScreenPush } from "../src/features/workspace-apps/screen/screenProtocol";
import { parseMount, ScreenChannel, type MountReceipt } from "../src/features/workspace-apps/screen/screenLifecycle";
import { recordServices, SCREEN_READ_VERBS } from "../src/features/workspace-apps/screen/screenServices";
import { READ_ONLY_OPERATIONS, readOnlyReceipt } from "../src/features/workspace-apps/screen/screenReadOnly";

// CAD-2966: exercise the hosted WhatsApp AI control operations through the
// receipt, read-only narrowing, ScreenChannel bridge, and service boundary.
const assert = {
  equal(actual: unknown, expected: unknown, why: string): void {
    if (actual !== expected) throw new Error(`${why}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
  },
  ok(value: unknown, why: string): void {
    if (!value) throw new Error(why);
  },
};

const READ_VERB = "whatsapp.ai_rules.list" as const;
const WRITE_VERBS = ["whatsapp.ai_rules.upsert", "whatsapp.ai_rules.delete", "whatsapp.ai_pause.set"] as const;
const ALL_VERBS = [READ_VERB, ...WRITE_VERBS] as const;

const token = "a".repeat(64);
const digest = `sha256:${"d".repeat(64)}`;
const receipt: MountReceipt = {
  mount: `/api/app-screen/${"b".repeat(64)}`,
  bridge_nonce: "c".repeat(64),
  generation: 1,
  tag: "app",
  action_token: token,
  tools: [],
  host_contract: "screen-records.v1",
  operations: [...ALL_VERBS],
  navigation: null,
  install_id: "inst-1",
  context_id: "ctx-1",
  digest,
  display_scope_key: "e".repeat(64),
  display_session_key: "f".repeat(64),
  remote_images: [],
};

const projection: ScreenPush = {
  v: 1,
  op: "screen",
  install_id: "inst-1",
  digest,
  tag: "app",
  context_id: "ctx-1",
  installation: { install_id: "inst-1", digest, title: "App", name: "app", version: "1", summary: "" },
  contexts: [{ id: "ctx-1", label: "context" }],
  runs: [],
  outbox: [],
  now: 1,
  publish_intents: { status: "loading", withheld: 0, rows: [] },
};

type Reply = { id?: string; ok?: boolean; data?: unknown; refusal?: { code?: string; text?: string } };

class Port {
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onmessageerror: (() => void) | null = null;
  closed = false;
  private sent: Reply[] = [];
  screens: { actions?: string[] }[] = [];
  private waiters = new Map<string, { resolve: (reply: Reply) => void; reject: (error: Error) => void }>();
  start(): void {}
  close(): void {
    this.closed = true;
    for (const waiter of this.waiters.values()) waiter.reject(new Error("Frame closed before reply"));
    this.waiters.clear();
  }
  postMessage(value: unknown): void {
    if (!value || typeof value !== "object" || !("v" in value) || !("op" in value)) return;
    if (value.v === 2 && value.op === "screen") {
      this.screens.push(value as { actions?: string[] });
      return;
    }
    if (value.v !== 2 || value.op !== "reply" || !("id" in value) || typeof value.id !== "string") return;
    const reply = value as Reply;
    this.sent.push(reply);
    const waiter = this.waiters.get(value.id);
    if (waiter) {
      this.waiters.delete(value.id);
      waiter.resolve(reply);
    }
  }
  receive(value: unknown): void { this.onmessage?.({ data: value }); }
  reply(id: string): Promise<Reply> {
    const found = this.sent.find(value => value.id === id);
    if (found) return Promise.resolve(found);
    if (this.closed) return Promise.reject(new Error("Frame closed before reply"));
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.waiters.delete(id);
        reject(new Error(`Timed out waiting for bridge reply ${id}`));
      }, 3000);
      this.waiters.set(id, {
        resolve: reply => { clearTimeout(timer); resolve(reply); },
        reject: error => { clearTimeout(timer); reject(error); },
      });
    });
  }
}

async function main(): Promise<void> {
  const savedFetch = globalThis.fetch;
  const requests: { operation: string; args: unknown; action_token: string }[] = [];
  const listResponse = { viewer_role: "owner", rules: [{ id: "rule-1", mode: "auto" }], pauses: [] };
  const upsertResponse = { ok: true, rule: { id: "rule-1", scope: "chat", mode: "manual" } };
  const deleteResponse = { ok: true, rule_id: "rule-1" };
  const pauseResponse = { ok: true, paused: true };
  const privateText = "private upstream waba ai control detail";
  let mode: "ok" | "deny_access" | "owner_required" = "ok";
  let planners = 0;
  let retired = 0;

  globalThis.fetch = (async (url: RequestInfo | URL, init?: RequestInit) => {
    assert.equal(String(url), "/api/app-screen-services/call", "waba ai control uses only the call endpoint");
    assert.equal(init?.method, "POST", "call is forwarded as POST");
    const body = JSON.parse(String(init?.body));
    requests.push(body);
    if (mode === "deny_access") {
      return new Response(
        JSON.stringify({ code: "screen_access_denied", error: privateText }),
        { status: 403, headers: { "Content-Type": "application/json" } },
      );
    }
    if (mode === "owner_required") {
      return new Response(
        JSON.stringify({ code: "owner_required", error: "Only a workspace owner may update WABA AI rules." }),
        { status: 409, headers: { "Content-Type": "application/json" } },
      );
    }
    const response = body.operation === READ_VERB
      ? listResponse
      : body.operation === "whatsapp.ai_rules.upsert"
        ? upsertResponse
        : body.operation === "whatsapp.ai_rules.delete"
          ? deleteResponse
          : pauseResponse;
    return new Response(JSON.stringify(response), { status: 200, headers: { "Content-Type": "application/json" } });
  }) as typeof fetch;

  try {
    for (const verb of ALL_VERBS) {
      assert.ok((RECORD_CALL_VERBS as readonly string[]).includes(verb), `${verb} is a call verb`);
      assert.equal((RECORD_SLOT_VERBS as readonly string[]).includes(verb), false, `${verb} is not a Planner slot`);
    }
    assert.ok(SCREEN_READ_VERBS.has(READ_VERB), `${READ_VERB} is a screen read`);
    assert.ok(READ_ONLY_OPERATIONS.includes(READ_VERB), `${READ_VERB} is allowed on read-only mounts`);
    for (const verb of WRITE_VERBS) {
      assert.equal(SCREEN_READ_VERBS.has(verb), false, `${verb} is not a screen read`);
      assert.equal(READ_ONLY_OPERATIONS.includes(verb), false, `${verb} is excluded from read-only mounts`);
    }

    const parsed = parseMount(receipt, "app");
    if (!parsed) throw new Error("the granted receipt must mount");
    const readOnly = readOnlyReceipt(parsed);
    assert.equal(JSON.stringify(readOnly.operations), JSON.stringify([READ_VERB]), "readOnlyReceipt keeps only whatsapp.ai_rules.list");

    const source = {} as Window;
    function mount(grant: MountReceipt) {
      let current = true;
      let retirements = 0;
      const services = recordServices(grant, "waba-ai-control-test", {
        current: () => current,
        refused: () => { current = false; retirements++; retired++; },
        command: () => {},
      });
      const port = new Port();
      const channel = new ScreenChannel(source, grant, projection, () => {}, () => {}, () => {}, async () => null, {
        call: (verb, args) => services.call(verb as RecordCallVerb, args),
        planner: async () => { planners++; return { code: "forbidden", text: "not a slot" }; },
        onSlot: () => {},
        onLink: () => {},
      });
      channel.receive({
        source,
        origin: "null",
        data: { v: 1, op: "init", tag: "app", bridge_nonce: grant.bridge_nonce, generation: 1 },
        ports: [port as unknown as MessagePort],
      });
      port.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-records.v1"] });
      return { port, services, retirements: () => retirements };
    }

    function assertActions(port: Port, granted: readonly string[]): void {
      assert.equal(port.screens.length, 1, "frame receives its screen push");
      const actions = port.screens[0].actions ?? [];
      for (const verb of ALL_VERBS) {
        assert.equal(actions.includes(verb), granted.includes(verb), `${verb} advertisement follows receipt`);
      }
    }

    // 1. Granted interactive mount forwards all four operations cleanly.
    const rw = mount(parsed);
    assertActions(rw.port, ALL_VERBS);
    for (const [id, verb, args, expected] of [
      ["list", "whatsapp.ai_rules.list", {}, listResponse],
      ["upsert", "whatsapp.ai_rules.upsert", { scope: "chat", scope_key: "123@s.whatsapp.net", mode: "manual" }, upsertResponse],
      ["delete", "whatsapp.ai_rules.delete", { rule_id: "rule-1" }, deleteResponse],
      ["pause", "whatsapp.ai_pause.set", { conversation_id: "123@s.whatsapp.net", action: "pause" }, pauseResponse],
    ] as const) {
      rw.port.receive({ v: 2, op: "call", id, verb, args });
      const reply = await rw.port.reply(id);
      assert.equal(reply.ok, true, `${verb} succeeds through the bridge`);
      assert.equal(JSON.stringify(reply.data), JSON.stringify(expected), `${verb} returns API payload`);
      const request = requests[requests.length - 1];
      assert.equal(request.operation, verb, `${verb} operation forwarded unchanged`);
      assert.equal(JSON.stringify(request.args), JSON.stringify(args), `${verb} preserves arguments`);
      assert.equal(request.action_token, token, `${verb} sends receipt action_token`);
    }
    assert.equal(requests.length, 4, "all four verbs forward once each");
    assert.equal(rw.port.closed, false, "successful calls keep frame mounted");

    // 2. Read-only Canvas mount admits whatsapp.ai_rules.list and refuses the three writes without calling fetch.
    const ro = mount(readOnly);
    assertActions(ro.port, [READ_VERB]);
    ro.port.receive({ v: 2, op: "call", id: "ro-list", verb: READ_VERB, args: {} });
    const roListReply = await ro.port.reply("ro-list");
    assert.equal(roListReply.ok, true, "read-only mount allows whatsapp.ai_rules.list");
    for (const verb of WRITE_VERBS) {
      assert.equal(parseChild({ v: 2, op: "call", id: "ro-write", verb, args: {} }, readOnly.operations ?? []), null, `${verb} refused on read-only frame`);
      const before = requests.length;
      const serviceRes = await ro.services.call(verb, {});
      assert.equal(serviceRes.ok, false, `${verb} refused by recordServices on read-only mount`);
      assert.equal(requests.length, before, `${verb} on read-only mount does not call fetch`);
    }

    // 3. Ungranted mount refuses missing verbs locally without calling fetch.
    for (const verb of ALL_VERBS) {
      const other = ALL_VERBS.filter(value => value !== verb);
      assert.equal(parseChild({ v: 2, op: "call", id: "missing", verb, args: {} }, other), null, `${verb} refused without receipt grant`);
      const { port: ungranted } = mount({ ...parsed, operations: other });
      assertActions(ungranted, other);
      const before = requests.length;
      ungranted.receive({ v: 2, op: "call", id: "missing", verb, args: {} });
      assert.equal(ungranted.closed, true, `${verb} without grant closes the frame`);
      assert.equal(requests.length, before, `${verb} without grant is not forwarded`);
    }

    // 4. 409 owner_required on whatsapp.ai_rules.upsert returns owner_required without retiring mount.
    mode = "owner_required";
    {
      const ownerTest = mount(parsed);
      const before = requests.length;
      ownerTest.port.receive({ v: 2, op: "call", id: "owner-req", verb: "whatsapp.ai_rules.upsert", args: {} });
      const reply = await ownerTest.port.reply("owner-req");
      assert.equal(requests.length, before + 1, "owner_required call reached server");
      assert.equal(reply.ok, false, "owner_required returns refusal");
      assert.equal(reply.refusal?.code, "owner_required", "preserves owner_required refusal code");
      assert.equal(ownerTest.retirements(), 0, "409 owner_required does not retire the mount");
    }

    // 5. 403 screen_access_denied on whatsapp.ai_rules.list returns safe refusal and retires mount.
    mode = "deny_access";
    {
      const denied = mount(parsed);
      const before = requests.length;
      denied.port.receive({ v: 2, op: "call", id: "denied-list", verb: READ_VERB, args: {} });
      const reply = await denied.port.reply("denied-list");
      assert.equal(requests.length, before + 1, "denied read reached server");
      assert.equal(reply.ok, false, "screen_access_denied returns refusal");
      assert.equal(reply.refusal?.code, "forbidden", "safe forbidden code returned");
      assert.equal(reply.refusal?.text, "This app's access is no longer available.", "safe refusal text returned");
      assert.equal(JSON.stringify(reply).includes(privateText), false, "does not leak private upstream detail");
      assert.equal(denied.retirements(), 1, "screen_access_denied retires mount");
    }

    assert.equal(retired, 1, "only screen_access_denied retired its mount");
    assert.equal(planners, 0, "no waba ai control verb enters Planner");
  } finally {
    globalThis.fetch = savedFetch;
  }
}

void main().catch(error => { throw error; });
