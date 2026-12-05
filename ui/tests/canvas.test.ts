import {
  drawerLayout,
  canvasSnapshot,
  clampWidth,
  closeDrawer,
  defaultWidth,
  defaultWidthFor,
  closeTab,
  feedCanvas,
  openArtifact,
  resetCanvas,
  selectVersion,
  type FeedCard,
} from "../src/features/canvas/canvasStore";
import { feedParts, topSeq } from "../src/features/canvas/feed";
import { parseCsv } from "../src/features/canvas/csv";
import { askBody, askLabel, makeAskRef } from "../src/features/canvas/askRefs";
import { isArtifactPutCall, planRef, threadItems, threadRuns, toolSteps, type ThreadEntry, type ThreadState } from "../src/features/home/thread";

function equal(actual: unknown, expected: unknown, what: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`${what}: expected ${e}, got ${a}`);
}

const card = (id: string, version: number, turn: string, over: Partial<FeedCard> = {}): FeedCard => ({
  key: `${id}@${version}`,
  ref: { id, version, kind: "html", title: id, bytes: 10 },
  live: true,
  operatorTurn: true,
  turn,
  ...over,
});
const feed = (cards: FeedCard[], turn: string | null = "m1", conversation = "c1") =>
  feedCanvas({ conversation, surface: "home", composerKey: "home", cards, working: null, turn });

// The first live artifact of an operator-started turn opens the drawer; a
// later version of it switches the frame without reopening anything.
resetCanvas();
feed([card("art-a", 1, "m1")]);
equal([canvasSnapshot().open, canvasSnapshot().active], [true, "art-a"], "first artifact opens");
feed([card("art-a", 1, "m1"), card("art-a", 2, "m1")]);
equal(canvasSnapshot().tabs[0].selected, 2, "v2 followed");
equal(Object.keys(canvasSnapshot().tabs[0].versions), ["1", "2"], "versions recorded");
selectVersion("art-a", 1);
feed([card("art-a", 1, "m1"), card("art-a", 2, "m1"), card("art-a", 3, "m1")]);
equal([canvasSnapshot().tabs[0].selected, canvasSnapshot().tabs[0].latest], [1, 3], "an older pick is kept");

// Tab rule: history and peer cards never become tabs; a card click adds one.
resetCanvas();
feed([card("art-h1", 1, "m0", { live: false }), card("art-h2", 1, "m0", { live: false }), card("art-h3", 1, "m0", { live: false })]);
equal(canvasSnapshot().tabs.length, 0, "history adds no tabs");
openArtifact({ id: "art-h2", version: 1, kind: "html", title: "h2", bytes: 1 });
equal(canvasSnapshot().tabs.map((t) => t.id), ["art-h2"], "a card click adds exactly that tab");

// A drawer the operator closed stays closed for the turn, even for a new artifact.
resetCanvas();
feed([card("art-old", 1, "m0", { live: false })], "m1");
openArtifact({ id: "art-old", version: 1, kind: "html", title: "old", bytes: 1 });
closeDrawer();
feed([card("art-old", 1, "m0", { live: false }), card("art-a", 1, "m1")]);
equal(canvasSnapshot().open, false, "closed for this turn");
equal(canvasSnapshot().tabs.length, 1, "no extra tab while closed");
// ...but the next turn opens again.
feed([card("art-old", 1, "m0", { live: false }), card("art-a", 1, "m1"), card("art-b", 1, "m2")], "m2");
equal([canvasSnapshot().open, canvasSnapshot().active], [true, "art-b"], "next turn opens");

// History and turns the operator did not start show a card only.
resetCanvas();
feed([card("art-h", 1, "m0", { live: false })]);
equal(canvasSnapshot().open, false, "history never opens");
feed([card("art-h", 1, "m0", { live: false }), card("art-p", 1, "m9", { operatorTurn: false })]);
equal(canvasSnapshot().open, false, "a peer's artifact never opens");
openArtifact({ id: "art-p", version: 1, kind: "html", title: "p", bytes: 1 });
equal([canvasSnapshot().open, canvasSnapshot().active], [true, "art-p"], "the card opens it");

