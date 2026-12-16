declare function require(name: string): any;
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { parseStagedRow, type StagedWrite } from "../src/features/decisions/stagedWrite";
import type { DecisionsState } from "../src/features/decisions/useDecisions";
import { HomeToolReceipt, HomeTurnStagedCards, SkillDraftReviewContext, TurnSkillDraftCards, TurnSources, TurnStagedCards, type SkillDraftLiveState, type SkillDraftReviewSource } from "../src/features/home/TurnRichCards";
import { ToolDecisionDivider } from "../src/features/home/ThreadView";
import type { ThreadEntry } from "../src/features/home/thread";
import type { WorkspaceSkillSummary } from "../src/lib/types";
import { turnSources } from "../src/features/home/turnCards";
import StagedChip, { StagedSourceContext, type StagedSource } from "../src/ui/StagedChip";
import { NavigationProvider, type NavigationAdapter } from "../screen-ui/src/navigation";

/**
 * CAD-2441: the rendered Sources row and staged action card — the cap, the
 * card's status following the decisions list, and no approve control.
 */

function check(ok: boolean, what: string): void {
  if (!ok) throw new Error(`turnRichCards: ${what}`);
}
const count = (html: string, needle: string): number => html.split(needle).length - 1;
// The board's router gives in-app links their URL; a test host does the same.
const nav: NavigationAdapter = { navigate: () => {}, href: (href) => href, modifiedClicks: "browser" };
const sourcesHtml = (props: Parameters<typeof TurnSources>[0]): string =>
  renderToStaticMarkup(createElement(NavigationProvider, { adapter: nav, children: createElement(TurnSources, props) }));

let seq = 0;
const call = (text: string): ThreadEntry => ({ seq: ++seq, role: "agent", kind: "tool_call", text, message: "m1", payload: null });
const result = (text: string): ThreadEntry => ({ seq: ++seq, role: "agent", kind: "tool_result", text, message: "m1", payload: null });

// The row: 8 chips, then "+N more"; nothing when the turn read nothing.
{
  const entries = Array.from({ length: 11 }, (_, i) => call(`board_read_issue {"id":"CAD-${100 + i}"}`));
  const sources = turnSources(entries);
  check(sources.length === 11, "eleven distinct sources");
  const html = sourcesHtml({ sources, artifacts: [] });
  check(count(html, 'class="turnsource"') === 8, `8 chips shown, got ${count(html, 'class="turnsource"')}`);
  check(html.includes("+3"), "the rest are +3 more");
  check(html.includes('aria-label="Sources · 11"'), "the row names the full count");
  check(html.includes("CAD-100"), "the first source is shown");
  check(!html.includes("CAD-108"), "the ninth source is behind +more");
  check(sourcesHtml({ sources: [], artifacts: [] }) === "", "no row when nothing was read");
}

// An app record chip names and opens the record.
{
  const [source] = turnSources([call('app_call {"app":"crm","operation":"records.show","args":"{\\"record_id\\":\\"cust-42\\"}"}')]);
  const html = sourcesHtml({ sources: [source!], artifacts: [] });
  check(html.includes("crm · cust-42"), "the chip names the app and record");
  check(html.includes('href="/apps/crm?record=cust-42"'), `the chip opens the record: ${html}`);
  const [odd] = turnSources([call('app_call {"app":"crm","operation":"records.show","args":{"record_id":"Not An Id!"}}')]);
  const oddHtml = sourcesHtml({ sources: [odd!], artifacts: [] });
  check(!oddHtml.includes("href="), "a record id the app screen would refuse is not a link");
}

