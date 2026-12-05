import { notifyPrivateSessionRequired, withPrivateOperation, type PrivateOperation } from "../../../lib/privateSession";
import { sessionHeaders } from "../../../lib/sessionKey";

const MESSAGE = "cadence-video-export.v1";
const RESULT = "cadence-video-export-result.v1";
const MAX_BYTES = 15 * 1024 * 1024; // Existing hosted Wiki binary upload limit.
const ID = /^[a-zA-Z0-9._-]{1,128}$/u;
const PROJECT = /^[a-z0-9_-]{3,64}$/u;
const SHA = /^[a-f0-9]{64}$/u;
const SUBJECT = /^usr_[a-zA-Z0-9-]{1,64}$/u;
const MIME = "video/mp4";

type Common = { projectKey: string; snapshotKey: string; owner: string };
type Request = { op: "scope" } | (Common & (
  | { op: "lookup" }
  | { op: "store"; bytes: ArrayBuffer }
  | { op: "download"; sha256: string }
));
type Receipt = { path: string; sha256: string; size: number; mime: typeof MIME };
type ErrorCode = "denied" | "invalid" | "busy" | "unavailable" | "conflict";

class ExportFailure extends Error {
  constructor(readonly code: ErrorCode) { super(code); }
}

const object = (value: unknown): Record<string, unknown> | null =>
  value && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : null;

function parse(data: Record<string, unknown>): Request | null {
  const { requestId, projectKey, snapshotKey, owner, op } = data;
  if (typeof requestId !== "string" || !ID.test(requestId)) return null;
  const fields = Object.keys(data).length;
  if (op === "scope" && fields === 3) return { op };
  if (
    typeof projectKey !== "string" || !PROJECT.test(projectKey) ||
    typeof snapshotKey !== "string" || !SHA.test(snapshotKey) ||
    typeof owner !== "string" || !SUBJECT.test(owner)
  ) return null;
  const common = { projectKey, snapshotKey, owner };
  if (op === "lookup" && fields === 6) return { ...common, op };
  if (op === "store" && fields === 7 && data.bytes instanceof ArrayBuffer && isMp4(data.bytes)) {
    return { ...common, op, bytes: data.bytes };
  }
  if (op === "download" && fields === 7 && typeof data.sha256 === "string" && SHA.test(data.sha256)) {
    return { ...common, op, sha256: data.sha256 };
  }
  return null;
}

/** The encoder emits a bounded, non-fragmented MP4 with standard 32-bit boxes. */
function isMp4(bytes: ArrayBuffer): boolean {
  if (bytes.byteLength < 32 || bytes.byteLength > MAX_BYTES) return false;
  const data = new DataView(bytes);
  let moov = false;
  let mdat = false;
  let end = 0;
  while (end + 8 <= data.byteLength) {
    const size = data.getUint32(end);
    const type = data.getUint32(end + 4);
    if (size < 8 || end + size > data.byteLength) return false;
    if (end === 0 && (type !== 0x66747970 || size < 16)) return false; // ftyp
    if (type === 0x6d6f6f76 && size > 8) moov = true;
    if (type === 0x6d646174 && size > 8) mdat = true;
    end += size;
  }
  return moov && mdat && end === data.byteLength;
}

async function sha256(bytes: ArrayBuffer): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", bytes);
  return Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, "0")).join("");
}

async function verifiedOwner(operation: PrivateOperation): Promise<string> {
  const response = await operation.fetch("/api/meta?operator=1", {
    headers: sessionHeaders(), cache: "no-store", credentials: "same-origin",
  });
  const payload: unknown = await response.json().catch(() => null);
  operation.assertCurrent();
  notifyPrivateSessionRequired(response.status, payload, operation);
  const meta = object(payload);
  const user = object(object(meta?.session)?.user);
  if (
    !response.ok || meta?.hosted !== true || meta.wiki !== true || meta.operator !== true ||
    meta.read_only !== false || user?.role !== "operator" ||
    typeof user.sub !== "string" || !SUBJECT.test(user.sub)
  ) throw new ExportFailure(response.ok || response.status === 401 || response.status === 403 ? "denied" : "unavailable");
  return user.sub;
}

