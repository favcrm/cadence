/**
 * CAD-2363: the pure text of an assistant turn — its elapsed time in the
 * reader's language, readable names for the hosted assistant's tools, the
 * subject a step acted on, and long hex identifiers as short tokens. No
 * React, so the UI tests load it directly.
 */
import { carriesSecret } from "../app-shell/chat/directive";

/** `8s`, `1m 5s`, `1h 3m` — templates the locale catalogue translates
 *  (written Chinese: `8 秒`, `1 分 5 秒`, `1 小時 3 分`). */
export function formatElapsed(secs: number, t: (english: string) => string = (e) => e): string {
  const s = Math.max(0, Math.floor(secs));
  const m = Math.floor(s / 60);
  const fill = (template: string, values: Record<string, number>) =>
    t(template).replace(/\{(\w)\}/g, (_, k: string) => String(values[k] ?? ""));
  if (s < 60) return fill("{s}s", { s });
  if (m < 60) return fill("{m}m {s}s", { m, s: s % 60 });
  return fill("{h}h {m}m", { h: Math.floor(m / 60), m: m % 60 });
}

/** Whole seconds between two instants (ms), or null when they do not measure. */
export function elapsedSecs(fromMs: number | null, toMs: number | null): number | null {
  if (fromMs === null || toMs === null || !Number.isFinite(fromMs) || !Number.isFinite(toMs) || toMs <= fromMs) return null;
  const secs = Math.round((toMs - fromMs) / 1000);
  return secs < 1 ? null : secs;
}

/** Step timing helper: marks calls >= 1s as `slow` for row badges, and always
 *  formats an exact/compact label for the detail drawer header when timestamps exist. */
export function formatStepDuration(
  fromMs: number | null,
  toMs: number | null,
  t: (english: string) => string = (e) => e,
): { label: string; slow: boolean } | null {
  if (fromMs === null || toMs === null || !Number.isFinite(fromMs) || !Number.isFinite(toMs) || toMs < fromMs) return null;
  const ms = toMs - fromMs;
  const secTpl = (val: string) => t("{s}s").replace("{s}", val);
  if (ms < 1000) return { label: ms >= 100 ? secTpl((ms / 1000).toFixed(1)) : `<${secTpl("1")}`, slow: false };
  if (ms < 10_000 && ms % 1000 !== 0) return { label: secTpl((ms / 1000).toFixed(1)), slow: true };
  return { label: formatElapsed(Math.round(ms / 1000), t), slow: true };
}

/**
 * The hosted assistant's tools (agenticos-v2 `tenant-board`) by what they do
 * for the reader. English keys; the locale catalogue translates them. A tool
 * not listed keeps its own name.
 */
const TOOL_LABELS: Record<string, string> = {
  account_usage: "Check account usage",
  activate_skill: "Load a skill",
  agent_knowledge_propose_write: "Update agent knowledge",
  agent_message: "Message an agent",
  agent_profile_propose_create: "Propose new agent",
  app_skill: "Load a skill",
  read_skill_resource: "Load a skill",
  app_call: "Use an app",
  app_describe: "Read app details",
  artifact_find: "Find artifacts",
  artifact_put: "Save an artifact",
  artifact_read: "Read an artifact",
  artifact_share: "Share an artifact",
  artifact_show: "Show on the canvas",
  ask_form: "Ask with a form",
  assistant_profile: "Read the assistant profile",
  board_create_issue: "Create a ticket",
  board_get_review_draft: "Read a review draft",
  board_list_issues: "List tickets",
  board_pending_actions: "Check pending approvals",
  board_read: "Read the board",
  board_read_issue: "Read a ticket",
  board_review_draft: "Draft a review",
  browser_control: "Use the browser",
  catalog_call: "Run a tool",
  catalog_describe: "Read tool details",
  catalog_result_read: "Read a tool result",
  catalog_search: "Search tools",
  connected_action: "Propose an account action",
  connected_read: "Read a connected account",
  chat_attachment_read: "Read an attachment",
  decide: "Classify text",
  document_render: "Render a document",
  document_submit: "Submit for approval",
  document_type_propose: "Propose a document type",
  document_types: "Read document types",
  find_tools: "Find tools",
  job_status: "Check a job",
  mail_list: "List mail",
  mail_read: "Read mail",
  mcp_call_read: "Read from a connector",
  mcp_list_tools: "List connector tools",
  media_generate: "Generate media",
  propose_ticket: "Propose a ticket",
  run_js: "Run JavaScript",
  ticket_attach: "Attach to a ticket",
  ticket_comment: "Comment on a ticket",
  ticket_review: "Send a ticket to review",
  tool_result_read: "Read a tool result",
  use_tool: "Use a tool",
  web_read: "Read a web page",
  web_search: "Search the web",
  wiki_list: "List wiki pages",
  wiki_read: "Read the wiki",
  wiki_search: "Search the wiki",
  workspace_skill: "Load a workspace skill",
  workspace_skill_draft: "Draft a workspace skill",
};

