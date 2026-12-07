import type * as ReactModule from "react";
import type * as ReactDomClient from "react-dom/client";
import type * as RichCardsModule from "../src/features/home/TurnRichCards";
import type * as WikiModule from "../src/features/wiki/Wiki";
import type * as MdModule from "../src/ui/Md";
import type * as NavigationModule from "../screen-ui/src/navigation";
import { assertCondition, assertEqual, installHostedDom } from "./hostedDom.fixture";
import { asEntry } from "../src/features/home/thread";
import { canvasSnapshot, resetCanvas } from "../src/features/canvas/canvasStore";
import { turnSources } from "../src/features/home/turnCards";
import { locationHref, readLocation, type Route } from "../src/lib/router";

declare function require<T>(name: string): T;

// Host wire: home-tool-trace projects `use_tool {id:"home:wiki_read",args}`
// to `wiki_read {args}` without changing the runtime's paired tool_use_id.
// wiki-tools returns its own bounded JSON envelope as the tool_result text.
const path = "projects/demo/Café guide.md";
const privatePath = "users/demo/private.md";
const retained = "ab".repeat(32);
const missing = "cd".repeat(32);
const live = "ef".repeat(32);
const native = "fnv1a:0123456789abcdef";
const oldText = "The routing rule at read time.";
const liveText = "The current page has a different routing rule.";
let seq = 0;
const call = (name: string, id: string) => asEntry({
  seq: ++seq, role: "agent", kind: "tool_call", text: name, payload: { tool_use_id: id },
})!;
const result = (id: string, value: unknown, flags = {}) => asEntry({
  seq: ++seq, role: "agent", kind: "tool_result", text: JSON.stringify(value), payload: { tool_use_id: id, ...flags },
})!;
const receipt = (path: string, rev: string) => ({
  path, kind: "text", rev, text: oldText, range: { offset: 0, bytes: oldText.length, total: oldText.length },
});

