import { kickoffBlock as operatorKickoffBlock, writeBlock as ordinaryWriteBlock } from "../src/features/auth/gate";
import type { Meta } from "../src/lib/types";
import type { IssueDetail, IssueHistoryEntry } from "../src/lib/types";
import {
  acceptanceItems,
  briefPreview,
  ciRunUrlRefs,
  dedupRefs,
  isHistoryUnsupportedError,
  issuePath,
  kickoffBlock,
  kickoffRequest,
  laneFenceBanner,
  laneFollowsStream,
  navMatches,
  NO_ACCEPTANCE,
  nonPrDedupRefs,
  parseIssueTab,
  peekSummary,
  prNumberBadge,
  refreshIssueIds,
  shownLinks,
  splitBriefAndAcceptance,
  stripDuplicateLeadTitle,
  timelineRows,
  verdictNoteRefs,
  verdictStale,
} from "../src/features/issues/model";

function equal(actual: unknown, expected: unknown, what: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`${what}: expected ${e}, got ${a}`);
}

function detail(over: Partial<IssueDetail> = {}): IssueDetail {
  return {
    id: "CAD-1",
    project: "cadence",
    title: "Issue detail page",
    status: "backlog",
    status_source: "file",
    priority: "P2",
    blocked_by: [],
    relates: [],
    refs: [],
    container: false,
    ready: false,
    blocked: false,
    created: "2026-09-26T00:00:00Z",
    rev: "r",
    paths: [], tags: [], work: { type: "task", type_source: "implicit", weight: 1 },
    checks: { done: 0, total: 0 },
    frontmatter: {},
    body: "",
    path: "issue.md",
    links: { children: [], blocked_by: [], blocks: [], relates: [], duplicates: [] },
    comments: [],
    notes_chain: [],
    artifacts: [],
    activity: [],
    ...over,
  };
}

const body = [
  "Goal line.",
  "",
  "## Acceptance",
  "- [ ] Header shows Kick off",
  "- [x] <script>alert(1)</script>",
  "```",
  "- [ ] hidden in a fence",
  "```",
  "- [ ] ",
  "## Later",
  "- [ ] not in acceptance",
].join("\n");

equal(
  acceptanceItems(body).map((i) => [i.checked, i.text]),
  [[false, "Header shows Kick off"], [true, "<script>alert(1)</script>"]],
  "acceptance items skip fences, stubs, and later sections; text stays text",
);
equal(acceptanceItems("## Acceptance\n- [ ] a\n## Acceptance\n- [ ] b"), [], "duplicate heading yields nothing");
equal(acceptanceItems("```\n## Acceptance\n- [ ] inside\n```"), [], "fenced heading is not a section");

equal(kickoffBlock([], null), NO_ACCEPTANCE, "no acceptance blocks kick off");
equal(kickoffBlock(acceptanceItems(body), null), null, "checks allow kick off");
equal(kickoffBlock(acceptanceItems(body), "Writes are off."), "Writes are off.", "a write block still wins");

// A signed-in member passes ordinary writes but must never pass dispatch.
const operatorMeta = { read_only: false, signed_in: true, operator: true } as Meta;
const memberMeta = { ...operatorMeta, operator: false };
equal(ordinaryWriteBlock(memberMeta), null, "member passes the ordinary write gate");
equal(kickoffBlock(acceptanceItems(body), operatorKickoffBlock(memberMeta)) !== null, true, "member cannot kick off");
equal(kickoffBlock(acceptanceItems(body), operatorKickoffBlock(null)) !== null, true, "unknown session cannot kick off");
equal(kickoffBlock(acceptanceItems(body), operatorKickoffBlock({ ...operatorMeta, signed_in: false })) !== null, true, "signed-out session cannot kick off");
equal(kickoffBlock(acceptanceItems(body), operatorKickoffBlock({ ...operatorMeta, read_only: true })) !== null, true, "read-only operator cannot kick off");
equal(kickoffBlock(acceptanceItems(body), operatorKickoffBlock(operatorMeta)), null, "operator with acceptance can kick off");
equal(kickoffBlock([], operatorKickoffBlock(operatorMeta)), NO_ACCEPTANCE, "operator still needs acceptance");

equal(issuePath("cadence", "CAD 1", "pr"), "/projects/cadence/issues/CAD%201?tab=pr", "issue href");
equal(parseIssueTab("conversation"), "conversation", "known tab");
equal(parseIssueTab("drawer"), "overview", "unknown tab");
equal(navMatches("issue", "projects"), true, "issues stay under Projects");
equal(navMatches("issue", "home"), false, "no top-level issue nav");

