import { recordServices } from "../src/features/workspace-apps/screen/screenServices";
import type { MountReceipt } from "../src/features/workspace-apps/screen/screenLifecycle";
import type { RecordCard } from "../src/features/workspace-apps/screen/screenSlot";
import { translateUiText } from "../src/lib/locale";

declare const require: (name: string) => { readFileSync(path: string, encoding: string): string };

// CAD-2146: the send, content and test-send cards read plainly for both host
// fact shapes, and the prepare-reply validation is unchanged.
const check = (ok: unknown, why: string): void => { if (!ok) throw new Error(why); };
const savedFetch = globalThis.fetch;
const receipt: MountReceipt = {
  mount: `/api/app-screen/${"c".repeat(64)}`, bridge_nonce: "d".repeat(64), generation: 1,
  tag: "crm", action_token: "a".repeat(64), tools: [], host_contract: "screen-records.v1",
  operations: ["sends.approve", "content.approve", "smtp.test-send", "works.review", "catalog.confirm"], navigation: null, install_id: "own-install", context_id: "own-context",
  digest: `sha256:${"e".repeat(64)}`, display_scope_key: "f".repeat(64), display_session_key: "1".repeat(64), remote_images: [],
};

let refusalText = "";
async function card(operation: string, facts: Record<string, unknown>, args: Record<string, unknown> = {}): Promise<RecordCard | string> {
  globalThis.fetch = async () => new Response(JSON.stringify({ confirmation_token: "b".repeat(64), card: { operation, facts } }), { status: 200, headers: { "Content-Type": "application/json" } });
  const services = recordServices(receipt, "own-domain", { current: () => true, refused: () => {}, command: () => {} });
  const plan = await services.planner(operation as never, args);
  refusalText = "text" in plan ? String(plan.text) : "";
  return "recordCard" in plan && plan.recordCard ? plan.recordCard : "refused";
}
const labels = (rows: { label: string }[] | undefined) => (rows ?? []).map(r => r.label).join("|");

