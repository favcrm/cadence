/** CAD-2475: view_ref parsing (agenticos-v2 fixtures), the card, its auto-open, and the canvas tab fixes. */
import { createElement } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { LocaleProvider } from "../src/lib/locale";
import { HireBlock, WriteGate } from "../src/features/auth/WriteGate";
import { appViewId, appViewRef, appViewTitle } from "../src/features/canvas/appView";
import { canvasSnapshot, closeDrawer, closeTab, feedCanvas, openAppView, patchAppViewRoute, resetCanvas, setAppViewEditable, type FeedView } from "../src/features/canvas/canvasStore";
import { declaredViewCard } from "../src/features/canvas/viewParams";
import { feedParts } from "../src/features/canvas/feed";
import { HOME_VIEW_SCOPE, parseViewRef, viewCardAppView, viewHere } from "../src/features/home/chatCards";
import { asEntry, mergePage, threadItems } from "../src/features/home/thread";
import { ViewCard, ViewScopeContext, viewState } from "../src/features/home/ViewCard";
import { claimPendingAudioHandoff, resetPendingAudioHandoffs } from "../src/features/workspace-apps/screen/pendingAudioHandoff";

export {};
declare function require(name: string): any;
declare const process: { cwd(): string; exit(code: number): never };

const read = (name: string): any =>
  JSON.parse(require("fs").readFileSync(`${process.cwd()}/tests/fixtures/chat-cards/${name}.json`, "utf8"));
const check = (ok: boolean, what: string): void => {
  if (!ok) throw new Error(what);
};
const equal = (actual: unknown, expected: unknown, what: string): void => {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`${what}: expected ${e}, got ${a}`);
};
const entryOf = (raw: Record<string, unknown>, extra: Record<string, unknown> = {}) => {
  const e = asEntry({ seq: 1, ...raw, ...extra });
  check(e !== null, "entry");
  return e!;
};

// Parser: the valid fixture, then every invalid case.
const valid = read("view-ref");
const model = parseViewRef(entryOf(valid));
equal(model, { app: "crm", appLabel: "CRM", installId: "install_crm", screenTag: "crm", section: "customers", recordId: "cust-0001", title: "Ada Example" }, "valid fixture");
const noRecord = JSON.parse(JSON.stringify(valid));
delete noRecord.payload.record_id;
equal(parseViewRef(entryOf(noRecord))?.recordId, null, "record_id may be absent");
noRecord.payload.record_id = null;
equal(parseViewRef(entryOf(noRecord))?.recordId, null, "record_id may be null");
const invalid = read("view-ref-invalid") as { case: string; entry: Record<string, unknown> }[];
// Every case but one is rejected by the parser. "unknown entry key" is the exception, by design:
// the thread wire (`asEntry`) keeps role, kind, text and payload only, for every card kind, so an
// extra entry key never reaches a parser or the page. It is asserted on its own below.
for (const { case: name, entry } of invalid) {
  if (name === "unknown entry key") continue;
  equal(parseViewRef(entryOf(entry)), null, `invalid fixture is rejected: ${name}`);
}
const withExtraKey = invalid.find((c) => c.case === "unknown entry key")!.entry;
check("html" in withExtraKey && !("html" in entryOf(withExtraKey)), "the wire drops the unknown entry key");
check(!renderToStaticMarkup(createElement(LocaleProvider, null, createElement(ViewCard, { entry: entryOf(withExtraKey) }))).includes("<b>x</b>"), "the dropped key is never rendered");
for (const [what, mutate] of [
  ["operator role", (e: any) => { e.role = "operator"; }],
  ["control character in the title", (e: any) => { e.payload.title = "a\u0007b"; }],
  ["empty title", (e: any) => { e.payload.title = ""; }],
  ["app with a slash", (e: any) => { e.payload.app = "crm/x"; }],
] as const) {
  const bad = JSON.parse(JSON.stringify(valid));
  mutate(bad);
  equal(parseViewRef(entryOf(bad)), null, `rejects ${what}`);
}

// The card opens the canvas tab: Home uses the default context, the app pane its own for its install.
const home = viewCardAppView(model!);
equal([home?.installId, home?.contextId, home?.route, home?.title, home?.appLabel, home?.fromCard], ["install_crm", "default", { section: "customers", view: "list", record_id: "cust-0001", segment_id: null }, "Ada Example", "CRM", true], "home ref");
equal(viewCardAppView(model!, { installId: "install_crm", contextId: "ctx_7" })?.contextId, "ctx_7", "pane context");
equal(viewCardAppView(model!, { installId: "other", contextId: "ctx_7" })?.contextId, "default", "another install keeps the default");
equal(viewCardAppView({ ...model!, screenTag: "Crm_Mount" }), null, "a tag the frame refuses is not openable");

