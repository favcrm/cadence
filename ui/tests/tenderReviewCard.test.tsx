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
  let result = () => Response.json({ error: { code: "not_implemented" } }, { status: 501 });
  const getRequests: string[] = [];
  globalThis.fetch = async (input) => {
    getRequests.push(String(input));
    return result();
  };
  const render = (id: string) => React.act(async () => {
    root.render(<React.StrictMode><LocaleProvider><TenderReviewCard key={id} id={id} files={[]} readOnly={false}
      evidenceHref="#evidence" onWrite={() => { throw new Error("Unexpected mutation"); }} onRefresh={() => {}} /></LocaleProvider></React.StrictMode>);
  });
  try {
    await render("OLD-1");
    requireState(getRequests.some((url) => url.endsWith("/api/issues/OLD-1/tender-review")), "older issue was not probed");
    requireState(!box.querySelector("section"), "an unsupported review route must not show a broken card");

    result = () => Response.json(fixture);
    await render("NEW-1");
    requireState(box.textContent?.includes(fixture.reference), "the real review reference was not shown");
    requireState(box.textContent?.includes(fixture.actions[0].label), "the sourced rate action was not shown");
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
  }
})();