async function main(): Promise<void> {
  const freeze = { freeze_id: "freeze-1", exclusion_list_id: null, base: { mode: "segment", segment_id: "seg-9" }, final_count: 1204, max_recipients: 2000, digest: "sha256:aa" };
  // Hosted shape: subject present, binding without a digest, no sender.
  const hosted = await card("sends.approve", { send_id: "send-1", campaign_id: "camp-1", subject: "Hi {{first_name|Friend}}", state: "prepared", content_revision: 2, content_digest: "sha256:bb", send_digest: "sha256:cc", audience: { freeze }, binding: { connection_id: "conn-1", link_revision: 3, state: "live" } });
  check(typeof hosted !== "string", "hosted send card builds");
  if (typeof hosted !== "string") {
    check(hosted.title === "Send to 1,204 people?" && hosted.confirm === "Send to 1,204 people", "send title and button name the count");
    check(labels(hosted.facts) === "Email|Audience|Recipients" && hosted.facts[1].value === "A saved segment", `hosted rows: ${labels(hosted.facts)}`);
    check(hosted.facts[0].value === "Hi {first name}", "merge tag shown without its fallback");
    check(hosted.facts[2].strong === true && hosted.facts[2].value === "1,204" && labels(hosted.details).includes("Segment") && labels(hosted.details).includes("State") && labels(hosted.details).includes("Exclusion list") === false, "recipients stand out");
    check(hosted.note === "This can't be undone.", "irreversible note");
    check(hosted.note === "This can't be undone." && hosted.retry === "If the result is unclear, check its status before trying again.", "irreversible note and plain retry wording");
    check(labels(hosted.details).includes("Send digest") && labels(hosted.details).includes("Binding state"), "technical values stay in details");
  }
  // Native shape: no subject, binding nested with a digest, sender carried when the host has one.
  const native = await card("sends.approve", { send_id: "send-1", campaign_id: "camp-1", state: "prepared", content_revision: 2, content_digest: "sha256:bb", send_digest: "sha256:cc", audience: { freeze }, binding: { binding: { connection_id: "conn-1", link_revision: 3, state: "live", digest: "sha256:dd", sender: { name: "Shop", address: "shop@example.test" } } }, unsubscribe_origin: "https://x.example.test" });
  check(typeof native !== "string" && labels(native.facts) === "Audience|Recipients|From" && native.facts[2].value === "Shop <shop@example.test>", "native rows omit the subject and show the sender when carried");
  const sendWith = (f: Record<string, unknown>) => card("sends.approve", { send_id: "s", content_revision: 2, send_digest: "sha256:cc", audience: { freeze: f } });
  const audienceOf = async (f: Record<string, unknown>) => { const c = await sendWith({ ...freeze, ...f }); return typeof c === "string" ? c : c.facts.find(r => r.label === "Audience")?.value; };
  check(await audienceOf({ base: { mode: "all" } }) === "Everyone who can be emailed", "all, no exclusion");
  const excluded = await sendWith({ ...freeze, base: { mode: "all" }, exclusion_list_id: "ex-1" });
  check(typeof excluded !== "string" && excluded.facts[0].value === "Everyone who can be emailed, except an exclusion list" && excluded.details?.some(r => r.label === "Exclusion list" && r.value === "ex-1"), "exclusion list is stated and kept in details");
  check(await audienceOf({ base: { mode: "segment", segment_id: "seg-9", segment_name: "Pilot" } }) === "Pilot", "segment name");
  check(await audienceOf({ base: { mode: "custom", customer_ids: ["a"] } }) === "1 chosen customer", "one chosen customer");
  check(await audienceOf({ base: { mode: "custom", customer_count: 3 } }) === "3 chosen customers", "customer_count when ids not sent");
  check(await audienceOf({ base: undefined }) === undefined, "no base omits the Audience row");
  check(await sendWith({ ...freeze, final_count: 0 }) === "refused" && refusalText === "No one in this audience can be emailed.", "zero recipients are refused in plain words");
  check(await sendWith({ ...freeze, final_count: -1 }) === "refused", "negative recipients are refused");
  // Validation is unchanged: each required fact still refuses.
  for (const bad of [{ content_revision: undefined }, { send_digest: undefined }, { audience: {} }, { audience: { freeze: { ...freeze, final_count: "9" } } }]) {
    const r = await card("sends.approve", { send_id: "s", content_revision: 2, send_digest: "sha256:cc", audience: { freeze }, ...bad });
    check(r === "refused", "an incomplete frozen send is still refused");
  }
  const content = await card("content.approve", { content: { campaign_id: "camp-1", subject: "Spring", revision: 4, name: "Spring", content_digest: "sha256:ee" } });
  check(typeof content !== "string" && content.title === "Approve this email?" && labels(content.facts) === "Subject|Version" && content.details?.length === 3, "content card");
  const test = await card("smtp.test-send", { content: { campaign_id: "camp-1", revision: 4, name: "Spring" }, binding: { binding: { connection_id: "conn-1", link_revision: 3, state: "live", digest: "sha256:dd" } } });
  check(typeof test !== "string" && test.input?.field === "to_email" && test.facts.length === 0 && labels(test.details) === "Version|Name|Campaign|SMTP connection|Binding revision|Binding state|Binding digest", "test-send card omits what the host did not send");
  // Any other operation keeps its card.
  const other = await card("works.review", { title: "Plan", revision: 3 }, { id: "doc-1", revision: 3 });
  // AOS-870's saved campaign belongs to act_600, not the workspace default.
  // Only the opaque generated token and message ID are normalized in this wire fixture.
  const wire = JSON.parse(require("node:fs").readFileSync("tests/fixtures/aos870-ads-investigation.json", "utf8")) as {
    default_account: string;
    prepare: { operation: "ads.investigation.start"; args: { campaign_id: string } };
    prepared: { confirmation_token: string; card: { operation: string; facts: Record<string, string> } };
    confirmed: { message: string; alias: string; state: string; mode: string; report_receipt: string };
  };
  const { operation, args } = wire.prepare;
  const { facts } = wire.prepared.card;
  let result = wire.confirmed;
  const requests: { url: string; body: Record<string, unknown> }[] = [];
  let preparedFacts: Record<string, unknown> = facts;
  globalThis.fetch = async (input, init) => {
    const url = String(input);
    requests.push({ url, body: JSON.parse(String(init?.body)) });
    const response = url.endsWith("/slot-prepare")
      ? { ...wire.prepared, card: { ...wire.prepared.card, facts: preparedFacts } }
      : result;
    return new Response(JSON.stringify(response), { status: 200, headers: { "Content-Type": "application/json" } });
  };
  const adsServices = recordServices({ ...receipt, operations: [operation] }, "own-domain", { current: () => true, refused: () => {}, command: () => {} });
  const direct = await adsServices.call(operation as never, args);
  check(!direct.ok && requests.length === 0, "investigation cannot run as a plain call");
  for (const mode of [undefined, "write"]) {
    preparedFacts = { ...facts, campaign: args.campaign_id, mode };
    const bad = await adsServices.planner(operation, args);
    check(!("run" in bad) && !("recordCard" in bad), "missing or non-read-only mode cannot yield a confirmable card");
  }
  check(requests.length === 2 && requests.every(r => r.url.endsWith("/slot-prepare")), "invalid cards never reach confirmation");
  preparedFacts = facts;
  const plan = await adsServices.planner(operation, args);
  check("run" in plan && !!plan.recordCard, "read-only investigation produces a host card");
  if ("run" in plan && plan.recordCard) {
    const displayed = Object.fromEntries(plan.recordCard.facts.map(row => [row.label, row.value]));
    check(displayed.Account === facts.account && !displayed.Account.includes(wire.default_account) &&
      displayed.Campaign === facts.campaign &&
      displayed["Start date"] === facts.since && displayed["End date"] === facts.until &&
      displayed.Specialist === facts.specialist && displayed.Mode === "read_only",
      "host card exposes the reviewed scope and read-only specialist");
    check(requests.length === 3 && requests.every(r => r.url.endsWith("/slot-prepare")) &&
      JSON.stringify(requests[2].body.args) === JSON.stringify(args),
      "only the saved campaign is prepared; no confirmation is sent before the host confirms");
    const confirmed = await plan.run();
    check(confirmed.ok && JSON.stringify(confirmed.data) === JSON.stringify(result), "confirmation returns the actual specialist receipt");
    check(requests.length === 4 && requests[3].url.endsWith("/slot-confirm") &&
      requests[3].body.confirmation_token === wire.prepared.confirmation_token &&
      JSON.stringify(requests[3].body.confirmation) === JSON.stringify({ confirmed: true }),
      "host confirmation consumes the prepared token");
  }
  // Stage completion carries the host's message state, not an invented queue success.
  for (const state of ["queued", "failed"]) {
    result = { ...wire.confirmed, state };
    const next = await adsServices.planner(operation, args);
    if (!("run" in next)) throw new Error(`expected a host card for ${state} receipt`);
    const confirmed = await next.run();
    check(confirmed.ok && JSON.stringify(confirmed.data) === JSON.stringify(result),
      `confirmation preserves the host's ${state} message state`);
  }
  for (const code of ["invalid_record", "report_unavailable", "specialist_unavailable", "owner_required"]) {
    globalThis.fetch = async () => new Response(JSON.stringify({ code }), { status: 409, headers: { "Content-Type": "application/json" } });
    const blocked = await adsServices.planner(operation, args);
    check("code" in blocked && blocked.code === code && !("run" in blocked), `preserve the missing prerequisite: ${code}`);
  }
  globalThis.fetch = async () => new Response(null, { status: 500 });
  const unknown = await adsServices.planner(operation, args);
  check("code" in unknown && unknown.code === "unavailable", "transport failures must not become a retryable refusal");
  check(typeof other !== "string" && !other.title && !other.details && labels(other.facts) === "Revision|Title|Revision|Decision", "other operations are untouched");
  // Identical display names must not hide which host-verified tool is being authorized.
  const quote = { tool: "Synthetic lookup", effect: "read", price: { currency: "USD", scale: 6, amount: "0.123456" }, input: { query: "sample" } };
  const args = { slot: "lookup", request_id: "request-1", input: quote.input };
  const first = await card("catalog.confirm", { ...quote, slug: "synthetic.lookup" }, args);
  const second = await card("catalog.confirm", { ...quote, slug: "different.lookup" }, args);
  check(typeof first !== "string" && typeof second !== "string", "catalog confirmations build");
  if (typeof first !== "string" && typeof second !== "string") {
    const firstId = first.facts.find(row => row.label === "Tool ID");
    const secondId = second.facts.find(row => row.label === "Tool ID");
    check(firstId?.value === "synthetic.lookup" && secondId?.value === "different.lookup", "the cards distinguish the exact verified tool IDs");
    check(translateUiText(firstId?.label ?? "", "zh-TW") === "工具 ID", "the tool ID label is translated in zh-TW");
  }
}

main().then(
  () => { globalThis.fetch = savedFetch; console.log("plainConfirmCards: ok"); },
  error => { globalThis.fetch = savedFetch; throw error; },
);