// CAD-2450: an artifact chip is named by the artifact's title when the turn holds it.
{
  const id = "art-4cff6ebbaae44734856e9acb4549e320";
  const sources = turnSources([call(`artifact_read {"id":"${id}"}`)]);
  const held: ThreadEntry = { seq: ++seq, role: "agent", kind: "artifact", text: "", message: "m1", payload: { id, version: 1, kind: "md", title: "Quote draft", bytes: 10, digest: "d" } };
  const titled = sourcesHtml({ sources, artifacts: [held] });
  check(titled.includes("<bdi>Quote draft</bdi>") && titled.includes(`title="${id}"`), `a held artifact is named by its title: ${titled}`);
  check(/<button[^>]*data-source-kind="artifact"/.test(titled), "a held artifact opens");
  const bare = sourcesHtml({ sources, artifacts: [] });
  check(bare.includes("<bdi>art-4cff6ebb…</bdi>") && bare.includes(`title="${id}"`), "an artifact from another turn is a short id with the full id in the tooltip");
  check(!/<(a|button)[^>]*data-source-kind="artifact"/.test(bare), "with no opener it is plain text");
}

// Trust boundary: a web chip is an anchor only through SafeLink's policy.
{
  const web = (url: string) => sourcesHtml({ sources: [{ kind: "web", key: `web:${url}`, label: "x", target: url }], artifacts: [] });
  const ok = web("https://example.com/a?b=1");
  check(/<a [^>]*href="https:\/\/example\.com\/a\?b=1"[^>]*target="_blank"[^>]*rel="noreferrer"/.test(ok), `an https source is an external anchor: ${ok}`);
  for (const url of ["http://localhost:3010/api", "http://127.0.0.1:9451/", "http://[::1]/x"]) {
    const html = web(url);
    check(!/<a [^>]*href=/.test(html) && html.includes("text-warn"), `a link to this machine is a warning, never an anchor: ${url}`);
  }
  for (const url of ["javascript:alert(1)", "data:text/html,x", "/wiki/x"]) {
    check(!/<a [^>]*href=/.test(web(url)), `a non-http source is never an anchor: ${url}`);
  }
  // Derivation already drops non-http schemes before render.
  check(turnSources([call('web_read {"url":"javascript:alert(1)"}'), call('web_read {"url":"file:///etc/passwd"}')]).length === 0, "non-http reads are not sources");
}

// The staged card reads the decisions list the surface holds.
const ID = "7d2e4c1a9b3f40e8a6c5d2b1f0e9a873";
const row = (status: string, result: Record<string, unknown> | undefined = undefined): StagedWrite =>
  parseStagedRow({
    id: ID,
    tool: "app_call",
    status,
    createdAt: 1_790_000_000_000,
    decidedAt: status === "pending" ? undefined : 1_790_000_100_000,
    ...(result ? { result } : {}),
    app: "crm",
    title: "Add customer Northwind",
    changes: [
      { field: "name", label: "Name", kind: "added", after: "Northwind" },
      { field: "email", label: "Email", kind: "added", after: "" },
      { field: "fax", label: "Fax", kind: "removed", before: "555-0100" },
    ],
    changes_complete: true,
    input: { app: "crm", subject: "Add customer Northwind", operation: "records.create", args: '{"name":"Northwind","email":""}' },
  })!;

function sourceWith(rows: StagedWrite[], pending = rows.filter((r) => r.status === "pending")): StagedSource {
  const state = { phase: "ready", rows, pending, decided: [], attempts: new Map(), notice: null } as unknown as DecisionsState;
  return { subscribe: () => () => {}, currentDecisions: () => state, requestReview: () => {}, checkDecision: async () => "unconfirmed" };
}
const renderCards = (rows: StagedWrite[], pending?: StagedWrite[]): string =>
  renderToStaticMarkup(
    createElement(
      StagedSourceContext.Provider,
      { value: sourceWith(rows, pending) },
      createElement(TurnStagedCards, { toolEntries: [result(`{"staged":true,"action_id":"${ID}"}`)], density: "full" }),
    ),
  );