// Tabs: reopening focuses, closing the active selects a neighbour, the last collapses.
openArtifact({ id: "art-h", version: 1, kind: "html", title: "h", bytes: 1 });
equal(canvasSnapshot().tabs.length, 2, "no duplicate tab");
closeTab("art-h");
equal(canvasSnapshot().active, "art-p", "neighbour selected");
closeTab("art-p");
equal([canvasSnapshot().open, canvasSnapshot().tabs.length], [false, 0], "last tab collapses");

// A conversation switch closes the drawer and forgets the tabs.
resetCanvas();
feed([card("art-a", 1, "m1")]);
feed([], "m1", "c2");
equal([canvasSnapshot().open, canvasSnapshot().tabs.length], [false, 0], "switch resets");

// Geometry: the chat keeps its room on each surface; cover never lies over it.
equal(drawerLayout(1440, 480, "home", null), { mode: "push", width: 480 }, "home pushes at desktop");
equal(drawerLayout(1440, 480, "app", { left: 208, right: 1100 }), { mode: "cover", width: 480, right: 340 }, "app canvas ends before the right assistant");
equal(drawerLayout(900, 480, "home", null), { mode: "push", width: 480 }, "home still pushes at 900 (chat keeps 420)");
equal(drawerLayout(900, 480, "app", null), { mode: "sheet", width: 900 }, "a narrow app canvas uses a sheet");
equal(drawerLayout(768, 480, "app", null), { mode: "sheet", width: 768 }, "tablet app chat remains reachable through the sheet back control");
equal(drawerLayout(639, 480, "app", null).mode, "sheet", "a phone gets the sheet");
equal(drawerLayout(660, 480, "app", null).mode, "sheet", "a narrow app does not force three columns");
equal(drawerLayout(1100, 660, "app", { left: 208, right: 760 }), { mode: "cover", width: 552, right: 340 }, "app canvas width is bounded by the workspace");
equal(drawerLayout(1100, 660, "home", null), { mode: "cover", width: 544 }, "home cover keeps the chat's first 320px");
equal(drawerLayout(375, 480, "home", null).mode, "sheet", "phone sheet");
// No chat pane in the page (navigated away from the app): never a desktop sheet.
equal(drawerLayout(1280, 480, "app", null), { mode: "cover", width: 480 }, "app, no chat pane, 1280 covers");
equal(drawerLayout(900, 480, "app", null), { mode: "sheet", width: 900 }, "an app canvas remains a sheet at narrow widths");
equal(drawerLayout(1100, 660, "app", null), { mode: "cover", width: 544 }, "app, no chat pane, narrow room covers by the page rule");
// Default widths scale with the viewport, wider for html/csv/pdf, within their clamps.
equal([defaultWidth("md", 1835), defaultWidth("md", 1000), defaultWidth("md", 800)], [760, 480, 480], "default width 45%, 480..760");
equal([defaultWidth("html", 1835), defaultWidth("csv", 1280), defaultWidth("pdf", 900)], [960, 704, 560], "document kinds 55%, 560..960");
// Home expansion covers the chat, beside the board's folded sidebar (the chat keeps a rail inside the canvas); app expansion fills only the workspace.
equal(drawerLayout(1440, 480, "home", null, true), { mode: "cover", width: 1376, full: true }, "home expands over the chat, beside the sidebar rail");
equal(drawerLayout(800, 480, "home", null, true), { mode: "cover", width: 800, full: true }, "without a sidebar the canvas takes the whole window");
equal(drawerLayout(1440, 480, "app", { left: 208, right: 1100 }, true), { mode: "cover", width: 892, right: 340 }, "expanded app canvas leaves the full assistant accessible");
equal(drawerLayout(900, 480, "app", null, true).mode, "sheet", "narrow app expansion retains the sheet");
equal(drawerLayout(500, 480, "home", null, true).mode, "sheet", "a phone is a sheet either way");
const crmCover = drawerLayout(1280, 480, "app", { left: 208, right: 940 });
const crmExpand = drawerLayout(1280, 480, "app", { left: 208, right: 940 }, true);
equal([crmCover.width, crmExpand.width], [480, 732], "app expansion uses remaining workspace without covering chat");
// A document kind keeps its 560px floor at 900; the cap follows the floor.
equal([defaultWidthFor("csv", 900), defaultWidthFor("md", 900), defaultWidthFor("html", 1280)], [560, 480, 704], "default widths hold their floors at 900");
equal(clampWidth(100, 900, 560), 560, "a floor lifts the minimum");
equal([clampWidth(100, 1440), clampWidth(2000, 1440), clampWidth(500, 1440)], [360, 864, 500], "width clamps to 360px..60%");

