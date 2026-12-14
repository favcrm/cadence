export {};
/**
 * CAD-3088: Generic Bot Creator in RecruitChat, staged agent_profile_propose_create
 * rendering, and turnText labels.
 */
import type * as StagedWriteModule from "../src/features/decisions/stagedWrite";
import type * as TurnTextModule from "../src/features/home/turnText";

declare function require(name: string): any;
declare const process: { exit(code?: number): never };

function assert(value: unknown, why: string): asserts value {
  if (!value) throw new Error(why);
}

function eq(a: unknown, b: unknown, why: string): void {
  const x = JSON.stringify(a);
  const y = JSON.stringify(b);
  if (x !== y) throw new Error(`${why}: got ${x}, want ${y}`);
}

const text = (el: Element | null | undefined): string => (el?.textContent ?? "").replace(/\s+/g, " ").trim();

async function flush(): Promise<void> {
  await React_act_flush();
}

let actFn: ((cb: () => Promise<void> | void) => Promise<void>) | null = null;
async function React_act_flush(): Promise<void> {
  if (actFn) {
    await actFn(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    return;
  }
  await Promise.resolve();
  await new Promise((resolve) => setTimeout(resolve, 0));
}

async function settle(check: () => void, tries = 50): Promise<void> {
  for (let i = 0; i < tries; i++) {
    try {
      check();
      return;
    } catch (error) {
      if (i === tries - 1) throw error;
      await flush();
    }
  }
}

async function main() {
  const { Window } = require("happy-dom");
  const win = new Window({ url: "http://localhost/" });
  for (const name of [
    "window",
    "document",
    "Node",
    "Element",
    "HTMLElement",
    "HTMLInputElement",
    "HTMLSelectElement",
    "HTMLTextAreaElement",
    "HTMLDetailsElement",
    "SVGElement",
    "navigator",
    "MutationObserver",
    "ResizeObserver",
    "Event",
    "MouseEvent",
    "KeyboardEvent",
    "location",
    "history",
    "localStorage",
    "sessionStorage",
  ]) {
    Object.defineProperty(globalThis, name, { value: name === "window" ? win : win[name], configurable: true, writable: true });
  }
  for (const name of ["addEventListener", "removeEventListener"]) {
    Object.defineProperty(globalThis, name, { value: win[name].bind(win), configurable: true, writable: true });
  }
  Object.defineProperty(globalThis, "crypto", { value: require("crypto").webcrypto, configurable: true });
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });

  const loader = require("module");
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.apply(this, arguments);
  };

  const React = require("react") as typeof import("react");
  actFn = React.act;
  const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
  const { EnsureLocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
  const {
    approvable,
    failureReason,
    parseStagedList,
    parseStagedRow,
    stagedDomain,
  } = require("../src/features/decisions/stagedWrite") as typeof StagedWriteModule;
  const { stepDisplay, toolLabel, toolSubject } = require("../src/features/home/turnText") as typeof TurnTextModule;
  const AgentProfileCreatePreview = (require("../src/features/decisions/AgentProfileCreatePreview") as typeof import("../src/features/decisions/AgentProfileCreatePreview")).default;
  const StagedWriteDetail = (require("../src/features/decisions/StagedWriteDetail") as typeof import("../src/features/decisions/StagedWriteDetail")).default;
  const { createDecisionsStore } = require("../src/features/decisions/useDecisions") as typeof import("../src/features/decisions/useDecisions");
  const { TurnStagedCards } = require("../src/features/home/TurnRichCards") as typeof import("../src/features/home/TurnRichCards");
  const { StagedSourceContext } = require("../src/ui/StagedChip") as typeof import("../src/ui/StagedChip");
  const { canvasSnapshot, resetCanvas } = require("../src/features/canvas/canvasStore") as typeof import("../src/features/canvas/canvasStore");
  const RecruitChatModule = require("../src/features/agents/RecruitChat") as typeof import("../src/features/agents/RecruitChat");
  const RecruitChat = RecruitChatModule.default;
  const { GUIDED_BOT_CREATOR_PROMPT, suggestedBotPrompts } = RecruitChatModule;

  // ---- 1. stagedWrite parsing for agent_profile_propose_create ----
  const proposer = {
    scope: "workspace" as const,
    conversation_id: "conv-recruit",
    identity: { name: "Master", tone: null, look: "robot", revision: 1 },
  };
  const digest = `sha256:${"a".repeat(64)}`;
  const rawCreateRow = {
    id: "ab0123456789abcdef0123456789abcd",
    tool: "agent_profile_propose_create",
    status: "pending",
    createdAt: Date.now() - 30_000,
    decidedAt: null,
    title: "Create Support Bot",
    proposer,
    input: {
      alias: "support-bot\u202e",
      name: "Support Bot",
      role: "Customer Support Specialist",
      icon: "headset",
      catalogue: "whatsapp-support",
      default_project: "SUP",
      allowed_callers: ["waba", "master"],
      app_links: ["waba", "crm"],
      knowledge_files: ["agents/support-bot/knowledge/faq.md", "agents/support-bot/knowledge/refunds.md"],
      skills: ["triage", "refund-sop"],
      approve_skill_drafts: [{ name: "refund-sop", revision: 2, digest }],
      enabled_tools: ["whatsapp_auto_reply", "cadence_writes"],
      responsibilities: "Handle inbound customer inquiries and escalate refund exceptions.",
      model: "claude-sonnet-4",
    },
    changes_complete: true,
    effects: { summary: "Creates @support-bot in the workspace.", runs_as: "you" },
  };

  const parsed = parseStagedRow(rawCreateRow);
  assert(parsed !== null, "parses valid agent_profile_propose_create row");
  assert(parsed.kind === "agent_profile_propose_create", "kind is agent_profile_propose_create");
  const proposal = parsed.agentProfileCreate;
  assert(proposal !== undefined, "extracts agentProfileCreate payload");
  eq(proposal.alias, "support-bot[U+202E]", "replaces bidi control chars cleanly in alias");
  eq(proposal.catalogue, "whatsapp-support", "identifies catalogue source");
  eq(proposal.defaultProject, "SUP", "extracts default_project");
  eq(proposal.appLinks, ["waba", "crm"], "extracts app_links into appLinks");
  eq(proposal.knowledgeFiles.length, 2, "extracts knowledge_files");
  eq(proposal.knowledgeFiles[0]?.path, "agents/support-bot/knowledge/faq.md", "preserves knowledge file path");
  eq(proposal.skills, ["triage", "refund-sop"], "extracts skills");
  eq(proposal.enabledTools, ["whatsapp_auto_reply", "cadence_writes"], "extracts enabled_tools");
  eq(proposal.approveSkillDrafts, [{ name: "refund-sop", revision: 2, digest }], "extracts skill draft pins");
  eq(approvable(parsed), true, "complete agent_profile_propose_create is approvable");
  eq(stagedDomain(parsed), "workspace", "stagedDomain classifies create proposal under workspace");

  const incomplete = parseStagedRow({ ...rawCreateRow, changes_complete: false });
  assert(incomplete !== null && approvable(incomplete) === false, "incomplete proposal is not approvable");
  eq(parseStagedRow({ ...rawCreateRow, input: {} }), null, "drops row missing both alias and name");
  eq(parseStagedRow({ ...rawCreateRow, input: "invalid" }), null, "drops row with non-object input");
  eq(parseStagedList({ actions: [rawCreateRow, { id: "bad", tool: "agent_profile_propose_create" }] })?.length, 1, "parseStagedList filters malformed create row");

  const customParsed = parseStagedRow({
    ...rawCreateRow,
    id: "cd0123456789abcdef0123456789abcd",
    input: {
      alias: "billing-chaser",
      name: "Billing Chaser",
      responsibilities: "Draft overdue invoice follow-ups.",
      enabled_tools: [],
      allowed_apps: ["accounting"],
      knowledge_files: [
        { filename: "smoke-faq.md", content: "# Smoke FAQ\n\nReversible E2E." },
      ],
    },
  });
  const customProposal = customParsed?.agentProfileCreate;
  assert(customParsed !== null && customProposal !== undefined, "parses custom create row");
  eq(customProposal!.catalogue, null, "custom row has null catalogue");
  eq(customProposal!.allowedApps, ["accounting"], "falls back to allowed_apps when app_links omitted");
  eq(
    customProposal!.knowledgeFiles,
    [{ path: "smoke-faq.md", summary: null }],
    "parses object knowledge_files entries with filename",
  );

  // ---- 2. turnText labels & subject ----
  eq(toolLabel("agent_profile_propose_create"), "Propose new agent", "toolLabel maps agent_profile_propose_create");
  const useToolCall = `use_tool ${JSON.stringify({ id: "cadence:agent_profile_propose_create", args: { alias: "support-bot", name: "Support Bot" } })}`;
  eq(toolSubject(useToolCall), "Support Bot (@support-bot)", "toolSubject unwraps inner agent_profile_propose_create");
  const step = stepDisplay(useToolCall, "use_tool", (s) => s);
  eq(step.verb, "Propose new agent", "stepDisplay unwraps use_tool label");
  eq(step.subject, "Support Bot (@support-bot)", "stepDisplay unwraps use_tool subject");

  // ---- 3. AgentProfileCreatePreview + TurnStagedCards rendering & <details> open-state preservation ----
  {
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);

    await React.act(async () => {
      root.render(
        React.createElement(
          EnsureLocaleProvider,
          null,
          React.createElement(AgentProfileCreatePreview, { proposal }),
        ),
      );
    });

    const summaryText = text(host.querySelector("[data-agent-create-chips]"));
    assert(summaryText.includes("@support-bot"), "renders @alias chip");
    assert(summaryText.includes("whatsapp-support"), "renders catalogue chip");
    assert(summaryText.includes("SUP"), "renders default_project chip");
    assert(summaryText.includes("waba, crm"), "renders allowed_apps chip");
    assert(summaryText.includes("2 knowledge files"), "renders knowledge_files count chip");
    assert(summaryText.includes("triage, refund-sop"), "renders skills chip");

    const optInWarning = host.querySelector("[data-elevated-capabilities]");
    assert(optInWarning !== null, "renders Elevated / Opt-In Capabilities warning when enabled_tools non-empty");
    assert(text(optInWarning).includes("Elevated / Opt-In Capabilities"), "warning heading present");
    assert(host.querySelector("[data-whatsapp-auto-reply-warning]") !== null, "calls out whatsapp_auto_reply");
    assert(text(optInWarning).includes("cadence_writes"), "lists cadence_writes opt-in tool");

    const details = host.querySelector("details.rc-hire-adv") as HTMLDetailsElement | null;
    assert(details !== null, "renders collapsible details.rc-hire-adv");
    assert(text(details).includes("Optional: customize alias, callers, project & skills"), "details summary matches contract");
    assert(!details.open, "details starts closed");

    await React.act(async () => {
      details.open = true;
      details.dispatchEvent(new Event("toggle"));
    });
    assert(details.open, "details opens on toggle");

    // Re-render with updated proposal and verify open state stays true
    await React.act(async () => {
      root.render(
        React.createElement(
          EnsureLocaleProvider,
          null,
          React.createElement(AgentProfileCreatePreview, { proposal: { ...proposal, name: "Support Bot v2" } }),
        ),
      );
    });
    const detailsAfter = host.querySelector("details.rc-hire-adv") as HTMLDetailsElement | null;
    assert(detailsAfter !== null && detailsAfter.open, "preserves details.rc-hire-adv open state across re-renders");

    await React.act(async () => {
      root.render(
        React.createElement(
          EnsureLocaleProvider,
          null,
          React.createElement(AgentProfileCreatePreview, { proposal: customProposal! }),
        ),
      );
    });
    const customChips = text(host.querySelector("[data-agent-create-chips]"));
    assert(customChips.includes("1 knowledge file"), "renders 1 knowledge file pill for filename entries");
    assert(text(host).includes("smoke-faq.md"), "renders parsed knowledge file path inside details");

    // Verify TurnStagedCards integrates preview cleanly
    const decisionsSnap = {
      phase: "ready" as const,
      rows: [parsed],
      pending: [parsed],
      decided: [],
      attempts: new Map(),
      externalApprovalReceipts: false,
      approvalRefresh: "idle" as const,
      notice: null,
      failedUnseen: false,
    };
    const stagedSource = {
      subscribe: () => () => {},
      currentDecisions: () => decisionsSnap,
      requestReview: () => {},
      checkDecision: async () => "decided" as const,
    };
    await React.act(async () => {
      root.render(
        React.createElement(
          EnsureLocaleProvider,
          null,
          React.createElement(
            StagedSourceContext.Provider,
            { value: stagedSource },
            React.createElement(TurnStagedCards, {
              density: "full",
              toolEntries: [
                {
                  seq: 2,
                  role: "agent",
                  kind: "tool_result",
                  text: JSON.stringify({ staged: true, actionId: parsed.id }),
                },
              ],
            }),
          ),
        ),
      );
    });
    assert(text(host).includes("Create Support Bot"), "TurnStagedCards shows card title");
    assert(host.querySelector("[data-elevated-capabilities]") !== null, "TurnStagedCards renders opt-in warning");

    // Verify no opt-in warning when enabled_tools is empty
    await React.act(async () => {
      root.render(
        React.createElement(
          EnsureLocaleProvider,
          null,
          React.createElement(AgentProfileCreatePreview, { proposal: customProposal }),
        ),
      );
    });
    assert(host.querySelector("[data-elevated-capabilities]") === null, "omits opt-in warning when enabled_tools empty");
    assert(text(host.querySelector("[data-agent-create-chips]")).includes("custom"), "renders custom chip when catalogue absent");

    // Verify agent_knowledge_propose_write create & update parsing, fail-closed guards, TurnStagedCards, and StagedWriteDetail
    const knowledgeCreateRaw = {
      id: "2d67f3d5302395826bf1e04efbeb6088",
      tool: "agent_knowledge_propose_write",
      status: "pending",
      createdAt: 1796687749621,
      decidedAt: null,
      title: "Update knowledge: @demo-qa-dispatch/e2e-smoke-hours.md\u202e",
      summary: "Add e2e-smoke-hours.md in @demo-qa-dispatch knowledge folder",
      changes_complete: true,
      unchanged_count: 0,
      reason: "Reversible E2E smoke test\u200b",
      requested_by: "Bot Creator",
      proposer: { scope: "personal", label: "Nova" },
      changes: [
        {
          field: "knowledge",
          label: "e2e-smoke-hours.md\u202e",
          kind: "added",
          after: "# E2E Smoke\n\nReversible test\u200b — reject after QA.",
        },
      ],
      input: {
        profile_id: "ap_demoqa1234",
        profile_name: "demo-qa-dispatch",
        filename: "e2e-smoke-hours.md",
        content: "# E2E Smoke\n\nReversible test — reject after QA.",
        expected_rev: null,
        before_content: null,
      },
    };
    const knowledgeCreate = parseStagedRow(knowledgeCreateRaw);
    assert(knowledgeCreate !== null, "parses create-mode agent_knowledge_propose_write row");
    eq(knowledgeCreate!.kind, "agent_knowledge_propose_write", "sets agent_knowledge_propose_write kind");
    eq(knowledgeCreate!.app, "Agents", "maps agent_knowledge_propose_write app to Agents");
    eq(
      knowledgeCreate!.target,
      { kind: "agent_knowledge", label: "@demo-qa-dispatch/e2e-smoke-hours.md", id: "ap_demoqa1234" },
      "sets agent_knowledge target label and id",
    );
    eq(approvable(knowledgeCreate!), true, "allows Approve when changes_complete is true");
    eq(stagedDomain(knowledgeCreate!), "workspace", "maps agent_knowledge_propose_write to workspace domain");
    eq(
      knowledgeCreate!.title,
      "Update knowledge: @demo-qa-dispatch/e2e-smoke-hours.md[U+202E]",
      "makes invisible bidi characters visible in title",
    );
    eq(knowledgeCreate!.reason, "Reversible E2E smoke test[U+200B]", "makes zero-width characters visible in reason");
    eq(
      knowledgeCreate!.changes[0]?.after,
      "# E2E Smoke\n\nReversible test[U+200B] — reject after QA.",
      "makes invisible characters visible in Markdown preview",
    );

    const knowledgeIncomplete = parseStagedRow({
      ...knowledgeCreateRaw,
      id: "2d67f3d5302395826bf1e04efbeb6089",
      changes_complete: false,
      changes: [],
    });
    assert(knowledgeIncomplete !== null, "parses incomplete agent_knowledge_propose_write row for safe denial");
    eq(approvable(knowledgeIncomplete!), false, "blocks Approve when changes_complete is false");

    const knowledgeUpdate = parseStagedRow({
      ...knowledgeCreateRaw,
      id: "2d67f3d5302395826bf1e04efbeb6090",
      title: "Update knowledge: @demo-qa-dispatch/hours.md",
      changes: [
        {
          field: "knowledge",
          label: "hours.md",
          kind: "changed",
          before: "# Hours\nMon-Fri 09:00-17:00 HKT",
          after: "# Hours\nMon-Fri 09:00-18:00 HKT",
        },
      ],
      input: {
        ...knowledgeCreateRaw.input,
        filename: "hours.md",
        content: "# Hours\nMon-Fri 09:00-18:00 HKT",
        expected_rev: "rev_hours_1",
        before_content: "# Hours\nMon-Fri 09:00-17:00 HKT",
      },
    });
    assert(knowledgeUpdate !== null, "parses update-mode agent_knowledge_propose_write row");
    eq(parseStagedRow({ ...knowledgeCreateRaw, input: { profile_id: "ap_demoqa1234" } }), null, "fails closed without filename");
    eq(parseStagedRow({ ...knowledgeCreateRaw, changes: [null] }), null, "fails closed on malformed changes");
    eq(
      failureReason({ ...knowledgeCreate!, status: "approved", result: { ok: false, code: "not_found" } }),
      "the agent profile is no longer active",
      "maps not_found failureReason",
    );
    eq(
      failureReason({ ...knowledgeCreate!, status: "approved", result: { ok: false, code: "capability_unavailable" } }),
      "knowledge storage is not available",
      "maps capability_unavailable failureReason",
    );
    eq(
      failureReason({ ...knowledgeCreate!, status: "approved", result: { ok: false, code: "revision_conflict" } }),
      "the knowledge file changed after it was staged",
      "maps revision_conflict failureReason",
    );
    eq(
      failureReason({ ...knowledgeCreate!, status: "approved", result: { ok: false, code: "owner_required" } }),
      "only the workspace owner can run this",
      "maps owner_required failureReason",
    );

    eq(toolLabel("agent_knowledge_propose_write"), "Update agent knowledge", "toolLabel maps agent_knowledge_propose_write");
    const useKnowledgeCall = `use_tool ${JSON.stringify({ id: "cadence:agent_knowledge_propose_write", args: { profile_id: "ap_demoqa1234", filename: "e2e-smoke-hours.md" } })}`;
    const knowledgeStep = stepDisplay(useKnowledgeCall, "use_tool", (s) => s);
    eq(knowledgeStep.verb, "Update agent knowledge", "stepDisplay unwraps agent_knowledge_propose_write verb");
    eq(knowledgeStep.subject, "e2e-smoke-hours.md", "stepDisplay unwraps agent_knowledge_propose_write filename subject");

    const kwDecisionsSnap = {
      phase: "ready" as const,
      rows: [knowledgeCreate!, knowledgeUpdate!, knowledgeIncomplete!],
      pending: [knowledgeCreate!, knowledgeUpdate!, knowledgeIncomplete!],
      decided: [],
      attempts: new Map(),
      externalApprovalReceipts: false,
      approvalRefresh: "idle" as const,
      notice: null,
      failedUnseen: false,
    };
    const kwSource = {
      subscribe: () => () => {},
      currentDecisions: () => kwDecisionsSnap,
      requestReview: () => {},
      checkDecision: async () => "decided" as const,
    };
    await React.act(async () => {
      root.render(
        React.createElement(
          EnsureLocaleProvider,
          null,
          React.createElement(
            StagedSourceContext.Provider,
            { value: kwSource },
            React.createElement(TurnStagedCards, {
              density: "full",
              toolEntries: [
                {
                  seq: 3,
                  role: "agent",
                  kind: "tool_result",
                  text: JSON.stringify({ staged: true, action_id: knowledgeCreate!.id }),
                },
              ],
            }),
          ),
        ),
      );
    });
    assert(text(host).includes("Update knowledge: @demo-qa-dispatch/e2e-smoke-hours.md"), "TurnStagedCards renders knowledge write title");
    assert(text(host).includes("e2e-smoke-hours.md"), "TurnStagedCards renders knowledge filename");

    const store = createDecisionsStore(null);
    const drawer = () => document.querySelector('[data-drawer="staged"]') ?? document.body;
    await React.act(async () => {
      root.render(
        React.createElement(
          EnsureLocaleProvider,
          null,
          React.createElement(StagedWriteDetail, {
            decisions: kwDecisionsSnap,
            store,
            queue: [knowledgeCreate!.id, knowledgeUpdate!.id, knowledgeIncomplete!.id],
            at: 0,
            readOnly: false,
            onAt: () => {},
            onClose: () => {},
          }),
        ),
      );
    });
    assert(text(drawer()).includes("Reversible test[U+200B] — reject after QA."), "StagedWriteDetail renders create-mode Markdown content");
    const overviewTab = Array.from(drawer().querySelectorAll('[role="tab"]')).find((el) => text(el) === "Overview") as HTMLElement | undefined;
    assert(overviewTab !== undefined, "Overview tab present on knowledge write modal");
    await React.act(async () => {
      overviewTab.click();
    });
    assert(text(drawer()).includes("Update agent knowledge"), "Overview tab shows Update agent knowledge kind label");

    await React.act(async () => {
      root.render(
        React.createElement(
          EnsureLocaleProvider,
          null,
          React.createElement(StagedWriteDetail, {
            decisions: kwDecisionsSnap,
            store,
            queue: [knowledgeCreate!.id, knowledgeUpdate!.id, knowledgeIncomplete!.id],
            at: 1,
            readOnly: false,
            onAt: () => {},
            onClose: () => {},
          }),
        ),
      );
    });
    const approvalsTab = Array.from(drawer().querySelectorAll('[role="tab"]')).find((el) => text(el) === "Approvals") as HTMLElement | undefined;
    await React.act(async () => {
      approvalsTab?.click();
    });
    assert(text(drawer()).includes("Mon-Fri 09:00-17:00 HKT") && text(drawer()).includes("Mon-Fri 09:00-18:00 HKT"), "StagedWriteDetail renders update-mode before/after diff");

    await React.act(async () => {
      root.render(
        React.createElement(
          EnsureLocaleProvider,
          null,
          React.createElement(StagedWriteDetail, {
            decisions: kwDecisionsSnap,
            store,
            queue: [knowledgeCreate!.id, knowledgeUpdate!.id, knowledgeIncomplete!.id],
            at: 2,
            readOnly: false,
            onAt: () => {},
            onClose: () => {},
          }),
        ),
      );
    });
    const approveBtn = drawer().querySelector(".crm-drawer-actions button.btn-primary") as HTMLButtonElement | null;
    assert(approveBtn !== null, "primary approve button rendered for incomplete knowledge write");
    assert(approveBtn.getAttribute("aria-disabled") === "true", "StagedWriteDetail marks Approve aria-disabled when changes_complete is false");
    assert(
      approveBtn.title === "This request cannot be reviewed, so it cannot be approved.",
      "StagedWriteDetail sets unapprovable title when changes_complete is false",
    );

    await React.act(async () => {
      root.unmount();
    });
    host.remove();
  }

  // ---- 4. suggestedBotPrompts workspace awareness + fallback ----
  {
    const withApps = suggestedBotPrompts([
      { name: "waba", title: "WhatsApp", state: "active", removed: null, approved: true },
      { name: "accounting", title: "Accounting", state: "active", removed: null, approved: true },
    ]);
    eq(withApps.length, 3, "caps prompt chips at 3");
    assert(withApps.some((c) => c.label.includes("WhatsApp")), "includes WhatsApp chip when waba installed");
    assert(withApps.some((c) => c.label.includes("invoice")), "includes invoice chaser chip when accounting installed");
    assert(withApps.some((c) => c.label.includes("SOP / PDF")), "always includes SOP/PDF chip");

    const fallback = suggestedBotPrompts(null);
    assert(fallback.length >= 1 && fallback.length <= 3, "graceful fallback returns 1..3 chips when installations have not loaded");
    assert(fallback.some((c) => c.label.includes("SOP / PDF")), "fallback keeps SOP/PDF chip");
  }

  // ---- 5. RecruitChat Stage 1 banner, A2UI surface, Canvas artifacts, connect_ref, hire_proposal ----
  {
    resetCanvas();

    let threadEntries: any[] = [];
    const sentRequests: any[] = [];
    let recruitStreamController: ReadableStreamDefaultController<Uint8Array> | null = null;

    const originalFetch = globalThis.fetch;
    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      const u = new URL(url, "http://localhost");
      const pathname = u.pathname;
      const method = init?.method ?? "GET";

      if (pathname === "/api/threads/master/conversations" && method === "POST") {
        return new Response(JSON.stringify({ conversation: { id: "conv-recruit", scope: "workspace" } }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (pathname === "/api/threads/master" && method === "GET") {
        return new Response(
          JSON.stringify({
            thread: { id: "conv-recruit" },
            entries: threadEntries,
            conversation: "conv-recruit",
            latest_seq: threadEntries.length,
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (pathname === "/api/threads/master/stream") {
        const stream = new ReadableStream<Uint8Array>({
          start(controller) {
            recruitStreamController = controller;
          },
        });
        return new Response(stream, { status: 200, headers: { "Content-Type": "text/event-stream" } });
      }
      if (pathname === "/api/master/state" && method === "GET") {
        return new Response(JSON.stringify({ conversation: "conv-recruit", turn: null }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (pathname === "/api/threads/master/messages" && method === "POST") {
        const body = init?.body ? JSON.parse(String(init.body)) : null;
        sentRequests.push(body);
        return new Response(JSON.stringify({ ok: true, entry: { seq: threadEntries.length + 1 } }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (pathname === "/api/app-installations") {
        return new Response(
          JSON.stringify([
            {
              install_id: "inst-1",
              name: "waba",
              title: "WhatsApp Business",
              version: "1.0.0",
              summary: "WhatsApp connector",
              digest: "sha256:0",
              catalog_generation: "1",
              storage_kind: "workspace",
              project_link: null,
              approved: true,
              executable: true,
              removed: null,
              approval: { state: "approved" },
              guide: "",
              files: [],
              capabilities: null,
              connection_slots: [],
            },
          ]),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (pathname === "/api/agent-roles") {
        return new Response(
          JSON.stringify({
            categories: [{ id: "ops", label: "Operations" }],
            roles: [
              {
                id: "operations",
                category: "ops",
                title: "Operations",
                look: "robot",
                team_role: "operations",
                kind: "tickets",
                job: "Handle ops",
                does: ["Triage"],
                skills: [],
                tools: [],
              },
            ],
            install: { hosted: true, provider: "claude", endpoint_kind: "hosted" },
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (pathname === "/api/agents" || pathname === "/api/agent-profiles") {
        return new Response(JSON.stringify({ agents: [], profiles: [] }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (pathname === "/api/assist/actions") {
        return new Response(JSON.stringify({ actions: [] }), { status: 200, headers: { "Content-Type": "application/json" } });
      }
      if (pathname === "/api/skills/drafts") {
        return new Response(JSON.stringify({ drafts: [] }), { status: 200, headers: { "Content-Type": "application/json" } });
      }
      return new Response(JSON.stringify({}), { status: 200, headers: { "Content-Type": "application/json" } });
    }) as typeof fetch;

    try {
      const host = document.createElement("div");
      document.body.append(host);
      const root = createRoot(host);

      await React.act(async () => {
        root.render(React.createElement(RecruitChat, { hireBlock: null, onBack: () => {}, showDecisions: true }));
      });

      await settle(() => {
        assert(host.querySelector("[data-recruit-start-banner]") !== null, "renders Stage 1 Start Banner on empty thread");
      });

      const cta = host.querySelector("[data-guided-bot-creator]") as HTMLButtonElement | null;
      assert(cta !== null, "renders Start guided Bot Creator CTA");
      assert(text(host.querySelector("[data-recruit-start-banner]")).includes("WhatsApp & CRM"), "shows workspace-aware WhatsApp chip");

      // Click guided CTA
      await React.act(async () => {
        cta.click();
      });
      await settle(() => {
        assert(sentRequests.length >= 1, "clicking Start guided Bot Creator sends prompt");
      });
      eq(sentRequests[0].text, GUIDED_BOT_CREATOR_PROMPT, "sends guided Bot Creator prompt");
      eq(sentRequests[0].conversation, "conv-recruit", "sends to conv-recruit");

      // Load a rich thread with user prompt + A2UI surface + 2 artifacts + connect_ref + hire_proposal
      threadEntries = [
        {
          seq: 1,
          role: "operator",
          kind: "message",
          text: GUIDED_BOT_CREATOR_PROMPT,
          message: sentRequests[0].message,
        },
        {
          seq: 2,
          role: "agent",
          kind: "surface",
          text: "Quick setup check",
          payload: {
            a2ui: {
              createSurface: {
                surfaceId: "bot-setup-1",
                catalogId: "https://a2ui.org/specification/v0_9/basic_catalog.json",
                components: [
                  { id: "root", component: "Column", children: ["intro", "botName", "submitBtn"] },
                  { id: "intro", component: "Text", text: "Confirm optional defaults before I draft instructions." },
                  { id: "botName", component: "TextField", label: "Display name", value: { "@path": "/botName" } },
                  {
                    id: "submitBtn",
                    component: "Button",
                    child: "submitLbl",
                    action: { event: { name: "submit", context: { bot_name: { "@path": "/botName" } } } },
                  },
                  { id: "submitLbl", component: "Text", text: "Continue" },
                ],
                dataModel: { botName: "WhatsApp Concierge" },
              },
            },
          },
        },
        {
          seq: 3,
          role: "agent",
          kind: "artifact",
          text: "",
          payload: { id: "art-inst", version: 1, kind: "md", title: "instructions.md" },
        },
        {
          seq: 4,
          role: "agent",
          kind: "artifact",
          text: "",
          payload: { id: "art-play", version: 1, kind: "md", title: "playbook.md" },
        },
        {
          seq: 5,
          role: "agent",
          kind: "connect_ref",
          text: "",
          payload: { v: 1, toolkit: "slack", toolkit_label: "Slack" },
        },
        {
          seq: 6,
          role: "agent",
          kind: "hire_proposal",
          text: "",
          payload: {
            alias: "legacy-helper",
            name: "Legacy Helper",
            role: "operations",
            job: "Legacy proposal card check.",
            status: "pending",
          },
        },
        { seq: 7, role: "agent", kind: "assistant_text", text: "Review the drafts whenever ready." },
      ];

      // Push rich entries live via SSE `event: entry` frames
      await settle(() => assert(recruitStreamController !== null, "stream opened"));
      await React.act(async () => {
        const encoder = new TextEncoder();
        for (const entry of threadEntries) {
          recruitStreamController!.enqueue(encoder.encode(`event: entry\ndata: ${JSON.stringify(entry)}\n\n`));
        }
      });

      await settle(() => {
        assert(host.querySelector("[data-recruit-start-banner]") === null, "hides Start Banner once user prompt is present");
        assert(text(host).includes("Confirm optional defaults before I draft instructions."), "renders A2UI BASIC_CATALOG surface");
        assert(host.querySelector("[data-review-drafts-canvas]") !== null, "renders Review drafts in Canvas button");
        assert(host.querySelector('[data-kind="connect_ref"]') !== null, "renders ConnectCard for connect_ref");
        assert(host.querySelector('[data-kind="hire-proposal"]') !== null, "keeps HireProposalCard mounted for hire_proposal");
        assert(text(host.querySelector('[data-kind="hire-proposal"]')).includes("Review and hire"), "keeps HireProposalCard action working for hire_proposal");
      });

      // Verify autoOpen: false never force-opened CanvasDrawer
      eq(canvasSnapshot().open, false, "does not force-open CanvasDrawer automatically");

      // Clicking "Review drafts in Canvas" opens CanvasDrawer with artifact tabs
      const reviewCanvasBtn = host.querySelector("[data-review-drafts-canvas]") as HTMLButtonElement;
      await React.act(async () => {
        reviewCanvasBtn.click();
      });
      eq(canvasSnapshot().open, true, "Review drafts in Canvas opens CanvasDrawer on demand");
      assert(canvasSnapshot().tabs.some((t) => t.id === "art-inst"), "CanvasDrawer includes instructions.md tab");
      assert(canvasSnapshot().tabs.some((t) => t.id === "art-play"), "CanvasDrawer includes playbook.md tab");

      // Submit the A2UI form and confirm SurfaceSenderContext sends to conv-recruit
      const beforeCount = sentRequests.length;
      const submitBtn = Array.from(host.querySelectorAll("button")).find((b) => text(b) === "Continue");
      assert(submitBtn !== undefined, "A2UI Continue button present");
      await React.act(async () => {
        submitBtn.click();
      });
      await settle(() => {
        assert(sentRequests.length > beforeCount, "A2UI submit sends via SurfaceSenderContext");
      });
      const lastSend = sentRequests[sentRequests.length - 1];
      eq(lastSend.conversation, "conv-recruit", "A2UI submit routes to Recruit conversation");
      assert(String(lastSend.text).includes("WhatsApp Concierge"), "A2UI submit sends pre-filled form data");

      await React.act(async () => {
        root.unmount();
      });
      host.remove();
    } finally {
      globalThis.fetch = originalFetch;
      resetCanvas();
    }
  }

  console.log("botCreator checks passed");
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
