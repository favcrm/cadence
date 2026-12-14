/// <reference lib="es2024.promise" />
import type * as BrowserDOM from "happy-dom";
import type * as ReactModule from "react";
import type * as ReactDOMClient from "react-dom/client";
import type * as TenderReviewModule from "../src/features/issues/TenderReviewCard";
import type * as LocaleModule from "../src/lib/locale";

declare function require(name: string): unknown;

const { Window } = require("happy-dom") as typeof BrowserDOM;
const win = new Window({ url: "http://localhost/" });
for (const name of ["window", "document", "Node", "Element", "HTMLElement", "navigator", "Event", "MouseEvent", "location"] as const) {
  Object.defineProperty(globalThis, name, { configurable: true, value: name === "window" ? win : win[name] });
}
Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });

const React = require("react") as typeof ReactModule;
const { createRoot } = require("react-dom/client") as typeof ReactDOMClient;
const { TenderReviewCard } = require("../src/features/issues/TenderReviewCard") as typeof TenderReviewModule;
const { LocaleProvider } = require("../src/lib/locale") as typeof LocaleModule;
const { readFileSync } = require("node:fs") as { readFileSync(path: string, encoding: "utf8"): string };
// Byte-for-byte copy of the AgenticOS provider's synthetic wire fixture.
const fixture = JSON.parse(readFileSync("tests/fixtures/tender-review.contract.json", "utf8"));
const box = document.createElement("div");
document.body.appendChild(box);
const root = createRoot(box);

function requireState(value: unknown, message: string): asserts value {
  if (!value) throw new Error(message);
}

void (async () => {
  const original = globalThis.fetch;
  const originalAnchorClick = win.HTMLAnchorElement.prototype.click;
  const savedNames: string[] = [];
  win.HTMLAnchorElement.prototype.click = function () { savedNames.push(this.download); };
  let result = () => Response.json({ error: { code: "not_implemented" } }, { status: 501 });
  const getRequests: string[] = [];
  globalThis.fetch = async (input) => {
    getRequests.push(String(input));
    return result();
  };
  const render = (id: string, readOnly = false) => React.act(async () => {
    root.render(<React.StrictMode><LocaleProvider><TenderReviewCard key={id} id={id} files={[]} readOnly={readOnly}
      evidenceHref="#evidence" onWrite={() => { throw new Error("Unexpected mutation"); }} onRefresh={() => {}} /></LocaleProvider></React.StrictMode>);
  });
  try {
    await render("OLD-1");
    requireState(getRequests.some((url) => url.endsWith("/api/issues/OLD-1/tender-review")), "older issue was not probed");
    requireState(!box.querySelector("section"), "an unsupported review route must not show a broken card");

    const { summary: _summary, ...legacy } = fixture;
    result = () => Response.json(legacy);
    await render("LEGACY-1");
    requireState(!box.textContent?.includes("Review & Download"), "old server unexpectedly offered a download");
    requireState(box.textContent?.includes("Current draft files"), "old server lost its files");

    result = () => Response.json({ ...fixture, status: "stale" });
    await render("STALE-1");
    const staleButton = [...box.querySelectorAll("button")].find((control) => control.textContent === "Download client drafts");
    requireState(staleButton?.disabled, "stale review allowed a download");
    const count = getRequests.length;
    await React.act(async () => staleButton.click());
    requireState(getRequests.length === count, "stale download issued a request");
    requireState(box.textContent?.includes("Download unavailable while sources are stale"), "stale refusal guidance missing");

    result = () => Response.json(fixture);
    await render("NEW-1", true);
    requireState(box.textContent?.includes(fixture.reference), "the real review reference was not shown");
    requireState(box.textContent?.includes(fixture.actions[0].label), "the sourced rate action was not shown");
    requireState(box.textContent?.includes(fixture.summary.deadline.date) && box.textContent?.includes(fixture.summary.deadline.time) && box.textContent?.includes(fixture.summary.deadline.source), "deadline source was not shown");
    requireState(box.textContent?.includes(fixture.summary.payment.text), "sourced payment was not shown");
    requireState(box.textContent?.includes("HKD Unresolved"), "unresolved base was not shown");
    requireState(box.textContent?.includes("not blocking") && box.textContent?.includes("private checklist and PDF attachments are not included"), "optional and private-export guidance was not shown");
    const download = [...box.querySelectorAll("button")].find((control) => control.textContent === "Download client drafts");
    requireState(download && !download.disabled, "read-only viewer could not download a current draft");
    result = () => new Response(new Uint8Array([80, 75, 3, 4]), { headers: { "Content-Type": "application/zip" } });
    await React.act(async () => download.click());
    requireState(savedNames.length === 1 && savedNames[0] === "client-drafts-v1.zip", "current revision ZIP was not saved");
    result = () => Response.json({ error: { code: "draft_files_unavailable", message: "Presentation unavailable." } }, { status: 404 });
    await React.act(async () => download.click());
    requireState(box.querySelector('[role="alert"]')?.textContent?.includes("Presentation unavailable."), "a missing draft did not explain the refusal");
    requireState(box.textContent?.includes(fixture.reference) && savedNames.length === 1, "a missing draft hid the review or saved a file");
    result = () => Response.json({ error: { code: "stale", message: "stale" } }, { status: 409 });
    await React.act(async () => download.click());
    requireState(getRequests.some((url) => url.endsWith("/api/issues/NEW-1/tender-review/client-drafts?revision=1")), "download did not request the active revision");
    requireState(savedNames.length === 1, "a refused download saved a file");
    requireState(download.disabled && box.textContent?.includes("Drafts changed or sources are stale"), "409 did not require a recheck");
    const refresh = () => React.act(async () => {
      const button = [...box.querySelectorAll("button")].find((control) => control.textContent === "Recheck sources");
      requireState(button, "missing recheck control");
      button.click();
    });
    result = () => Response.json({ error: { code: "capability_unavailable", message: "Try again" } }, { status: 503 });
    await refresh();
    requireState(box.querySelector('[role="alert"]')?.textContent?.includes("Try again"), "a real read failure was hidden");
    requireState(box.textContent?.includes(fixture.reference), "transient failure discarded the last review");

    result = () => Response.json({ error: { code: "membership_changed" } }, { status: 403 });
    await refresh();
    requireState(!box.textContent?.includes(fixture.reference), "revocation left the private reference visible");
    requireState(!box.textContent?.includes(fixture.actions[0].label), "revocation left the private action visible");
    requireState(!box.querySelector("form"), "revocation left a private evidence editor enabled");
  } finally {
    await React.act(async () => root.unmount());
    globalThis.fetch = original;
    win.HTMLAnchorElement.prototype.click = originalAnchorClick;
  }
})();
