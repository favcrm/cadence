import { ACTION_MARK, failedCheck, hasEmailCheck, isValidHtmlNumber } from "../src/features/home/formModel";
import {
  answeredBreakdown,
  CHAT_V2_CATALOG,
  filterAndSortRows,
  isChatV2Entry,
  parseChatV2Surface,
  surfaceAnswerKnown,
  wholeShares,
} from "../src/features/home/surfaceModel";
import type { ThreadEntry } from "../src/features/home/thread";

function eq(a: unknown, b: unknown, label: string) {
  const x = JSON.stringify(a);
  const y = JSON.stringify(b);
  if (x !== y) throw new Error(`${label}: got ${x}, want ${y}`);
}

const mkEntry = (createSurface: unknown): ThreadEntry => ({
  seq: 1,
  role: "agent",
  kind: "surface",
  text: "",
  payload: { a2ui: { createSurface } },
});

// Catalog detection and fail-closed parsing.
const breakdownEntry = mkEntry({
  surfaceId: "s-bk",
  catalogId: CHAT_V2_CATALOG,
  components: [
    { id: "root", component: "Column", children: ["t", "bk", "btn"] },
    { id: "t", component: "Text", text: "Budget" },
    { id: "bk", component: "Breakdown", items: { "@path": "/items" }, currency: "USD" },
    {
      id: "btn",
      component: "Button",
      child: "bl",
      action: { event: { name: "save", context: { allocation: { "@path": "/items" } } } },
    },
    { id: "bl", component: "Text", text: "Save" },
  ],
  dataModel: {
    items: [
      { label: "Infra", amount: 300 },
      { label: "Inference", amount: 700 },
    ],
  },
});

eq(isChatV2Entry(breakdownEntry), true, "detects chat-v2 catalog");
eq(isChatV2Entry(mkEntry({ surfaceId: "s-v1", catalogId: "https://a2ui.org/v0_8", components: [] })), false, "ignores non-v2 catalog");
eq(parseChatV2Surface(mkEntry({ surfaceId: "no-root", catalogId: CHAT_V2_CATALOG, components: [{ id: "x", component: "Text" }] })), null, "missing root returns null");

const parsed = parseChatV2Surface(breakdownEntry);
eq(parsed?.id, "s-bk", "parses valid chat-v2 surface");
eq(parsed?.order.map((c) => c.id), ["root", "t", "bk", "btn", "bl"], "walks surface tree in order");

// Whole percentages via largest-remainder sum to 100.
eq(wholeShares([1, 1, 1]), [34, 33, 33], "equal thirds sum to 100");
eq(wholeShares([0, 0]), [0, 0], "zero total gives zeros");
const s3 = wholeShares([123, 456, 789]);
eq(s3.reduce((a, b) => a + b, 0), 100, "arbitrary shares sum to 100");

// Breakdown answer reconstruction & known check.
const answer = `Saved${ACTION_MARK}${JSON.stringify({
  action: {
    name: "save",
    context: {
      allocation: [
        { label: "Infra", amount: 400 },
        { label: "Inference", amount: 600 },
      ],
    },
  },
})}`;
eq(surfaceAnswerKnown(breakdownEntry, answer), true, "known when breakdown answer context matches binding");
eq(surfaceAnswerKnown(breakdownEntry, "plain text without action"), false, "unknown when action payload missing");
eq(
  answeredBreakdown(parsed!, answer),
  {
    items: [
      { label: "Infra", amount: 400 },
      { label: "Inference", amount: 600 },
    ],
    known: true,
  },
  "replays answered breakdown items",
);

// DataTable filtering & sorting.
const rows = [
  { id: "CAD-10", status: "open", points: 5 },
  { id: "CAD-2", status: "done", points: 12 },
  { id: "CAD-1", status: "open", points: 2 },
];
eq(
  filterAndSortRows(rows, "status", "open", "id", true).map((r) => r.id),
  ["CAD-1", "CAD-10"],
  "filters by status and sorts naturally ascending",
);
eq(
  filterAndSortRows(rows, "status", "__all__", "points", false).map((r) => r.points),
  [12, 5, 2],
  "sorts numerically descending",
);

// Custom non-HTML5 form validation helpers.
eq(isValidHtmlNumber("42.5"), true, "decimal number valid");
eq(isValidHtmlNumber("-1e3"), true, "scientific notation valid");
eq(isValidHtmlNumber("12abc"), false, "trailing garbage invalid");
eq(isValidHtmlNumber("Infinity"), false, "Infinity rejected");

eq(
  hasEmailCheck({
    id: "em",
    component: "TextField",
    "@checks": [{ condition: { "@call": "email", args: { value: { "@path": "/em" } } } }],
  }),
  true,
  "detects email check rule",
);

const numField = {
  id: "qty",
  component: "TextField",
  variant: "number",
  value: { "@path": "/qty" },
};
eq(failedCheck(numField, { qty: "abc" }), "Enter a valid number.", "non-HTML5 number field validates grammar");
eq(failedCheck(numField, { qty: "" }), null, "blank optional number field passes");

const emailField = {
  id: "email",
  component: "TextField",
  value: { "@path": "/email" },
  "@checks": [
    {
      condition: { "@call": "email", args: { value: { "@path": "/email" } } },
      message: "Enter a real email.",
    },
  ],
};
eq(failedCheck(emailField, { email: "not-an-email" }), "Enter a real email.", "custom email check rejects bad input");
eq(failedCheck(emailField, { email: "" }), null, "optional email accepts blank");
eq(failedCheck(emailField, { email: "dev@example.com" }), null, "valid email passes");

const dateField = {
  id: "due",
  component: "DateTimeInput",
  enableDate: true,
  enableTime: false,
  min: "2026-12-05",
  value: { "@path": "/due" },
};
eq(failedCheck(dateField, { due: "2026-12-01" }), "Must be on or after 2026-12-05.", "DateTimeInput enforces custom min bound");
eq(failedCheck(dateField, { due: "2026-12-10" }), null, "DateTimeInput accepts valid in-bounds date");