// Card states.
equal([viewState("ok", true, "showing"), viewState("ok", true, "closed"), viewState("denied", true, "showing"), viewState("missing", true, "closed"), viewState("ok", false, "closed"), viewState("ok", true, "moved"), viewState("ok", true, "here"), viewState("denied", true, "here")], ["showing", "closed", "denied", "missing", "missing", "moved", "here", "denied"], "states");
// CAD-2512: the same-app decision is the install match and a pane that can move its page.
const showHere = () => {};
check(viewHere(model!, { installId: "install_crm", contextId: "c", showHere }) && !viewHere(model!, { installId: "other", contextId: "c", showHere }) && !viewHere(model!, { installId: "install_crm", contextId: "c" }) && !viewHere(model!, HOME_VIEW_SCOPE), "same app, with a page to move");

// Render: hostile title stays plain text, truncation hooks are present, a bad payload is the text line.
resetCanvas("c", "k", "home");
const hostile = `<img src=x onerror=alert(1)> ${"W".repeat(120 - 30)}`.slice(0, 120);
const hostileEntry = JSON.parse(JSON.stringify(valid));
hostileEntry.payload.title = hostile;
hostileEntry.payload.app_label = `<b>${"L".repeat(54)}`.slice(0, 60);
const render = (raw: any) => renderToStaticMarkup(createElement(LocaleProvider, null, createElement(ViewCard, { entry: entryOf(raw) })));
const html = render(hostileEntry);
check(!html.includes("<img") && html.includes("&lt;img"), "title markup is escaped");
check(!html.includes("<b>"), "app label markup is escaped");
check(html.includes("viewcard-title") && html.includes("viewcard-place") && html.includes("data-view-open"), "title and place truncate; closed card has the Open button");
check(render(valid).includes("data-view-state=\"closed\""), "closed state");
const bad = JSON.parse(JSON.stringify(valid));
bad.payload.url = "https://example.test";
check(!render(bad).includes("data-view-open") && render(bad).includes("chatcard-line"), "malformed payload is the text line");
const showing = appViewRef({ ...home, title: home!.title });
openAppView(showing);
check(render(valid).includes("data-view-state=\"showing\"") && !render(valid).includes("data-view-open"), "showing state has no Open button");

// The thread path: view_ref is a card item of its turn.
const state = mergePage(null, {
  thread: { id: "t" },
  entries: [
    { seq: 1, role: "operator", kind: "message", text: "show Ada", message: "m1" },
    { seq: 2, role: "agent", kind: "view_ref", message: "m1", ...valid },
    { seq: 3, role: "operator", kind: "message", text: "again", message: "m2" },
    { seq: 4, role: "agent", kind: "view_ref", message: "m2", ...valid },
  ],
});
const items = threadItems(state);
check(items.filter((i) => i.type === "view").length === 2, "view_ref becomes a view item");

// Auto-open: history never opens; a live card of an operator turn opens once per turn; a close sticks; manual-only mode never auto-opens.
const live = (autoOpen: boolean | undefined, liveAfter: number, from: number) => {
  const parts = feedParts(items.slice(0, from), liveAfter, null);
  feedCanvas({ conversation: "c", surface: "home", composerKey: "k", autoOpen, ...parts });
};
resetCanvas("c", "k", "home");
live(undefined, 4, 2);
equal([canvasSnapshot().tabs.length, canvasSnapshot().open], [0, false], "history card opens nothing");
resetCanvas("c", "k", "home");
live(false, 0, 2);
equal([canvasSnapshot().tabs.length, canvasSnapshot().open], [0, false], "manual-only mode never auto-opens");
resetCanvas("c", "k", "home");
live(undefined, 0, 2);
const id = appViewId(home!);
equal([canvasSnapshot().tabs.map((t) => t.id), canvasSnapshot().active, canvasSnapshot().open], [[id], id, true], "live card of an operator turn opens its tab");
closeTab(id);
live(undefined, 0, 2);
equal(canvasSnapshot().open, false, "an idempotent feed pass does not reopen a closed tab");
// A second card in the same turn does not open another tab; the next turn's card does.
resetCanvas("c", "k", "home");
const other = viewCardAppView({ ...model!, recordId: "cust-0002" })!;
const card = (key: string, ref: typeof other, turn: string) => ({ key, ref, live: true, operatorTurn: true, turn });
feedCanvas({ conversation: "c", surface: "home", composerKey: "k", cards: [], working: null, turn: "m1", views: [card("a", home!, "m1"), card("b", other, "m1")] });
equal(canvasSnapshot().tabs.map((t) => t.id), [id], "one auto-open per operator turn");
feedCanvas({ conversation: "c", surface: "home", composerKey: "k", cards: [], working: null, turn: "m2", views: [card("a", home!, "m1"), card("b", other, "m1"), card("c", other, "m2")] });
equal([canvasSnapshot().tabs.length, canvasSnapshot().active], [2, appViewId(other)], "the next operator turn opens again");

