/** Verify decoupled image upload + non-vision warning & instant unlock on model switch. */
declare function require<T = unknown>(name: string): T;
declare const process: { exitCode?: number };

import type * as ReactModule from "react";
import type { Root } from "react-dom/client";
import type * as AssistantComposerModule from "../src/features/app-shell/chat/AssistantComposer";
import type * as ComposerStoreModule from "../src/features/app-shell/chat/composerStore";
import type * as PrivateSessionModule from "../src/lib/privateSession";
import type * as LocaleModule from "../src/lib/locale";
import type { MasterModels } from "../src/lib/types";

function assert(value: unknown, why: string): asserts value {
  if (!value) throw new Error(why);
}

async function main(): Promise<void> {
  const { Window } = require<{ Window: new (options: { url: string }) => Record<string, any> }>("happy-dom");
  const win = new Window({ url: "http://localhost/" });
  for (const name of [
    "window",
    "document",
    "Node",
    "Element",
    "HTMLElement",
    "HTMLButtonElement",
    "HTMLInputElement",
    "HTMLTextAreaElement",
    "SVGElement",
    "navigator",
    "MutationObserver",
    "ResizeObserver",
    "Event",
    "MouseEvent",
    "KeyboardEvent",
    "File",
    "FormData",
    "location",
    "history",
    "sessionStorage",
    "localStorage",
  ]) {
    Object.defineProperty(globalThis, name, {
      value: name === "window" ? win : win[name],
      configurable: true,
      writable: true,
    });
  }
  for (const name of ["addEventListener", "removeEventListener"]) {
    Object.defineProperty(globalThis, name, { value: win[name].bind(win), configurable: true });
  }
  Object.defineProperty(globalThis, "requestAnimationFrame", {
    value: (cb: (time: number) => void) => setTimeout(() => cb(Date.now()), 0),
    configurable: true,
  });
  Object.defineProperty(globalThis, "cancelAnimationFrame", {
    value: (id: ReturnType<typeof setTimeout>) => clearTimeout(id),
    configurable: true,
  });
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true, configurable: true });

  class MockUploadRequest {
    status = 0;
    statusText = "";
    responseText = "";
    onload: (() => void) | null = null;
    onerror: (() => void) | null = null;
    onabort: (() => void) | null = null;
    open(): void {}
    setRequestHeader(): void {}
    send(): void {
      setTimeout(() => {
        this.status = 200;
        this.responseText = JSON.stringify({
          id: "chf-11111111111111111111111111111111",
          name: "photo.jpg",
          size: 4,
          mime: "image/jpeg",
          sha256: "a".repeat(64),
          conversation: "conv-test",
          created: 1,
        });
        this.onload?.();
      }, 0);
    }
    abort(): void {
      this.onabort?.();
    }
  }
  Object.defineProperty(globalThis, "XMLHttpRequest", {
    value: MockUploadRequest,
    configurable: true,
    writable: true,
  });

  let serverModels: MasterModels = {
    current: { model: "qwen/qwen4-35b-a3b", effort: "low" },
    models: [
      {
        id: "qwen/qwen4-35b-a3b",
        label: "Qwen: Qwen4 35B A3B",
        is_default: true,
        efforts: ["low"],
        default_effort: "low",
        supports_images: false,
        max_images: null,
      },
      {
        id: "deepseek/deepseek-v4.1-flash-1017",
        label: "DeepSeek V4.1 Flash",
        is_default: false,
        efforts: [],
        default_effort: null,
        supports_images: true,
        max_images: 4,
      },
    ],
    efforts: ["low"],
  };

  Object.defineProperty(globalThis, "fetch", {
    value: async (input: string | URL) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url.includes("/api/master/models")) {
        return new Response(JSON.stringify(serverModels), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }
      if (url.includes("/api/master/command")) {
        serverModels = {
          ...serverModels,
          current: { model: "deepseek/deepseek-v4.1-flash-1017", effort: null },
          efforts: [],
        };
        return new Response(JSON.stringify({ ok: true, result: "Switched." }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }
      return new Response(JSON.stringify({}), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    },
    configurable: true,
    writable: true,
  });

  const loader = require<{ prototype: { require: (this: unknown, id: string) => unknown } }>("module");
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    return originalRequire.call(this, id);
  };

  const React = require<typeof ReactModule>("react");
  const { createRoot } = require<{ createRoot: (host: Element) => Root }>("react-dom/client");
  const AssistantComposer = require<typeof AssistantComposerModule>(
    "../src/features/app-shell/chat/AssistantComposer",
  ).default;
  const { addFiles, setComposerDraft } = require<typeof ComposerStoreModule>(
    "../src/features/app-shell/chat/composerStore",
  );
  const { allowPrivateReads } = require<typeof PrivateSessionModule>("../src/lib/privateSession");
  allowPrivateReads();
  const { LocaleProvider } = require<typeof LocaleModule>("../src/lib/locale");

  const host = win.document.createElement("div") as Element;
  win.document.body.appendChild(host);
  const root = createRoot(host);
  const flush = async () => {
    await React.act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });
  };

  const scopeKey = "vision-switch-test";
  setComposerDraft(scopeKey, "What is in this photo?");

  const sends: Array<{ body: string; attachmentIds: string[] }> = [];
  const masterBase = {
    alias: "master" as const,
    provider: "cadence",
    endpoint_kind: "durable_object",
    live: true,
    identity: { name: "Assistant", tone: null, look: "robot" as const, revision: "1" },
  };

  const renderWithModel = async (model: string) => {
    await React.act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(AssistantComposer, {
            density: "full",
            block: null,
            storeKey: scopeKey,
            attach: true,
            allowEmptyWithAttachments: true,
            onSend: async (payload) => {
              sends.push({
                body: payload.body,
                attachmentIds: (payload.attachments ?? []).map((a) => a.id),
              });
            },
            modelPicker: {
              master: {
                ...masterBase,
                model,
                model_label: model,
                effort: null,
                commands: ["model"],
              },
              readOnly: false,
              canPickModel: true,
              canPickEffort: false,
              onRefreshState: () => undefined,
            },
          }),
        ),
      );
    });
    await flush();
  };

  await renderWithModel("qwen/qwen4-35b-a3b");

  // Upload an image while on a text-only model: upload succeeds and stages cleanly.
  await React.act(async () => {
    addFiles(scopeKey, [new win.File([new Uint8Array([0xff, 0xd8, 0xff, 0xd9])], "photo.jpg", { type: "image/jpeg" })]);
  });
  await flush();

  const readyChip = host.querySelector('[data-attach-status="ready"]');
  assert(readyChip !== null, "image upload finishes and stays ready on a non-vision model");
  const warn = host.querySelector("[data-composer-vision-warn]");
  assert(
    warn?.textContent?.includes("This model doesn't support images"),
    "inline non-vision warning appears below staged photo",
  );
  const sendBtn = host.querySelector("button[type='submit']") as HTMLButtonElement | null;
  assert(sendBtn?.disabled === true, "send is blocked while on a non-vision model");

  // Click "Switch model" -> opens the model picker directly without re-uploading.
  const switchBtn = host.querySelector(".app-chat-vision-switch") as HTMLButtonElement | null;
  assert(switchBtn !== null, "Switch model button is rendered");
  await React.act(async () => {
    switchBtn.click();
  });
  await flush();

  const visionOption = (
    Array.from(win.document.body.querySelectorAll(".composer-pop-item")) as HTMLButtonElement[]
  ).find((el) => el.textContent?.includes("deepseek/deepseek-v4.1-flash-1017"));
  assert(visionOption !== undefined, "model picker opens with vision option");
  await React.act(async () => {
    visionOption.click();
  });
  await flush();
  await renderWithModel("deepseek/deepseek-v4.1-flash-1017");

  assert(
    host.querySelector("[data-composer-vision-warn]") === null,
    "non-vision warning disappears after switching to a vision model",
  );
  assert(
    host.querySelector('[data-attach-status="ready"]') !== null,
    "uploaded photo remains staged across model switch without re-uploading",
  );
  assert(
    (host.querySelector("button[type='submit']") as HTMLButtonElement | null)?.disabled === false,
    "send button unlocks immediately after switching to a vision model",
  );

  await React.act(async () => {
    (host.querySelector("button[type='submit']") as HTMLButtonElement).click();
  });
  await flush();
  assert(
    sends.length === 1 && sends[0]?.attachmentIds[0] === "chf-11111111111111111111111111111111",
    "send delivers the previously uploaded image attachment once on vision model",
  );

  await React.act(async () => {
    root.unmount();
  });
  console.log("composerVisionModel checks passed");
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