/** The tool name a step's summary starts with (`app_call {…}`, `web_search: q`). */
export function toolKey(summary: string): string {
  return summary.trim().split(/[\s:{(]/, 1)[0].toLowerCase();
}

/** The readable label (an English catalogue key) for a known tool, else null. */
export function toolLabel(summary: string): string | null {
  return TOOL_LABELS[toolKey(summary)] ?? null;
}

const SUBJECT_KEYS = ["title", "name", "q", "query", "url", "path", "label", "id"];
const SUBJECT_MAX = 60;
const DETAIL_MAX = 4000;
const INNER_TOOL_LABELS: Record<string, string> = {
  agent_knowledge_propose_write: "Update agent knowledge",
  agent_profile_propose_create: "Propose new agent",
  reminder_propose: "Propose a reminder",
  reminder_list: "List reminders",
  project_ls: "List projects",
  issue_ls: "List tickets",
  issue_show: "Read a ticket",
  issue_new: "Create a ticket",
  issue_comment: "Comment on a ticket",
};

const clipSubject = (text: string) => {
  const cleaned = text.replace(/\s+/g, " ").trim();
  return cleaned.length > SUBJECT_MAX ? `${cleaned.slice(0, SUBJECT_MAX - 1)}…` : cleaned;
};

function parseJsonObject(rest: string): Record<string, unknown> | null {
  if (!rest.startsWith("{")) return null;
  try {
    const parsed = JSON.parse(rest) as unknown;
    return parsed && typeof parsed === "object" && !Array.isArray(parsed) ? (parsed as Record<string, unknown>) : null;
  } catch {
    return null;
  }
}

const NAMESPACED_TOKEN_RE = /^([a-z][a-z0-9_-]*):([a-z][a-z0-9_.-]*)$/i;

function splitNamespacedToken(text: string): { raw: string; namespace: string; action: string } | null {
  const token = text.trim().split(/\s+/, 1)[0] ?? "";
  const match = NAMESPACED_TOKEN_RE.exec(token);
  if (!match) return null;
  return { raw: token, namespace: match[1]!, action: match[2]! };
}

function splitCallText(text: string): { key: string; rest: string } {
  const trimmed = text.trim();
  const ns = splitNamespacedToken(trimmed);
  if (ns) {
    return { key: ns.raw.toLowerCase(), rest: trimmed.slice(ns.raw.length).replace(/^[\s:]+/, "").trim() };
  }
  const key = toolKey(trimmed.split("\n", 1)[0]);
  return { key, rest: trimmed.slice(key.length).replace(/^[\s:]+/, "").trim() };
}

/** Unwrap `use_tool` / `catalog_call` wrapper `{ id, args }` when valid JSON. */
export function unwrapUseTool(text: string): { id: string; args: Record<string, unknown> | null } | null {
  const { key, rest } = splitCallText(text);
  if (key !== "use_tool" && key !== "catalog_call") return null;
  const obj = parseJsonObject(rest);
  if (!obj || typeof obj.id !== "string" || obj.id.trim() === "") return null;
  const raw = obj.args;
  return { id: obj.id.trim(), args: raw && typeof raw === "object" && !Array.isArray(raw) ? (raw as Record<string, unknown>) : null };
}

const bareToolId = (id: string) => (id.includes(":") ? id.slice(id.indexOf(":") + 1) : id);

function humanizeInnerId(id: string, t: (english: string) => string): string {
  const bare = bareToolId(id).toLowerCase();
  const mapped = INNER_TOOL_LABELS[bare] ?? TOOL_LABELS[bare];
  if (mapped) return t(mapped);
  const words = bare.replaceAll("_", " ").replace(/\s+/g, " ").trim();
  return words ? words.charAt(0).toUpperCase() + words.slice(1) : t("Use a tool");
}

function innerToolSubject(id: string, args: Record<string, unknown> | null): string {
  if (!args) return id;
  const str = (k: string) => (typeof args[k] === "string" ? (args[k] as string).trim() : "");
  if (bareToolId(id).toLowerCase() === "reminder_propose") {
    const when = args.when && typeof args.when === "object" && !Array.isArray(args.when) ? (args.when as Record<string, unknown>) : null;
    const issueId = when && typeof when.issueId === "string" ? when.issueId.trim() : "";
    const toStatus = when && typeof when.toStatus === "string" ? when.toStatus.trim() : "";
    const trigger = issueId && toStatus ? `${issueId} → ${toStatus}` : issueId || str("at");
    const joined = [trigger, str("text") ? `"${str("text")}"` : ""].filter(Boolean).join(" · ");
    return joined ? clipSubject(joined) : id;
  }
  if (bareToolId(id).toLowerCase() === "agent_profile_propose_create") {
    const alias = str("alias");
    const name = str("name");
    const label = name && alias ? `${name} (@${alias.replace(/^@+/, "")})` : alias ? `@${alias.replace(/^@+/, "")}` : name;
    return clipSubject(label || id);
  }
  if (bareToolId(id).toLowerCase() === "agent_knowledge_propose_write") {
    const filename = typeof args.filename === "string" ? args.filename.trim() : "";
    return clipSubject(filename || id);
  }
  const field = [...SUBJECT_KEYS, "issueId", "project", "after", "text"].find((k) => typeof args[k] === "string" && (args[k] as string).trim() !== "");
  return clipSubject(field ? (args[field] as string) : id);
}

/** What a known tool call acted on, read from the call's full text. */
export function toolSubject(text: string): string {
  const { key, rest } = splitCallText(text);
  if (rest === "") return "";
  if (!rest.startsWith("{")) return clipSubject(rest.split("\n", 1)[0]);
  const args = parseJsonObject(rest);
  if (!args) return "";
  if (key === "use_tool" || key === "catalog_call") {
    const inner = unwrapUseTool(text);
    return inner ? innerToolSubject(inner.id, inner.args) : "";
  }
  if (key === "run_js") {
    const firstLine = (typeof args.code === "string" ? args.code : "").split("\n").map((l) => l.trim()).find(Boolean) ?? "";
    return firstLine ? clipSubject(firstLine) : "";
  }
  if (key === "decide") {
    const raw = Array.isArray(args.choose_one) ? args.choose_one : Array.isArray(args.labels) ? args.labels : null;
    const labels = raw ? raw.filter((v): v is string => typeof v === "string" && v.trim() !== "") : [];
    return labels.length > 0 ? clipSubject(labels.join(" / ")) : "";
  }
  if (key === "agent_message") {
    const str = (k: string) => (typeof args[k] === "string" ? (args[k] as string).trim() : "");
    const action = str("action");
    const parts = action === "read" ? [action, str("message")] : action === "inbox" ? [action, str("alias")] : [str("alias"), str("context_app")];
    return clipSubject(parts.filter(Boolean).join(" · "));
  }
  const field = SUBJECT_KEYS.find((k) => typeof args[k] === "string" && (args[k] as string).trim() !== "");
  const rawOp = key === "app_call" && typeof args.op === "string" ? args.op.trim() : "";
  const rawAction =
    key === "app_call"
      ? typeof args.action === "string"
        ? args.action.trim()
        : typeof args.operation === "string"
          ? args.operation.trim()
          : ""
      : "";
  const appName = key === "app_call" && typeof args.app === "string" ? args.app.trim() : "";
  const op = key === "app_call" ? rawOp || [appName, rawAction].filter(Boolean).join(" · ") : "";
  return clipSubject([op, field ? (args[field] as string) : ""].filter(Boolean).join(" · "));
}

export type StepCategory = "search" | "code" | "form" | "decide" | "reminder" | "ticket" | "web" | "file" | "message" | "app" | "tool";

export function stepCategory(callText: string, summary = callText): StepCategory {
  const inner = unwrapUseTool(callText);
  const ns = inner ? null : splitNamespacedToken(callText) ?? splitNamespacedToken(summary);
  const id = (inner ? bareToolId(inner.id) : ns ? ns.action : toolKey(summary)).toLowerCase();
  if (["find_tools", "catalog_search", "wiki_search", "web_search", "artifact_find"].includes(id)) return "search";
  if (id === "run_js") return "code";
  if (id === "ask_form") return "form";
  if (id === "decide") return "decide";
  if (id.startsWith("reminder_")) return "reminder";
  if (id.startsWith("issue_") || id.startsWith("board_") || id.startsWith("ticket_") || id === "propose_ticket" || id === "project_ls") return "ticket";
  if (id === "web_read" || id === "browser_control" || ns?.namespace.toLowerCase() === "browser") return "web";
  if (id.startsWith("artifact_") || id.startsWith("document_") || id === "chat_attachment_read" || id === "wiki_read" || id === "wiki_list" || ns?.namespace.toLowerCase() === "wiki") return "file";
  if (id === "agent_message" || id === "mail_list" || id === "mail_read" || ns?.namespace.toLowerCase() === "mail") return "message";
  if (id === "app_call" || id === "app_describe" || id.startsWith("mcp_") || id.startsWith("connected_") || ns?.namespace.toLowerCase() === "crm") return "app";
  return "tool";
}

export function stepGroupKey(callText: string, summary = callText): string {
  const inner = unwrapUseTool(callText);
  if (inner) return `use:${inner.id.toLowerCase()}`;
  const ns = splitNamespacedToken(callText) ?? splitNamespacedToken(summary);
  if (ns) return ns.raw.toLowerCase();
  const key = toolKey(summary);
  return key === "find_tools" || key === "catalog_search" ? "find_tools" : key;
}

export interface StepDisplay { verb: string; subject: string; category: StepCategory; groupKey: string; known: boolean; innerId?: string; }

export function stepDisplay(callText: string, summary: string, t: (english: string) => string, secret = false): StepDisplay {
  const ns = splitNamespacedToken(callText) ?? splitNamespacedToken(summary);
  if (secret) {
    if (ns) {
      return { verb: humanizeInnerId(ns.action, t), subject: "", category: stepCategory("", summary), groupKey: ns.raw.toLowerCase(), known: true };
    }
    const key = toolKey(summary);
    const label = TOOL_LABELS[key];
    return { verb: label ? t(label) : key.charAt(0).toUpperCase() + key.slice(1).replaceAll("_", " "), subject: "", category: stepCategory("", summary), groupKey: key, known: label !== undefined };
  }
  const inner = unwrapUseTool(callText);
  if (inner) return { verb: humanizeInnerId(inner.id, t), subject: innerToolSubject(inner.id, inner.args), category: stepCategory(callText, summary), groupKey: `use:${inner.id.toLowerCase()}`, known: true, innerId: inner.id };
  const label = toolLabel(summary);
  if (label !== null) return { verb: t(label), subject: toolSubject(callText), category: stepCategory(callText, summary), groupKey: stepGroupKey(callText, summary), known: true };
  if (ns) {
    const argSubject = toolSubject(callText);
    const subject = clipSubject(argSubject !== "" ? `${ns.namespace} · ${argSubject}` : ns.namespace);
    return { verb: humanizeInnerId(ns.action, t), subject, category: stepCategory(callText, summary), groupKey: ns.raw.toLowerCase(), known: true };
  }
  const rawName = summary.trim().split(/[\s:]/, 1)[0].replaceAll("_", " ").replace(/\s+/g, " ").trim();
  return { verb: rawName ? rawName.charAt(0).toUpperCase() + rawName.slice(1) : t("Use a tool"), subject: "", category: stepCategory(callText, summary), groupKey: stepGroupKey(callText, summary), known: false };
}

export function formatGroupLabel(groupKey: string, verb: string, count: number, t: (english: string) => string): string {
  return groupKey === "find_tools" ? t("Looked up {n} tools").replace("{n}", String(count)) : `${verb} (${count})`;
}

const TRUNCATED_SECRET_RE = /"(?:confirm_token|request_id)"\s*:/;
export function callCarriesSecret(text: string): boolean {
  if (text === "") return false;
  if (carriesSecret(text)) return true;
  const { rest } = splitCallText(text);
  return (rest !== "" && carriesSecret(rest)) || TRUNCATED_SECRET_RE.test(text);
}

export function stepCarriesSecret(step: { call: { text: string }; summary: string; result?: { text: string } }): boolean {
  return callCarriesSecret(step.call.text) || callCarriesSecret(step.summary) || (step.result !== undefined && callCarriesSecret(step.result.text));
}

export function formatTraceSummary(items: { groupKey: string; verb: string }[], t: (english: string) => string): string {
  let findCount = 0;
  let findSlot = -1;
  const order: string[] = [];
  const seen = new Set<string>();
  for (const item of items) {
    if (item.verb === "") continue;
    if (item.groupKey === "find_tools") {
      findCount += 1;
      if (findSlot < 0) { findSlot = order.length; order.push("__find__"); }
      continue;
    }
    if (!seen.has(item.verb)) { seen.add(item.verb); order.push(item.verb); }
  }
  if (findSlot >= 0) order[findSlot] = findCount >= 2 ? t("Looked up {n} tools").replace("{n}", String(findCount)) : t("Looked up a tool");
  const shown = order.length > 3 ? order.slice(-3) : order; // most recent 3 distinct chronological items
  if (shown.length === 0) return "";
  if (shown.length === 1) return shown[0]!;
  if (shown.length === 2) return t("{a} and {b}").replace("{a}", shown[0]!).replace("{b}", shown[1]!);
  return t("{a}, {b}, and {c}").replace("{a}", shown[0]!).replace("{b}", shown[1]!).replace("{c}", shown[2]!);
}

export interface StepDetailData { redacted: boolean; title: string; error: string | null; fields: { label: string; value: string; mono?: boolean }[]; code: string | null; output: string | null; rawInput: string; rawOutput: string; }

const clipDetail = (text: string) => (text.length > DETAIL_MAX ? `${text.slice(0, DETAIL_MAX)}\n… truncated` : text);
function prettyJson(value: unknown): string {
  try { return clipDetail(JSON.stringify(value, null, 2)); } catch { return clipDetail(String(value)); }
}
function pushFields(out: { label: string; value: string; mono?: boolean }[], obj: Record<string, unknown>, skip?: Set<string>) {
  for (const [k, v] of Object.entries(obj)) {
    if ((skip && skip.has(k)) || v === undefined || v === null || v === "") continue;
    out.push(typeof v === "string" ? { label: k, value: clipDetail(v) } : { label: k, value: typeof v === "number" || typeof v === "boolean" ? String(v) : prettyJson(v), mono: true });
  }
}

/** Lazily parse a single step's input/output ONLY when the user opens its detail drawer. */
export function parseStepDetail(callText: string, resultText: string | null, isError: boolean, secret: boolean, t: (english: string) => string = (e) => e): StepDetailData {
  const { key, rest } = splitCallText(callText);
  const inner = secret ? null : unwrapUseTool(callText);
  const title = inner ? inner.id : key || "tool";
  if (secret) {
    return { redacted: true, title, error: null, fields: [{ label: t("Policy"), value: t("Details withheld — it contained a request token.") }], code: null, output: null, rawInput: "", rawOutput: "" };
  }
  const parsedInput = parseJsonObject(rest);
  const rawInput = parsedInput ? prettyJson(parsedInput) : clipDetail(rest || callText);
  const rawOutput = resultText ? clipDetail(resultText) : "";
  const error = isError && resultText ? errorReason(resultText) ?? (unwrapHarnessText(resultText) || clipDetail(resultText)) : null;

  if (key === "run_js" && parsedInput) {
    const code = typeof parsedInput.code === "string" ? clipDetail(parsedInput.code) : null;
    const parsedOut = !isError && resultText ? parseJsonObject(resultText.trim()) : null;
    const output = isError || !resultText ? null : parsedOut && "value" in parsedOut ? (typeof parsedOut.value === "string" ? clipDetail(parsedOut.value) : prettyJson(parsedOut.value)) : rawOutput;
    return { redacted: false, title, error, fields: [], code, output, rawInput, rawOutput };
  }

  const fields: { label: string; value: string; mono?: boolean }[] = [];
  if (inner) {
    fields.push({ label: t("Tool"), value: inner.id, mono: true });
    if (inner.args) pushFields(fields, inner.args);
  } else if (key === "app_call" && parsedInput) {
    if (typeof parsedInput.app === "string" && parsedInput.app.trim() !== "") fields.push({ label: t("App"), value: parsedInput.app.trim(), mono: true });
    if (typeof parsedInput.op === "string" && parsedInput.op.trim() !== "") fields.push({ label: t("Operation"), value: parsedInput.op.trim(), mono: true });
    const appArgs = parsedInput.args && typeof parsedInput.args === "object" && !Array.isArray(parsedInput.args) ? (parsedInput.args as Record<string, unknown>) : null;
    if (appArgs) pushFields(fields, appArgs);
    pushFields(fields, parsedInput, new Set(appArgs ? ["app", "op", "args"] : ["app", "op"]));
  } else if (parsedInput) {
    pushFields(fields, parsedInput);
  } else if (rest) {
    fields.push({ label: t("Input"), value: clipDetail(rest), mono: true });
  }

  if (!isError && resultText) {
    const count = /^\s*[{[]/.test(resultText) ? resultCount(resultText) : null;
    if (count !== null) {
      fields.push({ label: t("Result"), value: count === 1 ? t("1 result") : t("{n} results").replace("{n}", String(count)) });
    } else if (resultText.trim() !== "") {
      const trimmed = resultText.trim();
      const parsedOut = parseJsonObject(trimmed);
      fields.push({ label: t("Result"), value: parsedOut ? prettyJson(parsedOut) : clipDetail(trimmed), mono: Boolean(parsedOut) });
    }
  }
  return { redacted: false, title, error, fields, code: null, output: null, rawInput, rawOutput };
}

/** Extract the primary diagnostic message from a `<harness>...</harness>` block,
 *  or null when `text` does not open with one. */
export function unwrapHarnessText(text: string): string | null {
  const trimmed = text.trim();
  if (!trimmed.startsWith("<harness>")) return null;
  const openEnd = "<harness>".length;
  const closeIdx = trimmed.indexOf("</harness>", openEnd);
  const inner = (closeIdx >= 0 ? trimmed.slice(openEnd, closeIdx) : trimmed.slice(openEnd)).trim();
  if (inner === "") return null;
  const lines = inner
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line !== "");
  const tagged = (severity: string) =>
    lines.find((line) => new RegExp(`^\\[${severity}\\]`, "i").test(line));
  const chosen = tagged("error") ?? tagged("warn") ?? tagged("info") ?? lines[0];
  if (!chosen) return null;
  const msg = chosen.replace(/^\[(?:error|warn|info)\]\s*/i, "").trim();
  return msg === "" ? null : msg;
}

/** A failed tool's reason from a `<harness>` block and/or JSON result (`message`,
 *  else `error`), or null when the result has neither. */
export function errorReason(text: string): string | null {
  const unwrapped = unwrapHarnessText(text);
  const candidate = unwrapped ?? text;
  try {
    const value = JSON.parse(candidate) as Record<string, unknown> | null;
    if (value && typeof value === "object" && !Array.isArray(value)) {
      for (const k of ["message", "error"]) {
        if (typeof value[k] === "string" && (value[k] as string).trim() !== "") {
          return value[k] as string;
        }
      }
    }
  } catch {
    /* not JSON */
  }
  return unwrapped;
}

/** How many results a JSON tool result holds: an array's length, or the
 *  length of its `rows` / `items` / `results` / `data` list. Null otherwise. */
export function resultCount(text: string): number | null {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return null;
  }
  if (Array.isArray(value)) return value.length;
  if (!value || typeof value !== "object") return null;
  for (const k of ["rows", "items", "results", "data"]) {
    const list = (value as Record<string, unknown>)[k];
    if (Array.isArray(list)) return list.length;
  }
  return null;
}

/**
 * A long hex identifier, optionally behind a short lowercase prefix
 * (`art-…`, `msg_…`): sixteen or more hex digits, at least one a–f, with no
 * letter, digit or hyphen run on either side. A pure number (an order or
 * card number) is never shortened.
 */
export const ID_TOKEN = /(?<![\w-])(?:[a-z]{2,8}[-_])?(?=[0-9]*[a-f])[0-9a-f]{16,}(?![\w-])/gi;

/** True when the whole string is one identifier. */
export function isIdToken(text: string): boolean {
  ID_TOKEN.lastIndex = 0;
  const m = ID_TOKEN.exec(text);
  ID_TOKEN.lastIndex = 0;
  return m !== null && m.index === 0 && m[0].length === text.length;
}

/** `art-5f3a90c1…c3c9`: the prefix, the first and last four hex digits. */
export function shortId(id: string): string {
  const m = id.match(/^((?:[a-z]{2,8}[-_])?)([0-9a-f]+)$/i);
  if (!m || m[2].length <= 12) return id;
  return `${m[1]}${m[2].slice(0, 4)}…${m[2].slice(-4)}`;
}

/** Plain text split into text and identifier parts, in order. */
export function splitIds(text: string): { id: boolean; text: string }[] {
  const out: { id: boolean; text: string }[] = [];
  let at = 0;
  for (const m of text.matchAll(ID_TOKEN)) {
    if (m.index > at) out.push({ id: false, text: text.slice(at, m.index) });
    out.push({ id: true, text: m[0] });
    at = m.index + m[0].length;
  }
  if (at < text.length) out.push({ id: false, text: text.slice(at) });
  return out;
}