// Personal Home opens only its first live requested app view, even with placement.
resetCanvas("c", "k", "home");
const personalView = (key: string, turn: string, project: string) =>
  ({ ...card(key, { ...home!, route: { ...home!.route, params: { project } } }, turn), placement: "tab" as const });
const first = personalView("first", "m1", "platform");
const repeat = personalView("repeat", "m1", "later-in-reply");
const second = personalView("second", "m2", "mobile");
feedCanvas({ conversation: "c", surface: "home", composerKey: "k", cards: [], working: null, turn: "m3", views: [personalView("default-1", "m3", "platform")] });
feedCanvas({ conversation: "c", surface: "home", composerKey: "k", cards: [], working: null, turn: "m4", views: [personalView("default-2", "m4", "mobile")] });
equal(canvasSnapshot().tabs.find((tab) => tab.id === id)?.app?.route.params, { project: "mobile" }, "the default feed also applies the newer route");
resetCanvas("c", "k", "home");
const personal = (views: FeedView[], turn: string) =>
  feedCanvas({ conversation: "c", surface: "home", composerKey: "k", cards: [], working: null, turn, views, autoOpen: "views", pendingDismissal: [] });
personal([{ ...first, operatorTurn: false }, { ...repeat, live: false }], "m1");
equal(canvasSnapshot().open, false, "unsolicited and historical views stay manual");
const requested = personalView("requested", "m1", "platform");
personal([requested, personalView("another", "m1", "later-in-reply")], "m1");
equal(canvasSnapshot().tabs.map((tab) => tab.app?.route.params), [{ project: "platform" }], "the first app view keeps its own scope");
personal([requested, second], "m2");
equal(canvasSnapshot().tabs.map((tab) => tab.app?.route.params), [{ project: "mobile" }], "a later request replaces the scope without adding a tab");
setAppViewEditable(id, true);
personal([personalView("edit", "m3", "ignored"), { ...card("substitute", other, "m3"), placement: "tab" }], "m3");
equal([canvasSnapshot().tabs[0].app?.editable, canvasSnapshot().tabs[0].app?.route.params], [true, { project: "mobile" }], "automatic opening does not reset the editing tab");
equal(canvasSnapshot().tabs.length, 1, "skipping an editable view does not open the reply's second card");
closeTab(id);
personal([personalView("closed", "m3", "ignored")], "m3");
equal(canvasSnapshot().open, false, "dismissing Canvas prevents a late view in that turn from reopening it");
resetCanvas("c", "k", "home");
personal([], "pending");
closeDrawer();
personal([personalView("browser-dismissed", "pending", "ignored")], "pending");
equal(canvasSnapshot().open, false, "closing Browser-only Canvas also dismisses a pending view");

resetCanvas("c", "k", "home");
feedCanvas({ conversation: "c", surface: "home", composerKey: "k", cards: [], working: null, turn: "pending" });
closeDrawer();
feedCanvas({ conversation: "c", surface: "home", composerKey: "k", cards: [], working: null, turn: "pending", views: [personalView("legacy-browser", "pending", "legacy")] });
equal(canvasSnapshot().open, true, "a legacy host's Browser-only close does not dismiss its pending Canvas view");

resetCanvas("c", "k", "home");
openAppView(home);
setAppViewEditable(id, true);
personal([], "external-turn");
closeDrawer();
personal([card("new-target", other, "later-request")], "later-request");
equal(canvasSnapshot().active, appViewId(other), "an unrelated hidden edit tab does not block a new requested view");
equal(canvasSnapshot().tabs.find((tab) => tab.id === id)?.app?.editable, true, "the hidden edited tab is preserved");

