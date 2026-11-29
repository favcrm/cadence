/** CAD-2904: ProjectSettings SettingsLayout tabs, Review & Delivery UI + model guardrails, and Overview card. */
import type * as HappyDom from "happy-dom";
import type * as ReactModule from "react";
import type * as ReactDomClient from "react-dom/client";
import type * as Locale from "../src/lib/locale";
import type * as PrivateSession from "../src/lib/privateSession";
import type * as Resources from "../src/lib/resources";
import type * as Navigation from "../screen-ui/src/navigation";
import type * as ProjectSettingsModule from "../src/features/projects/ProjectSettings";
import type * as ProjectsOverviewModule from "../src/features/projects/ProjectsOverview";
import type * as ModelModule from "../src/features/projects/reviewWorkflowModel";
import type * as RouterModule from "../src/lib/router";
import type { ResourceState } from "../src/lib/cache";
import type {
  IssueCard,
  Project,
  ProjectReviewWorkflow,
  ProjectReviewWorkflowResponse,
} from "../src/lib/types";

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
  const win = new Window({ url: "http://localhost/projects/alpha/settings?tab=review" });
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
  const model = require("../src/features/projects/reviewWorkflowModel") as typeof ModelModule;
  const router = require("../src/lib/router") as typeof RouterModule;
  allowPrivateReads();

  // 1. Unit checks: presets, Stage 1 duplicate-profile guardrail, payload normalization, router tab.
  const marketingWf = model.presetSuggestedWorkflow(
    "marketing",
    [
      { id: "ap_brand", name: "Nora", role: "brand", status: "active" },
      { id: "ap_fact", name: "Leo", role: "editor", status: "active" },
    ],
    { repos: [], delivery: null },
  );
  assert(marketingWf.action === "accept_artifact", "marketing preset defaults to accept_artifact");
  assert(
    marketingWf.stages[0]?.slots.map((s) => s.key).join(",") === "brand-voice,fact-check",
    "marketing preset seeds domain-generic slots",
  );
  assert(
    marketingWf.stages[0]?.slots.every((s) => s.evidence_kind === undefined),
    "accept_artifact strips evidence_kind",
  );

  const dupCheck = model.validateWorkflowDraft(
    {
      action: "accept_artifact",
      stages: [
        {
          slots: [
            { key: "scope", profile: "ap_brand", brief: "Check scope" },
            { key: "tone", profile: "ap_brand", brief: "Check tone" },
          ],
        },
      ],
    },
    { repos: [], delivery: null },
  );
  assert(!dupCheck.valid && dupCheck.duplicateStageOneProfiles[0] === "ap_brand", "Stage 1 duplicate profile blocked");

  const parsedLoc = router.readLocation("/projects/alpha/settings", "?tab=review");
  assert(
    parsedLoc.route.screen === "projects" &&
      parsedLoc.route.section === "settings" &&
      parsedLoc.route.settingsTab === "review",
    "router parses ?tab=review on /projects/:slug/settings",
  );
  assert(
    router.locationHref(parsedLoc) === "/projects/alpha/settings?tab=review",
    "router serializes settingsTab=review",
  );
  const switchedToTeam = router.goTo(parsedLoc, {
    screen: "projects",
    slug: "alpha",
    section: "settings",
    settingsTab: "team",
  });
  assert(
    router.locationHref(switchedToTeam) === "/projects/alpha/settings?tab=team",
    "goTo preserves settingsTab=team when switching tabs from ?tab=review",
  );

  // Verify enqueue_pr rejects reusing one profile across Stage 1 and Stage 2, and
  // accept_artifact is blocked while PR delivery bindings remain.
  const multiStageDup = model.validateWorkflowDraft(
    {
      action: "enqueue_pr",
      stages: [
        { slots: [{ key: "standards", profile: "ap_brand", brief: "Check 1", evidence_kind: "standards" }] },
        { slots: [{ key: "spec-security", profile: "ap_brand", brief: "Check 2", evidence_kind: "spec-security" }] },
      ],
    },
    { repos: ["org/repo"], delivery: "rules:", assigned_reviews: { overridable_slots: [] } },
  );
  assert(!multiStageDup.valid && multiStageDup.duplicateWorkflowProfiles[0] === "ap_brand", "enqueue_pr blocks duplicate profile across stages");

  const artifactConflict = model.validateWorkflowDraft(
    {
      action: "accept_artifact",
      stages: [{ slots: [{ key: "peer-review", profile: "ap_brand", brief: "Check" }] }],
    },
    { repos: ["org/repo"], delivery: "rules:", assigned_reviews: { overridable_slots: [] } },
  );
  assert(!artifactConflict.valid && artifactConflict.artifactBlocked, "accept_artifact blocked while PR bindings exist");

  // 2. Integration: ProjectSettings -> Review & Delivery tab for Workspace Owner vs non-owner vs 404.
  const projectMeta: Project = {
    key: "alpha",
    name: "Alpha Campaign",
    prefix: "ALP",
    goal: "Launch Q4 deck.",
    preset: "marketing",
    components: [],
    repos: [],
    issues: 2,
  };

  let workflowRes: ProjectReviewWorkflowResponse = {
    state: "not_stored",
    project: "alpha",
    revision: null,
    repos: [],
    delivery: null,
    assigned_reviews: null,
    review_workflow: null,
    profiles: [
      { id: "ap_brand", name: "Nora", role: "brand", status: "active" },
      { id: "ap_fact", name: "Leo", role: "editor", status: "active" },
    ],
    my_role: "workspace_owner",
    can_manage: true,
  };
  let workflowStatus = 200;
  let lastSavedPayload: { expected_revision: number | null; review_workflow: ProjectReviewWorkflow | null } | null =
    null;

  let policyRes: Record<string, unknown> = {
    state: "ok",
    project: "alpha",
    visibility: "workspace-visible",
    grants: [],
    members: [],
    revision: 1,
    provenance: "hosted-owner-attested",
    updated_by: "usr_ws",
    updated_at: "2026-11-28T00:00:00Z",
    private_available: true,
    my_role: workflowRes.my_role,
    capabilities: {
      can_manage: workflowRes.can_manage,
      can_write: true,
      can_edit_details: workflowRes.can_manage,
      can_archive: workflowRes.can_manage,
    },
  };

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
    if (url.pathname === "/api/projects/alpha/policy" && method === "GET") {
      return json({
        ...policyRes,
        my_role: workflowRes.my_role,
        capabilities: {
          can_manage: workflowRes.can_manage,
          can_write: true,
          can_edit_details: workflowRes.can_manage,
          can_archive: workflowRes.can_manage,
        },
      });
    }
    if (url.pathname === "/api/projects/alpha/lifecycle" && method === "GET") {
      return json({ error: "unsupported" }, 501);
    }
    if (url.pathname === "/api/projects/alpha/review-workflow" && method === "GET") {
      if (workflowStatus !== 200) return json({ error: "not available" }, workflowStatus);
      return json(workflowRes);
    }
    if (url.pathname === "/api/projects/alpha/review-workflow" && method === "PUT") {
      const body = JSON.parse(String(init?.body ?? "{}")) as {
        expected_revision: number | null;
        review_workflow: ProjectReviewWorkflow | null;
      };
      lastSavedPayload = body;
      workflowRes = {
        ...workflowRes,
        state: "recorded",
        revision: 1,
        review_workflow: body.review_workflow,
      };
      return json(workflowRes);
    }
    return json({ error: `unexpected ${method} ${url.pathname}` }, 404);
  }) as typeof fetch;

  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const toasts: string[] = [];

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
          tab: "review",
          onToast: (text: string) => toasts.push(text),
        }),
      ),
    );
  });

  const buttonByText = (text: string) =>
    Array.from(document.querySelectorAll("button")).find((btn) =>
      btn.textContent?.includes(text),
    ) as HTMLButtonElement | undefined;

  await settle(() => {
    assert(buttonByText("Seed preset defaults"), "expected Seed preset defaults button");
  });

  await act(async () => buttonByText("Seed preset defaults")!.click());
  await settle(() => {
    assert(
      host.textContent?.includes("brand-voice") && host.textContent?.includes("fact-check"),
      "seeded slots rendered in .settings-rows",
    );
    assert(buttonByText("Save workflow"), "contextual Save workflow button appeared");
  });

  // Open drawer by clicking the first clean pass row (no inline Edit button).
  const slotRows = Array.from(host.querySelectorAll(".prw-slot-row")) as HTMLElement[];
  assert(slotRows.length === 2, "expected two clickable slot rows");
  assert(
    Array.from(host.querySelectorAll(".prw-slot-row button")).length === 0,
    "review pass rows must not render inline Edit buttons",
  );
  await act(async () => slotRows[0]!.click());
  await settle(() => {
    assert(document.querySelector("textarea"), "SettingsDrawer opened with review brief textarea");
  });
  await act(async () => buttonByText("Apply")!.click());

  await act(async () => buttonByText("Save workflow")!.click());
  await settle(() => {
    assert(lastSavedPayload !== null, "expected PUT /review-workflow");
    assert(lastSavedPayload.expected_revision === null, "expected_revision starts null");
    assert(
      lastSavedPayload.review_workflow?.action === "accept_artifact" &&
        lastSavedPayload.review_workflow.stages[0]?.slots.length === 2,
      "saved seeded workflow",
    );
    assert(toasts.includes("Review workflow saved."), "expected save toast");
  });

  // 3. ProjectsOverview shows Review workflow summary card pointing to /projects/alpha/settings?tab=review.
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
          }),
        ),
      ),
    );
  });
  await settle(() => {
    assert(
      host.textContent?.includes("Review workflow") &&
        host.textContent?.includes("brand-voice") &&
        host.querySelector('a[href="/projects/alpha/settings?tab=review"]'),
      `expected Review workflow summary card on Overview, got: ${host.textContent}`,
    );
  });

  // 4. Non-owner sees read-only Review & Delivery view without Save workflow / Edit controls.
  workflowRes = { ...workflowRes, my_role: "member", can_manage: false };
  await act(async () => root.render(React.createElement("div")));
  resources.projectReviewWorkflow("alpha").write(() => workflowRes);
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
          tab: "review",
          onToast: () => {},
        }),
      ),
    );
  });
  await settle(() => {
    assert(
      host.textContent?.includes("Only Workspace Owners can change this project's review workflow."),
      "expected read-only owner notice",
    );
    assert(buttonByText("Save workflow") === undefined, "non-owner cannot save workflow");
    assert(
      host.querySelector('.prw-slot-row[aria-label^="Review pass details:"]') !== null,
      "non-owner can click pass row to inspect details",
    );
  });

  // 4b. Private project guides owner when a reviewer lacks agent_grants and scopes preset seeding.
  const GRANT_BRAND = "ap_0195a8f2-4c1b-7d2a-9e10-3b2c1a4d5e6f";
  const GRANT_FACT = "ap_0195b104-8d2e-7a11-8c33-9f4e2a1b0c55";
  workflowRes = {
    ...workflowRes,
    my_role: "workspace_owner",
    can_manage: true,
    profiles: [
      { id: GRANT_BRAND, name: "Nora", role: "brand", status: "active" },
      { id: GRANT_FACT, name: "Leo", role: "editor", status: "active" },
    ],
    review_workflow: {
      action: "accept_artifact",
      stages: [
        {
          slots: [
            { key: "brand-voice", profile: GRANT_BRAND, brief: "Check brand." },
            { key: "fact-check", profile: GRANT_FACT, brief: "Check facts." },
          ],
        },
      ],
    },
  };
  policyRes = {
    state: "ok",
    project: "alpha",
    visibility: "private",
    grants: [],
    members: [],
    agent_grants: [GRANT_BRAND],
    revision: 2,
    provenance: "hosted-owner-attested",
    updated_by: "usr_ws",
    updated_at: "2026-11-28T00:00:00Z",
    private_available: true,
    my_role: "workspace_owner",
    capabilities: { can_manage: true, can_write: true, can_edit_details: true, can_archive: true },
  };
  await act(async () => root.render(React.createElement("div")));
  resources.projectPolicy("alpha").write(() => policyRes);
  resources.projectReviewWorkflow("alpha").write(() => workflowRes);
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
          tab: "review",
          onToast: () => {},
        }),
      ),
    );
  });
  await settle(() => {
    assert(
      host.textContent?.includes("Only granted agent profiles can review this private project (1/2).") &&
        host.textContent?.includes("No project access") &&
        buttonByText("Manage agent access") !== undefined,
      `expected private project agent_grants guidance, got: ${host.textContent}`,
    );
    assert(
      host.querySelectorAll(".prw-slot-row.is-invalid").length === 1,
      "ungranted pass row flagged invalid",
    );
  });

  // Reset to default and verify Seed preset defaults only seeds granted profile (ap_brand).
  await act(async () => buttonByText("Reset to default")!.click());
  await act(async () => buttonByText("Seed preset defaults")!.click());
  await settle(() => {
    assert(
      host.querySelectorAll(".prw-slot-row").length === 1 &&
        host.textContent?.includes("Nora") &&
        !host.textContent?.includes("Leo"),
      "Seed preset defaults skips ungranted agent profiles",
    );
  });

  // Zero granted agents disables Seed preset defaults and prompts Team & Access.
  policyRes = {
    ...policyRes,
    agent_grants: [],
    revision: 3,
  };
  resources.projectPolicy("alpha").write(() => policyRes);
  await act(async () => buttonByText("Reset to default")!.click());
  await settle(() => {
    assert(
      host.textContent?.includes("No agent profiles have access to this private project yet.") &&
        buttonByText("Seed preset defaults")?.disabled === true,
      "zero agent grants disables preset seeding with clear guidance",
    );
  });

  // 5. 404/501 omits error alert gracefully.
  workflowStatus = 501;
  await act(async () => root.render(React.createElement("div")));
  await act(async () => {
    resources.projectReviewWorkflow("alpha").invalidate();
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
          tab: "review",
          onToast: () => {},
        }),
      ),
    );
  });
  await settle(() => {
    assert(
      host.textContent?.includes("Review workflow settings are not available on this workspace yet."),
      "expected graceful 501 notice",
    );
    assert(!host.querySelector("[role='alert']"), "501 must not show error alert");
  });

  await act(async () => root.unmount());
  console.log("projectReviewWorkflow UI tests passed");
}

main().catch((err) => {
  console.error(err);
  throw err;
});