{
  const pending = renderCards([row("pending")]);
  check(pending.includes(`data-staged-id="${ID}"`), "the staged write renders as a card");
  check(pending.includes('data-outcome="pending"') && pending.includes(">Waiting<"), "pending reads Waiting");
  check(pending.includes("data-staged-review") && pending.includes("data-staged-later"), "pending offers Review and Not now");
  check(pending.includes("Not provided"), "the empty email is flagged");
  const removedField = pending.slice(pending.indexOf("data-removed"));
  check(removedField.includes("<del><bdi>555-0100</bdi></del>"), "a removed field shows what it removes, struck through");
  check(!removedField.slice(0, removedField.indexOf("</div>")).includes("Not provided"), "a removed field is not flagged as missing");
  check(pending.includes(">Add customer Northwind<"), "the card names the write");

  const applied = renderCards([row("approved", { ok: true })]);
  check(applied.includes('data-outcome="applied"') && applied.includes(">Applied<"), `the status follows the list to Applied: ${applied}`);
  check(!applied.includes("data-staged-review"), "a decided write offers no Review");

  const denied = renderCards([row("denied")]);
  check(denied.includes('data-outcome="denied"') && denied.includes(">Denied<"), "the status follows the list to Denied");

  check(renderCards([]) === "", "a write the list does not hold shows no card");

  // CAD-1109 D3: approving and denying stay on the board's review card.
  for (const html of [pending, applied, denied]) {
    check(!/>\s*(Approve|Deny|Reject|Accept)\s*</i.test(html), "no approve or deny control in chat");
    check(!/data-(decide|approve|deny)/.test(html), "no decision hook in chat");
  }
}

check(
  renderToStaticMarkup(createElement(TurnStagedCards, { toolEntries: [result(ID)], density: "full" })) === "",
  "without a decisions source, no card",
);

{
  const agentMsgHtml = renderToStaticMarkup(
    createElement(
      StagedSourceContext.Provider,
      { value: sourceWith([row("pending")]) },
      createElement(TurnStagedCards, {
        toolEntries: [
          result(
            JSON.stringify({
              message: "msg-rich-1",
              alias: "Bookkeeper",
              state: "answered",
              staged_actions: [{ action_id: ID, app: "accounting", operation: "records.create" }],
            }),
          ),
        ],
        density: "full",
      }),
    ),
  );
  check(
    agentMsgHtml.includes(`data-staged-id="${ID}"`) && agentMsgHtml.includes("data-staged-review"),
    "settled agent_message result with staged_actions renders a clickable StagedActionCard",
  );
}

