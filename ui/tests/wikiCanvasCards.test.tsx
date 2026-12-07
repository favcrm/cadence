/** CAD-3082: strict wiki_ref parsers (copied AOS-902 fixtures), wikiView helpers, WikiCard, WikiViewBody, SourceChip, askRefs, and Canvas feed auto-open. */
export {};
declare function require(name: string): any;
declare const process: { cwd(): string; exit(code: number): never };

const readFixture = (name: string): any =>
  JSON.parse(
    require("fs").readFileSync(`${process.cwd()}/tests/fixtures/chat-cards/${name}.json`, "utf8"),
  );

function check(ok: boolean, what: string): void {
  if (!ok) throw new Error(`wikiCanvasCards: ${what}`);
}

function equal(actual: unknown, expected: unknown, what: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`wikiCanvasCards (${what}): expected ${e}, got ${a}`);
}

async function main() {
  const { Window } = require("happy-dom");
  const win = new Window({ url: "http://localhost/" });
  for (const name of [
    "window",
    "document",
    "Node",
    "Element",
    "HTMLElement",
    "HTMLAnchorElement",
    "HTMLInputElement",
    "HTMLTextAreaElement",
    "HTMLSelectElement",
    "SVGElement",
    "navigator",
    "MutationObserver",
    "ResizeObserver",
    "Event",
    "MouseEvent",
    "KeyboardEvent",
    "DOMException",
    "location",
    "history",
  ]) {
    Object.defineProperty(globalThis, name, {
      value: name === "window" ? win : win[name],
      configurable: true,
      writable: true,
    });
  }
  for (const name of ["addEventListener", "removeEventListener", "requestAnimationFrame", "cancelAnimationFrame"]) {
    Object.defineProperty(globalThis, name, {
      value: win[name].bind(win),
      configurable: true,
      writable: true,
    });
  }
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });

  const loader = require("module");
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    if (id === "react-markdown") return { __esModule: true, default: () => null };
    if (id === "remark-gfm") return { __esModule: true, default: () => undefined };
    return originalRequire.apply(this, arguments);
  };

  const React = require("react") as typeof import("react");
  const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
  const { act } = require("react") as typeof import("react");
  const { LocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
  const { allowPrivateReads, pausePrivateReads, resetPrivateSession } = require("../src/lib/privateSession") as typeof import("../src/lib/privateSession");
  const { WriteGate } = require("../src/features/auth/WriteGate") as typeof import("../src/features/auth/WriteGate");
  const { composerDraftState, setComposerRefs } = require("../src/features/app-shell/chat/composerStore") as typeof import("../src/features/app-shell/chat/composerStore");
  const { WikiError } = require("../src/features/wiki/api") as typeof import("../src/features/wiki/api");
  const { wikiRevisionHref } = require("../src/features/wiki/citations") as typeof import("../src/features/wiki/citations");
  const { NavigationProvider } = require("../screen-ui/src/navigation") as typeof import("../screen-ui/src/navigation");
  const { parseViewRef, parseWikiRef, plainText, viewCardAppView } = require("../src/features/home/chatCards") as typeof import("../src/features/home/chatCards");
  const { asEntry, mergePage, threadItems } = require("../src/features/home/thread") as typeof import("../src/features/home/thread");
  const { TurnSources } = require("../src/features/home/TurnRichCards") as typeof import("../src/features/home/TurnRichCards");
  const { WikiCard } = require("../src/features/home/WikiCard") as typeof import("../src/features/home/WikiCard");
  const WikiViewBody = (require("../src/features/canvas/WikiViewBody") as typeof import("../src/features/canvas/WikiViewBody")).default;
  const {
    askBody,
    citesArtifact,
    makeWikiRef,
    parseWikiRefChip,
  } = require("../src/features/canvas/askRefs") as typeof import("../src/features/canvas/askRefs");
  const {
    WIKI_BROWSE_TAB_ID,
    WIKI_SEARCH_TAB_ID,
    classifyWikiAccessError,
    normalizeWikiFilter,
    normalizeWikiView,
    shortWikiRev,
    wikiViewId,
  } = require("../src/features/canvas/wikiView") as typeof import("../src/features/canvas/wikiView");
  const { appViewId } = require("../src/features/canvas/appView") as typeof import("../src/features/canvas/appView");
  const {
    canvasSnapshot,
    closeDrawer,
    closeTab,
    feedCanvas,
    openAppView,
    openWikiView,
    resetCanvas,
    setAppViewEditable,
  } = require("../src/features/canvas/canvasStore") as typeof import("../src/features/canvas/canvasStore");
  const { feedParts, useCanvasFeed } = require("../src/features/canvas/feed") as typeof import("../src/features/canvas/feed");

  const entryOf = (raw: Record<string, unknown>) => {
    const e = asEntry({ seq: 1, ...raw });
    check(e !== null, "entry");
    return e!;
  };

  // 1. Strict parser checks against AOS-902 wiki_ref fixtures.
  const validFile = readFixture("wiki-ref");
  equal(
    parseWikiRef(entryOf(validFile)),
    {
      mode: "file",
      path: "global/policies/refund-policy.md",
      title: "refund-policy.md",
      rev: "fnv1a:0123456789abcdef",
      section: "Exceptions",
      page: 4,
    },
    "valid wiki-ref file fixture",
  );

  const validSearch = readFixture("wiki-ref-search");
  equal(
    parseWikiRef(entryOf(validSearch)),
    {
      mode: "search",
      query: "SLA refund",
      title: "SLA refund",
      scope: "global/policies",
      filter: "pages",
    },
    "valid wiki-ref-search fixture",
  );

  const invalidWiki = readFixture("wiki-ref-invalid") as { case: string; entry: Record<string, unknown> }[];
  for (const { case: name, entry } of invalidWiki) {
    equal(parseWikiRef(entryOf(entry)), null, `rejects wiki_ref invalid fixture: ${name}`);
  }

  // 2. wikiView helpers & askRefs checks.
  equal(normalizeWikiFilter("pdf"), "pdf", "normalizes valid wiki filter");
  equal(normalizeWikiFilter(null), "all", "normalizes null wiki filter to all");
  equal(shortWikiRev("fnv1a:a1b2c3d4e5f6"), "fnv1a:a1b2c3", "shortWikiRev abbreviates fnv1a");
  equal(shortWikiRev("a1b2c3d4e5f60000"), "a1b2c3d4", "shortWikiRev truncates hex");
  equal(wikiViewId({ mode: "search" }), WIKI_SEARCH_TAB_ID, "search uses shared tab id");
  equal(wikiViewId({ mode: "folder", path: "global/runbooks" }), WIKI_BROWSE_TAB_ID, "folder uses shared browse tab id");
  equal(
    normalizeWikiView({ mode: "folder", path: "global/runbooks" }),
    { mode: "folder", path: "global/runbooks", title: "runbooks/", filter: "all" },
    "normalizes safe folder view",
  );
  equal(
    normalizeWikiView({ mode: "file", path: "../secret" }),
    null,
    "rejects traversal path in normalizeWikiView",
  );
  equal(classifyWikiAccessError(new WikiError("Forbidden", 403)), "denied", "classifies 403");
  equal(classifyWikiAccessError(new WikiError("Not found", 404)), "missing", "classifies 404");

  const ref = makeWikiRef({ path: "global/runbooks/deploy.md", title: "Deploy", rev: "a1b2c3d4e5f6" });
  equal(
    parseWikiRefChip(ref),
    { path: "global/runbooks/deploy.md", title: "Deploy", rev: "a1b2c3d4e5f6" },
    "parses wiki chip",
  );
  check(citesArtifact([ref]), "citesArtifact recognizes wiki ref");
  const body = askBody("Check rollback step", [ref]);
  check(body.includes("global/runbooks/deploy.md") && body.includes("Check rollback step"), "askBody formats wiki ref");
  equal(plainText("Check\u0007 rollback"), "Check rollback", "plainText strips control chars");

  // 3. Thread mapping & canvas auto-open rules for wiki_ref + private reads pause.
  allowPrivateReads();
  const state = mergePage(null, {
    thread: { id: "t" },
    entries: [
      { seq: 1, role: "operator", kind: "message", text: "open runbook", message: "m1" },
      { seq: 2, role: "agent", kind: "wiki_ref", message: "m1", ...validFile },
      { seq: 3, role: "operator", kind: "message", text: "search wiki", message: "m2" },
      { seq: 4, role: "agent", kind: "wiki_ref", message: "m2", ...validSearch },
    ],
  });
  const items = threadItems(state);
  check(items.some((i) => i.type === "wiki"), "wiki_ref yields wiki item");

  resetCanvas("c", "k", "home");
  feedCanvas({ conversation: "c", surface: "home", composerKey: "k", ...feedParts(items.slice(0, 2), 4, null) });
  equal([canvasSnapshot().tabs.length, canvasSnapshot().open], [0, false], "history wiki card does not auto-open");

  resetCanvas("c", "k", "home");
  feedCanvas({ conversation: "c", surface: "home", composerKey: "k", ...feedParts(items.slice(0, 2), 0, null) });
  equal([canvasSnapshot().open, canvasSnapshot().tabs[0]?.kind, canvasSnapshot().tabs[0]?.wiki?.mode], [true, "wiki", "file"], "live wiki_ref opens wiki canvas tab");

  closeTab(canvasSnapshot().tabs[0]!.id);
  feedCanvas({ conversation: "c", surface: "home", composerKey: "k", ...feedParts(items.slice(0, 2), 0, null) });
  equal(canvasSnapshot().open, false, "closed wiki tab does not reopen for same turn");

  // 3b. Personal Home (`autoOpen: "views"`) parity with CAD-3076/CAD-3089:
  // unsolicited & historical stay manual, live user-requested wiki_ref opens,
  // active editable app tab is preserved, and drawer dismissal blocks reopen.
  const homeParts = feedParts(items.slice(0, 2), 0, null);
  resetCanvas("c2", "k2", "home");
  feedCanvas({
    conversation: "c2",
    surface: "home",
    composerKey: "k2",
    autoOpen: "views",
    pendingDismissal: [],
    ...homeParts,
    wikis: homeParts.wikis.map((w) => ({ ...w, key: "unsolicited", operatorTurn: false })),
  });
  equal([canvasSnapshot().tabs.length, canvasSnapshot().open], [0, false], "autoOpen: views keeps unsolicited wiki_ref manual");

  resetCanvas("c2", "k2", "home");
  feedCanvas({
    conversation: "c2",
    surface: "home",
    composerKey: "k2",
    autoOpen: "views",
    pendingDismissal: [],
    ...feedParts(items.slice(0, 2), 4, null),
  });
  equal([canvasSnapshot().tabs.length, canvasSnapshot().open], [0, false], "autoOpen: views keeps historical wiki_ref manual");

  resetCanvas("c2", "k2", "home");
  const viewModel = parseViewRef(entryOf(readFixture("view-ref")));
  const editApp = viewCardAppView(viewModel!)!;
  const editId = appViewId(editApp);
  openAppView(editApp);
  setAppViewEditable(editId, true);
  feedCanvas({
    conversation: "c2",
    surface: "home",
    composerKey: "k2",
    autoOpen: "views",
    pendingDismissal: [],
    ...feedParts(items.slice(0, 2), 0, null),
  });
  equal([canvasSnapshot().active, canvasSnapshot().tabs.some((t) => t.kind === "wiki")], [editId, false], "autoOpen: views preserves active editable app tab");

  resetCanvas("c2", "k2", "home");
  feedCanvas({
    conversation: "c2",
    surface: "home",
    composerKey: "k2",
    autoOpen: "views",
    pendingDismissal: [],
    ...feedParts(items.slice(0, 2), 0, null),
  });
  equal([canvasSnapshot().open, canvasSnapshot().tabs[0]?.kind, canvasSnapshot().tabs[0]?.wiki?.path], [true, "wiki", "global/policies/refund-policy.md"], "autoOpen: views opens live user-requested wiki_ref");

  closeDrawer();
  feedCanvas({
    conversation: "c2",
    surface: "home",
    composerKey: "k2",
    autoOpen: "views",
    pendingDismissal: [],
    ...feedParts(items.slice(0, 2), 0, null),
  });
  equal(canvasSnapshot().open, false, "autoOpen: views respects drawer dismissal for same turn");

  // 3c. useCanvasFeed with localViewRequests opens wiki_ref once its turn answers (even with untagged hosted answer).
  resetCanvas("c3", "k3", "home");
  const hostedState = mergePage(null, {
    thread: { id: "c3" },
    entries: [
      { seq: 1, role: "operator", kind: "message", text: "find SLA", message: "u1" },
      { seq: 2, role: "agent", kind: "wiki_ref", message: "u1", ...validSearch },
      { seq: 3, role: "agent", kind: "turn_result", text: "Here are matching pages.", message: null },
    ],
  });
  const feedHost = document.createElement("div");
  document.body.appendChild(feedHost);
  const feedRoot = createRoot(feedHost);
  const localSet = new Set(["u1"]);
  const FeedHarness = () => {
    useCanvasFeed({
      conversation: "c3",
      surface: "home",
      composerKey: "k3",
      items: threadItems(hostedState),
      loaded: true,
      running: null,
      autoOpen: "views",
      localViewRequests: localSet,
    });
    return null;
  };
  await act(async () => {
    feedRoot.render(React.createElement(FeedHarness));
  });
  equal([canvasSnapshot().open, canvasSnapshot().tabs[0]?.kind, canvasSnapshot().tabs[0]?.wiki?.mode, canvasSnapshot().tabs[0]?.wiki?.query], [true, "wiki", "search", "SLA refund"], "useCanvasFeed localViewRequests opens wiki search after answer");

  // Failed untagged turn_result, disabled wikiEnabled, malformed wiki_ref, and paused private reads all stay closed.
  for (const [label, wikiEnabledFlag, entryOverride, pauseReads] of [
    ["wikiEnabled=false", false, null, false],
    ["paused private reads", true, null, true],
    [
      "failed untagged turn_result",
      true,
      [
        { seq: 1, role: "operator", kind: "message", text: "find SLA", message: "u2" },
        { seq: 2, role: "agent", kind: "wiki_ref", message: "u2", ...validSearch },
        { seq: 3, role: "agent", kind: "turn_result", text: "Failed", message: null, payload: { status: "failed" } },
      ],
      false,
    ],
    [
      "malformed wiki_ref with untagged turn_result",
      true,
      [
        { seq: 1, role: "operator", kind: "message", text: "find SLA", message: "u3" },
        { seq: 2, role: "agent", kind: "wiki_ref", message: "u3", ...(invalidWiki[0]!.entry as Record<string, unknown>) },
        { seq: 3, role: "agent", kind: "turn_result", text: "Done", message: null },
      ],
      false,
    ],
  ] as const) {
    resetCanvas("c4", "k4", "home");
    if (pauseReads) pausePrivateReads();
    else allowPrivateReads();
    const failState = mergePage(null, {
      thread: { id: "c4" },
      entries: (entryOverride ?? [
        { seq: 1, role: "operator", kind: "message", text: "find SLA", message: "u4" },
        { seq: 2, role: "agent", kind: "wiki_ref", message: "u4", ...validSearch },
        { seq: 3, role: "agent", kind: "turn_result", text: "Done", message: null },
      ]) as any,
    });
    const gateSet = new Set(["u2", "u3", "u4"]);
    await act(async () => {
      feedRoot.render(
        React.createElement(() => {
          useCanvasFeed({
            conversation: "c4",
            surface: "home",
            composerKey: "k4",
            items: threadItems(failState),
            loaded: true,
            running: null,
            autoOpen: "views",
            localViewRequests: gateSet,
            wikiEnabled: wikiEnabledFlag,
          });
          return null;
        }),
      );
    });
    equal([canvasSnapshot().open, canvasSnapshot().tabs.length], [false, 0], `useCanvasFeed refuses auto-open on ${label}`);
  }
  allowPrivateReads();

  await act(async () => {
    feedRoot.unmount();
  });
  feedHost.remove();

  // 4. Component rendering tests: WikiCard, WikiViewBody (search -> drill -> edit -> conflict), SourceChip.
  allowPrivateReads();
  let mode: "ok" | "denied" | "missing" | "conflict" = "ok";
  let savedText = "# Deploy Runbook\n\nInitial steps.";
  let saveAttempts = 0;
  let lsCallsForPinned = 0;
  const pinnedFileCalls: string[] = [];

  const origFetch = globalThis.fetch;
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    const method = (init?.method ?? "GET").toUpperCase();
    if (url.startsWith("/api/wiki/ls") && url.includes("pinned-check.md")) {
      lsCallsForPinned += 1;
    }
    if (url.startsWith("/api/wiki/file") && url.includes("pinned-check.md")) {
      pinnedFileCalls.push(url);
    }
    if (mode === "denied") {
      return new Response(JSON.stringify({ error: "Forbidden" }), { status: 403 });
    }
    if (mode === "missing") {
      return new Response(JSON.stringify({ error: "Not found", code: "not_found" }), { status: 404 });
    }
    if (url.startsWith("/api/wiki/search")) {
      return new Response(
        JSON.stringify({
          partial: false,
          hits: [
            {
              path: "global/security/tokens.md",
              name: "tokens.md",
              kind: "page",
              snippet: "Rotate OAuth token rotation keys every 30 days.",
              line: 12,
            },
            {
              path: "global/runbooks/deploy.md",
              name: "deploy.md",
              kind: "page",
              snippet: "Run token rotation verification after rollout.",
              line: 24,
            },
          ],
        }),
        { status: 200 },
      );
    }
    if (url.startsWith("/api/wiki/ls") && url.includes("refund-policy.md")) {
      return new Response(
        JSON.stringify({
          path: "global/policies/refund-policy.md",
          kind: "page",
          rev: "rev-refund-1",
          writable: true,
          locked: false,
          size: savedText.length,
          mtime: "2026-12-07T02:00:00Z",
        }),
        { status: 200 },
      );
    }
    if (url.startsWith("/api/wiki/ls") && url.includes("legacy.html")) {
      return new Response(
        JSON.stringify({
          path: "global/runbooks/legacy.html",
          kind: "file",
          mime: "text/html",
          size: 42,
        }),
        { status: 200 },
      );
    }
    if (url.startsWith("/api/wiki/ls") && url.includes("global%2Frunbooks%2Fdeploy.md")) {
      return new Response(
        JSON.stringify({
          path: "global/runbooks/deploy.md",
          kind: "page",
          rev: "rev-live-1",
          writable: true,
          locked: false,
          size: savedText.length,
          mtime: "2026-12-07T02:00:00Z",
        }),
        { status: 200 },
      );
    }
    if (url.startsWith("/api/wiki/ls") && url.includes("global%2Fsecurity%2Ftokens.md")) {
      return new Response(
        JSON.stringify({
          path: "global/security/tokens.md",
          kind: "page",
          rev: "rev-tok-1",
          writable: false,
          locked: true,
          size: 40,
        }),
        { status: 200 },
      );
    }
    if (url.startsWith("/api/wiki/ls")) {
      const lsPath = new URL(url, "http://localhost").searchParams.get("path") ?? "";
      if (lsPath === "global/empty") {
        return new Response(
          JSON.stringify({ path: "global/empty", kind: "dir", writable: true, entries: [] }),
          { status: 200 },
        );
      }
      if (lsPath === "global") {
        return new Response(
          JSON.stringify({
            path: "global",
            kind: "dir",
            writable: true,
            entries: [{ name: "runbooks", path: "global/runbooks", kind: "dir" }],
          }),
          { status: 200 },
        );
      }
      if (lsPath === "") {
        return new Response(
          JSON.stringify({
            path: "",
            kind: "dir",
            writable: true,
            entries: [{ name: "global", path: "global", kind: "dir" }],
          }),
          { status: 200 },
        );
      }
      return new Response(
        JSON.stringify({
          path: "global/runbooks",
          kind: "dir",
          writable: true,
          entries: [
            { name: "deploy.md", path: "global/runbooks/deploy.md", kind: "page", size: 120 },
          ],
        }),
        { status: 200 },
      );
    }
    if (url.startsWith("/api/wiki/file") && method === "GET") {
      const parsedUrl = new URL(url, "http://localhost");
      const at = parsedUrl.searchParams.get("at");
      const reqPath = parsedUrl.searchParams.get("path") ?? "global/runbooks/deploy.md";
      return new Response(
        JSON.stringify({
          path: reqPath,
          kind: "page",
          text: at ? `Pinned at ${at}` : savedText,
          rev: at ?? "rev-live-1",
          historical: Boolean(at),
          mtime: "2026-12-07T02:00:00Z",
        }),
        { status: 200 },
      );
    }
    if (url.startsWith("/api/wiki/file") && method === "PUT") {
      saveAttempts += 1;
      if (mode === "conflict") {
        return new Response(JSON.stringify({ conflict: "if_rev", rev: "rev-newer" }), { status: 200 });
      }
      const parsedBody = JSON.parse(String(init?.body ?? "{}"));
      savedText = parsedBody.text ?? savedText;
      return new Response(
        JSON.stringify({
          path: parsedBody.path,
          kind: "page",
          text: savedText,
          rev: "rev-live-2",
        }),
        { status: 200 },
      );
    }
    if (url.startsWith("/api/wiki/history")) {
      return new Response(JSON.stringify({ revisions: [] }), { status: 200 });
    }
    return new Response("{}", { status: 404 });
  }) as typeof fetch;

  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);

  const flush = async () => {
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });
  };

  try {
    resetCanvas("c", "home", "home");
    setComposerRefs("home", []);

    // 4a. WikiCard (file + search + invalid fallback), Open in canvas, Cite in chat, and TurnSources inline Canvas click.
    let externalNav = "";
    const nav = {
      href: (href: string) => href,
      navigate: (href: string) => { externalNav = href; },
      modifiedClicks: "browser" as const,
    };
    const pinnedRev = "ab".repeat(32);
    await act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(NavigationProvider, {
            adapter: nav,
            children: React.createElement(
              React.Fragment,
              null,
              React.createElement(WikiCard, { entry: entryOf(validFile) }),
              React.createElement(WikiCard, { entry: entryOf(validSearch) }),
              React.createElement(WikiCard, { entry: entryOf(invalidWiki[0]!.entry) }),
              React.createElement(TurnSources, {
                sources: [{ kind: "wiki", key: "wiki:global/runbooks/deploy.md", label: "deploy.md", target: "global/runbooks/deploy.md", revision: pinnedRev }],
                artifacts: [],
              }),
            ),
          }),
        ),
      );
    });
    await flush();

    const wikiChip = container.querySelector<HTMLAnchorElement>('a[data-source-kind="wiki"]');
    check(Boolean(wikiChip), "TurnSources renders anchor for wiki source chip");
    equal(wikiChip!.getAttribute("href"), wikiRevisionHref("global/runbooks/deploy.md", { at: pinnedRev }), "wiki chip retains canonical revision href");
    await act(async () => {
      wikiChip!.click();
    });
    equal(externalNav, "", "primary click on wiki chip opens Canvas without navigating away");
    equal(
      [canvasSnapshot().open, canvasSnapshot().tabs.at(-1)?.wiki?.path, canvasSnapshot().tabs.at(-1)?.wiki?.rev],
      [true, "global/runbooks/deploy.md", pinnedRev],
      "wiki chip primary click opens pinned file in Canvas",
    );

    check(container.textContent?.includes("refund-policy.md") ?? false, "WikiCard shows file title");
    check(container.textContent?.includes("Open in canvas") ?? false, "WikiCard shows Open in canvas button");
    check(container.textContent?.includes("tokens.md") ?? false, "WikiCard shows grouped search hit");

    // Clicking Open in canvas on WikiCard opens wiki file in Canvas.
    const openBtn = Array.from(container.querySelectorAll("button")).find((b) => b.textContent?.trim() === "Open in canvas");
    check(Boolean(openBtn), "Open in canvas button rendered");
    await act(async () => {
      openBtn!.click();
    });
    equal([canvasSnapshot().open, canvasSnapshot().tabs.at(-1)?.wiki?.path], [true, "global/policies/refund-policy.md"], "WikiCard Open in canvas opens file tab");

    // Clicking Cite in chat on WikiCard attaches wiki ref to home composer.
    const citeBtn = Array.from(container.querySelectorAll("button")).find((b) => b.textContent?.includes("Cite in chat"));
    check(Boolean(citeBtn), "Cite in chat button rendered");
    await act(async () => {
      citeBtn!.click();
    });
    check(composerDraftState("home").refs.some((r) => r.kind === "wiki" && r.id.includes("global/policies/refund-policy.md")), "Cite in chat populates composer wiki ref");

    // 4b. WikiCard 403 & 404 states.
    mode = "denied";
    await act(async () => {
      root.render(
        React.createElement(LocaleProvider, null, React.createElement(WikiCard, { entry: entryOf(validFile) })),
      );
    });
    await flush();
    check(container.textContent?.includes("No access") ?? false, "WikiCard shows No access on 403");

    mode = "missing";
    await act(async () => {
      root.render(
        React.createElement(LocaleProvider, null, React.createElement(WikiCard, { entry: entryOf(validFile) })),
      );
    });
    await flush();
    check(container.textContent?.includes("Not found") ?? false, "WikiCard shows Not found on 404");

    // 4c. WikiViewBody: search -> drill into hit -> Prev/Next stepper -> Quick edit + 409 conflict.
    mode = "ok";
    openWikiView({ mode: "search", query: "token rotation", scope: "global/security", filter: "pages" });
    const renderActiveTab = () => {
      const tab = canvasSnapshot().tabs.find((t) => t.id === canvasSnapshot().active)!;
      return React.createElement(
        LocaleProvider,
        null,
        React.createElement(
          WriteGate.Provider,
          { value: null },
          React.createElement(WikiViewBody, {
            tabId: tab.id,
            view: tab.wiki!,
            composerKey: "home",
            sheet: false,
            expanded: false,
            canExpand: true,
            onExpand: () => undefined,
            onClose: () => undefined,
          }),
        ),
      );
    };

    await act(async () => {
      root.render(renderActiveTab());
    });
    await flush();
    check(container.textContent?.includes("2 files matched") ?? false, "WikiViewBody search displays match count");

    // Click first hit to drill in with fromSearch stepper.
    await act(async () => {
      container.querySelector<HTMLButtonElement>(".cv-wiki-hitcard")!.click();
    });
    await act(async () => {
      root.render(renderActiveTab());
    });
    await flush();
    equal(canvasSnapshot().tabs.find((t) => t.id === canvasSnapshot().active)?.wiki?.mode, "file", "drills into file mode");
    check(container.textContent?.includes("1 / 2") ?? false, "drill-in shows 1 / 2 stepper");

    // Step Next -> deploy.md (writable).
    const nextBtn = Array.from(container.querySelectorAll("button")).find((b) => b.textContent?.trim() === "Next");
    await act(async () => {
      nextBtn!.click();
    });
    await act(async () => {
      root.render(renderActiveTab());
    });
    await flush();
    equal(canvasSnapshot().tabs.find((t) => t.id === canvasSnapshot().active)?.wiki?.path, "global/runbooks/deploy.md", "Next steps to second hit");
    check(container.textContent?.includes("2 / 2") ?? false, "stepper shows 2 / 2");

    // Quick edit + save.
    const editBtn = Array.from(container.querySelectorAll("button")).find((b) => b.textContent?.includes("Quick edit"));
    check(Boolean(editBtn), "writable page shows Quick edit button");
    await act(async () => {
      editBtn!.click();
    });
    const saveBtn = Array.from(container.querySelectorAll("button")).find((b) => b.textContent?.trim() === "Save");
    await act(async () => {
      saveBtn!.click();
    });
    await flush();
    check(saveAttempts === 1, "Quick edit calls wiki.save PUT");

    // Conflict (409 / if_rev) preserves draft and shows conflict notice.
    mode = "conflict";
    const editBtn2 = Array.from(container.querySelectorAll("button")).find((b) => b.textContent?.includes("Quick edit"));
    await act(async () => {
      editBtn2!.click();
    });
    const saveBtn2 = Array.from(container.querySelectorAll("button")).find((b) => b.textContent?.trim() === "Save");
    await act(async () => {
      saveBtn2!.click();
    });
    await flush();
    check(container.textContent?.includes("changed since you opened it") ?? false, "conflict displays if_rev banner");
    check(Boolean(container.querySelector("textarea.cv-wiki-editor")), "conflict keeps editor textarea open");

    // Cancel exits editing so Escape steps back from drill-in file to search.
    const cancelBtn = Array.from(container.querySelectorAll("button")).find((b) => b.textContent?.trim() === "Cancel");
    await act(async () => {
      cancelBtn!.click();
    });
    const escEvent = new win.KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    await act(async () => {
      win.dispatchEvent(escEvent);
    });
    equal(canvasSnapshot().tabs.find((t) => t.id === canvasSnapshot().active)?.wiki?.mode, "search", "Escape steps back from drill-in file to search");

    // Folder mode lists back-to-upper-folder (`..`) as first item and supports Cite in chat inside WikiViewBody.
    setComposerRefs("home", []);
    openWikiView({ mode: "folder", path: "global/runbooks" });
    await act(async () => {
      root.render(renderActiveTab());
    });
    await flush();
    check(container.textContent?.includes("deploy.md") ?? false, "folder mode renders deploy.md entry");
    const folderRows = container.querySelectorAll('ul[aria-label="Folder contents"] > li');
    check(folderRows.length === 2, "folder mode renders '..' plus child row");
    const firstUpBtn = folderRows[0]?.querySelector("button[data-wiki-up]") as HTMLButtonElement | null;
    check(Boolean(firstUpBtn), "first item in non-root folder list is '..' back-to-upper button");
    check(
      Boolean(firstUpBtn?.textContent?.includes("..") && firstUpBtn?.textContent?.includes("global")),
      "first '..' row shows parent folder label",
    );
    const bodyCiteBtn = Array.from(container.querySelectorAll("button")).find((b) => b.textContent?.includes("Cite in chat"));
    check(Boolean(bodyCiteBtn), "WikiViewBody renders Cite in chat button");
    await act(async () => {
      bodyCiteBtn!.click();
    });
    check(composerDraftState("home").refs.some((r) => r.kind === "wiki" && r.id.includes("global/runbooks")), "WikiViewBody Cite in chat attaches folder wiki ref");

    // Clicking '..' in nested folder goes to parent (`global`), then again goes to Wiki root (`""`).
    await act(async () => {
      firstUpBtn!.click();
      root.render(renderActiveTab());
    });
    await flush();
    equal(canvasSnapshot().tabs.find((t) => t.id === canvasSnapshot().active)?.wiki?.path, "global", "clicking '..' in global/runbooks navigates up to global");
    const globalUpBtn = container.querySelector('ul[aria-label="Folder contents"] > li:first-child button[data-wiki-up]') as HTMLButtonElement | null;
    check(Boolean(globalUpBtn?.textContent?.includes("Wiki")), "top-level folder '..' row targets Wiki root");
    await act(async () => {
      globalUpBtn!.click();
      root.render(renderActiveTab());
    });
    await flush();
    equal(canvasSnapshot().tabs.find((t) => t.id === canvasSnapshot().active)?.wiki?.path, "", "clicking '..' in global navigates up to Wiki root");
    equal(container.querySelector("button[data-wiki-up]"), null, "Wiki root folder list omits '..' row");
    check(container.textContent?.includes("Search wiki") ?? false, "Wiki root folder bar offers Search wiki");

    // Empty subfolder keeps '..' row as first item above the empty message, and Wiki breadcrumb returns to root folder.
    openWikiView({ mode: "folder", path: "global/empty" });
    await act(async () => {
      root.render(renderActiveTab());
    });
    await flush();
    check(Boolean(container.querySelector("button[data-wiki-up]")), "empty subfolder renders '..' row");
    check(container.textContent?.includes("This folder is empty.") ?? false, "empty subfolder still renders empty message");
    const rootCrumb = container.querySelector("nav.cv-wiki-crumbs button.cv-wiki-crumb") as HTMLButtonElement | null;
    await act(async () => {
      rootCrumb!.click();
      root.render(renderActiveTab());
    });
    await flush();
    equal(canvasSnapshot().tabs.find((t) => t.id === canvasSnapshot().active)?.wiki?.mode, "folder", "Wiki breadcrumb stays in folder mode at root");
    equal(canvasSnapshot().tabs.find((t) => t.id === canvasSnapshot().active)?.wiki?.path, "", "Wiki breadcrumb navigates to root path");

    // Pinned-rev read goes straight to /api/wiki/file?at=... (no wiki.ls lookup) and honors 404/403 historical errors.
    lsCallsForPinned = 0;
    pinnedFileCalls.length = 0;
    const pinnedTestRev = "cd".repeat(32);
    openWikiView({ mode: "file", path: "global/runbooks/pinned-check.md", rev: pinnedTestRev });
    await act(async () => {
      root.render(renderActiveTab());
    });
    await flush();
    equal(lsCallsForPinned, 0, "pinned revision read skips live wiki.ls");
    check(pinnedFileCalls.some((u) => u.includes(`at=${pinnedTestRev}`)), "pinned revision read requests ?at=<rev>");

    mode = "missing";
    openWikiView({ mode: "file", path: "global/runbooks/pinned-missing.md", rev: pinnedTestRev });
    await act(async () => {
      root.render(renderActiveTab());
    });
    await flush();
    check(container.textContent?.includes("This revision is unavailable") ?? false, "pinned 404 displays revision unavailable message");

    mode = "denied";
    openWikiView({ mode: "file", path: "global/runbooks/pinned-denied.md", rev: pinnedTestRev });
    await act(async () => {
      root.render(renderActiveTab());
    });
    await flush();
    check(container.textContent?.includes("Access unavailable") ?? false, "pinned 403 displays access unavailable message");
    mode = "ok";

    // Capture-phase /wiki/... link interception inside .cv-wiki-reader keeps navigation inside Canvas.
    openWikiView({ mode: "file", path: "global/policies/refund-policy.md", rev: null });
    await act(async () => {
      root.render(renderActiveTab());
    });
    await flush();
    await flush();
    const readerBox = container.querySelector<HTMLDivElement>(".cv-wiki-reader");
    check(Boolean(readerBox), "renders .cv-wiki-reader container");
    let bubbleReachedAnchor = false;
    const probeAnchor = document.createElement("a");
    probeAnchor.setAttribute("href", "/wiki/global/runbooks/deploy.md#Rollback");
    probeAnchor.textContent = "Deploy Runbook";
    probeAnchor.addEventListener("click", () => {
      bubbleReachedAnchor = true;
    });
    readerBox!.appendChild(probeAnchor);
    await act(async () => {
      probeAnchor.click();
    });
    check(!bubbleReachedAnchor, "onClickCapture intercepts internal /wiki link before child bubble");
    const navigatedTab = canvasSnapshot().tabs.find((t) => t.id === canvasSnapshot().active);
    equal(
      [navigatedTab?.wiki?.path, navigatedTab?.wiki?.section, navigatedTab?.wiki?.rev],
      ["global/runbooks/deploy.md", "Rollback", null],
      "internal /wiki link switches Canvas tab in place",
    );

    // HTML upload (text/html) must render safe download card instead of calling wiki.file() as JSON.
    openWikiView({ mode: "file", path: "global/runbooks/legacy.html" });
    await act(async () => {
      root.render(renderActiveTab());
    });
    await flush();
    check(container.textContent?.includes("Inline preview is disabled for this file type") ?? false, "HTML file renders safe download card");

    // pausePrivateReads closes wiki tabs cleanly.
    check(canvasSnapshot().tabs.some((t) => Boolean(t.wiki)), "wiki tab open before pause");
    pausePrivateReads();
    equal(canvasSnapshot().tabs.some((t) => Boolean(t.wiki)), false, "pausePrivateReads clears wiki tabs");
  } finally {
    root.unmount();
    container.remove();
    resetPrivateSession();
    globalThis.fetch = origFetch;
  }

  console.log("wikiCanvasCards tests passed");
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
