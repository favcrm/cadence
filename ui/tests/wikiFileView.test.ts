import type * as ReactModule from "react";
import type * as ReactDomClient from "react-dom/client";
import type * as PagePaneModule from "../src/features/wiki/PagePane";
import type { WikiPage } from "../src/features/wiki/api";
import type * as NavigationModule from "../screen-ui/src/navigation";
import type * as HostNavigationModule from "../src/ui/hostNavigation";
import type { Window as TestWindow } from "happy-dom";

declare function require<T = unknown>(name: string): T;

function expect(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}

async function main() {
  const { Window } = require<{ Window: new (options: { url: string }) => TestWindow }>("happy-dom");
  const win = new Window({ url: "http://localhost/wiki/global/radar.JSON" });
  for (const name of ["window", "document", "navigator", "Node", "HTMLElement", "Event", "location", "history"] as const) {
    Object.defineProperty(globalThis, name, { value: name === "window" ? win : win[name], configurable: true });
  }
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true, configurable: true });
  const copies: string[] = [];
  let denied = false;
  Object.defineProperty(win.navigator, "clipboard", { value: { async writeText(text: string) {
    if (denied) throw new Error("denied");
    copies.push(text);
  } } });
  const React = require<typeof ReactModule>("react");
  const { createRoot } = require<typeof ReactDomClient>("react-dom/client");
  const PagePane = require<typeof PagePaneModule>("../src/features/wiki/PagePane").default;
  const { NavigationProvider } = require<typeof NavigationModule>("../screen-ui/src/navigation");
  const { hostNavigation } = require<typeof HostNavigationModule>("../src/ui/hostNavigation");
  const host = document.createElement("main");
  document.body.append(host);
  const root = createRoot(host);
  const page = { kind: "page", path: "global/radar.JSON", rev: "a".repeat(64) } as const;
  const render = (value: WikiPage) => React.act(async () => root.render(React.createElement(NavigationProvider, {
    adapter: hostNavigation,
    children: React.createElement(PagePane, { page: value, navHref: (route) => `/wiki/${"path" in route ? route.path ?? "" : ""}`, readOnly: true, hosted: true }),
  })));
  const region = () => host.querySelector('[role="region"][aria-label="File source"]');
  const findButton = (label: string) => [...host.querySelectorAll("button")].find((item) => item.textContent === label);
  const clickCopy = () => React.act(async () => {
    const button = findButton("Copy raw");
    expect(button, "admitted text has a Copy raw button");
    button.click();
  });
  try {
    const literal = '\uFEFF{\r\n\t"link": "https://example.test",\r\n\t"literal": "<b>`hello`</b>",\r\n} bad\r\n';
    await render({ ...page, text: literal });
    expect(host.querySelector("h1")?.textContent === "radar.JSON", "source title keeps the actual extension");
    expect(region()?.querySelectorAll("code").length === 4, "CRLF is one line boundary; terminal newline adds no row");
    expect(!region()?.querySelector("a, b, p"), "literal URLs and markup are never rendered as HTML or links");
    expect(region()?.querySelector("code")?.textContent === "\uFEFF{", "literal BOM remains in the supplied string");
    const wrap = host.querySelector<HTMLInputElement>('input[type="checkbox"]');
    expect(wrap && !wrap.checked, "source opens unwrapped");
    await React.act(async () => wrap.click());
    expect(region()?.hasAttribute("data-wrap"), "wrap changes presentation");
    expect([...host.querySelectorAll("a")].every((a) => a.textContent !== "Edit"), "read-only users cannot edit");
    await clickCopy();
    expect(copies[0] === literal, "copy returns the full, unnormalized supplied text");
    denied = true;
    await clickCopy();
    expect(host.querySelector('[role="status"]')?.textContent?.includes("Could not copy"), "clipboard denial is reported, not success");
    denied = false;

    await render({ ...page, text: '{\n  "name"\r\n \n  : "Ada"\n}' });
    expect(region()?.querySelector(".wk-source-key")?.textContent === '"name"', "a key is highlighted even when its colon is on a later line");
    expect(region()?.querySelector(".wk-source-string")?.textContent === '"Ada"', "the value keeps string highlighting");

    const long = "a".repeat(131071) + "🚀" + " never rendered";
    await render({ ...page, rev: "b".repeat(64), text: long });
    expect(region()?.querySelector("code")?.textContent === "a".repeat(131071), "preview does not split a surrogate pair");
    expect(!host.querySelector<HTMLInputElement>('input[type="checkbox"]')?.checked, "new revision opens unwrapped");
    expect(host.textContent?.includes("Showing the first part of this file"), "truncated source is labeled");
    await clickCopy();
    expect(copies[1] === long, "copy after truncating includes the omitted suffix");

    const many = "first\r" + "body\n".repeat(1999) + "line 2001";
    await render({ ...page, path: "global/run.LOG", text: many });
    expect(region()?.querySelectorAll("code").length === 2000 && !region()?.textContent?.includes("line 2001"), "lone CR and LF both count against the visible line limit");
    expect(!host.querySelector('[role="status"]')?.textContent, "switching files clears earlier copy feedback");
    await render({ ...page, path: "global/empty.txt", historical: true, text: "" });
    expect(host.textContent?.includes("This file is empty.") && !findButton("Copy raw"), "empty pinned text is distinct from unavailable text");
    await render({ ...page, historical: true });
    expect(host.textContent?.includes("This board cannot serve this file’s historical bytes.") && !findButton("Copy raw") && !findButton("Download original"), "no source actions for missing hosted historical bytes");
    await render({ ...page, path: "global/readme.md", text: "# Main\n\n## Setup\n\nText.\n" });
    expect(host.querySelector("h2")?.textContent === "Setup" && !findButton("Copy raw"), "Markdown retains its rendered reader");
  } finally {
    await React.act(async () => root.unmount());
  }
}

void main().then(() => console.log("wiki file view checks passed")).catch((error: unknown) => {
  console.error(error);
  (globalThis as typeof globalThis & { process: { exitCode: number } }).process.exitCode = 1;
});
