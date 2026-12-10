export {};
declare function require(name: string): any;

import type { UnifiedTodoItem } from "../src/features/home/railModel";

const {
  countFeedCategories,
  feedCategoriesForAgent,
  feedCategoriesForDecidedWrite,
  feedCategoriesForInfoNeed,
  presentTodoCategories,
  sortUnifiedTodos,
  todoCategoryForNeed,
  todoPresentation,
} = require("../src/features/home/railModel") as typeof import("../src/features/home/railModel");
const { homeNeed } = require("../src/features/home/needs") as typeof import("../src/features/home/needs");

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(`railModel test failed: ${msg}`);
}

// 1. To do category classification
assert(todoCategoryForNeed({ kind: "staged_write" }) === "approvals", "staged_write is approval");
assert(todoCategoryForNeed({ kind: "master_permission" }) === "approvals", "master_permission is approval");
assert(todoCategoryForNeed({ kind: "merge_decision" }) === "approvals", "merge_decision is approval");
assert(todoCategoryForNeed({ kind: "plan" }) === "reviews", "plan is review");
assert(todoCategoryForNeed({ kind: "idea_plan" }) === "reviews", "idea_plan is review");
assert(todoCategoryForNeed({ kind: "question" }) === "reviews", "question is review");
assert(todoCategoryForNeed({ kind: "blocked" }) === "blocked", "blocked is blocked");
assert(todoCategoryForNeed({ kind: "fenced" }) === "blocked", "fenced is blocked");
assert(todoCategoryForNeed({ kind: "stopped" }) === "blocked", "stopped is blocked");

// 2. Priority sorting: Approvals -> Reviews -> Blocked, stable within category
const blockedNeed = homeNeed({ kind: "blocked", audience: "operator", title: "D-5 blocked", age: 60, project: "demo", command: "x", subject: { kind: "issue", id: "D-5" } });
const planNeed = homeNeed({ kind: "plan", audience: "operator", title: "D-1 plan", age: 10, project: "demo", command: "x", subject: { kind: "issue", id: "D-1" } });
const mergeNeed = homeNeed({ kind: "merge_decision", audience: "operator", title: "D-2 merge", age: 20, project: "demo", command: "x", subject: { kind: "issue", id: "D-2" } });

const items: UnifiedTodoItem[] = [
  { kind: "need", key: "b", category: "blocked", need: blockedNeed },
  { kind: "waiting_routine", key: "r1", category: "reviews", routine: { id: "rt1", name: "Daily", status: "unapproved", approval_drift: false, approved_rev: null, approved_sha256: null, agent_alias: "a1" } as any },
  { kind: "need", key: "p", category: "reviews", need: planNeed },
  { kind: "need", key: "m", category: "approvals", need: mergeNeed },
  { kind: "routine_proposal", key: "rp", category: "approvals", proposal: { id: "p1", title: "Draft", kind: "wiki_propose", proposed_by: "a1" } as any },
];
const sorted = sortUnifiedTodos(items);
assert(
  sorted.map((i) => i.key).join(",") === "m,rp,r1,p,b",
  `sortUnifiedTodos keeps Approvals -> Reviews -> Blocked stably (got ${sorted.map((i) => i.key).join(",")})`,
);

const cats = presentTodoCategories(sorted);
assert(
  cats.map((c) => `${c.key}:${c.count}`).join(",") === "approvals:2,reviews:2,blocked:1",
  `presentTodoCategories counts (got ${cats.map((c) => `${c.key}:${c.count}`).join(",")})`,
);

const pres = todoPresentation(blockedNeed);
assert(pres.tone === "fail" && pres.cueLabel === "Inspect", "blocked presentation uses fail dot and Inspect cue");

// 3. Feed categorization & counting
assert(feedCategoriesForDecidedWrite({ kind: "app_call" }).join(",") === "completed", "internal decided write is completed");
assert(feedCategoriesForDecidedWrite({ kind: "connected_effect" }).join(",") === "completed,external", "connected decided write is completed+external");
assert(feedCategoriesForDecidedWrite({ kind: "custom_mcp_effect" }).join(",") === "completed,external", "custom MCP decided write is completed+external");

const workingCats = feedCategoriesForAgent({ running: 1 }, true, [{ label: "Uploaded report.pdf", text: "uploaded" }]);
assert(workingCats.includes("working") && workingCats.includes("uploaded"), "working + upload update");

const idleCats = feedCategoriesForAgent({ running: 0 }, false, []);
assert(idleCats.join(",") === "completed", "idle agent with no notes defaults to completed");

