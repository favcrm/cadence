import { answeredData, parse, walk } from "./formModel";
import { surfaceAnswerKnown } from "./surfaceModel";
import type { PendingMessage, ThreadEntry, ThreadState } from "./threadState";
import { toolApprovalDecisionId } from "./threadState";
import { TOOL_KINDS, planRef } from "./threadStepsModel";

export type {
  PendingAttachment,
  PendingMessage,
  ThreadEntry,
  ThreadKind,
  ThreadRole,
  ThreadState,
} from "./threadState";
export {
  addPending,
  asEntry,
  discardPending,
  EMPTY_THREAD,
  isCloudEntry,
  lastSeq,
  mergeEntries,
  mergePage,
  pageCloudWithheld,
  reduceFrame,
  resumeSeq,
  settlePending,
  toolApprovalDecisionId,
} from "./threadState";
export {
  isArtifactPutCall,
  openStep,
  planRef,
  stepSummary,
  toolSteps,
  type ToolStep,
} from "./threadStepsModel";
export {
  applyEarlier,
  fetchEarlier,
  loadThread,
  newMessageId,
  PAGE,
  type PageReader,
  type ThreadPageLike,
  visibleWindow,
  WINDOW,
} from "./threadPaging";

function surfaceReplyKey(ref: unknown, member: boolean): string | undefined {
  if (!ref || typeof ref !== "object" || !("kind" in ref) || ref.kind !== "surface") return;
  if (member) return "form" in ref && typeof ref.form === "string" ? `form:${ref.form}` : undefined;
  return "id" in ref && typeof ref.id === "string" ? `seq:${ref.id}` : undefined;
}

/** A known answer can be compacted only when its own card shows the values. */
function formReceiptState(entry: ThreadEntry, surfaces: Map<string, ThreadEntry>) {
  const refs = entry.payload?.refs;
  if (!Array.isArray(refs)) return "ordinary";
  const member = "memberId" in entry;
  let bound = false;
  let citesForm = false;
  for (const ref of refs) {
    if (!ref || typeof ref !== "object" || !("kind" in ref) || ref.kind !== "surface") continue;
    citesForm = true;
    const key = surfaceReplyKey(ref, member);
    const form = key === undefined ? undefined : surfaces.get(key);
    if (!form) continue;
    bound = true;
    if (surfaceAnswerKnown(form, entry.text)) return "shown";
    const surface = parse(form);
    if (surface && answeredData(walk(surface.comps), surface.data, entry.text).known) return "shown";
  }
  return member && citesForm && !bound ? "unbound" : "ordinary";
}

/** What the thread view renders, in order. */
export type ThreadItem =
  /** `formShown` (CAD-2362): this message answers a form whose card can show
   *  the answered values, so the message reads as a one-line receipt. */
  | { type: "operator"; key: string; entry: ThreadEntry; formShown?: boolean; formUnbound?: boolean }
  | { type: "system"; key: string; entry: ThreadEntry }
  | { type: "thinking"; key: string; entry: ThreadEntry }
  | { type: "commentary"; key: string; entry: ThreadEntry }
  | { type: "tools"; key: string; entries: ThreadEntry[] }
  | { type: "answer"; key: string; entry: ThreadEntry }
  | { type: "artifact"; key: string; entry: ThreadEntry }
  | { type: "connect"; key: string; entry: ThreadEntry }
  | { type: "record"; key: string; entry: ThreadEntry }
  | { type: "view"; key: string; entry: ThreadEntry }
  | { type: "project"; key: string; entry: ThreadEntry }
  | { type: "issue"; key: string; entry: ThreadEntry }
  | { type: "wiki"; key: string; entry: ThreadEntry }
  | { type: "business_card"; key: string; entry: ThreadEntry }
  | { type: "meeting_capture"; key: string; entry: ThreadEntry }
  | { type: "app_install"; key: string; entry: ThreadEntry }
  | { type: "share"; key: string; entry: ThreadEntry }
  | { type: "access"; key: string; entry: ThreadEntry }
  | { type: "context_receipt"; key: string; entry: ThreadEntry }
  | { type: "incoming_delivery"; key: string; entry: ThreadEntry }
  | { type: "image"; key: string; entry: ThreadEntry }
  | { type: "video"; key: string; entry: ThreadEntry }
  | { type: "hire"; key: string; entry: ThreadEntry; reason: string | null }
  | { type: "ticket"; key: string; entry: ThreadEntry }
  | { type: "form"; key: string; entry: ThreadEntry; status: FormStatus }
  | { type: "pending"; key: string; pending: PendingMessage };

