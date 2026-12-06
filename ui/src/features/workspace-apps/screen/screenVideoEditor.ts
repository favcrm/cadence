import { privateFetch, withPrivateOperation } from "../../../lib/privateSession";
import { sessionHeaders } from "../../../lib/sessionKey";

const ID = /^[A-Za-z0-9_-]{1,128}$/;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/** A frame can nominate a record, never a URL or an editor credential. */
export function createScreenVideoEditor(options: {
  installId: string;
  signal: AbortSignal;
  current: () => boolean;
  available: () => boolean;
  show: (href: string | null) => void;
}) {
  let sequence = 0;
  return (event: MessageEvent, frame: Window | null): boolean => {
    const data: unknown = event.data;
    if (!data || typeof data !== "object" || (data as Record<string, unknown>).type !== "cadence-video-editor.v1") return false;
    if (!frame || event.source !== frame || event.origin !== "null" || !options.current()) return true;
    const request = data as Record<string, unknown>;
    if (Object.keys(request).sort().join(",") !== "projectId,requestId,type" ||
        typeof request.requestId !== "string" || !UUID.test(request.requestId) ||
        !(request.projectId === null || typeof request.projectId === "string" && ID.test(request.projectId))) return true;
    const requestId = request.requestId;
    const projectId = request.projectId as string | null;
    const currentSequence = ++sequence;
    options.show(null);
    const current = () => options.current() && currentSequence === sequence && !options.signal.aborted;
    const reply = (ok: boolean) => {
      if (current()) frame.postMessage({ type: "cadence-video-editor-result.v1", requestId, ok }, "*");
    };
    if (!options.available() || !ID.test(options.installId)) { reply(false); return true; }
    void withPrivateOperation(async operation => {
      const response = await privateFetch(`/api/apps/${encodeURIComponent(options.installId)}/editor`, {
        method: "GET", credentials: "same-origin", cache: "no-store", redirect: "error", headers: sessionHeaders(),
      }, operation);
      operation.assertCurrent();
      if (!current() || !options.available()) return;
      const ok = response.status === 204;
      if (ok && projectId !== null) options.show(`/api/apps/${encodeURIComponent(options.installId)}/editor/${encodeURIComponent(projectId)}`);
      reply(ok);
    }, options.signal).catch(() => reply(false));
    return true;
  };
}
