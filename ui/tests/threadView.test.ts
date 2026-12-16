import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import PermissionCard from "../src/features/home/PermissionCard";
import type * as ThreadViewModule from "../src/features/home/ThreadView";
declare function require(name: string): any;
declare const process: { cwd(): string; exitCode?: number };
import {
  threadItems,
  type ThreadEntry,
  type ThreadItem,
  type ThreadState,
} from "../src/features/home/thread";

type Density = ThreadViewModule.Density;

// Install the existing Node fixture seam before loading the shared identity UI.
const loader = require("module"), originalRequire = loader.prototype.require;
loader.prototype.require = function (this: unknown, id: string) {
  if (id.endsWith(".css")) return {};
  if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
  if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
  return originalRequire.apply(this, arguments);
};
const { entryRefs, StreamBanner, ThreadItemView, ThreadTurn, TraceRenderObserverContext } =
  require("../src/features/home/ThreadView") as typeof ThreadViewModule;
loader.prototype.require = originalRequire;

/**
 * CAD-1029: the shared master-thread renderer. "full" is what Home has
 * always rendered; "compact" swaps only avatar size, body text, bubble
 * width and the step/commentary indent. Every data-kind/data-pending
 * hook survives in both densities.
 */

function ok(cond: boolean, what: string): void {
  if (!cond) throw new Error(`failed: ${what}`);
}

const entry = (over: Partial<ThreadEntry>): ThreadEntry => ({
  seq: 1,
  role: "assistant",
  kind: "assistant_message",
  text: "hello",
  created: "2026-10-02T10:00:00Z",
  ...over,
});

/** CAD-1306: the daemon's real "Permission requested" message, from the format string in
 *  src/daemon/master_rpc.rs. Fails loudly if the literal moves or changes shape. */
const DAEMON_ID = "mp-0123abcd4567";
function daemonPermissionMessage(id: string): string {
  const src: string = require("fs").readFileSync(
    require("path").join(process.cwd(), "..", "src", "daemon", "master_rpc.rs"),
    "utf8",
  );
  const m = src.match(/"(Permission requested \(\{\}, risk \{\}\):[^"]*)"/);
  if (!m) throw new Error("master_rpc.rs: the `Permission requested ({}, risk {}): ...` format string is missing or changed");
  const fmt = m[1].replace(/\\n/g, "\n");
  if ((fmt.match(/\{\}/g) ?? []).length !== 4) throw new Error(`master_rpc.rs: expected 4 placeholders, got: ${fmt}`);
  const args = [id, "high", "ls -la", "look around"];
  return fmt.replace(/\{\}/g, () => args.shift() as string);
}

const noop = () => undefined;
const render = (item: ThreadItem, density?: Density, readOnly = false) =>
  renderToStaticMarkup(
    createElement(ThreadItemView, {
      item,
      readOnly,
      density,
      onOpenIssue: noop,
      onRetry: noop,
      onDiscard: noop,
    }),
  );

// CAD-1306: the thread card is the compact card, like the To do rail's.
{
  const html = renderToStaticMarkup(
    createElement(PermissionCard, {
      card: { id: DAEMON_ID, argv: "ls", cwd: "/", reason: "look around", risk: "high", prefix: null, status: "pending", decisionLabel: "" },
      readOnly: true,
      onDone: noop,
      compact: true,
    }),
  );
  ok(html.includes('data-permission-risk="high"') && html.includes("High risk"), "compact card shows the risk line");
  ok(html.includes("Allow once") && html.includes("Always ▾") && html.includes("Deny ▾"), "compact card uses the rail's labels");
  ok(html.includes("Master says:") && html.includes("disabled"), "compact card shows the reason and is read-only");
}

const items: Record<string, ThreadItem> = {
  operator: { type: "operator", key: "o", entry: entry({ role: "operator", kind: "operator_message", text: "hi" }) },
  answer: { type: "answer", key: "a", entry: entry({ text: "an **answer**" }) },
  commentary: { type: "commentary", key: "c", entry: entry({ kind: "assistant_text", text: "thinking" }) },
  tools: {
    type: "tools",
    key: "t",
    entries: [entry({ seq: 2, kind: "tool_call", text: "ls", payload: { id: "x" } })],
  },
  system: { type: "system", key: "s", entry: entry({ role: "system", kind: "system", text: "note" }) },
  pending: {
    type: "pending",
    key: "p",
    pending: { message: "m1", text: "sending", state: "failed", error: "boom", at: 1 },
  },
};

// Home's hooks, unchanged, in both densities.
for (const density of [undefined, "full", "compact"] as const) {
  const d = density ?? "default";
  ok(render(items.answer, density).includes('data-kind="answer"'), `${d}: answer kind`);
  ok(render(items.commentary, density).includes('data-kind="commentary"'), `${d}: commentary kind`);
  ok(render(items.tools, density).includes('data-kind="tools"'), `${d}: tools kind`);
  ok(render(items.system, density).includes('data-kind="system"'), `${d}: system kind`);
  const pending = render(items.pending, density);
  ok(pending.includes('data-pending="failed"'), `${d}: pending state`);
  ok(pending.includes("Retry") && pending.includes("Discard"), `${d}: retry/discard links`);
  ok(render(items.operator, density).includes("hi"), `${d}: operator text`);
}

// Default is "full", byte-identical to an explicit "full".
for (const [name, item] of Object.entries(items)) {
  ok(render(item) === render(item, "full"), `${name}: default equals full`);
}

