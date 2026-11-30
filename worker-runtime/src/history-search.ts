import { redactContextSecrets } from "./assistant-identity.ts";
import type { RuntimeTools, ThreadEntry } from "./contract.ts";

/** Maximum query length in characters. */
export const HISTORY_QUERY_MAX = 200;
/** Maximum distinct query terms evaluated. */
export const HISTORY_TERMS_MAX = 24;
/** Default and maximum hits returned by `search_history`. */
export const HISTORY_HITS_DEFAULT = 5;
export const HISTORY_HITS_MAX = 10;
/** Maximum newest visible (`user`/`assistant`) entries scanned per search. */
export const HISTORY_SCAN_MAX = 4_000;
/** Maximum characters per hit snippet, and total snippet budget across hits. */
export const HISTORY_SNIPPET_MAX = 400;
export const HISTORY_HITS_CHARS_MAX = 4_000;
/** Default and maximum context messages returned on each side by `read_history`. */
export const HISTORY_SIDE_DEFAULT = 3;
export const HISTORY_SIDE_MAX = 6;
/** Maximum characters per message in a window, and total window character budget. */
export const HISTORY_WINDOW_ENTRY_MAX = 1_500;
export const HISTORY_WINDOW_CHARS_MAX = 8_000;

export const SEARCH_HISTORY_TOOL = "search_history";
export const READ_HISTORY_TOOL = "read_history";

export interface HistorySearchHit {
  readonly seq: number;
  readonly kind: "user" | "assistant";
  readonly created?: string;
  readonly exact_phrase: boolean;
  readonly matched_terms: number;
  readonly score: number;
  readonly snippet: string;
}

export interface HistorySearchResult {
  readonly query: string;
  readonly searched_entries: number;
  readonly truncated: boolean;
  readonly hits: readonly HistorySearchHit[];
}

export interface HistoryWindowEntry {
  readonly seq: number;
  readonly kind: "user" | "assistant";
  readonly created?: string;
  readonly text: string;
  readonly truncated: boolean;
}

export interface HistoryWindowResult {
  readonly around_seq: number;
  readonly entries: readonly HistoryWindowEntry[];
}

const BM25_K1 = 1.2;
const BM25_B = 0.75;
const WORD_CHAR_RE = /[\p{L}\p{N}_-]/u;
const HAS_WORD_CONTENT_RE = /[\p{L}\p{N}]/u;

function hasControlChar(value: string): boolean {
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (code <= 0x1f || (code >= 0x7f && code <= 0x9f)) return true;
  }
  return false;
}

function isCjkCodePoint(code: number): boolean {
  return (
    (code >= 0x3400 && code <= 0x4dbf) ||
    (code >= 0x4e00 && code <= 0x9fff) ||
    (code >= 0xf900 && code <= 0xfaff) ||
    (code >= 0x3040 && code <= 0x309f) ||
    (code >= 0x30a0 && code <= 0x30ff) ||
    (code >= 0xac00 && code <= 0xd7af)
  );
}

function isCjkChar(ch: string): boolean {
  const code = ch.codePointAt(0);
  return code !== undefined && isCjkCodePoint(code);
}

function normalizeWhitespaceLower(text: string): string {
  return text.trim().replace(/\s+/g, " ").toLowerCase();
}

/**
 * CJK-aware tokenization: emits lowercased Latin/Unicode words and overlapping
 * 2-char CJK bigrams (falling back to 1-char tokens for isolated CJK characters).
 */
export function tokenizeHistoryTerms(text: string): string[] {
  const chars = Array.from(text);
  const raw: string[] = [];
  let i = 0;
  while (i < chars.length) {
    const ch = chars[i]!;
    if (isCjkChar(ch)) {
      const start = i;
      while (i < chars.length && isCjkChar(chars[i]!)) i += 1;
      if (i - start === 1) {
        raw.push(chars[start]!);
      } else {
        for (let j = start; j < i - 1; j += 1) {
          raw.push(`${chars[j]}${chars[j + 1]}`);
        }
      }
    } else if (WORD_CHAR_RE.test(ch)) {
      let word = "";
      while (i < chars.length && !isCjkChar(chars[i]!) && WORD_CHAR_RE.test(chars[i]!)) {
        word += chars[i]!.toLowerCase();
        i += 1;
      }
      if (HAS_WORD_CONTENT_RE.test(word)) raw.push(word);
    } else {
      i += 1;
    }
  }
  return raw;
}

function dedupeTerms(raw: readonly string[], max: number): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const term of raw) {
    if (seen.has(term)) continue;
    seen.add(term);
    out.push(term);
    if (out.length >= max) break;
  }
  return out;
}

