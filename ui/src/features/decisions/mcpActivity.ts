type Say = (english: string) => string;
type Args = Record<string, unknown>;

type Field = { label: string; value: string; translate?: true; showLabel?: true };
type PriceChange = [sku: string, tier: "RETAIL" | "BRONZE" | "SILVER" | "GOLD", before: number | null, after: number | null];
export const priceLabels = { RETAIL: "Retail", BRONZE: "Bronze", SILVER: "Silver", GOLD: "Gold" };
export type PriceReview = {
  changes: PriceChange[];
  expiresAt: number;
  skus: string[];
  tiers: string[];
  source?: { mode: "refresh" | "rollback"; actionId: string };
  replacedBy?: string;
  receipt?: { operationId: string; verified: boolean; changedPrices: number };
};

export function priceTimeLeft(review: PriceReview, t: Say, now = Date.now()): string {
  const left = review.expiresAt * 1000 - now;
  if (left <= 0) return t("Preview expired");
  if (left < 60_000) return t("Less than a minute left");
  return t("{n} min left").replace("{n}", String(Math.ceil(left / 60_000)));
}

function priceReview(args: Args, input: Args | null): PriceReview | null {
  if (!input || Object.keys(input).length !== 3 || Object.keys(args).length !== 3 ||
    typeof args.idempotency_key !== "string" || !/^[a-zA-Z0-9._:-]{8,160}$/.test(args.idempotency_key) ||
    typeof input.digest !== "string" || !/^[a-f0-9]{64}$/.test(input.digest) ||
    typeof input.expiresAt !== "number" || !Number.isSafeInteger(input.expiresAt) ||
    !Array.isArray(input.changes) || !input.changes.length || input.changes.length > 400) return null;
  const seen = new Set<string>();
  const skus = new Set<string>();
  const tiers = new Set<string>();
  const changes: PriceChange[] = [];
  for (const cell of input.changes) {
    if (!Array.isArray(cell) || cell.length !== 4) return null;
    const [sku, tier, before, after] = cell;
    if (typeof sku !== "string" || !sku || sku.length > 120 || sku.trim() !== sku || /[\p{Cc}\p{Cf}]/u.test(sku) ||
      (tier !== "RETAIL" && tier !== "BRONZE" && tier !== "SILVER" && tier !== "GOLD") ||
      (before === null ? tier === "RETAIL" : !Number.isSafeInteger(before) || before < 0) ||
      (after === null ? tier === "RETAIL" : !Number.isSafeInteger(after) || after <= 0 || after > 100_000_000) ||
      before === after || seen.has(`${sku}:${tier}`)) return null;
    skus.add(sku);
    tiers.add(priceLabels[tier as keyof typeof priceLabels]);
    seen.add(`${sku}:${tier}`);
    changes.push([sku, tier, before, after]);
  }
  return skus.size <= 100 ? { changes, expiresAt: input.expiresAt, skus: [...skus], tiers: [...tiers] } : null;
}

export interface McpActivity {
  operation: string | null;
  title?: string;
  impact?: string;
  effect?: string;
  success?: string;
  completedLabel?: string;
  approveLabel?: string;
  /** Absent for other operations; null means the exact review cannot be shown. */
  priceReview?: PriceReview | null;
  showArguments?: true;
  fields: Field[];
}

const publication: Readonly<Record<string, string>> = { draft: "Draft", published: "Published", archived: "Archived" };
const stock: Readonly<Record<string, string>> = {
  in_stock: "In stock", low_stock: "Low stock", out_of_stock: "Out of stock", untracked: "Untracked stock",
  lt: "Less than", eq: "Equal to", gt: "Greater than", between: "Between",
};

