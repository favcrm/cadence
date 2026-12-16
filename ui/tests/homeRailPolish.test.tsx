import { waitForDom } from "./waitForDom";
export {};
/**
 * Home Activity regressions: drawer layout, staged cards, sidebar count
 * parity, and keyboard focus restoration at desktop and narrow widths.
 */
import type * as HappyDomModule from "happy-dom";
import type * as ReactModule from "react";
import type * as ReactDomModule from "react-dom/client";
import type * as CacheModule from "../src/lib/cache";
import type * as TypesModule from "../src/lib/types";

declare function require(name: string): unknown;

function assert(value: unknown, why: string): asserts value {
  if (!value) throw new Error(`homeRailPolish test failed: ${why}`);
}

const cleanText = (el: Element | null): string =>
  el?.textContent?.replace(/[⁨⁩]/g, "").replace(/\s+/g, " ").trim() ?? "";

async function main() {
  const fs = require("fs") as { readFileSync: (file: string, encoding: string) => string };
  const path = require("path") as { join: (...parts: string[]) => string };
  const processMod = require("process") as { cwd: () => string; exitCode?: number };
  const { Window } = require("happy-dom") as typeof HappyDomModule;
  const win = new Window({ url: "http://localhost/" });
  for (const name of [
    "window",
    "document",
    "Node",
    "Element",
    "HTMLElement",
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
    "location",
    "history",
    "sessionStorage",
  ] as const) {
    Object.defineProperty(globalThis, name, {
      value: name === "window" ? win : (win as unknown as Record<string, unknown>)[name],
      configurable: true,
      writable: true,
    });
  }
  for (const name of ["addEventListener", "removeEventListener", "requestAnimationFrame", "cancelAnimationFrame"] as const) {
    Object.defineProperty(globalThis, name, {
      value: (win as unknown as Record<string, (...a: unknown[]) => unknown>)[name].bind(win),
      configurable: true,
    });
  }
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });

  const loader = require("module") as { prototype: { require: (id: string) => unknown } };
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.call(this, id);
  };

  const React = require("react") as typeof ReactModule;
  const { createRoot } = require("react-dom/client") as typeof ReactDomModule;
  const { LocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
  const { allowPrivateReads, pausePrivateReads, resetPrivateSession } =
    require("../src/lib/privateSession") as typeof import("../src/lib/privateSession");
  const TodoCard = (require("../src/features/home/TodoCard") as typeof import("../src/features/home/TodoCard")).default;
  const NeedsRail = (require("../src/features/home/NeedsRail") as typeof import("../src/features/home/NeedsRail")).default;
  const { stagedNeed } = require("../src/features/home/needs") as typeof import("../src/features/home/needs");
  const { parseStagedRow } = require("../src/features/decisions/stagedWrite") as typeof import("../src/features/decisions/stagedWrite");
  const { decideRoutine, resetTodoLocal, useHomeCount } =
    require("../src/features/home/todoLocal") as typeof import("../src/features/home/todoLocal");
  const { useHostedTemplatePendingCount, useHostedTemplateReview } =
    require("../src/features/templates/HostedTemplateReview") as typeof import("../src/features/templates/HostedTemplateReview");
  const { restoreDetailFocus } =
    require("../src/features/work-items/focus") as typeof import("../src/features/work-items/focus");

  const originalFetch = globalThis.fetch;

  try {
    // Drawer body padding overrides the shared unlayered drawer styles.
    const css = fs.readFileSync(path.join(processMod.cwd(), "src/styles.css"), "utf8");
    const layerStart = css.indexOf("@layer components {", css.indexOf("/* ---- CAD-574:"));
    assert(layerStart > 0, "located CAD-574 @layer components block in styles.css");
    let depth = 0;
    let layerClose = -1;
    for (let i = css.indexOf("{", layerStart); i < css.length; i++) {
      if (css[i] === "{") depth += 1;
      else if (css[i] === "}") {
        depth -= 1;
        if (depth === 0) {
          layerClose = i + 1;
          break;
        }
      }
    }
    assert(layerClose > layerStart, "located closing brace of CAD-574 @layer components block");
    const layeredCss = css.slice(layerStart, layerClose);
    const unlayeredCss = css.slice(layerClose);
    assert(
      !layeredCss.includes(".s-drawer.needsdrawer .s-drawer-body") &&
        /\.s-drawer\.needsdrawer\s*\.s-drawer-body[\s\S]*padding-inline:\s*0;[\s\S]*scrollbar-gutter:\s*auto;/m.test(unlayeredCss),
      "styles.css zeroes horizontal padding and scrollbar-gutter on .s-drawer.needsdrawer .s-drawer-body outside @layer components",
    );
    assert(
      /@media\s*\(max-width:\s*860px\)\s*\{[\s\S]*\.s-drawer\.needsdrawer\[data-scrim="board"\]\s*\.s-drawer-body\s*\{[\s\S]*padding-inline:\s*0;/m.test(unlayeredCss),
      "styles.css overrides drawer.css mobile horizontal padding on .s-drawer.needsdrawer outside @layer components",
    );
    assert(
      !/^\.rc-head\s*\{/m.test(css),
      "styles.css does not define an unscoped .rc-head rule that collides with recruit.css",
    );


    // Pending staged cards keep source and age visible.
    {
      const now = Date.now();
      const t = (s: string) => s;
      const appRow = parseStagedRow({
        id: "app-1",
        tool: "app_call",
        status: "pending",
        createdAt: now - 4 * 60_000,
        title: "Update Marlow Books",
        app: "CRM",
        target: { kind: "customer", label: "Marlow Books", id: "cus_1" },
        changes: [
          { field: "stage", label: "Stage", kind: "changed", before: "New", after: "Won" },
          { field: "owner", label: "Owner", kind: "added", after: "Ada" },
        ],
        unchanged_count: 0,
        changes_complete: true,
        args: "{}",
        origin: { via: "cli", kind: "agent", label: "Atlas" },
      })!;
      const mcpRow = parseStagedRow({
        id: "mcp-1",
        tool: "custom_mcp_effect",
        status: "pending",
        createdAt: now - 3 * 60_000,
        origin: { via: "mcp", kind: "agent", label: "Relay" },
        input: {
          connection_id: "conn_1",
          connection_name: "Linear",
          endpoint_host: "mcp.linear.app",
          tool: "create_comment",
          snapshot_revision: 2,
          args: JSON.stringify({ issue: "CAD-1" }),
          preview: {
            kind: "message",
            title: "Reply on CAD-1",
            toolkit_label: "Linear",
            account: "bot@linear",
            fields: [{ role: "body", label: "Body", value: "Ready" }],
          },
        },
      })!;

      const host = document.createElement("div");
      document.body.append(host);
      const root = createRoot(host);
      await React.act(async () => {
        root.render(React.createElement(LocaleProvider, null,
          React.createElement(
            "ul",
            null,
            React.createElement(TodoCard, { need: stagedNeed(appRow, t, now), doneText: undefined, onOpen: () => {} }),
            React.createElement(TodoCard, { need: stagedNeed(mcpRow, t, now), doneText: undefined, onOpen: () => {} }),
          ),
        ));
      });
      const cards = host.querySelectorAll('[data-need="staged_write"]');
      assert(cards.length === 2, "two staged cards rendered");
      assert(
        cleanText(cards[0]).includes("CRM") && cleanText(cards[0]).includes("4 min"),
        "app_call retains its source and age in the compact card",
      );
      assert(
        cleanText(cards[1]).includes("Linear") && cleanText(cards[1]).includes("3 min"),
        "custom_mcp_effect retains its source and age in the compact card",
      );
      await React.act(async () => { root.unmount(); });
      host.remove();
    }

    // ---- 4. Home badge parity across needs_me, routines, docs, staged, and draft templates ----
    {
      resetTodoLocal();
      resetPrivateSession();
      allowPrivateReads();

      globalThis.fetch = (async (input: unknown) => {
        const pathname = new URL(String(input), "http://localhost").pathname;
        if (pathname === "/api/templates/list") {
          return new Response(JSON.stringify({
            templates: [{
              name: "Quote",
              latest_version: 2,
              latest_approved_version: 1,
              kind: "quotation",
              source_format: "html",
              status: "draft",
              versions: [{
                name: "Quote",
                version: 2,
                based_on: 1,
                status: "draft",
                kind: "quotation",
                content_sha256: "a".repeat(64),
                source_sha256: "b".repeat(64),
                approved_source: null,
                created: 1,
              }],
            }],
          }), { headers: { "Content-Type": "application/json" } });
        }
        return new Response(JSON.stringify({ actions: [] }), { headers: { "Content-Type": "application/json" } });
      }) as typeof fetch;

      const overviewData: TypesModule.Overview = {
        needs_me: [
          {
            kind: "blocked",
            audience: "operator",
            title: "CAD-1 blocked",
            age: 60,
            project: "cadence",
            command: "cadence",
            subject: { kind: "issue", id: "CAD-1" },
          },
        ],
        document_follow_ups: {
          status: "ready",
          pending: [{
            id: "doc-1",
            title: "Policy",
            version: 1,
            project: "cadence",
            href: "/wiki/policy",
            at: 1,
          }],
          recent: [],
        } as TypesModule.DocumentFollowUps,
        drift: { behind: false, running: "1", disk: "1" } as unknown as TypesModule.Drift,
        projects: [],
        github: { state: "ok" },
        daemon: { reachable: true },
        routine_needs: [{ id: "rt-wait", name: "Morning", status: "unapproved", approval_drift: false, approved_rev: null, approved_sha256: null } as unknown as TypesModule.Routine],
        routine_proposals: [{ id: "rt-prop", title: "Draft routine", kind: "routine_propose", proposed_by: "atlas" } as unknown as TypesModule.StagedRoutineProposal],
        routine_step_holds: [{ id: "rt-hold", routine_id: "r1", agent_alias: "atlas" } as unknown as TypesModule.RoutineRun],
        generated_at: Date.now(),
      };
      const overviewState: CacheModule.ResourceState<TypesModule.Overview> = {
        status: "ok",
        inFlight: false,
        error: null,
        asOf: Date.now(),
        data: overviewData,
      };

      let latestHomeCount = -1;
      const currentHomeCount = () => latestHomeCount;
      function Probe() {
        const other = useHomeCount(overviewData.needs_me, 0, overviewData);
        const tplCount = useHostedTemplatePendingCount();
        const review = useHostedTemplateReview({ enabled: true, canApprove: true });
        latestHomeCount = other + (overviewData.document_follow_ups?.status === "ready" ? overviewData.document_follow_ups.pending.length : 0) + tplCount;
        return React.createElement(NeedsRail, {
          overview: overviewState,
          documentFollowUps: overviewData.document_follow_ups,
          templateRail: review.rail,
          templateCount: review.pendingCount,
          templateList: review.templateList,
          readOnly: false,
        });
      }

      const host = document.createElement("div");
      document.body.append(host);
      const root = createRoot(host);
      await React.act(async () => {
        root.render(React.createElement(LocaleProvider, null, React.createElement(Probe)));
      });
      await waitForDom(() => {
        assert(cleanText(host.querySelector(".needbtn .chip")) === "6" && currentHomeCount() === 6, "template counts have loaded");
      }, 960);

      const railCountText = cleanText(host.querySelector(".needbtn .chip"));
      assert(railCountText === "6", `Activity launcher counts 1 need + 3 routines + 1 doc + 1 draft template = 6 (got "${railCountText}")`);
      assert(currentHomeCount() === 6, `sidebar count matches the launcher (got ${currentHomeCount()})`);

      await React.act(async () => { decideRoutine("rt-hold"); });
      assert(cleanText(host.querySelector(".needbtn .chip")) === "5", "Activity launcher count decrements immediately when the routine hold is decided");
      assert(currentHomeCount() === 5, "sidebar homeCount decrements in lockstep when routine hold decided");

      await React.act(async () => { pausePrivateReads(); });
      // While paused, published template count clears to 0
      assert(currentHomeCount() === 4, `pausePrivateReads clears published template count (got ${currentHomeCount()})`);

      await React.act(async () => { root.unmount(); });
      host.remove();
    }

    // ---- Focus returns to the narrow trigger or desktop Activity heading ----
    {
      const host = document.createElement("div");
      document.body.append(host);
      const rail = document.createElement("div");
      rail.className = "needsrail";
      const activityHeading = document.createElement("h2");
      activityHeading.setAttribute("data-home-activity-focus", "");
      activityHeading.tabIndex = -1;
      activityHeading.textContent = "Activity";
      rail.append(activityHeading);
      const needBtn = document.createElement("button");
      needBtn.className = "needbtn";
      needBtn.textContent = "Activity";
      host.append(rail, needBtn);

      const disconnectedCard = document.createElement("button");
      const originalFrame = globalThis.requestAnimationFrame;
      const originalTimeout = win.setTimeout;
      let frame: FrameRequestCallback | undefined;
      let timeout: (() => void) | undefined;
      Object.defineProperty(globalThis, "requestAnimationFrame", {
        value: (callback: FrameRequestCallback) => { frame = callback; return 1; },
        configurable: true,
      });
      win.setTimeout = ((callback: TimerHandler, delay?: number) => {
        assert(delay === 0 && typeof callback === "function", "focus restore schedules its zero-delay callback");
        timeout = callback as () => void;
        return 1;
      }) as typeof win.setTimeout;
      const restore = async (opener: Element) => {
        await React.act(async () => {
          restoreDetailFocus(opener);
          assert(frame, "focus restore requests a frame");
          const runFrame = frame;
          frame = undefined;
          runFrame(0);
          assert(timeout, "focus restore schedules after the frame");
          const runTimeout = timeout;
          timeout = undefined;
          runTimeout();
        });
      };

      (win as unknown as { innerWidth: number }).innerWidth = 390;
      document.body.focus();
      await restore(disconnectedCard);
      assert(document.activeElement === needBtn, "narrow Home focuses visible .needbtn when opener unmounted from .needsdrawer");

      (win as unknown as { innerWidth: number }).innerWidth = 1440;
      document.body.focus();
      await restore(disconnectedCard);
      assert(document.activeElement === activityHeading, "wide Home focuses the Activity heading, never .needbtn");

      const drawer = document.createElement("div");
      drawer.className = "needsdrawer";
      drawer.setAttribute("data-drawer", "needs");
      const close = document.createElement("button");
      close.className = "s-drawer-close";
      const drawerCard = document.createElement("button");
      drawer.append(close, drawerCard);
      host.append(drawer);
      (win as unknown as { innerWidth: number }).innerWidth = 390;
      document.body.focus();
      await restore(drawerCard);
      assert(document.activeElement === drawerCard, "connected Activity drawer card regains focus");
      drawerCard.remove();
      document.body.focus();
      await restore(drawerCard);
      assert(document.activeElement === close, "open Activity drawer close button receives fallback focus");

      const composer = document.createElement("textarea");
      host.append(composer);
      composer.focus();
      await restore(disconnectedCard);
      assert(document.activeElement === composer, "live composer focus is never stolen");

      Object.defineProperty(globalThis, "requestAnimationFrame", { value: originalFrame, configurable: true });
      win.setTimeout = originalTimeout;
      host.remove();
    }

    console.log("home rail polish checks passed");
  } finally {
    globalThis.fetch = originalFetch;
    resetTodoLocal();
    resetPrivateSession();
    loader.prototype.require = originalRequire;
    win.close();
  }
}

void main().catch((error: unknown) => {
  console.error(error);
  const processMod = require("process") as { exitCode?: number };
  processMod.exitCode = 1;
});
