/** Master's ticket proposal in the thread (AOS-517 / CAD-2188).
 *
 *  The board projects a `ticket_proposal` entry after the `propose_ticket`
 *  tool result. Nothing here runs until the person confirms the card.
 *  The board's start receipt, not a successful HTTP status alone, proves assignment. */

import { ApiError } from "../../lib/apiError";
import { PROJECT_KEY } from "../../lib/projectKey";
import type { CardTone } from "../../ui/TurnCard";
import type { ThreadEntry, ThreadState } from "../home/thread";

/** A start receipt is not an outcome. Only these states end live status checks. */
const outcomes = new Map<string, { label: string; tone: CardTone }>([
  ["finished", { label: "finished", tone: "ok" }],
  ["no_report", { label: "finished without a report", tone: "warn" }],
  ["failed", { label: "failed", tone: "fail" }],
  ["refused", { label: "refused", tone: "fail" }],
  ["stopped", { label: "stopped", tone: "muted" }],
  ["parked", { label: "paused", tone: "warn" }],
]);

export function proposalRunStatus(state?: string | null) {
  return state ? outcomes.get(state) : undefined;
}

/** A successful ticket read can still lack a run. Never infer activity from that. */
export function privateRunDisplay(input: {
  joined?: string;
  live?: string | null;
  report?: "output" | "blocked";
  review: boolean;
  loading: boolean;
  failed: boolean;
}) {
  const terminal = proposalRunStatus(input.live || input.joined);
  const poll = !input.failed && !terminal;
  if (terminal && terminal.tone !== "ok") return { outcome: terminal, label: terminal.label, poll };
  if (input.report === "blocked") {
    return { outcome: { label: "Blocked", tone: "warn" as const }, label: "Blocked", poll };
  }
  if (input.failed) return { label: "Could not load", poll };
  if (input.report === "output") {
    const label = input.review ? "Ready for review" : "Results";
    return { outcome: { label, tone: "ok" as const }, label, poll };
  }
  if (input.loading) return { label: "Loading…", poll };
  if (terminal) return { label: "No results yet.", poll };
  return { label: input.live === "working" || input.live === "starting" ? "Working…" : "Unavailable", poll };
}

/** A streamed card predates the click. Home resumes after its cached cursor on remount. */
export function rememberAssignment(thread: ThreadState, entry: ThreadEntry, ticket: string): ThreadState {
  const index = thread.entries.indexOf(entry);
  if (index === -1 || !entry.payload || entry.payload.ticket) return thread;
  const entries = thread.entries.slice();
  entries[index] = { ...entry, payload: { ...entry.payload, ticket, run: { state: "assigned" } } };
  return { ...thread, entries };
}

export type TicketProposal = {
  /** The card's own id; also the create's idempotency key. */
  id: string;
  project: string;
  title: string;
  brief: string;
  agent: { id: string; name: string };
  artifacts: { artifact_id: string; version: number }[];
  tools: string[];
  /** A private file handoff must never fall back to a plain ticket write. */
  visibility: "company" | "private";
  /** The board joins private file assignments while running, other tickets at completion. */
  ticket?: string;
  run?: { state: string; reason: string | null; agent: string | null };
};

const text = (value: unknown): string | null =>
  typeof value === "string" && value.trim() !== "" ? value : null;

/** Null when the payload is not a complete proposal; the card then shows the
 *  entry's plain text instead of a broken action. */
export function parseTicketProposal(
  payload: Record<string, unknown> | null | undefined,
): TicketProposal | null {
  if (!payload) return null;
  const id = text(payload.id);
  // The board trims the create's project before validating and storing it.
  const project = text(payload.project)?.trim();
  const title = text(payload.title);
  const brief = text(payload.brief);
  const agent = payload.agent;
  if (!id || !project || !PROJECT_KEY.test(project) || project === "agents" || !title || !brief)
    return null;
  if (agent === null || typeof agent !== "object" || Array.isArray(agent)) return null;
  const record = agent as { id?: unknown; name?: unknown };
  const agentId = text(record.id);
  const agentName = text(record.name);
  if (!agentId || !agentName) return null;
  // An audience this card did not design for is not drawn as company-visible.
  if (payload.visibility !== "company" && payload.visibility !== "private") return null;
  // The board's read-time join: a ticket id and run state, both or neither.
  const ticket = text(payload.ticket);
  const run = payload.run;
  let outcome: { state: string; reason: string | null; agent: string | null } | undefined;
  if (run !== null && typeof run === "object" && !Array.isArray(run)) {
    const record = run as { state?: unknown; reason?: unknown; agent?: unknown };
    if (typeof record.state === "string" && record.state !== "")
      outcome = {
        state: record.state,
        reason: typeof record.reason === "string" ? record.reason : null,
        // The run's own agent; null when the profile no longer resolves.
        agent: typeof record.agent === "string" && record.agent !== "" ? record.agent : null,
      };
  }
  // The tool list is part of what the person authorises: a list that is not
  // all names would make the card claim capabilities it cannot state, so no
  // card at all. An empty list is a real answer and is shown as none.
  const tools = payload.tools;
  if (
    !Array.isArray(tools) ||
    !tools.every((tool) => typeof tool === "string" && tool !== "")
  )
    return null;
  const artifacts: TicketProposal["artifacts"] = [];
  if (payload.artifact_ids !== undefined) {
    if (!Array.isArray(payload.artifact_ids) || payload.artifact_ids.length > 20) return null;
    const ids = new Set<string>();
    for (const raw of payload.artifact_ids) {
      if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
      const { artifact_id, version } = raw as { artifact_id?: unknown; version?: unknown };
      if (
        typeof artifact_id !== "string" ||
        !/^art-[A-Za-z0-9]{1,40}$/.test(artifact_id) ||
        ids.has(artifact_id) ||
        typeof version !== "number" ||
        !Number.isSafeInteger(version) ||
        version < 1
      ) return null;
      ids.add(artifact_id);
      artifacts.push({ artifact_id, version });
    }
  }
  return {
    id,
    project,
    title,
    brief,
    agent: { id: agentId, name: agentName },
    artifacts,
    tools,
    visibility: payload.visibility,
    ...(ticket !== null && outcome !== undefined ? { ticket, run: outcome } : {}),
  };
}