/** CAD-2285: where the master's form stands, read from the thread itself.
 *  Its answer is the operator message that cites it (`refs` kind
 *  `surface`, id the entry seq); any other later operator message closes
 *  it, so a late answer can never be sent. */
export type FormStatus =
  | { state: "open" }
  | { state: "sending" }
  | { state: "failed"; pending: PendingMessage }
  /** `answer` is the citing message's text, which carries the A2UI action. */
  | { state: "sent"; at: string | null; answer: string }
  | { state: "closed" };

const answers = (refs: unknown, seq: number): boolean =>
  Array.isArray(refs) &&
  refs.some((r) => !!r && typeof r === "object" && (r as { kind?: unknown }).kind === "surface" && (r as { id?: unknown }).id === String(seq));

export function formStatus(seq: number, entries: ThreadEntry[], pending: PendingMessage[]): FormStatus {
  let closed = false;
  for (const e of entries) {
    if (e.seq <= seq || e.role !== "operator") continue;
    if (answers(e.payload?.refs, seq)) return { state: "sent", at: e.created ?? null, answer: e.text };
    closed = true;
  }
  const own = pending.find((p) => answers(p.refs, seq));
  if (closed || pending.some((p) => !answers(p.refs, seq))) return { state: "closed" };
  if (own) return own.state === "failed" ? { state: "failed", pending: own } : { state: "sending" };
  return { state: "open" };
}

function memberFormStatus(entry: ThreadEntry, entries: ThreadEntry[], pending: PendingMessage[]): FormStatus {
  const form = entry.payload?.form;
  const key = typeof form === "string" ? `form:${form}` : undefined;
  const matches = (refs: unknown) =>
    key !== undefined && Array.isArray(refs) && refs.some((ref) => surfaceReplyKey(ref, true) === key);
  for (const e of entries) {
    if (e.seq > entry.seq && e.role === "operator" && matches(e.payload?.refs))
      return { state: "sent", at: e.created ?? null, answer: e.text };
  }
  if (entry.payload?.form_state === "sent") return { state: "sent", at: null, answer: "" };
  if (entry.payload?.form_state === "closed") return { state: "closed" };
  const own = pending.find((p) => matches(p.refs));
  if (own) return own.state === "failed" ? { state: "failed", pending: own } : { state: "sending" };
  if (entries.some((e) => e.seq > entry.seq && e.role === "operator") ||
      pending.some((p) => !matches(p.refs))) return { state: "closed" };
  return { state: "open" };
}

/** The item type of an entry kind that is a card in a turn; null otherwise. */
const cardType = (kind: string): "artifact" | "image" | "video" | "connect" | "record" | "view" | "project" | "issue" | "wiki" | "business_card" | "meeting_capture" | "app_install" | "share" | "access" | "context_receipt" | "incoming_delivery" | null =>
  kind === "artifact"
    ? "artifact"
    : kind === "image_job"
      ? "image"
      : kind === "video_job"
        ? "video"
        : kind === "connect_ref"
          ? "connect"
          : kind === "record_ref"
            ? "record"
            : kind === "view_ref"
              ? "view"
              : kind === "project_ref"
                ? "project"
                : kind === "issue_ref"
                  ? "issue"
                  : kind === "wiki_ref"
                    ? "wiki"
                    : kind === "deliverable_review" ||
                      kind === "budget_summary" ||
                      kind === "vendor_quote_compare" ||
                      kind === "bill_match" ||
                      kind === "external_signoff_link"
                    ? "business_card"
                    : kind === "meeting_capture"
                    ? "meeting_capture"
                    : kind === "app_install_ref"
                      ? "app_install"
                      : kind === "share_request"
                        ? "share"
                        : kind === "access_request"
                          ? "access"
                          : kind === "context_receipt"
                            ? "context_receipt"
                            : kind === "incoming_delivery_ref"
                              ? "incoming_delivery"
                              : null;

/**
 * Entries by kind: the operator's message, `assistant_text` as
 * commentary, runs of `tool_call`/`tool_result` as one collapsed group,
 * `turn_result` as the answer; other messages (the daemon's, a peer's)
 * as a system line. Pending messages come last.
 */