// Closing the last app tab records the same pending requests as closing the drawer.
resetCanvas("c", "k", "home");
openAppView(home);
feedCanvas({ conversation: "c", surface: "home", composerKey: "k", cards: [], working: null, turn: null, pendingDismissal: ["canceled", "m2"], autoOpen: "views" });
closeTab(id);
personal([second], "m2");
equal(canvasSnapshot().open, false, "a retained canceled request does not let a pending view reopen the last closed tab");
personal([second, personalView("after-dismissal", "m3", "new")], "m3");
equal(canvasSnapshot().tabs.map((tab) => tab.app?.route.params), [{ project: "new" }], "a request sent after closing the last tab can reopen Canvas");

// D4: the tab title follows in-frame navigation.
resetCanvas("c", "k", "app");
openAppView(home);
const tabId = appViewId(home!);
patchAppViewRoute(tabId, { record_id: "cust-0002", segment_id: null });
equal(canvasSnapshot().tabs[0].title, "cust-0002", "title follows to the record now shown");
patchAppViewRoute(tabId, { record_id: "cust-0001", segment_id: null });
equal(canvasSnapshot().tabs[0].title, "Ada Example", "back on the opened record, the opened title");
patchAppViewRoute(tabId, { record_id: null, segment_id: null });
equal(canvasSnapshot().tabs[0].title, "customers", "a list shows the section");
equal(appViewTitle(tabId, "Ada Example", home!.route), "Ada Example", "unchanged route keeps the title");

// CAD-2512: the card reopens its own route; a tab that moved away reads Opened.
resetCanvas("c", "k", "app");
openAppView(home);
patchAppViewRoute(tabId, { record_id: "cust-0002", segment_id: null });
check(render(valid).includes("data-view-state=\"moved\"") && render(valid).includes("Opened") && render(valid).includes("data-view-open"), "a moved tab reads Opened, with the Open button");
openAppView(home);
equal([canvasSnapshot().tabs[0].app?.route.record_id, canvasSnapshot().tabs[0].title], ["cust-0001", "Ada Example"], "the card resets the tab to its own record");
check(render(valid).includes("data-view-state=\"showing\""), "back on its record the card reads Open");

// CAD-2512: in the app's own pane the card moves the live page and opens no canvas tab.
const moves: unknown[] = [];
const pane = { installId: "install_crm", contextId: "ctx_7", showHere: (route: unknown) => moves.push(route) };
const hereHtml = renderToStaticMarkup(createElement(LocaleProvider, null, createElement(ViewScopeContext.Provider, { value: pane }, createElement(ViewCard, { entry: entryOf(valid) }))));
check(hereHtml.includes("data-view-state=\"here\"") && hereHtml.includes("Shown in CRM") && hereHtml.includes("data-view-here") && !hereHtml.includes("data-view-open"), "same-app card reads Shown in <App>");
resetCanvas("c", "k", "app");
const herePart = feedParts(items.slice(0, 2), 0, null, pane);
equal(herePart.views.map((v) => v.here), [true], "same-app card is marked here");
feedCanvas({ conversation: "c", surface: "app", composerKey: "k", showHere: pane.showHere, ...herePart });
equal([moves, canvasSnapshot().tabs.length, canvasSnapshot().open], [[{ section: "customers", view: "list", record_id: "cust-0001", segment_id: null }], 0, false], "live same-app card moves the page, no tab");
resetCanvas("c", "k", "app");
const otherPart = feedParts(items.slice(0, 2), 0, null, { installId: "other", contextId: "c", showHere: pane.showHere });
equal(otherPart.views.map((v) => v.here), [undefined], "another app's card keeps the canvas");

