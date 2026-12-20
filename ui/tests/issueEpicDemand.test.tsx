import type * as ReactModule from "react";
import type * as ReactDomModule from "react-dom/client";
import type * as LocaleModule from "../src/lib/locale";
import type * as FieldsModule from "../src/features/issues/Fields";
import type * as ApiModule from "../src/lib/api";
import type * as ResourcesModule from "../src/lib/resources";
import type { WriteResp } from "../src/lib/api/http";
import type { IssueCard, IssueDetail } from "../src/lib/types";
import { assertCondition as assert, assertEqual, installHostedDom } from "./hostedDom.fixture";

declare function require<T>(name: string): T;
declare const process: { exitCode?: number };

async function main(): Promise<void> {
  const win = installHostedDom("http://localhost/projects/alpha/issues/A-1");
  win.HTMLElement.prototype.scrollIntoView = () => {};
  const React = require<typeof ReactModule>("react");
  const { createRoot } = require<typeof ReactDomModule>("react-dom/client");
  const { LocaleProvider } = require<typeof LocaleModule>("../src/lib/locale");
  const { Fields } = require<typeof FieldsModule>("../src/features/issues/Fields");
  const { api } = require<typeof ApiModule>("../src/lib/api");
  const { cache, resources } = require<typeof ResourcesModule>("../src/lib/resources");
  const originalIssues = api.issues;
  const originalLink = api.link;
  const originalUnlink = api.unlink;
  const requests: { project: string | undefined; resolve: (value: { issues: IssueCard[] }) => void; reject: (error: Error) => void }[] = [];
  const writes: string[] = [];
  api.issues = (project) => new Promise((resolve, reject) => requests.push({ project, resolve, reject }));
  api.link = async (id, type, target, rev) => {
    writes.push(`link:${id}:${type}:${target}:${rev}`);
    return { issue: { rev: "next" } } as WriteResp;
  };
  api.unlink = async (id, type, target, rev) => {
    writes.push(`unlink:${id}:${type}:${target}:${rev}`);
    return { issue: { rev: "unlinked" } } as WriteResp;
  };
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const detail = {
    id: "A-1", project: "alpha", title: "Task", status: "ready", priority: "P1", rev: "r1",
    parent: "OLD-2", links: { parent: { id: "OLD-2", title: "Previous parent", missing: false } },
    custom_fields: {},
  } as IssueDetail;
  const row = (id: string, project: string, container: boolean, title: string) =>
    ({ id, project, container, title } as IssueCard);
  const render = async (current: IssueDetail, readOnly = false) => {
    await React.act(async () => root.render(React.createElement(LocaleProvider, null,
      React.createElement(Fields, { detail: current, readOnly, onWrite: () => {}, onError: () => {}, onPatch: () => {} }))));
  };
  const trigger = () => {
    const button = host.querySelector<HTMLButtonElement>('button[aria-label="Epic"]');
    assert(button, "epic trigger exists");
    return button;
  };
  const click = async (element: HTMLElement) => { await React.act(async () => element.click()); };
  const key = async (element: HTMLElement, value: string) => {
    await React.act(async () => {
      element.dispatchEvent(new win.KeyboardEvent("keydown", { key: value, bubbles: true, cancelable: true }) as unknown as KeyboardEvent);
    });
  };
  const option = (label: string) => Array.from(document.querySelectorAll<HTMLElement>('[role="option"]'))
    .find((element) => element.textContent?.includes(label));
  const resolve = async (index: number, issues: IssueCard[]) => {
    await React.act(async () => { requests[index].resolve({ issues }); await Promise.resolve(); });
  };
  try {
    await render(detail, true);
    assertEqual(trigger().textContent?.trim(), "OLD-2 · Previous parent", "current parent comes from detail");
    await click(trigger());
    cache.invalidate("issues");
    assertEqual(requests.length, 0, "disabled field and invalidation do not fetch");
    await render(detail);
    await render({ ...detail, rev: "r2" });
    cache.invalidate("issues");
    assertEqual(requests.length, 0, "closed field does not fetch on detail refresh or invalidation");

    await key(trigger(), "ArrowDown");
    assertEqual(requests.length, 1, "keyboard open fetches once");
    assertEqual(requests[0].project, "alpha", "read is project scoped");
    assert(resources.projectIssues("alpha").observed(), "open picker observes resource");
    await key(trigger(), "Escape");
    assert(!resources.projectIssues("alpha").observed(), "closing releases resource");
    cache.invalidate("issues");
    await resolve(0, [row("A-OLD", "alpha", true, "Stale")]);
    assertEqual(requests.length, 1, "closed invalidation and late response start no request");

    await click(trigger());
    assertEqual(requests.length, 2, "reopen starts a fresh read");
    await resolve(1, [row("A-2", "alpha", true, "Epic two"), row("A-3", "alpha", false, "Task"), row("B-1", "beta", true, "Other"), row("A-1", "alpha", true, "Self")]);
    assert(option("Epic two"), "eligible epic appears");
    assert(!option("Stale") && !option("Task") && !option("Other") && !option("Self"), "stale and ineligible choices are absent");
    assert(option("Previous parent"), "missing parent remains selectable");
    await key(trigger(), "End");
    await key(trigger(), "Enter");
    assertEqual(writes.join(","), "unlink:A-1:parent:OLD-2:r2,link:A-1:parent:A-2:unlinked", "keyboard selection unlinks and links using returned revision");
    assert(!resources.projectIssues("alpha").observed(), "selection closes and releases resource");

    await click(trigger());
    assertEqual(requests.length, 3, "reopen reads after release");
    await React.act(async () => { requests[2].reject(new Error("offline")); await Promise.resolve(); });
    assert(host.textContent?.includes("Close and reopen to retry"), "failed choices explain retry");
    assert(option("None"), "None remains available after failure");
    await key(trigger(), "Escape");
    await click(trigger());
    assertEqual(requests.length, 4, "reopening retries failure");
    await resolve(3, []);
    await click(option("None")!);
    assertEqual(writes.at(-1), "unlink:A-1:parent:OLD-2:r2", "None removes current parent");

    await render({ ...detail, parent: "GONE-9", links: { ...detail.links, parent: undefined } });
    assertEqual(trigger().textContent?.trim(), "GONE-9", "missing parent falls back to its id");
    await click(trigger());
    assertEqual(requests.length, 5, "opening starts project read");
    await render({ ...detail, id: "B-9", project: "beta", parent: null, links: { ...detail.links, parent: undefined } });
    assertEqual(requests.length, 6, "changing project while open changes the scoped read");
    await resolve(4, [row("A-LATE", "alpha", true, "Late alpha")]);
    await resolve(5, [row("B-2", "beta", true, "Beta epic")]);
    assert(option("Beta epic") && !option("Late alpha"), "old project response cannot overwrite new choices");
    await render({ ...detail, id: "B-9", project: "beta", parent: null }, true);
    assert(!resources.projectIssues("beta").observed(), "becoming read-only releases open picker");
    cache.invalidate("issues");
    assertEqual(requests.length, 6, "read-only invalidation cannot fetch");
  } finally {
    await React.act(async () => root.unmount());
    api.issues = originalIssues;
    api.link = originalLink;
    api.unlink = originalUnlink;
    host.remove();
    await win.happyDOM.abort();
  }
}

main().catch((error: unknown) => { console.error(error); process.exitCode = 1; });