// A quoted-empty record is a record; blank lines and the trailing newline are not.
equal(parseCsv('h\r\n""\r\nx\r\n'), { header: ["h"], rows: [[""], ["x"]], total: 2, columns: 1 }, "a quoted-empty row is kept");
equal(parseCsv('""\r\nx\r\n'), { header: [""], rows: [["x"]], total: 1, columns: 1 }, "a quoted-empty header is kept");
equal(parseCsv("a\n\nb\n"), { header: ["a"], rows: [["b"]], total: 1, columns: 1 }, "blank lines are skipped");

// The feed reads cards and the running turn from the thread, nothing else.
const e = (seq: number, role: string, kind: string, text: string, message: string, payload: Record<string, unknown> | null = null): ThreadEntry => ({
  seq, role, kind, text, payload, message,
});
const state: ThreadState = {
  exists: true,
  entries: [
    e(1, "operator", "message", "report please", "m1"),
    e(2, "agent", "assistant_text", "Pulling the numbers", "m1"),
    e(3, "agent", "tool_call", "Bash: cadence status", "m1", { tool_use_id: "t1" }),
    e(4, "agent", "artifact", "Artifact", "m1", { id: "art-a", version: 2, kind: "html", title: "Report", bytes: 5, digest: "d" }),
    e(5, "agent", "artifact", "Artifact", "m1", { id: "bad", version: 1, kind: "html", title: "x", bytes: 5 }),
  ],
  pending: [],
};
const parts = feedParts(threadItems(state), 3, "m1");
equal(parts.cards.map((c) => [c.key, c.live, c.operatorTurn, c.turn]), [["art-a@2", true, true, "m1"]], "malformed ids are dropped");
equal(parts.working, { turn: "m1", updating: [] }, "the strip knows the turn and what it changes, not its steps");

// Real daemon order: call, then the card (written inside the put RPC), then the
// result. The card must not split the call from its result.
const realOrder = threadItems({
  exists: true,
  pending: [],
  entries: [
    e(1, "operator", "message", "report", "m1"),
    e(2, "agent", "tool_call", "bash: cadence artifact put --kind md --title x --file ./../tmp/r.md", "m1", { tool_use_id: "t1" }),
    e(3, "agent", "artifact", "Artifact", "m1", { id: "art-a", version: 1, kind: "md", title: "x", bytes: 5 }),
    e(4, "agent", "tool_result", '{"bytes":5,"digest":"d"}', "m1", { tool_use_id: "t1" }),
  ],
});
equal(realOrder.map((i) => i.type), ["operator", "tools", "artifact"], "the card waits for the put's result");
const runSteps = realOrder[1].type === "tools" ? toolSteps(realOrder[1].entries) : [];
equal([runSteps.length, runSteps[0]?.done, runSteps[0] ? isArtifactPutCall(runSteps[0].call.text) : null], [1, true, true], "one paired put step");
equal([isArtifactPutCall("Bash: cadence help artifact put"), isArtifactPutCall("Bash: grep artifact put notes.md")], [false, false], "only a real put call matches");

// A follow-up queued behind the running turn does not take over the strip.
const queued = threadItems({
  exists: true,
  pending: [],
  entries: [
    e(1, "operator", "message", "tighten it", "mA"),
    e(2, "agent", "tool_call", "bash: cadence artifact put --kind md --title x --id art-a --file ./../tmp/r.md", "mA", { tool_use_id: "t1" }),
    e(3, "operator", "message", "and also this", "mB"),
    e(4, "agent", "artifact", "Artifact", "mA", { id: "art-a", version: 2, kind: "md", title: "x", bytes: 5 }),
  ],
});
const queuedParts = feedParts(queued, 0, "mA");
equal([queuedParts.turn, queuedParts.working?.turn], ["mA", "mA"], "the running message owns the strip");
// CAD-2548: a running turn's card no longer opens a tab by itself, so the tab
// is opened first (in this conversation); the landed put still updates it live.
resetCanvas("c1", "home", "home");
openArtifact({ id: "art-a", version: 1, kind: "md", title: "x", bytes: 5 });
feedCanvas({ conversation: "c1", surface: "home", composerKey: "home", ...queuedParts });
equal(canvasSnapshot().tabs[0].turn, queuedParts.working?.turn, "the landed put matches the running turn, so no stale updating chip");