export function threadItems(state: ThreadState | null, homeToolApprovals = false): ThreadItem[] {
  const items: ThreadItem[] = [];
  // The daemon stores an artifact's card inside the put RPC, before the put's
  // own `tool_result`. A card met inside a tools run waits until the run ends
  // so it cannot split the call from its result (CAD-1728).
  let held: ThreadItem[] = [];
  const flush = () => {
    items.push(...held);
    held = [];
  };
  const surfaces = new Map<string, ThreadEntry>();
  for (const entry of state?.entries ?? []) {
    const key = `e${entry.seq}`;
    const card = cardType(entry.kind);
    if (entry.kind === "surface") {
      if ("memberId" in entry) {
        const form = entry.payload?.form;
        if (typeof form === "string") surfaces.set(`form:${form}`, entry);
      } else {
        surfaces.set(`seq:${entry.seq}`, entry);
      }
    }
    // CAD-2285: the form is written inside its `ask-form` tool call, so it
    // waits for the run to end like any other card.
    const form: ThreadItem | null =
      entry.kind === "surface"
        ? { type: "form", key, entry, status: "memberId" in entry ? memberFormStatus(entry, state?.entries ?? [], state?.pending ?? []) : formStatus(entry.seq, state?.entries ?? [], state?.pending ?? []) }
        : null;
    if ((card || form) && items[items.length - 1]?.type === "tools") {
      held.push(form ?? { type: card!, key, entry });
      continue;
    }
    if (!TOOL_KINDS.has(entry.kind)) flush();
    if (TOOL_KINDS.has(entry.kind)) {
      const last = items[items.length - 1];
      if (last?.type === "tools") last.entries.push(entry);
      else items.push({ type: "tools", key, entries: [entry] });
    } else if (entry.kind === "thinking") {
      items.push({ type: "thinking", key, entry });
    } else if (entry.kind === "assistant_text") {
      items.push({ type: "commentary", key, entry });
    } else if (entry.kind === "turn_result") {
      items.push({ type: "answer", key, entry });
    } else if (entry.kind === "hire_proposal") {
      // CAD-1752: Master's inert proposal. Its reasoning is the turn's own
      // commentary just before the card; that line moves into the card
      // instead of showing twice.
      const last = items[items.length - 1];
      const lead =
        last?.type === "commentary" && last.entry.message === entry.message ? items.pop() : null;
      const reason = lead?.type === "commentary" ? lead.entry.text.trim() || null : null;
      items.push({ type: "hire", key, entry, reason });
    } else if (entry.kind === "ticket_proposal") {
      // AOS-517: Master's inert ticket proposal. Its own payload carries the
      // card; nothing is created or assigned until the person clicks.
      items.push({ type: "ticket", key, entry });
    } else if (form) {
      items.push(form);
    } else if (entry.kind === "artifact") {
      // CAD-1726: a card for a canvas artifact — metadata, never content.
      items.push({ type: "artifact", key, entry });
    } else if (entry.kind === "connect_ref") {
      // CAD-2443: the host's connect card — a toolkit, never a URL.
      items.push({ type: "connect", key, entry });
    } else if (entry.kind === "record_ref") {
      // CAD-2443: the host's record card — capped, untrusted-marked values.
      items.push({ type: "record", key, entry });
    } else if (entry.kind === "view_ref") {
      // CAD-2475: the host's canvas view card — a reference to an app screen, never its content.
      items.push({ type: "view", key, entry });
    } else if (entry.kind === "project_ref") {
      // CAD-2913: the host's project reference card — opens Project Canvas.
      items.push({ type: "project", key, entry });
    } else if (entry.kind === "issue_ref") {
      // CAD-2913: the host's issue reference card — opens Issue Canvas.
      items.push({ type: "issue", key, entry });
    } else if (entry.kind === "wiki_ref") {
      // CAD-3082: the host's wiki reference card — opens Wiki Canvas.
      items.push({ type: "wiki", key, entry });
    } else if (
      entry.kind === "deliverable_review" ||
      entry.kind === "budget_summary" ||
      entry.kind === "vendor_quote_compare" ||
      entry.kind === "bill_match" ||
      entry.kind === "external_signoff_link"
    ) {
      items.push({ type: "business_card", key, entry });
    } else if (entry.kind === "meeting_capture") {
      // CAD-2924: host-owned Meeting Minutes capture card — controls live inside the card, transcript in Canvas.
      items.push({ type: "meeting_capture", key, entry });
    } else if (entry.kind === "app_install_ref") {
      // CAD-2936: host-owned missing Hosted App owner-consent install card — never auto-installs.
      items.push({ type: "app_install", key, entry });
    } else if (entry.kind === "share_request") {
      // AOS-711 (CAD-2705): the member's request for an owner-only report — the host's card.
      items.push({ type: "share", key, entry });
    } else if (entry.kind === "access_request") {
      // AOS-816 (CAD-2885): member's project/wiki access request offer or card.
      items.push({ type: "access", key, entry });
    } else if (entry.kind === "context_receipt") {
      // CAD-2834: compact inline receipt when the assistant updated its SOUL/MEMORY context.
      items.push({ type: "context_receipt", key, entry });
    } else if (entry.kind === "incoming_delivery_ref") {
      items.push({ type: "incoming_delivery", key, entry });
    } else if (entry.kind === "image_job") {
      // A generated image's block: a job id and a shape, never the picture.
      items.push({ type: "image", key, entry });
    } else if (entry.kind === "video_job") {
      // A generated video's block: a job id and a shape, never the video.
      items.push({ type: "video", key, entry });
    } else if (homeToolApprovals && toolApprovalDecisionId(entry) !== null) {
      // Home treats the marker as a continuation boundary. Other chats show
      // the host's safe system line instead of the original model-only note.
      items.push({ type: "operator", key, entry });
    } else if (entry.role === "operator") {
      const receipt = formReceiptState(entry, surfaces);
      items.push({
        type: "operator", key, entry,
        ...(receipt === "shown" ? { formShown: true } : {}),
        ...(receipt === "unbound" ? { formUnbound: true } : {}),
      });
    } else {
      items.push({ type: "system", key, entry });
    }
  }
  flush();
  for (const pending of state?.pending ?? []) {
    items.push({ type: "pending", key: `p${pending.message}`, pending });
  }
  return items;
}

