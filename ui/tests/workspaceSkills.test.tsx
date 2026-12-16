/**
 * CAD-2419: the workspace skill library on a hosted profile's Skills tab,
 * through the real section, drawer and profile hook against a fake board. What
 * a person feels: a board without the library shows nothing, a member sees the
 * library and assignments but can change neither, the owner's toggle saves the
 * profile at its revision (a stale one asks for a reload), Approve approves the
 * revision shown by its digest, and refusals read as plain words.
 */
import type * as HappyDom from "happy-dom";
import type * as ReactNs from "react";
import type * as ReactDomClient from "react-dom/client";
import type { ApiError as ApiErrorType } from "../src/lib/apiError";
import type { WorkspaceAgentProfile } from "../src/lib/teamRoster";
import type { StoredAgentProfile, WorkspaceSkillRead, WorkspaceSkillSummary } from "../src/lib/types";
import type { DocDeps } from "../src/features/agents/instructionsDoc";
import type * as NavModule from "../screen-ui/src/navigation";
import type * as DrawerModule from "../src/features/agents/SkillDrawer";
import type * as SkillsModule from "../src/features/agents/workspaceSkills";
import type { SkillDeps } from "../src/features/agents/workspaceSkills";
import type * as TabsModule from "../src/features/agents/AgentTabs";
import type { TabContext } from "../src/features/agents/AgentTabs";
import type * as LibraryDrawerModule from "../src/features/agents/WorkspaceSkillsDrawer";
import type * as PickerModule from "../src/features/home/WorkspaceSkillPicker";
import type * as RichCardsModule from "../src/features/home/TurnRichCards";
import type * as HookModule from "../src/features/agents/useInstructionsDoc";

declare function require(name: string): unknown;
declare const process: { exit(code: number): never };
export {};

function assert(value: unknown, why: string): asserts value {
  if (!value) throw new Error(`workspaceSkills: ${why}`);
}
type ModuleLoader = { prototype: { require: (this: unknown, id: string) => unknown } };

