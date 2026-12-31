import test, { afterEach } from "node:test";
import assert from "node:assert/strict";
import vm from "node:vm";
import { Window } from "happy-dom";
import {
  DRAWER_CONTEXT_BYTES,
  HOST_DRAWER_VERBS,
  MAX_ASSET_BYTES,
  MAX_AUDIO_TRANSCRIPT_CHARS,
  MAX_AUDIO_UPLOAD_BYTES,
  MAX_REPLY_DATA_BYTES,
  MAX_STATE_BYTES,
  MCP_REFUSAL_KINDS,
  SCREEN_AUDIO_V1,
  SCREEN_AUDIO_V2,
  ScreenBridgeError,
  ScreenClosedError,
  ScreenRefusalError,
  ScreenTimeoutError,
  classifyMcpRefusal,
  createScreenBridge,
  createScreenReceiver,
  isNonFatalMcpRefusal,
  readBoot,
  validateBoot,
} from "../src/index.mjs";

const boot = {
  tag: "tag-1",
  bridge_nonce: "a".repeat(64),
  generation: 1,
  parent_origin: "https://board.example",
};
const tick = () => new Promise((resolve) => setImmediate(resolve));
const live = [];
afterEach(() => {
  while (live.length) live.pop().teardown();
});
async function waitFor(find, label) {
  for (let attempt = 0; attempt < 100; attempt += 1) {
    const value = find();
    if (value) return value;
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
  throw new Error(`timed out waiting for ${label}`);
}

function connect(options = {}) {
  let host;
  const init = [];
  const pushes = [];
  const errors = [];
  const parent = {
    postMessage(message, origin, transfer) {
      init.push({ message, origin, transfer });
      host = transfer?.[0];
    },
  };
  const receiver = createScreenReceiver({
    boot,
    parent,
    timeoutMs: 100,
    onPush: (push) => pushes.push(push),
    onError: (reason) => errors.push(reason),
    ...options,
  });
  const inbox = [];
  if (host) host.onmessage = (event) => inbox.push(event.data);
  live.push(receiver);
  return { receiver, init, pushes, errors, inbox, host };
}

const push = (overrides = {}) => ({
  v: 2,
  op: "screen",
  tag: boot.tag,
  install_id: "install-1",
  digest: "sha256:" + "b".repeat(64),
  context_id: "ctx-1",
  now: 1,
  ...overrides,
});

test("boot validation pins origin, nonce, tag and numeric generation", () => {
  assert.equal(validateBoot(boot).parent_origin, "https://board.example");
  assert.equal(validateBoot({ ...boot, generation: 0 }).generation, 0);
  assert.equal(
    validateBoot({ ...boot, parent_origin: "http://cadence-1234.localhost:1234" }).parent_origin,
    "http://cadence-1234.localhost:1234",
  );
  assert.throws(() => validateBoot({ ...boot, parent_origin: "http://127.0.0.1:3000" }), /loopback/);
  assert.throws(() => validateBoot({ ...boot, parent_origin: "http://board.example" }), /loopback/);
  assert.throws(() => validateBoot({ ...boot, parent_origin: "https://board.example/path" }), /origin/);
  assert.throws(() => validateBoot({ ...boot, bridge_nonce: "a".repeat(63) }), /64 lowercase hex/);
  assert.throws(() => validateBoot({ ...boot, generation: "1" }), /safe integer/);
  assert.throws(() => validateBoot({ ...boot, generation: -1 }), /safe integer/);
  assert.throws(() => validateBoot({ ...boot, tag: "Tag-1" }), /lowercase/);
  assert.throws(() => validateBoot({ ...boot, tag: "a.b" }), /lowercase/);
  assert.throws(() => validateBoot({ ...boot, extra: true }), /exactly/);
});

test("readBoot reads the #cadence-screen-boot element", () => {
  const documentRef = { getElementById: (id) => (id === "cadence-screen-boot" ? { textContent: JSON.stringify(boot) } : null) };
  assert.equal(readBoot(documentRef).tag, "tag-1");
  assert.throws(() => readBoot({ getElementById: () => null }), /no #cadence-screen-boot/);
});

test("init posts to the exact origin with one transferred port, then ready", async () => {
  const { init, inbox } = connect();
  assert.equal(init.length, 1);
  assert.equal(init[0].origin, boot.parent_origin);
  assert.equal(init[0].transfer.length, 1);
  assert.deepEqual(init[0].message, {
    v: 1,
    op: "init",
    tag: boot.tag,
    bridge_nonce: boot.bridge_nonce,
    generation: boot.generation,
  });
  await tick();
  assert.deepEqual(inbox[0], { v: 1, op: "ready", accepts: ["screen.v2"] });
});

test("surfaces opt-in is advertised and the drawer surface is dispatched", async () => {
  const seen = [];
  const { inbox, host } = connect({ accepts: ["screen.v2", "screen-surfaces.v1"], onSurface: (...args) => seen.push(args) });
  await tick();
  assert.deepEqual(inbox[0].accepts, ["screen.v2", "screen-surfaces.v1"]);
  const { receiver } = connect({ accepts: ["screen.v2", "screen-surfaces.v1"] });
  assert.equal(receiver.surfaceRole(), "primary");
  assert.equal(receiver.surface(), undefined);
  host.postMessage({ v: 1, op: "surface", role: "drawer", modal: false, surface: "settings" });
  await tick();
  assert.deepEqual(seen.pop(), ["drawer", "settings", false]);
});

test("canvas role and readOnly need the screen-canvas.v1 opt-in (CAD-2525)", async () => {
  const seen = [];
  const accepts = ["screen.v2", "screen-surfaces.v1", "screen-canvas.v1"];
  const { inbox, host, receiver } = connect({ accepts, onSurface: (...a) => seen.push(a) });
  await tick();
  assert.deepEqual(inbox[0].accepts, accepts);
  assert.equal(receiver.readOnly(), false);
  host.postMessage({ v: 1, op: "surface", role: "canvas", modal: false, readOnly: true });
  await tick();
  assert.equal(receiver.surfaceRole(), "canvas");
  assert.equal(receiver.readOnly(), true);
  assert.deepEqual(seen.pop(), ["canvas", undefined, false, true]);
  // A later primary message clears readOnly.
  host.postMessage({ v: 1, op: "surface", role: "primary", modal: false });
  await tick();
  assert.equal(receiver.readOnly(), false);
  // An app that did not opt in refuses canvas and readOnly.
  for (const shape of [{ role: "canvas" }, { role: "primary", readOnly: true }]) {
    const plain = connect({ accepts: ["screen.v2", "screen-surfaces.v1"] });
    plain.host.postMessage({ v: 1, op: "surface", modal: false, ...shape });
    await tick();
    assert.equal(plain.errors.length, 1, `${JSON.stringify(shape)} is refused without the opt-in`);
  }
  assert.throws(() => connect({ accepts: ["screen.v2", "screen-canvas.v1"] }), /needs screen-surfaces\.v1/);
});

test("every surface shape the host sends is admitted", async () => {
  const shapes = [
    { v: 1, op: "surface", role: "primary", modal: false },
    { v: 1, op: "surface", role: "drawer", modal: false, surface: "settings" },
    { v: 1, op: "surface", role: "primary" },
  ];
  for (const shape of shapes) {
    const seen = [];
    const { host, receiver } = connect({ accepts: ["screen.v2", "screen-surfaces.v1"], onSurface: (...a) => seen.push(a) });
    host.postMessage(shape);
    await tick();
    assert.equal(seen.length, 1, `host shape ${JSON.stringify(shape)} is admitted`);
    assert.equal(receiver.surfaceRole(), shape.role);
    assert.equal(receiver.surface(), shape.surface);
  }
  const bad = connect({ accepts: ["screen.v2", "screen-surfaces.v1"] });
  bad.host.postMessage({ v: 1, op: "surface", role: "primary", modal: "no" });
  await tick();
  assert.equal(bad.receiver.accepted(), false, "a non-boolean modal still refuses");
});

test("a drawer surface opens no further drawer", async () => {
  const { receiver, host } = connect({ accepts: ["screen.v2", "screen-surfaces.v1"] });
  host.postMessage({ v: 1, op: "surface", role: "drawer", modal: false, surface: "post" });
  await tick();
  assert.equal(receiver.surfaceRole(), "drawer");
  await assert.rejects(receiver.openDrawer("settings"), /no further drawer/);
});

test("presentation opt-in is advertised and dispatched; the default is outlet", async () => {
  const modes = [];
  const { receiver, inbox, host } = connect({
    accepts: ["screen.v2", "screen-actions.v1", "screen-presentation.v1"],
    onPresentation: (mode) => modes.push(mode),
  });
  const ready = await waitFor(() => inbox.find((m) => m.op === "ready"), "ready");
  assert.deepEqual(ready.accepts, ["screen.v2", "screen-actions.v1", "screen-presentation.v1"]);
  assert.equal(receiver.presentation(), "outlet");
  host.postMessage({ v: 1, op: "presentation", mode: "drawer" });
  await waitFor(() => receiver.presentation() === "drawer", "the drawer surface");
  assert.deepEqual(modes, ["drawer"]);
});

test("presentation without the opt-in closes the port", async () => {
  const { receiver, inbox, host, errors } = connect({ accepts: ["screen.v2"] });
  await waitFor(() => inbox.find((m) => m.op === "ready"), "ready");
  host.postMessage({ v: 1, op: "presentation", mode: "drawer" });
  await waitFor(() => errors.length === 1, "the teardown");
  assert.match(errors[0], /opt-in/);
  assert.equal(receiver.presentation(), "outlet");
});

test("drawer helpers send host UI verbs and validate the surface", async () => {
  const { receiver, inbox, host, pushes } = connect({
    accepts: ["screen.v2", "screen-actions.v1", "screen-presentation.v1"],
  });
  await waitFor(() => inbox.find((m) => m.op === "ready"), "ready");
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the push");
  host.postMessage({ v: 1, op: "presentation", mode: "drawer" });
  await waitFor(() => receiver.presentation() === "drawer", "the presentation");
  const opening = receiver.openDrawer("settings");
  const open = await waitFor(() => inbox.find((m) => m.op === "call" && m.verb === "screen.drawer.open"), "the drawer open");
  assert.deepEqual(open.args, { surface: "settings" });
  host.postMessage({ v: 2, op: "reply", id: open.id, ok: true, data: { mode: "drawer", surface: "settings" } });
  assert.deepEqual(await opening, { mode: "drawer", surface: "settings" });
  const closing = receiver.closeDrawer();
  const close = await waitFor(() => inbox.find((m) => m.op === "call" && m.verb === "screen.drawer.close"), "the drawer close");
  assert.deepEqual(close.args, {});
  assert.notEqual(close.id, open.id);
  host.postMessage({ v: 2, op: "reply", id: close.id, ok: true, data: { mode: "outlet" } });
  assert.deepEqual(await closing, { mode: "outlet" });
  await assert.rejects(receiver.openDrawer("not a surface!"), /surface/);
});

test("openDrawer passes an optional size and refuses an unknown one", async () => {
  const { receiver, inbox, host, pushes } = connect({
    accepts: ["screen.v2", "screen-actions.v1", "screen-presentation.v1"],
  });
  await waitFor(() => inbox.find((m) => m.op === "ready"), "ready");
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the push");
  host.postMessage({ v: 1, op: "presentation", mode: "drawer" });
  await waitFor(() => receiver.presentation() === "drawer", "the presentation");
  const opening = receiver.openDrawer("draft", { size: "wide" });
  const open = await waitFor(() => inbox.find((m) => m.op === "call" && m.verb === "screen.drawer.open"), "the drawer open");
  assert.deepEqual(open.args, { surface: "draft", size: "wide" });
  host.postMessage({ v: 2, op: "reply", id: open.id, ok: true, data: { mode: "drawer", surface: "draft" } });
  assert.deepEqual(await opening, { mode: "drawer", surface: "draft" });
  const narrow = receiver.openDrawer("draft", { size: "narrow" });
  const second = await waitFor(() => inbox.find((m) => m.op === "call" && m.verb === "screen.drawer.open" && m.id !== open.id), "the narrow open");
  assert.deepEqual(second.args, { surface: "draft", size: "narrow" });
  host.postMessage({ v: 2, op: "reply", id: second.id, ok: true, data: { mode: "drawer", surface: "draft" } });
  await narrow;
  const sent = inbox.length;
  await assert.rejects(receiver.openDrawer("draft", { size: "huge" }), /size/);
  assert.equal(inbox.length, sent, "an unknown size is never sent");
});

test("drawer helpers refuse without the presentation opt-in", async () => {
  const { receiver, host, pushes } = connect({ accepts: ["screen.v2"] });
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the push");
  await assert.rejects(receiver.openDrawer("settings"), /opt into/);
  await assert.rejects(receiver.closeDrawer(), /opt into/);
});

test("opted-in drawer helpers wait for an actual host presentation", async () => {
  const { receiver, inbox, host, pushes } = connect({
    accepts: ["screen.v2", "screen-presentation.v1"],
  });
  await waitFor(() => inbox.find((m) => m.op === "ready"), "ready");
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the push");
  await assert.rejects(receiver.openDrawer("settings"), ScreenClosedError);
  await assert.rejects(receiver.closeDrawer(), ScreenClosedError);
  assert.equal(inbox.filter((m) => m.op === "call").length, 0);
  host.postMessage({ v: 1, op: "presentation", mode: "drawer" });
  await waitFor(() => receiver.presentation() === "drawer", "the presentation");
  const opening = receiver.openDrawer("settings");
  const open = await waitFor(
    () => inbox.find((m) => m.op === "call" && m.verb === "screen.drawer.open"),
    "the drawer open",
  );
  host.postMessage({ v: 2, op: "reply", id: open.id, ok: true, data: { mode: "drawer", surface: "settings" } });
  await opening;
});

test("opted-in malformed presentations close the port without dispatching", async () => {
  const cases = [
    { v: 2, op: "presentation", mode: "drawer" },
    { v: 1, op: "presentation", mode: "other" },
    { v: 1, op: "presentation" },
    { v: 1, op: "presentation", mode: "drawer", extra: true },
  ];
  for (const message of cases) {
    const modes = [];
    const { receiver, inbox, host, errors } = connect({
      accepts: ["screen.v2", "screen-presentation.v1"],
      onPresentation: (mode) => modes.push(mode),
    });
    await waitFor(() => inbox.find((m) => m.op === "ready"), "ready");
    host.postMessage(message);
    await waitFor(() => errors.length === 1, "the teardown");
    assert.equal(receiver.presentation(), "outlet");
    assert.deepEqual(modes, []);
  }
});

test("a PUSH reaches onPush and locks the identity", async () => {
  const { host, pushes, receiver } = connect();
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the push");
  assert.equal(pushes.length, 1);
  assert.equal(receiver.accepted(), true);
});

test("a PUSH with a foreign tag tears down and never reaches onPush", async () => {
  const { host, pushes, errors, receiver } = connect();
  host.postMessage(push({ tag: "other" }));
  await waitFor(() => errors.length === 1, "the teardown");
  assert.equal(pushes.length, 0);
  assert.equal(receiver.accepted(), false);
  assert.match(errors[0], /tag mismatch/);
  await assert.rejects(receiver.call("x"), /closed/);
});

test("an identity change on an accepted port tears down", async () => {
  const { host, pushes, errors } = connect();
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  host.postMessage(push({ install_id: "other" }));
  await waitFor(() => errors.length === 1, "the identity teardown");
  assert.match(errors[0], /identity\/scope mismatch/);
});

test("call resolves on a reply and maps a refusal to its status", async () => {
  const { host, inbox, pushes, receiver } = connect();
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  const ok = receiver.call("social.drafts.discard", { draft_id: "d1" });
  const request = await waitFor(() => inbox.find((m) => m.op === "call"), "the call");
  assert.deepEqual(
    { v: request.v, verb: request.verb, args: request.args },
    { v: 2, verb: "social.drafts.discard", args: { draft_id: "d1" } },
  );
  host.postMessage({ v: 2, op: "reply", id: request.id, ok: true, data: { discarded: true } });
  assert.deepEqual(await ok, { discarded: true });

  const refused = receiver.call("x");
  const second = await waitFor(() => inbox.filter((m) => m.op === "call").at(-1) === request ? null : inbox.filter((m) => m.op === "call").at(-1), "the second call");
  host.postMessage({ v: 2, op: "reply", id: second.id, ok: false, refusal: { code: "conflict", text: "busy" } });
  await assert.rejects(refused, (error) => {
    assert.ok(error instanceof ScreenRefusalError);
    assert.equal(error.status, 409);
    assert.equal(error.code, "conflict");
    return true;
  });
});

test("a tool request carries alias, input and request_id without a verb", async () => {
  const { host, inbox, pushes, receiver } = connect({ accepts: ["screen.v2", "screen-actions.v1"] });
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  const pending = receiver.tool("social.publish", { draft: 1 }, "req-1");
  const request = await waitFor(() => inbox.find((m) => m.op === "tool"), "the tool request");
  assert.deepEqual(
    { alias: request.alias, input: request.input, request_id: request.request_id, verb: request.verb },
    { alias: "social.publish", input: { draft: 1 }, request_id: "req-1", verb: undefined },
  );
  host.postMessage({ v: 2, op: "tool-reply", id: request.id, ok: true, data: { accepted: true } });
  assert.deepEqual(await pending, { accepted: true });
});

test("a missing reply times out and rejects", async () => {
  const { host, pushes, receiver } = connect({ timeoutMs: 20 });
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  const pending = receiver.call("slow");
  await assert.rejects(pending, (error) => error instanceof ScreenTimeoutError && error.status === 504);
});

test("state is bounded and only sent after a port exists", async () => {
  const { inbox, receiver } = connect();
  assert.equal(receiver.state("x".repeat(MAX_STATE_BYTES)), true);
  assert.equal(receiver.state("x".repeat(MAX_STATE_BYTES + 1)), false);
  assert.equal(receiver.state(42), false);
  await waitFor(() => inbox.some((m) => m.op === "state"), "the state post");
});

test("an unsolicited reply tears the port down", async () => {
  const { host, errors } = connect();
  host.postMessage({ v: 2, op: "reply", id: "never-sent", ok: true });
  await waitFor(() => errors.length === 1, "the teardown");
  assert.match(errors[0], /never sent/);
});

test("an unknown op tears the port down", async () => {
  const { host, errors } = connect();
  host.postMessage({ v: 2, op: "pull" });
  await waitFor(() => errors.length === 1, "the teardown");
  assert.match(errors[0], /unknown op/);
});

test("teardown rejects pending work", async () => {
  const { host, pushes, receiver } = connect({ timeoutMs: 1000 });
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  const pending = receiver.call("x");
  receiver.teardown();
  await assert.rejects(pending, /closed/);
});

test("the action channel is closed until a screen.v2 PUSH", async () => {
  const { receiver } = connect();
  await assert.rejects(receiver.call("read.run", {}), (error) => {
    assert.ok(error instanceof ScreenClosedError);
    assert.equal(error.code, "gone");
    assert.match(error.message, /screen\.v2 PUSH/);
    return true;
  });
  await assert.rejects(receiver.asset("media:1"), (error) => error instanceof ScreenClosedError);
});

test("a v1-only receiver refuses the v2 action channel", async () => {
  const { host, pushes, receiver } = connect({ accepts: ["screen.v1"] });
  host.postMessage(push({ v: 1 }));
  await waitFor(() => pushes.length === 1, "the v1 push");
  await assert.rejects(receiver.call("read.run", {}), (error) => error.code === "gone");
});

test("request shapes are bounded at send time", async () => {
  const { host, inbox, pushes, receiver } = connect({ accepts: ["screen.v2", "screen-actions.v1"] });
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  await assert.rejects(receiver.call("read.run", "not-an-object"), /plain object/);
  await assert.rejects(receiver.call("read.run", { blob: "x".repeat(16 * 1024) }), /16 KiB/);
  await assert.rejects(receiver.slot("publish.cancel", {}, { x: 0, y: 0, w: 12 }), /anchor/);
  await assert.rejects(receiver.slot("publish.cancel", {}, { x: -1, y: 0, w: 12, h: 4 }), /anchor/);
  await assert.rejects(receiver.tool("Social.Publish", {}, "req-1"), /alias/);
  await assert.rejects(receiver.tool("social.publish", {}, "bad id"), /request_id/);
  assert.equal(inbox.filter((m) => m.op === "call" || m.op === "slot" || m.op === "tool").length, 0);
});

test("screen-locale.v1 is advertised on any screen.v2 mount without requiring records", async () => {
  const { inbox: standalone } = connect({ accepts: ["screen.v2", "screen-surfaces.v1", "screen-locale.v1"] });
  const { inbox: fiveCap } = connect({
    accepts: ["screen.v2", "screen-actions.v1", "screen-media.v1", "screen-surfaces.v1", "screen-locale.v1"],
  });
  await tick();
  assert.deepEqual(standalone[0], {
    v: 1,
    op: "ready",
    accepts: ["screen.v2", "screen-surfaces.v1", "screen-locale.v1"],
  });
  assert.deepEqual(fiveCap[0], {
    v: 1,
    op: "ready",
    accepts: ["screen.v2", "screen-actions.v1", "screen-media.v1", "screen-surfaces.v1", "screen-locale.v1"],
  });
});

test("capabilities require screen.v2, reject legacy crm tokens, and fit the six-capability bound", async () => {
  const base = { boot, parent: { postMessage() {} }, onPush() {}, timeoutMs: 100 };
  assert.throws(
    () => createScreenReceiver({ ...base, accepts: ["screen.v1", "screen-records.v1"] }),
    /screen-records\.v1 needs screen\.v2/,
  );
  assert.throws(
    () => createScreenReceiver({ ...base, accepts: ["screen.v1", "screen-locale.v1"] }),
    /screen-locale\.v1 needs screen\.v2/,
  );
  assert.throws(
    () => createScreenReceiver({ ...base, accepts: ["screen.v1", "screen-audio.v1"] }),
    /screen-audio\.v1 needs screen\.v2/,
  );
  assert.throws(
    () => createScreenReceiver({ ...base, accepts: ["screen.v1", "screen-media.v1"] }),
    /screen-media\.v1 needs screen\.v2/,
  );
  assert.throws(
    () => createScreenReceiver({ ...base, accepts: ["screen.v2", "crm-locale.v1"] }),
    /accepts must name/,
  );
  const { inbox: sixCap } = connect({
    accepts: [
      "screen.v2",
      "screen-actions.v1",
      "screen-records.v1",
      "screen-surfaces.v1",
      "screen-locale.v1",
      "screen-audio.v1",
    ],
  });
  await tick();
  assert.equal(sixCap[0].accepts.length, 6);
  assert.throws(
    () =>
      createScreenReceiver({
        ...base,
        accepts: [
          "screen.v2",
          "screen-actions.v1",
          "screen-media.v1",
          "screen-presentation.v1",
          "screen-surfaces.v1",
          "screen-locale.v1",
          "screen-audio.v1",
        ],
      }),
    /at most six ready capabilities/,
  );
});

test("maxArgsBytes admits a records CSV-sized call", async () => {
  const { host, inbox, pushes, receiver } = connect({
    accepts: ["screen.v2", "screen-records.v1"],
    maxArgsBytes: 327680,
  });
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  const csvText = "x".repeat(200 * 1024);
  const reply = receiver.call("records.csv.preview", { csv_text: csvText });
  const request = await waitFor(
    () => inbox.find((m) => m.op === "call" && m.verb === "records.csv.preview"),
    "the CSV call",
  );
  assert.equal(request.args.csv_text.length, csvText.length);
  host.postMessage({ v: 2, op: "reply", id: request.id, ok: true, data: { rows: 1 } });
  assert.deepEqual(await reply, { rows: 1 });
});

test("a slot resolves the host's event, not just its state", async () => {
  const { host, inbox, pushes, receiver } = connect();
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  const pending = receiver.slot("publish.cancel", { run_id: "r1" }, "footer");
  const request = await waitFor(() => inbox.find((m) => m.op === "slot"), "the slot request");
  assert.equal(request.anchor, "footer");
  host.postMessage({
    v: 2,
    op: "slot-state",
    id: request.id,
    state: "done",
    receipt: { run_id: "r1", request_id: "req-1", state: "done" },
  });
  assert.deepEqual(await pending, {
    state: "done",
    receipt: { run_id: "r1", request_id: "req-1", state: "done" },
  });
});

test("the tool channel requires the screen-actions.v1 negotiation", async () => {
  const { receiver } = connect();
  await assert.rejects(receiver.tool("social.publish", {}, "req-1"), (error) => {
    assert.ok(error instanceof ScreenClosedError);
    assert.match(error.message, /screen-actions\.v1/);
    return true;
  });
});

test("a reply with the wrong version or request kind tears down", async () => {
  const { host, inbox, pushes, errors, receiver } = connect();
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  const pending = receiver.call("read.run", {});
  const rejected = assert.rejects(pending, ScreenClosedError);
  const request = await waitFor(() => inbox.find((m) => m.op === "call"), "the call");
  host.postMessage({ v: 2, op: "tool-reply", id: request.id, ok: true, data: {} });
  await waitFor(() => errors.length === 1, "the kind teardown");
  await rejected;

  const second = connect();
  second.host.postMessage(push());
  await waitFor(() => second.pushes.length === 1, "the second push");
  const waiting = second.receiver.call("read.run", {});
  const waitingRejected = assert.rejects(waiting, ScreenClosedError);
  const req = await waitFor(() => second.inbox.find((m) => m.op === "call"), "the second call");
  second.host.postMessage({ v: 1, op: "reply", id: req.id, ok: true, data: {} });
  await waitFor(() => second.errors.length === 1, "the version teardown");
  await waitingRejected;
});

test("a slot stays open through pending and resolves on done", async () => {
  const events = [];
  const { host, inbox, pushes, receiver } = connect({ onSlotState: (event) => events.push(event) });
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  const pending = receiver.slot("publish.cancel", {});
  const request = await waitFor(() => inbox.find((m) => m.op === "slot"), "the slot request");
  host.postMessage({ v: 2, op: "slot-state", id: request.id, state: "pending" });
  await tick();
  assert.equal(events.length, 1);
  assert.equal(events[0].state, "pending");
  assert.equal(await Promise.race([pending.then(() => "resolved"), tick().then(() => "open")]), "open");
  const receipt = { run_id: "run-" + "c".repeat(32), request_id: "req-1", state: "done" };
  host.postMessage({ v: 2, op: "slot-state", id: request.id, state: "done", receipt });
  assert.deepEqual(await pending, { state: "done", receipt });
});

test("an asset reply outside the image contract tears down", async () => {
  const { host, pushes, errors, receiver } = connect();
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  const pending = receiver.asset("media:1");
  const rejected = assert.rejects(pending, ScreenClosedError);
  await tick();
  host.postMessage({ v: 2, op: "asset", ref: "media:1", data_url: "https://evil.example/x.png" });
  await waitFor(() => errors.length === 1, "the asset teardown");
  await rejected;
});

test("a refused boot returns an inert receiver whose calls also report closed", async () => {
  const errors = [];
  const receiver = createScreenReceiver({
    boot: { ...boot, generation: "1" },
    parent: { postMessage() {} },
    onPush() {},
    onError: (reason) => errors.push(reason),
  });
  assert.equal(receiver.boot, null);
  assert.equal(errors.length, 1);
  assert.equal(receiver.presentation(), "outlet");
  assert.equal(receiver.surfaceRole(), "primary");
  assert.equal(receiver.surface(), undefined);
  assert.equal(receiver.ownLeaveState(), null);
  await assert.rejects(receiver.openDrawer("settings"), ScreenClosedError);
  await assert.rejects(receiver.closeDrawer(), ScreenClosedError);
  await assert.rejects(receiver.drawerContext(), ScreenClosedError);
  await assert.rejects(receiver.call("read.run", {}), ScreenClosedError);
  await assert.rejects(receiver.audioCapture(), ScreenClosedError);
  await assert.rejects(receiver.asset("media:1"), ScreenClosedError);
  assert.equal(receiver.state("x"), false);

  // Expected tag pin and top-level window guard also fail closed into inert().
  assert.throws(() => validateBoot(boot, "other-tag"), /tag mismatch/);
  const tagMismatch = [];
  const wrongTag = createScreenReceiver({
    tag: "other-tag",
    boot,
    parent: { postMessage() {} },
    onPush() {},
    onError: (reason) => tagMismatch.push(reason),
  });
  assert.equal(wrongTag.boot, null);
  assert.match(tagMismatch[0], /tag mismatch/);

  const topWindow = { postMessage() {} };
  const topErrors = [];
  const prevParent = globalThis.parent;
  globalThis.parent = topWindow;
  try {
    const selfFramed = createScreenReceiver({
      boot,
      window: topWindow,
      onPush() {},
      onError: (reason) => topErrors.push(reason),
    });
    assert.equal(selfFramed.boot, null);
    assert.ok(topErrors.some((msg) => /child frame/.test(msg)));
  } finally {
    globalThis.parent = prevParent;
  }
});

test("a v1-only receiver sends the bare ready envelope", async () => {
  const { inbox } = connect({ accepts: ["screen.v1"] });
  await tick();
  assert.deepEqual(inbox[0], { v: 1, op: "ready" });
});

test("a second concurrent tool call is refused locally", async () => {
  const { host, inbox, pushes, receiver } = connect({ accepts: ["screen.v2", "screen-actions.v1"], timeoutMs: 1000 });
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  const first = receiver.tool("social.publish", {}, "req-1");
  const request = await waitFor(() => inbox.find((m) => m.op === "tool"), "the tool request");
  await assert.rejects(receiver.tool("social.publish", {}, "req-2"), (error) => {
    assert.ok(error instanceof ScreenRefusalError);
    assert.equal(error.code, "conflict");
    return true;
  });
  assert.equal(inbox.filter((m) => m.op === "tool").length, 1);
  host.postMessage({ v: 2, op: "tool-reply", id: request.id, ok: true, data: { accepted: true } });
  assert.deepEqual(await first, { accepted: true });
  const third = receiver.tool("social.publish", {}, "req-3");
  await waitFor(() => inbox.filter((m) => m.op === "tool").length === 2, "the third tool request");
  const next = inbox.filter((m) => m.op === "tool").at(-1);
  host.postMessage({ v: 2, op: "tool-reply", id: next.id, ok: true, data: {} });
  await third;
});

test("a malformed call refusal tears down and rejects its own request", async () => {
  const { host, inbox, pushes, errors, receiver } = connect();
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  const pending = receiver.call("read.run", {});
  const rejected = assert.rejects(pending, ScreenClosedError);
  const request = await waitFor(() => inbox.find((m) => m.op === "call"), "the call");
  host.postMessage({ v: 2, op: "reply", id: request.id, ok: false, refusal: { code: "BAD CODE" } });
  await waitFor(() => errors.length === 1, "the malformed teardown");
  await rejected;
});

test("an oversized asset data URL tears down", async () => {
  const { host, pushes, errors, receiver } = connect();
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  const pending = receiver.asset("media:1");
  const rejected = assert.rejects(pending, ScreenClosedError);
  await tick();
  host.postMessage({
    v: 2,
    op: "asset",
    ref: "media:1",
    data_url: "data:image/png;base64," + "A".repeat(MAX_ASSET_BYTES),
  });
  await waitFor(() => errors.length === 1, "the bound teardown");
  await rejected;
});

test("a timed-out tool keeps the channel busy until the host replies", async () => {
  const { host, inbox, pushes, receiver } = connect({ accepts: ["screen.v2", "screen-actions.v1"], timeoutMs: 20 });
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  const first = receiver.tool("social.publish", {}, "req-1");
  const request = await waitFor(() => inbox.find((m) => m.op === "tool"), "the first tool request");
  await assert.rejects(first, ScreenTimeoutError);
  await assert.rejects(receiver.tool("social.publish", {}, "req-2"), (error) => {
    assert.ok(error instanceof ScreenRefusalError);
    assert.equal(error.code, "conflict");
    return true;
  });
  assert.equal(inbox.filter((m) => m.op === "tool").length, 1);
  host.postMessage({ v: 2, op: "tool-reply", id: request.id, ok: true, data: { accepted: true } });
  await tick();
  const third = receiver.tool("social.publish", {}, "req-3");
  const next = await waitFor(() => inbox.filter((m) => m.op === "tool").at(-1) !== request ? inbox.filter((m) => m.op === "tool").at(-1) : null, "the third tool request");
  host.postMessage({ v: 2, op: "tool-reply", id: next.id, ok: true, data: {} });
  await third;
});

test("a replayed tool reply cannot release another tool's gate", async () => {
  const { host, inbox, pushes, receiver } = connect({ accepts: ["screen.v2", "screen-actions.v1"], timeoutMs: 1000 });
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  const first = receiver.tool("social.publish", {}, "req-1");
  const firstRequest = await waitFor(() => inbox.find((m) => m.op === "tool"), "the first tool request");
  host.postMessage({ v: 2, op: "tool-reply", id: firstRequest.id, ok: true, data: {} });
  await first;

  const second = receiver.tool("social.publish", {}, "req-2");
  const secondRequest = await waitFor(
    () => inbox.filter((m) => m.op === "tool").find((m) => m.id !== firstRequest.id),
    "the second tool request",
  );
  host.postMessage({ v: 2, op: "tool-reply", id: firstRequest.id, ok: true, data: {} });
  await tick();
  await assert.rejects(receiver.tool("social.publish", {}, "req-3"), (error) => error.code === "conflict");
  assert.equal(inbox.filter((m) => m.op === "tool").length, 2);
  host.postMessage({ v: 2, op: "tool-reply", id: secondRequest.id, ok: true, data: {} });
  await second;
});

test("a wrong-kind late reply tears down", async () => {
  const { host, inbox, pushes, errors, receiver } = connect({ timeoutMs: 20 });
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  const pending = receiver.call("read.run", {});
  await assert.rejects(pending, ScreenTimeoutError);
  const request = await waitFor(() => inbox.find((m) => m.op === "call"), "the call");
  host.postMessage({ v: 2, op: "tool-reply", id: request.id, ok: true, data: {} });
  await waitFor(() => errors.length === 1, "the wrong-kind teardown");
});

test("teardown after a timed-out tool reports closed, not busy", async () => {
  const { host, pushes, receiver } = connect({ accepts: ["screen.v2", "screen-actions.v1"], timeoutMs: 20 });
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  await assert.rejects(receiver.tool("social.publish", {}, "req-1"), ScreenTimeoutError);
  receiver.teardown();
  await assert.rejects(receiver.tool("social.publish", {}, "req-2"), ScreenClosedError);
});

test("a malformed matching late reply tears down instead of releasing the gate", async () => {
  const { host, inbox, pushes, errors, receiver } = connect({ accepts: ["screen.v2", "screen-actions.v1"], timeoutMs: 20 });
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  await assert.rejects(receiver.tool("social.publish", {}, "req-1"), ScreenTimeoutError);
  const request = await waitFor(() => inbox.find((m) => m.op === "tool"), "the tool request");
  host.postMessage({ v: 2, op: "tool-reply", id: request.id });
  await waitFor(() => errors.length === 1, "the malformed late teardown");
  await assert.rejects(receiver.tool("social.publish", {}, "req-2"), ScreenClosedError);
});

test("a tool request carries generation_scope when given", async () => {
  const { host, inbox, pushes, receiver } = connect({ accepts: ["screen.v2", "screen-actions.v1"] });
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  const scope = { operation: "caption", draft_id: "draft_1", revision: 3 };
  const pending = receiver.tool("caption.generate", { idea: "x" }, "req-1", scope);
  const request = await waitFor(() => inbox.find((m) => m.op === "tool"), "the scoped tool request");
  assert.deepEqual(request.generation_scope, scope);
  host.postMessage({ v: 2, op: "tool-reply", id: request.id, ok: true, data: { ok: true } });
  await pending;
});

test("an invalid generation_scope is refused before posting", async () => {
  const { host, inbox, pushes, receiver } = connect({ accepts: ["screen.v2", "screen-actions.v1"] });
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  for (const scope of [
    { operation: "video", draft_id: "draft_1", revision: 1 },
    { operation: "caption", draft_id: "draft_1", revision: 0 },
    { operation: "caption", draft_id: "draft 1", revision: 1 },
    { operation: "caption", draft_id: "draft_1", revision: 1, extra: true },
  ]) {
    await assert.rejects(receiver.tool("caption.generate", {}, "req-1", scope), /generation_scope/);
  }
  assert.equal(inbox.filter((m) => m.op === "tool").length, 0);
});

// CAD-1921: a host that cannot serve a ref never answers it. `asset(ref, {timeoutMs})`
// rejects, frees the ref for a re-request, and tolerates the host's late answer.
const PNG = "data:image/png;base64,iVBORw0KGgo=";
test("an asset request with a timeout rejects, and the same ref can be requested again", async () => {
  const { host, inbox, pushes, errors, receiver } = connect();
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  await assert.rejects(receiver.asset("media:1", { timeoutMs: 20 }), (error) => {
    assert.ok(error instanceof ScreenTimeoutError);
    assert.equal(error.code, "timeout");
    return true;
  });
  const again = receiver.asset("media:1", { timeoutMs: 1000 });
  await waitFor(() => inbox.filter((m) => m.op === "asset").length === 2, "the re-request");
  host.postMessage({ v: 2, op: "asset", ref: "media:1", data_url: PNG });
  assert.equal(await again, PNG);
  assert.deepEqual(errors, []);
});

test("a late asset reply after a timeout is dropped once, not a teardown", async () => {
  const { host, pushes, errors, receiver } = connect();
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  await assert.rejects(receiver.asset("media:1", { timeoutMs: 20 }), ScreenTimeoutError);
  host.postMessage({ v: 2, op: "asset", ref: "media:1", data_url: PNG });
  await tick();
  await tick();
  assert.deepEqual(errors, [], "the late answer is dropped");
  // Only that one late answer: a second unsolicited reply still tears down.
  host.postMessage({ v: 2, op: "asset", ref: "media:1", data_url: PNG });
  await waitFor(() => errors.length === 1, "the unsolicited teardown");
});

test("a late reply that crosses a re-request answers the re-request", async () => {
  const { host, pushes, errors, receiver } = connect();
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  await assert.rejects(receiver.asset("media:1", { timeoutMs: 20 }), ScreenTimeoutError);
  const again = receiver.asset("media:1", { timeoutMs: 1000 });
  host.postMessage({ v: 2, op: "asset", ref: "media:1", data_url: PNG });
  assert.equal(await again, PNG);
  // The host may still answer the re-request itself: dropped, not a teardown.
  host.postMessage({ v: 2, op: "asset", ref: "media:1", data_url: PNG });
  await tick();
  await tick();
  assert.deepEqual(errors, []);
});

test("an asset request without a timeout waits as before; a bad timeout is refused", async () => {
  const { host, pushes, receiver } = connect({ timeoutMs: 20 });
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  const open = receiver.asset("media:1");
  await new Promise((resolve) => setTimeout(resolve, 60));
  assert.equal(await Promise.race([open.then(() => "settled", () => "settled"), tick().then(() => "open")]), "open");
  for (const bad of [0, -1, 1.5, "20", Number.MAX_SAFE_INTEGER + 1]) {
    await assert.rejects(receiver.asset("media:2", { timeoutMs: bad }), TypeError);
  }
});

test("late replies for every ref the host can still hold are dropped, oldest first", async () => {
  const { host, pushes, errors, receiver } = connect();
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  const refs = Array.from({ length: 256 }, (_, i) => `media:${i}`);
  await Promise.all(refs.map((ref) => assert.rejects(receiver.asset(ref, { timeoutMs: 20 }), ScreenTimeoutError)));
  for (const ref of refs) host.postMessage({ v: 2, op: "asset", ref, data_url: PNG });
  await tick();
  await tick();
  assert.deepEqual(errors, [], "the host answers in queue order; none tears down");
});

test("a call reply's asset_refs admit those refs; a reply without them (an older host) admits none", async () => {
  const { host, inbox, pushes, errors, receiver } = connect();
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the first push");
  const ref = "draft-image:sdr-1:social.draft";
  const old = receiver.call("social.drafts.show", { draft_id: "sdr-1" });
  const first = await waitFor(() => inbox.find((m) => m.op === "call"), "the first call");
  host.postMessage({ v: 2, op: "reply", id: first.id, ok: true, data: { draft_id: "sdr-1", asset_id: "ast-1" } });
  assert.deepEqual(await old, { draft_id: "sdr-1", asset_id: "ast-1" });
  assert.equal(receiver.assetAdmitted(ref), false, "an older host never says so");
  const told = receiver.call("social.drafts.show", { draft_id: "sdr-1" });
  const second = await waitFor(() => inbox.filter((m) => m.op === "call")[1], "the second call");
  host.postMessage({ v: 2, op: "reply", id: second.id, ok: true, data: { draft_id: "sdr-1", asset_id: "ast-1" }, asset_refs: [ref, 7, ""] });
  assert.deepEqual(await told, { draft_id: "sdr-1", asset_id: "ast-1" }, "the app still gets only data");
  assert.equal(receiver.assetAdmitted(ref), true);
  assert.deepEqual(errors, []);
});

test("openDrawer carries bounded plain-JSON context on surfaces and drawerContext unwraps it on drawer mounts", async () => {
  const { receiver, inbox, host, pushes } = connect({ accepts: ["screen.v2", "screen-surfaces.v1"] });
  host.postMessage({ v: 1, op: "surface", role: "primary", modal: false });
  host.postMessage(push());
  await waitFor(() => pushes.length === 1, "the primary push");
  await assert.rejects(receiver.drawerContext(), /only a drawer surface/);
  await assert.rejects(receiver.openDrawer("detail", { context: new Date() }), TypeError);
  await assert.rejects(receiver.openDrawer("detail", { context: { pad: "x".repeat(DRAWER_CONTEXT_BYTES) } }), TypeError);

  const opening = receiver.openDrawer("detail", { size: "wide", context: { record_id: "rec_1", tab: 2 } });
  const open = await waitFor(() => inbox.find((m) => m.op === "call" && m.verb === "screen.drawer.open"), "drawer open");
  assert.deepEqual(open.args, { surface: "detail", size: "wide", context: { record_id: "rec_1", tab: 2 } });
  host.postMessage({ v: 2, op: "reply", id: open.id, ok: true, data: { mode: "drawer", surface: "detail" } });
  await opening;

  const pres = connect({ accepts: ["screen.v2", "screen-presentation.v1"] });
  pres.host.postMessage(push());
  await waitFor(() => pres.pushes.length === 1, "the presentation push");
  pres.host.postMessage({ v: 1, op: "presentation", mode: "outlet" });
  await tick();
  await assert.rejects(pres.receiver.openDrawer("detail", { context: { a: 1 } }), ScreenClosedError);

  const drawer = connect({ accepts: ["screen.v2", "screen-surfaces.v1"] });
  drawer.host.postMessage({ v: 1, op: "surface", role: "drawer", modal: false, surface: "detail" });
  drawer.host.postMessage(push());
  await waitFor(() => drawer.pushes.length === 1, "the drawer push");
  const reading = drawer.receiver.drawerContext();
  const ctxCall = await waitFor(() => drawer.inbox.find((m) => m.op === "call" && m.verb === "screen.drawer.context"), "ctx call");
  assert.deepEqual(ctxCall.args, {});
  drawer.host.postMessage({ v: 2, op: "reply", id: ctxCall.id, ok: true, data: { context: { record_id: "rec_1" } } });
  assert.deepEqual(await reading, { record_id: "rec_1" });

  const badRead = drawer.receiver.drawerContext();
  const badCall = await waitFor(() => drawer.inbox.filter((m) => m.op === "call" && m.verb === "screen.drawer.context")[1], "bad ctx call");
  drawer.host.postMessage({ v: 2, op: "reply", id: badCall.id, ok: true, data: "not-an-object" });
  await assert.rejects(badRead, ScreenClosedError);
});

test("ownLeaveState publishes v2 leave booleans and symbol-fences overlapping handles", async () => {
  let syncAcquired = false;
  let receiverRef = null;
  const { host, inbox, receiver } = connect({
    onPush() {
      const handle = receiverRef.ownLeaveState();
      syncAcquired = handle !== null;
      handle?.release();
    },
  });
  receiverRef = receiver;
  assert.equal(receiver.ownLeaveState(), null);
  host.postMessage(push());
  await waitFor(() => syncAcquired, "synchronous ownLeaveState inside onPush");

  const first = receiver.ownLeaveState();
  assert.equal(first.publish(true), true);
  assert.equal(first.publish("yes"), false);
  await waitFor(() => inbox.some((m) => m.v === 2 && m.op === "leave" && m.unsaved === true), "dirty leave");

  const second = receiver.ownLeaveState();
  assert.equal(second.publish(true), true);
  await waitFor(() => inbox.filter((m) => m.op === "leave" && m.unsaved === true).length === 2, "second dirty leave");
  const leavesBeforeStaleRelease = inbox.filter((m) => m.op === "leave").length;
  first.release();
  assert.equal(first.publish(false), false);
  await tick();
  assert.equal(inbox.filter((m) => m.op === "leave").length, leavesBeforeStaleRelease);

  second.release();
  await waitFor(() => inbox.at(-1)?.op === "leave" && inbox.at(-1)?.unsaved === false, "active release");

  const v1 = connect({ accepts: ["screen.v1"] });
  v1.host.postMessage(push({ v: 1 }));
  await waitFor(() => v1.pushes.length === 1, "v1 push");
  assert.equal(v1.receiver.ownLeaveState(), null);
});

function fullPush(overrides = {}) {
  const install_id = overrides.install_id ?? "install-1";
  const digest = overrides.digest ?? "sha256:" + "b".repeat(64);
  return {
    v: 2, op: "screen", tag: "notes", install_id, digest, context_id: "",
    installation: { install_id, name: "notes", title: "Meeting Notes", version: "0.4.0", digest, summary: "Notes app" },
    contexts: [{ id: "ctx-1", label: "Team" }], runs: [], outbox: [],
    actions: ["records.list", "records.create", "screen.route.patch", ...HOST_DRAWER_VERBS],
    now: 1700000000, presentation_locale: "zh-TW",
    route: { section: "open", view: "list", record_id: "rec_1", segment_id: null },
    ...overrides,
  };
}

function startBridge(bridge, bootOverride = { ...boot, tag: bridge.tag }) {
  let host;
  const inbox = [];
  const parent = {
    postMessage(_msg, _origin, transfer) {
      host = transfer?.[0];
      if (host) host.onmessage = (event) => inbox.push(event.data);
    },
  };
  bridge.start({ boot: bootOverride, parent });
  live.push({ teardown: () => bridge.reset() });
  return { host, inbox };
}

test("createScreenBridge transitions to a new error snapshot when initial push or boot is refused", async () => {
  const bridge = createScreenBridge({
    tag: "notes", appName: "notes", records: true, surfaces: true, locale: true, calls: { "records.list": ["query"] },
  });
  const states = [];
  bridge.subscribe(() => states.push(bridge.getState()));
  const initial = bridge.getState();
  assert.equal(initial.status, "loading");

  const { host } = startBridge(bridge);
  host.postMessage(fullPush({ actions: ["records.list", "BAD VERB!"] }));
  await waitFor(() => bridge.getState().status === "error", "error transition");
  const failed = bridge.getState();
  assert.notEqual(failed, initial);
  assert.equal(failed.snapshot, null);
  assert.ok(failed.error instanceof ScreenBridgeError);
  assert.equal(failed.error.status, 502);
  assert.equal(states.at(-1), failed);

  bridge.reset();
  startBridge(bridge, { ...boot, tag: "wrong-tag" });
  assert.equal(bridge.getState().status, "error");
  assert.equal(bridge.getState().error.status, 502);
});

test("createScreenBridge separates host drawer verbs from app capabilities and parses locale/route/observations", async () => {
  const bridge = createScreenBridge({
    tag: "notes", appName: "notes", records: true, surfaces: true, locale: true,
    calls: { "records.list": ["query", "limit"], "records.create": ["record_id", "profile"], "screen.route.patch": ["section", "view", "record_id"] },
    observations: ["records.list"],
    route: { sections: ["all", "open"], defaultSection: "all" },
  });
  const { host, inbox } = startBridge(bridge);
  await tick();
  assert.deepEqual(inbox[0], {
    v: 1, op: "ready", accepts: ["screen.v2", "screen-surfaces.v1", "screen-records.v1", "screen-locale.v1"],
  });
  host.postMessage({ v: 1, op: "surface", role: "primary", modal: false });
  host.postMessage(fullPush({ read_observations: [{ operation: "records.list", args: { limit: 20 }, data: { items: [] } }] }));
  await waitFor(() => bridge.getState().status === "ready", "ready transition");

  const snap = bridge.getSnapshot();
  assert.equal(snap.presentationLocale, "zh-TW");
  assert.deepEqual(snap.route, { section: "open", view: "list", record_id: "rec_1", segment_id: null });
  assert.equal(snap.observations.length, 1);
  assert.deepEqual(snap.actions, ["records.list", "records.create", "screen.route.patch"]);
  assert.equal(bridge.can("records.list"), true);
  assert.equal(bridge.can("screen.drawer.open"), false);
  await assert.rejects(bridge.call(snap.scope, "screen.drawer.open", { surface: "detail" }), (err) => err.status === 403);
});

test("createScreenBridge enforces arg allowlists, per-verb byte limits, concurrency, reply bounds, and write/read retirement", async () => {
  let writes = 0;
  const bridge = createScreenBridge({
    tag: "notes", records: true, surfaces: true,
    calls: { "records.list": ["query"], "records.create": ["record_id", "profile"], "screen.route.patch": ["section", "view", "record_id"] },
    slots: { "records.export": ["format"] },
    argBytes: { "records.create": 32768 },
    singleFlight: ["records."],
    writeVerbs: ["records.create", "screen.route.patch"],
    route: { sections: ["all", "open"] },
    maxInFlight: 2,
  });
  bridge.onWrite(() => { writes += 1; });
  const { host, inbox } = startBridge(bridge);
  host.postMessage(fullPush({ actions: ["records.list", "records.create", "records.export", "screen.route.patch"] }));
  await waitFor(() => bridge.getState().status === "ready", "ready transition");
  const { scope } = bridge.getSnapshot();

  await assert.rejects(bridge.call(scope, "records.list", { bogus: 1 }), (err) => err.status === 400);
  await assert.rejects(bridge.call(scope, "records.list", { query: "x".repeat(17 * 1024) }), (err) => err.status === 400);

  const createCall = bridge.call(scope, "records.create", {
    record_id: "rec_1", profile: { body: "x".repeat(20 * 1024) }, extraUndefined: undefined,
  });
  await assert.rejects(bridge.call(scope, "records.list", { query: "a" }), (err) => err.status === 429);
  const createMsg = await waitFor(() => inbox.find((m) => m.op === "call" && m.verb === "records.create"), "create call");
  assert.deepEqual(Object.keys(createMsg.args), ["record_id", "profile"]);
  host.postMessage({ v: 2, op: "reply", id: createMsg.id, ok: true, data: { record_id: "rec_1" } });
  assert.deepEqual(await createCall, { record_id: "rec_1" });
  assert.equal(writes, 1);

  const writeForbidden = bridge.call(scope, "records.create", { record_id: "rec_2" });
  const wfMsg = await waitFor(() => inbox.filter((m) => m.op === "call" && m.verb === "records.create")[1], "forbidden write");
  host.postMessage({ v: 2, op: "reply", id: wfMsg.id, ok: false, refusal: { code: "forbidden", text: "viewer only" } });
  await assert.rejects(writeForbidden, (err) => err.status === 403);
  assert.equal(bridge.getState().status, "ready");

  const slotDone = bridge.slot(scope, "records.export", { format: "csv" });
  const slotMsg = await waitFor(() => inbox.find((m) => m.op === "slot"), "slot message");
  host.postMessage({ v: 2, op: "slot-state", id: slotMsg.id, state: "done", data: { exported: 3 } });
  assert.deepEqual(await slotDone, { exported: 3 });

  const callsBeforePatch = inbox.filter((m) => m.verb === "screen.route.patch").length;
  bridge.patchRoute({ record_id: "INVALID ID!" });
  await tick();
  assert.equal(inbox.filter((m) => m.verb === "screen.route.patch").length, callsBeforePatch);
  bridge.patchRoute({ section: "open", record_id: "rec_1" });
  const patchMsg = await waitFor(() => inbox.find((m) => m.op === "call" && m.verb === "screen.route.patch"), "route patch");
  host.postMessage({ v: 2, op: "reply", id: patchMsg.id, ok: true, data: {} });
  await tick();
  assert.equal(writes, 1);

  const leave = bridge.ownLeaveState();
  assert.equal(leave.publish(true), true);
  await waitFor(() => inbox.some((m) => m.op === "leave" && m.unsaved === true), "bridge leave");

  const poisoned = bridge.call(scope, "records.list", { query: "ok" });
  const listMsg = await waitFor(() => inbox.find((m) => m.op === "call" && m.verb === "records.list"), "list call");
  host.postMessage({ v: 2, op: "reply", id: listMsg.id, ok: true, data: { items: [{ nested: { action_token: "leaked" } }] } });
  await assert.rejects(poisoned, (err) => err.status === 502);
  assert.equal(bridge.getState().status, "error");
  assert.equal(leave.publish(false), false);

  bridge.reset();
  const second = startBridge(bridge);
  second.host.postMessage(fullPush({ actions: ["records.list"] }));
  await waitFor(() => bridge.getState().status === "ready", "second ready");
  const huge = bridge.call(bridge.getSnapshot().scope, "records.list", {});
  const hugeMsg = await waitFor(() => second.inbox.find((m) => m.op === "call"), "huge call");
  second.host.postMessage({ v: 2, op: "reply", id: hugeMsg.id, ok: true, data: { blob: "x".repeat(MAX_REPLY_DATA_BYTES) } });
  await assert.rejects(huge, (err) => err.status === 502);
  assert.equal(bridge.getState().status, "error");
});

test("optional read deadlines preserve records after timeout and never weaken writes", async () => {
  const bridge = createScreenBridge({
    tag: "notes", records: true, timeoutMs: 1000,
    calls: { "assist.read": [], "records.list": [], "records.create": [] },
    writeVerbs: ["records.create"],
  });
  const { host, inbox } = startBridge(bridge);
  host.postMessage(fullPush({ actions: ["assist.read", "records.list", "records.create"] }));
  await waitFor(() => bridge.getState().status === "ready", "bridge ready");
  const { scope } = bridge.getSnapshot();
  await assert.rejects(bridge.call(scope, "records.create", {}, { timeoutMs: 20, keepAliveOnTimeout: true }), (err) => err.status === 400);
  await assert.rejects(bridge.call(scope, "assist.read", {}, { timeoutMs: 0 }), (err) => err.status === 400);

  const optional = bridge.call(scope, "assist.read", {}, { timeoutMs: 30, keepAliveOnTimeout: true });
  const timedOut = assert.rejects(optional, (err) => err.status === 504);
  const optionalReq = await waitFor(() => inbox.find((m) => m.verb === "assist.read"), "optional read");
  await timedOut;
  host.postMessage({ v: 2, op: "reply", id: optionalReq.id, ok: true, data: { ignored: true } });
  const records = bridge.call(scope, "records.list", {});
  const recordsReq = await waitFor(() => inbox.find((m) => m.verb === "records.list"), "records read");
  host.postMessage({ v: 2, op: "reply", id: recordsReq.id, ok: true, data: { records: ["synthetic"] } });
  assert.deepEqual(await records, { records: ["synthetic"] });
  assert.equal(bridge.getState().status, "ready");

  const write = bridge.call(scope, "records.create", {});
  const writeReq = await waitFor(() => inbox.find((m) => m.verb === "records.create"), "write");
  host.postMessage({ v: 2, op: "reply", id: writeReq.id, ok: false, refusal: { code: "timeout", text: "Unknown outcome" } });
  await assert.rejects(write, (err) => err.status === 504);
  assert.equal(bridge.getState().status, "error");
});

test("single-flight deadlines cannot release a host operation early", async () => {
  const bridge = createScreenBridge({
    tag: "notes", records: true, timeoutMs: 80, maxInFlight: 2,
    calls: { "records.csv.preview": [], "records.csv.check": [], "exact.read": [], "records.create": [], "assist.read": [] },
    slots: { "records.export": [] },
    singleFlight: ["records.csv.", "exact.read"],
    writeVerbs: ["records.create"],
  });
  const { host, inbox } = startBridge(bridge);
  host.postMessage(fullPush({ actions: ["records.csv.preview", "records.csv.check", "exact.read", "records.create", "records.export", "assist.read"] }));
  await waitFor(() => bridge.getState().status === "ready", "bridge ready");
  const { scope } = bridge.getSnapshot();

  for (const options of [{ timeoutMs: 10 }, { keepAliveOnTimeout: true }, { timeoutMs: 10, keepAliveOnTimeout: true }]) {
    for (const verb of ["records.csv.preview", "exact.read", "records.create"]) {
      await assert.rejects(bridge.call(scope, verb, {}, options), (err) => err.status === 400);
    }
    await assert.rejects(bridge.slot(scope, "records.export", {}, "footer", options), (err) => err.status === 400);
  }
  await tick();
  assert.equal(inbox.filter((m) => m.op === "call" || m.op === "slot").length, 0);

  const preview = bridge.call(scope, "records.csv.preview", {});
  const request = await waitFor(() => inbox.find((m) => m.verb === "records.csv.preview"), "preview");
  await assert.rejects(bridge.call(scope, "records.csv.check", {}), (err) => err.status === 429);
  const other = bridge.call(scope, "assist.read", {});
  const otherRequest = await waitFor(() => inbox.find((m) => m.verb === "assist.read"), "other read");
  await assert.rejects(bridge.call(scope, "exact.read", {}), (err) => err.status === 429);
  host.postMessage({ v: 2, op: "reply", id: otherRequest.id, ok: true, data: {} });
  await other;
  host.postMessage({ v: 2, op: "reply", id: request.id, ok: true, data: {} });
  await preview;
  const next = bridge.call(scope, "records.csv.check", {});
  const nextRequest = await waitFor(() => inbox.find((m) => m.verb === "records.csv.check"), "next preview");
  const nextTimeout = assert.rejects(next, (err) => err.status === 504);
  await assert.rejects(bridge.call(scope, "records.csv.preview", {}), (err) => err.status === 429);
  await nextTimeout;
  assert.equal(bridge.getState().status, "error");
  host.postMessage({ v: 2, op: "reply", id: nextRequest.id, ok: true, data: {} });
  await assert.rejects(bridge.call(scope, "records.csv.preview", {}), (err) => err.status === 504);
});

test("createScreenBridge supports actions/media tool, asset, and state channels", async () => {
  const bridge = createScreenBridge({ tag: "studio", actions: true, media: true, locale: true, calls: { "social.drafts.list": [] } });
  const { host, inbox } = startBridge(bridge);
  host.postMessage(fullPush({
    tag: "studio",
    installation: { install_id: "install-1", name: "studio", title: "Studio", version: "1.0.0", digest: "sha256:" + "b".repeat(64), summary: "Studio" },
    actions: ["social.drafts.list", "social.publish", ...HOST_DRAWER_VERBS],
  }));
  await waitFor(() => bridge.getState().status === "ready", "studio ready");
  const { scope, actions } = bridge.getSnapshot();
  assert.deepEqual(actions, ["social.drafts.list", "social.publish"]);

  const toolPending = bridge.tool(scope, "social.publish", { text: "hi" }, "req-1");
  const toolMsg = await waitFor(() => inbox.find((m) => m.op === "tool"), "bridge tool");
  host.postMessage({ v: 2, op: "tool-reply", id: toolMsg.id, ok: true, data: { posted: true } });
  assert.deepEqual(await toolPending, { posted: true });

  const assetPending = bridge.asset(scope, "media:1", { timeoutMs: 500 });
  await waitFor(() => inbox.some((m) => m.op === "asset" && m.ref === "media:1"), "bridge asset");
  host.postMessage({ v: 2, op: "asset", ref: "media:1", data_url: PNG });
  assert.equal(await assetPending, PNG);

  assert.equal(bridge.state("resume-snapshot"), true);
  await waitFor(() => inbox.some((m) => m.op === "state" && m.data === "resume-snapshot"), "bridge state");
});

test("receiver.audioCapture negotiates screen-audio.v1, waits without default timeout, enforces single-flight, and validates replies", async () => {
  const unopted = connect();
  unopted.host.postMessage(push());
  await waitFor(() => unopted.pushes.length === 1, "unopted push");
  await assert.rejects(unopted.receiver.audioCapture(), (err) => err instanceof ScreenClosedError && /screen-audio\.v1/.test(err.message));

  const { host, inbox, pushes, errors, receiver } = connect({
    accepts: ["screen.v2", SCREEN_AUDIO_V1],
    timeoutMs: 20,
  });
  await tick();
  assert.deepEqual(inbox[0], { v: 1, op: "ready", accepts: ["screen.v2", "screen-audio.v1"] });
  await assert.rejects(receiver.audioCapture(), ScreenClosedError);

  host.postMessage(push({ audio_capture: 1 }));
  await waitFor(() => pushes.length === 1, "audio push");
  await assert.rejects(receiver.audioCapture({ mode: "stream" }), TypeError);
  await assert.rejects(receiver.audioCapture({ extra: true }), TypeError);
  await assert.rejects(receiver.audioCapture({ timeoutMs: 0 }), TypeError);

  // Interactive audio modal stays open past receiver timeoutMs (20ms) when timeoutMs is omitted.
  const recording = receiver.audioCapture();
  const req1 = await waitFor(() => inbox.find((m) => m.op === "audio"), "record request");
  assert.deepEqual(req1, { v: 2, op: "audio", id: req1.id, mode: "record" });
  await new Promise((resolve) => setTimeout(resolve, 55));
  assert.equal(await Promise.race([recording.then(() => "settled", () => "settled"), tick().then(() => "open")]), "open");

  // Single-flight refuses a concurrent capture without tearing down the port.
  await assert.rejects(receiver.audioCapture({ mode: "upload" }), (err) => err instanceof ScreenRefusalError && err.code === "conflict");
  assert.equal(inbox.filter((m) => m.op === "audio").length, 1);

  const capturePayload = {
    transcript: "Reviewed Q4 launch checklist.",
    duration_seconds: 185,
    held_at: "2026-11-13T03:00:00.000Z",
    source: "recording",
  };
  host.postMessage({ v: 2, op: "audio-reply", id: req1.id, ok: true, data: capturePayload });
  const result = await recording;
  assert.deepEqual(result, capturePayload);
  assert.equal(Object.isFrozen(result), true);
  assert.deepEqual(errors, []);

  // Malformed audio-reply data tears down the port.
  const broken = receiver.audioCapture({ mode: "upload" });
  const brokenRejected = assert.rejects(broken, ScreenClosedError);
  const req2 = await waitFor(() => inbox.filter((m) => m.op === "audio")[1], "upload request");
  assert.equal(req2.mode, "upload");
  host.postMessage({
    v: 2,
    op: "audio-reply",
    id: req2.id,
    ok: true,
    data: { transcript: "x".repeat(MAX_AUDIO_TRANSCRIPT_CHARS + 1), duration_seconds: 10, held_at: "2026-11-13T03:00:00Z", source: "upload" },
  });
  await waitFor(() => errors.length === 1, "malformed audio-reply teardown");
  await brokenRejected;
});

test("createScreenBridge projects audioCapture, preserves state on cancel/refusal, and retires on unauthorized or malformed replies", async () => {
  const bridge = createScreenBridge({
    tag: "notes",
    appName: "notes",
    records: true,
    surfaces: true,
    locale: true,
    audio: true,
    calls: { "records.list": ["query"] },
  });
  const { host, inbox } = startBridge(bridge);
  await tick();
  assert.deepEqual(inbox[0], {
    v: 1,
    op: "ready",
    accepts: ["screen.v2", "screen-surfaces.v1", "screen-records.v1", "screen-locale.v1", "screen-audio.v1"],
  });

  // Without audio_capture: 1, canAudioCapture() is false and audioCapture refuses locally with 403.
  host.postMessage(fullPush({ actions: ["records.list"] }));
  await waitFor(() => bridge.getState().status === "ready", "ready without audio_capture");
  assert.equal(bridge.canAudioCapture(), false);
  await assert.rejects(
    bridge.audioCapture(bridge.getSnapshot().scope, { mode: "record" }),
    (err) => err.status === 403 && err.code === "forbidden",
  );
  assert.equal(bridge.getState().status, "ready");

  // With audio_capture: 1, record and upload resolve and cancelled/owner_required keep the bridge ready.
  host.postMessage(fullPush({ actions: ["records.list"], audio_capture: 1 }));
  await waitFor(() => bridge.getState().pushes === 2, "push with audio_capture");
  assert.equal(bridge.canAudioCapture(), true);
  const { scope } = bridge.getSnapshot();

  const cancelled = bridge.audioCapture(scope, { mode: "record" });
  const cancelMsg = await waitFor(() => inbox.find((m) => m.op === "audio"), "cancel audio op");
  host.postMessage({ v: 2, op: "audio-reply", id: cancelMsg.id, ok: false, refusal: { code: "cancelled", text: "Audio capture was cancelled." } });
  await assert.rejects(cancelled, (err) => err.status === 400 && err.code === "cancelled");
  assert.equal(bridge.getState().status, "ready", "cancelling the audio modal leaves the screen bridge ready");

  const ownerRefused = bridge.audioCapture(scope, { mode: "upload" });
  const ownerMsg = await waitFor(() => inbox.filter((m) => m.op === "audio")[1], "owner_required audio op");
  host.postMessage({ v: 2, op: "audio-reply", id: ownerMsg.id, ok: false, refusal: { code: "owner_required", text: "Workspace owner required." } });
  await assert.rejects(ownerRefused, (err) => err.status === 403 && err.code === "owner_required");
  assert.equal(bridge.getState().status, "ready");

  const uploaded = bridge.audioCapture(scope, { mode: "upload" });
  const uploadMsg = await waitFor(() => inbox.filter((m) => m.op === "audio")[2], "upload audio op");
  const uploadData = {
    transcript: "Uploaded voice memo transcript.",
    duration_seconds: 42,
    held_at: "2026-11-13T02:30:00.000Z",
    source: "upload",
  };
  host.postMessage({ v: 2, op: "audio-reply", id: uploadMsg.id, ok: true, data: uploadData });
  assert.deepEqual(await uploaded, uploadData);
  assert.equal(bridge.getState().status, "ready");

  // Unauthorized retires the bridge.
  const unauth = bridge.audioCapture(scope, { mode: "record" });
  const unauthMsg = await waitFor(() => inbox.filter((m) => m.op === "audio")[3], "unauthorized audio op");
  host.postMessage({ v: 2, op: "audio-reply", id: unauthMsg.id, ok: false, refusal: { code: "unauthorized", text: "Session expired." } });
  await assert.rejects(unauth, (err) => err.status === 401);
  assert.equal(bridge.getState().status, "error");

  // Forged audio_capture marker (not 1) is rejected on push.
  bridge.reset();
  const second = startBridge(bridge);
  second.host.postMessage(fullPush({ actions: ["records.list"], audio_capture: 2 }));
  await waitFor(() => bridge.getState().status === "error", "forged audio_capture error");
  assert.equal(bridge.getState().error.status, 502);
});

const sessionSnapshot = (overrides = {}) => ({
  session_id: "sess_01",
  mode: "record",
  phase: "recording",
  held_at: "2026-11-13T05:00:00.000Z",
  elapsed_seconds: 12,
  level: 44,
  peak: 68,
  segments_total: 1,
  segments_done: 1,
  segments_in_flight: 0,
  segments_failed: 0,
  no_speech_segments: 0,
  transcript: "Inline transcript ready.",
  error: null,
  ...overrides,
});

test("screen-audio.v2 negotiates mutually exclusively with v1, validates audioSession commands, and streams events", async () => {
  assert.equal(SCREEN_AUDIO_V2, "screen-audio.v2");
  assert.throws(
    () => connect({ accepts: ["screen.v2", SCREEN_AUDIO_V1, SCREEN_AUDIO_V2] }),
    /cannot combine screen-audio\.v1 and screen-audio\.v2/,
  );

  const unopted = connect({ accepts: ["screen.v2"] });
  unopted.host.postMessage(push());
  await waitFor(() => unopted.pushes.length === 1, "unopted push");
  await assert.rejects(unopted.receiver.audioSession({ action: "start" }), ScreenClosedError);
  unopted.host.postMessage({ v: 2, op: "audio-session-event", state: sessionSnapshot() });
  await waitFor(() => unopted.errors.length === 1, "unsolicited audio-session-event teardown");

  const events = [];
  const { receiver, host, inbox, pushes, errors } = connect({
    accepts: ["screen.v2", SCREEN_AUDIO_V2],
    onAudioSessionEvent: (snap) => events.push(snap),
  });
  await tick();
  assert.deepEqual(inbox[0], { v: 1, op: "ready", accepts: ["screen.v2", "screen-audio.v2"] });
  host.postMessage(push({ audio_capture: 1 }));
  await waitFor(() => pushes.length === 1, "audio v2 push");

  await assert.rejects(receiver.audioSession({ action: "unknown" }), TypeError);
  await assert.rejects(receiver.audioSession({ action: "start", language: "fr" }), TypeError);
  await assert.rejects(receiver.audioSession({ action: "start", language: "yue-HK" }), TypeError);
  await assert.rejects(receiver.audioSession({ action: "pause", extra: true }), TypeError);
  await assert.rejects(
    receiver.audioSession({ action: "upload", bytes: new ArrayBuffer(0), mimeType: "audio/wav" }),
    TypeError,
  );
  await assert.rejects(
    receiver.audioSession({
      action: "upload",
      bytes: { [Symbol.toStringTag]: "ArrayBuffer", byteLength: 16 },
      mimeType: "audio/wav",
    }),
    TypeError,
  );
  await assert.rejects(
    receiver.audioSession({
      action: "upload",
      bytes: { [Symbol.toStringTag]: "ArrayBuffer", byteLength: Number.NaN },
      mimeType: "audio/wav",
    }),
    TypeError,
  );
  await assert.rejects(
    receiver.audioSession({
      action: "upload",
      bytes: new ArrayBuffer(MAX_AUDIO_UPLOAD_BYTES + 1),
      mimeType: "audio/wav",
    }),
    TypeError,
  );

  // Streaming host events reach onAudioSessionEvent frozen.
  host.postMessage({ v: 2, op: "audio-session-event", state: sessionSnapshot({ level: 71, peak: 85 }) });
  await waitFor(() => events.length === 1, "streamed audio-session-event");
  assert.equal(events[0].level, 71);
  assert.equal(Object.isFrozen(events[0]), true);

  // Start, pause, stop, and upload round-trip cleanly.
  const starting = receiver.audioSession({ action: "start", language: "zh" });
  const startMsg = await waitFor(() => inbox.find((m) => m.op === "audio-session"), "start request");
  assert.deepEqual(startMsg, { v: 2, op: "audio-session", id: startMsg.id, action: "start", language: "zh" });
  host.postMessage({ v: 2, op: "audio-session-reply", id: startMsg.id, ok: true, data: sessionSnapshot() });
  assert.equal((await starting).phase, "recording");

  const buf = vm.runInNewContext("new Uint8Array([1, 2, 3, 4]).buffer");
  const uploading = receiver.audioSession({
    action: "upload",
    bytes: buf,
    mimeType: "audio/mp4",
    fileName: "memo.m4a",
    lastModified: 1_763_000_000_000,
    language: "",
  });
  const uploadMsg = await waitFor(
    () => inbox.find((m) => m.op === "audio-session" && m.action === "upload"),
    "upload request",
  );
  assert.equal(uploadMsg.mime_type, "audio/mp4");
  assert.equal(uploadMsg.file_name, "memo.m4a");
  assert.equal(uploadMsg.last_modified, 1_763_000_000_000);
  assert.equal(uploadMsg.bytes.byteLength, 4);
  const uploadDone = sessionSnapshot({ mode: "upload", phase: "ready", transcript: "Uploaded clip." });
  host.postMessage({ v: 2, op: "audio-session-reply", id: uploadMsg.id, ok: true, data: uploadDone });
  assert.deepEqual(await uploading, uploadDone);

  // Cantonese language hints ("zh-HK" and "yue") round-trip on start and upload.
  for (const cantonese of ["zh-HK", "yue"]) {
    const startIdCount = inbox.filter((m) => m.op === "audio-session").length;
    const hkStart = receiver.audioSession({ action: "start", language: cantonese });
    const hkStartMsg = await waitFor(
      () => inbox.filter((m) => m.op === "audio-session").at(startIdCount),
      `${cantonese} start request`,
    );
    assert.deepEqual(hkStartMsg, {
      v: 2,
      op: "audio-session",
      id: hkStartMsg.id,
      action: "start",
      language: cantonese,
    });
    host.postMessage({ v: 2, op: "audio-session-reply", id: hkStartMsg.id, ok: true, data: sessionSnapshot() });
    assert.equal((await hkStart).phase, "recording");

    const uploadIdCount = inbox.filter((m) => m.op === "audio-session").length;
    const hkBuf = vm.runInNewContext("new Uint8Array([5, 6, 7, 8]).buffer");
    const hkUpload = receiver.audioSession({
      action: "upload",
      bytes: hkBuf,
      mimeType: "audio/wav",
      language: cantonese,
    });
    const hkUploadMsg = await waitFor(
      () => inbox.filter((m) => m.op === "audio-session").at(uploadIdCount),
      `${cantonese} upload request`,
    );
    assert.equal(hkUploadMsg.language, cantonese);
    host.postMessage({ v: 2, op: "audio-session-reply", id: hkUploadMsg.id, ok: true, data: uploadDone });
    assert.deepEqual(await hkUpload, uploadDone);
  }
  assert.deepEqual(errors, []);

  // Malformed audio-session-event tears down the port.
  host.postMessage({ v: 2, op: "audio-session-event", state: { ...sessionSnapshot(), level: 101 } });
  await waitFor(() => errors.length === 1, "malformed audio-session-event teardown");
});

test("createScreenBridge audio: 'v2' streams audioSession snapshots and preserves bridge state on user/device refusals", async () => {
  const bridge = createScreenBridge({
    tag: "notes",
    appName: "notes",
    records: true,
    locale: true,
    audio: "v2",
    calls: { "records.list": ["query"] },
  });
  const observed = [];
  const unsub = bridge.onAudioSession((snap) => observed.push(snap));
  const { host, inbox } = startBridge(bridge);
  await tick();
  assert.deepEqual(inbox[0], {
    v: 1,
    op: "ready",
    accepts: ["screen.v2", "screen-records.v1", "screen-locale.v1", "screen-audio.v2"],
  });

  host.postMessage(fullPush({ actions: ["records.list"], audio_capture: 1 }));
  await waitFor(() => bridge.getState().status === "ready", "ready with audio v2");
  assert.equal(bridge.canAudioCapture(), true);
  const { scope } = bridge.getSnapshot();

  host.postMessage({ v: 2, op: "audio-session-event", state: sessionSnapshot({ elapsed_seconds: 5 }) });
  await waitFor(() => observed.length === 1, "bridge streamed session event");
  assert.equal(bridge.getAudioSession().elapsed_seconds, 5);

  const micDenied = bridge.audioSession(scope, { action: "start" });
  const micMsg = await waitFor(() => inbox.find((m) => m.op === "audio-session"), "mic_unavailable start");
  host.postMessage({
    v: 2,
    op: "audio-session-reply",
    id: micMsg.id,
    ok: false,
    refusal: { code: "mic_unavailable", text: "Microphone access was blocked." },
  });
  await assert.rejects(micDenied, (err) => err.code === "mic_unavailable");
  assert.equal(bridge.getState().status, "ready", "mic refusal keeps bridge alive");

  const stopped = bridge.audioSession(scope, { action: "stop" });
  const stopMsg = await waitFor(
    () => inbox.find((m) => m.op === "audio-session" && m.action === "stop"),
    "stop session",
  );
  const readySnap = sessionSnapshot({ phase: "ready", elapsed_seconds: 34, transcript: "Final line." });
  host.postMessage({ v: 2, op: "audio-session-reply", id: stopMsg.id, ok: true, data: readySnap });
  assert.deepEqual(await stopped, readySnap);
  assert.equal(bridge.getAudioSession().phase, "ready");
  unsub();
});

test("createScreenBridge sandboxForms prevents default actionless submit and cleans up on retire and reset", async () => {
  for (const action of ["retire", "reset"]) {
    const win = new Window({ url: "https://frame.local/" });
    try {
      const form = win.document.createElement("form");
      win.document.body.append(form);
      const bridge = createScreenBridge({
        tag: "notes",
        appName: "notes",
        sandboxForms: true,
      });
      bridge.start({
        boot: { ...boot, tag: "notes" },
        document: win.document,
        parent: { postMessage() {} },
      });

      const before = new win.Event("submit", { bubbles: true, cancelable: true });
      form.dispatchEvent(before);
      assert.equal(before.defaultPrevented, true, `${action}: actionless submit prevented while active`);

      if (action === "retire") bridge.retire("done");
      else bridge.reset();

      const after = new win.Event("submit", { bubbles: true, cancelable: true });
      form.dispatchEvent(after);
      assert.equal(after.defaultPrevented, false, `${action}: listener cleaned up`);
    } finally {
      win.close();
    }
  }
});

test("createScreenBridge keeps mount alive on write/owner_required/slot 403 and retires on access revocation 403", async () => {
  const bridge = createScreenBridge({
    tag: "notes",
    appName: "notes",
    records: true,
    surfaces: true,
    calls: { "records.list": [], "records.create": ["name"] },
    slots: { "publish.cancel": [] },
    writeVerbs: ["records.create"],
  });
  const { host, inbox } = startBridge(bridge);
  await tick();
  host.postMessage({ v: 1, op: "surface", role: "primary", modal: false });
  host.postMessage(fullPush({ actions: ["records.list", "records.create", "publish.cancel"] }));
  await waitFor(() => bridge.getState().status === "ready", "bridge ready for 403 tests");
  const { scope } = bridge.getSnapshot();

  const writeForbidden = bridge.call(scope, "records.create", { name: "Ada" });
  const writeReq = await waitFor(() => inbox.find((m) => m.op === "call" && m.verb === "records.create"), "write call");
  host.postMessage({ v: 2, op: "reply", id: writeReq.id, ok: false, refusal: { code: "forbidden", text: "Read-only role." } });
  await assert.rejects(writeForbidden, (err) => err instanceof ScreenBridgeError && err.status === 403);
  assert.equal(bridge.getState().status, "ready");

  const ownerRequired = bridge.call(scope, "records.list", {});
  const ownerReq = await waitFor(() => inbox.find((m) => m.op === "call" && m.verb === "records.list"), "owner_required call");
  host.postMessage({ v: 2, op: "reply", id: ownerReq.id, ok: false, refusal: { code: "owner_required", text: "Owner required." } });
  await assert.rejects(ownerRequired, (err) => err instanceof ScreenBridgeError && err.status === 403 && err.code === "owner_required");
  assert.equal(bridge.getState().status, "ready");

  const slotForbidden = bridge.slot(scope, "publish.cancel", {});
  const slotReq = await waitFor(() => inbox.find((m) => m.op === "slot" && m.verb === "publish.cancel"), "slot call");
  host.postMessage({ v: 2, op: "slot-state", id: slotReq.id, state: "refused", refusal: { code: "forbidden", text: "Slot refused." } });
  await assert.rejects(slotForbidden, (err) => err instanceof ScreenBridgeError && err.status === 403);
  assert.equal(bridge.getState().status, "ready");

  const revoked = bridge.call(scope, "records.create", { name: "Grace" });
  const revokedReq = await waitFor(() => inbox.filter((m) => m.op === "call" && m.verb === "records.create")[1], "revoked write call");
  host.postMessage({
    v: 2,
    op: "reply",
    id: revokedReq.id,
    ok: false,
    refusal: { code: "forbidden", text: "This app's access is no longer available." },
  });
  await assert.rejects(revoked, (err) => err instanceof ScreenBridgeError && err.status === 403);
  assert.equal(bridge.getState().status, "error");
});

// The host below is the transferred MessageChannel port, not a bridge mock.
const catalogInput = { body: { query: "synthetic" } };
const catalogReceiptFixture = {
  slug: "synthetic-read",
  effect: "read",
  price: { currency: "USD", scale: 6, amount: "0.000000" },
  result: { message: "synthetic result" },
};
async function catalogFixture(timeoutMs = 100) {
  const bridge = createScreenBridge({ tag: "notes", appName: "notes", records: true, catalog: true, timeoutMs });
  const { host, inbox } = startBridge(bridge);
  host.postMessage(fullPush({ actions: ["catalog.call", "catalog.confirm", "catalog.status"] }));
  await waitFor(() => bridge.getState().status === "ready", "catalog bridge ready");
  return { bridge, scope: bridge.getSnapshot().scope, host, inbox };
}

test("single-flight catalogue timeout retires rather than unlocking a pending host call", async () => {
  const bridge = createScreenBridge({
    tag: "notes", records: true, catalog: true, timeoutMs: 30, singleFlight: ["catalog."],
  });
  const { host, inbox } = startBridge(bridge);
  host.postMessage(fullPush({ actions: ["catalog.call", "catalog.confirm", "catalog.status"] }));
  await waitFor(() => bridge.getState().status === "ready", "catalog bridge ready");
  const { scope } = bridge.getSnapshot();
  const pending = bridge.catalog(scope, "lookup", catalogInput, "request-flight-1");
  const timedOut = assert.rejects(pending, (err) => err.status === 504);
  await waitFor(() => inbox.find((message) => message.verb === "catalog.call"), "catalog call");
  await assert.rejects(bridge.catalogStatus(scope, "lookup", catalogInput, "request-flight-1"), (err) => err.status === 429);
  await timedOut;
  assert.equal(bridge.getState().status, "error");
});

test("catalogue direct free receipt goes through one call and no host slot", async () => {
  const { bridge, scope, host, inbox } = await catalogFixture();
  const pending = bridge.catalog(scope, "lookup", catalogInput, "request-free-1");
  const sent = await waitFor(() => inbox.find((message) => message.op === "call" && message.verb === "catalog.call"), "catalog call");
  assert.deepEqual(sent.args, { slot: "lookup", input: catalogInput, request_id: "request-free-1" });
  host.postMessage({ v: 2, op: "reply", id: sent.id, ok: true, data: catalogReceiptFixture });
  assert.deepEqual(await pending, catalogReceiptFixture);
  await tick();
  assert.equal(inbox.filter((message) => message.op === "call").length, 1);
  assert.equal(inbox.filter((message) => message.op === "slot").length, 0);
});

test("catalogue paid confirmation uses one host-owned slot and never sends a token into the app", async () => {
  const { bridge, scope, host, inbox } = await catalogFixture();
  const pending = bridge.catalog(scope, "lookup", catalogInput, "request-paid-1");
  const sent = await waitFor(() => inbox.find((message) => message.op === "call"), "initial call");
  host.postMessage({ v: 2, op: "reply", id: sent.id, ok: false,
    refusal: { code: "confirmation_required", text: "Review this paid tool." } });
  const slot = await waitFor(() => inbox.find((message) => message.op === "slot"), "host confirmation slot");
  assert.equal(slot.verb, "catalog.confirm");
  assert.deepEqual(slot.args, { slot: "lookup", input: catalogInput, request_id: "request-paid-1" });
  assert.equal(slot.anchor, "footer");
  // The token is host-private: the app receives only the final receipt.
  const hostOnlyToken = "synthetic-host-secret-confirmation-token";
  const paid = { ...catalogReceiptFixture, price: { currency: "USD", scale: 6, amount: "0.001500" } };
  host.postMessage({ v: 2, op: "slot-state", id: slot.id, state: "done", data: paid });
  const receipt = await pending;
  assert.deepEqual(receipt, paid);
  assert.ok(!JSON.stringify(receipt).includes(hostOnlyToken));
  assert.ok(!JSON.stringify(inbox).includes(hostOnlyToken));
  assert.equal(inbox.filter((message) => message.op === "call").length, 1);
  assert.equal(inbox.filter((message) => message.op === "slot").length, 1);
});

test("catalogue uncertainty and network refusal never automatically retry or open a slot", async () => {
  for (const code of ["uncertain", "unavailable"]) {
    const { bridge, scope, host, inbox } = await catalogFixture();
    const pending = bridge.catalog(scope, "lookup", catalogInput, `request-${code}-1`);
    const sent = await waitFor(() => inbox.find((message) => message.op === "call"), `${code} call`);
    host.postMessage({ v: 2, op: "reply", id: sent.id, ok: false, refusal: { code, text: "Synthetic failure" } });
    await assert.rejects(pending);
    await tick();
    assert.equal(inbox.filter((message) => message.op === "call").length, 1);
    assert.equal(inbox.filter((message) => message.op === "slot").length, 0);
  }
});

test("catalogue timeout permits status recovery without repeating the call", async () => {
  const { bridge, scope, host, inbox } = await catalogFixture(20);
  await assert.rejects(bridge.catalog(scope, "lookup", catalogInput, "request-timeout-1"));
  const original = inbox.find((message) => message.op === "call" && message.verb === "catalog.call");
  assert.ok(original);
  const pending = bridge.catalogStatus(scope, "lookup", catalogInput, "request-timeout-1");
  const status = await waitFor(() => inbox.find((message) => message.op === "call" && message.verb === "catalog.status"), "recovery status");
  assert.deepEqual(status.args, original.args);
  host.postMessage({ v: 2, op: "reply", id: status.id, ok: true, data: { state: "uncertain" } });
  assert.deepEqual(await pending, { state: "uncertain" });
  host.postMessage({ v: 2, op: "reply", id: original.id, ok: true, data: catalogReceiptFixture });
  await tick();
  assert.equal(bridge.getState().status, "ready");
  assert.equal(inbox.filter((message) => message.op === "call" && message.verb === "catalog.call").length, 1);
  assert.equal(inbox.filter((message) => message.op === "call" && message.verb === "catalog.status").length, 1);
  assert.equal(inbox.filter((message) => message.op === "slot").length, 0);
});

test("catalogue status normalizes legacy refusals for both bridge entry points", async () => {
  const { bridge, scope, host, inbox } = await catalogFixture();
  const statuses = [
    { wire: { state: "not_started" }, expected: { state: "uncertain" } },
    { wire: { state: "review_required" }, expected: { state: "uncertain" } },
    { wire: { state: "uncertain" }, expected: { state: "uncertain" } },
    { wire: { state: "settled", result_available: false }, expected: { state: "settled", result_available: false } },
    { wire: { state: "settled", result_available: true, receipt: catalogReceiptFixture },
      expected: { state: "settled", result_available: true, receipt: catalogReceiptFixture } },
  ];
  let sentCount = 0;
  for (const [index, { wire, expected }] of statuses.entries()) {
    for (const generic of [false, true]) {
      const requestId = `request-status-${index}-${generic}`;
      const args = { slot: "lookup", input: catalogInput, request_id: requestId };
      const pending = generic
        ? bridge.call(scope, "catalog.status", args)
        : bridge.catalogStatus(scope, "lookup", catalogInput, requestId);
      const sent = await waitFor(() => inbox.filter((message) => message.op === "call" && message.verb === "catalog.status")[sentCount], "status request");
      sentCount++;
      assert.deepEqual(sent.args, args);
      host.postMessage({ v: 2, op: "reply", id: sent.id, ok: true, data: wire });
      assert.deepEqual(await pending, expected);
    }
  }
  assert.equal(inbox.filter((message) => message.op === "slot").length, 0);
});

test("catalogue receipt validation fails closed for malformed and secret-bearing replies", async () => {
  for (const data of [
    { ...catalogReceiptFixture, effect: "send" },
    { ...catalogReceiptFixture, price: { currency: "USD", scale: 6, amount: "NaN" } },
    { ...catalogReceiptFixture, result: { confirmation_token: "synthetic-secret" } },
  ]) {
    const { bridge, scope, host, inbox } = await catalogFixture();
    const pending = bridge.catalog(scope, "lookup", catalogInput, "request-invalid-1");
    const sent = await waitFor(() => inbox.find((message) => message.op === "call"), "invalid receipt call");
    host.postMessage({ v: 2, op: "reply", id: sent.id, ok: true, data });
    await assert.rejects(pending);
    assert.equal(bridge.getState().status, "error");
    assert.equal(inbox.filter((message) => message.op === "slot").length, 0);
  }
});

test("catalogue status rejects invalid and invented settlement shapes", async () => {
  for (const data of [
    { state: "settled" },
    { state: "settled", result_available: true },
    { state: "settled", result_available: false, receipt: catalogReceiptFixture },
    { state: "uncertain", receipt: catalogReceiptFixture },
    { state: "settled", result_available: true, receipt: { ...catalogReceiptFixture, effect: "send" } },
  ]) {
    const { bridge, scope, host, inbox } = await catalogFixture();
    const pending = bridge.catalogStatus(scope, "lookup", catalogInput, "request-invalid-status-1");
    const sent = await waitFor(() => inbox.find((message) => message.op === "call"), "invalid status call");
    host.postMessage({ v: 2, op: "reply", id: sent.id, ok: true, data });
    await assert.rejects(pending);
    assert.equal(bridge.getState().status, "error");
  }
});

test("screen-route-params.v1: opt-in, route params and patchRoute params (CAD-2555)", async () => {
  // The receiver: advertised at ready, and only with records.
  const accepts = ["screen.v2", "screen-records.v1", "screen-route-params.v1"];
  const { inbox } = connect({ accepts });
  await waitFor(() => inbox[0], "the ready message");
  assert.deepEqual(inbox[0].accepts, accepts);
  assert.throws(() => connect({ accepts: ["screen.v2", "screen-route-params.v1"] }), /needs screen-records\.v1/);

  const options = {
    tag: "notes", records: true, surfaces: true, routeParams: true,
    calls: { "screen.route.patch": ["section", "view", "record_id"] },
    route: { sections: ["all", "open"], defaultSection: "all" },
  };
  assert.throws(() => createScreenBridge({ ...options, route: undefined }), /routeParams needs a records screen with a route/);
  assert.throws(() => createScreenBridge({ ...options, records: false }), /routeParams needs a records screen with a route/);
  const bridge = createScreenBridge(options);
  const { host, inbox: sent } = startBridge(bridge);
  await tick();
  assert.deepEqual(sent[0].accepts, ["screen.v2", "screen-surfaces.v1", "screen-records.v1", "screen-route-params.v1"]);
  host.postMessage({ v: 1, op: "surface", role: "primary", modal: false });
  host.postMessage(fullPush({
    actions: ["screen.route.patch"],
    route: { section: "open", view: "list", record_id: "pnl", segment_id: null, params: { from: "2026-07-01", to: "2026-09-30" } },
  }));
  await waitFor(() => bridge.getState().status === "ready", "ready transition");
  assert.deepEqual(bridge.getSnapshot().route.params, { from: "2026-07-01", to: "2026-09-30" });
  assert.throws(() => { bridge.getSnapshot().route.params.from = "x"; }, TypeError, "route params are frozen");

  // patchRoute sends params; a bad set is dropped before it is sent.
  const patches = () => sent.filter((m) => m.op === "call" && m.verb === "screen.route.patch");
  bridge.patchRoute({ params: { From: "2026-07-01" } });
  bridge.patchRoute({ params: { from: "" } });
  bridge.patchRoute({ params: ["x"] });
  await tick();
  assert.equal(patches().length, 0);
  bridge.patchRoute({ section: "open", params: { from: "2026-10-01" } });
  const msg = await waitFor(() => patches()[0], "route patch with params");
  assert.deepEqual(msg.args, { section: "open", params: { from: "2026-10-01" } });
  host.postMessage({ v: 2, op: "reply", id: msg.id, ok: true, data: {} });
  await tick();

  // A route push without params reads as `{}`; a malformed one is refused.
  host.postMessage(fullPush({ actions: ["screen.route.patch"], route: { section: "open", view: "list", record_id: null, segment_id: null } }));
  await waitFor(() => Object.keys(bridge.getSnapshot().route.params).length === 0, "params cleared");
  host.postMessage(fullPush({ actions: ["screen.route.patch"], route: { section: "open", view: "list", record_id: null, segment_id: null, params: { From: "x" } } }));
  await waitFor(() => bridge.getState().status === "error", "malformed params refused");
});

test("a bridge without routeParams never sees params and cannot send them (CAD-2555)", async () => {
  const bridge = createScreenBridge({
    tag: "notes", records: true, surfaces: true,
    calls: { "screen.route.patch": ["section", "view", "record_id"] },
    route: { sections: ["all", "open"], defaultSection: "all" },
  });
  const { host, inbox } = startBridge(bridge);
  await tick();
  assert.deepEqual(inbox[0].accepts, ["screen.v2", "screen-surfaces.v1", "screen-records.v1"]);
  host.postMessage({ v: 1, op: "surface", role: "primary", modal: false });
  host.postMessage(fullPush({ actions: ["screen.route.patch"] }));
  await waitFor(() => bridge.getState().status === "ready", "ready transition");
  assert.deepEqual(bridge.getSnapshot().route, { section: "open", view: "list", record_id: "rec_1", segment_id: null });
  bridge.patchRoute({ params: { from: "2026-07-01" } });
  await tick();
  assert.equal(inbox.filter((m) => m.verb === "screen.route.patch").length, 0);
  host.postMessage(fullPush({ actions: ["screen.route.patch"], route: { section: "open", view: "list", record_id: null, segment_id: null, params: { from: "2026-07-01" } } }));
  await waitFor(() => bridge.getState().status === "error", "an unrequested params key is refused");
});

test("mcp option auto-wires external MCP bridge helpers, singleFlight, read timeouts, and idempotency keys (CAD-3137)", async () => {
  assert.throws(
    () => createScreenBridge({ tag: "bookings", records: false, mcp: true }),
    /mcp needs a records screen without screen-actions/,
  );
  assert.throws(
    () => createScreenBridge({ tag: "bookings", records: true, mcp: true, calls: { "mcp.call": ["tool_name"] } }),
    /mcp verbs are configured by the mcp option/,
  );

  const bridge = createScreenBridge({
    tag: "bookings",
    records: true,
    surfaces: true,
    mcp: true,
    timeoutMs: 80,
  });
  assert.deepEqual(bridge.operations, [
    "mcp.connections.list",
    "mcp.connect",
    "mcp.call",
    "mcp.write",
  ]);

  const { host, inbox } = startBridge(bridge);
  await tick();
  host.postMessage({ v: 1, op: "surface", role: "primary", modal: false });
  host.postMessage(fullPush({
    tag: "bookings",
    installation: {
      install_id: "install-1",
      name: "bookings",
      title: "Bookings",
      version: "0.1.0",
      digest: "sha256:" + "b".repeat(64),
      summary: "Bookings app",
    },
    actions: ["mcp.connections.list", "mcp.connect", "mcp.call", "mcp.write"],
  }));
  await waitFor(() => bridge.getState().status === "ready", "ready transition");
  const scope = bridge.getSnapshot().scope;

  // Read timeout with keepAliveOnTimeout keeps the bridge alive
  await assert.rejects(
    () => bridge.mcpConnections(scope, { endpoint_url: "https://api.favcrm.io/mcp/oauth" }, { timeoutMs: 20 }),
    (err) => err?.status === 504 && err?.code === "timeout",
  );
  assert.equal(bridge.getState().status, "ready");

  // Single-flight blocks concurrent mcp.connect
  const firstConnect = bridge.mcpConnect(scope, { endpoint_url: "https://api.favcrm.io/mcp/oauth", name: "FavCRM" });
  await assert.rejects(
    () => bridge.mcpConnect(scope, { endpoint_url: "https://api.favcrm.io/mcp/oauth", name: "FavCRM" }),
    (err) => err?.status === 429 && err?.code === "conflict",
  );
  const connectReq = await waitFor(() => inbox.find((m) => m.op === "call" && m.verb === "mcp.connect"), "connect call");
  host.postMessage({ v: 2, op: "reply", id: connectReq.id, ok: false, refusal: { code: "owner_required", text: "Owner only" } });
  await assert.rejects(() => firstConnect, (err) => err?.status === 403);
  assert.equal(bridge.getState().status, "ready");

  // mcpWrite refuses optional read deadlines and auto-generates idempotency_key when omitted
  await assert.rejects(
    () => bridge.mcpWrite(scope, { connection_id: "conn_1", tool_name: "request_action" }, { keepAliveOnTimeout: true }),
    (err) => err?.status === 400 && err?.code === "invalid",
  );
  const writePromise = bridge.mcpWrite(scope, {
    connection_id: "conn_1",
    tool_name: "request_action",
    arguments: { toolName: "create_booking" },
  });
  const writeReq = await waitFor(() => inbox.find((m) => m.op === "call" && m.verb === "mcp.write"), "write call");
  assert.equal(typeof writeReq.args.idempotency_key, "string");
  assert.ok(writeReq.args.idempotency_key.length > 4);
  host.postMessage({ v: 2, op: "reply", id: writeReq.id, ok: true, data: { ok: true, status: "executed" } });
  const writeResult = await writePromise;
  assert.deepEqual(writeResult, { ok: true, status: "executed" });

  // Clean read call succeeds
  const readPromise = bridge.mcpCall(scope, {
    connection_id: "conn_1",
    tool_name: "execute_tool",
    arguments: { toolName: "list_bookings" },
  });
  const readReq = await waitFor(() => inbox.find((m) => m.op === "call" && m.verb === "mcp.call"), "read call");
  host.postMessage({ v: 2, op: "reply", id: readReq.id, ok: true, data: { ok: true, items: [] } });
  assert.deepEqual(await readPromise, { ok: true, items: [] });

  // mcpConnect rejects optional read deadlines
  await assert.rejects(
    () => bridge.mcpConnect(scope, { endpoint_url: "https://api.favcrm.io/mcp/oauth" }, { timeoutMs: 20 }),
    (err) => err?.status === 400 && err?.code === "invalid",
  );
  await assert.rejects(
    () => bridge.mcpConnect(scope, { endpoint_url: "https://api.favcrm.io/mcp/oauth" }, { keepAliveOnTimeout: true }),
    (err) => err?.status === 400 && err?.code === "invalid",
  );

  // Blank idempotency_key is replaced; explicit caller key is preserved
  const blankKeyWrite = bridge.mcpWrite(scope, {
    connection_id: "conn_1",
    tool_name: "request_action",
    idempotency_key: "   ",
    arguments: { toolName: "update_booking" },
  });
  const blankWriteReq = await waitFor(
    () => inbox.find((m) => m.op === "call" && m.verb === "mcp.write" && m.args.arguments?.toolName === "update_booking"),
    "blank key write call",
  );
  assert.ok(blankWriteReq.args.idempotency_key.startsWith("mcp-"));
  host.postMessage({ v: 2, op: "reply", id: blankWriteReq.id, ok: true, data: { ok: true } });
  await blankKeyWrite;

  const explicitKeyWrite = bridge.mcpWrite(scope, {
    connection_id: "conn_1",
    tool_name: "request_action",
    idempotency_key: "booking-explicit-001",
    arguments: { toolName: "cancel_booking" },
  });
  const explicitWriteReq = await waitFor(
    () => inbox.find((m) => m.op === "call" && m.verb === "mcp.write" && m.args.idempotency_key === "booking-explicit-001"),
    "explicit key write call",
  );
  host.postMessage({ v: 2, op: "reply", id: explicitWriteReq.id, ok: false, refusal: { code: "needs_review", text: "Tool definition changed" } });
  await assert.rejects(
    () => explicitKeyWrite,
    (err) => {
      const classified = classifyMcpRefusal(err);
      return err?.status === 409 && classified?.kind === "needs_review" && isNonFatalMcpRefusal(err);
    },
  );
  assert.equal(bridge.getState().status, "ready");

  // auth_expired (401) and scope_missing (403) stay non-fatal on MCP verbs
  assert.deepEqual(MCP_REFUSAL_KINDS, ["auth_expired", "needs_review", "scope_missing", "owner_required"]);
  const expiredRead = bridge.mcpCall(scope, {
    connection_id: "conn_1",
    tool_name: "execute_tool",
    arguments: { toolName: "get_booking" },
  });
  const expiredReq = await waitFor(
    () => inbox.find((m) => m.op === "call" && m.verb === "mcp.call" && m.args.arguments?.toolName === "get_booking"),
    "expired read call",
  );
  host.postMessage({ v: 2, op: "reply", id: expiredReq.id, ok: false, refusal: { code: "auth_expired", text: "Reconnect provider" } });
  await assert.rejects(
    () => expiredRead,
    (err) => err?.status === 401 && classifyMcpRefusal(err)?.kind === "auth_expired" && isNonFatalMcpRefusal(err),
  );
  assert.equal(bridge.getState().status, "ready");

  const listCountBefore = inbox.filter((m) => m.op === "call" && m.verb === "mcp.connections.list").length;
  const expiredList = bridge.mcpConnections(scope, { endpoint_url: "https://api.favcrm.io/mcp/oauth" });
  const expiredListReq = await waitFor(
    () => {
      const lists = inbox.filter((m) => m.op === "call" && m.verb === "mcp.connections.list");
      return lists.length > listCountBefore ? lists.at(-1) : undefined;
    },
    "expired connections list call",
  );
  host.postMessage({ v: 2, op: "reply", id: expiredListReq.id, ok: false, refusal: { code: "auth_expired", text: "Reconnect provider" } });
  await assert.rejects(
    () => expiredList,
    (err) => err?.status === 401 && classifyMcpRefusal(err)?.kind === "auth_expired",
  );
  assert.equal(bridge.getState().status, "ready");

  const scopeMissingRead = bridge.mcpCall(scope, {
    connection_id: "conn_1",
    tool_name: "execute_tool",
    arguments: { toolName: "list_events" },
  });
  const scopeMissingReq = await waitFor(
    () => inbox.find((m) => m.op === "call" && m.verb === "mcp.call" && m.args.arguments?.toolName === "list_events"),
    "scope missing read call",
  );
  host.postMessage({ v: 2, op: "reply", id: scopeMissingReq.id, ok: false, refusal: { code: "scope_missing", text: "Missing events:write" } });
  await assert.rejects(
    () => scopeMissingRead,
    (err) => err?.status === 403 && classifyMcpRefusal(err)?.kind === "scope_missing" && isNonFatalMcpRefusal(err),
  );
  assert.equal(bridge.getState().status, "ready");
});

test("mcp option disabled rejects all helpers and fatal host refusals still retire the bridge (CAD-3137)", async () => {
  const plainBridge = createScreenBridge({ tag: "bookings", records: true, surfaces: true, mcp: false });
  const { host: plainHost } = startBridge(plainBridge);
  await tick();
  plainHost.postMessage({ v: 1, op: "surface", role: "primary", modal: false });
  plainHost.postMessage(fullPush({
    tag: "bookings",
    installation: { install_id: "install-1", name: "bookings", title: "Bookings", version: "0.1.0", digest: "sha256:" + "b".repeat(64), summary: "Bookings app" },
    actions: ["records.list"],
  }));
  await waitFor(() => plainBridge.getState().status === "ready", "plain bridge ready");
  const plainScope = plainBridge.getSnapshot().scope;
  for (const fn of [
    () => plainBridge.mcpConnections(plainScope),
    () => plainBridge.mcpConnect(plainScope),
    () => plainBridge.mcpCall(plainScope, { connection_id: "conn_1", tool_name: "execute_tool" }),
    () => plainBridge.mcpWrite(plainScope, { connection_id: "conn_1", tool_name: "request_action" }),
  ]) {
    await assert.rejects(fn, (err) => err?.status === 400 && err?.code === "invalid");
  }

  // Host 401 unauthorized retires the bridge
  const unauthBridge = createScreenBridge({ tag: "bookings", records: true, surfaces: true, mcp: true });
  const { host: unauthHost, inbox: unauthInbox } = startBridge(unauthBridge);
  await tick();
  unauthHost.postMessage({ v: 1, op: "surface", role: "primary", modal: false });
  unauthHost.postMessage(fullPush({
    tag: "bookings",
    installation: { install_id: "install-1", name: "bookings", title: "Bookings", version: "0.1.0", digest: "sha256:" + "b".repeat(64), summary: "Bookings app" },
    actions: ["mcp.call"],
  }));
  await waitFor(() => unauthBridge.getState().status === "ready", "unauth bridge ready");
  const unauthCall = unauthBridge.mcpCall(unauthBridge.getSnapshot().scope, { connection_id: "conn_1", tool_name: "execute_tool" });
  const unauthReq = await waitFor(() => unauthInbox.find((m) => m.op === "call" && m.verb === "mcp.call"), "unauth call");
  unauthHost.postMessage({ v: 2, op: "reply", id: unauthReq.id, ok: false, refusal: { code: "unauthorized", text: "Session expired" } });
  await assert.rejects(() => unauthCall, (err) => err?.status === 401 && err?.code === "unauthorized" && classifyMcpRefusal(err) === null);
  assert.equal(unauthBridge.getState().status, "error");

  // Mount revocation retires the bridge even with keepAliveOnForbidden
  const revokedBridge = createScreenBridge({ tag: "bookings", records: true, surfaces: true, mcp: true });
  const { host: revokedHost, inbox: revokedInbox } = startBridge(revokedBridge);
  await tick();
  revokedHost.postMessage({ v: 1, op: "surface", role: "primary", modal: false });
  revokedHost.postMessage(fullPush({
    tag: "bookings",
    installation: { install_id: "install-1", name: "bookings", title: "Bookings", version: "0.1.0", digest: "sha256:" + "b".repeat(64), summary: "Bookings app" },
    actions: ["mcp.call"],
  }));
  await waitFor(() => revokedBridge.getState().status === "ready", "revoked bridge ready");
  const revokedCall = revokedBridge.mcpCall(revokedBridge.getSnapshot().scope, { connection_id: "conn_1", tool_name: "execute_tool" });
  const revokedReq = await waitFor(() => revokedInbox.find((m) => m.op === "call" && m.verb === "mcp.call"), "revoked call");
  revokedHost.postMessage({ v: 2, op: "reply", id: revokedReq.id, ok: false, refusal: { code: "forbidden", text: "This app's access is no longer available." } });
  await assert.rejects(() => revokedCall, (err) => err?.status === 403 && classifyMcpRefusal(err) === null);
  assert.equal(revokedBridge.getState().status, "error");
});
