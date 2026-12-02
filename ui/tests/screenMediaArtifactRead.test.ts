import {
  MEDIA_ARTIFACT_MAX_BYTES,
  RECORD_CALL_VERBS,
  RECORD_SLOT_VERBS,
  parseChild,
  type RecordCallVerb,
  type ScreenPush,
} from "../src/features/workspace-apps/screen/screenProtocol";
import { ScreenChannel, parseMount, type MountReceipt } from "../src/features/workspace-apps/screen/screenLifecycle";
import { readOnlyReceipt } from "../src/features/workspace-apps/screen/screenReadOnly";
import { recordServices } from "../src/features/workspace-apps/screen/screenServices";

const assert = {
  equal(actual: unknown, expected: unknown, why: string): void {
    if (actual !== expected) throw new Error(`${why}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
  },
  ok(value: unknown, why: string): void {
    if (!value) throw new Error(why);
  },
};

async function sha256Hex(bytes: Uint8Array): Promise<string> {
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  const digest = await crypto.subtle.digest("SHA-256", copy);
  return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join("");
}

const token = "a".repeat(64);
const digest = `sha256:${"d".repeat(64)}`;
const sampleBytes = new Uint8Array([0x00, 0x00, 0x00, 0x18, 0x66, 0x74, 0x79, 0x70]);

const receipt: MountReceipt = {
  mount: `/api/app-screen/${"b".repeat(64)}`,
  bridge_nonce: "c".repeat(64),
  generation: 1,
  tag: "app",
  action_token: token,
  tools: [],
  host_contract: "screen-records.v1",
  operations: ["media.artifact.read", "records.list"],
  navigation: null,
  install_id: "inst-video",
  context_id: "ctx-1",
  digest,
  display_scope_key: "e".repeat(64),
  display_session_key: "f".repeat(64),
  remote_images: [],
};

const projection: ScreenPush = {
  v: 1,
  op: "screen",
  install_id: "inst-video",
  digest,
  tag: "app",
  context_id: "ctx-1",
  installation: { install_id: "inst-video", digest, title: "Video Studio", name: "video-studio", version: "0.2.2", summary: "" },
  contexts: [{ id: "ctx-1", label: "context" }],
  runs: [],
  outbox: [],
  now: 1,
  publish_intents: { status: "loading", withheld: 0, rows: [] },
};

type SentReply = {
  value: { id?: string; ok?: boolean; data?: unknown; refusal?: { code?: string; text?: string } };
  transfer: unknown[] | undefined;
};

class Port {
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onmessageerror: (() => void) | null = null;
  closed = false;
  sent: SentReply[] = [];
  screens: { actions?: string[] }[] = [];
  private waiters = new Map<string, { resolve: (reply: SentReply) => void; reject: (err: Error) => void }>();

  start(): void {}
  close(): void {
    this.closed = true;
    for (const waiter of this.waiters.values()) waiter.reject(new Error("Frame closed before reply"));
    this.waiters.clear();
  }
  postMessage(value: unknown, transfer?: unknown[]): void {
    if (!value || typeof value !== "object" || !("v" in value) || !("op" in value)) return;
    if (value.v === 2 && value.op === "screen") {
      this.screens.push(value as { actions?: string[] });
      return;
    }
    if (value.v !== 2 || value.op !== "reply" || !("id" in value) || typeof value.id !== "string") return;
    const entry: SentReply = { value: value as SentReply["value"], transfer };
    this.sent.push(entry);
    const waiter = this.waiters.get(value.id);
    if (waiter) {
      this.waiters.delete(value.id);
      waiter.resolve(entry);
    }
  }
  receive(value: unknown): void {
    this.onmessage?.({ data: value });
  }
  reply(id: string): Promise<SentReply> {
    const found = this.sent.find((entry) => entry.value.id === id);
    if (found) return Promise.resolve(found);
    if (this.closed) return Promise.reject(new Error("Frame closed before reply"));
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.waiters.delete(id);
        reject(new Error(`Timed out waiting for bridge reply ${id}`));
      }, 3000);
      this.waiters.set(id, {
        resolve: (entry) => {
          clearTimeout(timer);
          resolve(entry);
        },
        reject: (err) => {
          clearTimeout(timer);
          reject(err);
        },
      });
    });
  }
}

async function main(): Promise<void> {
  const sampleSha = await sha256Hex(sampleBytes);
  const sampleRef = `med_clip123.${sampleSha}`;
  assert.ok((RECORD_CALL_VERBS as readonly string[]).includes("media.artifact.read"), "media.artifact.read is in RECORD_CALL_VERBS");
  assert.equal((RECORD_SLOT_VERBS as readonly string[]).includes("media.artifact.read"), false, "media.artifact.read is not a slot");
  assert.equal(MEDIA_ARTIFACT_MAX_BYTES, 50 * 1024 * 1024, "MEDIA_ARTIFACT_MAX_BYTES is 50 MiB");

  const parsed = parseMount(receipt, "app");
  if (!parsed) throw new Error("expected receipt to mount");
  const readOnly = readOnlyReceipt(parsed);
  assert.ok(readOnly.operations?.includes("media.artifact.read"), "readOnlyReceipt retains media.artifact.read");

  const savedFetch = globalThis.fetch;
  let nextResponse: () => Response = () =>
    new Response(sampleBytes, {
      status: 200,
      headers: {
        "content-type": "video/mp4; charset=binary",
        "x-media-artifact-sha256": sampleSha,
      },
    });
  const requests: { url: string; body: { action_token?: string; media_ref?: string } }[] = [];

  globalThis.fetch = (async (url: RequestInfo | URL, init?: RequestInit) => {
    requests.push({ url: String(url), body: JSON.parse(String(init?.body ?? "{}")) });
    return nextResponse();
  }) as typeof fetch;

  try {
    const mount = (grant: MountReceipt) => {
      let current = true;
      const source = {} as Window;
      const services = recordServices(grant, "media-artifact-read-test", {
        current: () => current,
        refused: () => {
          current = false;
        },
        command: () => {},
      });
      const port = new Port();
      const channel = new ScreenChannel(source, grant, projection, () => {}, () => {}, () => {}, async () => null, {
        call: (verb, args, ui) => services.call(verb as RecordCallVerb, args, ui),
        planner: async () => ({ code: "forbidden", text: "not a slot" }),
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
      return { port, services };
    };

    // 1. Valid transfer via Transferable ArrayBuffer
    const { port } = mount(readOnly);
    port.receive({ v: 2, op: "call", id: "ok1", verb: "media.artifact.read", args: { media_ref: sampleRef } });
    const okReply = await port.reply("ok1");
    assert.equal(okReply.value.ok, true, "valid media.artifact.read succeeds");
    const okData = okReply.value.data as { bytes: ArrayBuffer; mime_type: string; sha256: string };
    assert.ok(okData.bytes instanceof ArrayBuffer, "reply transfers ArrayBuffer");
    assert.equal(okData.bytes.byteLength, sampleBytes.byteLength, "transferred byte length matches");
    assert.equal(okData.mime_type, "video/mp4", "mime_type normalized");
    assert.equal(okData.sha256, sampleSha, "sha256 matches");
    assert.ok(Array.isArray(okReply.transfer) && okReply.transfer[0] === okData.bytes, "ArrayBuffer included in Transferable list");
    assert.equal(requests[0]?.url, "/api/app-screen-services/media-artifact/download", "uses dedicated download route");
    assert.equal(requests[0]?.body.media_ref, sampleRef, "forwards media_ref");

    // 2. Ungranted mount closes port without fetching
    const beforeUngranted = requests.length;
    assert.equal(
      parseChild({ v: 2, op: "call", id: "x", verb: "media.artifact.read", args: { media_ref: sampleRef } }, ["records.list"], false),
      null,
      "parseChild refuses undeclared media.artifact.read",
    );
    const { port: ungranted } = mount({ ...readOnly, operations: ["records.list"] });
    ungranted.receive({ v: 2, op: "call", id: "deny1", verb: "media.artifact.read", args: { media_ref: sampleRef } });
    assert.equal(ungranted.closed, true, "undeclared media.artifact.read closes frame");
    assert.equal(requests.length, beforeUngranted, "no fetch on undeclared call");

    // 3. Malformed media_ref fails closed before fetching
    const beforeMalformed = requests.length;
    port.receive({ v: 2, op: "call", id: "badref", verb: "media.artifact.read", args: { media_ref: "../etc/passwd" } });
    const badRefReply = await port.reply("badref");
    assert.equal(badRefReply.value.ok, false, "malformed ref fails");
    assert.equal(badRefReply.value.refusal?.code, "validation_failed", "malformed ref returns validation_failed");
    assert.equal(requests.length, beforeMalformed, "malformed ref skips fetch");

    // 4. Disallowed MIME fails closed
    nextResponse = () =>
      new Response(sampleBytes, {
        status: 200,
        headers: { "content-type": "text/html", "x-media-artifact-sha256": sampleSha },
      });
    port.receive({ v: 2, op: "call", id: "badmime", verb: "media.artifact.read", args: { media_ref: sampleRef } });
    const badMimeReply = await port.reply("badmime");
    assert.equal(badMimeReply.value.ok, false, "disallowed mime fails");
    assert.equal(badMimeReply.value.refusal?.code, "media_unavailable", "disallowed mime returns media_unavailable");

    // 5. Empty body fails closed as too_large / invalid size
    nextResponse = () =>
      new Response(new Uint8Array(0), {
        status: 200,
        headers: { "content-type": "video/mp4", "x-media-artifact-sha256": sampleSha },
      });
    port.receive({ v: 2, op: "call", id: "empty", verb: "media.artifact.read", args: { media_ref: sampleRef } });
    const emptyReply = await port.reply("empty");
    assert.equal(emptyReply.value.ok, false, "empty body fails");
    assert.equal(emptyReply.value.refusal?.code, "too_large", "empty body rejected");

    // 6. Digest mismatch fails closed as media_corrupt
    nextResponse = () =>
      new Response(new Uint8Array([1, 2, 3, 4]), {
        status: 200,
        headers: { "content-type": "video/mp4", "x-media-artifact-sha256": sampleSha },
      });
    port.receive({ v: 2, op: "call", id: "corrupt", verb: "media.artifact.read", args: { media_ref: sampleRef } });
    const corruptReply = await port.reply("corrupt");
    assert.equal(corruptReply.value.ok, false, "digest mismatch fails");
    assert.equal(corruptReply.value.refusal?.code, "media_corrupt", "digest mismatch returns media_corrupt");

    // 7. Missing crypto.subtle fails closed as media_unavailable
    nextResponse = () =>
      new Response(sampleBytes, {
        status: 200,
        headers: { "content-type": "video/mp4", "x-media-artifact-sha256": sampleSha },
      });
    const savedCryptoDescriptor = Object.getOwnPropertyDescriptor(globalThis, "crypto");
    Object.defineProperty(globalThis, "crypto", { value: {}, configurable: true, writable: true });
    try {
      port.receive({ v: 2, op: "call", id: "nocrypto", verb: "media.artifact.read", args: { media_ref: sampleRef } });
      const noCryptoReply = await port.reply("nocrypto");
      assert.equal(noCryptoReply.value.ok, false, "missing WebCrypto fails closed");
      assert.equal(noCryptoReply.value.refusal?.code, "media_unavailable", "missing WebCrypto returns media_unavailable");
    } finally {
      if (savedCryptoDescriptor) {
        Object.defineProperty(globalThis, "crypto", savedCryptoDescriptor);
      } else {
        delete (globalThis as { crypto?: unknown }).crypto;
      }
    }
  } finally {
    globalThis.fetch = savedFetch;
  }
}

void main();