// CAD-2463: the connected-effect staged card (AOS-647 email preview fixture).
{
  const input = JSON.parse(require("fs").readFileSync(require("path").join(require("process").cwd(), "tests", "fixtures", "chat-cards", "connected-effect-email.json"), "utf8")) as Record<string, unknown>;
  const preview = input.preview as { fields: { role: string; label: string; value: string; untrusted: boolean }[] };
  const longBody = "Line one.\n".repeat(30) + "<b>not markup</b>";
  const fields = preview.fields.map((f) => (f.role === "to" ? { ...f, value: "mei@harbourfans.example" } : f.role === "body" ? { ...f, value: longBody } : f));
  const emailRow = parseStagedRow({ id: ID, tool: "connected_effect", status: "pending", createdAt: 1, input: { ...input, preview: { ...preview, fields } } })!;
  const html = renderToStaticMarkup(
    createElement(StagedSourceContext.Provider, { value: sourceWith([emailRow]) }, createElement(TurnStagedCards, { toolEntries: [result(`{"staged":true,"actionId":"${ID}"}`)], density: "full" })),
  );
  check(html.includes("Synthetic Mail · ") && html.includes('class="turncard-from">from <bdi>ops@example.test</bdi>'), `the header names the toolkit and the sending account: ${html}`);
  check(html.includes('data-message-kind="email"') && html.includes("data-clamped"), "the email body is clamped");
  check(html.includes("Show full message") && html.includes('aria-expanded="false"'), "the body offers Show full message");
  check(html.includes("&lt;b&gt;not markup&lt;/b&gt;") && !html.includes("<b>not markup</b>"), "the body is plain text");
  check(html.includes("Line one.") && (html.match(/Line one\./g) ?? []).length === 30, "the card carries the whole body, not the 280-character cut");
  check(html.includes('data-outside-domain="1"') && html.includes("1 recipient is outside your company domain"), "one outside recipient is flagged");
  check(!/<dt><bdi>Body<\/bdi><\/dt>/.test(html), "the body is not repeated as a field");
  check(!/>\s*(Approve|Deny)\s*</.test(html), "still no approve or deny in chat");

  const sent = parseStagedRow({ id: ID, tool: "connected_effect", status: "approved", createdAt: 1, decidedAt: 2, result: { ok: true }, input })!;
  const sentHtml = renderToStaticMarkup(
    createElement(StagedSourceContext.Provider, { value: sourceWith([sent]) }, createElement(TurnStagedCards, { toolEntries: [result(`{"staged":true,"actionId":"${ID}"}`)], density: "full" })),
  );
  check(sentHtml.includes(">Sent<") && !sentHtml.includes("data-outside-domain"), `an applied send reads Sent: ${sentHtml}`);
  check(!sentHtml.includes("data-staged-body-toggle") && !sentHtml.includes("data-clamped"), "a short body has no toggle and no clamp");
  check(html.includes('class="turncard-message-box"'), "the padding sits on the box, not the clamped text");
}

// Unconfirmed execution receipts retain the exact staged arguments and destination, not a preview.
{
  const args = '{"body":"<script>alert(1)</script>","nested":{"value":"full input"}}';
  const custom = parseStagedRow({
    id: ID, tool: "custom_mcp_effect", status: "approved", createdAt: 1, decidedAt: 2,
    result: { ok: false, code: "uncertain" },
    input: { connection_id: "connection", connection_name: "Example", endpoint_host: "tools.example.test", tool: "send", snapshot_revision: 1, args },
  })!;
  const connected = parseStagedRow({
    id: ID, tool: "connected_effect", status: "denied", createdAt: 1, decidedAt: 2,
    result: { ok: false, retry: true },
    input: { slug: "send", toolkit: "mail", effect: "send", connection_id: "connection", account: "ops@example.test", args },
  })!;
  for (const [write, destination] of [[custom, "tools.example.test"], [connected, "ops@example.test"]] as const) {
    const html = renderToStaticMarkup(createElement(HomeToolReceipt, { write }));
    const summary = html.split("</summary>")[0];
    check(html.includes("<details") && html.includes("Tool execution unconfirmed"), "the receipt discloses the independent execution warning");
    check(html.includes("<dt>Destination</dt>") && html.includes(destination), "the receipt identifies the staged destination");
    check(html.includes("<dt>Arguments</dt>") && html.includes("&lt;script&gt;alert(1)&lt;/script&gt;") && html.includes("full input"), "the receipt exposes all staged arguments as escaped text");
    check(!summary.includes("full input") && !summary.includes("&lt;script&gt;"), "the collapsed summary does not expose the input");
    check(!html.includes("<script>") && !html.includes("data-staged-review"), "the receipt does not execute markup or offer another decision");
  }
}