// CAD-2555: a declared view with params (agenticos-v2 AOS-681 fixtures, copied verbatim).
resetCanvas("c", "k", "app");
const withParams = read("view-ref-params");
const paramsModel = parseViewRef(entryOf(withParams));
equal(paramsModel, { app: "books", appLabel: "Books", installId: "install_books", screenTag: "books", section: "reports", recordId: "pnl", title: "Profit and loss", view: "pnl", viewLabel: "Profit and loss", params: { from: "2026-01-01", to: "2026-03-31" } }, "view-ref-params fixture parses");
equal(parseViewRef(entryOf(valid)), model, "a card without the new keys keeps its exact model");
for (const { case: name, entry } of read("view-ref-params-invalid") as { case: string; entry: Record<string, unknown> }[]) {
  equal(parseViewRef(entryOf(entry)), null, `invalid params fixture is rejected: ${name}`);
}
const viewOnly = JSON.parse(JSON.stringify(withParams));
delete viewOnly.payload.params;
delete viewOnly.payload.view_label;
equal([parseViewRef(entryOf(viewOnly))?.view, parseViewRef(entryOf(viewOnly))?.params], ["pnl", undefined], "view alone is enough");
const emptyParams = JSON.parse(JSON.stringify(withParams));
emptyParams.payload.params = {};
equal(parseViewRef(entryOf(emptyParams))?.params, {}, "an empty params object is accepted");
const paramsRef = viewCardAppView(paramsModel!);
equal([paramsRef?.route, paramsRef?.viewLabel], [{ section: "reports", view: "list", record_id: "pnl", segment_id: null, params: { from: "2026-01-01", to: "2026-03-31" } }, "Profit and loss"], "the card's route and label carry the view");
equal([paramsRef?.viewId, viewCardAppView(model!)?.viewId], ["pnl", undefined], "the card passes its declared view id to the tab (CAD-2710)");
const paramsHtml = render(withParams);
check(paramsHtml.includes("Books · Profit and loss") && paramsHtml.includes("data-view-params") && paramsHtml.includes("1 Jan – 31 Mar 2026"), "the card shows the view label and a compact params line");
check(!render(valid).includes("data-view-params"), "a card without params has no params line");
// The tab opens with the params in its route, and the same view with other params resets it.
openAppView(paramsRef);
const paramsTab = appViewId(paramsRef!);
equal(canvasSnapshot().tabs[0].app?.route.params, { from: "2026-01-01", to: "2026-03-31" }, "the canvas route carries the params");
patchAppViewRoute(paramsTab, { params: { from: "2026-04-01", to: "2026-06-30" } });
equal(canvasSnapshot().tabs[0].app?.route.params, { from: "2026-04-01", to: "2026-06-30" }, "a patch replaces the params");
equal(canvasSnapshot().tabs[0].app?.route.section, "reports", "and keeps the rest of the route");
patchAppViewRoute(paramsTab, { record_id: "pnl", segment_id: null });
equal(canvasSnapshot().tabs[0].app?.route.params, { from: "2026-04-01", to: "2026-06-30" }, "a patch without params keeps them");
check(render(withParams).includes("data-view-state=\"moved\""), "a tab whose params moved reads Opened");
openAppView(paramsRef);
equal(canvasSnapshot().tabs[0].app?.route.params, { from: "2026-01-01", to: "2026-03-31" }, "the card resets the tab's params");
patchAppViewRoute(paramsTab, { params: {} });
check(canvasSnapshot().tabs[0].app?.route.params === undefined, "empty params clear them");

// CAD-2634: the params line wraps to two lines with the full text in a title; the app line stays one line.
const cardParamsHtml = render(withParams);
check(cardParamsHtml.includes("viewcard-params") && /data-view-params="true" title="[^"]+"/.test(cardParamsHtml), "the card's params line carries its full text as a title");
// CAD-2710: two views can share a section and record; the open tab follows the view the card names.
resetCanvas("c", "k", "app");
const viewRef = (view: string, label: string, params: Record<string, string>) => viewCardAppView({ ...model!, view, viewLabel: label, params })!;
openAppView(viewRef("pnl", "P&L", { compare: "prior_year" }));
equal([canvasSnapshot().tabs[0].app?.viewId, canvasSnapshot().tabs[0].app?.viewLabel], ["pnl", "P&L"], "a card's view id and label reach the tab");
openAppView(viewRef("balance", "Balance", { compare: "prior_year" }));
equal([canvasSnapshot().tabs.length, canvasSnapshot().tabs[0].app?.viewId, canvasSnapshot().tabs[0].app?.viewLabel], [1, "balance", "Balance"], "the same tab, another view, same route: its labels follow");
openAppView(viewCardAppView({ ...model!, params: { compare: "prior_year" } })!);
equal([canvasSnapshot().tabs[0].app?.viewId, canvasSnapshot().tabs[0].app?.viewLabel], [undefined, undefined], "a card with no view clears them");
openAppView(viewRef("pnl", "P&L", {}));
patchAppViewRoute(canvasSnapshot().tabs[0].id, { params: { compare: "none" } });
equal(canvasSnapshot().tabs[0].app?.viewId, "pnl", "a params-only change stays in the view");
patchAppViewRoute(canvasSnapshot().tabs[0].id, { record_id: "other" });
equal([canvasSnapshot().tabs[0].app?.viewId, canvasSnapshot().tabs[0].app?.viewLabel], [undefined, undefined], "moving to another record leaves the declared view");
resetCanvas("c", "k", "app");