/** Avoid cutting UTF-16 surrogate pairs when slicing snippets. */
function safeSliceRange(text: string, start: number, end: number): [number, number] {
  let s = Math.max(0, start);
  let e = Math.min(text.length, end);
  if (s > 0 && s < text.length) {
    const code = text.charCodeAt(s);
    if (code >= 0xdc00 && code <= 0xdfff) s -= 1;
  }
  if (e > 0 && e < text.length) {
    const prev = text.charCodeAt(e - 1);
    if (prev >= 0xd800 && prev <= 0xdbff) e -= 1;
  }
  return [s, Math.max(s, e)];
}

function clipText(text: string, maxChars: number): { text: string; truncated: boolean } {
  if (maxChars <= 0) return { text: "", truncated: text.length > 0 };
  if (text.length <= maxChars) return { text, truncated: false };
  if (maxChars === 1) return { text: "…", truncated: true };
  const budget = maxChars - 1;
  const [, end] = safeSliceRange(text, 0, budget);
  return { text: `${text.slice(0, end)}…`, truncated: true };
}

function buildSnippet(
  text: string,
  normPhrase: string,
  terms: readonly string[],
  maxChars: number,
): string {
  if (text.length <= maxChars) return text;
  const lower = text.toLowerCase();
  let matchAt = normPhrase.length > 0 ? lower.indexOf(normPhrase) : -1;
  if (matchAt < 0) {
    for (const term of terms) {
      const idx = lower.indexOf(term);
      if (idx >= 0) {
        matchAt = idx;
        break;
      }
    }
  }
  if (matchAt < 0) matchAt = 0;
  const lead = Math.floor(maxChars / 4);
  const [rawStart, rawEnd] = safeSliceRange(
    text,
    Math.max(0, matchAt - lead),
    Math.max(0, matchAt - lead) + maxChars,
  );
  const prefix = rawStart > 0 ? "…" : "";
  const suffix = rawEnd < text.length ? "…" : "";
  return `${prefix}${text.slice(rawStart, rawEnd)}${suffix}`;
}

interface VisibleMessage {
  seq: number;
  kind: "user" | "assistant";
  created?: string;
  text: string;
}

function visibleKind(entry: ThreadEntry): "user" | "assistant" | null {
  if (entry.kind === "user" || (entry.kind === "message" && entry.role === "operator")) {
    return "user";
  }
  if (
    entry.kind === "assistant" ||
    (entry.role === "agent" && (entry.kind === "turn_result" || entry.kind === "assistant_text"))
  ) {
    return "assistant";
  }
  return null;
}

function extractVisibleMessages(entries: readonly ThreadEntry[]): {
  visible: VisibleMessage[];
  truncated: boolean;
} {
  const all: VisibleMessage[] = [];
  for (const entry of entries) {
    const kind = visibleKind(entry);
    if (kind === null) continue;
    if (!Number.isSafeInteger(entry.seq) || entry.seq < 1) continue;
    if (typeof entry.text !== "string") continue;
    const clean = redactContextSecrets(entry.text);
    if (clean.trim().length === 0) continue;
    all.push({
      seq: entry.seq,
      kind,
      ...(typeof entry.created === "string" && entry.created.trim() !== ""
        ? { created: entry.created }
        : {}),
      text: clean,
    });
  }
  if (all.length <= HISTORY_SCAN_MAX) {
    return { visible: all, truncated: false };
  }
  return { visible: all.slice(all.length - HISTORY_SCAN_MAX), truncated: true };
}

function expectObjectInput(
  raw: unknown,
  toolName: string,
  allowedKeys: readonly string[],
): Record<string, unknown> {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw new Error(`invalid_request: ${toolName} expects a JSON object.`);
  }
  const obj = raw as Record<string, unknown>;
  for (const key of Object.keys(obj)) {
    if (!allowedKeys.includes(key)) {
      throw new Error(`invalid_request: ${toolName} does not accept '${key}'.`);
    }
  }
  return obj;
}

function optionalBoundedInt(
  value: unknown,
  field: string,
  fallback: number,
  min: number,
  max: number,
): number {
  if (value === undefined) return fallback;
  if (typeof value !== "number" || !Number.isInteger(value) || value < min || value > max) {
    throw new Error(`invalid_request: '${field}' must be an integer between ${min} and ${max}.`);
  }
  return value;
}

/**
 * Search this conversation's own non-thinking (`user` / `assistant`) messages
 * with CJK-aware tokenization, exact-phrase boost, and IDF-weighted BM25.
 */