{
  const input = { connection_id: "emw", connection_name: "EMW Wines", endpoint_host: "emw-mcp.simplebuild.site",
    tool: "execute_tool", snapshot_revision: 1, args: JSON.stringify({ tool_id: "catalog.pricing.apply", idempotency_key: "price-chat",
      input: { expiresAt: 1, digest: "d".repeat(64), changes: [["AC01-2015", "BRONZE", 22000, 22100]] } }) };
  const row = { id: ID, tool: "custom_mcp_effect", externalApprovalReceipts: true, createdAt: 1, input };
  const expired = parseStagedRow({ ...row, status: "pending" })!;
  const html = renderToStaticMarkup(createElement(HomeTurnStagedCards, { toolEntries: [], density: "full", source: sourceWith([expired], []), tools: [expired], streaming: false }));
  check(html.includes("Preview expired") && html.includes("AC01-2015") && !/execute_tool|Needs approval/.test(html), "expired chat card identifies its SKU and never asks for approval");
  const app = renderCards([expired], []);
  check(app.includes("Preview expired") && !/data-staged-review|price-chat|execute_tool/.test(app), "an expired app card cannot intercept navigation to a pending decision");
  const incomplete = parseStagedRow({ ...row, status: "pending", input: { ...input, args: JSON.stringify({ tool_id: "catalog.pricing.apply", input: { changes: [] } }) } })!;
  const rejectOnly = renderCards([incomplete]);
  check(rejectOnly.includes("data-staged-review") && rejectOnly.includes("Incomplete price review") && !rejectOnly.includes("Apply prices"), "the shortcut reaches a reject-only request without offering to apply it");
  const source = sourceWith([expired]);
  const snapshot = source.currentDecisions();
  const checking = { ...source, currentDecisions: () => ({ ...snapshot, attempts: new Map([[ID, { phase: "unconfirmed" as const, verb: "approve" as const }]]) }) };
  const chip = renderToStaticMarkup(createElement(StagedChip, { source: checking, token: ID, fallback: null }));
  check(chip.includes("Decision not confirmed") && !chip.includes("Preview expired"), "a lost decision supersedes the clock on an answer chip");
  const lost = renderToStaticMarkup(createElement(HomeTurnStagedCards, { toolEntries: [], density: "full", source: checking, tools: [expired], streaming: false }));
  check(lost.includes("Decision not confirmed") && lost.includes("data-staged-review") && !lost.includes("Needs approval"), "Action required can reach the outstanding status check without inviting a second approval");
  const applied = parseStagedRow({ ...row, status: "approved", result: { ok: true, priceReceipt: { operationId: "ce91e24a-aafe-4d94-aa06-640426949cd9", verified: true, changedPrices: 1 } } })!;
  const receipt = renderToStaticMarkup(createElement(HomeToolReceipt, { write: applied, source: sourceWith([applied]) }));
  check(receipt.includes("Applied and verified") && receipt.includes("Bronze") && !receipt.includes("execute_tool") && !receipt.includes("data-staged-review"), "historical chat prices never capture pending navigation");
}

// Decision and provider outcome remain distinct in the Home receipt.
{
  const input = { slug: "gmail_send", toolkit: "gmail", effect: "send", connection_id: "c", account: "a@b.test", args: JSON.stringify({ subject: "Exact sent input" }) };
  const approved = parseStagedRow({ id: ID, tool: "connected_effect", status: "approved", createdAt: 1, input })!;
  const unconfirmed = renderToStaticMarkup(createElement(HomeToolReceipt, { write: approved, source: sourceWith([approved]) }));
  check(unconfirmed.includes("Approval recorded") && unconfirmed.includes("Tool execution unconfirmed"), "approval without provider success remains unconfirmed");
  check(unconfirmed.includes("Check again") && !unconfirmed.includes(">Sent<"), "unconfirmed receipt offers a read without claiming a send");
  const sent = { ...approved, result: { ok: true } };
  const sentHtml = renderToStaticMarkup(createElement(HomeToolReceipt, { write: sent, source: sourceWith([sent]) }));
  check(sentHtml.includes("Approval recorded") && sentHtml.includes(">Sent<") && !sentHtml.includes("Check again"), "explicit provider success records the send separately");
  check(sentHtml.includes("Exact sent input") && sentHtml.includes("a@b.test"), "the terminal receipt retains the reviewed input and destination");
}

