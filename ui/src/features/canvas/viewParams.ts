/**
 * CAD-2555 / CAD-2690: the line a view card and the canvas header show for a
 * declared view's params, e.g. "1 Jul – 30 Sep 2026 · Prior year · Monthly".
 * Generic: it knows no app, only that a param value shaped like a calendar day
 * reads better as one and that a raw value reads better humanized.
 */
import type {
  DeclaredViewCard,
  DeclaredViewCardAction,
  DeclaredViewCardActionRun,
  DeclaredViewCardActionStyle,
  DeclaredViewCardField,
  DeclaredViewCardIcon,
} from "../workspace-apps/workspaceApps";
import type { RouteParams } from "../workspace-apps/screen/routeParams";

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const DAY = /^(\d{4})-(\d{2})-(\d{2})$/;

type Day = { y: number; m: number; d: number };

function day(value: string): Day | null {
  const hit = DAY.exec(value);
  if (!hit) return null;
  const [y, m, d] = [Number(hit[1]), Number(hit[2]), Number(hit[3])];
  const real = new Date(Date.UTC(y, m - 1, d));
  return real.getUTCFullYear() === y && real.getUTCMonth() === m - 1 && real.getUTCDate() === d ? { y, m, d } : null;
}

function format(value: Day, locale: string, withYear = true): string {
  if (locale === "zh-TW") return `${withYear ? `${value.y}年` : ""}${value.m}月${value.d}日`;
  return `${value.d} ${MONTHS[value.m - 1]}${withYear ? ` ${value.y}` : ""}`;
}

/** "Prior year" from `prior_year`: underscores read as spaces, first letter up. */
function humanize(value: string): string {
  const words = value.replace(/_+/g, " ").trim();
  return words.charAt(0).toUpperCase() + words.slice(1);
}

/** The app's own words for one param value, or undefined (CAD-2710). */
export type OptionLabel = (param: string, value: string) => string | undefined;

const own = (obj: object, key: string) => Object.prototype.hasOwnProperty.call(obj, key);
const isObject = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);

/** The exact locale, then its language, then `en`; undefined when the declaration has none of them. */
function localeText(texts: Record<string, unknown>, locale: string): string | undefined {
  const lower = new Map(Object.entries(texts).map(([k, v]) => [k.toLowerCase(), v]));
  const tag = locale.toLowerCase();
  const text = lower.get(tag) ?? lower.get(tag.split("-")[0]) ?? lower.get("en");
  return typeof text === "string" && text !== "" ? text : undefined;
}

/** Resolve a declared view-card localized string with fallback to the first non-empty entry. */
export function viewCardText(texts: Record<string, string> | undefined, locale: string): string | undefined {
  if (!texts) return undefined;
  const preferred = localeText(texts, locale);
  if (preferred !== undefined) return preferred;
  const first = Object.values(texts).find((v) => typeof v === "string" && v !== "");
  return first;
}

const VALID_CARD_ICONS = new Set<DeclaredViewCardIcon>([
  "mic",
  "edit",
  "upload",
  "document",
  "sparkle",
  "calendar",
  "list",
  "view",
]);
const VALID_ACTION_RUNS = new Set<DeclaredViewCardActionRun>([
  "open_view",
  "open_editable",
  "audio_start",
]);
const VALID_ACTION_STYLES = new Set<DeclaredViewCardActionStyle>(["primary", "secondary"]);

function parseLocaleRecord(raw: unknown): Record<string, string> | undefined {
  if (!isObject(raw)) return undefined;
  const entries = Object.entries(raw);
  if (entries.length === 0) return undefined;
  const out: [string, string][] = [];
  for (const [k, v] of entries) {
    if (typeof v !== "string") return undefined;
    out.push([k, v]);
  }
  return Object.fromEntries(out);
}

/**
 * Safely read an installed view's optional data-only `card` config (CAD-3142).
 * Treats installation metadata as untrusted input: malformed shapes degrade to `null`.
 */