// Full classes. CAD-1168 (approved mock): no avatars; the label reads
// "Assistant"/"You" above the body; steps and commentary are unindented.
const fullAnswer = render(items.answer, "full");
ok(!fullAnswer.includes("w-6 h-6") && !fullAnswer.includes("w-5 h-5"), "full: no avatar");
ok(fullAnswer.includes("Assistant") && !fullAnswer.includes("Master"), "full: Assistant label, no Master");
ok(fullAnswer.includes("chat-bubble"), "full: the answer renders its bubble surface");
ok(fullAnswer.includes("text-body"), "full: answer text-body");
ok(!render(items.tools, "full").includes("ml-8"), "full: tools unindented");
ok(render(items.operator, "full").includes("text-body"), "full: operator text-body");
ok(render(items.operator, "full").includes(">You<"), "full: operator labelled You");
ok(render(items.pending, "full").includes("text-body"), "full: pending text-body");

// Compact swaps the text size (and drops the bubble cap).
const compactAnswer = render(items.answer, "compact");
ok(!compactAnswer.includes("w-5 h-5") && !compactAnswer.includes("w-6 h-6"), "compact: no avatar");
ok(compactAnswer.includes("text-secondary") && !compactAnswer.includes("text-body"), "compact: answer text-secondary");
ok(!render(items.tools, "compact").includes("ml-7"), "compact: tools unindented");
ok(!render(items.operator, "compact").includes("text-body"), "compact: operator text-secondary");
ok(!render(items.pending, "compact").includes("text-body"), "compact: pending text-secondary");

// entryRefs stays exported and tolerant.
ok(entryRefs({ refs: [{ kind: "issue", id: "CAD-1" }, { kind: 3 }] }).length === 1, "entryRefs keeps typed refs");
ok(entryRefs(null).length === 0, "entryRefs of null is none");

// CAD-1062: system routing and ref chips, asserted in both densities.
const sys = (over: Partial<ThreadEntry>): ThreadItem => ({
  type: "system",
  key: "sx",
  entry: entry({ role: "system", kind: "system", text: "short note", ...over }),
});
const isDivider = (html: string) => html.includes('data-kind="system"');
const isNote = (html: string) => html.includes('data-kind="system-note"');
const isBriefing = (html: string) => html.includes('data-kind="briefing"');