/** Item types that belong to an assistant turn. */
const TURN_MEMBERS = new Set(["thinking", "commentary", "tools", "answer", "artifact", "image", "video", "hire", "ticket", "form", "connect", "record", "view", "meeting_capture", "app_install", "share", "context_receipt", "incoming_delivery"]);

/** A card that follows its turn's answer without ending or starting a turn. */
export const isCardItem = (item: { type: string }): boolean =>
  item.type === "artifact" || item.type === "image" || item.type === "video" || item.type === "ticket" || item.type === "form" || item.type === "connect" || item.type === "record" || item.type === "view" || item.type === "meeting_capture" || item.type === "app_install" || item.type === "share" || item.type === "context_receipt" || item.type === "incoming_delivery";

/** One render run: an assistant turn (its flat items), or one item that is
 *  not part of a turn. The items themselves stay flat — `threadItems` is
 *  still the one contract for the canvas feed, the working state and the
 *  window; a turn is only how a contiguous run of them paints. */
export type ThreadRun =
  | { turn: true; key: string; items: ThreadItem[]; message: string | null }
  | { turn: false; key: string; item: ThreadItem };

/**
 * Group the flat render list into turns. Reasoning, commentary, tool runs,
 * the answer and its artifact cards are one turn while they stay contiguous.
 * A terminal `answer` closes the turn: a further reasoning/commentary/tool
 * item starts the next one, while artifact cards may still follow it. A run
 * of cards with no agent text is a turn too (CAD-2552), so its data cards wait
 * for the turn to finish and fade in like any other turn's.
 */
export function threadRuns(items: ThreadItem[]): ThreadRun[] {
  const runs: ThreadRun[] = [];
  let run: ThreadItem[] = [];
  let runMessage: string | null = null;
  const flush = () => {
    if (run.length === 0) return;
    runs.push({ turn: true, key: run[0].key, items: run, message: runMessage });
    run = [];
    runMessage = null;
  };
  for (const item of items) {
    if (!TURN_MEMBERS.has(item.type)) {
      flush();
      runs.push({ turn: false, key: item.key, item });
      continue;
    }
    const message = itemMessage(item);
    // Never join two operator turns just because the intervening row is a
    // system note; the message id is the turn's identity when both sides
    // carry one.
    if (run.length > 0 && message !== null && runMessage !== null && message !== runMessage) {
      flush();
    }
    if (!isCardItem(item) && run.some((i) => i.type === "answer")) flush();
    run.push(item);
    if (message !== null) runMessage = message;
  }
  flush();
  return runs;
}

