import { isCardItem, threadItems, threadRuns, type ThreadEntry, type ThreadState } from "../src/features/home/thread";
import { createAndAssign, parseTicketProposal, privateRunDisplay, proposalCapabilities, proposalRunStatus, ProposalOutcomeUnconfirmed, rememberAssignment } from "../src/features/agents/ticketProposal";
import { ApiError } from "../src/lib/apiError";

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(`ticketProposal: ${message}`);
}

const entry = (
  seq: number,
  kind: string,
  text: string,
  message = "m1",
  payload?: Record<string, unknown>,
): ThreadEntry => ({ seq, role: "agent", kind, text, message, payload: payload ?? null });

const proposal = {
  id: "c-0001",
  project: "demo",
  title: "Compare our competitors",
  brief: "Compare the 5 competitors in your wiki on pricing.",
  agent: { id: "ap_1", name: "Research agent" },
  tools: ["web_search", "web_read", "ticket_review"],
  visibility: "company",
};

// The board's entry becomes one card item of its own, in order.
const state = {
  entries: [
    entry(1, "assistant_text", "Here is the ticket."),
    entry(2, "ticket_proposal", "", "m1", proposal),
    entry(3, "turn_result", "Done."),
  ],
  pending: [],
} as unknown as ThreadState;
const items = threadItems(state);
const card = items.find((i) => i.type === "ticket");
check(card !== undefined, "a ticket_proposal entry becomes a ticket card item");
check(isCardItem(card!), "ticket proposal counts as an answer-turn card item");
check(items.indexOf(card!) === 1, "the card keeps its place between the commentary and the answer");
check(items.some((i) => i.type === "commentary"), "the commentary stays its own line");
const grouped = threadRuns(items);
check(grouped.length === 1 && grouped[0]?.turn === true, "ticket_proposal stays inside its assistant turn");
check(
  grouped[0]?.turn === true &&
    grouped[0].items.map((i) => i.type).join(",") === "commentary,ticket,answer",
  "the proposal card stays attached to the turn alongside commentary and answer",
);

const caps = proposalCapabilities([
  "board_list_issues",
  "wiki_search",
  "template",
  "repo_tree",
  "custom_extra",
]);
check(
  caps.map((c) => `${c.id}:${c.optIn}`).join(",") ===
    "dispatch_documents:true,repo_read:true,board:false,wiki:false,other:false",
  "proposalCapabilities surfaces opt-in groups distinctly, summarizes core groups, and retains unknown names",
);
check(proposalCapabilities([]).length === 0, "empty tool list yields no capability chips");

// The payload is validated, never trusted: a missing agent or text yields no
// card action, and the component falls back to the entry's plain text.
const parsed = parseTicketProposal(proposal);
check(parsed !== null && parsed.agent.id === "ap_1" && parsed.tools.length === 3, "a complete payload parses");
check(parseTicketProposal({ ...proposal, agent: null }) === null, "no agent, no proposal");
check(parseTicketProposal({ ...proposal, brief: "  " }) === null, "blank brief, no proposal");
for (const project of [null, "  ", "ACME", "-invalid", "a".repeat(33), "agents"]) {
  check(parseTicketProposal({ ...proposal, project }) === null, "invalid project cannot be approved");
}
check(parseTicketProposal({ ...proposal, project: `a${"b".repeat(31)}` }) !== null, "a valid 32-character project remains usable");
const paddedProject = parseTicketProposal({ ...proposal, project: " demo ", ticket: "DEMO-1", run: { state: "finished", reason: null, agent: "Research agent" } });
check(paddedProject?.project === "demo" && paddedProject.ticket === "DEMO-1", "a previously accepted padded project keeps its created outcome");
check(parseTicketProposal({ ...proposal, tools: ["web_read", 7] }) === null, "an incomplete tool list makes no proposal");
check(parseTicketProposal({ ...proposal, tools: [] })?.tools.length === 0, "an empty tool list is a real answer");
check(parseTicketProposal({ ...proposal, visibility: "public" }) === null, "an audience the card cannot state makes no proposal");
check(parseTicketProposal(null) === null, "no payload, no proposal");

