import { parseChild, recordArgsLimit, RECORD_CALL_VERBS, RECORD_SLOT_VERBS, type ScreenPush } from "../src/features/workspace-apps/screen/screenProtocol";
import { parseMount, ScreenChannel, type MountReceipt } from "../src/features/workspace-apps/screen/screenLifecycle";
import { recordServices } from "../src/features/workspace-apps/screen/screenServices";
import { displayEpoch } from "../src/features/workspace-apps/screen/screenDisplayCache";
import { readOnlyReceipt } from "../src/features/workspace-apps/screen/screenReadOnly";

// CAD-2263: a screen declaring `records.batch` and `records.aggregate` must
// mount, and the board must forward both calls to the hosted worker instead of
// closing the frame. The hosted release check refuses a worker whose verbs the
// board lacks, so the call lists are the contract under test. Only `fetch` is
// supplied; it stands for the worker and is input, not authority.
const assert = {
  equal(actual: unknown, expected: unknown, why = "values must match"): void {
    if (actual !== expected) throw new Error(`${why}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
  },
  ok(value: unknown, why = "condition must hold"): void { if (!value) throw new Error(why); },
};

const BATCH = "records.batch" as const;
const AGGREGATE = "records.aggregate" as const;
const MERGE = "records.merge" as const;
const MERGE_ARGS = { source_id: "duplicate", target_id: "keeper", expected_source_revision: 3, expected_target_revision: 5 };
const VERBS: readonly string[] = [BATCH, AGGREGATE, MERGE];
const TOKEN = "a".repeat(64);
const receipt: MountReceipt = {
  mount: `/api/app-screen/${"b".repeat(64)}`,
  bridge_nonce: "c".repeat(64),
  generation: 1,
  tag: "app",
  action_token: TOKEN,
  tools: [],
  host_contract: "screen-records.v1",
  operations: [...VERBS],
  navigation: null,
  install_id: "inst-1",
  context_id: "ctx-1",
  digest: `sha256:${"d".repeat(64)}`,
  display_scope_key: "e".repeat(64),
  display_session_key: "f".repeat(64),
  remote_images: [],
};

for (const verb of VERBS) {
  assert.ok((RECORD_CALL_VERBS as readonly string[]).includes(verb), `${verb} is a CALL verb`);
  assert.equal((RECORD_SLOT_VERBS as readonly string[]).includes(verb), false, `${verb} is never a SLOT`);
}
assert.ok(parseMount(receipt, "app"), "a receipt listing the hosted record calls parses");
assert.equal(parseMount({ ...receipt, operations: [...VERBS, "records.truncate"] }, "app"), null, "an unknown verb still refuses the receipt");
assert.equal(recordArgsLimit(BATCH), 49152, "records.batch shares the create/update argument limit");
assert.equal(recordArgsLimit(AGGREGATE), 16384, "records.aggregate keeps the default limit");
for (const verb of VERBS) {
  const parsed = parseChild({ v: 2, op: "call", id: "k1", verb, args: { table: "t" } }, VERBS);
  assert.ok(parsed !== null && parsed.op === "call" && parsed.verb === verb, `${verb} parses as a granted call`);
}
assert.equal(parseChild({ v: 2, op: "call", id: "merge", verb: MERGE, args: MERGE_ARGS }, [BATCH]), null, "an undeclared merge never reaches the host");

class Port {
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onmessageerror: (() => void) | null = null;
  closed = false;
  start(): void {}
  close(): void { this.closed = true; }
  postMessage(): void {}
  receive(value: unknown): void { this.onmessage?.({ data: value }); }
}
const calls: string[] = [];
const digest = `sha256:${"d".repeat(64)}`;
const projection: ScreenPush = {
  v: 1, op: "screen", install_id: "inst-1", digest, tag: "app", context_id: "ctx-1",
  installation: { install_id: "inst-1", digest, title: "App", name: "app", version: "1", summary: "" },
  contexts: [{ id: "ctx-1", label: "context" }], runs: [], outbox: [], now: 1,
  publish_intents: { status: "loading" as const, withheld: 0, rows: [] },
};
const source = {} as Window;
const port = new Port();
const channel = new ScreenChannel(source, receipt, projection, () => {}, () => {}, () => {},
  async () => null, {
    call: async verb => { calls.push(verb); return { ok: true, data: null }; },
    planner: async () => ({ code: "forbidden", text: "not a slot" }),
    onSlot: () => {},
    onLink: () => {},
  });
channel.receive({
  source, origin: "null",
  data: { v: 1, op: "init", tag: "app", bridge_nonce: receipt.bridge_nonce, generation: 1 },
  ports: [port as unknown as MessagePort],
});
port.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-records.v1"] });
port.receive({ v: 2, op: "call", id: "life-1", verb: BATCH, args: { table: "t", rows: [] } });
port.receive({ v: 2, op: "call", id: "life-2", verb: AGGREGATE, args: { table: "t" } });
port.receive({ v: 2, op: "call", id: "life-3", verb: MERGE, args: MERGE_ARGS });
assert.equal(calls.join(","), VERBS.join(","), "declared verbs are handed to the host actions");
assert.equal(port.closed, false, "an admitted call keeps the mount");
// The limit is measured on the serialized args: just under forwards, over is refused.
const closedBy = (verb: string, args: Record<string, unknown>): boolean => {
  const p = new Port();
  const c = new ScreenChannel(source, receipt, projection, () => {}, () => {}, () => {},
    async () => null, { call: async () => ({ ok: true, data: null }), planner: async () => ({ code: "forbidden", text: "not a slot" }), onSlot: () => {}, onLink: () => {} });
  c.receive({ source, origin: "null", data: { v: 1, op: "init", tag: "app", bridge_nonce: receipt.bridge_nonce, generation: 1 }, ports: [p as unknown as MessagePort] });
  p.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-records.v1"] });
  p.receive({ v: 2, op: "call", id: "x1", verb, args });
  return p.closed;
};
assert.equal(closedBy("records.update", {}), true, "a verb the receipt does not list still closes the mount");
const sized = (bytes: number) => ({ table: "t", pad: "x".repeat(bytes - JSON.stringify({ table: "t", pad: "" }).length) });
assert.equal(JSON.stringify(sized(49152)).length, 49152, "fixture hits the limit exactly");
port.receive({ v: 2, op: "call", id: "life-big", verb: BATCH, args: sized(49152) });
assert.equal(calls.length, 4, "a batch at the limit is forwarded");
assert.equal(port.closed, false, "a batch at the limit keeps the mount");
assert.equal(closedBy(BATCH, sized(49152)), false, "a batch at the limit does not close a fresh mount");
assert.equal(closedBy(BATCH, sized(49153)), true, "a batch over the limit is refused");
port.receive({ v: 2, op: "call", id: "life-over", verb: BATCH, args: sized(49153) });
assert.equal(calls.length, 4, "a batch over the limit is not forwarded");
assert.equal(port.closed, true, "a batch over the limit closes the mount");


async function run(): Promise<void> {
  const requests: { operation: string; args: Record<string, unknown>; action_token: string }[] = [];
  globalThis.fetch = ((url: string, init?: RequestInit) => {
    assert.equal(url, "/api/app-screen-services/call", "only the owned service-call route");
    if (!init) throw new Error("Missing request init");
    const body = JSON.parse(String(init.body));
    requests.push(body);
    return Promise.resolve(new Response(JSON.stringify({ rows: [] }), { status: 200, headers: { "Content-Type": "application/json" } }));
  }) as typeof fetch;
  let refused = 0;
  const services = recordServices(receipt, "records-domain", { current: () => true, refused: () => { refused += 1; }, command: () => {} });
  const batch = await services.call(BATCH, { table: "t", rows: [] });
  const aggregate = await services.call(AGGREGATE, { table: "t" });
  const merge = await services.call(MERGE, MERGE_ARGS);
  assert.ok(batch.ok && aggregate.ok && merge.ok, "all three verbs are served through the call route");
  assert.equal(requests.map(r => r.operation).join(","), VERBS.join(","), "all three verbs reach the worker");
  assert.equal(requests[2]?.action_token, TOKEN, "merge uses the current mount's token");
  assert.equal(JSON.stringify(requests[2]?.args), JSON.stringify(MERGE_ARGS), "merge preserves both revision guards");
  assert.equal(refused, 0, "the mount is not retired");

  const review = "minutes.review";
  const reviewReceipt = { ...receipt, operations: ["records.show", review] };
  assert.ok(parseMount(reviewReceipt, "app"), "the mounted host admits the declared review verb");
  assert.equal(readOnlyReceipt(reviewReceipt).operations?.includes(review), false, "read-only frames cannot draft or approve minutes");
  assert.equal(recordArgsLimit(review), 131072, "review matches the 128 KiB server record-write limit");
  assert.equal(recordArgsLimit("records.create"), 131072, "records.create matches the 128 KiB server limit");
  assert.equal(recordArgsLimit("records.update"), 131072, "records.update matches the 128 KiB server limit");
  assert.equal(recordArgsLimit(BATCH), 49152, "records.batch stays at 48 KiB");
  const draftArgs = { op: "draft", record_id: "mtg_demo", expected_revision: 4, request_id: "49d47b31-26ff-4d68-8280-a36bb4bae717", locale: "en" };
  assert.equal(parseChild({ v: 2, op: "call", id: "minutes", verb: review, args: draftArgs }, ["records.show"]), null, "an ungranted review is not parsed");
  const parsed = parseChild({ v: 2, op: "call", id: "minutes", verb: review, args: draftArgs }, [review]);
  assert.ok(parsed?.op === "call" && parsed.verb === review, "review parses as an admitted call");
  const domain = "meeting-review";
  const reviewServices = recordServices(reviewReceipt, domain, { current: () => true, refused: () => { refused += 1; }, command: () => {} });
  const startEpoch = displayEpoch(domain);
  assert.ok((await reviewServices.call(review, draftArgs)).ok, "draft requests use the record-services relay");
  assert.equal(JSON.stringify(requests.at(-1)?.args), JSON.stringify(draftArgs), "the review request retains the exact base revision");
  assert.equal(requests.at(-1)?.action_token, TOKEN, "review is scoped to the live mount token");
  assert.equal(displayEpoch(domain), startEpoch, "a draft does not invalidate saved record reads");
  globalThis.fetch = (() => Promise.resolve(new Response(JSON.stringify({ error: "revision_conflict" }), { status: 409 }))) as typeof fetch;
  const stale = await reviewServices.call(review, draftArgs);
  assert.ok(!stale.ok && stale.refusal.code === "conflict", "stale revisions reach the editor as a conflict");
  globalThis.fetch = (() => Promise.resolve(new Response(JSON.stringify({ code: "uncertain", error: "Draft generation not confirmed." }), { status: 409 }))) as typeof fetch;
  const uncertain = await reviewServices.call(review, draftArgs);
  assert.ok(!uncertain.ok && uncertain.refusal.code === "uncertain", "unconfirmed generation is not confused with a changed revision");
  globalThis.fetch = (() => Promise.resolve(new Response(JSON.stringify({ state: "applied", record: { revision: 5 } })))) as typeof fetch;
  assert.ok((await reviewServices.call(review, { op: "decision", record_id: "mtg_demo", proposal_id: "proposal-1", decision: "approve" })).ok);
  assert.ok(displayEpoch(domain) > startEpoch, "confirmed writes invalidate saved record reads");
}

run().catch(error => { throw error; });