export function declaredViewCard(views: unknown, viewId: string | undefined): DeclaredViewCard | null {
  if (viewId === undefined || !Array.isArray(views)) return null;
  const view = views.find((v) => isObject(v) && v.id === viewId);
  const raw = isObject(view) && isObject(view.card) ? view.card : null;
  if (!raw) return null;

  const icon =
    typeof raw.icon === "string" && VALID_CARD_ICONS.has(raw.icon as DeclaredViewCardIcon)
      ? (raw.icon as DeclaredViewCardIcon)
      : undefined;
  const title = parseLocaleRecord(raw.title);
  const subtitle = parseLocaleRecord(raw.subtitle);

  let fields: DeclaredViewCardField[] | undefined;
  if (Array.isArray(raw.fields)) {
    const parsed: DeclaredViewCardField[] = [];
    for (const item of raw.fields.slice(0, 4)) {
      if (!isObject(item) || typeof item.param !== "string") continue;
      const label = parseLocaleRecord(item.label);
      if (!label) continue;
      parsed.push({ param: item.param, label });
    }
    if (parsed.length > 0) fields = parsed;
  }

  let actions: DeclaredViewCardAction[] | undefined;
  if (Array.isArray(raw.actions)) {
    const parsed: DeclaredViewCardAction[] = [];
    for (const item of raw.actions.slice(0, 2)) {
      if (!isObject(item) || typeof item.run !== "string") continue;
      if (!VALID_ACTION_RUNS.has(item.run as DeclaredViewCardActionRun)) continue;
      const label = parseLocaleRecord(item.label);
      if (!label) continue;
      const style =
        typeof item.style === "string" && VALID_ACTION_STYLES.has(item.style as DeclaredViewCardActionStyle)
          ? (item.style as DeclaredViewCardActionStyle)
          : undefined;
      let params: Record<string, string> | undefined;
      if (isObject(item.params)) {
        const paramEntries = Object.entries(item.params).filter(([, v]) => typeof v === "string") as [
          string,
          string,
        ][];
        if (paramEntries.length > 0) params = Object.fromEntries(paramEntries);
      }
      parsed.push({
        run: item.run as DeclaredViewCardActionRun,
        label,
        ...(style ? { style } : {}),
        ...(params ? { params } : {}),
      });
    }
    if (parsed.length > 0) actions = parsed;
  }

  if (!icon && !title && !subtitle && !fields && !actions) return null;
  return {
    ...(icon ? { icon } : {}),
    ...(title ? { title } : {}),
    ...(subtitle ? { subtitle } : {}),
    ...(fields ? { fields } : {}),
    ...(actions ? { actions } : {}),
  };
}

/** Resolve audio wire language (`"auto"` / unset -> `""`, `"zh"`/`"en"` etc. -> itself). */
export function resolveAudioLanguageParam(raw: string | undefined): "en" | "zh" | "" {
  if (raw === "zh" || raw === "en") return raw;
  return "";
}

/**
 * The declared labels of one view's enum params for a locale; undefined when the declaration has no such view.
 * The installation read is outside input: any malformed shape reads as no label, never an error.
 */
export function declaredOptionLabel(views: unknown, viewId: string | undefined, locale: string): OptionLabel | undefined {
  if (viewId === undefined || !Array.isArray(views)) return undefined;
  const view = views.find((v) => isObject(v) && v.id === viewId);
  const params = isObject(view) && isObject(view.params) ? view.params : undefined;
  if (!params) return undefined;
  return (param, value) => {
    const decl = own(params, param) ? params[param] : undefined;
    const labels = isObject(decl) && isObject(decl.labels) ? decl.labels : undefined;
    const texts = labels && own(labels, value) ? labels[value] : undefined;
    return isObject(texts) ? localeText(texts, locale) : undefined;
  };
}

/**
 * CAD-2690: the view's options in words on one line ("" when there are none), in the card's own order.
 * `from` + `to` days read as one range ("1 Jul – 30 Sep 2026"), any other day as "as at <day>",
 * and every other value humanized (`prior_year` → "Prior year"). `t` is the catalogue.
 * CAD-2710: `label` supplies the app's declared words for a value; one it has none for is humanized as before.
 */
export function optionsLine(params: RouteParams | undefined, locale: string, t: (english: string) => string, label?: OptionLabel): string {
  const entries = Object.entries(params ?? {});
  const days = entries.map(([, value]) => day(value));
  const at = (key: string) => days[entries.findIndex(([k]) => k === key)] ?? null;
  const [from, to] = [at("from"), at("to")];
  const range = from && to ? `${format(from, locale, from.y !== to.y)} – ${format(to, locale)}` : null;
  const parts: string[] = [];
  let ranged = false;
  entries.forEach(([key, value], i) => {
    const d = days[i];
    if (range !== null && (key === "from" || key === "to")) {
      if (!ranged) parts.push(range);
      ranged = true;
    } else parts.push(label?.(key, value) ?? (d ? t("as at {date}").replace("{date}", format(d, locale)) : t(humanize(value))));
  });
  return parts.join(" · ");
}