// The board's read-time join: a ticket and its ended run, both or neither.
const joined = parseTicketProposal({ ...proposal, ticket: "CAD-2188", run: { state: "finished", reason: null, agent: "Research agent" } });
check(joined?.ticket === "CAD-2188" && joined.run?.state === "finished", "an ended run is carried on the card");
check(joined?.run?.agent === "Research agent", "the run's own agent is carried, not the proposal's");
const unnamed = parseTicketProposal({ ...proposal, ticket: "CAD-2188", run: { state: "failed", reason: "turn_failed", agent: null } });
check(unnamed?.run?.agent === null, "an unresolved run agent stays null rather than borrowing the proposal's");
for (const state of ["refused", "failed"]) {
  const displayed = proposalRunStatus(state);
  check(displayed?.label === state && displayed.tone === "fail", "a failed run cannot still look assigned");
}
check(!proposalRunStatus("working") && !proposalRunStatus("starting"), "a pending assignment is not terminal");
const partial = { loading: false, failed: false, review: false };
for (const joined of ["failed", "refused"]) {
  for (const loading of [true, false]) {
    const status = privateRunDisplay({ ...partial, joined, loading });
    check(status.label === joined && status.outcome?.tone === "fail", "a partial detail read preserves the known failure");
  }
  check(privateRunDisplay({ ...partial, joined, live: "working" }).label === "Working…", "a new live assignment supersedes the old outcome");
}
check(privateRunDisplay(partial).label === "Unavailable", "unknown is not working");
const blocker = privateRunDisplay({ ...partial, live: "finished", report: "blocked", review: true });
check(blocker.label === "Blocked" && blocker.outcome?.tone === "warn", "review cannot turn a blocked result into a success");
const resumed = rememberAssignment(state, state.entries[1], "DEMO-2");
check(parseTicketProposal(resumed.entries[1].payload)?.ticket === "DEMO-2", "the cached entry restores the assignment after leaving Home");
check(rememberAssignment(resumed, state.entries[1], "DEMO-3") === resumed, "an older click cannot overwrite an updated entry");
const privateEntry = { ...state.entries[1], memberId: "csrid_7" };
const personal = { ...state, entries: [privateEntry], memberPosition: { forward: "csc1_7", before: "csc1_7" } };
check(rememberAssignment(personal, state.entries[1], "DEMO-2") === personal, "matching row numbers from another store do not cross scopes");
const restored = rememberAssignment(personal, privateEntry, "DEMO-4");
check(parseTicketProposal(restored.entries[0].payload)?.ticket === "DEMO-4" && "memberId" in restored.entries[0],
  "a personal Home card keeps its row identity and confirmed ticket on remount");
check(parseTicketProposal({ ...proposal, run: { state: "finished", reason: null } })?.ticket === undefined, "a run without a ticket is not shown");
check(parseTicketProposal({ ...proposal, ticket: "CAD-2188" })?.run === undefined, "a ticket without a run is not shown");
check(parseTicketProposal({ ...proposal, ticket: "CAD-2188", run: { state: 7 } })?.run === undefined, "a malformed run is dropped");

const wire = JSON.parse(require("node:fs").readFileSync("tests/fixtures/aos859-proposal-start.json", "utf8")) as {
  proposal: Record<string, unknown>;
  privateProposal: Record<string, unknown>;
  request: Record<string, unknown>;
  start: { receipt: Record<string, unknown>; issue: { id: string }; replayed: boolean };
};
const pinned = parseTicketProposal(wire.proposal);
check(pinned?.artifacts[0]?.artifact_id === "art-brief" && pinned.artifacts[0].version === 3, "the v2 pin is shown at the exact version");
check(parseTicketProposal({ ...wire.proposal, artifact_ids: [{ artifact_id: "art-brief", version: "3" }] }) === null, "malformed pin cannot become an artifact-free card");
check(parseTicketProposal({ ...wire.proposal, artifact_ids: Array(2).fill({ artifact_id: "art-brief", version: 3 }) }) === null, "duplicate artifact refs are refused");

// The action is create (idempotency key = the card id) then assign at the
// created revision. A replay of the create is answered by the board with the
// ticket's current revision and `replayed`, so it must not patch again.
const creates: { idempotency_key: string; project: string; title: string }[] = [];
const patches: { id: string; owner: string; ifRev?: string }[] = [];
let createsSeen = 0;
const legacyStart = async (): Promise<never> => { throw new ApiError("no such write route", 404); };
const nativeMeta = async () => ({ hosted: false });
const client = {
  startProposal: legacyStart,
  meta: nativeMeta,
  create: async (req: { project: string; title: string; body: string; idempotency_key: string }) => {
    creates.push({ idempotency_key: req.idempotency_key, project: req.project, title: req.title });
    createsSeen += 1;
    return createsSeen === 1
      ? { issue: { id: "DEMO-1" }, card: { rev: "r1" }, replayed: false }
      : {
          issue: { id: "DEMO-1", owner: "agents/ap_1" },
          card: { rev: "r2", owner: "agents/ap_1" },
          replayed: true,
        };
  },
  patch: async (id: string, patch: { owner: string }, ifRev?: string) => {
    patches.push({ id, owner: patch.owner, ifRev });
    return {};
  },
  issue: async () => ({ owner: null }),
};

