/** CAD-3029 & CAD-3031: owner_source badge, extra_reviewers resolution, and SubTasksSection component tests. */
declare function require<T = unknown>(name: string): T;
declare const process: { exitCode?: number };

import type * as ReactModule from "react";
import type { Root } from "react-dom/client";
import type * as FieldsModule from "../src/features/issues/Fields";
import type * as SubTasksModule from "../src/features/issues/SubTasksSection";
import type * as LocaleModule from "../src/lib/locale";
import type { ProfileLookup } from "../src/features/issues/ownerFormat";
import type { IssueDetail, TicketSubTask } from "../src/lib/types";

function assert(value: unknown, why: string): asserts value {
  if (!value) throw new Error(why);
}

function equal(actual: unknown, expected: unknown, why: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`${why}: expected ${e}, got ${a}`);
}

async function main(): Promise<void> {
  const { Window } = require<{ Window: new (options: { url: string }) => Record<string, any> }>(
    "happy-dom",
  );
  const win = new Window({ url: "http://localhost/projects/demo/issues/CAD-3029" });
  const pointerCtor = win.PointerEvent ?? win.MouseEvent;
  for (const name of [
    "window",
    "document",
    "Node",
    "Element",
    "HTMLElement",
    "HTMLButtonElement",
    "HTMLInputElement",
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
    "localStorage",
  ]) {
    Object.defineProperty(globalThis, name, {
      value: name === "window" ? win : win[name],
      configurable: true,
      writable: true,
    });
  }
  Object.defineProperty(globalThis, "PointerEvent", {
    value: pointerCtor,
    configurable: true,
    writable: true,
  });
  for (const name of ["addEventListener", "removeEventListener"]) {
    Object.defineProperty(globalThis, name, { value: win[name].bind(win), configurable: true });
  }
  Object.defineProperty(globalThis, "requestAnimationFrame", {
    value: (cb: (time: number) => void) => setTimeout(() => cb(Date.now()), 0),
    configurable: true,
  });
  Object.defineProperty(globalThis, "cancelAnimationFrame", {
    value: (id: ReturnType<typeof setTimeout>) => clearTimeout(id),
    configurable: true,
  });
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true, configurable: true });
  win.HTMLElement.prototype.scrollIntoView = () => {};

  const loader = require<{ prototype: { require: (this: unknown, id: string) => unknown } }>(
    "module",
  );
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.call(this, id);
  };

  const React = require<typeof ReactModule>("react");
  const { createRoot } = require<{ createRoot: (host: Element) => Root }>("react-dom/client");
  const { Fields } = require<typeof FieldsModule>("../src/features/issues/Fields");
  const { SubTasksSection } = require<typeof SubTasksModule>("../src/features/issues/SubTasksSection");
  const { LocaleProvider } = require<typeof LocaleModule>("../src/lib/locale");

  const profiles: ProfileLookup[] = [
    {
      id: "ap_worker_1",
      alias: "frontend-builder",
      name: "Frontend Builder",
      role: "builder",
      model: "inherit",
      runtimes: [],
      team_role: "worker",
    },
    {
      id: "ap_rev_1",
      alias: "sec-reviewer",
      name: "Security Reviewer",
      role: "reviewer",
      model: "inherit",
      runtimes: [],
      team_role: "reviewer",
    },
    {
      id: "ap_rev_2",
      alias: "qa-alias-only",
      role: "reviewer",
      model: "inherit",
      runtimes: [],
      team_role: "reviewer",
    },
  ];

  const baseDetail: IssueDetail = {
    id: "CAD-3029",
    project: "cadence",
    title: "Ticket drawer owner source and sub-tasks",
    status: "doing",
    status_source: "file",
    priority: "P1",
    owner: "agents/ap_worker_1",
    claim: null,
    component: null,
    tags: [],
    paths: [],
    parent: null,
    blocked_by: [],
    relates: [],
    duplicate_of: null,
    refs: [],
    container: false,
    ready: true,
    blocked: false,
    blocked_reason: null,
    created: "2026-12-04T00:00:00Z",
    rev: "rev_1",
    checks: { done: 0, total: 0 },
    work: { type: "task", type_source: "implicit", weight: 1 },
    frontmatter: {},
    body: "",
    path: "",
    links: {
      children: [],
      blocked_by: [],
      blocks: [],
      relates: [],
      duplicates: [],
    },
    comments: [],
    notes_chain: [],
    artifacts: [],
    activity: [],
  };

  const host = win.document.createElement("div");
  win.document.body.appendChild(host);
  const root = createRoot(host);
  const flush = () =>
    React.act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });

  const renderFields = async (detail: IssueDetail) => {
    await React.act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(Fields, {
            detail,
            epics: [],
            readOnly: false,
            hosted: true,
            people: [],
            profiles,
            onWrite: () => undefined,
            onError: () => undefined,
            onPatch: () => undefined,
          }),
        ),
      );
    });
    await flush();
  };

  // 1. owner_source badges: task, project, project_type, omitted when absent or owner absent
  const expectedSources = [
    ["task", "Task override"],
    ["project", "Project default"],
    ["project_type", "Project-type preset"],
  ] as const;

  for (const [source, expectedLabel] of expectedSources) {
    await renderFields({ ...baseDetail, owner_source: source });
    const badge = host.querySelector(`[data-owner-source="${source}"]`) as HTMLElement | null;
    assert(badge !== null, `renders badge for owner_source=${source}`);
    equal(badge.textContent?.trim(), expectedLabel, `label for owner_source=${source}`);
  }

  await renderFields({ ...baseDetail, owner_source: null });
  equal(
    host.querySelector("[data-owner-source]"),
    null,
    "omits owner_source badge when owner_source is absent",
  );

  await renderFields({ ...baseDetail, owner: null, owner_source: "project" });
  equal(
    host.querySelector("[data-owner-source]"),
    null,
    "omits owner_source badge when owner is absent",
  );

  // 2. extra_reviewers profile resolution + raw ID fallback
  await renderFields({
    ...baseDetail,
    extra_reviewers: ["ap_rev_1", "ap_rev_2", "ap_missing"],
  });
  const extraRow = host.querySelector('[data-testid="extra-reviewers"]') as HTMLElement | null;
  assert(extraRow !== null, "renders Extra reviewers row when non-empty");
  const revBadges = Array.from(extraRow.querySelectorAll("[data-extra-reviewer]")).map((el) =>
    el.textContent?.trim(),
  );
  equal(
    revBadges,
    ["Security Reviewer", "qa-alias-only", "ap_missing"],
    "resolves profile.name, falls back to alias then raw ID",
  );

  await renderFields({ ...baseDetail, extra_reviewers: [] });
  equal(
    host.querySelector('[data-testid="extra-reviewers"]'),
    null,
    "omits Extra reviewers row when empty",
  );

  // 3. SubTasksSection rendering, status patch callback, and readOnly mode
  const sampleSubTasks: TicketSubTask[] = [
    {
      id: "st_1",
      title: "Draft API schema",
      profile_id: "ap_worker_1",
      status: "done",
      output_ref: "art_schema_v1",
    },
    {
      id: "st_2",
      title: "Build drawer UI",
      profile_id: "ap_rev_2",
      depends_on: ["st_1"],
      status: "doing",
    },
    {
      id: "st_3",
      title: "Run acceptance",
      profile_id: "ap_unlisted",
      depends_on: ["st_1", "st_2"],
      status: "blocked",
    },
  ];

  const patches: Array<{ body: { sub_tasks?: TicketSubTask[] | null }; verb: string }> = [];

  const renderSubTasks = async (detail: IssueDetail, readOnly: boolean) => {
    await React.act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(SubTasksSection, {
            detail,
            profiles,
            readOnly,
            onPatch: (body, verb) => {
              patches.push({ body, verb });
            },
          }),
        ),
      );
    });
    await flush();
  };

  await renderSubTasks({ ...baseDetail, sub_tasks: [] }, false);
  equal(
    host.querySelector('[data-testid="sub-tasks-section"]'),
    null,
    "omits SubTasksSection when sub_tasks is empty",
  );

  await renderSubTasks({ ...baseDetail, sub_tasks: sampleSubTasks }, false);
  const section = host.querySelector('[data-testid="sub-tasks-section"]') as HTMLElement | null;
  assert(section !== null, "renders SubTasksSection when sub_tasks exist");
  equal(
    section.querySelector('[data-testid="sub-tasks-count"]')?.textContent?.trim(),
    "(1/3)",
    "renders done/total count",
  );

  const row1 = section.querySelector('[data-subtask-id="st_1"]') as HTMLElement | null;
  const row2 = section.querySelector('[data-subtask-id="st_2"]') as HTMLElement | null;
  const row3 = section.querySelector('[data-subtask-id="st_3"]') as HTMLElement | null;
  assert(row1 && row2 && row3, "renders all three sub-task rows");

  assert(row1.textContent?.includes("Draft API schema"), "row 1 shows title");
  assert(row1.textContent?.includes("st_1"), "row 1 shows monotonic id");
  equal(
    row1.querySelector('[data-subtask-profile="ap_worker_1"]')?.textContent?.trim(),
    "Frontend Builder",
    "row 1 resolves profile.name",
  );
  assert(
    row1.querySelector('[data-subtask-output="art_schema_v1"]')?.textContent?.includes("art_schema_v1"),
    "row 1 shows output_ref",
  );
  equal(
    row2.querySelector('[data-subtask-deps]')?.textContent?.trim(),
    "Depends on: st_1",
    "row 2 shows depends_on list",
  );
  equal(
    row3.querySelector('[data-subtask-profile="ap_unlisted"]')?.textContent?.trim(),
    "ap_unlisted",
    "row 3 falls back to raw profile_id",
  );
  equal(
    row3.querySelector('[data-subtask-deps]')?.textContent?.trim(),
    "Depends on: st_1, st_2",
    "row 3 shows multiple depends_on IDs",
  );

  // Trigger status change via Select on st_2 -> "done"
  const st2Trigger = row2.querySelector(
    'button[aria-label="Sub-task status: Build drawer UI"]',
  ) as HTMLElement | null;
  assert(st2Trigger !== null, "renders status Select trigger when editable");

  await React.act(async () => {
    st2Trigger.dispatchEvent(new win.MouseEvent("click", { bubbles: true }));
  });
  await flush();

  const doneOption = (
    Array.from(win.document.querySelectorAll('[role="option"]')) as HTMLElement[]
  ).find((el) => el.textContent?.trim() === "done");
  assert(doneOption !== undefined, "status Select exposes done option");

  await React.act(async () => {
    doneOption.dispatchEvent(new win.MouseEvent("click", { bubbles: true }));
  });
  await flush();

  equal(patches.length, 1, "changing sub-task status triggers one onPatch call");
  equal(patches[0]?.verb, "CAD-3029 sub-task st_2", "onPatch receives expected verb");
  equal(
    patches[0]?.body.sub_tasks?.map((s) => [s.id, s.status]),
    [
      ["st_1", "done"],
      ["st_2", "done"],
      ["st_3", "blocked"],
    ],
    "onPatch updates only the targeted sub-task status",
  );

  // readOnly hides/disables status selects
  await renderSubTasks({ ...baseDetail, sub_tasks: sampleSubTasks }, true);
  equal(
    host.querySelectorAll('[data-testid="sub-tasks-section"] [role="combobox"]').length,
    0,
    "readOnly mode renders no interactive sub-task status Select",
  );

  await React.act(async () => {
    root.unmount();
  });
  host.remove();
  win.close();
  console.log("issueOwnerSourceAndSubTasks checks passed");
}

void main().catch((err: unknown) => {
  console.error(err);
  process.exitCode = 1;
});