// "updating vN" only names artifacts the turn asked to add a version to.
const putState: ThreadState = {
  exists: true,
  pending: [],
  entries: [
    e(1, "operator", "message", "tighten it", "m1"),
    e(2, "agent", "tool_call", "Bash: cadence artifact put --kind md --title x --id art-a --file ./../tmp/r.md", "m1", { tool_use_id: "t9" }),
  ],
};
equal(feedParts(threadItems(putState), 0, "m1").working?.updating, ["art-a"], "the put names its target");
equal(feedParts(threadItems(putState), 0, null).working, null, "no strip when no turn runs");
// The global-flags form is a put too; a landed put is no longer "updating"; a second put names its own target.
for (const text of ["Bash: cadence --org local artifact put --kind md", "cadence --json --state-dir /x/y artifact put --kind md", "bash: /usr/bin/cadence --org=local artifact put --kind md"]) {
  equal(isArtifactPutCall(text), true, `put with global flags: ${text}`);
}
equal(["cadence --org local issue ls artifact put", "cadence issue show artifact put", "cadence artifact ls"].map(isArtifactPutCall), [false, false, false], "other commands are not puts");
const twoPuts: ThreadState = {
  exists: true,
  pending: [],
  entries: [
    e(1, "operator", "message", "two", "m1"),
    e(2, "agent", "tool_call", "Bash: cadence artifact put --id art-a --kind md --file ./../tmp/a.md", "m1", { tool_use_id: "t1" }),
    e(3, "agent", "tool_result", "ok", "m1", { tool_use_id: "t1" }),
    e(4, "agent", "tool_call", "Bash: cadence artifact put --id art-a --kind md --file ./../tmp/b.md", "m1", { tool_use_id: "t2" }),
  ],
};
equal(feedParts(threadItems(twoPuts), 0, "m1").working?.updating, ["art-a"], "the second, still-open put is the one updating");
// Linear on 200k-character runs (a quadratic regex would not finish).
const probeStart = Date.now();
const longRuns = ["\"".repeat(200000), "\"".repeat(100000) + "/".repeat(100000), "`".repeat(100000) + "cadence x", "(".repeat(100000), "/".repeat(200000), "=".repeat(200000), "plan show ".repeat(20000), "plan show " + "A".repeat(200000), `plan show ${"x ".repeat(100000)}`, "cadence " + "--a ".repeat(50000) + "artifact put", `"cadence ${"a ".repeat(100000)}`];
for (const run of longRuns) {
  planRef({ ...e(1, "agent", "tool_call", run, "m1") });
  isArtifactPutCall(run);
  feedParts(threadItems({ exists: true, pending: [], entries: [e(1, "operator", "message", "go", "m1"), e(2, "agent", "assistant_text", run, "m1")] }), 0, "m1");
}
equal(Date.now() - probeStart < 3000, true, "200k-character runs stay linear");
equal([planRef(e(1, "agent", "tool_call", "Bash: cadence plan show CAD-12", "m1")), planRef(e(1, "agent", "tool_call", "plan show x\nplan approve EPIC-3 now", "m1")), planRef(e(1, "agent", "tool_call", "plan show", "m1"))], ["CAD-12", "EPIC-3", null], "plan commands still name their epic");

// CSV: RFC 4180 quoting, a header row, a row cap, and a refusal to guess.
equal(
  parseCsv('a,b\r\n"x, y","say ""hi"""\n"two\nlines",3\n'),
  { header: ["a", "b"], rows: [["x, y", 'say "hi"'], ["two\nlines", "3"]], total: 2, columns: 2 },
  "quoted fields",
);
equal(parseCsv('a,b\n"open,1'), null, "an unterminated quote falls back to text");
equal(parseCsv('a,b\n"x"y,1'), null, "text after a closing quote falls back to text");
const big = parseCsv(`h\n${Array.from({ length: 2500 }, (_, i) => i).join("\n")}`);
equal([big?.rows.length, big?.total], [2000, 2500], "at most 2,000 rows, total reported");
const wide = parseCsv(`${Array.from({ length: 80 }, (_, i) => `h${i}`).join(",")}\n${Array.from({ length: 80 }, (_, i) => i).join(",")}`);
equal([wide?.header.length, wide?.rows[0].length, wide?.columns], [50, 50, 80], "at most 50 columns, count reported");