for (const density of ["full", "compact"] as const) {

  // 1. Permission entries render ThreadPermission, never the divider.
  const perm = render(
    sys({ text: "Permission requested (perm-7): ls", payload: { source: "permission" } }),
    density,
  );
  ok(perm.includes('data-permission-thread="perm-7"'), `${density}: permission renders ThreadPermission`);
  ok(!isDivider(perm), `${density}: permission is not the divider`);
  // CAD-1306: the message is built from the daemon's own format string, read from source.
  const real = render(
    sys({ text: daemonPermissionMessage(DAEMON_ID), payload: { source: "permission" } }),
    density,
  );
  ok(real.includes(`data-permission-thread="${DAEMON_ID}"`), `${density}: the daemon's real permission message becomes the card`);
  // Even a long multi-line permission text takes the permission route.
  const permLong = render(
    sys({ text: `Permission requested (perm-8)\n${"x".repeat(300)}`, payload: { source: "permission" } }),
    density,
  );
  ok(permLong.includes('data-permission-thread="perm-8"'), `${density}: long permission still ThreadPermission`);
  ok(!isNote(permLong), `${density}: long permission is not a SystemNote`);

  // 2. Collapsed SystemNote vs divider.
  const bySource = render(sys({ payload: { source: "bootstrap" } }), density);
  ok(isBriefing(bySource) && bySource.includes("Session briefing"), `${density}: bootstrap source is a briefing`);
  ok(bySource.includes('aria-expanded="false"') && !bySource.includes("data-open"), `${density}: briefing closed`);
  ok(!isDivider(bySource), `${density}: briefing is not the divider`);
  const byMessage = render(sys({ message: "bootstrap-master" }), density);
  ok(isBriefing(byMessage) && byMessage.includes('aria-expanded="false"'), `${density}: bootstrap-master message is a briefing`);
  const multi = render(sys({ text: "line one\nline two" }), density);
  ok(isNote(multi) && multi.includes("Details"), `${density}: newline is a SystemNote`);
  ok(multi.includes('aria-expanded="false"') && !multi.includes("data-open"), `${density}: note closed`);
  ok(!isDivider(multi), `${density}: newline is not the divider`);
  const long = render(sys({ text: "a".repeat(241) }), density);
  ok(isNote(long), `${density}: 241 chars is a SystemNote`);
  const edge = render(sys({ text: "a".repeat(240) }), density);
  ok(isDivider(edge) && !isNote(edge), `${density}: 240 chars stays a divider`);
  const short = render(sys({ text: "just a line" }), density);
  ok(isDivider(short) && short.includes("just a line"), `${density}: short line is the divider`);
  ok(!isNote(short) && !isBriefing(short), `${density}: short line is not collapsed`);
  const from = render(sys({ text: "joined", payload: { from: "alice" } }), density);
  ok(from.includes('text-center">alice: joined</span>'), `${density}: payload.from prefix`);
  ok(short.includes('text-center">just a line</span>'), `${density}: no prefix without payload.from`);

  // 3. Ref chips.
  const withRefs = render(
    {
      type: "operator",
      key: "or",
      entry: entry({
        role: "operator",
        kind: "operator_message",
        text: "see",
        payload: { refs: [{ kind: "issue", id: "CAD-1" }, { kind: "agent", id: "w1" }] },
      }),
    },
    density,
  );
  ok((withRefs.match(/class="refchip/g) ?? []).length === 2, `${density}: one chip per ref`);
  const noRefs = render(items.operator, density);
  ok(!noRefs.includes("refchip") && !noRefs.includes("refsrow"), `${density}: operator without refs has no chips`);
  const pendingRefs = render(
    {
      type: "pending",
      key: "pr",
      pending: { message: "m2", text: "go", state: "sent", at: 1, refs: [{ kind: "issue", id: "CAD-9" }] },
    },
    density,
  );
  ok((pendingRefs.match(/class="refchip/g) ?? []).length === 1, `${density}: pending refs render`);
  ok(!render(items.pending, density).includes("refchip"), `${density}: pending without refs has no chips`);
}

// CAD-1419: a failed turn renders its reason, not an empty Assistant bubble.
// The error string is the daemon's real payload.error for a 503 billing
// refusal, as the live thread API returned it (status failed, empty text).
{
  const billingError =
    '503: {"message":"This company has no billing account yet; its owner sets one up.","type":"server_error","code":"billing_unavailable"}';
  const failed = render(
    {
      type: "answer",
      key: "tf",
      entry: entry({ kind: "turn_result", role: "assistant", text: "", payload: { status: "failed", error: billingError } }),
    },
    "full",
  );
  ok(failed.includes('data-kind="turn-failure"') && failed.includes('role="alert"'), "failed turn: alert row");
  ok(failed.includes("billing is not set up") && failed.includes("owner needs to set up billing"), "failed turn: billing reason");
  ok(!failed.includes("data-kind=\"answer\""), "failed turn: no empty answer body");
  ok(!failed.includes("Retry"), "failed turn: no retry on an executed turn");
}

// The worker-transcript turn (Home): one quiet head, one folded trace, one
// Markdown answer, then the artifact cards. Grouping is a RENDER decision —
// the flat items `threadItems` returns are unchanged.
{
  const at = (seq: number) => `2026-10-02T10:00:${String(seq).padStart(2, "0")}Z`;
  const agent = (
    seq: number,
    kind: string,
    text: string,
    payload: Record<string, unknown> | null = null,
  ): ThreadEntry => ({ seq, role: "agent", kind, text, payload, message: "m1", created: at(seq) });
  const state = (entries: ThreadEntry[]): ThreadState => ({ exists: true, entries, pending: [] });
  const count = (html: string, needle: string) => html.split(needle).length - 1;
  const renderTurn = (items: ThreadItem[], running = false, allowLegacy = false) =>
    renderToStaticMarkup(
      createElement(ThreadTurn, { items, running, allowLegacy, onOpenIssue: noop }),
    );

  const completeItems = threadItems(
    state([
      agent(1, "thinking", "Read the board, then the pending queue."),
      agent(2, "assistant_text", "Board read; one pending action."),
      agent(3, "tool_call", "Bash: cadence board read", { tool_use_id: "t1" }),
      agent(4, "tool_result", "2 issues", { tool_use_id: "t1" }),
      agent(5, "turn_result", "**One** action waits.\n\n| id | title |\n|---|---|\n| PILOT-1 | smoke |"),
      agent(6, "artifact", "", { id: "art-a", version: 1, kind: "csv", title: "Board snapshot", bytes: 4200 }),
    ]),
  );
  const complete = renderTurn(completeItems);
  ok(count(complete, 'data-kind="turn"') === 1, "turn: exactly one turn");
  ok(complete.includes('data-turn-state="complete"'), "turn: completed state");
  ok(count(complete, 'class="turn-head"') === 1, "turn: one head");
  ok(complete.includes(">Assistant<"), "turn: head names the assistant");
  ok(complete.includes("turn-time"), "turn: head carries the time");
  ok(!complete.includes("GLM") && !complete.includes("Working"), "turn: no model and no status chip in the head");
  ok(count(complete, 'data-kind="turn-trace"') === 1, "turn: one trace disclosure");
  ok(complete.includes('aria-expanded="false"'), "turn: trace starts collapsed");
  ok(complete.includes('inert=""') && complete.includes('aria-hidden="true"'), "turn: collapsed trace is inert");
  ok(complete.includes("Worked for 4s"), "turn: the trace measures the turn");
  ok(complete.includes(">Reasoning<"), "turn: opening reasoning stays in the trace");
  ok(complete.includes('data-kind="commentary"') && complete.includes("Board read; one pending action."), "turn: commentary renders inline chronologically (Option A)");
  ok(complete.indexOf('data-kind="commentary"') < complete.indexOf('data-kind="turn-trace"'), "turn: pre-tool commentary precedes its tool trace");
  ok(!complete.includes(">Worker note<"), "turn: non-secret commentary is not duplicated inside trace");
  ok(count(complete, 'data-kind="tools"') === 0, "turn: the tool run adds no second disclosure");
  ok(count(complete, "step-row") >= 1 && complete.indexOf("step-row") > complete.indexOf("turn-trace"), "turn: tool rows list flat inside the trace");
  // The answer: Markdown through Md, not the raw text.
  ok(count(complete, 'data-kind="answer"') === 1, "turn: one answer surface");
  ok(complete.includes("<strong>One</strong>"), "turn: answer Markdown bold");
  ok(!complete.includes("answer-kicker"), "turn: no redundant Answer kicker bar");
  ok(complete.includes("turn-copy") && complete.includes(">Copy<"), "turn: Copy stays in the head");
  {
    const answerAt = complete.indexOf('data-kind="answer"');
    ok(answerAt >= 0 && complete.indexOf("turn-copy") < answerAt, "turn: Copy is in the head, not on the answer");
    ok(!complete.slice(answerAt).includes("turn-copy"), "turn: the answer bubble has no Copy control");
  }
  ok(complete.includes(">Worked for 4s<") && !renderTurn(completeItems).includes(">Finished<"), "turn: a timed finish keeps its elapsed title");
  ok(count(complete, "answer-copy") === 0, "turn: no Answer kicker copy");
  ok(complete.includes("<table>") && complete.includes(">PILOT-1<"), "turn: answer Markdown table");
  ok(!complete.includes("| id | title |"), "turn: no literal Markdown pipes");
  // Artifacts come after the answer, still the existing card.
  ok(count(complete, 'data-kind="artifact"') === 1, "turn: the artifact card survives");
  ok(complete.indexOf('data-kind="artifact"') > complete.indexOf('data-kind="answer"'), "turn: artifacts after the answer");
  ok(!renderTurn(completeItems, true).includes('data-kind="typing"'), "turn: a landed answer ends the typing state");

  // Streaming: the collapsed trace and three dots only.
  const runningItems = threadItems(
    state([agent(1, "thinking", "Reading the board."), agent(2, "tool_call", "Bash: cadence board read")]),
  );
  const running = renderTurn(runningItems, true);
  ok(running.includes('data-turn-state="running"'), "streaming: running state");
  ok(running.includes(">Working<"), "streaming: the trace title says it is working");
  ok(running.split("Thinking…").length <= 2, "streaming: Thinking… never appears twice");
  {
    const summaryAt = running.indexOf("turntrace-summary");
    const listAt = running.indexOf("turntrace-list");
    ok(summaryAt >= 0 && listAt > summaryAt, "streaming: the summary sits in the trace head");
    ok(running.slice(summaryAt, listAt).includes("Bash"), "streaming: the summary is the latest step");
    ok(!running.slice(summaryAt, listAt).includes("cadence board read"), "streaming: a tool's arguments stay out of the closed summary");
    ok(!running.slice(summaryAt, listAt).includes("Reading the board"), "streaming: the summary is not the first note");
    const list = running.slice(listAt);
    ok(list.indexOf("Reading the board") < list.indexOf("Bash: cadence board read"), "streaming: chronological trace opens with reasoning then tool call");
  }
  {
    const list = complete.slice(complete.indexOf("turntrace-list"));
    ok(list.indexOf("Read the board, then the pending queue.") >= 0 && list.indexOf("Bash: cadence board read") > list.indexOf("Read the board, then the pending queue."), "trace: opening reasoning precedes the tool call");
  }
  ok(count(running, 'data-kind="typing"') === 0, "streaming with trace suppresses duplicate typing dots (Option A)");
  ok(running.includes('data-kind="turn-trace"') && running.includes('data-running="true"'), "streaming with trace shows live TurnTrace");
  ok(!running.includes('class="workdot live"'), "streaming with trace quiets clock pulse dot (Option A)");
  ok(running.includes("turntrace-live-step") && running.includes("Bash"), "streaming: active step rail names the running tool");
  ok(!running.includes('data-kind="answer"'), "streaming: no answer body");
  ok(!running.toLowerCase().includes("skeleton"), "streaming: no skeleton");
  ok(!running.includes("data-assistant-activity") && !running.includes('class="chip'), "streaming: no status chip");
  const initialTyping = renderTurn([], true);
  ok(initialTyping.includes('data-turn-state="running"') && count(initialTyping, 'data-kind="typing"') === 1, "streaming: initial 0-step turn shows typing bubble immediately");
  ok(count(initialTyping, "<i></i>") === 3, "streaming: 0-step typing bubble shows three dots");
  ok(!initialTyping.includes('data-kind="no-answer"') && !initialTyping.includes('data-kind="turn-trace"'), "streaming: initial 0-step turn has no trace or no-answer line");
  // The collapsed summary names the turn's tools while keeping note text and arguments out.
  const noteAfterTool = renderTurn(
    threadItems(state([
      agent(1, "tool_call", "Bash: cadence board read", { tool_use_id: "t9" }),
      agent(2, "tool_result", "2 issues", { tool_use_id: "t9" }),
      agent(3, "assistant_text", "Checking the ledger next."),
    ])),
    true,
  );
  {
    const summaryAt = noteAfterTool.indexOf("turntrace-summary");
    const listAt = noteAfterTool.indexOf("turntrace-list");
    ok(summaryAt >= 0 && listAt > summaryAt, "newest note: summary sits in the trace head");
    ok(!noteAfterTool.slice(summaryAt, listAt).includes("Checking the ledger next."), "newest note: note text stays out of the closed summary");
    ok(noteAfterTool.slice(summaryAt, listAt).includes("Bash"), "newest note: the summary still names the tool");
    ok(!noteAfterTool.slice(summaryAt, listAt).includes("cadence board read"), "newest note: no tool argument in the closed summary");
    ok(noteAfterTool.indexOf("Checking the ledger next.") > noteAfterTool.indexOf('data-kind="turn-trace"'), "newest note: inline commentary appears chronologically after its preceding tool trace");
  }

  // Concurrent tool calls in one round show all non-secret running steps on the live rail.
  {
    const parallelRunning = renderTurn(
      threadItems(
        state([
          agent(1, "tool_call", 'find_tools {"query":"billing"}', { tool_use_id: "p1" }),
          agent(2, "tool_call", "Bash: cadence board read", { tool_use_id: "p2" }),
        ]),
      ),
      true,
    );
    ok(parallelRunning.includes('data-parallel="2"'), "concurrent tools: live rail marks parallel count");
    ok(parallelRunning.includes("2 parallel"), "concurrent tools: live rail shows 2 parallel badge");
    ok(parallelRunning.includes("cadence board read") && parallelRunning.includes("billing"), "concurrent tools: live rail lists both running tools");

    // Partial completion inside an active parallel round keeps done siblings pinned in place.
    const partialParallel = renderTurn(
      threadItems(
        state([
          agent(1, "tool_call", 'crm:invoices_list {"bucket":">30d"}', { tool_use_id: "pp1" }),
          agent(2, "tool_call", 'mail:list_threads {"query":"billing"}', { tool_use_id: "pp2" }),
          agent(3, "tool_result", '{"ok":true}', { tool_use_id: "pp1" }),
        ]),
      ),
      true,
    );
    ok(partialParallel.includes('data-parallel="2"'), "partial parallel round: preserves parallel slot count");
    ok(partialParallel.includes("1/2 running · parallel"), "partial parallel round: shows open/total badge");
    ok(
      partialParallel.includes('data-step-status="done"') &&
        partialParallel.includes("Invoices list · crm") &&
        partialParallel.includes("2s"),
      "partial parallel round: keeps completed sibling row visible with duration",
    );
    ok(
      partialParallel.includes('data-step-status="running"') && partialParallel.includes("List threads · mail"),
      "partial parallel round: keeps open sibling running in place",
    );

    // Sequential follow-up call after a finished step starts a fresh wave (no parallel badge or prior row).
    const sequentialSecond = renderTurn(
      threadItems(
        state([
          agent(1, "tool_call", 'crm:invoices_list {"bucket":">30d"}', { tool_use_id: "seq1", created_at: "2026-04-12T10:00:00.000Z" }),
          agent(2, "tool_result", '{"ok":true}', { tool_use_id: "seq1", created_at: "2026-04-12T10:00:00.500Z" }),
          agent(3, "tool_call", 'mail:list_threads {"query":"billing"}', { tool_use_id: "seq2", created_at: "2026-04-12T10:00:00.600Z" }),
        ]),
      ),
      true,
    );
    ok(!sequentialSecond.includes("data-parallel"), "sequential step: never renders parallel badge");
    ok(
      sequentialSecond.includes("List threads · mail · billing…") && !sequentialSecond.includes("Invoices list · crm"),
      "sequential step: shows only the active call on the live rail",
    );
  }

  // CAD-2013: the chip shows a friendly label, and the raw id stays in its tooltip.
  {
    const MasterChips = require("../src/features/home/MasterChips").default;
    const chip = renderToStaticMarkup(
      createElement(MasterChips, { master: { model: "live/model-2", model_label: "Live Model 2", live: true }, readOnly: false }),
    );
    ok(chip.includes(">Live Model 2") || chip.includes("Live Model 2<"), "chip: the label is what it shows");
    ok(chip.includes('title="live/model-2 '), "chip: the raw id stays in the tooltip when the session sends a label");
  }

  // CAD-2013: what the closed summary may never show, and which title a turn earns.
  {
    const closed = (html: string) => html.slice(html.indexOf("turntrace-summary"), html.indexOf("turntrace-list"));
    const ended = (...rows: ThreadEntry[]) => threadItems(state([...rows, agent(90, "turn_result", "Done.")]));
    const noted = closed(renderTurn(ended(agent(1, "tool_call", "Bash: ls"), agent(2, "assistant_text", "The password in the file is hunter2"))));
    ok(!noted.includes("hunter2"), "summary: a note's text never reaches it");
    const paged = renderTurn(ended(agent(1, "tool_result", "Found API KEY in /home/u/.env line 3")));
    ok(!paged.slice(paged.indexOf("turntrace-title"), paged.indexOf("turntrace-list")).includes("API KEY"), "summary: a result whose call was paged out never reaches it");
    const pagedRunning = renderTurn(threadItems(state([agent(1, "tool_result", "Found API KEY in /home/u/.env")])), true);
    ok(!pagedRunning.includes("Running found"), "typing row: tool output is not a tool name");
    const noSeparator = closed(renderTurn(ended(agent(1, "tool_call", "cat /home/u/.ssh/id_rsa --token=abc123"))));
    ok(noSeparator.includes("Cat") && !noSeparator.includes("id_rsa") && !noSeparator.includes("abc123"), "summary: only the tool's own word, with no separator to cut at");
    const severalAll = renderTurn(ended(
      agent(1, "tool_call", "a_one: x"), agent(2, "tool_call", "b_two: y"), agent(3, "tool_call", "c_three: z"), agent(4, "tool_call", "d_four: w"), agent(5, "tool_call", "d_four: v"),
    ));
    const several = closed(severalAll);
    ok(several.includes("B two, C three, and D four") && !several.includes("A one"), "summary: up to three most recent distinct tools in natural-English order");
    const splitRounds = renderTurn(ended(
      agent(1, "tool_call", "a_one: x"), agent(2, "assistant_text", "note"), agent(3, "tool_call", "b_two: y"), agent(4, "tool_call", "c_three: z"),
    ));
    ok(splitRounds.includes("A one") && splitRounds.includes("B two and C three") && splitRounds.includes('data-kind="commentary"'), "timeline: split rounds summarize each trace around inline commentary");
    const notesOnly = renderTurn(threadItems(state([agent(1, "assistant_text", "Only a note"), agent(90, "turn_result", "Done.")])));
    ok(!notesOnly.includes("turntrace-summary"), "summary: a trace of notes alone has none");
    ok(renderTurn(threadItems(state([agent(1, "tool_call", "Bash: ls"), agent(90, "turn_result", "Done.")]))).includes(">Finished<"), "title: an untimed turn with an answer finished");
    ok(!renderTurn(threadItems(state([agent(1, "tool_call", "Bash: ls")]))).includes(">Finished<"), "title: a segment with no answer never claims to have finished");
    ok(renderTurn(threadItems(state([agent(1, "tool_call", "Bash: ls"), { ...agent(90, "turn_result", ""), payload: { status: "failed", error: "x" } }]))).includes(">Stopped<"), "title: a failed turn stopped");
  }

  // A transcript from before `turn_result`: the last worker note reads as the
  // reply, with the quiet earlier-transcript marker.
  const legacy = renderTurn(
    threadItems(state([agent(1, "assistant_text", "An older reply.")])),
    false,
    true,
  );
  ok(legacy.includes('data-kind="answer"') && legacy.includes("An older reply."), "legacy: the last note is the answer");
  ok(legacy.includes('data-earlier="true"') && legacy.includes("Earlier transcript"), "legacy: marked as earlier transcript");
  ok(!legacy.includes(">Worker note<"), "legacy: the reply is not repeated inside the trace");

  // A current transcript's last note is not an answer merely because it is
  // last: Home enables legacy promotion only when the whole thread has no
  // turn_result.
  const errorNote = renderTurn(
    threadItems(state([agent(1, "assistant_text", "Provider error")])),
  );
  ok(!errorNote.includes('data-kind="answer"'), "current note: no legacy answer");
  ok(!errorNote.includes('data-kind="no-answer"'), "current note: no empty-answer line");

  // A tool-turn note is not a reply: it stays in the trace. A finished
  // turn with no answer does not invent one, and it does not say so.
  const toolTurn = renderTurn(
    threadItems(
      state([
        agent(1, "assistant_text", "Checking the board."),
        agent(2, "tool_call", "Bash: cadence board read"),
      ]),
    ),
  );
  ok(!toolTurn.includes('data-kind="answer"'), "tool turn: no invented answer");
  ok(!toolTurn.includes('data-kind="no-answer"'), "tool turn: no empty-answer line");
  ok(toolTurn.includes("Checking the board."), "tool turn: the note stays in the trace");
  const toolsOnly = renderTurn(threadItems(state([agent(1, "tool_call", "Bash: cadence board read")])));
  ok(!toolsOnly.includes('data-kind="no-answer"'), "tools only: no empty-answer line");
  const emptyAnswer = renderTurn(threadItems(state([agent(1, "turn_result", "   ")])));
  ok(!emptyAnswer.includes('data-kind="no-answer"'), "empty answer: no empty-answer line");
  ok(!emptyAnswer.includes('data-kind="answer"'), "empty answer: no empty surface");

  // A failed turn keeps its reason and no empty answer body.
  const failure =
    '503: {"message":"This company has no billing account yet; its owner sets one up.","type":"server_error","code":"billing_unavailable"}';
  const failed = renderTurn(
    threadItems(state([agent(1, "turn_result", "", { status: "failed", error: failure })])),
  );
  ok(failed.includes('data-kind="turn-failure"') && failed.includes('role="alert"'), "failed turn: alert row");
  ok(failed.includes("billing is not set up"), "failed turn: billing reason");
  ok(!failed.includes('data-kind="answer"'), "failed turn: no empty answer body");

  // Reconnecting: one quiet notice with Retry — never a stale card or label.
  const banner = renderToStaticMarkup(createElement(StreamBanner, { onRetry: noop }));
  ok(count(banner, 'data-kind="stale"') === 1, "reconnect: one notice");
  ok(banner.includes('role="status"') && banner.includes("banner-spinner"), "reconnect: a status line with a spinner");
  ok(banner.includes("Reconnecting — showing the last saved turn") && banner.includes("Retry"), "reconnect: copy and Retry");
  ok(!banner.includes("border ") && !banner.includes("bg-warn"), "reconnect: no stale card styling");

  // CAD-3041: consecutive folding, lazy per-step detail drawer, failed auto-open,
  // and streaming render-isolation (only the writing phase change repaints the trace).
  {
    const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
    const React = require("react") as typeof import("react");
    const { Window } = require("happy-dom");
    const { setConversationPreview } = require("../src/features/app-shell/chat/conversationPreview") as typeof import("../src/features/app-shell/chat/conversationPreview");

    const win = new Window({ url: "https://example.test/" });
    const prevWin = (globalThis as any).window;
    const prevDoc = (globalThis as any).document;
    const prevAct = (globalThis as any).IS_REACT_ACT_ENVIRONMENT;
    const prevRaf = (globalThis as any).requestAnimationFrame;
    const prevCancelRaf = (globalThis as any).cancelAnimationFrame;
    const rafQueue: FrameRequestCallback[] = [];
    let rafTime = 0;
    const stubRaf = (cb: FrameRequestCallback) => {
      rafQueue.push(cb);
      return rafQueue.length;
    };
    const stubCancelRaf = () => undefined;
    const flushRaf = async () => {
      for (let i = 0; i < 64 && rafQueue.length > 0; i += 1) {
        await React.act(async () => {
          const batch = rafQueue.splice(0, rafQueue.length);
          rafTime += 64;
          for (const cb of batch) cb(rafTime);
        });
      }
    };
    (globalThis as any).window = win;
    (globalThis as any).document = win.document;
    (globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
    (globalThis as any).requestAnimationFrame = stubRaf;
    (globalThis as any).cancelAnimationFrame = stubCancelRaf;

    const host = win.document.createElement("div");
    win.document.body.append(host);
    const root = createRoot(host);

    const runInteractive = async () => {
      // 1. Consecutive find_tools folding + lazy detail drawer + failed auto-open
      const sampleItems = threadItems(
        state([
          agent(1, "tool_call", 'find_tools {"query":"reminder"}', { tool_use_id: "f1" }),
          agent(2, "tool_result", '["cadence:reminder_propose"]', { tool_use_id: "f1" }),
          agent(3, "tool_call", 'find_tools {"id":"cadence:reminder_propose"}', { tool_use_id: "f2" }),
          agent(4, "tool_result", '{"ok":true}', { tool_use_id: "f2" }),
          agent(5, "tool_call", 'use_tool {"id":"cadence:reminder_propose","args":{"when":{"issueId":"DEMOQA-6","kind":"ticket_status","toStatus":"review"},"text":"CHECK"}}', { tool_use_id: "u1" }),
          agent(6, "tool_result", '{"id":"rem-1"}', { tool_use_id: "u1" }),
          agent(7, "turn_result", "Staged reminder."),
        ]),
      );

      await React.act(async () => {
        root.render(createElement(ThreadTurn, { items: sampleItems, onOpenIssue: noop }));
      });

      const traceBtn = host.querySelector(".turntrace-head") as HTMLButtonElement | null;
      ok(traceBtn !== null && traceBtn.getAttribute("aria-expanded") === "false", "cad3041: trace starts collapsed");
      ok(host.querySelector(".step-detail") === null, "cad3041: detail drawer is lazy-mounted (absent while closed)");
      ok((host.textContent ?? "").includes("Looked up 2 tools and Set a reminder"), "cad3041: natural-English summary folds find_tools + unwrapped use_tool");

      // Expand trace, expand group, open step detail drawer, toggle Raw JSON
      await React.act(async () => { traceBtn!.click(); });
      ok(traceBtn!.getAttribute("aria-expanded") === "true", "cad3041: trace expands on click");
      const groupBtn = host.querySelector(".step-group-btn") as HTMLButtonElement | null;
      ok(groupBtn !== null && groupBtn.getAttribute("aria-expanded") === "false", "cad3041: group starts collapsed");
      await React.act(async () => { groupBtn!.click(); });
      ok(host.querySelectorAll(".step-sublist .step-row-btn").length === 2, "cad3041: expanding group reveals both find_tools steps");

      const rowBtns = Array.from(host.querySelectorAll(".step-row-btn")) as HTMLButtonElement[];
      const proposeBtn = rowBtns.find((b) => (b.textContent ?? "").includes("Set a reminder"));
      ok(proposeBtn !== undefined, "cad3041: unwrapped step button exists");
      await React.act(async () => { proposeBtn!.click(); });
      const detail = host.querySelector(".step-detail");
      ok(detail !== null && (detail.textContent ?? "").includes("cadence:reminder_propose"), "cad3041: clicking row mounts formatted detail drawer");
      const rawSeg = detail!.querySelectorAll(".step-seg-btn")[1] as HTMLButtonElement | undefined;
      ok(rawSeg !== undefined, "cad3041: Formatted / Raw JSON toggle exists");
      await React.act(async () => { rawSeg!.click(); });
      ok((detail!.textContent ?? "").includes('"toStatus": "review"'), "cad3041: Raw JSON toggle reveals pretty JSON");

      // 2. Failed turn auto-opens
      const failItems = threadItems(
        state([
          agent(1, "tool_call", 'run_js {"code":"return 1"}', { tool_use_id: "j1" }),
          agent(2, "tool_result", "<harness>\n[error] boom\n</harness>", { tool_use_id: "j1", is_error: true }),
          agent(3, "turn_result", "", { status: "failed", error: "boom" }),
        ]),
      );
      await React.act(async () => {
        root.render(createElement(ThreadTurn, { items: failItems, onOpenIssue: noop }));
      });
      ok(host.querySelector('[data-kind="turn-trace"]')?.getAttribute("data-open") === "true", "cad3041: failed turn auto-opens trace");

      // Recovered single-step error on an otherwise completed turn stays collapsed with a warn badge.
      await React.act(async () => {
        root.render(null);
      });
      const recoveredItems = threadItems(
        state([
          agent(1, "tool_call", 'crm:invoices_list {"bucket":">30d"}', { tool_use_id: "rec-1" }),
          agent(2, "tool_result", "Transient error", { tool_use_id: "rec-1", is_error: true }),
          agent(3, "turn_result", "Recovered after retry.", { status: "completed" }),
        ]),
      );
      await React.act(async () => {
        root.render(createElement(ThreadTurn, { items: recoveredItems, onOpenIssue: noop }));
      });
      const recoveredTrace = host.querySelector('[data-kind="turn-trace"]');
      ok(recoveredTrace?.getAttribute("data-open") === null, "recovered turn keeps trace collapsed by default");
      ok(
        recoveredTrace?.querySelector('[data-warn="true"]')?.textContent?.includes("1 error") ?? false,
        "recovered turn shows error count badge",
      );

      // 3. Guard 10 secret redaction (no Show raw calls toggle, StepDetailDrawer, and live runningTool)
      const secretCall = 'app_call {"app":"payments","op":"transfer.init","confirm_token":"SECRET-CONFIRM-999","request_id":"SECRET-REQ-888"}';
      const secretRes = '{"request_id":"SECRET-REQ-888","status":"ok"}';
      const secretItems = threadItems(
        state([
          { ...agent(1, "tool_call", secretCall, { tool_use_id: "sec1" }), created: "2026-10-02T10:00:00.000Z" },
          { ...agent(2, "tool_result", secretRes, { tool_use_id: "sec1" }), created: "2026-10-02T10:00:02.300Z" },
          agent(3, "turn_result", "Done."),
        ]),
      );
      await React.act(async () => {
        root.render(createElement(ThreadTurn, { items: secretItems, onOpenIssue: noop }));
      });
      const secTraceBtn = host.querySelector(".turntrace-head") as HTMLButtonElement;
      await React.act(async () => { secTraceBtn.click(); });
      ok(!host.innerHTML.includes("SECRET-CONFIRM-999") && !host.innerHTML.includes("SECRET-REQ-888"), "cad3041: secret tokens absent from row HTML and title attributes");
      ok(host.querySelector(".turntrace-raw") === null, "cad3045: redundant Show raw calls toggle is absent");
      ok((host.querySelector(".step-dur")?.textContent ?? "").trim() === "2.3s", "cad3045: slow step (>=1s) shows muted duration on row");
      const secRowBtn = host.querySelector(".step-row-btn") as HTMLButtonElement;
      await React.act(async () => { secRowBtn.click(); });
      const secDetail = host.querySelector(".step-detail");
      ok(
        secDetail !== null &&
          (secDetail.querySelector(".step-detail-title")?.textContent ?? "").includes("2.3s") &&
          (secDetail.textContent ?? "").includes("Details withheld — it contained a request token.") &&
          secDetail.querySelectorAll(".step-seg-btn, .step-copy-btn").length === 0 &&
          !host.innerHTML.includes("SECRET-CONFIRM-999") &&
          !host.innerHTML.includes("SECRET-REQ-888"),
        "cad3041/cad3045: secret detail drawer redacts call/result, hides Raw/Copy buttons, and shows duration in title",
      );
      const fastItems = threadItems(
        state([
          { ...agent(1, "tool_call", 'find_tools {"query":"reminder"}', { tool_use_id: "f-fast" }), created: "2026-10-02T10:00:00.000Z" },
          { ...agent(2, "tool_result", '["cadence:reminder_propose"]', { tool_use_id: "f-fast" }), created: "2026-10-02T10:00:00.250Z" },
          agent(3, "turn_result", "Done."),
        ]),
      );
      await React.act(async () => { root.render(createElement(ThreadTurn, { items: fastItems, onOpenIssue: noop })); });
      await React.act(async () => { (host.querySelector(".turntrace-head") as HTMLButtonElement).click(); });
      ok(host.querySelector(".step-dur") === null, "cad3045: fast step (<1s) omits row duration badge");
      await React.act(async () => { (host.querySelector(".step-row-btn") as HTMLButtonElement).click(); });
      ok((host.querySelector(".step-detail-title")?.textContent ?? "").includes("0.3s"), "cad3045: fast step shows exact duration inside opened drawer header");
      const liveSecretItems = threadItems(state([agent(1, "tool_call", secretCall, { tool_use_id: "sec-live" })]));
      await React.act(async () => {
        root.render(createElement(ThreadTurn, { items: liveSecretItems, running: true, onOpenIssue: noop }));
      });
      ok(!host.innerHTML.includes("transfer.init") && !host.innerHTML.includes("SECRET-CONFIRM-999"), "cad3041: live runningTool omits secret call arguments");

      // 4. Streaming render isolation: deterministic RAF flush + direct TurnTrace render-count proof
      const streamItems = threadItems(
        state([
          agent(1, "tool_call", 'run_js {"code":"return 42"}', { tool_use_id: "s1" }),
          agent(2, "tool_result", '{"ok":true,"value":42}', { tool_use_id: "s1" }),
        ]),
      );
      let traceRenders = 0;
      const onTraceRender = () => {
        traceRenders += 1;
      };
      const renderObservedTurn = async (items: ThreadItem[], after?: React.ReactNode) => {
        await React.act(async () => {
          root.render(
            createElement(
              TraceRenderObserverContext.Provider,
              { value: onTraceRender },
              createElement(ThreadTurn, { items, running: true, previewConversation: "conv-stream-iso", after, onOpenIssue: noop }),
            ),
          );
        });
      };
      await renderObservedTurn(streamItems);
      ok(traceRenders === 1, `cad3041: TurnTrace renders once on initial mount (got ${traceRenders})`);
      // ThreadTurn derives TurnTrace.writing from useHasConversationPreview,
      // not the preview text. Only the false → true transition can repaint it.
      ok(!host.querySelector('[data-kind="turn-trace"]')?.hasAttribute("data-writing"), "trace does not start in the writing phase");
      setConversationPreview("conv-stream-iso", "Hello");
      await flushRaf();
      ok((host.querySelector('[data-kind="preview"]')?.textContent ?? "").includes("Hello"), "cad3041: live preview paints first token");
      ok(host.querySelector('[data-kind="typing"]') === null, "cad3041: typing dots hide once preview streams and no tool is running");
      ok(host.querySelector('[data-kind="turn-trace"]')?.getAttribute("data-writing") === "true", "first preview switches the trace from working to writing");
      ok(traceRenders === 2, `first preview repaints the writing state exactly once (got ${traceRenders})`);
      setConversationPreview("conv-stream-iso", "Hello world, streaming tokens!");
      await flushRaf();
      ok(traceRenders === 2, `first text-only delta leaves the trace untouched (got ${traceRenders})`);
      setConversationPreview("conv-stream-iso", "Hello world, streaming tokens! More text here.");
      await flushRaf();
      ok((host.querySelector('[data-kind="preview"]')?.textContent ?? "").includes("More text here."), "cad3041: live preview updates with streamed bursts");
      ok(traceRenders === 2, `cad3041: preview token bursts do not re-render TurnTrace (got ${traceRenders})`);
      await renderObservedTurn(streamItems, createElement("span", null, "parent-rerender"));
      ok(traceRenders === 2, `cad3041: React.memo keeps TurnTrace bailed out when parent re-renders (got ${traceRenders})`);
      const moreStreamItems = threadItems(
        state([
          agent(1, "tool_call", 'run_js {"code":"return 42"}', { tool_use_id: "s1" }),
          agent(2, "tool_result", '{"ok":true,"value":42}', { tool_use_id: "s1" }),
          agent(3, "tool_call", 'decide {"options":["ship","wait"]}', { tool_use_id: "s2" }),
        ]),
      );
      await renderObservedTurn(moreStreamItems);
      ok(traceRenders === 3, `cad3041: TurnTrace re-renders when trace items change (got ${traceRenders})`);
      setConversationPreview("conv-stream-iso", null);
      await React.act(async () => { root.unmount(); });
    };

    runInteractive()
      .then(() => {
        console.log("threadView: ok");
      })
      .catch((err) => {
        console.error(err);
        process.exitCode = 1;
      })
      .finally(() => {
        (globalThis as any).window = prevWin;
        (globalThis as any).document = prevDoc;
        (globalThis as any).IS_REACT_ACT_ENVIRONMENT = prevAct;
        (globalThis as any).requestAnimationFrame = prevRaf;
        (globalThis as any).cancelAnimationFrame = prevCancelRaf;
      });
  }
}
