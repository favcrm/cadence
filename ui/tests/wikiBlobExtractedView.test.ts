import type * as ReactModule from "react";
import type * as ReactDomClient from "react-dom/client";
import type * as WikiModule from "../src/features/wiki/Wiki";
import type { WikiPage } from "../src/features/wiki/api";
import type * as NavigationModule from "../screen-ui/src/navigation";
import type * as HostNavigationModule from "../src/ui/hostNavigation";
import { assertCondition, installHostedDom } from "./hostedDom.fixture";

declare function require<T = unknown>(name: string): T;

async function main() {
  const win = installHostedDom("http://localhost/wiki/global/rate-card.pdf");
  const React = require<typeof ReactModule>("react");
  const { createRoot } = require<typeof ReactDomClient>("react-dom/client");
  const { BlobPane } = require<typeof WikiModule>("../src/features/wiki/Wiki");
  const { NavigationProvider } = require<typeof NavigationModule>("../screen-ui/src/navigation");
  const { hostNavigation } = require<typeof HostNavigationModule>("../src/ui/hostNavigation");

  const host = document.createElement("main");
  document.body.append(host);
  const root = createRoot(host);
  const originalFetch = globalThis.fetch;
  const extractedRequests: string[] = [];

  let mode: "indexed" | "empty" | "missing_endpoint" = "indexed";
  const literalExtracted = "Rate: HK$28.50/sq.ft\n<script>alert('xss')</script>\nTerms: Net 30";

  globalThis.fetch = async (input) => {
    const url = new URL(String(input), win.location.href);
    const requestedPath = url.searchParams.get("path") ?? "";
    if (url.pathname === "/api/wiki/file") {
      return new Response(new Blob([new Uint8Array([37, 80, 68, 70])], { type: "application/pdf" }), {
        status: 200,
        headers: { "content-type": "application/pdf" },
      });
    }
    if (url.pathname === "/api/wiki/extracted") {
      extractedRequests.push(requestedPath);
      if (mode === "missing_endpoint") {
        return Response.json({ error: "Not found", code: "not_found" }, { status: 404 });
      }
      if (mode === "empty") {
        return Response.json({
          path: requestedPath,
          kind: "file",
          status: "empty",
          status_reason: "scanned_image_pdf",
          extracted: "",
          rev: "b".repeat(64),
          char_count: 0,
          estimated_tokens: 0,
        });
      }
      return Response.json({
        path: requestedPath,
        kind: "file",
        status: "indexed",
        status_reason: null,
        extracted: literalExtracted,
        rev: "a".repeat(64),
        char_count: literalExtracted.length,
        estimated_tokens: Math.ceil(literalExtracted.length / 4),
      });
    }
    throw new Error(`Unexpected fetch ${url.pathname}`);
  };

  const render = (page: WikiPage) =>
    React.act(async () => {
      root.render(
        React.createElement(NavigationProvider, {
          adapter: hostNavigation,
          children: React.createElement(BlobPane, {
            page,
            blob: "pdf",
            navHref: (route) => `/wiki/${"path" in route ? (route.path ?? "") : ""}`,
            hosted: true,
          }),
        }),
      );
    });

  const findTab = (label: string) =>
    [...host.querySelectorAll('[role="tab"]')].find((el) => el.textContent === label) as HTMLButtonElement | undefined;

  try {
    mode = "indexed";
    await render({
      kind: "file",
      path: "global/rate-card.pdf",
      mime: "application/pdf",
      size: 1200,
      rev: "a".repeat(64),
      status: "indexed",
    });

    const originalTab = findTab("Original preview");
    const botTab = findTab("Bot view");
    assertCondition(Boolean(originalTab && botTab), "hosted BlobPane renders Original and Bot view tabs");
    assertCondition(originalTab?.getAttribute("aria-selected") === "true", "Original preview is selected initially");

    await React.act(async () => {
      botTab?.click();
    });

    assertCondition(extractedRequests.includes("global/rate-card.pdf"), "clicking Bot view queries /api/wiki/extracted");
    const region = host.querySelector('[role="region"][aria-label="Extracted text"]');
    assertCondition(Boolean(region), "Extracted text WikiSourcePreview region renders");
    assertCondition(region?.textContent?.includes("Rate: HK$28.50/sq.ft"), "extracted slice text is shown");
    assertCondition(!region?.querySelector("script"), "literal script tag in extracted text is escaped, not executed");
    assertCondition(host.textContent?.includes(`${literalExtracted.length} chars`), "char count metadata renders");

    mode = "empty";
    await render({
      kind: "file",
      path: "global/scanned-boq.pdf",
      mime: "application/pdf",
      size: 4096,
      rev: "b".repeat(64),
      status: "empty",
      status_reason: "scanned_image_pdf",
    });

    const warnNote = host.querySelector('[role="note"].wk-note.warn');
    assertCondition(Boolean(warnNote), "empty extraction status renders OCR warning banner");
    assertCondition(
      warnNote?.textContent?.includes("scanned_image_pdf") &&
        warnNote?.textContent?.includes("Bots cannot read text from this file yet."),
      "OCR banner surfaces clear guidance and status_reason",
    );

    mode = "missing_endpoint";
    await React.act(async () => {
      findTab("Bot view")?.click();
    });
    assertCondition(
      host.textContent?.includes("Extracted bot view is unavailable on this board."),
      "404 from /api/wiki/extracted renders graceful unavailable note",
    );
  } finally {
    globalThis.fetch = originalFetch;
    await React.act(async () => root.unmount());
  }
}

void main()
  .then(() => console.log("wiki blob extracted view checks passed"))
  .catch((error: unknown) => {
    console.error(error);
    (globalThis as typeof globalThis & { process: { exitCode: number } }).process.exitCode = 1;
  });
