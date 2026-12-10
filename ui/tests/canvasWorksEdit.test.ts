declare function require(name: string): any;
declare const process: any;
export {};

function assert(value: unknown, why: string): asserts value {
  if (!value) throw new Error(why);
}

const sampleRef = (over: Record<string, unknown> = {}) => ({
  installId: "install_works",
  tag: "works",
  contextId: "default",
  route: { section: "docs", view: "new" as const, record_id: null, segment_id: null },
  title: "New Doc",
  appLabel: "Works",
  href: "/apps/works?install=install_works&ctx=default&works=docs",
  ...over,
});

const WORKS_INSTALL = {
  install_id: "install_works",
  name: "works",
  title: "Works",
  version: "0.5.0",
  summary: "Docs, sheets, and decks.",
  digest: `sha256:${"a".repeat(64)}`,
  catalog_generation: "gen-1",
  storage_kind: "workspace",
  project_link: null,
  approved: true,
  executable: true,
  removed: null,
  approval: { state: "approved" },
  guide: "",
  files: [],
  capabilities: null,
  connection_slots: [],
  state: "active",
  navigation: {
    section_query: "works",
    default_section: "all",
    sections: [{ id: "all", label: "All" }, { id: "docs", label: "Docs" }],
  },
};

async function main() {
  const { Window } = require("happy-dom");
  const win = new Window({ url: "http://localhost/", settings: { disableIframePageLoading: true } });
  for (const name of [
    "window", "document", "location", "Node", "Element", "HTMLElement",
    "HTMLButtonElement", "HTMLIFrameElement", "SVGElement", "navigator",
    "MutationObserver", "ResizeObserver", "KeyboardEvent", "MouseEvent", "Event",
    "localStorage",
  ]) {
    if (win[name] !== undefined) {
      Object.defineProperty(globalThis, name, {
        value: name === "window" ? win : win[name],
        configurable: true,
        writable: true,
      });
    }
  }
  for (const name of ["addEventListener", "removeEventListener", "dispatchEvent", "requestAnimationFrame"]) {
    Object.defineProperty(globalThis, name, {
      value: win[name].bind(win),
      configurable: true,
      writable: true,
    });
  }
  Object.defineProperty(globalThis, "crypto", { value: require("crypto").webcrypto, configurable: true });
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });

  const loader = require("module");
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.apply(this, arguments);
  };

  const originalFetch = globalThis.fetch;
  globalThis.fetch = (async (input: unknown) => {
    const url = String(input);
    if (url.includes("/api/app-installations/install_works/contexts")) {
      return new Response(
        JSON.stringify({ contexts: [{ id: "default", install_id: "install_works", revision: 1, digest: WORKS_INSTALL.digest, state: "active", config: { schema: 1, label: "Default", input_defaults: {} } }] }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      );
    }
    if (url.includes("/api/app-installations/install_works")) {
      return new Response(JSON.stringify(WORKS_INSTALL), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    }
    if (url.includes("/api/app-installations")) {
      return new Response(JSON.stringify([WORKS_INSTALL]), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    }
    return new Response("{}", { status: 404 });
  }) as typeof fetch;

  try {
    const React = require("react") as typeof import("react");
    const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
    const { renderToStaticMarkup } = require("react-dom/server") as typeof import("react-dom/server");
    const { HireBlock, WriteGate } = require("../src/features/auth/WriteGate") as typeof import("../src/features/auth/WriteGate");
    const { LocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
    const { appViewId, appViewRef } = require("../src/features/canvas/appView") as typeof import("../src/features/canvas/appView");
    const store = require("../src/features/canvas/canvasStore") as typeof import("../src/features/canvas/canvasStore");
    const ViewHeader = require("../src/features/canvas/ViewHeader").default;
    const AppViewBody = require("../src/features/canvas/AppViewBody").default;

    const settle = async () => {
      await React.act(async () => {
        for (let i = 0; i < 40; i++) await Promise.resolve();
      });
    };
    const click = async (el: Element | null) => {
      assert(el instanceof HTMLElement, "expected clickable element");
      await React.act(async () => {
        el.dispatchEvent(new MouseEvent("click", { bubbles: true }));
      });
      await settle();
    };

    // 1. CAD-2471 fail-closed invariant: appViewRef strips any untrusted `editable` field.
    const stripped = appViewRef(sampleRef({ editable: true }));
    assert(stripped !== null && stripped.editable === undefined, "appViewRef must strip untrusted editable field");

    // 2. openAppView always opens read-only; openAppViewEditable opts into editing; setAppViewEditable toggles cleanly.
    store.resetCanvas("conv_1", "k", "app");
    assert(store.openAppView(sampleRef({ editable: true })), "openAppView opens valid ref");
    const id = appViewId(stripped!);
    assert(store.canvasSnapshot().tabs[0]?.app?.editable === undefined, "openAppView stores read-only tab even if input carried editable");

    assert(store.openAppViewEditable(sampleRef()), "openAppViewEditable enables edit mode");
    assert(store.canvasSnapshot().tabs[0]?.app?.editable === true, "openAppViewEditable marks tab editable");

    store.setAppViewEditable(id, false);
    assert(store.canvasSnapshot().tabs[0]?.app?.editable === undefined, "setAppViewEditable(false) returns tab to read-only");

    store.setAppViewEditable(id, true);
    assert(store.canvasSnapshot().tabs[0]?.app?.editable === true, "setAppViewEditable(true) enables editing");

    // Re-opening from a chat card resets editable back to read-only.
    assert(store.openAppView(sampleRef()), "openAppView focuses existing tab");
    assert(store.canvasSnapshot().tabs[0]?.app?.editable === undefined, "openAppView resets tab back to read-only");

    // 3. ViewHeader exposes Edit here / Done editing and status badge accurately.
    const roHtml = renderToStaticMarkup(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(ViewHeader, {
          mark: null,
          back: null,
          title: "Budget",
          appName: "Works",
          options: "",
          note: "Read-only here — open in Works to edit",
          editing: false,
          edit: { active: false, label: "Edit here", onToggle: () => {} },
          open: { label: "Open in Works", href: "/apps/works", onOpen: () => {} },
          expand: { expanded: false, enabled: true, onToggle: () => {} },
          onClose: () => {},
        }),
      ),
    );
    assert(roHtml.includes("More actions") && roHtml.includes("Read-only"), "read-only header shows the action menu and status");

    const editHtml = renderToStaticMarkup(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(ViewHeader, {
          mark: null,
          back: null,
          title: "Budget",
          appName: "Works",
          options: "",
          note: "Read-only here — open in Works to edit",
          editing: true,
          edit: { active: true, label: "Done editing", onToggle: () => {} },
          open: { label: "Open in Works", href: "/apps/works", onOpen: () => {} },
          expand: { expanded: false, enabled: true, onToggle: () => {} },
          onClose: () => {},
        }),
      ),
    );
    assert(editHtml.includes("More actions") && editHtml.includes("Editing") && !editHtml.includes("data-read-only"), "editing header shows the action menu and Editing status");

    // Refused cases: write and hiring gates keep editable app views read-only.
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    store.resetCanvas("conv_1", "k", "app");
    assert(store.openAppViewEditable(sampleRef()), "open editable Works view");


    const editableTab = store.canvasSnapshot().tabs[0]!;
    const mountBody = async (writeGate: string | null, hireBlock: string | null) => {
      await React.act(async () => {
        root.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(
              WriteGate.Provider,
              { value: writeGate },
              React.createElement(
                HireBlock.Provider,
                { value: hireBlock },
                React.createElement(AppViewBody, {
                  tab: editableTab,
                  app: editableTab.app!,
                  sheet: false,
                  tabbed: false,
                  tabRow: undefined,
                  expanded: false,
                  canExpand: true,
                  onExpand: () => {},
                  onClose: () => {},
                }),
              ),
            ),
          ),
        );
      });
      await settle();
    };

    await mountBody("Member cannot write", null);
    assert(
      host.querySelector("[data-canvas-editing]") === null &&
        host.querySelector("[data-read-only]") !== null,
      "WriteGate forces AppViewBody read-only even when app.editable is true",
    );
    await click(host.querySelector('[aria-label="More actions"]'));
    assert(!Array.from(host.querySelectorAll('[role="menuitem"]')).some((item) => /Edit here|Done editing/.test(item.textContent ?? "")), "WriteGate removes edit from the menu");
    await click(host.querySelector('[aria-label="More actions"]'));

    await mountBody(null, "Hire blocked");
    assert(
      host.querySelector("[data-canvas-editing]") === null &&
        host.querySelector("[data-read-only]") !== null,
      "HireBlock forces AppViewBody read-only even when app.editable is true",
    );
    await click(host.querySelector('[aria-label="More actions"]'));
    assert(!Array.from(host.querySelectorAll('[role="menuitem"]')).some((item) => /Edit here|Done editing/.test(item.textContent ?? "")), "HireBlock removes edit from the menu");
    await click(host.querySelector('[aria-label="More actions"]'));

    await mountBody(null, null);
    assert(
      host.querySelector("[data-canvas-editing]")?.textContent === "Editing",
      "unblocked operator sees Editing on editable tab",
    );
    await click(host.querySelector('[aria-label="More actions"]'));
    assert(Array.from(host.querySelectorAll('[role="menuitem"]')).some((item) => item.textContent?.includes("Done editing")), "editing action is available in the overflow menu");

    // Meeting-minutes app view opens read-only via openAppView, exposes visible Edit here in ViewHeader, and switches cleanly.
    const minutesInstall = {
      ...WORKS_INSTALL,
      install_id: "install_minutes",
      name: "meeting-minutes",
      title: "Meeting minutes",
      navigation: {
        section_query: "minutes",
        default_section: "all",
        sections: [{ id: "all", label: "All meetings" }, { id: "new", label: "New meeting" }],
      },
      views: [
        {
          id: "record",
          card: {
            icon: "mic",
            actions: [{ run: "audio_start", label: { en: "Start recording" }, style: "primary", params: { mode: "record" } }],
          },
        },
      ],
    };
    const minutesFetch = globalThis.fetch;
    globalThis.fetch = (async (input: unknown) => {
      const url = String(input);
      if (url.includes("/api/app-installations/install_minutes/contexts")) {
        return new Response(
          JSON.stringify({ contexts: [{ id: "default", install_id: "install_minutes", revision: 1, digest: minutesInstall.digest, state: "active", config: { schema: 1, label: "Default", input_defaults: {} } }] }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (url.includes("/api/app-installations/install_minutes")) {
        return new Response(JSON.stringify(minutesInstall), { status: 200, headers: { "Content-Type": "application/json" } });
      }
      return minutesFetch(input as RequestInfo);
    }) as typeof fetch;
    try {
      // Visible Edit here button appears on read-only views (both Works and Meeting minutes).
      const canvasCss = require("fs").readFileSync(`${process.cwd()}/src/features/canvas/canvas.css`, "utf8");
      assert(canvasCss.includes("@media (max-width: 640px)") && canvasCss.includes("text-overflow: ellipsis"), "canvas.css protects .cv-edit-btn at sub-640px widths");
      store.resetCanvas("conv_1", "k", "app");
      assert(store.openAppView(sampleRef()), "open ordinary Works view read-only");
      const worksTab = store.canvasSnapshot().tabs[0]!;
      await React.act(async () => {
        root.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(
              WriteGate.Provider,
              { value: null },
              React.createElement(
                HireBlock.Provider,
                { value: null },
                React.createElement(AppViewBody, {
                  tab: worksTab,
                  app: worksTab.app!,
                  sheet: false,
                  tabbed: false,
                  tabRow: undefined,
                  expanded: false,
                  canExpand: true,
                  onExpand: () => {},
                  onClose: () => {},
                }),
              ),
            ),
          ),
        );
      });
      await settle();
      assert(host.querySelector("[data-canvas-edit-toggle]")?.textContent === "Edit here", "ordinary read-only tab exposes visible Edit here button in ViewHeader");

      store.resetCanvas("conv_1", "k", "app");
      const mmRef = sampleRef({
        installId: "install_minutes",
        tag: "minutes",
        appLabel: "Meeting minutes",
        title: "Record meeting",
        viewId: "record",
        route: { section: "new", view: "new" as const, record_id: null, segment_id: null, params: { language: "zh" } },
        href: "/apps/meeting-minutes?install=install_minutes&ctx=default&minutes=new",
      });
      assert(store.openAppView(mmRef), "open meeting-minutes view read-only");
      const mmId = appViewId(appViewRef(mmRef)!);
      const renderMinutesTab = async () => {
        const currentTab = store.canvasSnapshot().tabs.find((t) => t.id === mmId)!;
        await React.act(async () => {
          root.render(
            React.createElement(
              LocaleProvider,
              null,
              React.createElement(
                WriteGate.Provider,
                { value: null },
                React.createElement(
                  HireBlock.Provider,
                  { value: null },
                  React.createElement(AppViewBody, {
                    tab: currentTab,
                    app: currentTab.app!,
                    sheet: false,
                    tabbed: false,
                    tabRow: undefined,
                    expanded: false,
                    canExpand: true,
                    onExpand: () => {},
                    onClose: () => {},
                  }),
                ),
              ),
            ),
          );
        });
        await settle();
      };
      await renderMinutesTab();
      assert(host.querySelector("[data-read-only]") !== null && host.querySelector("[data-canvas-editing]") === null, "meeting-minutes Canvas tab opens read-only first");
      assert(host.querySelector("[data-canvas-card-action]")?.textContent?.includes("Start recording"), "views[].card audio_start action promotes visible primary CTA in ViewHeader");
      store.setAppViewEditable(mmId, true);
      await renderMinutesTab();
      assert(host.querySelector("[data-canvas-editing]")?.textContent === "Editing", "toggling Edit here enables Editing for meeting-minutes Canvas tab");
      assert(host.querySelector("[data-canvas-card-action]") === null, "editing mode hides primary CTA from read-only header");
    } finally {
      globalThis.fetch = minutesFetch;
    }

    await React.act(async () => {
      root.unmount();
    });
    host.remove();
    console.log("canvasWorksEdit: ok");
  } finally {
    globalThis.fetch = originalFetch;
    loader.prototype.require = originalRequire;
  }
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});