// Ask to change: the chip expands into the body the master receives.
const ask = makeAskRef({ artifact: "art-a", version: 2, title: "Report", passage: "Tuesday lunch is soft" });
equal(ask.kind, "artifact", "ref kind");
equal(askLabel(ask), "“Tuesday lunch is soft” · v2", "chip label");
equal(
  askBody("make it softer", [ask]),
  'About artifact art-a (version 2) "Report", this passage:\n> Tuesday lunch is soft\n\nmake it softer',
  "body carries id, version and passage",
);
equal(
  askBody("Can we ship without this?", [{ kind: "issue", id: "MOB-102" }]),
  "Cited issue: MOB-102\n\nCan we ship without this?",
  "a manual send gives the agent the confirmed issue without rewriting the user's words",
);

// Regression (worker transcript): grouping the RENDER must not change what
// the canvas reads. The artifact card, the turn and the
// watermark all still come from the same flat items.
{
  const grouped: ThreadState = {
    exists: true,
    pending: [],
    entries: [
      e(1, "operator", "message", "show me the board", "m1"),
      e(2, "agent", "thinking", "Reading the board.", "m1"),
      e(3, "agent", "assistant_text", "Pulling the numbers", "m1"),
      e(4, "agent", "tool_call", "Bash: cadence board read", "m1"),
      e(5, "agent", "artifact", "", "m1", { id: "art-g", version: 1, kind: "csv", title: "Board snapshot", bytes: 4200 }),
      e(6, "agent", "turn_result", "Two issues.", "m1"),
    ],
  };
  const flat = threadItems(grouped);
  const runs = threadRuns(flat);
  equal(runs.length, 2, "the operator row, then one grouped turn");
  equal(runs[1].turn ? runs[1].items.length : 0, 5, "the turn holds thinking, commentary, the tool run, the card and the answer");
  equal(
    runs.flatMap((r) => (r.turn ? r.items : [r.item])).map((i) => i.key),
    flat.map((i) => i.key),
    "every flat item survives grouping",
  );
  const parts = feedParts(flat, 0, "m1");
  equal(parts.cards.map((c) => [c.key, c.live, c.operatorTurn, c.turn]), [["art-g@1", true, true, "m1"]], "the artifact card is still fed");
  equal(parts.turn, "m1", "the turn is still fed");
  equal(topSeq(flat), 6, "the watermark includes every folded entry");
  equal(
    feedParts(runs.flatMap((r) => (r.turn ? r.items : [r.item])), 0, "m1"),
    parts,
    "the feed is byte-identical from the grouped render",
  );
  resetCanvas();
  // CAD-2548: the drawer opens when the turn is no longer the one in flight.
  feedCanvas({ conversation: "c1", surface: "home", composerKey: "home", ...parts, working: null });
  equal(canvasSnapshot().tabs.map((t) => t.id), ["art-g"], "the grouped turn still opens its card");
}

// CAD-2548: a live card of the turn still in flight does not open the drawer;
// the same card opens it once that turn is no longer the one running.
{
  const inFlight = (cards: FeedCard[], running: string | null) =>
    feedCanvas({ conversation: "c1", surface: "home", composerKey: "home", cards, working: running ? { turn: running, updating: [] } : null, turn: "m1" });
  resetCanvas();
  inFlight([card("art-w", 1, "m1")], "m1");
  equal([canvasSnapshot().open, canvasSnapshot().tabs.length], [false, 0], "no drawer while the turn runs");
  inFlight([card("art-w", 1, "m1")], "m1");
  equal(canvasSnapshot().open, false, "still closed on the next render of the running turn");
  inFlight([card("art-w", 1, "m1")], null);
  equal([canvasSnapshot().open, canvasSnapshot().active], [true, "art-w"], "opens once the turn ends");
  closeDrawer();
  inFlight([card("art-w", 1, "m1"), card("art-x", 1, "m1")], null);
  equal(canvasSnapshot().open, false, "once per turn: no second open");
  // A queued follow-up running does not hold an earlier finished turn's card.
  resetCanvas();
  inFlight([card("art-q", 1, "m1")], "m2");
  equal([canvasSnapshot().open, canvasSnapshot().active], [true, "art-q"], "a card of another turn is not held");
}