const readCss = (path: string): string => require("fs").readFileSync(`${process.cwd()}/src/${path}`, "utf8");
const rule = (css: string, selector: string): string => css.slice(css.indexOf(selector)).split("}")[0];
check(rule(readCss("styles.css"), ".viewcard-params {").includes("-webkit-line-clamp: 2"), "card params clamp to two lines");

// CAD-3151: generic app-bundled views[].card (icon, copy, fields, open_view/open_editable + fail-closed WriteGate downgrade + malformed parser safety).
check(declaredViewCard(null, "record") === null, "declaredViewCard rejects non-array views");
check(declaredViewCard([{ id: "record", card: { icon: "bogus", actions: [{ run: "eval_js", label: { en: "Run" } }] } }], "record") === null, "declaredViewCard rejects unknown icon/run");
check(declaredViewCard([{ id: "record", card: { fields: [{ param: "a", label: { en: 123 } }], actions: [{ run: "open_view", label: { en: 42 } }] } }], "record") === null, "declaredViewCard rejects non-string labels");
const sliced = declaredViewCard([{
  id: "record",
  card: {
    icon: "document",
    fields: Array.from({ length: 6 }, (_, i) => ({ param: `p${i}`, label: { en: `P${i}` } })),
    actions: [
      { run: "open_view", label: { en: "One" } },
      { run: "open_editable", label: { en: "Two" } },
      { run: "open_editable", label: { en: "Three" } },
    ],
  },
}], "record");
check(sliced?.fields?.length === 4 && sliced?.actions?.length === 2, "declaredViewCard slices fields to 4 and actions to 2");