async function fetchPrivateMp4(path: string, operation: PrivateOperation): Promise<ArrayBuffer | null> {
  const response = await operation.fetch(`/api/wiki/file?${new URLSearchParams({ path })}`, {
    headers: sessionHeaders(), cache: "no-store", credentials: "same-origin",
  });
  if (response.status === 404) { await response.body?.cancel(); return null; }
  if (response.status === 401) {
    notifyPrivateSessionRequired(response.status, await response.json().catch(() => null), operation);
    throw new ExportFailure("denied");
  }
  const length = Number(response.headers.get("Content-Length"));
  if (!response.ok || response.headers.get("Content-Type")?.split(";", 1)[0] !== MIME ||
    !Number.isSafeInteger(length) || length < 32 || length > MAX_BYTES || !response.body) {
    await response.body?.cancel();
    throw new ExportFailure(response.status === 403 ? "denied" : "unavailable");
  }
  const bytes = new ArrayBuffer(length);
  const target = new Uint8Array(bytes);
  const reader = response.body.getReader();
  let offset = 0;
  try {
    while (true) {
      const chunk = await reader.read();
      if (chunk.done) break;
      if (chunk.value.byteLength > length - offset) throw new ExportFailure("unavailable");
      target.set(chunk.value, offset);
      offset += chunk.value.byteLength;
    }
  } finally {
    if (offset !== length) await reader.cancel().catch(() => undefined);
    reader.releaseLock();
  }
  if (offset !== length || !isMp4(bytes)) throw new ExportFailure("unavailable");
  return bytes;
}

async function storePrivateMp4(path: string, bytes: ArrayBuffer, operation: PrivateOperation, allow: () => boolean): Promise<Receipt> {
  const digest = await sha256(bytes);
  operation.assertCurrent();
  if (!allow()) throw new ExportFailure("denied");
  const body = new FormData();
  body.append("path", path);
  body.append("if_rev", "none");
  body.append("file", new Blob([bytes], { type: MIME }), "video.mp4");
  const response = await operation.fetch("/api/wiki/upload", {
    method: "POST", headers: { "X-Cadence-Board": "1", ...sessionHeaders() },
    credentials: "same-origin", cache: "no-store", body,
  });
  const payload: unknown = await response.json().catch(() => null);
  operation.assertCurrent();
  notifyPrivateSessionRequired(response.status, payload, operation);
  const receipt = object(payload);
  if (response.status === 409) throw new ExportFailure("conflict");
  if (response.status === 401 || response.status === 403) throw new ExportFailure("denied");
  if (!response.ok || receipt?.kind !== "blob" || receipt.path !== path || receipt.sha256 !== digest ||
    receipt.size !== bytes.byteLength || receipt.mime !== MIME) throw new ExportFailure("unavailable");
  return { path, sha256: digest, size: bytes.byteLength, mime: MIME };
}

type Source = Pick<Window, "postMessage">;

/** One in-flight transfer per mounted screen. Scope, owner and expected file
 *  path are host-derived; the iframe only names its project and snapshot. */
export function createScreenVideoExport(signal: AbortSignal, allow: () => boolean,
  save: (bytes: ArrayBuffer, mimeType: string, filename: string) => void) {
  let active = false;
  return (event: Pick<MessageEvent, "data" | "source" | "origin">, frame: Window | null): boolean => {
    const data = object(event.data);
    if (data?.type !== MESSAGE) return false;
    if (!frame || event.source !== frame || event.origin !== "null" || signal.aborted) return true;
    const source: Source = frame;
    const requestId = typeof data.requestId === "string" && ID.test(data.requestId) ? data.requestId : null;
    if (!requestId) return true;
    const answer = (value: object) => {
      if (!signal.aborted) source.postMessage({ type: RESULT, requestId, ...value }, "*");
    };
    if (!allow()) { answer({ ok: false, code: "denied" }); return true; }
    const request = parse(data);
    if (!request) { answer({ ok: false, code: "invalid" }); return true; }
    if (active) { answer({ ok: false, code: "busy" }); return true; }
    active = true;
    void withPrivateOperation(async operation => {
      const subject = await verifiedOwner(operation);
      if (!allow()) throw new ExportFailure("denied");
      if (request.op === "scope") return { owner: subject, receipt: null };
      if (request.owner !== subject) throw new ExportFailure("denied");
      const path = `users/${subject}/video-exports/${request.projectKey}/${request.snapshotKey}.mp4`;
      if (path.length > 200) throw new ExportFailure("invalid");
      const result = request.op === "store" ? await storePrivateMp4(path, request.bytes, operation, allow) : await (async () => {
        const bytes = await fetchPrivateMp4(path, operation);
        if (bytes === null) {
          if (request.op === "lookup") return null;
          throw new ExportFailure("unavailable");
        }
        const digest = await sha256(bytes);
        if (request.op === "download" && digest !== request.sha256) throw new ExportFailure("conflict");
        if (request.op === "download") {
          if (!allow() || await verifiedOwner(operation) !== subject || !allow()) throw new ExportFailure("denied");
          save(bytes, MIME, `${request.projectKey}.mp4`);
        }
        return { path, sha256: digest, size: bytes.byteLength, mime: MIME };
      })();
      if (request.op !== "download" && (!allow() || await verifiedOwner(operation) !== subject || !allow())) {
        throw new ExportFailure("denied");
      }
      return { owner: subject, receipt: result };
    }, signal).then(result => {
      active = false;
      if (allow()) answer({ ok: true, ...result });
    }).catch(error => {
      active = false;
      if (allow()) answer({ ok: false, code: error instanceof ExportFailure ? error.code : "unavailable" });
    });
    return true;
  };
}