export function searchThreadHistory(
  entries: readonly ThreadEntry[],
  input: unknown,
): HistorySearchResult {
  const obj = expectObjectInput(input, SEARCH_HISTORY_TOOL, ["query", "limit"]);
  if (typeof obj.query !== "string") {
    throw new Error("invalid_request: 'query' must be a non-empty string.");
  }
  const query = obj.query.trim();
  if (query.length === 0 || query.length > HISTORY_QUERY_MAX || hasControlChar(query)) {
    throw new Error(
      `invalid_request: 'query' must be 1-${HISTORY_QUERY_MAX} characters with no control characters.`,
    );
  }
  const limit = optionalBoundedInt(obj.limit, "limit", HISTORY_HITS_DEFAULT, 1, HISTORY_HITS_MAX);
  const terms = dedupeTerms(tokenizeHistoryTerms(query), HISTORY_TERMS_MAX);
  if (terms.length === 0) {
    throw new Error("invalid_request: 'query' has no searchable terms.");
  }

  const { visible, truncated } = extractVisibleMessages(entries);
  if (visible.length === 0) {
    return { query, searched_entries: 0, truncated: false, hits: [] };
  }

  const normQuery = normalizeWhitespaceLower(query);
  const queryHasCjk = Array.from(query).some(isCjkChar);
  const phraseEligible = terms.length > 1 || queryHasCjk;

  interface IndexedDoc {
    msg: VisibleMessage;
    dl: number;
    tf: Map<string, number>;
  }

  const docs: IndexedDoc[] = [];
  let totalLen = 0;
  const df = new Map<string, number>();

  for (const msg of visible) {
    const lineTokens = tokenizeHistoryTerms(msg.text);
    const dl = Math.max(1, lineTokens.length);
    totalLen += dl;
    const tf = new Map<string, number>();
    for (const tok of lineTokens) {
      tf.set(tok, (tf.get(tok) ?? 0) + 1);
    }
    for (const qt of terms) {
      if (tf.has(qt)) df.set(qt, (df.get(qt) ?? 0) + 1);
    }
    docs.push({ msg, dl, tf });
  }

  const nDocs = Math.max(1, docs.length);
  const avgdl = Math.max(1, totalLen / nDocs);

  interface ScoredHit {
    exactPhrase: boolean;
    scoreMilli: number;
    msg: VisibleMessage;
    matchedTerms: number;
    score: number;
  }

  const ranked: ScoredHit[] = [];
  for (const doc of docs) {
    let matchedTerms = 0;
    let bm25 = 0;
    for (const qt of terms) {
      const freq = doc.tf.get(qt);
      if (freq === undefined) continue;
      matchedTerms += 1;
      const docFreq = df.get(qt) ?? 1;
      const idf = Math.log((nDocs - docFreq + 0.5) / (docFreq + 0.5) + 1.0);
      const denom = freq + BM25_K1 * (1.0 - BM25_B + BM25_B * (doc.dl / avgdl));
      bm25 += (idf * (freq * (BM25_K1 + 1.0))) / denom;
    }
    if (matchedTerms === 0) continue;
    const normDoc = normalizeWhitespaceLower(doc.msg.text);
    const exactPhrase = normQuery.length > 0 && normDoc.includes(normQuery);
    const totalScore = exactPhrase && phraseEligible ? bm25 + 5.0 : bm25;
    const score = Math.round(totalScore * 1000) / 1000;
    const scoreMilli = Math.round(totalScore * 1000);
    ranked.push({
      exactPhrase,
      scoreMilli,
      msg: doc.msg,
      matchedTerms,
      score,
    });
  }

  ranked.sort((a, b) => {
    if (a.exactPhrase !== b.exactPhrase) return a.exactPhrase ? -1 : 1;
    if (a.scoreMilli !== b.scoreMilli) return b.scoreMilli - a.scoreMilli;
    return b.msg.seq - a.msg.seq;
  });

  const hits: HistorySearchHit[] = [];
  let totalSnippetChars = 0;
  for (const item of ranked.slice(0, limit)) {
    const rawSnippet = buildSnippet(item.msg.text, normQuery, terms, HISTORY_SNIPPET_MAX);
    const remaining = HISTORY_HITS_CHARS_MAX - totalSnippetChars;
    if (remaining <= 1) break;
    const snippet = rawSnippet.length <= remaining ? rawSnippet : clipText(rawSnippet, remaining).text;
    totalSnippetChars += snippet.length;
    hits.push({
      seq: item.msg.seq,
      kind: item.msg.kind,
      ...(item.msg.created ? { created: item.msg.created } : {}),
      exact_phrase: item.exactPhrase,
      matched_terms: item.matchedTerms,
      score: item.score,
      snippet,
    });
  }

  return {
    query,
    searched_entries: visible.length,
    truncated,
    hits,
  };
}

/**
 * Read a small bounded window of visible (`user` / `assistant`) messages
 * centered on `around_seq` returned by `search_history`.
 */