/** Confirmed start and the artifact-free compatibility writes. */
export type TicketProposalClient = {
  startProposal: (
    id: string,
    request: { project: string; title: string; body: string; agent: string; confirm_artifacts?: true },
  ) => Promise<unknown>;
  meta: () => Promise<{ hosted: boolean; session?: { origin?: string } | null }>;
  create: (req: {
    project: string;
    title: string;
    body: string;
    idempotency_key: string;
  }) => Promise<{
    issue: { id: string; owner?: string | null };
    card?: { rev?: string; owner?: string | null };
    replayed?: boolean;
  }>;
  patch: (id: string, patch: { owner: string }, ifRev?: string) => Promise<unknown>;
  /** Re-read one ticket, to settle an assign whose answer was lost. */
  issue: (id: string) => Promise<{ owner?: string | null }>;
};

/** Create the ticket, then assign it to the agent unless the card already did.
 *  The create is idempotent by card id: a retry answers the ticket made the
 *  first time with its *current* revision and `replayed: true`, so patching it
 *  would overwrite a reassignment or a cleared owner. A replay, or a ticket
 *  that already has an owner, is reported and left alone. */
export type CreateAndAssignOutcome =
  | { ticket: string; state: "assigned" }
  /** The ticket exists but this card did not (or cannot) assign it. */
  | { ticket: string; state: "replayed" | "owned" | "refused" | "unconfirmed"; error?: string; retry?: true };

export class ProposalOutcomeUnconfirmed extends Error {}

export type ProposalCapabilityGroup = {
  id: string;
  label: string;
  optIn: boolean;
  tools: string[];
};

const CAPABILITY_DEFS: ReadonlyArray<{
  id: string;
  label: string;
  optIn: boolean;
  tools: ReadonlySet<string>;
}> = [
  {
    id: "dispatch_documents",
    label: "Documents",
    optIn: true,
    tools: new Set(["template", "document_render", "browser_pdf"]),
  },
  {
    id: "dispatch_media",
    label: "Media",
    optIn: true,
    tools: new Set(["media_generate", "job_status"]),
  },
  {
    id: "repo_read",
    label: "GitHub read-only",
    optIn: true,
    tools: new Set(["repo_tree", "repo_read_file", "pr_diff"]),
  },
  {
    id: "cadence_writes",
    label: "Board writes",
    optIn: true,
    tools: new Set(["cadence_find", "cadence_use"]),
  },
  {
    id: "channels_post",
    label: "Channel posting",
    optIn: true,
    tools: new Set(["channel_post"]),
  },
  {
    id: "board",
    label: "Board",
    optIn: false,
    tools: new Set([
      "board_list_issues",
      "board_read_issue",
      "board_review_draft",
      "board_create_issue",
      "board_pending_actions",
      "board_get_review_draft",
      "ticket_comment",
      "ticket_attach",
      "ticket_artifact_read",
      "ticket_result",
      "ticket_review",
      "artifact_put",
    ]),
  },
  {
    id: "wiki",
    label: "Wiki",
    optIn: false,
    tools: new Set(["wiki_search", "wiki_read", "wiki_list"]),
  },
  {
    id: "apps",
    label: "Apps",
    optIn: false,
    tools: new Set([
      "app_call",
      "app_describe",
      "app_skill",
      "catalog_search",
      "catalog_describe",
      "catalog_call",
      "catalog_result_read",
    ]),
  },
  {
    id: "web",
    label: "Web",
    optIn: false,
    tools: new Set(["web_search", "web_read"]),
  },
  {
    id: "skills",
    label: "Skills",
    optIn: false,
    tools: new Set(["workspace_skill", "activate_skill", "read_skill_resource"]),
  },
  {
    id: "channels",
    label: "Channels",
    optIn: false,
    tools: new Set(["channel_list", "channel_read"]),
  },
];