/** The queued message id an item's entries carry — the turn it belongs to. */
export function itemMessage(item: ThreadItem): string | null {
  if (item.type === "pending") return item.pending.message;
  if (item.type === "tools") return item.entries.find((e) => e.message)?.message ?? null;
  return item.entry.message ?? null;
}

/**
 * CAD-2363: when a turn started (epoch ms) — the time of its own send, the
 * operator or pending row whose message id the turn's rows carry. A queued
 * row between the send and the turn, or inside it, is never the start, and a
 * turn whose rows carry no message id (or whose send is out of the window)
 * has none: its head then counts from its own first entry.
 */
export function turnStartMs(items: ThreadItem[], runItems: ThreadItem[]): number | null {
  const message = runItems.map(itemMessage).find((m) => m !== null) ?? null;
  if (message === null) return null;
  for (let i = items.indexOf(runItems[0]) - 1; i >= 0; i--) {
    const item = items[i];
    if ((item.type !== "operator" && item.type !== "pending") || itemMessage(item) !== message) continue;
    if (item.type === "pending") return Number.isFinite(item.pending.at) ? item.pending.at : null;
    const ms = item.entry.created ? Date.parse(item.entry.created) : NaN;
    return Number.isFinite(ms) ? ms : null;
  }
  return null;
}

/**
 * CAD-2363: the turn runs that carry a send's clock — the first run of each
 * message. A queued row can split one turn into segments; only its first
 * shows the live clock, so a turn never shows two. A run with no message id
 * is its own first.
 */
export function clockRuns(runs: ThreadRun[]): Set<string> {
  const seen = new Set<string>();
  const out = new Set<string>();
  for (const run of runs) {
    if (!run.turn) continue;
    const message = run.items.map(itemMessage).find((m) => m !== null) ?? null;
    if (message !== null && seen.has(message)) continue;
    if (message !== null) seen.add(message);
    out.add(run.key);
  }
  return out;
}

/** React key for a user row. The optimistic pending row and the stored
 *  operator entry share one message id; one key keeps that row (and the
 *  typing block under it) from unmounting and rising in again when the
 *  send is acknowledged. */
export function rowPaintKey(item: ThreadItem): string {
  const message = itemMessage(item);
  if ((item.type === "operator" || item.type === "pending") && message) return `user:${message}`;
  return item.key;
}

const OPEN_TURN = new Set(["thinking", "commentary", "tools", "hire"]);

/** The send named by the working id: the user row whose message matches
 *  it. Null when the daemon reports an id no user row carries — callers
 *  then fall back to the user row before the run. */
export function activeSendId(items: ThreadItem[], runningMessage: string | null): string | null {
  if (runningMessage === null || runningMessage === "") return null;
  for (let i = items.length - 1; i >= 0; i--) {
    const item = items[i];
    if ((item.type === "operator" || item.type === "pending") && itemMessage(item) === runningMessage) {
      return runningMessage;
    }
  }
  return null;
}

/** The send a run belongs to: the nearest user row before it, skipping
 *  messages still queued behind the running turn. A queued row can sit
 *  between the working send and its first assistant rows. */
export function sendBefore(items: ThreadItem[], runItems: ThreadItem[], queued: ReadonlySet<string>, skip: string | null = null): string | null {
  const idx = items.indexOf(runItems[0]);
  if (idx < 0) return null;
  for (let i = idx - 1; i >= 0; i--) {
    const item = items[i];
    if (item.type !== "operator" && item.type !== "pending") continue;
    if (item.type === "pending" && item.pending.state === "failed") continue;
    const id = itemMessage(item);
    if (id !== null && (queued.has(id) || id === skip)) continue;
    return id;
  }
  return null;
}

/** An unnamed turn whose answer has landed: the thread ends on an answer, so
 *  no send is waiting on it. The host's working flag is just about to clear,
 *  and a placeholder now would paint a second head under the answer. */
export function unnamedTurnAnswered(items: ThreadItem[]): boolean {
  for (let i = items.length - 1; i >= 0; i--) {
    if (isCardItem(items[i])) continue;
    return items[i].type === "answer";
  }
  return false;
}

