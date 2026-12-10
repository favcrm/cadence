import { Window } from "happy-dom";

declare const process: { exit(code?: number): never };

const win = new Window({ url: "http://127.0.0.1/wiki" });
Object.assign(globalThis, {
  window: win,
  document: win.document,
  Element: win.Element,
  HTMLElement: win.HTMLElement,
  SVGElement: win.SVGElement,
  Node: win.Node,
  Event: win.Event,
  MouseEvent: win.MouseEvent,
  KeyboardEvent: win.KeyboardEvent,
  MutationObserver: win.MutationObserver,
  location: win.location,
  history: win.history,
  sessionStorage: win.sessionStorage,
  addEventListener: win.addEventListener.bind(win),
  removeEventListener: win.removeEventListener.bind(win),
  IS_REACT_ACT_ENVIRONMENT: true,
});

import React from "react";
import { createRoot } from "react-dom/client";
import FileExplorer from "../src/features/wiki/FileExplorer";
import Wiki from "../src/features/wiki/Wiki";
import { EnsureLocaleProvider } from "../src/lib/locale";
import { NavigationProvider } from "../screen-ui/src/navigation";
import { hostNavigation } from "../src/ui/hostNavigation";

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(msg);
}

const originalFetch = globalThis.fetch;
globalThis.fetch = (async () =>
  new Response(JSON.stringify({ path: "", kind: "dir", entries: [], rows: [] }), {
    status: 200,
    headers: { "content-type": "application/json" },
  })) as typeof fetch;

const host = document.createElement("div");
document.body.appendChild(host);
const root = createRoot(host);

async function flushMicrotasks(): Promise<void> {
  await Promise.resolve();
  await Promise.resolve();
}

async function main() {
  let toggledPath = "";
  const wrap = (node: React.ReactNode) =>
    React.createElement(
      NavigationProvider,
      { adapter: hostNavigation, children: React.createElement(EnsureLocaleProvider, null, node) },
    );

  await React.act(async () => {
    root.render(
      wrap(
        React.createElement(FileExplorer, {
          label: "Files",
          rows: [
            { path: "agents", name: "agents", kind: "dir", depth: 0, dir: true, expanded: false, own: false, locked: false, operatorOnly: false },
            { path: "global/guide.md", name: "guide.md", kind: "page", depth: 0, dir: false, expanded: false, own: true, locked: true, operatorOnly: false },
          ],
          current: "global/guide.md",
          emptyText: "Empty",
          hrefFor: (p) => `/wiki/${p}`,
          onToggle: (p) => { toggledPath = p; },
          trash: { href: "/wiki/trash", active: false },
        }),
      ),
    );
  });

  // 1. Folder row places icon + label inside `.wk-tname.wk-tlink` while keeping `.wk-caret` sibling outside.
  const folderRow = host.querySelector(".wk-trow.dir");
  assert(folderRow, "renders folder row");
  const caret = folderRow.querySelector("button.wk-caret");
  const folderLink = folderRow.querySelector("a.wk-tname.wk-tlink");
  assert(caret && folderLink, "renders both caret button and full-row link");
  assert(!folderLink.contains(caret), "caret button stays outside link (no nested interactive elements)");
  assert(
    folderLink.querySelector(".wk-tkind") && folderLink.querySelector(".wk-tlabel")?.textContent === "agents/",
    "folder link wraps icon and label",
  );
  await React.act(async () => {
    caret.dispatchEvent(new win.MouseEvent("click", { bubbles: true }) as unknown as MouseEvent);
  });
  assert(toggledPath === "agents", "clicking caret invokes onToggle");

  // 2. Page row preserves `.wk-tname[aria-current='page']` and includes `you` + lock inside link.
  const activeLink = host.querySelector(".wk-tname[aria-current='page']");
  assert(activeLink && activeLink.classList.contains("wk-tlink"), "active page link uses full-row wk-tlink class");
  assert(activeLink.querySelector(".kicker")?.textContent === "you", "kicker sits inside full-row link");

  // 3. Trash row renders directly as a full-row `<a class="wk-trow wk-trash-row wk-tname wk-tlink">`.
  const trashLink = host.querySelector("a.wk-trow.wk-trash-row.wk-tname.wk-tlink");
  assert(trashLink && trashLink.getAttribute("href") === "/wiki/trash", "Trash renders as full-row link");
  assert(
    trashLink.querySelector(".wk-tkind") && trashLink.querySelector(".wk-tlabel")?.textContent === "Trash",
    "Trash link wraps icon and label",
  );

  // 4. Wiki shows Trash on initial `/wiki` load (`wikiDiscovery: true`, `path: null`) for proven operators (`operator: true`).
  await React.act(async () => {
    root.render(
      wrap(
        React.createElement(Wiki, {
          route: { screen: "wiki", mode: "browse", path: null, query: null },
          navHref: (r) => (r.screen === "wiki" && r.mode === "trash" ? "/wiki/trash" : "/wiki"),
          readOnly: false,
          actor: "Chris Chiang",
          onToast: () => {},
          operator: true,
          wikiDiscovery: true,
        }),
      ),
    );
    await flushMicrotasks();
  });
  assert(host.querySelector("a.wk-trash-row[href='/wiki/trash']"), "operator sees Trash in sidebar on initial /wiki load");

  // 5. Proven non-operator (`operator: false`) never receives Trash discovery.
  await React.act(async () => {
    root.render(
      wrap(
        React.createElement(Wiki, {
          route: { screen: "wiki", mode: "browse", path: null, query: null },
          navHref: (r) => (r.screen === "wiki" && r.mode === "trash" ? "/wiki/trash" : "/wiki"),
          readOnly: false,
          actor: "Member",
          onToast: () => {},
          operator: false,
          wikiDiscovery: true,
        }),
      ),
    );
    await flushMicrotasks();
  });
  assert(!host.querySelector(".wk-trash-row"), "non-operator never receives Trash discovery");

  console.log("fileExplorerUx checks passed");
}

main()
  .catch((err) => {
    console.error(err);
    process.exit(1);
  })
  .finally(async () => {
    globalThis.fetch = originalFetch;
    await React.act(async () => {
      root.unmount();
    });
    host.remove();
  });
