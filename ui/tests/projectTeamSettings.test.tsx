/** CAD-2884: Hosted Project Team & 3-role Access Management, Project Owner delegation, Viewer read-only mode, and Overview owner surface. */
import type * as HappyDom from "happy-dom";
import type * as ReactModule from "react";
import type * as ReactDomClient from "react-dom/client";
import type * as Locale from "../src/lib/locale";
import type * as PrivateSession from "../src/lib/privateSession";
import type * as Resources from "../src/lib/resources";
import type * as Navigation from "../screen-ui/src/navigation";
import type * as ProjectSettingsModule from "../src/features/projects/ProjectSettings";
import type * as ProjectsOverviewModule from "../src/features/projects/ProjectsOverview";
import type * as PolicyContractModule from "../src/features/projects/policyContract";
import type { ResourceState } from "../src/lib/cache";
import type { IssueCard, Project } from "../src/lib/types";

declare function require(name: string): unknown;

function assert(value: unknown, message: string): asserts value {
  if (!value) throw new Error(message);
}

let act: typeof ReactModule.act;
async function settle(check: () => void) {
  for (let n = 0; n < 100; n++) {
    try {
      check();
      return;
    } catch (error) {
      if (n === 99) throw error;
      await act(async () => {
        await Promise.resolve();
      });
    }
  }
}