equal(refreshIssueIds(null, "CAD-607"), ["CAD-607"], "the issue page refreshes when the peek is closed");
equal(refreshIssueIds("CAD-1", null), ["CAD-1"], "a peek still refreshes");
equal(refreshIssueIds("CAD-1", "CAD-607"), ["CAD-1", "CAD-607"], "peek and page both refresh");
equal(refreshIssueIds("CAD-607", "CAD-607"), ["CAD-607"], "one id is asked once");
equal(laneFollowsStream(["agents", "issue", "overview"]), true, "an agents frame refetches the lane");
equal(laneFollowsStream(["issues", "agents", "issue", "overview"]), true, "a jobs frame refetches the lane");
equal(laneFollowsStream(["overview"]), false, "monitoring does not refetch the lane");
equal(laneFenceBanner("fenced"), true, "the banner follows lane.state fenced");
equal(laneFenceBanner("attention"), false, "an attention row is not the lane card's unfence");
equal(laneFenceBanner("shipped"), false, "shipped stays ahead of a fenced agent row");
equal(laneFenceBanner("busy"), false, "a busy lane has no unfence banner");
equal(laneFenceBanner(null), false, "no lane, no banner");

const linkRef = (id: string) => ({ id, title: id, missing: false });
const shown = shownLinks({
  parent: linkRef("CAD-P"),
  children: [linkRef("CAD-C")],
  blocked_by: [linkRef("CAD-B")],
  blocks: [linkRef("CAD-K")],
  relates: [linkRef("CAD-R")],
  duplicate_of: linkRef("CAD-D"),
  duplicates: [linkRef("CAD-U")],
});
equal(
  shown.map((row) => [row.label, row.unlinkKind]),
  [
    ["Parent", "parent"],
    ["Child", null],
    ["Blocked by", "blocked_by"],
    ["Blocks", null],
    ["Related", "relates"],
    ["Dup of", "duplicate_of"],
    ["Dup", null],
  ],
  "children and duplicates render; only writable kinds unlink",
);

equal(
  kickoffRequest("CAD/1", { group: "west-pm", provider: "cursor", model: "grok-4.7-high", effort: "high", note: "  " }),
  { path: "/api/issues/CAD%2F1/kickoff", body: { group: "west-pm", provider: "cursor", model: "grok-4.7-high", effort: "high" } },
  "kickoff request drops a blank note",
);
equal(briefPreview("CAD-1", "Title", "Body", "").endsWith("No extra note."), true, "brief preview");
equal(peekSummary("# Title\n\nRead the goal."), "Read the goal.", "peek skips the heading");
equal(peekSummary("<img src=x onerror=alert(1)>").includes("<img"), true, "peek summary is raw text");

equal(timelineRows(detail({ status: "done" }), []), [], "done alone is not merge evidence or recorded activity");
const history: IssueHistoryEntry[] = [{ sha: "abc", at: "2026-09-26T09:00:00Z", by: "op", kind: "set", summary: "status → doing" }];
const rows = timelineRows(
  detail({
    activity: [{ at: "2026-09-26T08:00:00Z", kind: "comment", author: "op", body: "hello <b>there</b>" }],
  }),
  history,
);
equal(rows.map((r) => r.title), ["set", "op"], "recent tracker events precede older comments, no fake stages");
equal(rows[1].markdown, true, "comment bodies are markdown");
equal(rows[1].detail, "hello <b>there</b>", "comment text is not rewritten");

const mixed = timelineRows(detail({ reports: [
  { name: "undated", body: "Undated evidence" },
  { name: "bad-date", body: "Invalid-date evidence", at: "not-a-date" },
  { name: "dated", body: "Recent evidence", at: "2026-09-27T12:00:00Z" },
] }), history);
equal(mixed.map(row => row.detail), ["Recent evidence", "status → doing", "Undated evidence", "Invalid-date evidence"], "undated and invalid-date reports remain after dated events in stable order");
const reviewed = { name: "review", kind: "verdict", verdict: "pass", sha: "a".repeat(40), at: "2026-09-27T12:00:00Z" };
const reported = { name: "updated-evidence", kind: "done", sha: reviewed.sha, at: "2026-09-27T13:00:00Z" };
equal(
  verdictStale(reviewed, detail({ reports: [reviewed, reported] })),
  false,
  "new evidence on the reviewed head does not invalidate that review",
);
equal(
  verdictStale(reviewed, detail({ reports: [reviewed, { ...reported, sha: "b".repeat(40) }] })),
  true,
  "a report on a different head leaves review coverage unconfirmed",
);
equal(
  verdictStale(reviewed, detail({
    reports: [reviewed, reported],
    commits: [{
      repo: "cadence", sha: "b".repeat(40), at: "2026-09-27T14:00:00Z",
      author: "worker", subject: "Issue-linked follow-up", on_default: false,
    }],
  })),
  true,
  "a matching old report does not conceal newer independently recorded code",
);