// Durable uncertainty survives a reload and keeps the exact destination reviewable.
{
  const renderHome = (write: StagedWrite, source = sourceWith([write])) => renderToStaticMarkup(
    createElement(HomeTurnStagedCards, { toolEntries: [], density: "full", source, tools: [write], streaming: false }),
  );
  const connected = parseStagedRow({
    id: ID, tool: "connected_effect", status: "pending", createdAt: 1,
    result: { ok: false, code: "uncertain", retry: true },
    input: { slug: "gmail_send", toolkit: "gmail", effect: "send", connection_id: "c", account: "owner@example.test", args: "{\"body\":\"example\"}" },
  })!;
  const html = renderHome(connected);
  check(html.includes("owner@example.test") && html.includes("Tool execution unconfirmed"), "pending connected request shows account and provider uncertainty");
  check(html.includes("Review request") && html.includes("Check again") && html.includes("The provider may have acted."), "uncertain request stays inspectable and offers a read");
  check(!html.includes("Needs approval") && !html.includes("This tool is paused"), "uncertainty is not presented as a fresh approval");
  const custom = parseStagedRow({
    id: ID, tool: "custom_mcp_effect", status: "pending", createdAt: 1,
    input: { connection_id: "c", connection_name: "Example", endpoint_host: "tools.example.test:8443", tool: "send", snapshot_revision: 1, args: "{}" },
  })!;
  check(renderHome(custom).includes("tools.example.test:8443"), "fresh custom MCP request shows the exact host");
  const source = sourceWith([connected]);
  const state = source.currentDecisions();
  const localSource = { ...source, currentDecisions: () => ({ ...state, attempts: new Map([[ID, { phase: "unconfirmed" as const, verb: "approve" as const }]]) }) };
  const both = renderHome(connected, localSource);
  check(both.includes("Decision not confirmed") && both.includes("Tool execution unconfirmed"), "local decision and provider uncertainty remain separate");
}

// CAD-2463 QA: an attachment chip's tooltip is the full id, named or not.
{
  const id = "chf-121800f2fb54c8d375f53e115e0a4909";
  const sources = turnSources([call(`chat_attachment_read {"id":"${id}"}`)], new Map([[id, "Quote Q-0140.pdf"]]));
  const named = sourcesHtml({ sources, artifacts: [] });
  check(named.includes("<bdi>Quote Q-0140.pdf</bdi>") && named.includes(`title="${id}"`), `the named chip keeps the full id in its tooltip: ${named}`);
  const bare = sourcesHtml({ sources: turnSources([call(`chat_attachment_read {"id":"${id}"}`)]), artifacts: [] });
  check(bare.includes("<bdi>chf-121800f2…</bdi>") && bare.includes(`title="${id}"`), "the short-id chip keeps the full id in its tooltip");
}