/** Display only. The staged tool and arguments remain the execution source of truth. */
export function describeMcpActivity(host: string, tool: string, args: Args, visible: Say): McpActivity | undefined {
  const broker = tool === "execute_tool" || tool === "read_tool";
  const nested = args.input;
  const operation = !broker ? tool : typeof args.tool_id === "string" && /^[a-zA-Z0-9][\w.:-]{0,159}$/.test(args.tool_id) ? args.tool_id : null;
  const input = !broker ? args : nested && typeof nested === "object" && !Array.isArray(nested) ? nested as Args : null;
  const fields: Field[] = [];
  if (host === "api.favcrm.io" && tool === "find_tools") {
    return {
      operation, fields,
      title: "Look up available merchant tools",
      impact: "Read only",
      effect: "Lists available merchant tools without running any of them.",
      showArguments: true,
    };
  }
  if (host === "emw-mcp.simplebuild.site" && tool === "execute_tool" && operation === "catalog.pricing.apply") {
    const review = priceReview(args, input);
    return {
      operation, fields, priceReview: review,
      title: "Review price changes", impact: "Live prices", approveLabel: "Apply prices",
      effect: "Approval updates the live prices below immediately. No second approval is needed in EMW.",
      success: "EMW applied the approved price changes.", completedLabel: "Prices updated",
    };
  }
  if (host !== "emw-mcp.simplebuild.site" || !input) return broker ? { operation, fields } : undefined;

  const text = (label: string, value: unknown) => {
    if (typeof value === "string" && value.trim()) fields.push({ label, value: visible(value.trim().slice(0, 180)) });
  };
  const choice = (label: string, value: unknown, choices: Readonly<Record<string, string>>) => {
    if (typeof value === "string" && Object.hasOwn(choices, value)) fields.push({ label, value: choices[value], translate: true });
  };
  const quantity = (label: string, value: unknown) => {
    if (typeof value === "number" && Number.isSafeInteger(value) && value >= 0) fields.push({ label, value: String(value), showLabel: true });
  };
  const describe = (title: string, impact: string, effect: string, success?: string, completedLabel?: string): McpActivity => (
    { operation, title, impact, effect, success, completedLabel, fields }
  );

  switch (operation) {
    case "products.search":
      text("Search query", input.q);
      choice("Stock filter", input.state, stock);
      choice("Publication status", input.status, publication);
      quantity("Stock quantity", input.qty);
      quantity("Maximum quantity", input.qtyMax);
      return describe("Search products", "Read only", "Searches the catalogue without changing products or inventory.", "The catalogue search completed without changing products or inventory.");
    case "products.create":
      text("Product", input.name);
      text("SKU", input.sku);
      return describe("Create a draft product", "Creates draft", "Creates one unpublished product. It will not appear in the storefront.", "An unpublished product was created. It was not published to the storefront.");
    case "products.update":
      text("Product ID", input.id);
      return describe("Update product details", "Changes product", "Updates the requested product details without changing its publication status or price.");
    case "catalog.spreadsheet.stage":
      if (input.mode === "upload") {
        return describe("Prepare spreadsheet upload", "Does not apply changes", "Prepares an upload link for staff to upload and review a spreadsheet. No live prices or stock are updated.", "An upload link was prepared. Upload and review the spreadsheet in EMW before applying any changes.", "Ready to upload");
      }
      if (input.mode === "rows" && Array.isArray(input.rows)) {
        quantity("Rows", input.rows.length);
        return {
          ...describe("Create a catalogue draft", "Draft only", "Creates a draft for review in EMW. No live prices or stock are updated.", "The draft was created. Review it in EMW before applying any changes.", "Draft created"),
          approveLabel: "Create draft",
        };
      }
      return describe("Stage catalogue spreadsheet", "Does not apply changes", "The tool prepares an upload or stages rows for review. It does not apply prices or stock.");
    case "search_tools":
      text("Search query", input.query);
      return describe("Find available tools", "Read only", "Lists matching tools and their approval requirements without running them.");
    default:
      return broker ? { operation, fields } : undefined;
  }
}

export function mcpActivityTitle(activity: McpActivity, t: Say): string {
  if (activity.title) return t(activity.title);
  return activity.operation ? `${t("Run tool")} · ${activity.operation}` : t("Review tool request");
}

export function mcpFieldValue(field: McpActivity["fields"][number], t: Say): string {
  return field.translate ? t(field.value) : field.value;
}

export function mcpActivitySubject(activity: McpActivity | undefined, t: Say): string | undefined {
  const review = activity?.priceReview;
  if (review) {
    const names = review.skus.slice(0, 2).join(", ");
    const more = review.skus.length > 2 ? ` +${review.skus.length - 2}` : "";
    const count = review.changes.length;
    return `${names}${more} · ${review.tiers.map(t).join(", ")} · ${count === 1 ? t("1 price") : t("{n} prices").replace("{n}", String(count))}`;
  }
  if (!activity?.fields.length) return undefined;
  return activity.fields.map((field) => {
    const value = mcpFieldValue(field, t);
    return field.showLabel ? `${t(field.label)}: ${value}` : value;
  }).join(" · ");
}