/** Group raw dispatched tool names into user-facing capability chips while
 *  preserving every exact tool name for the expandable disclosure. */
export function proposalCapabilities(tools: readonly string[]): ProposalCapabilityGroup[] {
  const groups: ProposalCapabilityGroup[] = [];
  const claimed = new Set<string>();
  for (const def of CAPABILITY_DEFS) {
    const matched = tools.filter((tool) => def.tools.has(tool));
    if (matched.length === 0) continue;
    for (const tool of matched) claimed.add(tool);
    groups.push({ id: def.id, label: def.label, optIn: def.optIn, tools: matched });
  }
  const rest = tools.filter((tool) => !claimed.has(tool));
  if (rest.length > 0) {
    groups.push({ id: "other", label: "Other", optIn: false, tools: rest });
  }
  return groups;
}

function fromStartReceipt(value: unknown, proposal: TicketProposal): CreateAndAssignOutcome {
  const response = value as {
    issue?: { id?: unknown };
    receipt?: { proposal?: unknown; ticket?: unknown; agent?: unknown; owner?: unknown; state?: unknown; reason?: unknown };
  } | null;
  const receipt = response?.receipt;
  const ticket = receipt?.ticket;
  const agent = `agents/${proposal.agent.id}`;
  if (
    typeof ticket !== "string" || ticket === "" || response?.issue?.id !== ticket ||
    receipt?.proposal !== proposal.id || receipt.agent !== agent ||
    (receipt.owner !== null && typeof receipt.owner !== "string") ||
    (receipt.state !== "assigned" && receipt.state !== "refused" && receipt.state !== "pending")
  ) throw new Error("The board did not confirm the proposal outcome.");
  if (receipt.state === "assigned" && receipt.owner === agent) return { ticket, state: "assigned" };
  if (receipt.owner !== null) return { ticket, state: "owned" };
  if (receipt.state === "refused") {
    const retry = receipt.reason === "agent_unknown" || receipt.reason === "agent_not_permitted";
    return { ticket, state: "refused", ...(retry ? { retry: true } : {}) };
  }
  return receipt.state === "pending"
    ? { ticket, state: "unconfirmed", retry: true }
    : { ticket, state: "replayed" };
}

export async function createAndAssign(
  client: TicketProposalClient,
  proposal: TicketProposal,
  resume = false,
): Promise<CreateAndAssignOutcome> {
  try {
    const response = await client.startProposal(proposal.id, {
      project: proposal.project,
      title: proposal.title,
      body: proposal.brief,
      agent: proposal.agent.id,
      ...(proposal.artifacts.length || proposal.visibility === "private" ? { confirm_artifacts: true as const } : {}),
    });
    return fromStartReceipt(response, proposal);
  } catch (error) {
    const missingNativeRoute = error instanceof ApiError && error.status === 404 &&
      error.code === undefined && error.message === "no such write route";
    // The hosted board emits this only when the hub lacks the start method, before any write.
    const unsupported = error instanceof ApiError && error.status === 501 && error.code === "unsupported";
    if (resume || (!missingNativeRoute && !unsupported)) {
      if (!resume && proposal.visibility === "private" && error instanceof ApiError &&
          error.status === 404 && error.code === "not_found") {
        throw new Error("This request is unavailable. Ask the assistant to prepare it again.");
      }
      if (!resume && error instanceof ApiError && error.status >= 400 && error.status < 500 &&
        error.status !== 408 && (error.status !== 404 || error.code !== undefined)) throw error;
      throw new ProposalOutcomeUnconfirmed(error instanceof Error ? error.message : String(error));
    }
    if (proposal.visibility === "private") throw new Error("This board cannot start a private file assignment.");
    if (proposal.artifacts.length) throw new Error("This board cannot start proposals with input artifacts.");
    if (missingNativeRoute) {
      // An unstructured 404 is only conclusive on a known native board.
      const meta = await client.meta().catch(() => null);
      if (meta?.hosted !== false || meta.session?.origin === "public") {
        throw new ProposalOutcomeUnconfirmed("The board did not confirm the proposal outcome.");
      }
    }
  }

  const created = await client.create({
    project: proposal.project,
    title: proposal.title,
    body: proposal.brief,
    idempotency_key: proposal.id,
  });
  const ticket = created.issue.id;
  const owner = created.card?.owner ?? created.issue.owner ?? null;
  if (created.replayed === true) return { ticket, state: "replayed" };
  if (owner !== null) return { ticket, state: "owned" };
  const agentOwner = `agents/${proposal.agent.id}`;
  try {
    await client.patch(ticket, { owner: agentOwner }, created.card?.rev);
    return { ticket, state: "assigned" };
  } catch (error) {
    // A rejected call can mean the PATCH committed and its answer was lost, so
    // the ticket is the only witness: read it before claiming what happened.
    const message = error instanceof Error ? error.message : String(error);
    try {
      const current = await client.issue(ticket);
      if (current.owner === agentOwner) return { ticket, state: "assigned" };
    } catch {
      // Unreadable is unconfirmed, never "not assigned".
    }
    return { ticket, state: "unconfirmed", error: message };
  }
}