// Workspace skill draft cards in chat: Review / View draft / Inspect, live status transitions, never inline Approve/Deny.
{
  const entries: ThreadEntry[] = [
    call('workspace_skill_draft {"name":"weekly-report"}'),
    result(
      JSON.stringify({
        created: true,
        skill: {
          name: "weekly-report",
          latest_revision: 1,
          latest_digest: "sha-1",
          description: "Summarize weekly board progress.",
          approved_revision: null,
        },
        revision: { revision: 1, digest: "sha-1" },
      }),
    ),
  ];
  check(
    renderToStaticMarkup(createElement(TurnSkillDraftCards, { toolEntries: entries, density: "full" })) === "",
    "without SkillDraftReviewContext, no skill draft card renders",
  );
  const renderSkill = (writable: boolean, entriesIn: readonly ThreadEntry[], map: ReadonlyMap<string, SkillDraftLiveState> = new Map()) => {
    const source: SkillDraftReviewSource = {
      writable,
      openSkill: () => {},
      subscribe: () => () => {},
      getSnapshot: () => map,
    };
    return renderToStaticMarkup(
      createElement(
        SkillDraftReviewContext.Provider,
        { value: source },
        createElement(TurnSkillDraftCards, { toolEntries: entriesIn, density: "full" }),
      ),
    );
  };
  check(renderSkill(true, [call("wiki_list"), result("[]")]) === "", "turns without skill drafts render nothing");

  const ownerDraft = renderSkill(true, entries);
  check(
    ownerDraft.includes('data-kind="skill-draft"') &&
      ownerDraft.includes('data-skill-name="weekly-report"') &&
      ownerDraft.includes('data-skill-state="draft"') &&
      ownerDraft.includes("Draft · rev 1") &&
      ownerDraft.includes("data-skill-review") &&
      ownerDraft.includes(">Review<"),
    `owner pending draft renders Review card: ${ownerDraft}`,
  );
  check(
    !/button[^>]*>\s*(Approve|Deny|Reject|Accept)\b/i.test(ownerDraft) && !/data-(decide|approve|deny)/.test(ownerDraft),
    "chat skill draft card never exposes inline Approve or Deny controls",
  );

  const memberDraft = renderSkill(false, entries);
  check(
    memberDraft.includes("data-skill-review") &&
      memberDraft.includes(">View draft<") &&
      memberDraft.includes("Ask a workspace owner to review and approve it."),
    `member pending draft renders View draft copy: ${memberDraft}`,
  );

  const summary = (extra: Partial<WorkspaceSkillSummary>): WorkspaceSkillSummary => ({
    name: "weekly-report",
    description: "Summarize weekly board progress.",
    latest_revision: 1,
    latest_digest: "sha-1",
    approved: null,
    created_by: "usr_owner",
    created_at: 1_790_000_000_000,
    updated_at: 1_790_000_000_000,
    ...extra,
  });

  const approvedHtml = renderSkill(
    true,
    entries,
    new Map([["weekly-report", summary({ approved: { revision: 1, digest: "sha-1", at: 1_790_000_100_000, by: "usr_owner" } })]]),
  );
  check(
    approvedHtml.includes('data-skill-state="approved"') &&
      approvedHtml.includes("Approved · rev 1") &&
      approvedHtml.includes(">Inspect<"),
    `approved draft updates card to Approved + Inspect: ${approvedHtml}`,
  );

  const supersededHtml = renderSkill(
    true,
    entries,
    new Map([["weekly-report", summary({ latest_revision: 2, latest_digest: "sha-2" })]]),
  );
  check(
    supersededHtml.includes('data-skill-state="superseded"') && supersededHtml.includes("Draft · rev 2"),
    `newer revision transitions card to superseded Draft rev 2: ${supersededHtml}`,
  );

  const deletedHtml = renderSkill(true, entries, new Map([["weekly-report", "deleted"]]));
  check(
    deletedHtml.includes('data-skill-state="deleted"') &&
      deletedHtml.includes(">Removed<") &&
      !deletedHtml.includes("data-skill-review"),
    `deleted skill updates card to Removed without review button: ${deletedHtml}`,
  );

  // CAD-2928: advisory target_profiles shows Suggested for line without introducing inline Approve/Deny buttons.
  const targetedEntries: ThreadEntry[] = [
    call('workspace_skill_draft {"name":"ledger-check","target_profiles":["bookkeeper"]}'),
    result(
      JSON.stringify({
        created: true,
        skill: {
          name: "ledger-check",
          latest_revision: 1,
          latest_digest: "sha-l1",
          description: "Check ledger entries.",
          approved_revision: null,
        },
        revision: { revision: 1, digest: "sha-l1" },
      }),
    ),
  ];
  const targetedHtml = renderSkill(true, targetedEntries);
  check(
    targetedHtml.includes('data-skill-targets="bookkeeper"') &&
      targetedHtml.includes("Suggested for") &&
      targetedHtml.includes("bookkeeper") &&
      !/button[^>]*>\s*(Approve|Deny|Reject|Accept)\b/i.test(targetedHtml),
    `advisory target_profiles renders safely without inline approval controls: ${targetedHtml}`,
  );
}

