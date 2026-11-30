import type { RuntimeTools, ThreadEntry } from "./contract.js";
/** Maximum query length in characters. */
export declare const HISTORY_QUERY_MAX = 200;
/** Maximum distinct query terms evaluated. */
export declare const HISTORY_TERMS_MAX = 24;
/** Default and maximum hits returned by `search_history`. */
export declare const HISTORY_HITS_DEFAULT = 5;
export declare const HISTORY_HITS_MAX = 10;
/** Maximum newest visible (`user`/`assistant`) entries scanned per search. */
export declare const HISTORY_SCAN_MAX = 4000;
/** Maximum characters per hit snippet, and total snippet budget across hits. */
export declare const HISTORY_SNIPPET_MAX = 400;
export declare const HISTORY_HITS_CHARS_MAX = 4000;
/** Default and maximum context messages returned on each side by `read_history`. */
export declare const HISTORY_SIDE_DEFAULT = 3;
export declare const HISTORY_SIDE_MAX = 6;
/** Maximum characters per message in a window, and total window character budget. */
export declare const HISTORY_WINDOW_ENTRY_MAX = 1500;
export declare const HISTORY_WINDOW_CHARS_MAX = 8000;
export declare const SEARCH_HISTORY_TOOL = "search_history";
export declare const READ_HISTORY_TOOL = "read_history";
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
/**
 * CJK-aware tokenization: emits lowercased Latin/Unicode words and overlapping
 * 2-char CJK bigrams (falling back to 1-char tokens for isolated CJK characters).
 */
export declare function tokenizeHistoryTerms(text: string): string[];
/**
 * Search this conversation's own non-thinking (`user` / `assistant`) messages
 * with CJK-aware tokenization, exact-phrase boost, and IDF-weighted BM25.
 */
export declare function searchThreadHistory(entries: readonly ThreadEntry[], input: unknown): HistorySearchResult;
/**
 * Read a small bounded window of visible (`user` / `assistant`) messages
 * centered on `around_seq` returned by `search_history`.
 */
export declare function readThreadWindow(entries: readonly ThreadEntry[], input: unknown): HistoryWindowResult;
/**
 * Built-in bounded history search tools for a single hosted conversation.
 * Supplied `read` closes strictly over this conversation's projected transcript.
 */
export declare function historySearchTools(read: () => Promise<readonly ThreadEntry[]>): RuntimeTools;