async function main(): Promise<void> {
  const first = await createAndAssign(client, parsed!);
  const replay = await createAndAssign(client, parsed!);
  check(first.ticket === "DEMO-1" && first.state === "assigned", "the first click assigns");
  check(replay.ticket === "DEMO-1" && replay.state === "replayed", "a replayed card reports instead of patching");
  check(creates.length === 2 && creates.every((c) => c.idempotency_key === "c-0001" && c.project === "demo"), "every create is keyed by the card id");
  check(patches.length === 1, "only the fresh create patches");
  check(patches[0].id === "DEMO-1" && patches[0].owner === "agents/ap_1" && patches[0].ifRev === "r1", "the patch names the agent at the created revision");

  // A ticket that already has an owner is reported, never reassigned — even
  // when the create was not itself a replay.
  const owned = {
    startProposal: legacyStart,
    meta: nativeMeta,
    create: async () => ({ issue: { id: "DEMO-2", owner: "user_owner" }, card: { rev: "r9", owner: "user_owner" } }),
    patch: async () => {
      throw new Error("an owned ticket must not be patched");
    },
    issue: async () => ({ owner: "user_owner" }),
  };
  const ownedOutcome = await createAndAssign(owned, parsed!);
  check(ownedOutcome.ticket === "DEMO-2" && ownedOutcome.state === "owned", "an owned ticket is reported");

  // The create committed and the assign was refused: the card still names the
  // ticket and does not claim the agent was not assigned.
  const refused = {
    startProposal: legacyStart,
    meta: nativeMeta,
    create: async () => ({ issue: { id: "DEMO-3" }, card: { rev: "r1" } }),
    patch: async () => {
      throw new Error("The owner names an agent profile that does not exist or is archived.");
    },
    issue: async () => ({ owner: null }),
  };
  const failed = await createAndAssign(refused, parsed!);
  check(failed.ticket === "DEMO-3" && failed.state === "unconfirmed", "an unanswered assign reports the created ticket as unconfirmed");
  check(failed.state === "unconfirmed" && /archived/.test(failed.error ?? ""), "the board's message is kept");

  // The PATCH committed but its answer was lost: the ticket says so.
  const landed = {
    startProposal: legacyStart,
    meta: nativeMeta,
    create: async () => ({ issue: { id: "DEMO-4" }, card: { rev: "r1" } }),
    patch: async () => {
      throw new Error("network reset");
    },
    issue: async () => ({ owner: "agents/ap_1" }),
  };
  const settled = await createAndAssign(landed, parsed!);
  check(settled.state === "assigned", "a lost answer is settled by reading the ticket");

  const unsupportedStart = async (): Promise<never> => {
    throw new ApiError("This board does not start a proposal in one step; create and assign separately.", 501, { code: "unsupported" });
  };
  const legacyHosted = await createAndAssign({
    ...client,
    startProposal: unsupportedStart,
    meta: async () => ({ hosted: true }),
    create: async (request) => {
      check(request.idempotency_key === "c-0001", "hosted fallback keeps the proposal id as its create key");
      return { issue: { id: "DEMO-5" }, card: { rev: "r1" } };
    },
  }, parsed!);
  check(legacyHosted.ticket === "DEMO-5" && legacyHosted.state === "assigned", "an old hosted hub can still start a fresh artifact-free proposal");
  check(patches.at(-1)?.id === "DEMO-5" && patches.at(-1)?.owner === "agents/ap_1", "legacy fallback assigns the intended ticket and agent");

  const unexpectedCreate = async (): Promise<never> => { throw new Error("must not fall back"); };
  const confirmed = {
    ...client,
    create: unexpectedCreate,
    patch: unexpectedCreate,
    startProposal: async (id: string, request: Record<string, unknown>) => {
      check(
        id === pinned!.id && JSON.stringify(request) === JSON.stringify(wire.request),
        "start matches the shared v2 request and does not send client-authored pins",
      );
      return wire.start;
    },
  };
  const started = await createAndAssign(confirmed, pinned!);
  check(started.state === "assigned" && started.ticket === "SYN-1", "assign is proved by the matched v2 receipt");
  const changed = await createAndAssign({
    ...confirmed,
    startProposal: async () => ({ ...wire.start, replayed: true, receipt: { ...wire.start.receipt, owner: "user-other" } }),
  }, pinned!);
  check(changed.state === "owned", "a replay reports the new owner without reassigning");
  const refusedStart = await createAndAssign({
    ...confirmed,
    startProposal: async () => ({ ...wire.start, receipt: { ...wire.start.receipt, state: "refused", owner: null } }),
  }, pinned!);
  check(refusedStart.state === "refused", "a refused receipt cannot be reported as assigned");
  for (const [state, reason] of [["pending", null], ["refused", "agent_not_permitted"], ["refused", "agent_unknown"]] as const) {
    const outcome = await createAndAssign({
      ...confirmed,
      startProposal: async () => ({ ...wire.start, receipt: { ...wire.start.receipt, state, reason, owner: null } }),
    }, pinned!);
    check("retry" in outcome && outcome.retry === true, "the same proposal can recover a nonfinal receipt");
  }
  const terminal = await createAndAssign({
    ...confirmed,
    startProposal: async () => ({ ...wire.start, receipt: { ...wire.start.receipt, state: "refused", reason: "ticket_changed", owner: null } }),
  }, pinned!);
  check(!("retry" in terminal), "a changed ticket does not offer a retry");

  async function expectRefusal(startProposal: () => Promise<unknown>, match: RegExp, card = pinned!) {
    const outcome = await createAndAssign({ ...confirmed, startProposal }, card).catch((error: unknown) => error);
    check(outcome instanceof Error && match.test(outcome.message), "the refusal remains visible without legacy writes");
  }
  const privateFiles = parseTicketProposal(wire.privateProposal);
  check(privateFiles?.visibility === "private", "the file proposal keeps its restricted audience");
  const privateResult = await createAndAssign({
    ...confirmed,
    startProposal: async (id, request) => {
      check(id === wire.privateProposal.id && JSON.stringify(request) === JSON.stringify(wire.request),
        "the private start confirms the server plan without sending file identifiers");
      return { ...wire.start, receipt: { ...wire.start.receipt, proposal: id } };
    },
  }, privateFiles!);
  check(privateResult.state === "assigned", "a private chat handoff confirms its server-pinned inputs");
  await expectRefusal(legacyStart, /private file assignment/, privateFiles!);
  await expectRefusal(unsupportedStart, /private file assignment/, privateFiles!);
  await expectRefusal(async () => { throw new ApiError("Unknown issue", 404, { code: "not_found" }); },
    /request is unavailable/, privateFiles!);
  await expectRefusal(legacyStart, /cannot start proposals with input artifacts/);
  await expectRefusal(unsupportedStart, /cannot start proposals with input artifacts/);
  await expectRefusal(async () => { throw new ApiError("unknown project", 404, { code: "not_found" }); }, /unknown project/, parsed!);
  await expectRefusal(async () => { throw new ApiError("Forbidden", 403); }, /Forbidden/, parsed!);
  const unknownStarts = [
    async () => { throw new ApiError("404 Not Found", 404); },
    async () => { throw new ApiError("Not implemented", 501, { code: "other" }); },
    async () => { throw new ApiError("permission denied", 404); },
    async () => { throw new Error("network reset"); },
    async () => ({ ...wire.start, receipt: { ...wire.start.receipt, ticket: "WRONG-1" } }),
  ];
  for (const startProposal of unknownStarts) {
    const outcome = await createAndAssign({ ...confirmed, startProposal }, parsed!).catch((error: unknown) => error);
    check(outcome instanceof ProposalOutcomeUnconfirmed, "unknown outcome uses neither legacy writes nor definite failure");
  }
  for (const startProposal of [legacyStart, unsupportedStart]) {
    const lostThenMissing = await createAndAssign({ ...confirmed, startProposal }, parsed!, true)
      .catch((error: unknown) => error);
    check(lostThenMissing instanceof ProposalOutcomeUnconfirmed, "a receipt retry cannot fall back even when the route disappears");
  }
  for (const meta of [
    async () => ({ hosted: true }),
    async () => ({ hosted: false, session: { origin: "public" } }),
    async () => { throw new Error("metadata unavailable"); },
  ]) {
    const outcome = await createAndAssign({ ...confirmed, startProposal: legacyStart, meta }, parsed!)
      .catch((error: unknown) => error);
    check(outcome instanceof ProposalOutcomeUnconfirmed, "an unmatched hosted or unknown board cannot fall back, even after remount");
  }
}

void main();