export function readThreadWindow(
  entries: readonly ThreadEntry[],
  input: unknown,
): HistoryWindowResult {
  const obj = expectObjectInput(input, READ_HISTORY_TOOL, ["around_seq", "before", "after"]);
  const aroundSeq = optionalBoundedInt(obj.around_seq, "around_seq", -1, 1, Number.MAX_SAFE_INTEGER);
  if (aroundSeq < 1) {
    throw new Error("invalid_request: 'around_seq' must be a positive integer.");
  }
  const before = optionalBoundedInt(obj.before, "before", HISTORY_SIDE_DEFAULT, 0, HISTORY_SIDE_MAX);
  const after = optionalBoundedInt(obj.after, "after", HISTORY_SIDE_DEFAULT, 0, HISTORY_SIDE_MAX);

  const { visible } = extractVisibleMessages(entries);
  const centerIdx = visible.findIndex((entry) => entry.seq === aroundSeq);
  if (centerIdx < 0) {
    throw new Error(`not_found: no visible message found at sequence ${aroundSeq}.`);
  }

  const minIdx = Math.max(0, centerIdx - before);
  const maxIdx = Math.min(visible.length - 1, centerIdx + after);
  const chosen = new Map<number, HistoryWindowEntry>();

  const toEntry = (idx: number, budget: number): HistoryWindowEntry => {
    const raw = visible[idx]!;
    const clipped = clipText(raw.text, Math.min(HISTORY_WINDOW_ENTRY_MAX, budget));
    return {
      seq: raw.seq,
      kind: raw.kind,
      ...(raw.created ? { created: raw.created } : {}),
      text: clipped.text,
      truncated: clipped.truncated,
    };
  };

  const centerEntry = toEntry(centerIdx, HISTORY_WINDOW_CHARS_MAX);
  chosen.set(centerIdx, centerEntry);
  let totalChars = centerEntry.text.length;

  outer: for (let dist = 1; dist <= Math.max(before, after); dist += 1) {
    for (const candidate of [centerIdx - dist, centerIdx + dist]) {
      if (candidate < minIdx || candidate > maxIdx) continue;
      const remaining = HISTORY_WINDOW_CHARS_MAX - totalChars;
      if (remaining <= 1) break outer;
      const entry = toEntry(candidate, remaining);
      totalChars += entry.text.length;
      chosen.set(candidate, entry);
    }
  }

  const ordered = Array.from(chosen.entries())
    .sort(([a], [b]) => a - b)
    .map(([, value]) => value);

  return {
    around_seq: aroundSeq,
    entries: ordered,
  };
}

/**
 * Built-in bounded history search tools for a single hosted conversation.
 * Supplied `read` closes strictly over this conversation's projected transcript.
 */
export function historySearchTools(
  read: () => Promise<readonly ThreadEntry[]>,
): RuntimeTools {
  return {
    name: "agenticos-history-search",
    tools: [
      {
        name: SEARCH_HISTORY_TOOL,
        description:
          "Search earlier user and assistant messages in THIS conversation when details dropped out of recent context or compaction. Matches exact phrases and keywords (including CJK). Read-only and scoped strictly to this conversation.",
        parameters: {
          type: "object",
          properties: {
            query: {
              type: "string",
              minLength: 1,
              maxLength: HISTORY_QUERY_MAX,
              description: "Exact phrase or keywords to search for in this conversation.",
            },
            limit: {
              type: "integer",
              minimum: 1,
              maximum: HISTORY_HITS_MAX,
              description: `Maximum matching turns to return (1-${HISTORY_HITS_MAX}, default ${HISTORY_HITS_DEFAULT}).`,
            },
          },
          required: ["query"],
          additionalProperties: false,
        },
        replay: "safe",
        async execute(input: unknown) {
          const result = searchThreadHistory(await read(), input);
          return { output: [{ type: "text", text: JSON.stringify(result) }] };
        },
      },
      {
        name: READ_HISTORY_TOOL,
        description:
          "Read a small window of earlier user and assistant messages around a sequence number returned by search_history. Scoped strictly to this conversation.",
        parameters: {
          type: "object",
          properties: {
            around_seq: {
              type: "integer",
              minimum: 1,
              description: "The `seq` number of a hit returned by search_history.",
            },
            before: {
              type: "integer",
              minimum: 0,
              maximum: HISTORY_SIDE_MAX,
              description: `Messages to include before around_seq (0-${HISTORY_SIDE_MAX}, default ${HISTORY_SIDE_DEFAULT}).`,
            },
            after: {
              type: "integer",
              minimum: 0,
              maximum: HISTORY_SIDE_MAX,
              description: `Messages to include after around_seq (0-${HISTORY_SIDE_MAX}, default ${HISTORY_SIDE_DEFAULT}).`,
            },
          },
          required: ["around_seq"],
          additionalProperties: false,
        },
        replay: "safe",
        async execute(input: unknown) {
          const result = readThreadWindow(await read(), input);
          return { output: [{ type: "text", text: JSON.stringify(result) }] };
        },
      },
    ],
  };
}
