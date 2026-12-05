import { createScreenVideoExport } from "../src/features/workspace-apps/screen/screenVideoExport";

const assert = {
  equal(actual: unknown, expected: unknown) {
    if (actual !== expected) throw new Error(`Expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
  },
  deepEqual(actual: unknown, expected: unknown) {
    if (JSON.stringify(actual) !== JSON.stringify(expected)) throw new Error(`Expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
  },
};

const snapshotKey = "a".repeat(64);
const projectKey = "vid_test";
const subject = "usr_test-owner";
const path = `users/${subject}/video-exports/${projectKey}/${snapshotKey}.mp4`;
const type = "cadence-video-export.v1";

// Minimal bounded ISO media container to test the transport, not codec output.
function fixture(): ArrayBuffer {
  const bytes = new ArrayBuffer(40);
  const view = new DataView(bytes);
  view.setUint32(0, 16); view.setUint32(4, 0x66747970); view.setUint32(8, 0x69736f6d);
  view.setUint32(16, 12); view.setUint32(20, 0x6d6f6f76);
  view.setUint32(28, 12); view.setUint32(32, 0x6d646174);
  return bytes;
}

async function main() {
  const original = globalThis.fetch;
  const bytes = fixture();
  const sha256 = Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)), byte => byte.toString(16).padStart(2, "0")).join("");
  let submitted = false;
  let fetches = 0;
  let replaceOnRead = false;
  let owner = true;
  let currentSubject = subject;
  let wikiRequests = 0;
  let allow = true;
  const submittedFiles: string[] = [];
  const controller = new AbortController();
  let reply: (value: unknown) => void = () => { throw new Error("Unexpected response"); };
  const frame = { postMessage(value: unknown) { reply(value); } } as Window;
  const send = createScreenVideoExport(controller.signal, () => allow, (payload, mime, name) => {
    assert.deepEqual(Array.from(new Uint8Array(payload)), Array.from(new Uint8Array(bytes)));
    assert.equal(mime, "video/mp4");
    submittedFiles.push(name);
  });
  function dispatch(op: string, extra: object = {}) {
    return new Promise<unknown>((resolve) => {
      reply = resolve;
      const data = { type, requestId: "qa-1", op, ...(op === "scope" ? {} : { projectKey, snapshotKey, owner: subject }), ...extra };
      assert.equal(send({ origin: "null", source: frame, data }, frame), true);
    });
  }
  globalThis.fetch = async (input, init) => {
    fetches++;
    const url = String(input);
    if (url === "/api/meta?operator=1") {
      return Response.json({ hosted: true, wiki: true, operator: owner, read_only: false,
        session: { user: { role: owner ? "operator" : "member", sub: currentSubject } } });
    }
    wikiRequests++;
    if (url === "/api/wiki/upload") {
      assert.equal(init?.method, "POST");
      const form = init?.body;
      if (!(form instanceof FormData)) throw new Error("Missing upload form");
      assert.equal(form.get("if_rev"), "none");
      assert.equal(form.get("path"), path);
      const file = form.get("file");
      if (!(file instanceof Blob)) throw new Error("Missing upload bytes");
      assert.deepEqual(Array.from(new Uint8Array(await file.arrayBuffer())), Array.from(new Uint8Array(bytes)));
      assert.equal(submitted, false);
      submitted = true;
      return Response.json({ path, sha256, size: bytes.byteLength, mime: "video/mp4", kind: "blob" });
    }
    assert.equal(url, `/api/wiki/file?${new URLSearchParams({ path })}`);
    if (!submitted) return new Response(null, { status: 404 });
    const actual = bytes.slice(0);
    if (replaceOnRead) new Uint8Array(actual)[39] ^= 1;
    return new Response(actual, { headers: { "content-length": String(actual.byteLength), "content-type": "video/mp4" } });
  };
  const result = { type: "cadence-video-export-result.v1", requestId: "qa-1" };
  const receipt = { path, sha256, size: bytes.byteLength, mime: "video/mp4" };
  try {
    assert.equal(send({ origin: "null", source: null, data: { type, requestId: "foreign", op: "lookup", projectKey, snapshotKey } }, frame), true);
    assert.equal(fetches, 0);
    allow = false;
    assert.deepEqual(await dispatch("lookup"), { ...result, ok: false, code: "denied" });
    assert.equal(fetches, 0);
    allow = true;
    assert.deepEqual(await dispatch("store", { bytes: new ArrayBuffer(40) }), { ...result, ok: false, code: "invalid" });
    assert.equal(fetches, 0);
    assert.deepEqual(await dispatch("scope"), { ...result, ok: true, owner: subject, receipt: null });
    assert.deepEqual(await dispatch("lookup"), { ...result, ok: true, owner: subject, receipt: null });
    assert.deepEqual(await dispatch("store", { bytes }), { ...result, ok: true, owner: subject, receipt });
    assert.deepEqual(await dispatch("lookup"), { ...result, ok: true, owner: subject, receipt });
    assert.deepEqual(await dispatch("download", { sha256 }), { ...result, ok: true, owner: subject, receipt });
    assert.deepEqual(submittedFiles, [`${projectKey}.mp4`]);
    replaceOnRead = true;
    assert.deepEqual(await dispatch("download", { sha256 }), { ...result, ok: false, code: "conflict" });
    currentSubject = "usr_second-owner";
    const before = wikiRequests;
    assert.deepEqual(await dispatch("scope"), { ...result, ok: true, owner: currentSubject, receipt: null });
    assert.deepEqual(await dispatch("store", { bytes }), { ...result, ok: false, code: "denied" });
    assert.deepEqual(await dispatch("download", { sha256 }), { ...result, ok: false, code: "denied" });
    assert.equal(wikiRequests, before);
    owner = false;
    assert.deepEqual(await dispatch("lookup"), { ...result, ok: false, code: "denied" });
    assert.equal(submittedFiles.length, 1);
  } finally {
    controller.abort();
    globalThis.fetch = original;
  }
}

void main();