async function runActionCardChecks() {
  const { Window } = require("happy-dom");
  const win = new Window({ url: "http://localhost/", settings: { disableIframePageLoading: true } });
  const prev = new Map<string, PropertyDescriptor | undefined>();
  const setGlobal = (name: string, value: unknown) => {
    prev.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
  };
  for (const name of ["window", "document", "location", "Node", "Element", "HTMLElement", "HTMLButtonElement", "SVGElement", "MouseEvent", "Event"]) {
    if (win[name] !== undefined) setGlobal(name, name === "window" ? win : win[name]);
  }
  let getUserMediaCalls = 0;
  let trackStops = 0;
  setGlobal("navigator", {
    mediaDevices: {
      async getUserMedia() {
        getUserMediaCalls += 1;
        return { getTracks: () => [{ stop: () => { trackStops += 1; } }] };
      },
    },
  });
  setGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const origFetch = globalThis.fetch;
  const MM_INSTALL = {
    install_id: "inst_mm_card",
    name: "meeting-minutes",
    title: "Meeting minutes",
    state: "active",
    removed: null,
    digest: "d",
    files: [],
    navigation: {
      section_query: "minutes",
      default_section: "all",
      sections: [{ id: "all", label: "All" }, { id: "new", label: "New meeting" }],
    },
    views: [
      {
        id: "record",
        params: {
          title: {},
          language: { labels: { zh: { en: "Chinese / Cantonese" }, en: { en: "English" } } },
          mode: { labels: { record: { en: "Live recording" }, upload: { en: "Upload audio" } } },
        },
        card: {
          icon: "mic",
          title: { en: "Ready to record" },
          subtitle: { en: "Live speech-to-text with auto-saved draft" },
          fields: [
            { param: "title", label: { en: "Title" } },
            { param: "language", label: { en: "Language" } },
          ],
          actions: [
            { run: "audio_start", label: { en: "Start recording" }, style: "primary", params: { mode: "record" } },
            { run: "open_editable", label: { en: "Upload audio" }, style: "secondary", params: { mode: "upload" } },
          ],
        },
      },
    ],
  };
  globalThis.fetch = (async () => new Response(JSON.stringify(MM_INSTALL), { status: 200 })) as typeof fetch;

  try {
    const React = require("react") as typeof import("react");
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const settle = () => React.act(async () => { for (let i = 0; i < 30; i++) await Promise.resolve(); });
    const click = async (btn: Element | null) => {
      check(btn instanceof HTMLElement, "action button missing");
      await React.act(async () => { btn!.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
      await settle();
    };
    const mmEntry = entryOf({
      role: "agent",
      kind: "view_ref",
      text: "Ready to capture",
      payload: {
        v: 1,
        app: "meeting-minutes",
        app_label: "Meeting minutes",
        install_id: "inst_mm_card",
        screen_tag: "minutes",
        section: "new",
        title: "Product Sync",
        view: "record",
        view_label: "Record meeting",
        params: { title: "Product Sync", language: "zh" },
      },
    });
    const mmTabId = appViewId(viewCardAppView(parseViewRef(mmEntry)!)!);
    const renderCard = async (writeGate: string | null, hireBlock: string | null) => {
      await React.act(async () => {
        root.render(
          React.createElement(
            LocaleProvider,
            null,
            React.createElement(
              WriteGate.Provider,
              { value: writeGate },
              React.createElement(
                HireBlock.Provider,
                { value: hireBlock },
                React.createElement(ViewCard, { entry: mmEntry }),
              ),
            ),
          ),
        );
      });
      await settle();
    };

    resetCanvas("c1", "k", "home");
    resetPendingAudioHandoffs();
    await renderCard(null, null);
    check(host.querySelector(".viewcard-icon svg") !== null, "card icon SVG renders");
    check(Boolean(host.querySelector("[data-view-card-copy]")?.textContent?.includes("Ready to record")), "card copy renders");
    check(host.querySelectorAll("[data-view-fields] .viewcard-field").length === 2, "declared card fields render cleanly");
    check(host.querySelector('[data-view-action="audio_start"]')?.textContent === "Start recording", "audio_start primary button renders");
    check(host.querySelector('[data-view-action="open_editable"]')?.textContent === "Upload audio", "open_editable secondary button renders");

    // Clicking audio_start synchronously calls getUserMedia, parks handoff, and opens Canvas editable with merged params.
    await click(host.querySelector('[data-view-action="audio_start"]'));
    check(getUserMediaCalls === 1, "audio_start triggers synchronous getUserMedia inside click");
    check(Boolean(canvasSnapshot().open && canvasSnapshot().tabs[0]?.app?.editable === true), "audio_start opens editable Canvas tab");
    equal(canvasSnapshot().tabs[0]?.app?.route.params, { title: "Product Sync", language: "zh", mode: "record" }, "action params merge into route");
    const handoff = claimPendingAudioHandoff(mmTabId);
    check(handoff !== null && handoff.language === "zh", "pending audio handoff is parked for the exact tab id with resolved language");
    check(claimPendingAudioHandoff(mmTabId) === null, "pending handoff can only be claimed once");
    (await handoff!.streamPromise).getTracks().forEach((t) => t.stop());
    check(trackStops === 1, "claimed stream tracks can be stopped cleanly");

    // Showing & already editable hides duplicate card action buttons; read-only showing keeps them visible!
    await renderCard(null, null);
    check(host.querySelector("[data-view-action]") === null, "editable showing tab hides card actions");
    setAppViewEditable(mmTabId, false);
    await renderCard(null, null);
    check(host.querySelector('[data-view-action="audio_start"]') !== null, "read-only showing tab still offers declared card action");

    // Fail closed under WriteGate: never calls getUserMedia and opens read-only instead.
    resetCanvas("c1", "k", "home");
    await renderCard("Member cannot write", null);
    await click(host.querySelector('[data-view-action="audio_start"]'));
    check(getUserMediaCalls === 1, "WriteGate must not call getUserMedia");
    check(Boolean(canvasSnapshot().open && canvasSnapshot().tabs[0]?.app?.editable === undefined), "WriteGate degrades audio_start to read-only openAppView");

    await React.act(async () => { root.unmount(); });
    host.remove();
  } finally {
    resetPendingAudioHandoffs();
    globalThis.fetch = origFetch;
    for (const [name, desc] of prev.entries()) {
      if (desc) Object.defineProperty(globalThis, name, desc);
      else delete (globalThis as Record<string, unknown>)[name];
    }
  }
}

void runActionCardChecks().then(
  () => console.log("viewCard checks pass"),
  (err) => {
    console.error(err);
    process.exit(1);
  },
);