async function main() {
  const { Window } = require("happy-dom") as typeof HappyDom;
  const win = new Window({ url: "http://localhost/" });
  for (const name of ["window", "document", "Node", "Element", "HTMLElement", "HTMLInputElement", "HTMLSelectElement", "HTMLTextAreaElement", "SVGElement", "navigator", "MutationObserver", "ResizeObserver", "Event", "MouseEvent", "KeyboardEvent", "location", "history", "sessionStorage", "localStorage"] as const)
    Object.defineProperty(globalThis, name, { value: name === "window" ? win : win[name], configurable: true, writable: true });
  for (const name of ["addEventListener", "removeEventListener", "requestAnimationFrame", "cancelAnimationFrame"] as const)
    Object.defineProperty(globalThis, name, { value: win[name].bind(win), configurable: true, writable: true });
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });
  const loader = require("module") as ModuleLoader;
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.apply(this, [id]);
  };
  const React = require("react") as typeof ReactNs;
  const { createRoot } = require("react-dom/client") as typeof ReactDomClient;
  const { ApiError } = require("../src/lib/apiError") as { ApiError: typeof ApiErrorType };
  const { WorkspaceSkills, default: AgentTabBody } = require("../src/features/agents/AgentTabs") as typeof TabsModule;
  const { SkillDrawer } = require("../src/features/agents/SkillDrawer") as typeof DrawerModule;
  const { WorkspaceSkillsDrawer } = require("../src/features/agents/WorkspaceSkillsDrawer") as typeof LibraryDrawerModule;
  const { parseSkillTargetProfiles, setProfileSkill } = require("../src/features/agents/workspaceSkills") as typeof SkillsModule;
  const WorkspaceSkillPicker = (require("../src/features/home/WorkspaceSkillPicker") as { default: typeof PickerModule.default }).default;
  const { SkillDraftReviewContext } = require("../src/features/home/TurnRichCards") as typeof RichCardsModule;
  const { NavigationProvider } = require("../screen-ui/src/navigation") as typeof NavModule;
  const { allowPrivateReads } = require("../src/lib/privateSession") as { allowPrivateReads: () => void };
  const { useInstructionsDoc } = require("../src/features/agents/useInstructionsDoc") as typeof HookModule;

  // ---- a fake board: one profile and a three-skill library ----
  let holdWrite: Promise<void> | null = null;
  let stored: StoredAgentProfile = {
    id: "ap_1", name: "ads-agent", role: "Ads", responsibilities: "# Ads", skills: ["weekly-report", "copywriting"], status: "active",
    revision: 4, created_at: 1, updated_at: 2, created_by: "owner", catalogue: null, model: "inherit",
  };
  const profileWrites: Record<string, unknown>[] = [];
  // CAD-2438: another agent's profile, for "Turn off for this agent".
  let copy: StoredAgentProfile = { ...stored, id: "ap_2", name: "copy-agent", skills: ["weekly-report", "tone-guide"], revision: 7 };
  let theirWriteFails: (() => Error) | null = null;
  const keepUsedBy = (saved: StoredAgentProfile) => {
    library = library.map((s) =>
      s.used_by === undefined ? s : { ...s, used_by: [...s.used_by.filter((u) => u.profile_id !== saved.id), ...(saved.skills.includes(s.name) ? [{ profile_id: saved.id, name: saved.name, status: saved.status }] : [])] },
    );
  };
  const docDeps: DocDeps = {
    readProfile: async (id) => {
      if (id === "ap_2") {
        return copy;
      }
      return stored;
    },
    writeProfile: async (id, body) => {
      profileWrites.push({ ...(body as Record<string, unknown>), id });
      if (holdWrite) await holdWrite;
      const b = body as { expectedRevision: number; skills: string[] };
      if (id === "ap_2") {
        if (theirWriteFails) throw theirWriteFails();
        if (b.expectedRevision !== copy.revision) throw new ApiError("Reload the agent profile.", 409, { code: "revision_conflict" });
        copy = { ...copy, skills: b.skills, revision: copy.revision + 1 };
        keepUsedBy(copy);
        return copy;
      }
      if (b.expectedRevision !== stored.revision) throw new ApiError("Reload the agent profile.", 409, { code: "revision_conflict" });
      stored = { ...stored, skills: b.skills, revision: stored.revision + 1 };
      keepUsedBy(stored);
      return stored;
    },
    readNative: async () => null,
    writeNative: async () => ({ applies: "next_turn" }),
  };
  const summary = (name: string, latest: number, approved: number | null): WorkspaceSkillSummary => ({
    name, latest_revision: latest, latest_digest: `${name}-d${latest}`, description: `Synthetic ${name} guidance.`,
    approved: approved === null ? null : { revision: approved, digest: `${name}-d${approved}`, by: "usr_owner", at: 1 },
    created_by: "usr_member", created_at: 1, updated_at: 2,
  });
  let library: WorkspaceSkillSummary[] = [];
  const reset = () => {
    library = [summary("weekly-report", 1, 1), summary("tone-guide", 2, 1), summary("pricing-check", 1, null)];
    // pricing-check has no `used_by`: a board that predates the field.
    library[0]!.used_by = [
      { profile_id: "ap_1", name: "ads-agent", status: "active" },
      { profile_id: "ap_2", name: "copy-agent", status: "active" },
      { profile_id: "ap_3", name: "old-agent", status: "archived" },
      ...["f", "e", "d", "c", "b", "a"].map((x) => ({ profile_id: `ap_x${x}`, name: `agent-${x}`, status: "active" as const })),
    ];
    copy = { ...copy, skills: ["weekly-report", "tone-guide"], revision: 7 };
    theirWriteFails = null;
    library[1]!.used_by = [{ profile_id: "ap_2", name: "copy-agent", status: "active" }];
  };
  reset();
  let listFails: (() => Error) | null = null;
  const calls: [string, ...unknown[]][] = [];
  let decisionFails: (() => Error) | null = null;
  let draftFails: (() => Error) | null = null;
  let draftedRevs: Record<string, Record<number, WorkspaceSkillRead["revision"]>> = {};
  const HOSTILE = "<img src=x onerror=alert(1)> **not bold**";
  const skillDeps: SkillDeps = {
    list: async () => {
      if (listFails) throw listFails();
      return library;
    },
    read: async (name, revision): Promise<WorkspaceSkillRead> => {
      const skill = library.find((s) => s.name === name);
      if (!skill) throw new ApiError("Unknown skill or revision.", 404, { code: "not_found" });
      const n = revision ?? skill.latest_revision;
      const custom = draftedRevs[name]?.[n];
      return {
        notice: "Workspace guidance.",
        skill,
        revision: custom ?? {
          name, revision: n, digest: `${name}-d${n}`, description: skill.description,
          files: { "references/b.md": "Reference text", "SKILL.md": `---\ndescription: x\n---\n${HOSTILE}`, "skill.json": "{}" },
          created_by: "usr_member", author: "agent:ads-agent", created_at: 1,
        },
        approved: skill.approved?.revision === n,
      };
    },
    draft: async (name, files, expectedRevision) => {
      calls.push(["draft", name, expectedRevision, files]);
      if (draftFails) throw draftFails();
      const existing = library.find((s) => s.name === name);
      const currentRev = existing?.latest_revision ?? 0;
      if (expectedRevision !== currentRev) {
        throw new ApiError("Reload the skill.", 409, { code: "revision_conflict" });
      }
      const revNum = currentRev + 1;
      const digest = `${name}-d${revNum}`;
      const desc = files["SKILL.md"]?.match(/^description:\s*(.+)$/m)?.[1]?.trim() ?? `${name} description`;
      const storedFiles: Record<string, string> = { ...files, "skill.json": JSON.stringify({ schema: 1, name, files: Object.keys(files) }) };
      const rev: WorkspaceSkillRead["revision"] = {
        name, revision: revNum, digest, description: desc, files: storedFiles,
        created_by: "usr_owner", author: "usr_owner", created_at: 10,
      };
      draftedRevs[name] = { ...draftedRevs[name], [revNum]: rev };
      const nextSummary: WorkspaceSkillSummary = existing
        ? { ...existing, latest_revision: revNum, latest_digest: digest, description: desc, updated_at: 10 }
        : { name, latest_revision: revNum, latest_digest: digest, description: desc, approved: null, created_by: "usr_owner", created_at: 10, updated_at: 10, used_by: [] };
      library = existing ? library.map((s) => (s.name === name ? nextSummary : s)) : [...library, nextSummary];
      return { skill: nextSummary, revision: rev, created: !existing };
    },
    dryRun: async (name, revision, digest) => {
      calls.push(["dryRun", name, revision, digest]);
      const at = 2;
      library = library.map((s) =>
        s.name === name
          ? {
              ...s,
              last_dry_run_status: "passed",
              last_dry_run_revision: revision,
              last_dry_run_digest: digest,
              last_dry_run_at: at,
            }
          : s,
      );
      return {
        skill: library.find((s) => s.name === name)!,
        dry_run: {
          status: "passed",
          revision,
          digest,
          at,
          blocked_outbound_channels: ["email", "waba"],
          summary: `Dry-run passed for ${name} rev ${revision} (outbound email/waba blocked).`,
          findings: [],
        },
      };
    },
    approve: async (name, revision, digest) => {
      calls.push(["approve", name, revision, digest]);
      if (decisionFails) throw decisionFails();
      library = library.map((s) => (s.name === name ? { ...s, approved: { revision, digest, by: "usr_owner", at: 3 } } : s));
      return library.find((s) => s.name === name)!;
    },
    revoke: async (name, digest) => {
      calls.push(["revoke", name, digest]);
      if (decisionFails) throw decisionFails();
      library = library.map((s) => (s.name === name ? { ...s, approved: null } : s));
      return library.find((s) => s.name === name)!;
    },
    remove: async (name, expectedRevision) => {
      calls.push(["delete", name, expectedRevision]);
      if (decisionFails) throw decisionFails();
      library = library.filter((s) => s.name !== name);
    },
  };
  const toasts: [string, string][] = [];
  const toast = (kind: string, text: string) => toasts.push([kind, text]);
  const lastToast = () => toasts[toasts.length - 1]?.[1] ?? "";

  const emptyProfiles = async (): Promise<WorkspaceAgentProfile[]> => [];
  function Harness({ writable, scopedRoster }: { writable: boolean; scopedRoster: boolean }) {
    const doc = useInstructionsDoc({
      alias: "ads-agent", kind: "hosted", profileId: "ap_1", nativeServed: null, writable, onSaved: () => {}, toast: toast as never, deps: docDeps,
    });
    return React.createElement(
      NavigationProvider,
      {
        adapter: { navigate: () => {}, href: (h: string) => h, modifiedClicks: "browser" },
        children: React.createElement(WorkspaceSkills, { doc, writable, toast: toast as never, deps: skillDeps, profiles: docDeps, listProfiles: emptyProfiles, scopedRoster }),
      },
    );
  }

  const host = document.createElement("div");
  document.body.appendChild(host);
  let root = createRoot(host);
  const flush = async () => { await React.act(async () => { await new Promise((r) => setTimeout(r, 0)); }); };
  const mount = async (writable: boolean, scopedRoster = false) => {
    await React.act(async () => { root.unmount(); });
    root = createRoot(host);
    await React.act(async () => { root.render(React.createElement(Harness, { writable, scopedRoster })); });
    await flush();
  };
  const all = () => document.body.textContent ?? "";
  const button = (label: string) => [...document.body.querySelectorAll("button")].find((b) => b.textContent === label) as HTMLButtonElement | undefined;
  const click = async (el: Element | undefined | null, why: string) => {
    assert(el, why);
    // A real click focuses what it presses; a dialog's opener is whatever has focus.
    (el as HTMLElement).focus();
    await React.act(async () => { (el as HTMLElement).click(); });
    await flush();
  };
  const focusedId = (): string => document.activeElement?.id ?? "";
  const row = (name: string) => host.querySelector(`[data-record-id="wskill-${name}"]`);
  const toggle = (name: string) => host.querySelector<HTMLButtonElement>(`button[role=switch][aria-label="On for this agent: ${name}"]`);
  const switches = () => host.querySelectorAll("button[role=switch]");
  const drawer = () => document.body.querySelector("[data-drawer=skill]");
  const tabButton = (label: RegExp) => [...document.body.querySelectorAll<HTMLButtonElement>("[role=tab]")].find((b) => label.test(b.textContent ?? ""));
  const closeDrawer = async () => {
    await React.act(async () => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })); });
    // Complete the drawer's exit transition without waiting for its fallback timer.
    const closing = drawer();
    assert(closing, "the closing drawer exists");
    await React.act(async () => { closing.dispatchEvent(new Event("transitionend", { bubbles: true })); });
    assert(!drawer(), "the drawer closed");
  };
  const key = async (el: Element | null | undefined, k: string) => {
    assert(el, `an element to press ${k} on`);
    await React.act(async () => { el.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true })); });
    await flush();
  };
  const dialog = () => document.body.querySelector<HTMLElement>(".s-confirm[role=dialog]");
  const dialogButton = (label: string) => [...(dialog()?.querySelectorAll("button") ?? [])].find((b) => b.textContent === label) as HTMLButtonElement | undefined;

  // A board that predates the library: the section is not shown at all.
  for (const status of [404, 501]) {
    listFails = () => new ApiError("not here", status);
    await mount(true);
    assert(!/Workspace skills/.test(host.textContent ?? "") && host.textContent === "", `a ${status} list hides the section`);
  }
  // The whole tab on such a board: a profile whose role names nothing still
  // says so, as before the library, instead of rendering nothing.
  allowPrivateReads();
  let served: { status: number; body: unknown } = { status: 404, body: { error: { code: "not_found", message: "Not found." } } };
  globalThis.fetch = (async (input: unknown) => {
    assert(String(input).includes("/api/workspace-skills"), `the tab read only the library, not ${String(input)}`);
    return new Response(JSON.stringify(served.body), { status: served.status, headers: { "Content-Type": "application/json" } });
  }) as typeof fetch;
  const tab = async () => {
    const c = {
      hired: { id: "ap_1", alias: "ads-agent" }, role: null, roleRead: "read", writable: false, hostedBoard: true, toast,
      doc: { kind: "hosted", read: "ready", profile: stored, draft: null, retry: () => {}, saveSkills: async () => ({ kind: "busy" }) },
    } as unknown as TabContext;
    await React.act(async () => { root.unmount(); });
    root = createRoot(host);
    await React.act(async () => { root.render(React.createElement(AgentTabBody, { tab: "skills", c })); });
    await flush();
    return host.textContent ?? "";
  };
  for (const status of [404, 501]) {
    served = { status, body: { error: { code: status === 404 ? "not_found" : "not_implemented", message: "Not here." } } };
    const text = await tab();
    assert(text === "No skills are recorded for this agent.", `a ${status} library leaves the tab's own empty note: ${text}`);
  }
  served = { status: 200, body: { skills: [] } };
  const listed = await tab();
  assert(/Workspace skills/.test(listed) && /No workspace skills yet/.test(listed), "a served library shows the section");

  // A read failure says so, and Retry reads again.
  listFails = () => new ApiError("unavailable", 503);
  await mount(false);
  assert(/Workspace skills couldn’t be read/.test(all()), "a failed read says so");
  listFails = null;
  await click(button("Retry"), "a Retry button");
  assert(row("weekly-report"), "Retry reads the library");
  // An empty library.
  library = [];
  await mount(false);
  assert(/No workspace skills yet\. Agents draft them; an owner approves them\./.test(all()), "the empty library explains itself");
  reset();

  // ---- CAD-2429: pure reads of used_by and the counts ----
  const W = require("../src/features/agents/workspaceSkills") as typeof SkillsModule;
  const user = { profile_id: "ap_1", name: "a", status: "active" };
  assert(W.readUsedBy(undefined) === undefined && W.readUsedBy("x") === undefined, "a missing or non-list used_by is absent");
  assert(JSON.stringify(W.readUsedBy([user])) === JSON.stringify([user]) && W.readUsedBy([])?.length === 0, "a well-formed list is kept, an empty one too");
  assert(W.readUsedBy([user, { ...user, status: "gone" }]) === undefined, "an unknown status makes the whole field absent");
  assert(W.approvedWhen(Date.UTC(2026, 10, 18, 6, 27)) === "18 Nov 06:27", "an approval time (epoch ms) reads as the board's time");
  assert(W.approvedWhen(undefined) === null && W.approvedWhen(0) === null && W.approvedWhen(Number.NaN) === null, "a missing or invalid approval time shows nothing");
  assert(W.readUsedBy([user, { name: "b", status: "active" }]) === undefined && W.readUsedBy([user, null]) === undefined, "an entry without an id, or not an object, makes it absent");
  assert(W.withUsedBy({ ...summary("x", 1, 1), used_by: [{ nope: 1 }] as never }).used_by === undefined, "a malformed used_by is dropped from the skill");
  assert(W.usedByNote(summary("x", 1, 1)) === null, "no note when the board did not say");
  assert(W.usedByNote({ ...summary("x", 1, 1), used_by: [] })?.n === 0, "zero agents is still said");
  assert(W.usedByNote({ ...summary("x", 1, 1), used_by: [user as never] })?.text === "Used by {n} agent", "one agent is singular");
  assert(W.usedByNote({ ...summary("x", 1, 1), used_by: [user as never, user as never] })?.text === "Used by {n} agents", "two agents are plural");
  assert(W.usedByNote({ ...summary("x", 1, 1), used_by: [user as never, { ...user, profile_id: "p_old", status: "archived" } as never] })?.n === 1, "archived agents are not counted on the row");
  assert(W.isBuiltIn("cadence") && !W.isBuiltIn("weekly-report"), "a bundled skill is built in, a workspace one is not");
  const counted = W.assignedCount(["weekly-report", "copywriting", "pricing-check"], library);
  assert(counted.assigned === 1 && counted.approved === 2, "N counts approved assigned skills, M approved ones in the workspace");

  // ---- CAD-2438: pure helpers ----
  const pills = (x: WorkspaceSkillSummary) => W.skillPills(x).map((p) => `${p.text.replace("{n}", String(p.n))}/${p.tone}`);
  assert(JSON.stringify(pills(summary("x", 3, 3))) === JSON.stringify(["Approved · rev 3/ok"]), "an approved skill has one pill");
  assert(JSON.stringify(pills(summary("x", 4, 3))) === JSON.stringify(["Approved · rev 3/ok", "Draft rev 4 waiting/warn"]), "an approved skill with a newer draft has two");
  assert(JSON.stringify(pills(summary("x", 2, null))) === JSON.stringify(["Draft · rev 2/warn"]), "a draft-only skill has one");
  assert(W.otherRevision(summary("x", 3, 3), 3) === null && W.otherRevision(summary("x", 2, null), 2) === null, "no other revision when approved is latest or nothing is approved");
  assert(W.otherRevision(summary("x", 4, 3), 4)?.kind === "approved" && W.otherRevision(summary("x", 4, 3), 4)?.revision === 3, "showing the draft points to the approved revision");
  assert(W.otherRevision(summary("x", 4, 3), 3)?.kind === "draft" && W.otherRevision(summary("x", 4, 3), 3)?.revision === 4, "showing the approved points to the draft");
  const crowd = [
    { profile_id: "p9", name: "zed", status: "active" }, { profile_id: "p1", name: "Bob", status: "active" }, { profile_id: "p2", name: "amy", status: "active" },
    { profile_id: "p3", name: "old", status: "archived" }, { profile_id: "me", name: "mmm", status: "active" }, { profile_id: "p4", name: "cat", status: "active" },
    { profile_id: "p5", name: "dog", status: "active" }, { profile_id: "p6", name: "eel", status: "active" },
  ] as const;
  const crowdUsers = crowd.map((u) => ({ ...u })) as Parameters<typeof W.filterUsedBy>[0];
  const names = (users: { name: string }[]) => users.map((u) => u.name).join(",");
  assert(JSON.stringify(W.usedByCounts(crowdUsers)) === JSON.stringify({ active: 7, archived: 1, total: 8 }), "counts split active and archived");
  assert(names(W.filterUsedBy(crowdUsers, { query: "", filter: "active", profileId: "me" })) === "mmm,amy,Bob,cat,dog,eel,zed", "active: this agent first, the rest by name");
  assert(names(W.filterUsedBy(crowdUsers, { query: "", filter: "archived", profileId: "me" })) === "old", "archived shows only archived");
  assert(W.filterUsedBy(crowdUsers, { query: "", filter: "all", profileId: "me" }).length === 8, "all shows everyone");
  assert(names(W.filterUsedBy(crowdUsers, { query: " B", filter: "all", profileId: null })) === "Bob", "search ignores case and surrounding space");
  assert(W.filterUsedBy(crowdUsers, { query: "nobody", filter: "all", profileId: null }).length === 0, "no match is empty");
  const summ = W.usedBySummary(crowdUsers, "me");
  assert(summ.shown.length === 5 && summ.shown[0]!.name === "mmm" && summ.more === 2, "the summary shows five active agents, this one first, and how many more");
  assert(W.usedBySummary([], null).more === 0, "no users, nothing more");
  assert(W.stripFrontmatter("---\nname: x\n---\n\n# Title\n") === "# Title\n", "frontmatter and its blank line are dropped");
  assert(W.stripFrontmatter("---\r\nname: x\r\n---\r\nBody") === "Body", "CRLF frontmatter is dropped");
  assert(W.stripFrontmatter("---\n---\nBody") === "Body", "empty frontmatter is dropped");
  assert(W.stripFrontmatter("# No front\n---\nrule") === "# No front\n---\nrule" && W.stripFrontmatter("---\nunclosed\n# x") === "---\nunclosed\n# x", "text without a closed opening block is kept");
  assert(JSON.stringify(W.referenceFiles({ "z.md": "", "SKILL.md": "", "a.md": "" }).map(([p]) => p)) === JSON.stringify(["a.md", "z.md"]), "reference files leave SKILL.md out");
  const fakeProfile = (skills: string[], revision = 2) => ({ ...stored, id: "ap_9", skills, revision });
  let wrote: { skills: string[]; expectedRevision: number } | null = null;
  const offOk = await W.setProfileSkill({ readProfile: async () => fakeProfile(["a", "b"]), writeProfile: async (_i, b) => { wrote = b as never; return fakeProfile([]); } }, "ap_9", "a", false);
  assert(offOk.kind === "saved" && JSON.stringify(wrote) === JSON.stringify({ name: stored.name, role: stored.role, responsibilities: stored.responsibilities, skills: ["b"], status: "active", expectedRevision: 2 }), "turn off saves the other skills at the revision read");
  wrote = null;
  const same = await W.setProfileSkill({ readProfile: async () => fakeProfile(["b"]), writeProfile: async () => { throw new Error("must not write"); } }, "ap_9", "a", false);
  assert(same.kind === "unchanged", "a profile that no longer lists the skill is left alone");
  const stale = await W.setProfileSkill({ readProfile: async () => fakeProfile(["a"]), writeProfile: async () => { throw new ApiError("Reload.", 409, { code: "revision_conflict" }); } }, "ap_9", "a", false);
  assert(stale.kind === "conflict", "a stale revision is a conflict, not retried");
  let writes = 0;
  const lost = await W.setProfileSkill({ readProfile: async () => fakeProfile(["a"], 5), writeProfile: async () => { writes += 1; throw new ApiError("down", 503); } }, "ap_9", "a", false);
  assert(lost.kind === "unconfirmed" && writes === 1, "a dropped answer is unconfirmed");
  let reads = 0;
  const landed = await W.setProfileSkill({ readProfile: async () => (reads++ === 0 ? fakeProfile(["a"], 5) : fakeProfile([], 6)), writeProfile: async () => { throw new ApiError("down", 503); } }, "ap_9", "a", false);
  assert(landed.kind === "saved", "a re-read showing exactly this change confirms a dropped answer");
  const refused = await W.setProfileSkill({ readProfile: async () => fakeProfile(["a"]), writeProfile: async () => { throw new ApiError("Owners only.", 403); } }, "ap_9", "a", false);
  assert(refused.kind === "refused" && refused.message === "Owners only.", "a refusal carries the board's words");

  // ---- member: everything visible, nothing changeable ----
  await mount(false);
  assert(/1 of 2 on/.test(host.querySelector("h3")?.parentElement?.textContent ?? ""), "the header counts skills that are on, of approved");
  assert(/Used by 8 agents/.test(row("weekly-report")?.textContent ?? "") && /Used by 1 agent(?!s)/.test(row("tone-guide")?.textContent ?? ""), "rows say how many agents use them");
  assert(!/Used by/.test(row("pricing-check")?.textContent ?? ""), "a skill without used_by has no note");
  await click(row("weekly-report"), "the weekly-report row");
  assert(drawer()?.getAttribute("aria-label") === "weekly-report" && /Approved · rev 1/.test(drawer()?.querySelector(".crm-drawer-pills")?.textContent ?? ""), "the panel's header names the skill and its status");
  assert(["Overview", "Instructions", "Used by (8)", "Files (2)"].every((label, i) => document.body.querySelectorAll("[role=tab]")[i]?.textContent === label), "the panel has four tabs with counts");
  const summaryBox = document.body.querySelector("[data-work-panel=used-by-summary]");
  assert(/Used by · 8 active/.test(summaryBox?.textContent ?? "") && /and 3 more/.test(summaryBox?.textContent ?? "") && /See all 8/.test(summaryBox?.textContent ?? ""), "the Overview shows five names, how many more and See all");
  assert(!document.body.querySelector("[role=switch]") && /Details/.test(all()) && /Approved revision1 · weekly-repor/.test(all()) && !/usr_owner/.test(all()) && /Approved\d{1,2} [A-Z][a-z]{2} \d{2}:\d{2}/.test(all()), "a member has On/Off text and sees the details");
  assert(/Only the workspace owner can approve, revoke or delete skills\./.test(drawer()?.querySelector("footer")?.textContent ?? "") && !drawer()?.querySelector("footer button"), "a member's footer says who can act and has no buttons");
  await click(button("See all 8"), "See all");
  assert(tabButton(/Used by/)?.getAttribute("aria-selected") === "true", "See all opens the Used by tab");
  const usedBy = document.body.querySelector("[data-work-panel=used-by]");
  assert(/8 active, 1 archived/.test(usedBy?.textContent ?? ""), "the tab counts active and archived");
  assert([...usedBy!.querySelectorAll(".sk-user-name")].map((n) => n.textContent).join(",") === "ads-agent,agent-a,agent-b,agent-c,agent-d,agent-e,agent-f,copy-agent", "this agent is pinned first, the rest by name, archived hidden");
  assert(/ads-agentthis agent/.test(usedBy?.textContent ?? "") && !usedBy?.querySelector("a[href*=ads-agent]"), "this agent is marked, not linked");
  assert(usedBy?.querySelector("a[href='/agents/copy-agent?tab=skills']"), "another agent links to its Skills tab");
  assert(!usedBy?.querySelector("[aria-haspopup=menu]"), "a member has no row menus");
  const search = usedBy!.querySelector<HTMLInputElement>("input[type=search]")!;
  await React.act(async () => {
    Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")!.set!.call(search, "AGENT-C");
    search.dispatchEvent(new Event("input", { bubbles: true }));
  });
  assert([...document.body.querySelectorAll(".sk-user-name")].map((n) => n.textContent).join(",") === "agent-c", "search narrows the list");
  await click(button("Archived"), "the Archived filter");
  assert(/No agent matches\./.test(document.body.textContent ?? ""), "search plus filter can match nothing");
  await React.act(async () => {
    Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")!.set!.call(search, "");
    search.dispatchEvent(new Event("input", { bubbles: true }));
  });
  assert(/old-agentarchived/.test(document.body.querySelector("[data-work-panel=used-by]")?.textContent ?? "") && !document.body.querySelector("[data-work-panel=used-by] a[href*=old-agent]"), "an archived agent is noted, not linked");
  await click(button("All"), "the All filter");
  assert(document.body.querySelectorAll(".sk-user").length === 9, "All lists archived agents too");
  // The panel's tabs move with the arrow keys.
  await key(tabButton(/Used by/), "ArrowRight");
  assert(tabButton(/Files/)?.getAttribute("aria-selected") === "true" && document.activeElement === tabButton(/Files/), "ArrowRight moves to the next tab and focuses it");
  await closeDrawer();
  await click(row("pricing-check"), "the pricing-check row, no used_by");
  assert(!document.body.querySelector("[data-work-panel=used-by]") && !tabButton(/Used by/) && !document.body.querySelector("[data-work-panel=used-by-summary]"), "Used by is hidden everywhere when the board omits used_by");
  await closeDrawer();
  // An empty list is said, not hidden.
  library = library.map((s) => (s.name === "tone-guide" ? { ...s, used_by: [] } : s));
  await mount(false);
  await click(row("tone-guide"), "the tone-guide row, empty used_by");
  assert(/Used by · 0 active/.test(document.body.textContent ?? "") && /No agent lists this skill yet/.test(document.body.textContent ?? ""), "an empty used_by says so");
  await closeDrawer();
  reset();
  // A bundled name on the profile reads Built-in; an unknown one keeps its words.
  const keep = stored;
  stored = { ...stored, skills: [...stored.skills, "cadence"] };
  await mount(false);
  assert(/cadence\s*Built-in/.test(all()) && /copywriting\s*Not approved in this workspace/.test(all()), "a bundled name is Built-in, an unknown one is not approved");
  assert(/1 of 2 on/.test(all()), "a built-in name does not count as an assigned workspace skill");
  stored = keep;
  await mount(false);
  assert(/Approved · rev 1/.test(row("weekly-report")?.textContent ?? ""), "an approved skill says so");
  assert(/Approved · rev 1Draft rev 2 waiting/.test(row("tone-guide")?.textContent ?? ""), "a newer draft of an approved skill says both");
  assert(/Draft · rev 1/.test(row("pricing-check")?.textContent ?? ""), "a draft says so");
  assert(row("weekly-report")?.textContent?.includes("Synthetic weekly-report guidance."), "a card carries the description");
  assert(switches().length === 0, "a member gets no switches");
  const states = [...host.querySelectorAll(".sk-switch")].map((n) => n.textContent);
  assert(JSON.stringify(states) === JSON.stringify(["On", "Off", "Off"]), `a member sees On and Off as text: ${states}`);
  assert(/copywriting\s*Not approved in this workspace/.test(all()), "a listed name with no approved skill is named as such");
  await click(row("pricing-check"), "the pricing-check row");
  assert(!button("Approve revision 1") && !button("Delete") && !button("Revoke"), "a member's drawer has no owner actions");
  assert(/Authoragent:ads-agent/.test(all()), "the Overview names the author");
  await click(tabButton(/Instructions/), "the Instructions tab");
  assert(/Workspace guidance/.test(all()) && /SKILL\.md/.test(all()), "the file is framed as workspace guidance");
  const preview = document.body.querySelector("[data-view=preview]");
  assert(preview && !document.body.querySelector("[data-view=source]"), "Preview shows alone");
  assert(!/description: x/.test(preview!.textContent ?? "") && !(preview!.textContent ?? "").startsWith("---"), "the frontmatter is not in Preview");
  assert(!document.body.querySelector(".crm-drawer-body img") && !document.body.querySelector(".crm-drawer-body [onerror]") && preview!.querySelector("strong")?.textContent === "not bold", "Preview renders Markdown, never HTML");
  await click(button("Source"), "Source");
  assert(!document.body.querySelector("[data-view=preview]") && document.body.querySelector("[data-view=source]")?.textContent === `---\ndescription: x\n---\n${HOSTILE}`, "Source replaces Preview and is the exact text");
  assert(button("Source")?.getAttribute("aria-pressed") === "true" && button("Preview")?.getAttribute("aria-pressed") === "false", "the segment says which is shown");
  await click(button("Preview"), "Preview");
  assert(document.body.querySelector("[data-view=preview]") && !document.body.querySelector("[data-view=source]"), "Preview replaces Source");
  await click(tabButton(/Files/), "the Files tab");
  const cards = [...document.body.querySelectorAll("details.sk-file-card")];
  assert(cards.length === 2 && /references\/b\.md/.test(cards[0]!.textContent ?? "") && /skill\.json/.test(cards[1]!.textContent ?? ""), "Files lists each reference, then skill.json");
  assert(/Reference text/.test(cards[0]!.textContent ?? "") && cards[1]!.querySelector("pre") && /generated/.test(cards[1]!.textContent ?? ""), "a reference is rendered, skill.json is plain");
  await closeDrawer();

  // ---- owner: the toggle saves the profile's skills at its revision ----
  await mount(true);
  const before = stored.revision;
  const checked = (name: string) => toggle(name)?.getAttribute("aria-checked");
  assert(checked("weekly-report") === "true" && checked("tone-guide") === "false", "the switches show the profile's assignments");
  assert(toggle("pricing-check")?.disabled === true && /Approve first/.test(row("pricing-check")?.parentElement?.textContent ?? ""), "a draft has a disabled switch and says why");
  assert(/On/.test(row("weekly-report")?.parentElement?.querySelector(".sk-switch")?.textContent ?? ""), "a row says On beside its switch");
  let release = () => {};
  holdWrite = new Promise<void>((resolve) => { release = resolve; });
  const box = toggle("tone-guide")!;
  box.focus();
  await click(box, "the tone-guide toggle");
  assert(!box.disabled && box.getAttribute("aria-disabled") === "true" && document.activeElement === box, "a saving toggle stays focusable and focused");
  holdWrite = null;
  release();
  await flush();
  assert(document.activeElement === toggle("tone-guide"), "the toggle keeps focus after the save");
  const assign = profileWrites[profileWrites.length - 1] as { skills: string[]; expectedRevision: number; responsibilities: string };
  assert(JSON.stringify(assign.skills) === JSON.stringify(["weekly-report", "copywriting", "tone-guide"]), "assigning appends the skill");
  assert(assign.expectedRevision === before && assign.responsibilities === "# Ads", "it saves at the page's revision, keeping the stored text");
  assert(checked("tone-guide") === "true" && /Turned on tone-guide\./.test(lastToast()), "the switch shows the saved state");
  await click(toggle("weekly-report"), "the weekly-report toggle");
  const unassign = profileWrites[profileWrites.length - 1] as { skills: string[]; expectedRevision: number };
  assert(unassign.expectedRevision === before + 1 && !unassign.skills.includes("weekly-report"), "the next save uses the advanced revision");

  // Someone else's save: a reload prompt, never a retry that overwrites.
  stored = { ...stored, revision: stored.revision + 1, skills: ["copywriting"] };
  const writesBefore = profileWrites.length;
  await click(toggle("tone-guide"), "the tone-guide toggle again");
  assert(profileWrites.length === writesBefore + 1, "a stale revision is written once and not retried");
  assert(/Someone else changed this agent’s profile\./.test(all()) && button("Reload"), "a stale revision asks for a reload");
  assert([...switches()].every((b) => (b as HTMLButtonElement).disabled), "switches wait for the reload");
  await click(button("Reload"), "the Reload button");
  assert(document.activeElement?.textContent === "Workspace skills", "Reload hands focus to the section");
  assert(checked("tone-guide") === "false" && checked("weekly-report") === "false", "the reload shows the board's assignments");

  // ---- owner decisions ----
  await click(row("pricing-check"), "the pricing-check row");
  assert(button("Approve revision 1")?.disabled === false, "Approve is enabled directly without mandatory dry-run");
  assert(
    Boolean(button("Run dry-run check")) &&
      Boolean(document.body.querySelector("[data-work-panel=skill-safety-scan] > .sk-form-bar > h4.slabel")) &&
      !document.body.querySelector(".sk-safety h4.slabel"),
    "optional dry-run button is shown and capability scan heading sits outside container",
  );
  await click(button("Run dry-run check"), "owner optionally runs dry-run check on pricing-check");
  assert(button("Re-run dry-run") !== undefined, "dry-run button stays available as Re-run dry-run after pass");
  await click(button("Approve revision 1"), "an Approve button on a draft");
  assert(JSON.stringify(calls[calls.length - 1]) === JSON.stringify(["approve", "pricing-check", 1, "pricing-check-d1"]), "Approve sends the shown revision and its digest");
  assert(/Approved revision 1 of pricing-check\./.test(lastToast()) && !button("Delete") && button("Revoke"), "an approved skill offers Revoke, not Delete");
  assert(focusedId() === "wskill-revoke", "focus moves from Approve to the Revoke that replaced it");
  await click(button("Revoke"), "Revoke on pricing-check");
  assert(dialog() && /Revoke pricing-check\?/.test(dialog()!.textContent ?? "") && /Every agent that lists this skill loses it/.test(dialog()!.textContent ?? ""), "Revoke asks first, and without a used_by says every agent");
  assert(calls[calls.length - 1]![0] !== "revoke", "nothing is revoked before the confirm");
  await click(dialogButton("Revoke"), "the confirm Revoke button");
  assert(calls[calls.length - 1]![0] === "revoke" && !dialog(), "the confirm revokes and closes");
  assert(focusedId() === "wskill-approve", "focus moves from Revoke to the Approve that replaced it");
  await closeDrawer();

  // A draft newer than the approval: Approve names and sends that revision.
  await click(row("tone-guide"), "the tone-guide row");
  assert(/Showing draft revision/.test(drawer()?.querySelector(".crm-drawer-pills")?.textContent ?? "") && button("see approved") && button("Revoke") && !button("Delete"), "a newer draft is flagged in the header and an approved skill cannot be deleted from the drawer");
  await click(button("see approved"), "see approved");
  assert(/Showing approved revision/.test(drawer()?.querySelector(".crm-drawer-pills")?.textContent ?? "") && button("see draft") && !button("Approve revision 1"), "the approved revision shows with a way back to the draft");
  await click(button("see draft"), "see draft");
  assert(button("Approve revision 2")?.disabled === false, "rev 2 Approve is enabled directly");
  decisionFails = () => new ApiError("Reload the skill and review it again.", 409, { code: "digest_mismatch" });
  await click(button("Approve revision 2"), "Approve on the newer draft");
  assert(JSON.stringify(calls[calls.length - 1]) === JSON.stringify(["approve", "tone-guide", 2, "tone-guide-d2"]), "the newer revision's digest is sent");
  assert(/This skill changed after it was shown\. Review it again before approving\./.test(lastToast()), "digest_mismatch reads plainly");
  decisionFails = () => new ApiError("Revoke an approved skill first.", 409, { code: "approved_limit" });
  await click(button("Approve revision 2"), "Approve again");
  assert(/as many approved skills as it can hold\. Revoke one first\./.test(lastToast()), "approved_limit reads plainly");
  decisionFails = () => new ApiError("Only owners decide workspace skills.", 403, { code: "owner_required" });
  await click(button("Revoke"), "Revoke");
  await click(dialogButton("Revoke"), "the confirm Revoke button");
  assert(/Only a workspace owner can decide workspace skills\./.test(lastToast()) && !dialog(), "owner_required reads plainly");
  decisionFails = null;
  await closeDrawer();

  // Delete asks first; a skill approved meanwhile is refused in plain words.
  library = [...library, summary("draft-only", 3, null)];
  await mount(true);
  await click(row("draft-only"), "the draft-only row");
  await click(button("Delete"), "Delete on a draft");
  assert(dialog() && calls[calls.length - 1]![0] !== "delete", "Delete asks before anything is sent");
  decisionFails = () => new ApiError("Revoke the skill before deleting it.", 409, { code: "approved_skill" });
  const confirm = [...document.body.querySelectorAll(".s-confirm button")].find((b) => b.textContent === "Delete");
  await click(confirm, "the confirm Delete button");
  assert(JSON.stringify(calls[calls.length - 1]) === JSON.stringify(["delete", "draft-only", 3]), "Delete sends the latest revision");
  assert(/An approved skill can’t be deleted\. Revoke it first\./.test(lastToast()), "approved_skill reads plainly");
  decisionFails = null;
  await click(button("Delete"), "Delete again");
  await click([...document.body.querySelectorAll(".s-confirm button")].find((b) => b.textContent === "Delete"), "confirm again");
  assert(!row("draft-only") && /Deleted draft-only\./.test(lastToast()), "a deleted skill leaves the list");
  assert(document.activeElement?.textContent === "Workspace skills", "focus lands on the section, not the page");

  // ---- CAD-2438: the panel's own switch, Revoke's count, and Turn off for one agent ----
  reset();
  stored = { ...stored, skills: ["weekly-report"], revision: 20 };
  await mount(true);
  await click(row("pricing-check"), "the pricing-check row");
  assert(/Approve first/.test(drawer()?.textContent ?? "") && !drawer()?.querySelector("[role=switch]"), "a draft's panel says Approve first and has no switch");
  await closeDrawer();
  await click(row("weekly-report"), "the weekly-report row");
  const panelSwitch = () => drawer()?.querySelector<HTMLButtonElement>("button[role=switch]");
  assert(panelSwitch()?.getAttribute("aria-label") === "On for ads-agent" && panelSwitch()?.getAttribute("aria-checked") === "true", "the panel has an On for <agent> switch");
  await click(panelSwitch(), "the panel switch");
  assert((profileWrites[profileWrites.length - 1] as { skills: string[] }).skills.length === 0 && panelSwitch()?.getAttribute("aria-checked") === "false", "the panel's switch saves the profile");
  await click(panelSwitch(), "the panel switch again");
  assert(panelSwitch()?.getAttribute("aria-checked") === "true", "and turns it back on");
  // Revoke says how many active agents lose the skill, and Escape cancels it.
  const revokesBefore = calls.filter((c) => c[0] === "revoke").length;
  await click(button("Revoke"), "Revoke on weekly-report");
  assert(/8 active agents lose this skill/.test(dialog()?.textContent ?? ""), "the Revoke confirm shows the active count");
  await key(dialog(), "Escape");
  assert(!dialog() && drawer() && calls.filter((c) => c[0] === "revoke").length === revokesBefore, "Escape cancels the confirm and leaves the panel open");
  assert(document.activeElement === button("Revoke"), "focus returns to the Revoke button");

  // The row menu: arrows, Escape returns focus, and the drawer stays open.
  await click(tabButton(/Used by/), "the Used by tab");
  const menuTrigger = (agent: string) => document.body.querySelector<HTMLButtonElement>(`button[aria-label="Actions for ${agent}"]`);
  const items = () => [...document.body.querySelectorAll<HTMLElement>("[role=menuitem]")];
  assert(menuTrigger("agent-a")?.getAttribute("aria-expanded") === "false" && items().length === 0, "a row menu starts closed");
  await click(menuTrigger("agent-a"), "the agent-a menu");
  assert(menuTrigger("agent-a")?.getAttribute("aria-expanded") === "true" && items().map((i) => i.textContent).join("|").startsWith("Open agent") && /Turn off for this agent/.test(items()[1]?.textContent ?? ""), "the menu offers Open agent, then Turn off");
  assert(document.activeElement === items()[0], "the menu opens on its first item");
  await key(items()[0], "ArrowDown");
  assert(document.activeElement === items()[1], "ArrowDown moves to Turn off");
  await key(items()[1], "ArrowDown");
  assert(document.activeElement === items()[0], "ArrowDown wraps");
  await key(items()[0], "ArrowUp");
  assert(document.activeElement === items()[1], "ArrowUp wraps back");
  await key(items()[1], "Escape");
  assert(items().length === 0 && document.activeElement === menuTrigger("agent-a") && drawer(), "Escape closes the menu, returns focus to its trigger and keeps the panel");
  await click(menuTrigger("agent-a"), "the agent-a menu again");
  // Counted before the dialog opens, so a write made by Escape or Cancel would show.
  const writesBeforeOff = profileWrites.length;
  await click(items()[1], "Turn off for this agent");
  assert(dialog() && /Turn off weekly-report for agent-a\?/.test(dialog()!.textContent ?? "") && /profile, not the skill/.test(dialog()!.textContent ?? ""), "Turn off asks first and says what changes");
  assert(document.activeElement === dialog(), "the dialog takes focus");
  const lastBtn = dialogButton("Turn off")!;
  lastBtn.focus();
  await key(lastBtn, "Tab");
  assert(document.activeElement === dialogButton("Cancel"), "Tab wraps inside the dialog");
  await key(dialogButton("Cancel"), "Escape");
  assert(!dialog() && drawer() && document.activeElement === menuTrigger("agent-a"), "Escape cancels the dialog and returns focus to the menu's trigger");
  assert(profileWrites.length === writesBeforeOff, "a cancelled dialog writes nothing");
  // The owner's own row has no Open agent.
  await click(menuTrigger("ads-agent"), "the ads-agent menu");
  assert(items().length === 1 && /Turn off for this agent/.test(items()[0]!.textContent ?? ""), "this agent's menu only turns the skill off");
  await key(items()[0], "Escape");

  // Turn off for copy-agent: its profile is read, then saved at its revision.
  await click(menuTrigger("copy-agent"), "the copy-agent menu");
  await click(items()[1], "Turn off for this agent");
  await click(dialogButton("Turn off"), "the confirm Turn off button");
  const off = profileWrites[profileWrites.length - 1] as { id: string; skills: string[]; expectedRevision: number };
  assert(off.id === "ap_2" && JSON.stringify(off.skills) === JSON.stringify(["tone-guide"]) && off.expectedRevision === 7, "it saves copy-agent's own skills without the name, at its own revision");
  assert(!dialog() && /Turned off weekly-report for copy-agent\./.test(host.querySelector("[role=status].fixed")?.textContent ?? "") && button("Undo"), "a toast confirms it and offers Undo");
  assert(![...document.body.querySelectorAll(".sk-user-name")].some((n) => n.textContent === "copy-agent"), "the agent leaves the Used by list");
  assert(document.activeElement === tabButton(/Used by/), "focus lands on the tab the row left");
  await click(button("Undo"), "Undo");
  const back = profileWrites[profileWrites.length - 1] as { id: string; skills: string[]; expectedRevision: number };
  assert(back.id === "ap_2" && back.skills.includes("weekly-report") && back.expectedRevision === 8, "Undo turns it back on at the revision now stored");
  assert([...document.body.querySelectorAll(".sk-user-name")].some((n) => n.textContent === "copy-agent") && !host.querySelector("[role=status].fixed"), "the agent is listed again and the toast is gone");
  // A stale revision is reported, never overwritten.
  theirWriteFails = () => new ApiError("Reload the agent profile.", 409, { code: "revision_conflict" });
  const writesBeforeStale = profileWrites.length;
  await click(menuTrigger("copy-agent"), "the copy-agent menu");
  await click(items()[1], "Turn off for this agent");
  await click(dialogButton("Turn off"), "the confirm Turn off button");
  assert(profileWrites.length === writesBeforeStale + 1, "a stale revision is written once, not retried");
  assert(/Someone else changed copy-agent’s profile, so nothing was saved\./.test(drawer()?.textContent ?? "") && !dialog(), "the panel says someone else changed it");
  assert([...document.body.querySelectorAll(".sk-user-name")].some((n) => n.textContent === "copy-agent"), "nothing changed in the list");
  theirWriteFails = null;
  await click([...(drawer()?.querySelectorAll("button") ?? [])].find((b) => b.textContent === "Reload"), "the panel's Reload");
  assert(!/Someone else changed copy-agent/.test(drawer()?.textContent ?? ""), "Reload clears the notice");
  theirWriteFails = () => new ApiError("Owners only.", 403);
  await click(menuTrigger("copy-agent"), "the copy-agent menu");
  await click(items()[1], "Turn off for this agent");
  await click(dialogButton("Turn off"), "the confirm Turn off button");
  assert(toasts[toasts.length - 1]![0] === "err" && /Owners only\./.test(lastToast()), "a refusal reads as the board's words");
  theirWriteFails = null;
  // This agent's own row saves through the page's profile.
  await click(menuTrigger("ads-agent"), "the ads-agent menu");
  await click(items()[0], "Turn off for this agent");
  await click(dialogButton("Turn off"), "the confirm Turn off button");
  const own = profileWrites[profileWrites.length - 1] as { id: string; skills: string[]; expectedRevision: number };
  assert(own.id === "ap_1" && own.skills.length === 0 && own.expectedRevision === stored.revision - 1, "this agent's skills are saved at the page's revision");
  await click(button("Undo"), "Undo on this agent");
  assert((profileWrites[profileWrites.length - 1] as { skills: string[] }).skills.includes("weekly-report"), "Undo turns it back on for this agent");
  await closeDrawer();

  reset();
  library[0]!.used_by = library[0]!.used_by!.map((user) => user.profile_id === "ap_2" ? { ...user, name: "assistant" } : user);
  await mount(true, true);
  await click(row("weekly-report"), "the scoped weekly-report row");
  await click(tabButton(/Used by/), "the scoped Used by tab");
  assert(document.body.querySelector("a[href='/agents/profile/ap_2?tab=skills']")?.textContent === "assistant", "a hired assistant links to its profile Skills, not the personal alias");
  await click(menuTrigger("assistant"), "the hired assistant menu");
  await click(items()[0], "open the hired assistant");
  assert(window.location.pathname === "/agents/profile/ap_2" && window.location.search === "?tab=skills", "the row action opens the same profile Skills route");

  // ---- Pure draft helpers & validation ----
  assert(W.validateSkillName("") === "Enter a skill name.", "empty skill name is rejected");
  assert(W.validateSkillName("Bad_Name") === "Use lowercase letters, digits and hyphens (max 32 characters).", "invalid skill name is rejected");
  assert(W.validateSkillName("weekly-report") === null, "valid skill name passes");
  assert(W.extractDescription("---\ndescription: \"Quoted line\"\n---\nBody") === "Quoted line", "extractDescription reads quoted frontmatter");
  assert(W.extractDescription("---\ndescription: >\n  Line one\n  line two\n---\nBody") === "Line one line two", "extractDescription reads folded frontmatter");
  assert(W.composeSkillMd("One line", "# Title") === "---\ndescription: One line\n---\n\n# Title\n", "composeSkillMd formats frontmatter cleanly");
  assert(JSON.stringify(W.editableReferences({ "SKILL.md": "x", "skill.json": "{}", "references/z.md": "z", "references/a.md": "a" })) === JSON.stringify([{ name: "a.md", content: "a" }, { name: "z.md", content: "z" }]), "editableReferences excludes SKILL.md and skill.json");
  const validBuilt = W.buildDraftFiles({ description: "Run checks", body: "# Steps\n1. Check", references: [{ name: "notes.md", content: "Notes" }] });
  assert(validBuilt.ok && validBuilt.files["SKILL.md"] === "---\ndescription: Run checks\n---\n\n# Steps\n1. Check\n" && validBuilt.files["references/notes.md"] === "Notes" && !("skill.json" in validBuilt.files), "buildDraftFiles outputs SKILL.md and references without skill.json");
  const badDesc = W.buildDraftFiles({ description: "line1\nline2", body: "body", references: [] });
  assert(!badDesc.ok && badDesc.error === "Description must be a single plain line.", "multiline description rejected");
  const emptyBody = W.buildDraftFiles({ description: "desc", body: "   ", references: [] });
  assert(!emptyBody.ok && emptyBody.error === "Enter skill instructions.", "empty body rejected");
  const badRef = W.buildDraftFiles({ description: "desc", body: "body", references: [{ name: "../bad.md", content: "x" }] });
  assert(!badRef.ok && badRef.error === "Reference names must be plain filenames (letters, digits, ., _, -).", "bad reference leaf rejected");
  const tooManyRefs = W.buildDraftFiles({ description: "desc", body: "body", references: Array.from({ length: 16 }, (_, i) => ({ name: `r${i}.md`, content: "x" })) });
  assert(!tooManyRefs.ok && tooManyRefs.error === "A skill can have at most 15 reference files.", ">15 references rejected");
  const tooBigFile = W.buildDraftFiles({ description: "desc", body: "body", references: [{ name: "big.md", content: "x".repeat(16 * 1024 + 1) }] });
  assert(!tooBigFile.ok && tooBigFile.error === "Each reference file must be 16 KiB or smaller.", ">16 KiB reference rejected");
  const tooBigPkg = W.buildDraftFiles({
    description: "desc",
    body: "body",
    references: [{ name: "a.md", content: "x".repeat(12 * 1024) }, { name: "b.md", content: "x".repeat(12 * 1024) }, { name: "c.md", content: "x".repeat(10 * 1024) }],
  });
  assert(!tooBigPkg.ok && tooBigPkg.error === "Total skill package exceeds the 32 KiB limit.", ">32 KiB total package rejected");
  const uploaded = W.parseUploadedSkillFiles([
    { name: "my-skill/SKILL.md", content: "---\ndescription: Uploaded desc\n---\n# Uploaded body" },
    { name: "my-skill/references/guide.md", content: "Guide text" },
    { name: "my-skill/skill.json", content: "{}" },
    { name: "my-skill/scripts/run.sh", content: "echo hi" },
  ]);
  assert(uploaded.description === "Uploaded desc" && uploaded.body === "# Uploaded body" && uploaded.references.length === 1 && uploaded.references[0]!.name === "guide.md" && uploaded.errors.length === 2, "parseUploadedSkillFiles extracts SKILL.md + references and rejects skill.json & scripts");

  // ---- UI: member cannot create or edit drafts; owner can create, edit, and hit revision_conflict ----
  reset();
  draftedRevs = {};
  await mount(false);
  assert(!button("New skill"), "a member sees no New skill button");
  await click(row("weekly-report"), "member opens weekly-report");
  assert(!button("Edit draft") && !drawer()?.querySelector("footer button"), "a member sees no Edit draft or footer buttons");
  await closeDrawer();

  const setInputValue = async (el: HTMLInputElement | HTMLTextAreaElement, value: string) => {
    const proto = el instanceof win.HTMLTextAreaElement ? win.HTMLTextAreaElement.prototype : win.HTMLInputElement.prototype;
    await React.act(async () => {
      Object.getOwnPropertyDescriptor(proto, "value")!.set!.call(el, value);
      el.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await flush();
  };
  const submitEditForm = async (formId: string) => {
    const form = document.body.querySelector<HTMLFormElement>(`form#${formId}`);
    assert(form, `form#${formId} exists`);
    await React.act(async () => {
      form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });
    await flush();
  };

  await mount(true);
  await click(button("New skill"), "owner clicks New skill");
  assert(document.body.querySelector("[data-drawer=skill-new]"), "New workspace skill drawer opens");
  await setInputValue(document.body.querySelector<HTMLInputElement>("form#wskill-create-form input[placeholder='weekly-report']")!, "release-check");
  await setInputValue(document.body.querySelector<HTMLInputElement>("form#wskill-create-form input[placeholder='When an agent should use this skill']")!, "Verify release checklists");
  await setInputValue(document.body.querySelector<HTMLTextAreaElement>("form#wskill-create-form textarea")!, "# Release Check\n\n1. Verify checksums.");
  await click(button("Add reference"), "Add reference");
  await setInputValue(document.body.querySelector<HTMLInputElement>("form#wskill-create-form input[placeholder='checklist.md']")!, "items.md");
  await setInputValue(document.body.querySelector<HTMLTextAreaElement>("form#wskill-create-form textarea[placeholder='Reference text...']")!, "- Item 1");
  await submitEditForm("wskill-create-form");
  const createdCall = calls.find((c) => c[0] === "draft" && c[1] === "release-check");
  assert(createdCall && createdCall[2] === 0, "create draft sends expectedRevision 0");
  assert(!document.body.querySelector("[data-drawer=skill-new]") && drawer()?.getAttribute("aria-label") === "release-check", "create opens SkillDrawer on the new skill");
  assert(/Saved draft revision 1 of release-check\./.test(lastToast()), "toast confirms saved draft");
  assert(button("Approve revision 1")?.disabled === false, "newly created draft allows direct Approve");
  await click(button("Approve revision 1"), "owner approves the newly created skill");
  assert(JSON.stringify(calls[calls.length - 1]) === JSON.stringify(["approve", "release-check", 1, "release-check-d1"]), "Approve works immediately after create");

  // Edit draft on an existing skill -> saves rev 2 -> focuses Approve revision 2.
  await click(button("Edit draft"), "owner clicks Edit draft");
  const editBody = document.body.querySelector<HTMLTextAreaElement>("form#wskill-edit-form textarea");
  assert(editBody && /Verify checksums/.test(editBody.value), "Edit draft pre-fills existing instructions");
  await setInputValue(editBody, "# Release Check\n\n1. Verify checksums.\n2. Verify signatures.");
  await submitEditForm("wskill-edit-form");
  const editCall = calls.filter((c) => c[0] === "draft" && c[1] === "release-check").pop();
  assert(editCall && editCall[2] === 1, "edit draft sends expectedRevision 1");
  assert(button("Approve revision 2")?.disabled === false && focusedId() === "wskill-approve", "drawer updates to rev 2 and focuses Approve revision 2");

  // Revision conflict on Edit draft keeps form open and shows error without losing edits.
  await click(button("Edit draft"), "owner opens Edit draft again");
  const conflictBody = document.body.querySelector<HTMLTextAreaElement>("form#wskill-edit-form textarea")!;
  await setInputValue(conflictBody, "# Unsaved edit");
  draftFails = () => new ApiError("Reload the skill.", 409, { code: "revision_conflict" });
  await submitEditForm("wskill-edit-form");
  draftFails = null;
  assert(document.body.querySelector("form#wskill-edit-form") && /This skill has a newer revision/.test(drawer()?.textContent ?? ""), "revision_conflict keeps edit form open with clear error");
  assert(document.body.querySelector<HTMLTextAreaElement>("form#wskill-edit-form textarea")?.value === "# Unsaved edit", "unsaved edits are preserved on conflict");
  await click(button("Cancel"), "Cancel exits edit mode");
  assert(!document.body.querySelector("form#wskill-edit-form") && drawer(), "Cancel returns to drawer view mode");
  await closeDrawer();

  // ---- WorkspaceSkillsDrawer: workspace-level discovery & creation ----
  reset();
  draftedRevs = {};
  const libChanges: WorkspaceSkillSummary[] = [];
  const mountLibrary = async (writable: boolean) => {
    await React.act(async () => { root.unmount(); });
    root = createRoot(host);
    await React.act(async () => {
      root.render(
        React.createElement(
          NavigationProvider,
          {
            adapter: { navigate: () => {}, href: (h: string) => h, modifiedClicks: "browser" },
            children: React.createElement(WorkspaceSkillsDrawer, {
              writable,
              deps: skillDeps,
              listProfiles: emptyProfiles,
              toast: toast as never,
              onSkillChanged: (s) => libChanges.push(s),
              onClose: () => {},
            }),
          },
        ),
      );
    });
    await flush();
  };

  // Member sees drafts sorted before approved skills, no New skill button, and read-only SkillDrawer.
  await mountLibrary(false);
  const libCards = [...document.body.querySelectorAll<HTMLButtonElement>("[data-workspace-skill]")].map((b) => b.dataset.workspaceSkill);
  assert(
    JSON.stringify(libCards) === JSON.stringify(["pricing-check", "tone-guide", "weekly-report"]),
    `pending drafts sort before approved skills in library drawer: ${JSON.stringify(libCards)}`,
  );
  assert(!button("New skill"), "member sees no New skill button in WorkspaceSkillsDrawer");
  await click(document.body.querySelector("[data-workspace-skill='pricing-check']"), "member opens draft from WorkspaceSkillsDrawer");
  assert(
    drawer()?.getAttribute("aria-label") === "pricing-check" &&
      !document.body.querySelector("[data-drawer=workspace-skills]") &&
      !button("Edit draft") &&
      !drawer()?.querySelector("footer button"),
    "clicking a skill swaps cleanly into read-only SkillDrawer",
  );
  await closeDrawer();
  assert(
    Boolean(document.body.querySelector("[data-drawer=workspace-skills]")),
    "closing SkillDrawer returns to WorkspaceSkillsDrawer",
  );

  // Owner creates a new skill inside WorkspaceSkillsDrawer -> opens SkillDrawer -> approves rev 1.
  await mountLibrary(true);
  await click(button("New skill"), "owner clicks New skill inside WorkspaceSkillsDrawer");
  assert(document.body.querySelector("form#wskill-lib-create-form"), "create form opens in WorkspaceSkillsDrawer");
  await setInputValue(document.body.querySelector<HTMLInputElement>("form#wskill-lib-create-form input[placeholder='weekly-report']")!, "board-hygiene");
  await setInputValue(document.body.querySelector<HTMLInputElement>("form#wskill-lib-create-form input[placeholder='When an agent should use this skill']")!, "Keep ticket queues tidy");
  await setInputValue(document.body.querySelector<HTMLTextAreaElement>("form#wskill-lib-create-form textarea")!, "# Board Hygiene\n\n1. Check blockers.");
  await submitEditForm("wskill-lib-create-form");
  assert(
    drawer()?.getAttribute("aria-label") === "board-hygiene" && Boolean(button("Approve revision 1")),
    "saving in WorkspaceSkillsDrawer opens SkillDrawer ready to approve",
  );
  await click(button("Approve revision 1"), "owner approves board-hygiene from WorkspaceSkillsDrawer");
  assert(
    libChanges.some((s) => s.name === "board-hygiene" && s.approved?.revision === 1),
    "onSkillChanged notifies caller when approved from WorkspaceSkillsDrawer",
  );

  // ---- WorkspaceSkillPicker: approved options only + Manage skills shortcut ----
  reset();
  let pickerClosed = false;
  let libraryOpened = 0;
  await React.act(async () => { root.unmount(); });
  root = createRoot(host);
  await React.act(async () => {
    root.render(
      React.createElement(
        SkillDraftReviewContext.Provider,
        {
          value: {
            writable: true,
            openSkill: () => {},
            openLibrary: () => { libraryOpened += 1; },
            subscribe: () => () => {},
            getSnapshot: () => new Map(),
          },
        },
        React.createElement(WorkspaceSkillPicker, {
          loadSkills: async () => library,
          onSelect: () => {},
          onClose: () => { pickerClosed = true; },
        }),
      ),
    );
  });
  await flush();
  const options = [...host.querySelectorAll("[role=option]")].map((o) => o.textContent ?? "");
  assert(
    options.some((t) => t.includes("weekly-report")) && !options.some((t) => t.includes("pricing-check")),
    `WorkspaceSkillPicker lists only approved skills as slash options: ${JSON.stringify(options)}`,
  );
  assert(
    (host.textContent ?? "").includes("2 drafts waiting"),
    "WorkspaceSkillPicker footer reports unapproved/pending draft count",
  );
  await click(host.querySelector("[data-manage-skills]"), "clicking Manage skills triggers openLibrary");
  assert(pickerClosed && libraryOpened === 1, "Manage skills closes picker and opens library drawer");

  // ---- CAD-2928: Owner 1-click Approve & assign, partial failure honesty, fail-closed refusal, non-owner isolation, and Used by Assign ----
  reset();
  draftedRevs = {};
  const rosterProfiles: WorkspaceAgentProfile[] = [
    { id: "ap_1", name: "ads-agent", role: "Ads" },
    { id: "ap_2", name: "copy-agent", role: "Copywriting" },
  ];
  let rosterCalls = 0;
  const getRosterCalls = () => rosterCalls;
  const listProfiles = async () => {
    rosterCalls += 1;
    return rosterProfiles;
  };
  const mountSkillDrawer = async (opts: {
    name: string;
    writable: boolean;
    initialTab?: "overview" | "instructions" | "used-by" | "files";
    suggestedTargets?: readonly string[];
  }) => {
    await React.act(async () => { root.unmount(); });
    root = createRoot(host);
    await React.act(async () => {
      root.render(
        React.createElement(
          NavigationProvider,
          {
            adapter: { navigate: () => {}, href: (h: string) => h, modifiedClicks: "browser" },
            children: React.createElement(SkillDrawer, {
              key: `${opts.name}:${opts.writable ? "w" : "ro"}`,
              name: opts.name,
              initialTab: opts.initialTab ?? "instructions",
              writable: opts.writable,
              deps: skillDeps,
              assignProfiles: opts.writable
                ? {
                    list: listProfiles,
                    setFor: (skill, user, on) => setProfileSkill(docDeps, user.profile_id, skill, on),
                  }
                : undefined,
              suggestedTargets: opts.suggestedTargets,
              toast: toast as never,
              onClose: () => {},
            }),
          },
        ),
      );
    });
    await flush();
  };

  // Non-owner boundary: listProfiles never called and no assignment pickers/selects render.
  const callsBeforeMember = getRosterCalls();
  await mountSkillDrawer({ name: "pricing-check", writable: false, suggestedTargets: ["copy-agent"] });
  assert(
    getRosterCalls() === callsBeforeMember &&
      !document.body.querySelector("[data-work-panel=approve-assign-picker]") &&
      !document.body.querySelector("[data-work-panel=used-by-assign]"),
    "non-owner never loads specialist roster or sees assignment controls",
  );
  await click(tabButton(/Overview/), "switch member to Overview");
  assert(!document.body.querySelector("[data-work-panel=approve-assign-picker]"), "non-owner sees no picker on Overview either");

  // Owner opens unapproved draft with suggestedTargets ["Copy-Agent", "nonexistent-agent"]:
  // unknown targets ignored, copy-agent pre-checked, Approve runs BEFORE writeProfile.
  const writesBeforeOwner = profileWrites.length;
  const callsBeforeOwner = getRosterCalls();
  await mountSkillDrawer({ name: "pricing-check", writable: true, suggestedTargets: ["Copy-Agent", "nonexistent-agent"] });
  assert(getRosterCalls() === callsBeforeOwner + 1, "owner loads specialist roster");
  const picker = document.body.querySelector("[data-work-panel=approve-assign-picker]");
  assert(
    picker &&
      picker.querySelector("h4.slabel")?.textContent === "Assign on approval" &&
      !picker.querySelector("fieldset, legend") &&
      button("Approve & assign to copy-agent"),
    "copy-agent is pre-selected, Assign on approval sits outside container without fieldset/legend, and button reads Approve & assign to copy-agent",
  );
  const checkboxes = [...picker.querySelectorAll<HTMLInputElement>("input[type=checkbox]")];
  assert(checkboxes.length === 2 && !checkboxes[0]!.checked && checkboxes[1]!.checked, "only matching suggested target is pre-checked");

  // Fail-closed: if approve rejects (digest_mismatch), ZERO profile writes occur.
  decisionFails = () => new ApiError("Digest changed.", 409, { code: "digest_mismatch" });
  await click(button("Approve & assign to copy-agent"), "attempt approve on failing board");
  assert(profileWrites.length === writesBeforeOwner, "refused approval triggers zero profile writes");
  decisionFails = null;

  // Successful 1-click Approve & assign to copy-agent (expectedRevision 7):
  // re-select copy-agent if cleared (it stays checked after approval failure so click succeeds directly).
  const callsBeforeApprove = calls.length;
  await click(button("Approve & assign to copy-agent"), "owner clicks Approve & assign to copy-agent");
  const newApproveIdx = calls.findIndex((c, idx) => idx >= callsBeforeApprove && c[0] === "approve" && c[1] === "pricing-check");
  const addedWrites = profileWrites.slice(writesBeforeOwner);
  assert(newApproveIdx >= 0 && addedWrites.length === 1, "approve and single profile write both execute");
  const assignedWrite = addedWrites[0] as { id: string; skills: string[]; expectedRevision: number };
  assert(
    assignedWrite.id === "ap_2" &&
      assignedWrite.expectedRevision === 7 &&
      assignedWrite.skills.includes("pricing-check"),
    `profile write carries expectedRevision 7 and new skill: ${JSON.stringify(assignedWrite)}`,
  );
  assert(/Approved revision 1 of pricing-check and assigned to copy-agent\./.test(lastToast()), `approve+assign toast: ${lastToast()}`);

  // Partial failure honesty: approve another draft with selected agent whose profile write hits 409 revision_conflict.
  await skillDeps.draft!("partial-skill", { "SKILL.md": "---\ndescription: Partial test\n---\nBody" }, 0);
  theirWriteFails = () => new ApiError("Reload the agent profile.", 409, { code: "revision_conflict" });
  const writesBeforePartial = profileWrites.length;
  await mountSkillDrawer({ name: "partial-skill", writable: true, suggestedTargets: ["copy-agent"] });
  assert(button("Approve & assign to copy-agent"), "partial-skill pre-selects copy-agent");
  await click(button("Approve & assign to copy-agent"), "approve partial-skill while copy-agent profile is stale");
  assert(profileWrites.length === writesBeforePartial + 1, "stale profile write attempted once, never retried");
  assert(library.find((s) => s.name === "partial-skill")?.approved?.revision === 1, "skill approval still stands on partial failure");
  assert(
    toasts[toasts.length - 1]![0] === "warn" &&
      /Approved revision 1 of partial-skill\. Couldn’t assign to copy-agent; open their Skills tab to retry\./.test(lastToast()),
    `partial failure produces honest warn toast: ${lastToast()}`,
  );
  theirWriteFails = null;

  // Used by tab Assign (approved skill): assign tone-guide (currently only on copy-agent) to ads-agent.
  const writesBeforeUsedBy = profileWrites.length;
  await mountSkillDrawer({ name: "tone-guide", writable: true, initialTab: "used-by" });
  const assignBar = document.body.querySelector("[data-work-panel=used-by-assign]");
  const assignSelect = assignBar?.querySelector("select") as HTMLSelectElement | null;
  const optionIds = [...(assignSelect?.options ?? [])].map((o) => o.value).filter(Boolean);
  assert(JSON.stringify(optionIds) === JSON.stringify(["ap_1"]), `Used by select lists only unassigned ads-agent: ${JSON.stringify(optionIds)}`);
  assert(button("Assign")?.disabled === true, "Assign starts disabled until an agent is chosen");
  await React.act(async () => {
    assignSelect!.value = "ap_1";
    assignSelect!.dispatchEvent(new win.Event("change", { bubbles: true }) as unknown as Event);
  });
  await flush();
  await click(button("Assign"), "assign tone-guide to ads-agent from Used by tab");
  const usedByWrite = profileWrites.slice(writesBeforeUsedBy)[0] as { id: string; skills: string[]; expectedRevision: number };
  assert(usedByWrite.id === "ap_1" && usedByWrite.skills.includes("tone-guide"), "Used by Assign writes ads-agent profile");
  assert(/Assigned tone-guide to ads-agent\./.test(lastToast()), `Used by Assign toast: ${lastToast()}`);
  assert([...document.body.querySelectorAll(".sk-user-name")].some((n) => n.textContent === "ads-agent"), "ads-agent now appears in Used by list");

  // parseSkillTargetProfiles accepts both hosted UUIDs and qa-board fixture ids while skipping archived/malformed rows.
  const parsedTargets = parseSkillTargetProfiles([
    { id: "ap_01234567-89ab-cdef-0123-456789abcdef", alias: "bookkeeper", role: "Accounting", status: "active" },
    { id: "ap_qa_writer", alias: "qa-writer", role: "Writer" },
    { id: "ap_qa_writer", alias: "duplicate-writer", role: "Writer" },
    { id: "ap_old", name: "old-agent", role: "Old", status: "archived" },
    { id: "../bad", alias: "traversal", role: "Bad" },
    { id: "", alias: "empty", role: "Bad" },
  ]);
  assert(
    JSON.stringify(parsedTargets) === JSON.stringify([
      { id: "ap_01234567-89ab-cdef-0123-456789abcdef", name: "bookkeeper", role: "Accounting" },
      { id: "ap_qa_writer", name: "qa-writer", role: "Writer" },
    ]),
    `parseSkillTargetProfiles filtered unexpected rows: ${JSON.stringify(parsedTargets)}`,
  );

  // Multi-target selection: Approve & assign (2) assigns sequentially to both checked specialists.
  await skillDeps.draft!("multi-skill", { "SKILL.md": "---\ndescription: Multi test\n---\nBody" }, 0);
  const writesBeforeMulti = profileWrites.length;
  await mountSkillDrawer({ name: "multi-skill", writable: true, suggestedTargets: ["ads-agent", "copy-agent"] });
  assert(button("Approve & assign (2)"), "two suggested targets show Approve & assign (2)");
  await click(button("Approve & assign (2)"), "owner clicks Approve & assign (2)");
  const multiWrites = profileWrites.slice(writesBeforeMulti) as { id: string; skills: string[] }[];
  assert(
    multiWrites.length === 2 &&
      multiWrites[0]!.id === "ap_1" &&
      multiWrites[0]!.skills.includes("multi-skill") &&
      multiWrites[1]!.id === "ap_2" &&
      multiWrites[1]!.skills.includes("multi-skill"),
    `Approve & assign (2) wrote both profiles: ${JSON.stringify(multiWrites)}`,
  );
  assert(
    /Approved revision 1 of multi-skill and assigned to ads-agent, copy-agent\./.test(lastToast()),
    `multi-target toast: ${lastToast()}`,
  );

  await React.act(async () => { root.unmount(); });
  console.log("workspaceSkills checks passed");
}
void main().catch((e: unknown) => { console.error(e); process.exit(1); });