equal(parseIssueTab("approve"), "approve", "approve tab parses");
equal(issuePath("cadence", "CAD-1", "approve"), "/projects/cadence/issues/CAD-1?tab=approve", "approve tab href");

const dupRefs = dedupRefs([
  { kind: "pr", url: "https://github.com/favcrm/cadence/pull/2488", label: "PR #2488" },
  { kind: "url", url: "https://github.com/favcrm/cadence/actions/runs/1", label: "CI run" },
  { kind: "url", url: "https://github.com/favcrm/cadence/actions/runs/1" },
  { kind: "note", path: "/var/www/agent-notes/2026-verdict.md", label: "Standards verdict" },
  { kind: "note", path: "/var/www/agent-notes/2026-verdict.md" },
]);
equal(dupRefs.length, 3, "dedupRefs deduplicates duplicate URLs and notes");
equal(nonPrDedupRefs(dupRefs).length, 2, "nonPrDedupRefs omits PR refs while preserving deduped notes and URLs");
equal(ciRunUrlRefs(dupRefs).length, 1, "ciRunUrlRefs identifies CI run URL");
equal(verdictNoteRefs(dupRefs).length, 1, "verdictNoteRefs extracts verdict note");

equal(
  stripDuplicateLeadTitle("# Fix layout bug\n\nActual details here.", "Fix layout bug"),
  "Actual details here.",
  "stripDuplicateLeadTitle removes duplicate markdown heading",
);
equal(
  stripDuplicateLeadTitle("Fix layout bug\n\nActual details here.", "Fix layout bug"),
  "Actual details here.",
  "stripDuplicateLeadTitle removes duplicate plain lead line",
);
equal(
  stripDuplicateLeadTitle("Different intro\n\nDetails", "Fix layout bug"),
  "Different intro\n\nDetails",
  "stripDuplicateLeadTitle preserves distinct intro line",
);

equal(isHistoryUnsupportedError({ status: 501, code: "not_implemented" }), true, "501 status detected as unsupported");
equal(isHistoryUnsupportedError({ status: 500, message: "Internal error" }), false, "500 error is not hidden as unsupported");

// splitBriefAndAcceptance & prNumberBadge
{
  const normal = splitBriefAndAcceptance(
    "# Ship feature\n\nSummary paragraph.\n\n## Acceptance\n- [ ] First check\n- [x] Second check\n",
    "Ship feature",
  );
  equal(normal.brief, "Summary paragraph.", "splitBriefAndAcceptance removes duplicate title and empty Acceptance section");
  equal(
    normal.items.map((i) => [i.checked, i.text]),
    [[false, "First check"], [true, "Second check"]],
    "splitBriefAndAcceptance extracts Acceptance items",
  );

  const emptyBrief = splitBriefAndAcceptance("## Acceptance\n- [ ] Only check\n", "Title");
  equal(emptyBrief.brief, "", "splitBriefAndAcceptance yields empty brief when body is only Acceptance");
  equal(emptyBrief.items.length, 1, "splitBriefAndAcceptance still extracts items when brief is empty");

  const withExtraProse = splitBriefAndAcceptance(
    "Intro.\n\n## Acceptance\nNotes before list.\n- [ ] Check A\n\n## Notes\nKeep me.",
  );
  equal(
    withExtraProse.brief,
    "Intro.\n\n## Acceptance\nNotes before list.\n\n## Notes\nKeep me.",
    "splitBriefAndAcceptance preserves non-checkbox prose inside Acceptance and trailing sections",
  );
  equal(withExtraProse.items.length, 1, "splitBriefAndAcceptance extracts Check A while keeping prose");

  const duplicateHeading = splitBriefAndAcceptance("## Acceptance\n- [ ] a\n## Acceptance\n- [ ] b");
  equal(duplicateHeading.items.length, 0, "splitBriefAndAcceptance ignores duplicate Acceptance headings");
  equal(
    duplicateHeading.brief.includes("## Acceptance"),
    true,
    "splitBriefAndAcceptance keeps body untouched on duplicate Acceptance headings",
  );

  equal(
    prNumberBadge({ label: "Pull request", href: "https://github.com/favcrm/cadence/pull/2490" }),
    "#2490",
    "prNumberBadge extracts PR number from URL",
  );
  equal(
    prNumberBadge({ label: "PR #1700", href: null }),
    "#1700",
    "prNumberBadge falls back to label number",
  );
  equal(prNumberBadge(null), undefined, "prNumberBadge returns undefined for null");
}

console.log("issue page checks passed");