// CAD-3012 / CAD-3016: ToolDecisionDivider renders right-aligned app-labeled receipt chips (button when inspectable, span otherwise).
{
  const aid = "4a81243af860a55843a318de4a86cf33";
  const baseEntry: ThreadEntry = {
    seq: 1,
    role: "system",
    kind: "tool_approval_decision",
    message: `decision:${aid}`,
    text: "Tool decision recorded.",
  };
  const decidedAt = Date.UTC(2026, 11, 4, 18, 48);
  const expectedTime = new Date(decidedAt).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false });
  const writeApproved = parseStagedRow({
    id: aid,
    tool: "app_call",
    app: "Accounting",
    title: "Add 40 records together",
    status: "approved",
    createdAt: decidedAt - 1000,
    decidedAt,
    changes: [],
    result: { ok: true },
    input: { app: "accounting", operation: "records.batch", args: {} },
  })!;
  const staticHtml = renderToStaticMarkup(createElement(ToolDecisionDivider, { entry: baseEntry, write: writeApproved }));
  check(
    staticHtml.includes("justify-end") &&
      staticHtml.includes('data-chat-message="user"') &&
      staticHtml.includes('data-decision-pill="ok"') &&
      staticHtml.includes("Approved") &&
      staticHtml.includes("Accounting") &&
      staticHtml.includes("Add 40 records together") &&
      staticHtml.includes(expectedTime) &&
      staticHtml.includes("<span") &&
      !staticHtml.includes("<button") &&
      !staticHtml.includes("data-tool-decision-receipt"),
    `non-inspectable app_call renders right-aligned span with app, title, and time: ${staticHtml}`,
  );

  const inspectableHtml = renderToStaticMarkup(
    createElement(ToolDecisionDivider, { entry: baseEntry, write: writeApproved, onInspect: () => {} }),
  );
  check(
    inspectableHtml.includes("<button") &&
      inspectableHtml.includes('data-decision-pill="ok"') &&
      inspectableHtml.includes('title="View details"') &&
      inspectableHtml.includes("decision-pill-chevron"),
    `inspectable app_call renders button with chevron and title: ${inspectableHtml}`,
  );

  const failedHtml = renderToStaticMarkup(
    createElement(ToolDecisionDivider, {
      entry: {
        ...baseEntry,
        payload: { decision: "approved", tool: "app_call", action_id: aid, outcome: "failed", error_code: "record_exists" },
      },
      onInspect: () => {},
    }),
  );
  check(
    failedHtml.includes('data-decision-pill="fail"') &&
      failedHtml.includes("Approved — failed (Already exists)") &&
      !failedHtml.includes("<button"),
    `failed payload humanizes record_exists as non-interactive span: ${failedHtml}`,
  );

  const rejectedHtml = renderToStaticMarkup(
    createElement(ToolDecisionDivider, {
      entry: { ...baseEntry, payload: { decision: "rejected", tool: "app_call", action_id: aid } },
    }),
  );
  check(
    rejectedHtml.includes('data-decision-pill="muted"') && rejectedHtml.includes("Rejected"),
    `rejected payload renders muted pill: ${rejectedHtml}`,
  );

  const legacyHtml = renderToStaticMarkup(createElement(ToolDecisionDivider, { entry: baseEntry }));
  check(
    legacyHtml.includes('data-decision-pill="muted"') &&
      legacyHtml.includes("Tool decision recorded.") &&
      !legacyHtml.includes('data-chat-message="user"') &&
      !legacyHtml.includes("<button"),
    `legacy payload keeps right-aligned non-interactive fallback: ${legacyHtml}`,
  );
}

console.log("turnRichCards: ok");