async function main() {
  const win = installHostedDom("http://localhost/");
  const React = require<typeof ReactModule>("react");
  const { createRoot } = require<typeof ReactDomClient>("react-dom/client");
  const { TurnSources } = require<typeof RichCardsModule>("../src/features/home/TurnRichCards");
  const { default: Wiki } = require<typeof WikiModule>("../src/features/wiki/Wiki");
  const { default: Md } = require<typeof MdModule>("../src/ui/Md");
  const { NavigationProvider } = require<typeof NavigationModule>("../screen-ui/src/navigation");
  const { act, createElement } = React;
  const host = document.createElement("main");
  document.body.appendChild(host);
  const root = createRoot(host);
  const latestCalls: Array<[string | null, string | null]> = [];
  const originalFetch = globalThis.fetch;
  globalThis.fetch = async (input) => {
    const url = new URL(String(input), win.location.href);
    const requested = url.searchParams.get("path");
    const at = url.searchParams.get("at");
    if (url.pathname === "/api/wiki/ls") return Response.json({ path: requested, kind: "dir", entries: [] });
    if (url.pathname !== "/api/wiki/file") throw new Error(`Unexpected request ${url.pathname}`);
    latestCalls.push([requested, at]);
    if (requested === privatePath) return Response.json({ code: "forbidden", message: "Private path" }, { status: 403 });
    if (at === missing) return Response.json({ code: "not_found", message: "No such retained revision" }, { status: 404 });
    return Response.json(at === retained
      ? { ...receipt(path, retained), historical: true }
      : { ...receipt(path, live), text: liveText, historical: false });
  };
  try {
    const valid = [
      call('wiki_read {"path":"projects/demo/Cafe\\u0301 guide.md"}', "old"),
      call('wiki_read {"path":"projects/demo/Café guide.md"}', "missing"),
      result("missing", receipt(path, missing)),
      result("old", receipt(path, retained)),
      call('wiki_read {"path":"users/demo/private.md"}', "revoked"),
      result("revoked", receipt(privatePath, retained)),
    ];
    const noEvidence = [
      call('wiki_search {"q":"routing"}', "search"), result("search", { matches: [receipt(path, retained)] }),
      call('wiki_list {"path":"projects/demo"}', "list"), result("list", { entries: [receipt(path, retained)] }),
      call('wiki_read {"path":"projects/demo"}', "dir"), result("dir", { kind: "dir", path: "projects/demo" }),
      call('wiki_read {"path":"users/other/private.md"}', "denied"), result("denied", "forbidden: wiki read refused", { is_error: true }),
      call('wiki_read {"path":"global/refused.md"}', "refused"), result("refused", receipt("global/refused.md", retained), { refused: true }),
      call('wiki_read {"path":"global/failed.md"}', "failed"), result("failed", receipt("global/failed.md", retained), { is_error: true }),
      call('wiki_read {"path":"global/unpaired.md"}', "pending"), result("wrong", receipt("global/unpaired.md", retained)),
      call('wiki_read {"path":"global/incomplete.md"}', "incomplete"),
      result("incomplete", { kind: "text", path: "global/incomplete.md", rev: retained }),
      call('wiki_read {"path":"global/bad-range.md"}', "bad-range"),
      result("bad-range", { ...receipt("global/bad-range.md", retained), range: { offset: 2, bytes: 2, total: 3 } }),
      call('wiki_read {"path":"global/bad-utf8-size.md"}', "bad-utf8-size"),
      result("bad-utf8-size", { ...receipt("global/bad-utf8-size.md", retained), text: "漢", range: { offset: 0, bytes: 1, total: 3 } }),
      call('wiki_read {"path":"global/malformed.md"}', "malformed"),
      asEntry({
        seq: ++seq, role: "agent", kind: "tool_result", text: "{", payload: { tool_use_id: "malformed" },
      })!,
    ];
    const sources = turnSources([...valid, ...noEvidence]);
    const eofSources = turnSources([
      call('wiki_read {"path":"global/ranged.md","offset":99}', "past-eof"),
      result("past-eof", { ...receipt("global/ranged.md", retained), text: "", range: { offset: 99, bytes: 0, total: 3 } }),
    ]);
    assertEqual(JSON.stringify(eofSources.map(({ target }) => target)), '["global/ranged.md"]', "a successful empty window past EOF still names the source");
    let destination = "";
    const nav: NavigationModule.NavigationAdapter = { href: (href) => href, navigate: (href) => { destination = href; }, modifiedClicks: "browser" };
    const wrap = (children: ReactModule.ReactNode) => createElement(NavigationProvider, { adapter: nav, children });
    const renderHome = () => act(async () => root.render(wrap(createElement(TurnSources, { sources, artifacts: [] }))));
    await renderHome();
    assertEqual(host.querySelectorAll('a[data-source-kind="wiki"]').length, 3, "only successful paired file reads produce chips");
    const navHref = (route: Route) => locationHref({ ...readLocation("/", ""), route });
    const openChip = async (expectedPath: string, rev: string) => {
      const chip = [...host.querySelectorAll<HTMLAnchorElement>('a[data-source-kind="wiki"]')]
        .find((link) => link.title === `${expectedPath} @ rev ${rev}`);
      assertCondition(chip, "chip names the returned canonical path and revision");
      const hrefAttr = chip.getAttribute("href") ?? "";
      const href = new URL(hrefAttr, win.location.href);
      const { route } = readLocation(href.pathname, href.search);
      assertCondition(route.screen === "wiki", "chip carries the canonical Wiki reader URL");
      assertEqual(route.path, expectedPath, "router decodes the canonical path without changing it");
      assertEqual(route.at, rev, "chip keeps the entire historical selector");
      resetCanvas("c", "home", "home");
      destination = "";
      await act(async () => chip.click());
      assertEqual(destination, "", "primary click opens Wiki inline in Canvas without leaving chat");
      const activeTab = canvasSnapshot().tabs.find((tab) => tab.id === canvasSnapshot().active);
      assertEqual(canvasSnapshot().open, true, "primary click opens Canvas drawer");
      assertEqual(activeTab?.wiki?.path, expectedPath, "Canvas opens exact canonical Wiki path");
      assertEqual(activeTab?.wiki?.rev, rev, "Canvas preserves pinned historical selector");
      await act(async () => root.render(wrap(createElement(Wiki, {
        route, navHref, readOnly: true, actor: "demo", onToast: () => {}, hosted: true,
      }))));
    };
    await openChip(path, retained);
    assertCondition(host.textContent?.includes(oldText) && !host.textContent?.includes(liveText), "the changed page opens at its retained text");
    await renderHome();
    await openChip(path, missing);
    assertCondition(host.textContent?.includes("This revision is unavailable") && !host.textContent?.includes(liveText), "a missing revision is disclosed, never replaced by live text");
    await renderHome();
    await openChip(privatePath, retained);
    assertCondition(host.textContent?.includes("Access unavailable") && !host.textContent?.includes(oldText), "the reader still honours a current path refusal");
    assertEqual(JSON.stringify(latestCalls), JSON.stringify([[path, retained], [path, missing], [privatePath, retained]]), "all opens request exactly their pins; none retries as live");

    await act(async () => root.render(wrap(createElement(Md, {
      text: [
        `global/native.md @ ${native} #Details`,
        `${path} @ rev ${retained} page 4`,
        `projects/demo/Team global/guide.md @ rev ${retained}`,
        `global/Team (East) projects/handbook.md @ rev ${retained}`,
        `"projects/demo/Team global/guide.md" @ rev ${retained}`,
        `[Unpinned](wiki-rev:/wiki/global/unpinned.md#pin?at=${retained})`,
      ].join("\n\n"), idTokens: true,
    }))));
    const links = [...host.querySelectorAll("a")].map((link) => link.getAttribute("href"));
    assertEqual(JSON.stringify(links), JSON.stringify([
      `/wiki/global/native.md?at=${encodeURIComponent(native)}&section=Details`,
      `/wiki/projects/demo/Caf%C3%A9%20guide.md?at=${retained}&page=4`,
      `/wiki/projects/demo/Team%20global/guide.md?at=${retained}`,
    ]), "inline links carry native and hosted revisions through the Markdown link guard");
    console.log("wiki broker source and historical reader checks passed");
  } finally {
    globalThis.fetch = originalFetch;
    await act(async () => root.unmount());
    await win.happyDOM.close();
  }
}

void main();