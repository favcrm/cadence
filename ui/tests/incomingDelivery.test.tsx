import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { LocaleProvider } from "../src/lib/locale";
import { IncomingDeliveryCard } from "../src/features/home/IncomingDeliveryCard";
import { mergePage, threadItems, threadRuns } from "../src/features/home/thread";
import { parseIncomingDeliveryRead } from "../src/features/canvas/incomingDelivery";
import { parseAgentEmailPath } from "../src/features/wiki/AgentEmailPane";
import { readLocation } from "../src/lib/router";

declare function require(name: "fs"): { readFileSync(path: string, encoding: "utf8"): string };
declare const process: { cwd(): string };

const check = (ok: boolean, message: string): void => { if (!ok) throw new Error(message); };
const fixtures: Record<string, { v?: number; delivery?: { endpoint_id: string; id: string } }> =
  JSON.parse(require("fs").readFileSync(`${process.cwd()}/tests/fixtures/incoming-delivery-tools.json`, "utf8"));
for (const name of ["email", "withheld", "webhook"]) {
  const fixture = fixtures[name];
  if (!fixture.delivery) throw new Error(`${name} fixture is missing its delivery`);
  check(parseIncomingDeliveryRead(fixture, fixture.delivery.endpoint_id, fixture.delivery.id) !== null, `${name} canonical fixture is accepted`);
}
check(parseIncomingDeliveryRead(fixtures.unconfirmed, "ep_demo_hook", "wh_0000000000000202") === null, "unconfirmed error is not a delivery");
// Same dated payload the AgenticOS HTTP test compares with actual custody output.
const wikiFixture = JSON.parse(require("fs").readFileSync(`${process.cwd()}/tests/fixtures/agent-email-wiki.json`, "utf8"));
const wikiDelivery = wikiFixture.list.deliveries[0];
const fromWiki = parseIncomingDeliveryRead(
  { v: wikiFixture.list.v, delivery: wikiDelivery, evidence: wikiFixture.evidence },
  wikiDelivery.endpoint_id,
  wikiDelivery.id,
);
check(fromWiki?.delivery.outcome === "unconfirmed" && fromWiki.evidence.text === null, "custody-only mail opens without raw evidence");
const datedAgent = "ap_00000000-0000-4000-8000-000000000001";
const { route } = readLocation(`/wiki/agents/${datedAgent}/emails/${wikiFixture.date}/`, "");
check(route.screen === "wiki" && parseAgentEmailPath(route.path ?? "")?.date === wikiFixture.date, "dated email deep link reaches the virtual Wiki pane");
const delivery = { id: "d1", endpoint_id: "e1", event_id: "ev1", kind: "webhook", endpoint_slug: "inbox", target_kind: "inbox", sender: "<script>sender</script>", subject: null, outcome: "unconfirmed", auth_withheld: false, created_at: 1, routine_id: null, run_id: null, run_status: null, secret: "must-not-appear" };
const thread = mergePage(null, { entries: [{ seq: 1, role: "agent", kind: "incoming_delivery_ref", text: "", payload: { v: 1, delivery } }] });
const item = threadItems(thread)[0];
check(item.type === "incoming_delivery" && threadRuns([item])[0].turn, "delivery is a turn card");
if (item.type !== "incoming_delivery") throw new Error("missing delivery");
const html = renderToStaticMarkup(createElement(LocaleProvider, null, createElement(IncomingDeliveryCard, { entry: item.entry })));
check(html.includes("Delivery unconfirmed") && html.includes("Incoming webhook"), "unconfirmed webhook is not a completed delivery");
check(html.includes("&lt;script&gt;") && !html.includes("<script>") && !html.includes("must-not-appear"), "untrusted content is text and unknown fields are absent");
const read = { v: 1, delivery, evidence: { state: "available", text: "hello", attachments: [{ name: "a.txt", size: 10, key: "secret-key" }], headers: "secret" } };
const parsed = parseIncomingDeliveryRead(read, "e1", "d1");
check(parsed?.evidence.text === "hello" && JSON.stringify(parsed).includes("a.txt") && !JSON.stringify(parsed).includes("secret"), "only public evidence fields survive");
check(parseIncomingDeliveryRead(read, "e1", "other") === null, "mismatched delivery fails closed");
const withheld = parseIncomingDeliveryRead({ ...read, evidence: { ...read.evidence, state: "withheld" } }, "e1", "d1");
check(withheld?.evidence.text === null && withheld.evidence.attachments.length === 0, "withheld evidence cannot leak content");
check(parseIncomingDeliveryRead({ ...read, evidence: { ...read.evidence, attachments: [{ name: "x", size: -1 }] } }, "e1", "d1") === null, "malformed evidence fails closed");