/** Stopping a hosted turn withdraws what was queued behind it. Those rows have
 *  no stored entry to retire them, so they would say "sending" forever: they
 *  become failed rows, which keep the text and offer Retry and Discard. Each
 *  gets a fresh id, because the engine answers a repeated id with the withdrawn
 *  submission, so a Retry under the old one would run nothing. */
export function failWithdrawn(
  state: ThreadState,
  withdrawn: readonly string[],
  error: string,
  newId: () => string,
): ThreadState {
  if (withdrawn.length === 0) return state;
  return {
    ...state,
    pending: state.pending.map((row) =>
      withdrawn.includes(row.message) ? { ...row, message: newId(), state: "failed" as const, error } : row,
    ),
  };
}

/** The assistant item that opens the run still in flight for `message`.
 *  Null when that send has no assistant rows yet, or the run already has
 *  an answer. Hosted transcripts often omit the message id on agent rows,
 *  so the run is the contiguous assistant items after the user row. A
 *  working id that matches no user row still adopts that open run when
 *  every tagged row in it names that id — otherwise the real turn paints
 *  as finished and a second assistant head is appended under it.
 *
 *  The run is adopted only when no row in it belongs to another send: a
 *  queued or interleaved turn must not be marked busy, and must not have
 *  the placeholder of the send actually running suppressed. A queued user
 *  row can sit between the running send and its first assistant rows, so
 *  an empty matching run falls through to the tail run.
 *
 *  `unnamed` says a turn is verified working with no id. Without it a null
 *  id is a send still in flight, which must not claim an older run. */
export function inFlightTurnKey(items: ThreadItem[], message: string | null, unnamed = false): string | null {
  if ((message === null || message === "") && !unnamed) return null;
  // A failed pending row stays visible for Retry/Discard but is not a live
  // send: it neither bounds nor names the running turn.
  const isUser = (item: ThreadItem) =>
    (item.type === "operator" || item.type === "pending")
    && !(item.type === "pending" && item.pending.state === "failed");
  // `present` distinguishes "no assistant rows yet" (fall through) from a
  // run that answered or names another send (refuse, never fall through).
  const isTurn = (item: ThreadItem) =>
    OPEN_TURN.has(item.type) || item.type === "answer" || isCardItem(item);
  const runAfter = (start: number): { key: string | null; present: boolean } => {
    let first: string | null = null;
    let present = false;
    for (let i = start; i < items.length; i++) {
      const item = items[i];
      if (isUser(item)) break;
      // A system or other non-turn row is transparent: it neither proves a
      // run exists nor carries a send's provenance.
      if (!isTurn(item)) continue;
      present = true;
      if (item.type === "answer") return { key: null, present };
      const tagged = itemMessage(item);
      if (tagged !== null && tagged !== message) return { key: null, present };
      if (first === null && OPEN_TURN.has(item.type)) first = item.key;
    }
    return { key: first, present };
  };
  // A turn the host reports as working without naming it (hosted boards send
  // `message: null`) is the newest stored send's. A pending row has no stored
  // entry yet, so it has not started and cannot be what is running.
  if (message === null || message === "") {
    let lastOperator = -1;
    for (let i = 0; i < items.length; i++) {
      if (items[i].type === "operator") lastOperator = i;
    }
    return runAfter(lastOperator + 1).key;
  }
  const idx = items.findIndex((item) => isUser(item) && itemMessage(item) === message);
  if (idx >= 0) {
    const run = runAfter(idx + 1);
    if (run.present) return run.key;
  }
  let lastUser = -1;
  for (let i = 0; i < items.length; i++) {
    if (isUser(items[i])) lastUser = i;
  }
  if (lastUser < 0) return null;
  return runAfter(lastUser + 1).key;
}

/** item key → epic, for the first mention of each plan. */
export function planAnchors(items: ThreadItem[]): Map<string, string> {
  const seen = new Set<string>();
  const anchors = new Map<string, string>();
  for (const item of items) {
    const entries =
      item.type === "tools" ? item.entries : item.type === "pending" ? [] : [item.entry];
    for (const entry of entries) {
      const epic = planRef(entry);
      if (epic && !seen.has(epic)) {
        seen.add(epic);
        anchors.set(item.key, epic);
        break;
      }
    }
  }
  return anchors;
}
