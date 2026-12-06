import { createScreenVideoEditor } from "../src/features/workspace-apps/screen/screenVideoEditor";
import { allowPrivateReads, resetPrivateSession } from "../src/lib/privateSession";
declare const process: { exitCode: number };

function assert(value: unknown, message: string): asserts value {
  if (!value) throw new Error(message);
}

async function main() {
  allowPrivateReads();
  const originalFetch = globalThis.fetch;
  const calls: string[] = [];
  const replies: { type: string; requestId: string; ok: boolean }[] = [];
  let notify: (() => void) | undefined;
  const frame = { postMessage: (message: typeof replies[number]) => { replies.push(message); notify?.(); } } as unknown as Window;
  const foreign = {} as Window;
  let current = true;
  let available = true;
  const selection: { href: string | null } = { href: null };
  let status = 204;
  const controller = new AbortController();
  const handler = createScreenVideoEditor({ installId: "inst-1", signal: controller.signal, current: () => current, available: () => available, show: value => { selection.href = value; } });
  const requestId = "e9884889-1ad0-4e46-8fd4-8c8b90244633";
  const message = (projectId: unknown, source: Window = frame, origin = "null") => ({
    source, origin, data: { type: "cadence-video-editor.v1", requestId, projectId },
  }) as MessageEvent;
  const result = async (event: MessageEvent) => {
    const done = new Promise<void>(resolve => { notify = resolve; });
    handler(event, frame);
    await done;
    notify = undefined;
    return replies[replies.length - 1];
  };
  try {
    globalThis.fetch = (async input => { calls.push(String(input)); return new Response(null, { status }); }) as typeof fetch;
    assert((await result(message(null))).ok && selection.href === null, "probe admits without opening a link");
    assert(calls[0] === "/api/apps/inst-1/editor", "probe uses the host-owned installation path");
    assert((await result(message("record_1"))).ok && String(selection.href) === "/api/apps/inst-1/editor/record_1", "selection produces a host-owned project link");
    assert(replies[1].requestId === requestId && replies[1].type === "cadence-video-editor-result.v1", "response correlates without exposing a URL");
    const before = calls.length;
    handler(message("record_2", foreign), frame);
    handler(message("record_2", frame, "https://foreign.example"), frame);
    handler(message("../other"), frame);
    assert(calls.length === before && String(selection.href) === "/api/apps/inst-1/editor/record_1", "foreign and malformed requests cannot change the selection");
    available = false;
    assert(!(await result(message("record_2"))).ok && selection.href === null && calls.length === before, "wrong scope refuses without a private request");
    available = true;
    status = 503;
    assert(!(await result(message("record_2"))).ok && selection.href === null, "unavailable editor stays hidden");
    current = false;
    handler(message("record_2"), frame);
    assert(calls.length === before + 1 && selection.href === null, "retired frames cannot request a link");
  } finally {
    controller.abort();
    resetPrivateSession();
    globalThis.fetch = originalFetch;
  }
}

void main().catch(error => { console.error(error); process.exitCode = 1; });
