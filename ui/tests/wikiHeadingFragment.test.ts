import type * as ReactModule from "react";
import type * as ReactDomClient from "react-dom/client";
import type * as PageTextModule from "../src/features/wiki/PageText";
import type * as WikiReaderModule from "../src/features/wiki/WikiReader";
import type * as LocationModule from "../src/lib/useLocation";
import type { Window as TestWindow } from "happy-dom";
import type * as NavigationModule from "../screen-ui/src/navigation";
import type * as HostNavigationModule from "../src/ui/hostNavigation";

declare function require<T = unknown>(name: string): T;

function equal(actual: unknown, expected: unknown, what: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`${what}: expected ${e}, got ${a}`);
}

// CAD-1917 item 3: `page.md#heading` opens the target at that heading — the
// rendered heading carries a stable id and is scrolled into view, on a direct
// load, after an in-app navigation, and on a later hash change in the same page.
async function main() {
  const { Window } = require<{ Window: new (options: { url: string }) => TestWindow }>("happy-dom");
  const win = new Window({ url: "http://localhost/wiki/global/book/target.md#target-heading" });
  for (const name of ["window", "document", "navigator", "Node", "HTMLElement", "Event", "location", "history"] as const) {
    Object.defineProperty(globalThis, name, { value: name === "window" ? win : win[name], configurable: true });
  }
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true, configurable: true });
  const loader = require<{ prototype: { require: (this: unknown, id: string) => unknown } }>("module");
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    return originalRequire.call(this, id);
  };
  const React = require<typeof ReactModule>("react");
  const { createRoot } = require<typeof ReactDomClient>("react-dom/client");
  const PageText = require<typeof PageTextModule>("../src/features/wiki/PageText").default;
  const WikiReader = require<typeof WikiReaderModule>("../src/features/wiki/WikiReader").default;
  const { NavigationProvider } = require<typeof NavigationModule>("../screen-ui/src/navigation");
  const { hostNavigation } = require<typeof HostNavigationModule>("../src/ui/hostNavigation");
  const reader = (props: ReactModule.ComponentProps<typeof WikiReader>) => React.createElement(
    NavigationProvider, { adapter: hostNavigation, children: React.createElement(WikiReader, props) },
  );
  const { navigate } = require<typeof LocationModule>("../src/lib/useLocation");
  const scrolled: string[] = [];
  (win.HTMLElement.prototype as unknown as { scrollIntoView: () => void }).scrollIntoView = function (this: { id: string }) {
    scrolled.push(this.id);
  };
  const host = document.createElement("article");
  document.body.appendChild(host);
  const root = createRoot(host);
  const text = "# Target page\n\nintro\n\n## Target heading\n\nbody\n\n## Target heading\n\nagain\n\n## Other, one!\n";
  try {
    await React.act(async () => root.render(React.createElement(PageText, { path: "global/book/target.md", text })));
    const ids = [...host.querySelectorAll("h1,h2")].map((h) => h.id);
    equal(ids, ["user-content-target-page", "user-content-target-heading", "user-content-target-heading-1", "user-content-other-one"], "heading ids");
    equal(scrolled, ["user-content-target-heading"], "direct load scrolls to the heading");
    await React.act(async () => navigate("/wiki/global/book/target.md#other-one"));
    equal(scrolled[scrolled.length - 1], "user-content-other-one", "same-page navigation scrolls");
    await React.act(async () => navigate("/wiki/global/book/target.md#missing"));
    equal(scrolled.length, 2, "an unknown fragment scrolls nothing");

    // Every id is unique whatever the order; each heading is addressable by its own id.
    const idsOf = async (md: string) => {
      await React.act(async () => root.render(React.createElement(PageText, { path: "global/book/dups.md", text: md })));
      return [...host.querySelectorAll("h1,h2")].map((h) => h.id);
    };
    equal(await idsOf("# Foo\n\n## Foo\n\n## Foo-1\n"), ["user-content-foo", "user-content-foo-1", "user-content-foo-1-1"], "Foo, Foo, Foo-1");
    equal(await idsOf("## Foo-1\n\n## Foo\n\n# Foo\n"), ["user-content-foo-1", "user-content-foo", "user-content-foo-2"], "reversed");
    equal(await idsOf("## \u{1F680}\n\n## ok\n"), ["", "user-content-ok"], "an emoji-only heading gets no id");

    // No hash, an empty hash, a malformed hash or a slug-less hash never look anything up.
    const before = scrolled.length;
    for (const hash of ["", "#", "#%", "#%F0%9F%9A%80"]) {
      win.history.replaceState({}, "", "/wiki/global/book/dups.md" + hash);
      await React.act(async () => navigate("/wiki/global/book/dups.md" + hash));
      await React.act(async () => root.render(React.createElement(PageText, { path: "global/book/dups.md", text: "## \u{1F680}\n\n## Foo\n" })));
    }
    equal(scrolled.length, before, "no scroll without a usable hash");

    const header = (title: string | undefined, id: string | undefined) =>
      React.createElement("h1", { id }, title ?? "Fallback");
    win.history.replaceState({}, "", "/wiki/global/book/target.md#target-heading");
    await React.act(async () => root.render(reader({ path: "global/book/target.md", text, header })));
    equal(host.querySelector('.wk-outline a[aria-current="location"]')?.getAttribute("href"), "/wiki/global/book/target.md#target-heading", "direct load selects the section in the outline");
    await React.act(async () => navigate("/wiki/global/book/target.md#missing"));
    equal(host.querySelector('.wk-outline a[aria-current="location"]'), null, "an unknown fragment clears the outline selection");

    win.history.replaceState({}, "", "/wiki?file=artifact-1&version=7#foo");
    await React.act(async () => root.render(reader({
      text: "# Foo\n\n## Foo\n\n## Foo-1\n", managedTitle: "Foo", header,
    })));
    equal(host.querySelector("h1:not([hidden])")?.id, "user-content-foo", "promoted managed title retains its fragment");
    equal(host.querySelectorAll("h1").length, 1, "promoted title is not duplicated in the document");
    equal([...host.querySelectorAll("h2")].map((h) => h.id), ["user-content-foo-1", "user-content-foo-1-1"], "promoted title reserves its slug");
    equal(host.querySelector("nav a")?.getAttribute("href"), "/wiki?file=artifact-1&version=7#foo-1", "outline preserves managed version");
    await React.act(async () => root.render(reader({
      text: "# Different\n\nBody text.\n", managedTitle: "Foo", header,
    })));
    equal(host.querySelector("article")?.querySelector("h1")?.textContent, "Different", "different managed heading remains visible");
    equal(host.querySelectorAll("nav").length, 0, "one body heading has no outline");
    await React.act(async () => root.render(reader({
      text: "# **Rich title**\n\n## Body\n", path: "global/book/dups.md", header,
    })));
    equal(host.querySelector("article")?.querySelector("h1")?.textContent, "Rich title", "rich heading is not promoted");
    const issueTitle = "CAD-2988 rollout";
    await React.act(async () => root.render(reader({
      text: `# ${issueTitle}\n\n## Run <task>\n\n## 復原步驟\n\n## ![Recovery diagram](https://example.invalid/diagram.png)\n\nA footnote.[^note]\n\n[^note]: Details.\n`,
      managedTitle: issueTitle, header,
    })));
    equal(host.querySelectorAll("h1").length, 1, "a plain title with an automatic issue link is still promoted");
    equal(host.querySelector("h1")?.textContent, issueTitle, "the authoritative managed title is retained");
    equal(host.querySelector("h1")?.id, "user-content-cad-2988-rollout", "promoted issue title retains its fragment");
    equal(Array.from(host.querySelectorAll(".wk-outline a"), (link) => link.getAttribute("href")), [
      "/wiki?file=artifact-1&version=7#run-task",
      "/wiki?file=artifact-1&version=7#%E5%BE%A9%E5%8E%9F%E6%AD%A5%E9%A9%9F",
      "/wiki?file=artifact-1&version=7#recovery-diagram",
    ], "fragments use rendered text and Unicode, exclude the generated footnote label");
    const outlineLink = host.querySelector<HTMLAnchorElement>(".wk-outline a");
    await React.act(() => outlineLink?.click());
    equal(document.activeElement?.id, "user-content-run-task", "outline activation focuses the heading");
    equal(location.hash, "#run-task", "outline activation navigates to the existing fragment");
    const disclosure = host.querySelector<HTMLDetailsElement>(".wk-outline-mobile")!;
    disclosure.open = true;
    const recovery = disclosure.querySelectorAll<HTMLAnchorElement>("a")[1];
    await React.act(() => recovery.click());
    equal(disclosure.open, false, "mobile outline closes after a heading is selected");
    equal(document.activeElement?.id, "user-content-復原步驟", "focus leaves the closed disclosure for the heading");
    equal(location.search, "?file=artifact-1&version=7", "heading navigation preserves the managed file version");
    equal(
      [...host.querySelectorAll('nav a[aria-current="location"]')].map((link) => link.getAttribute("href")),
      [recovery.getAttribute("href"), recovery.getAttribute("href")],
      "both outlines share the selected fragment",
    );

    const version = "/wiki?file=artifact-1&version=7";
    const collisionText = [
      "## user-content-fn-note", "ASCII ref.[^note]",
      "## user-content-fn-復原", "Unicode ref.[^復原] Again.[^復原]",
      "## user-content-fnref-復原", "A return-link collision.",
      "## footnote-label", "An authored heading.",
      "## fn-note", "This heading must not share a DOM ID with the note.",
      "## Ordinary", "A regular ref.[^regular]",
      "[^note]: ASCII note.\n[^復原]: Unicode note.\n[^regular]: Regular note.",
    ].join("\n\n");
    const selected = () => [...host.querySelectorAll('nav a[aria-current="location"]')].map((anchor) => anchor.textContent);
    win.history.replaceState({}, "", `${version}#user-content-fn-note`);
    await React.act(async () => root.render(reader({ text: collisionText, header })));
    equal(selected(), ["user-content-fn-note", "user-content-fn-note"], "a legacy shared URL still selects the authored heading");
    equal(scrolled.at(-1), "user-content-user-content-fn-note", "the legacy shared URL scrolls to its historical target");
    const outlineLinks = [...host.querySelectorAll<HTMLAnchorElement>(".wk-outline a")];
    for (const [index, fragment, title] of [
      [0, "user-content-fn-note", "user-content-fn-note"],
      [1, "user-content-fn-%E5%BE%A9%E5%8E%9F", "user-content-fn-復原"],
      [3, "footnote-label", "footnote-label"],
      [4, "fn-note", "fn-note"],
    ] as const) {
      equal(outlineLinks[index].getAttribute("href"), `${version}#${fragment}`, "the authored heading keeps its canonical URL");
      await React.act(() => outlineLinks[index].click());
      equal(selected(), [title, title], "both outlines select the heading rather than a generated footnote");
      equal(document.activeElement?.id, `user-content-${title}`, "the activated heading gets focus");
      equal(scrolled.at(-1), document.activeElement?.id, "scroll and focus land on the same heading");
    }

    const refs = host.querySelectorAll<HTMLAnchorElement>("a[data-footnote-ref]");
    const notes = host.querySelectorAll("[data-footnotes] li[id]");
    for (const [index, noteIndex] of [[0, 0], [1, 1], [2, 1], [3, 2]] as const) {
      await React.act(() => refs[index].click());
      equal(location.search, "?file=artifact-1&version=7", "footnote activation keeps the exact managed version");
      equal(selected(), [], "a footnote never marks an authored heading");
      equal(scrolled.at(-1), notes[noteIndex].id, "the rendered footnote link opens its exact ASCII or Unicode note");
    }
    equal(refs[3].getAttribute("href"), `${version}#user-content-fn-regular`, "an unambiguous note keeps its original URL");
    const unicodeBackLinks = notes[1].querySelectorAll<HTMLAnchorElement>("a[data-footnote-backref]");
    for (const index of [0, 1] as const) {
      await React.act(() => unicodeBackLinks[index].click());
      equal(selected(), [], "a footnote return link does not select an unrelated heading");
      equal(scrolled.at(-1), refs[index + 1].id, "each return link scrolls to its own reference");
    }

    const copiedNote = refs[0].getAttribute("href")!;
    await React.act(async () => navigate(copiedNote));
    const beforeRevision = scrolled.length;
    await React.act(async () => root.render(reader({ text: "## Start\n\nA note.[^note]\n\n[^note]: Kept.", header })));
    equal(scrolled.slice(beforeRevision), [host.querySelector("[data-footnotes] li[id]")?.id], "a copied note link survives after its collision disappears");
    const beforeRemoval = scrolled.length;
    await React.act(async () => root.render(reader({ text: "## footnoteuser-content-fn-note\n\nUnrelated.\n\n## Other", header })));
    equal(selected(), [], "a removed note’s reserved URL cannot select an unrelated heading");
    equal(scrolled.length, beforeRemoval, "a removed note’s URL does not scroll to another target");

    win.history.replaceState({}, "", `${version}#footnote:%20setup`);
    await React.act(async () => root.render(reader({ text: "## Footnote: setup\n\nSetup details.\n\n## Other", header })));
    equal(selected(), ["Footnote: setup", "Footnote: setup"], "a human-authored bookmark is not mistaken for a generated note URL");
    equal(scrolled.at(-1), "user-content-footnote-setup", "the historical heading fragment still scrolls");
  } finally {
    await React.act(async () => root.unmount());
    loader.prototype.require = originalRequire;
  }
}

void main().then(() => console.log("wiki heading fragment checks passed")).catch((error: unknown) => {
  console.error(error);
  (globalThis as typeof globalThis & { process: { exitCode: number } }).process.exitCode = 1;
});