const infoUpload = feedCategoriesForInfoNeed({ kind: "doc", title: "Uploaded spec.pdf" });
assert(infoUpload.join(",") === "uploaded", "info upload classified as uploaded");

const feedTotals = countFeedCategories([
  { categories: workingCats },
  { categories: ["completed", "external"] },
]);
assert(
  feedTotals.all === 2 && feedTotals.working === 1 && feedTotals.uploaded === 1 && feedTotals.completed === 1 && feedTotals.external === 1,
  `countFeedCategories totals mismatch: ${JSON.stringify(feedTotals)}`,
);

// CAD-3152: stagedApprovalGroupKey priority order + fallback
const {
  stagedApprovalGroupKey,
  isInlineQuickApprovable,
  inlineApprovalVerb,
  formatRailErrorTitle,
} = require("../src/features/home/railModel") as typeof import("../src/features/home/railModel");
assert(
  stagedApprovalGroupKey({
    app: "fallback-app",
    connected: {
      effect: "send",
      slug: "gmail",
      toolkit: "gmail",
      account: "alex@example.com",
      preview: { title: "Update", kind: "email", toolkitLabel: "Gmail", account: null, fields: [] },
    },
    customMcp: { connectionId: "c1", connectionName: "Linear Custom", endpointHost: "mcp.linear.app", tool: "create_issue", snapshotRevision: 1 },
  }) === "Linear Custom",
  "customMcp.connectionName should win stagedApprovalGroupKey",
);
assert(
  stagedApprovalGroupKey({
    app: "fallback-app",
    connected: {
      effect: "send",
      slug: "gmail",
      toolkit: "gmail",
      account: "alex@example.com",
      preview: { title: "Update", kind: "email", toolkitLabel: "Gmail", account: null, fields: [] },
    },
  }) === "Gmail",
  "connected.preview.toolkitLabel should come before toolkit/app",
);
assert(
  stagedApprovalGroupKey({
    app: "fallback-app",
    connected: { effect: "send", slug: "slack", toolkit: "slack", account: "#ops" },
  }) === "slack",
  "connected.toolkit should come before app",
);
assert(stagedApprovalGroupKey({ app: "github", connected: null }) === "github", "app should come before Workspace");
assert(stagedApprovalGroupKey({ app: null, connected: null }) === "Workspace", "empty metadata falls back to Workspace");

// CAD-3152: isInlineQuickApprovable + inlineApprovalVerb
const makeStaged = (over: Record<string, unknown> = {}) => ({
  id: "act_1",
  kind: "connected_effect",
  status: "pending",
  title: "Send email",
  createdAt: Date.now(),
  externalApprovalReceipts: true,
  decidedAt: null,
  app: null,
  changes: [],
  unchangedCount: 0,
  changesComplete: true,
  target: null,
  connected: { effect: "send", slug: "gmail", toolkit: "gmail", account: "alex@example.com" },
  ...over,
}) as unknown as Parameters<typeof isInlineQuickApprovable>[0];

for (const kind of ["connected_effect", "app_call", "custom_mcp_effect", "create_issue", "cadence_cli"] as const) {
  assert(isInlineQuickApprovable(makeStaged({ kind, connected: null }), true) === true, `expected ${kind} to be inline quick approvable`);
}
assert(isInlineQuickApprovable(makeStaged({ status: "applied" }), true) === false, "non-pending should not be inline approvable");
for (const kind of ["share_request", "access_request", "action_batch", "reminder_propose"] as const) {
  assert(isInlineQuickApprovable(makeStaged({ kind, connected: null }), true) === false, `${kind} must require Full review`);
}
assert(
  isInlineQuickApprovable(makeStaged({ consent: [["scope", "Grant Gmail scope"]] }), true) === false,
  "consent items must require Full review",
);
assert(isInlineQuickApprovable(makeStaged({ canAlwaysGrant: true }), true) === false, "canAlwaysGrant must require Full review");
assert(
  isInlineQuickApprovable(makeStaged({ whatsapp: { destructive: true } }), true) === false,
  "destructive whatsapp action must require Full review",
);
assert(
  isInlineQuickApprovable(makeStaged({ externalApprovalReceipts: false }), false) === false,
  "legacy external request without receipts must require Full review",
);
assert(
  isInlineQuickApprovable(makeStaged({ result: { ok: false, code: "uncertain" } }), true) === false,
  "pending external uncertainty must require Full review",
);

assert(inlineApprovalVerb({ kind: "connected_effect", connected: { effect: "send", slug: "gmail", toolkit: "gmail", account: "a" } }) === "Send", "send verb");
assert(inlineApprovalVerb({ kind: "connected_effect", connected: { effect: "draft", slug: "gmail", toolkit: "gmail", account: "a" } }) === "Draft", "draft verb");
assert(inlineApprovalVerb({ kind: "create_issue", connected: null }) === "Create", "create_issue verb");
assert(inlineApprovalVerb({ kind: "app_call", connected: null }) === "Approve", "default approve verb");

