declare function require(name: string): any;
export {};

function ok(cond: unknown, why: string): void {
  if (!cond) throw new Error(`failed: ${why}`);
}
function equal<T>(a: T, e: T, why: string): void {
  if (JSON.stringify(a) !== JSON.stringify(e)) {
    throw new Error(`${why}: expected ${JSON.stringify(e)}, got ${JSON.stringify(a)}`);
  }
}

function run() {
  const { Window } = require("happy-dom");
  const win = new Window({ url: "http://localhost/" });
  for (const name of [
    "window",
    "document",
    "Node",
    "Element",
    "HTMLElement",
    "HTMLButtonElement",
    "SVGElement",
    "navigator",
    "MutationObserver",
    "ResizeObserver",
    "Event",
    "MouseEvent",
    "KeyboardEvent",
    "location",
    "history",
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
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });

  const loader = require("module");
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.apply(this, arguments);
  };

  const React = require("react") as typeof import("react");
  const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
  const { LocaleTextProvider } = require("../src/lib/localeText") as typeof import("../src/lib/localeText");
  const canvasStore = require("../src/features/canvas/canvasStore") as typeof import("../src/features/canvas/canvasStore");
  const PdfOverlayDrawer = (require("../src/features/canvas/PdfOverlayDrawer") as typeof import("../src/features/canvas/PdfOverlayDrawer")).default;

  // 1. canvasStore pdfOverlay lifecycle
  canvasStore.resetCanvas("c-pdf", "k", "app");
  canvasStore.openArtifact({ id: "art-1", version: 1, kind: "html", title: "Spec", bytes: 120 });
  const sampleBytes = new TextEncoder().encode("%PDF-1.4\n%%EOF\n").buffer;
  canvasStore.openPdfOverlay({ title: "Invoice.pdf", bytes: sampleBytes, mime: "application/pdf", fileName: "Invoice.pdf" });
  equal(canvasStore.canvasSnapshot().pdfOverlay?.title, "Invoice.pdf", "openPdfOverlay stores active overlay");
  canvasStore.closePdfOverlay();
  equal(canvasStore.canvasSnapshot().pdfOverlay, null, "closePdfOverlay clears active overlay");
  canvasStore.openPdfOverlay({ title: "Quote.pdf", bytes: sampleBytes, mime: "application/pdf" });
  canvasStore.closeDrawer();
  equal([canvasStore.canvasSnapshot().open, canvasStore.canvasSnapshot().pdfOverlay], [false, null], "closeDrawer clears pdfOverlay");

  // 2. PdfOverlayDrawer on full-height DrawerShell: portal, width toggle, overflow menu Escape ordering, scrim click, focus restore, zh-TW
  const opener = document.createElement("button");
  opener.textContent = "Open PDF";
  document.body.appendChild(opener);
  opener.focus();

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  let closedCount = 0;

  const translate = (s: string) =>
    s === "Full width"
      ? "展開至全寬"
      : s === "Default width"
        ? "預設寬度"
        : s === "Open in new tab"
          ? "在新分頁開啟"
          : s === "More actions"
            ? "更多操作"
            : s;

  const renderOverlay = (targetRoot: ReturnType<typeof createRoot>) => {
    React.act(() => {
      targetRoot.render(
        React.createElement(
          LocaleTextProvider,
          { value: translate },
          React.createElement(PdfOverlayDrawer, {
            title: "Quotation Q4.pdf",
            bytes: sampleBytes,
            fileName: "Quotation Q4.pdf",
            scope: "canvas",
            onClose: () => {
              closedCount += 1;
            },
          }),
        ),
      );
    });
  };

  renderOverlay(root);

  const dialog = document.body.querySelector<HTMLElement>('[role="dialog"][data-pdf-overlay]');
  ok(dialog, "dialog renders via DrawerShell portal");
  equal(dialog!.getAttribute("data-scrim"), "board", "uses full-board DrawerShell scrim");
  equal(dialog!.getAttribute("data-full"), null, "starts at wide default width");

  const widthBtn = dialog!.querySelector<HTMLButtonElement>(".cv-pdf-width-btn");
  ok(widthBtn, "width toggle button exists");
  equal(widthBtn!.getAttribute("aria-label"), "展開至全寬", "uses zh-TW aria-label for Full width");
  equal(widthBtn!.getAttribute("aria-pressed"), "false", "aria-pressed starts false");

  React.act(() => {
    widthBtn!.click();
  });
  equal(dialog!.getAttribute("data-full"), "true", "toggles to full viewport width");
  equal(widthBtn!.getAttribute("aria-pressed"), "true", "aria-pressed updates to true");
  equal(widthBtn!.getAttribute("aria-label"), "預設寬度", "updates toggle aria-label in zh-TW");

  // Overflow menu: Escape closes menu first without closing the drawer
  const moreBtn = dialog!.querySelector<HTMLButtonElement>(".cv-pdf-more-btn");
  ok(moreBtn, "overflow trigger button exists");
  React.act(() => {
    moreBtn!.click();
  });
  ok(dialog!.querySelector('.cv-pdf-menu-pop [role="menuitem"]'), "overflow menu opens Open in new tab item");

  let parentSawUnhandledEscape = false;
  const parentHandler = (e: KeyboardEvent) => {
    if (!e.defaultPrevented) parentSawUnhandledEscape = true;
  };
  window.addEventListener("keydown", parentHandler);
  React.act(() => {
    window.dispatchEvent(new win.KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
  });
  equal(dialog!.querySelector(".cv-pdf-menu-pop"), null, "first Escape closes overflow menu");
  equal(closedCount, 0, "first Escape does not close the drawer");

  // Second Escape marks closing & transitionend completes close without leaving Escape unhandled
  React.act(() => {
    window.dispatchEvent(new win.KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
  });
  window.removeEventListener("keydown", parentHandler);
  ok(dialog!.hasAttribute("data-closing"), "second Escape starts drawer close transition");
  React.act(() => {
    dialog!.dispatchEvent(new win.Event("transitionend", { bubbles: true }));
  });
  equal(closedCount, 1, "second Escape invokes onClose");
  equal(parentSawUnhandledEscape, false, "Escape marks event handled so parent Escape handlers stay idle");

  React.act(() => {
    root.unmount();
  });

  // Scrim click closes fresh mount & restores focus to opener on unmount
  opener.focus();
  const root2 = createRoot(host);
  renderOverlay(root2);
  const dialog2 = document.body.querySelector<HTMLElement>('[role="dialog"][data-pdf-overlay]');
  ok(dialog2, "second dialog instance renders");
  const scrim = document.body.querySelector<HTMLElement>(".s-drawer-scrim.cv-pdf-scrim");
  ok(scrim, "DrawerShell board scrim renders");
  React.act(() => {
    scrim!.click();
  });
  ok(dialog2!.hasAttribute("data-closing"), "scrim click starts drawer close transition");
  React.act(() => {
    dialog2!.dispatchEvent(new win.Event("transitionend", { bubbles: true }));
  });
  equal(closedCount, 2, "scrim click invokes onClose");

  React.act(() => {
    root2.unmount();
  });
  ok(document.activeElement === opener, "closing restores focus to triggering element");
  opener.remove();
  host.remove();
}

run();
