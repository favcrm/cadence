import { presetPresentation, formatPriorityLabel } from "../src/features/projects/presetModel";
import { formatTicketOwner } from "../src/features/issues/ownerFormat";
import { parseLegacyAgentResult, reportedAgentResult } from "../src/features/issues/DeliverableCard";
import { parseBusinessCard } from "../src/features/home/BusinessCards";
import { matchRoute } from "../src/lib/router";

function assertEq(actual: unknown, expected: unknown, label: string): void {
  if (JSON.stringify(actual) !== JSON.stringify(expected)) {
    throw new Error(`${label}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
  }
}

// 1. Legacy labels preserved for software/unset; adapted for business presets.
{
  const sw = presetPresentation("software");
  assertEq(sw.isBusiness, false, "software isBusiness");
  assertEq(sw.newButtonLabel, "New issue", "software newButtonLabel");
  assertEq(sw.activityTabLabel, "Timeline", "software activityTabLabel");
  assertEq(formatPriorityLabel("P0", "software"), "P0", "software P0");

  const unset = presetPresentation(null);
  assertEq(unset.newButtonLabel, "New issue", "unset newButtonLabel");

  const mkt = presetPresentation("marketing");
  assertEq(mkt.isBusiness, true, "marketing isBusiness");
  assertEq(mkt.activityTabLabel, "Activity", "marketing activityTabLabel");
  assertEq(mkt.columns.review, "Needs Approval", "marketing review column");
  assertEq(formatPriorityLabel("P0", "marketing"), "Urgent", "marketing P0");

  const con = presetPresentation("construction");
  assertEq(con.defaultFinancialsEnabled, true, "construction financials default");
  assertEq(con.columns.review, "Inspection", "construction review column");
  assertEq(
    con.customFields.map((f) => f.key),
    ["zone", "trade", "cost_code"],
    "construction customFields",
  );
  assertEq(
    mkt.customFields.map((f) => f.key),
    ["channel", "campaign"],
    "marketing customFields",
  );
  assertEq(sw.customFields, [], "software customFields empty");
}

// 2. Owner formatting resolves known agents/<id> and formats usr_<id>.
{
  assertEq(formatTicketOwner("agents/ap_1", [{ id: "ap_1", alias: "copywriter" } as any]), "@copywriter", "known agent");
  assertEq(formatTicketOwner("usr_9988776655"), "Member (998877)", "user fallback");
  assertEq(formatTicketOwner("@sarah"), "@sarah", "human handle");
}

// 3. Legacy Agent result JSON comment parsing.
{
  const parsed = parseLegacyAgentResult(
    'Agent result (not approval or delivery): {"summary":"Uploaded 3 hero banners","artifact":"banners.zip","verdict":"ready"}',
  );
  if (!parsed) throw new Error("expected legacy agent result to parse");
  assertEq(parsed.summary, "Uploaded 3 hero banners", "legacy summary");
  assertEq(parsed.artifact, "banners.zip", "legacy artifact");
  assertEq(parsed.verdict, "ready", "legacy verdict");
  assertEq(
    parseLegacyAgentResult('Agent result (not approval or delivery):\n{"outcome":"output","body":"Check the missing rate."}')?.summary,
    "Check the missing rate.",
    "hosted specialist result shows the actual review request",
  );
  assertEq(parseLegacyAgentResult("Ordinary comment text"), null, "plain comment returns null");
  const { privateResult: issue } = JSON.parse(require("node:fs").readFileSync("tests/fixtures/aos859-proposal-start.json", "utf8"));
  const result = reportedAgentResult(issue);
  assertEq(result?.summary, "Check Annex C.", "a later same-agent note cannot replace the saved report");
  const blocked = reportedAgentResult({ ...issue, comments: [{
    ...issue.comments[0], body: 'Agent result (not approval or delivery):\n{"outcome":"blocked","body":"Choose a rate."}',
  }] });
  assertEq(blocked?.outcome, "blocked", "a finished turn can be waiting for input");
  assertEq(blocked?.files, [], "a blocker cannot inherit files on the ticket");
  assertEq(result?.files, [{ name: "hosted:report.md", size: 24 }], "unreported files stay off the chat card");
  assertEq(reportedAgentResult({ ...issue, agent_run: { agent: issue.agent_run.agent, state: "working" } }),
    null, "a new assignment to the same agent does not inherit the old result");
  assertEq(reportedAgentResult({ ...issue, agent_run: { ...issue.agent_run, agent: "agents/ap_other" } }),
    null, "a different agent cannot claim the result");
  assertEq(reportedAgentResult({ ...issue, artifacts: [{ name: "hosted:report.md", size: 36 }] })?.files,
    [], "an attachment that no longer matches the receipt is not a reported file");
}

// 4. Financials route matches cleanly.
{
  const route = matchRoute("/projects/site-fitout/financials");
  assertEq(
    route,
    { screen: "projects", slug: "site-fitout", section: "financials" },
    "/projects/site-fitout/financials route",
  );
}

// 5. Business chat cards parse cleanly and reject malformed payloads.
{
  const dr = parseBusinessCard({
    kind: "deliverable_review",
    payload: { issue_id: "MKT-4", project: "brand", title: "Hero copy", version: 2, summary: "3 variants" },
  });
  assertEq(dr?.kind, "deliverable_review", "deliverable_review kind");
  const bs = parseBusinessCard({
    kind: "budget_summary",
    payload: { project: "harbour", budget_minor: 500000, committed_minor: 300000, actual_minor: 150000, forecast_margin_pct: 22.5 },
  });
  assertEq(bs?.kind, "budget_summary", "budget_summary kind");
  const vq = parseBusinessCard({
    kind: "vendor_quote_compare",
    payload: { project: "harbour", trade: "MEP", quotes: [{ id: "qt-1", vendor_name: "Kowloon MEP", amount_minor: 200000 }] },
  });
  assertEq(vq?.kind, "vendor_quote_compare", "vendor_quote_compare kind");
  const bm = parseBusinessCard({
    kind: "bill_match",
    payload: { project: "harbour", bill_id: "inv-1", title: "Claim 1", amount_minor: 100000, po_match: true, verified_match: true },
  });
  assertEq(bm?.kind, "bill_match", "bill_match kind");
  const sl = parseBusinessCard({
    kind: "external_signoff_link",
    payload: { project: "brand", link_id: "shl-1", task_id: "MKT-4", url: "/share/shl-1?token=abc" },
  });
  assertEq(sl?.kind, "external_signoff_link", "external_signoff_link kind");
  assertEq(parseBusinessCard({ kind: "deliverable_review", payload: {} }), null, "malformed rejected");
}