async function main() {
  const { Window } = require("happy-dom") as typeof HappyDom;
  const win = new Window({ url: "http://localhost/projects/alpha/settings" });
  for (const name of [
    "window",
    "document",
    "Node",
    "Element",
    "HTMLElement",
    "HTMLInputElement",
    "HTMLSelectElement",
    "HTMLTextAreaElement",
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
  ] as const) {
    Object.defineProperty(globalThis, name, {
      value: name === "window" ? win : win[name],
      configurable: true,
      writable: true,
    });
  }
  for (const name of ["addEventListener", "removeEventListener"] as const) {
    Object.defineProperty(globalThis, name, {
      value: win[name].bind(win),
      configurable: true,
      writable: true,
    });
  }
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });
  Object.defineProperty(globalThis, "requestAnimationFrame", {
    value: (fn: FrameRequestCallback) => {
      fn(0);
      return 0;
    },
    configurable: true,
  });

  const loader = require("module") as {
    prototype: { require: (this: unknown, id: string) => unknown };
  };
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string): unknown {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.call(this, id);
  };

  const React = require("react") as typeof ReactModule;
  act = React.act;
  const { createRoot } = require("react-dom/client") as typeof ReactDomClient;
  const { LocaleProvider } = require("../src/lib/locale") as typeof Locale;
  const { allowPrivateReads } = require("../src/lib/privateSession") as typeof PrivateSession;
  const { resources } = require("../src/lib/resources") as typeof Resources;
  const { NavigationProvider } = require("../screen-ui/src/navigation") as typeof Navigation;
  const ProjectSettings = (
    require("../src/features/projects/ProjectSettings") as typeof ProjectSettingsModule
  ).default;
  const ProjectsOverview = (
    require("../src/features/projects/ProjectsOverview") as typeof ProjectsOverviewModule
  ).default;
  const { readPolicy } = require("../src/features/projects/policyContract") as typeof PolicyContractModule;
  allowPrivateReads();

  const rosterMembers = [
    { userId: "usr_ws", name: "Wayne Owner", email: "wayne@example.test", role: "owner", joinedAt: "2026-01-01" },
    { userId: "usr_powner", name: "Alice Chen", email: "alice@example.test", role: "member", joinedAt: "2026-01-02" },
    { userId: "usr_editor", name: "Bob Lin", email: "bob@example.test", role: "member", joinedAt: "2026-01-03" },
    { userId: "usr_viewer", name: "Carol Wu", email: "carol@example.test", role: "member", joinedAt: "2026-01-04" },
  ];

  const projectMeta: Project = {
    key: "alpha",
    name: "Alpha Project",
    prefix: "ALP",
    goal: "Ship multi-role access.",
    preset: "software",
    components: [],
    repos: [],
    issues: 1,
  };

  const AGENT_STD = "ap_0195a8f2-4c1b-7d2a-9e10-3b2c1a4d5e6f";
  const AGENT_SPEC = "ap_0195b104-8d2e-7a11-8c33-9f4e2a1b0c55";
  const AGENT_ARCHIVED = "ap_01940011-2233-7444-8555-6677889900aa";

  const agentProfiles = [
    { id: AGENT_STD, alias: "Standards Reviewer", role: "reviewer", team_role: "reviewer", model: "inherit", runtimes: [] },
    { id: AGENT_SPEC, alias: "Spec Auditor", role: "reviewer", team_role: "reviewer", model: "inherit", runtimes: [] },
  ];

  type PolicyPayload = {
    state: "ok";
    project: string;
    visibility: "workspace-visible" | "private";
    grants: string[];
    members: Array<{ userId: string; role: "owner" | "member" | "viewer" }>;
    agent_grants?: string[];
    revision: number;
    provenance: string;
    updated_by: string;
    updated_at: string;
    private_available: boolean;
    my_role: "workspace_owner" | "owner" | "member" | "viewer";
    capabilities: {
      can_manage: boolean;
      can_write: boolean;
      can_edit_details: boolean;
      can_archive: boolean;
    };
  };

  let policy: PolicyPayload = {
    state: "ok",
    project: "alpha",
    visibility: "workspace-visible",
    grants: [],
    members: [{ userId: "usr_powner", role: "owner" }],
    agent_grants: [],
    revision: 1,
    provenance: "hosted-owner-attested",
    updated_by: "usr_ws",
    updated_at: "2026-11-28T00:00:00Z",
    private_available: true,
    my_role: "workspace_owner",
    capabilities: {
      can_manage: true,
      can_write: true,
      can_edit_details: true,
      can_archive: true,
    },
  };
  let projectArchived = false;
  let rawPolicyOverride: unknown = null;

  let lastPut: Record<string, unknown> | null = null;
  const json = (value: unknown, status = 200) =>
    new Response(JSON.stringify(value), {
      status,
      headers: { "Content-Type": "application/json" },
    });

  globalThis.fetch = (async (input: unknown, init?: RequestInit) => {
    const url = new URL(
      typeof input === "string" ? input : String((input as Request).url),
      "http://localhost",
    );
    const method = init?.method ?? "GET";
    if (url.pathname === "/api/projects" && method === "GET") {
      return json({ projects: [projectMeta] });
    }
    if (url.pathname === "/api/team/members" && method === "GET") {
      return json({ members: rosterMembers });
    }
    if (url.pathname === "/api/agents" && method === "GET") {
      return json({
        agents: [],
        by_issue: {},
        daemon: { reachable: true },
        profiles: agentProfiles,
        refresh_error: false,
        snapshot_age_secs: 0,
        stale: false,
      });
    }
    if (url.pathname === "/api/projects/alpha/policy" && method === "GET") {
      return json(rawPolicyOverride ?? policy);
    }
    if (url.pathname === "/api/projects/alpha/policy" && method === "PUT") {
      const body = JSON.parse(String(init?.body ?? "{}")) as {
        visibility: "workspace-visible" | "private";
        grants: string[];
        members?: Array<{ userId: string; role: "owner" | "member" | "viewer" }>;
        agent_grants?: string[];
      };
      lastPut = body;
      policy = {
        ...policy,
        visibility: body.visibility,
        grants: [...body.grants],
        members: body.members ? body.members.map((m) => ({ ...m })) : policy.members,
        agent_grants: body.agent_grants ? [...body.agent_grants] : policy.agent_grants,
        revision: policy.revision + 1,
      };
      return json(policy);
    }
    if (url.pathname === "/api/projects/alpha/lifecycle" && method === "GET") {
      return json({
        archive_capability: "cad2255.project-archive.v1",
        project: "alpha",
        archived: projectArchived,
        revision: 0,
        archived_at: projectArchived ? "2026-11-28T01:00:00Z" : null,
        archived_by: projectArchived ? "usr_ws" : null,
        changed_at: null,
        changed_by: null,
        blockers: [],
      });
    }
    return json({ error: `Unexpected ${method} ${url.pathname}` }, 404);
  }) as typeof fetch;

  // 1. Workspace Owner switches existing workspace-visible project to private, adds Viewer, saves.
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const toasts: string[] = [];

  resources.projects.write(() => [projectMeta]);
  await act(async () => {
    root.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(ProjectSettings, {
          project: "alpha",
          projectInfo: projectMeta,
          block: null,
          sessionBlock: null,
          hosted: true,
          onToast: (text: string) => toasts.push(text),
        }),
      ),
    );
  });

  const buttonByText = (text: string) =>
    Array.from(document.querySelectorAll("button")).find((btn) =>
      btn.textContent?.includes(text),
    ) as HTMLButtonElement | undefined;

  await act(async () => buttonByText("Team & Access")?.click());

  await settle(() => {
    assert(
      host.textContent?.includes("Project Team & Access") &&
        host.textContent?.includes("Workspace Owners always have full access to all projects.") &&
        host.textContent?.includes("Alice Chen"),
      `expected Project Team card and owner note, got: ${host.textContent}`,
    );
  });

  // Toggle Private (unblocked by private_available: true).
  const privateBtn = Array.from(host.querySelectorAll("button.ps-visibility")).find((b) =>
    b.textContent?.includes("Private"),
  ) as HTMLButtonElement | undefined;
  assert(privateBtn && !privateBtn.disabled, "Private option should be enabled");
  await act(async () => {
    privateBtn.click();
  });

  // Rows remain clean without inline Edit buttons.
  assert(
    Array.from(host.querySelectorAll(".ps-entity-row button")).length === 0,
    "clean rows must not render inline Edit buttons",
  );

  // Add Carol Wu as Viewer via Add project member modal.
  await settle(() => {
    assert(!buttonByText("Add member")?.disabled, "Add member button ready once roster loads");
  });
  await act(async () => buttonByText("Add member")!.click());
  await settle(() => {
    assert(document.querySelector('[role="dialog"]'), "Add project member modal opened");
  });
  const carolOption = Array.from(document.querySelectorAll('[role="option"]')).find((el) =>
    el.textContent?.includes("Carol Wu"),
  ) as HTMLElement | undefined;
  assert(carolOption, "Carol Wu appears in modal member list");
  await act(async () => carolOption.click());
  const viewerRadio = Array.from(document.querySelectorAll('[role="radio"]')).find((el) =>
    el.textContent?.includes("Viewer"),
  ) as HTMLElement | undefined;
  assert(viewerRadio, "Viewer role card exists in modal");
  await act(async () => viewerRadio.click());
  const confirmMemberBtn = Array.from(document.querySelectorAll('[role="dialog"] button')).find(
    (b) => b.textContent?.trim() === "Add member",
  ) as HTMLButtonElement | undefined;
  assert(confirmMemberBtn && !confirmMemberBtn.disabled, "modal Add member button enabled");
  await act(async () => confirmMemberBtn.click());
  await settle(() => {
    assert(host.textContent?.includes("Carol Wu"), "Carol Wu added to team roster");
    assert(!document.querySelector('[role="dialog"]'), "Add member modal closed");
  });

  // Grant both active agent profiles via Grant agent access modal.
  await settle(() => {
    assert(!buttonByText("Add agent")?.disabled, "Add agent button ready once agent roster loads");
  });
  await act(async () => buttonByText("Add agent")!.click());
  await settle(() => {
    assert(document.querySelector('[role="dialog"]'), "Grant agent access modal opened");
  });
  for (const agentName of ["Standards Reviewer", "Spec Auditor"]) {
    const opt = Array.from(document.querySelectorAll('[role="option"]')).find((el) =>
      el.textContent?.includes(agentName),
    ) as HTMLElement | undefined;
    assert(opt, `${agentName} appears in Grant agent access modal`);
    await act(async () => opt.click());
  }
  const grantAgentsBtn = buttonByText("Grant 2 agents");
  assert(grantAgentsBtn && !grantAgentsBtn.disabled, "Grant 2 agents CTA updates with selection count");
  await act(async () => grantAgentsBtn.click());
  await settle(() => {
    assert(
      host.textContent?.includes("Standards Reviewer") && host.textContent?.includes("Spec Auditor"),
      "granted agents appear in Agent access list",
    );
  });

  const saveBtn = buttonByText("Save policy");
  assert(saveBtn && !saveBtn.disabled, "Save policy should be enabled when private_available=true");
  await act(async () => saveBtn.click());
  await settle(() => {
    assert(lastPut !== null, "PUT /policy should be sent");
    assert(lastPut.visibility === "private", "saved visibility should be private");
    assert(
      JSON.stringify(lastPut.members) ===
        JSON.stringify([
          { userId: "usr_powner", role: "owner" },
          { userId: "usr_viewer", role: "viewer" },
        ]),
      `unexpected saved members: ${JSON.stringify(lastPut.members)}`,
    );
    assert(
      JSON.stringify(lastPut.agent_grants) === JSON.stringify([AGENT_STD, AGENT_SPEC]),
      `unexpected saved agent_grants: ${JSON.stringify(lastPut.agent_grants)}`,
    );
    assert(toasts.includes("Project access saved."), "expected save toast");
  });

  // 1b. Inactive/archived agent warning + removal via Agent access details modal.
  policy = {
    ...policy,
    agent_grants: [AGENT_STD, AGENT_ARCHIVED],
    revision: policy.revision + 1,
  };
  resources.projectPolicy("alpha").write(() => policy);
  await settle(() => {
    assert(
      host.textContent?.includes(AGENT_ARCHIVED) &&
        host.textContent?.includes("not an active profile"),
      "archived agent grant flagged with inactive badge",
    );
  });
  const archivedRow = Array.from(host.querySelectorAll(".ps-entity-row")).find((el) =>
    el.textContent?.includes(AGENT_ARCHIVED),
  ) as HTMLElement | undefined;
  assert(archivedRow, "archived agent row rendered");
  await act(async () => archivedRow.click());
  await settle(() => {
    assert(
      document.querySelector('[role="dialog"]')?.textContent?.includes("archived or inactive"),
      "Agent access details modal warns about inactive profile",
    );
  });
  await act(async () => buttonByText("Remove access")!.click());
  await settle(() => {
    assert(!host.textContent?.includes(AGENT_ARCHIVED), "archived agent removed from draft");
  });
  await act(async () => buttonByText("Save policy")!.click());
  await settle(() => {
    assert(
      JSON.stringify(lastPut?.agent_grants) === JSON.stringify([AGENT_STD]),
      "saving removes archived agent from agent_grants",
    );
  });

  // 2. Non-workspace-owner Project Owner (`block="Only the operator..."`, `sessionBlock=null`)
  // has Project Details, Team, and Archive unlocked, and cannot demote/remove last owner.
  policy = {
    ...policy,
    my_role: "owner",
    capabilities: {
      can_manage: true,
      can_write: true,
      can_edit_details: true,
      can_archive: true,
    },
  };
  await act(async () => {
    root.render(React.createElement("div"));
  });
  resources.projectPolicy("alpha").write(() => policy);
  await act(async () => {
    root.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(ProjectSettings, {
          project: "alpha",
          projectInfo: projectMeta,
          block: "Only the operator can change who can see a project — this session is not the operator's.",
          sessionBlock: null,
          hosted: true,
          archiveWork: {
            state: { data: [], status: "empty", error: null, inFlight: false, asOf: Date.now() },
            retry: () => { throw new Error("Unexpected retry for loaded work"); },
          },
          onToast: () => {},
        }),
      ),
    );
  });

  await settle(() => {
    assert(buttonByText("Archive project") && !buttonByText("Archive project")!.disabled, "Project Owner can archive");
    assert(buttonByText("Save details") !== undefined, "Project Owner sees unlocked details form");
  });
  await act(async () => buttonByText("Team & Access")?.click());
  await settle(() => {
    assert(
      host.textContent?.includes("A project must keep at least one Project Owner."),
      "last Project Owner safeguard notice shown",
    );
  });
  const aliceRow = Array.from(host.querySelectorAll(".ps-entity-row")).find((el) =>
    el.textContent?.includes("Alice Chen"),
  ) as HTMLElement | undefined;
  assert(aliceRow, "Alice Chen row exists");
  await act(async () => aliceRow.click());
  await settle(() => {
    const dialog = document.querySelector('[role="dialog"]');
    assert(dialog, "Edit member access modal opened");
    const memberRadio = Array.from(dialog.querySelectorAll('[role="radio"]')).find((el) =>
      el.textContent?.includes("Member"),
    ) as HTMLButtonElement | undefined;
    assert(memberRadio?.disabled === true, "last Project Owner cannot demote self in modal");
    assert(buttonByText("Remove from project")?.disabled === true, "last Project Owner cannot remove self");
  });
  await act(async () => buttonByText("Cancel")?.click());

  // 3. Viewer (`my_role="viewer"`) sees read-only Viewer notice and no edit controls.
  policy = {
    ...policy,
    my_role: "viewer",
    capabilities: {
      can_manage: false,
      can_write: false,
      can_edit_details: false,
      can_archive: false,
    },
  };
  await act(async () => {
    root.render(React.createElement("div"));
  });
  resources.projectPolicy("alpha").write(() => policy);
  await act(async () => {
    root.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(ProjectSettings, {
          project: "alpha",
          projectInfo: projectMeta,
          block: "Only the operator can change who can see a project — this session is not the operator's.",
          sessionBlock: null,
          hosted: true,
          onToast: () => {},
        }),
      ),
    );
  });

  await act(async () => buttonByText("Team & Access")?.click());
  await settle(() => {
    assert(
      host.textContent?.includes("You have read-only Viewer access to this project."),
      "Viewer read-only message must appear",
    );
    assert(buttonByText("Save policy") === undefined, "Viewer cannot save policy");
    assert(buttonByText("Add member") === undefined && buttonByText("Add agent") === undefined, "Viewer sees no add triggers");
  });
  await act(async () => buttonByText("General")?.click());
  await settle(() => {
    assert(
      host.textContent?.includes("Project lifecycle") &&
        host.textContent?.includes("You have read-only Viewer access to this project."),
      "lifecycle resolves read-only notice for Viewer",
    );
    assert(buttonByText("Archive project") === undefined, "Viewer cannot archive");
  });

  // 4. ProjectsOverview displays Project Owner(s) and Read-only Viewer pill.
  const emptyIssues: ResourceState<IssueCard[]> = {
    status: "ok",
    data: [],
    error: null,
    inFlight: false,
    asOf: Date.now(),
  };
  await act(async () => {
    root.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(
          NavigationProvider,
          { adapter: { navigate: () => {}, href: (h: string) => h, modifiedClicks: "browser" as const }, children: null },
          React.createElement(ProjectsOverview, {
            project: "alpha",
            projects: [projectMeta],
            issues: emptyIssues,
            onOpenIssue: () => {},
            onRetry: () => {},
            hosted: true,
            projectPolicy: readPolicy(policy, true),
          }),
        ),
      ),
    );
  });
  await settle(() => {
    assert(
      host.textContent?.includes("Project owner:") &&
        host.textContent?.includes("Alice Chen") &&
        host.textContent?.includes("Read-only Viewer"),
      `expected owner and Viewer badge on Overview, got: ${host.textContent}`,
    );
  });

  // 5. Archived project locks Team & Access + Agent access controls.
  projectArchived = true;
  policy = {
    ...policy,
    my_role: "workspace_owner",
    capabilities: { can_manage: true, can_write: true, can_edit_details: true, can_archive: true },
  };
  await act(async () => root.render(React.createElement("div")));
  resources.projectPolicy("alpha").write(() => policy);
  await act(async () => {
    root.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(ProjectSettings, {
          project: "alpha",
          projectInfo: projectMeta,
          block: null,
          sessionBlock: null,
          archived: true,
          hosted: true,
          onToast: () => {},
        }),
      ),
    );
  });
  await act(async () => buttonByText("Team & Access")?.click());
  await settle(() => {
    assert(
      host.textContent?.includes("This project is archived. Restore it before changing its access policy."),
      "archived policy lock message shown",
    );
    assert(buttonByText("Add agent") === undefined && buttonByText("Save policy") === undefined, "archived project hides edit actions");
  });
  projectArchived = false;

  // 6. Malformed agent_grants from server fails closed without displaying grants.
  rawPolicyOverride = { ...policy, agent_grants: ["ap_not-a-uuid"] };
  await act(async () => root.render(React.createElement("div")));
  resources.projectPolicy("alpha").write(() => rawPolicyOverride);
  await act(async () => {
    root.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(ProjectSettings, {
          project: "alpha",
          projectInfo: projectMeta,
          block: null,
          sessionBlock: null,
          hosted: true,
          onToast: () => {},
        }),
      ),
    );
  });
  await act(async () => buttonByText("Team & Access")?.click());
  await settle(() => {
    const alert = host.querySelector('[role="alert"]');
    assert(
      alert?.textContent?.includes("the policy agent_grants are malformed"),
      `malformed agent_grants must fail closed, got: ${alert?.textContent}`,
    );
    assert(!host.textContent?.includes("Standards Reviewer"), "unreadable policy hides grants");
  });
  rawPolicyOverride = null;

  // 7. zh-TW locale renders translated Project Team & Access UI cleanly.
  localStorage.setItem("cadence-locale", "zh-TW");
  await act(async () => {
    root.render(React.createElement("div"));
  });
  resources.projectPolicy("alpha").write(() => policy);
  await act(async () => {
    root.render(
      React.createElement(
        LocaleProvider,
        null,
        React.createElement(ProjectSettings, {
          project: "alpha",
          projectInfo: projectMeta,
          block: null,
          sessionBlock: null,
          hosted: true,
          onToast: () => {},
        }),
      ),
    );
  });
  await act(async () => buttonByText("團隊與存取權限")?.click());
  await settle(() => {
    assert(
      host.textContent?.includes("專案團隊與存取權限") &&
        host.textContent?.includes("工作區擁有者對所有專案一律保有完整存取權。") &&
        host.textContent?.includes("代理存取權限"),
      `expected zh-TW translations in Project Team & Agent access UI, got: ${host.textContent}`,
    );
  });

  localStorage.removeItem("cadence-locale");
  await act(async () => {
    root.unmount();
  });
  console.log("projectTeamSettings tests passed");
}

main().catch((err) => {
  console.error(err);
  throw err;
});