// CAD-3152: formatRailErrorTitle normalization
const creditErr = formatRailErrorTitle(
  '400 {"type":"error","error":{"type":"invalid_request_error","message":"Your credit balance is too low to access the Anthropic API. Please go to Plans & Billing."}}',
);
assert(creditErr.title === "Provider credit balance too low", `credit error mismatch: ${creditErr.title}`);
assert(creditErr.detail?.includes("Anthropic API"), "credit error detail should retain full message");

const genericHttpErr = formatRailErrorTitle(
  'HTTP 429 {"error":{"message":"Rate limit reached for workspace requests. Try again in 30s."}}',
);
assert(genericHttpErr.title === "Rate limit reached for workspace requests.", `generic HTTP error mismatch: ${genericHttpErr.title}`);
assert(genericHttpErr.detail?.includes("Try again in 30s"), "generic HTTP error detail should retain full message");

const wtErr = formatRailErrorTitle("'/tmp/wt/foo' is not inside a git repository");
assert(wtErr.title === "Worktree is not inside a git repository", `git worktree error mismatch: ${wtErr.title}`);
assert(wtErr.detail === "'/tmp/wt/foo' is not inside a git repository", "git worktree detail should retain raw string");

const plainErr = formatRailErrorTitle("Deploy staging failed on migration 04");
assert(plainErr.title === "Deploy staging failed on migration 04" && plainErr.detail === undefined, "normal title passes through unchanged");

// CAD-3166: formatRailSourceLabel & cross-source Needs attention dedupe
const {
  coveredAttentionIssueIds,
  dedupeAttentionFeedItems,
  formatRailSourceLabel,
  localAssignmentPresentation,
} = require("../src/features/home/railModel") as typeof import("../src/features/home/railModel");

assert(
  formatRailSourceLabel("Local · local · session-ap_1234abcd") === "Local runner",
  `expected clean fallback for noisy local session label, got ${formatRailSourceLabel("Local · local · session-ap_1234abcd")}`,
);
assert(
  formatRailSourceLabel("local · claude-3.7 · ap_99887766") === "local · claude-3.7",
  "keeps distinct runner tokens while stripping profile id",
);
assert(
  formatRailSourceLabel("session-ap_00112233", "Worker") === "Worker",
  "empty label after session strip uses caller fallback",
);
assert(
  localAssignmentPresentation({
    issue_id: "DEMOCOMPANY-3",
    issue_title: "Review storyboard",
    category: "reviews",
    runner_label: "Local · local · session-ap_abcdef12",
    assignment: {
      assignment_id: "hla_1",
      issue_id: "DEMOCOMPANY-3",
      state: "completed",
      generation: 1,
      client_agent_id: "session-ap_abcdef12",
    },
  } as any).sourceLabel === "Local runner",
  "localAssignmentPresentation normalizes noisy runner_label",
);

const covered = coveredAttentionIssueIds({
  needs: [blockedNeed],
  localAssignments: [
    {
      issue_id: "DEMOCOMPANY-3",
      issue_title: "Storyboard",
      category: "reviews",
      assignment: { assignment_id: "hla_1", issue_id: "DEMOCOMPANY-3", state: "completed", generation: 1 },
    } as any,
  ],
  deliveryCards: [{ target: { issue: "CAD-77" }, placement: "attention" }],
});
const dedupedFeed = dedupeAttentionFeedItems(
  [
    { id: "f-dup-cov", alias: "a1", state: "failed", ticket_id: "democompany-3", task_title: "dup", latest_action: "", updated_at: "", category: "working" },
    { id: "f-dup-1", alias: "a1", state: "blocked", ticket_id: "CAD-10", task_title: "first", latest_action: "", updated_at: "", category: "working" },
    { id: "f-dup-2", alias: "a2", state: "failed", ticket_id: "cad-10", task_title: "second", latest_action: "", updated_at: "", category: "working" },
    { id: "f-live", alias: "a3", state: "working", ticket_id: "CAD-11", task_title: "live", latest_action: "", updated_at: "", category: "working" },
  ] as any,
  { coveredIssueIds: covered },
);
assert(
  dedupedFeed.map((i) => i.id).join(",") === "f-dup-1",
  `dedupeAttentionFeedItems should keep only uncovered unique ticket attention item, got ${dedupedFeed.map((i) => i.id).join(",")}`,
);

console.log("railModel tests passed");
