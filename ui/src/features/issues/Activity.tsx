import { useEffect, useMemo, useRef, useState } from "react";
import { type ResourceState } from "../../lib/cache";
import { api, ApiError } from "../../lib/api";
import { resources } from "../../lib/resources";
import type { IssueHistoryEntry } from "../../lib/types";
import Button from "../../ui/Button";
import Md from "../../ui/Md";
import Select from "../../ui/Select";
import MentionPicker from "../mentions/MentionPicker";
import { handleMentionKeyDown } from "../mentions/candidates";
import {
  applyMention,
  filterMentionCandidates,
  findActiveMention,
  startsWithNote,
  type MentionCandidate,
} from "../mentions/mentions";
import { isHistoryUnsupportedError, timelineRows } from "./model";
import { type IssuePageProps as Props } from "./issuePageProps";
import { ReadNotice } from "./issuePageShared";
import { ActivitySkeleton } from "./IssueSkeleton";
import { useLocale } from "../../lib/locale";

const TONE: Record<string, string> = {
  done: "bg-ok",
  now: "bg-accent",
  warn: "bg-warn",
  wait: "bg-ink-600",
};

export function Activity({
  id,
  rows,
  history,
  retryHistory,
  readOnly,
  rev,
  onWrite,
  onError,
  onOpen,
  mentionCandidates,
}: {
  id: string;
  rows: ReturnType<typeof timelineRows>;
  history: ResourceState<IssueHistoryEntry[]>;
  retryHistory: () => void;
  readOnly: boolean;
  rev: string;
  onWrite: Props["onWrite"];
  onError: Props["onError"];
  onOpen: (id: string) => void;
  mentionCandidates?: MentionCandidate[];
}) {
  const { t, formatDate, formatNumber } = useLocale();
  const [comment, setComment] = useState("");
  const [silentNote, setSilentNote] = useState(false);
  const [preview, setPreview] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [search, setSearch] = useState("");
  const [kindFilter, setKindFilter] = useState<"all" | "comments" | "changes">("all");
  const [sortOrder, setSortOrder] = useState<"newest" | "oldest">("newest");
  const [expandedRows, setExpandedRows] = useState<Record<string, boolean>>({});
  const [caret, setCaret] = useState(0);
  const [mentionHi, setMentionHi] = useState(0);
  const [mentionOffFor, setMentionOffFor] = useState<string | null>(null);
  const commentRef = useRef<HTMLTextAreaElement | null>(null);
  const pending = useRef(false);
  useEffect(() => {
    setSearch("");
    setKindFilter("all");
    setSortOrder("newest");
    setExpandedRows({});
  }, [id]);
  const activeMention =
    !preview && !busy && mentionCandidates && mentionCandidates.length > 0
      ? findActiveMention(comment, caret)
      : null;
  const mentionSpanKey = activeMention ? `${activeMention.start}:${activeMention.query}` : null;
  useEffect(() => {
    setMentionHi(0);
  }, [mentionSpanKey]);
  const mentionMatches =
    activeMention && mentionCandidates && mentionSpanKey !== mentionOffFor
      ? filterMentionCandidates(mentionCandidates, activeMention.query)
      : [];
  const selectableIndices = mentionMatches
    .map((candidate, index) => (candidate.active ? index : -1))
    .filter((index) => index >= 0);
  const mentionHiClamped =
    selectableIndices.length === 0
      ? -1
      : selectableIndices.includes(mentionHi)
        ? mentionHi
        : selectableIndices[0]!;
  const completeMention = (candidate: MentionCandidate) => {
    if (!activeMention || !candidate.active) return;
    const applied = applyMention(comment, activeMention, candidate);
    setComment(applied.text);
    setCaret(applied.caret);
    setMentionOffFor(null);
    requestAnimationFrame(() => {
      const el = commentRef.current;
      if (!el) return;
      el.focus();
      el.setSelectionRange(applied.caret, applied.caret);
    });
  };
  const send = async () => {
    const rawBody = comment.trim();
    if (!rawBody || readOnly || pending.current) return;
    const body = silentNote && !startsWithNote(rawBody) ? `/note ${rawBody}` : rawBody;
    pending.current = true;
    setBusy(true);
    setError(null);
    try {
      const result = await api.comment(id, body, rev);
      onWrite(result, `${id} comment`);
      setComment("");
      setSilentNote(false);
      setPreview(false);
    } catch (e) {
      setError(e instanceof Error ? e.message : t("Comment could not be posted."));
      onError(e, "comment");
      // Keep the draft and optimistic concurrency; the next explicit retry uses
      // a fresh revision after another writer changed the issue. Never replay it.
      if (e instanceof ApiError && e.status === 409) {
        const resource = resources.issue(id);
        await resource.invalidate();
        // Invalidation of an older in-flight read schedules one fresh follow-up.
        if (resource.get().inFlight) await resource.refresh();
      }
    } finally {
      pending.current = false;
      setBusy(false);
    }
  };
  const historyLoading =
    history.data === null && !history.error && (history.inFlight || history.status === "loading");
  const historyUnsupported = isHistoryUnsupportedError(history.error);
  const hasChangeRows = useMemo(() => rows.some((r) => !r.markdown), [rows]);
  const latestRow = rows.length >= 5 ? rows[0] ?? null : null;
  const filteredRows = useMemo(() => {
    const q = search.trim().toLowerCase();
    const matched = rows.filter((row) => {
      if (kindFilter === "comments" && !row.markdown) return false;
      if (kindFilter === "changes" && row.markdown) return false;
      if (!q) return true;
      return (
        row.title.toLowerCase().includes(q) ||
        row.detail.toLowerCase().includes(q)
      );
    });
    return sortOrder === "oldest" ? [...matched].reverse() : matched;
  }, [rows, search, kindFilter, sortOrder]);
  const jumpToComposer = () => {
    commentRef.current?.focus();
    commentRef.current?.scrollIntoView?.({ block: "center" });
  };
  return (
    <section className="grid gap-4">
      {historyLoading ? (
        <ActivitySkeleton />
      ) : !historyUnsupported ? (
        <ReadNotice name="history" state={history} retry={retryHistory} />
      ) : null}
      {rows.length === 0 && (historyUnsupported || (history.data !== null && !history.error)) ? (
        <div className="card px-4 py-8 text-center">
          <div className="text-cardtitle font-semibold text-ink-100">
            {t("No activity yet")}
          </div>
          <p className="text-secondary text-ink-400 mt-1">
            {t("Comments and changes to this issue will appear here.")}
          </p>
        </div>
      ) : rows.length > 0 ? (
        <>
          {latestRow && (
            <div className="issue-activity-pinned" data-testid="activity-pinned-latest">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-2 text-label">
                  <span className="pill bg-accent/15 text-accent">{t("Latest update")}</span>
                  <strong className="text-ink-100">{latestRow.title}</strong>
                  {latestRow.at && (
                    <span className="num text-micro text-ink-400">
                      {formatDate(latestRow.at, { dateStyle: "medium", timeStyle: "short" })}
                    </span>
                  )}
                </div>
                {!readOnly && (
                  <Button size="sm" variant="ghost" onClick={jumpToComposer}>
                    {t("Reply")}
                  </Button>
                )}
              </div>
              <p className="text-secondary text-ink-300 m-0 mt-1 line-clamp-2">
                {latestRow.detail.replace(/\s+/g, " ").trim().slice(0, 220)}
              </p>
            </div>
          )}
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h2 className="text-cardtitle font-semibold text-ink-100 m-0">
              {t("Recent activity")} ({formatNumber(filteredRows.length)})
            </h2>
            <div className="flex flex-wrap items-center gap-2">
              <input
                type="search"
                className="field text-label"
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                placeholder={t("Filter activity…")}
                aria-label={t("Filter activity")}
              />
              {hasChangeRows && (
                <div className="flex items-center gap-1" role="group" aria-label={t("Activity type")}>
                  {(["all", "comments", "changes"] as const).map((kind) => (
                    <button
                      key={kind}
                      type="button"
                      className={`chip cursor-pointer border ${
                        kindFilter === kind
                          ? "bg-accent/15 text-accent border-accent/40"
                          : "bg-ink-900 text-ink-300 border-ink-800 hover:text-ink-100"
                      }`}
                      aria-pressed={kindFilter === kind}
                      onClick={() => setKindFilter(kind)}
                    >
                      {t(kind === "all" ? "All" : kind === "comments" ? "Comments" : "Changes")}
                    </button>
                  ))}
                </div>
              )}
              <Select
                size="sm"
                value={sortOrder}
                aria-label={t("Sort activity")}
                options={[
                  { value: "newest", label: t("Newest first") },
                  { value: "oldest", label: t("Oldest first") },
                ]}
                onChange={(v) => setSortOrder(v === "oldest" ? "oldest" : "newest")}
              />
            </div>
          </div>
          {filteredRows.length === 0 ? (
            <p className="text-secondary text-ink-400 m-0">
              {t("No activity matches your filter.")}
            </p>
          ) : (
            <ol className="grid issue-timeline">
              {filteredRows.map((row, i) => {
                const rowKey = `${row.title}-${row.at ?? ""}-${i}`;
                const longText = row.detail.length > 450 || row.detail.split(/\r?\n/).length > 8;
                const expanded = Boolean(expandedRows[rowKey]);
                return (
                  <li key={rowKey} className="relative pl-5 pb-4">
                    <i
                      className={`absolute left-0 top-1.5 w-2 h-2 rounded-full ${TONE[row.tone]}`}
                    />
                    {i < filteredRows.length - 1 && (
                      <i className="absolute left-[3px] top-4 bottom-0 w-px bg-ink-700" />
                    )}
                    <div className="flex items-baseline justify-between gap-3">
                      <b className="text-ink-100 font-semibold">{row.title}</b>
                      {row.at && (
                        <span className="num text-micro text-ink-500">
                          {formatDate(row.at, { dateStyle: "medium", timeStyle: "short" })}
                        </span>
                      )}
                    </div>
                    <div
                      className={`issue-reader text-secondary text-ink-400 mt-0.5${
                        longText && !expanded ? " issue-comment-clamped" : ""
                      }`}
                    >
                      {row.markdown ? (
                        <Md text={row.detail} onOpen={onOpen} />
                      ) : (
                        row.detail
                      )}
                    </div>
                    {longText && (
                      <button
                        type="button"
                        className="lnk text-micro mt-1 bg-transparent border-0 p-0 cursor-pointer"
                        onClick={() =>
                          setExpandedRows((prev) => ({ ...prev, [rowKey]: !expanded }))
                        }
                      >
                        {t(expanded ? "Show less" : "Show more")}
                      </button>
                    )}
                  </li>
                );
              })}
            </ol>
          )}
        </>
      ) : null}
      {!readOnly && (
        <div className="card p-4 grid gap-2.5">
          <div className="flex items-baseline gap-2">
            <label className="slabel" htmlFor="issue-comment">
              {t("Comment")}
            </label>
            <Button
              variant="ghost"
              size="sm"
              disabled={busy}
              onClick={() => setPreview((v) => !v)}
            >
              {t(preview ? "Edit comment" : "Preview")}
            </Button>
            <button
              type="button"
              className="composer-silent-toggle ml-auto"
              aria-pressed={silentNote}
              disabled={busy}
              title={t("Silent note — post without notifying members or waking agents")}
              onClick={() => setSilentNote((v) => !v)}
            >
              <span>/note</span>
              <span>{t("Silent note")}</span>
            </button>
          </div>
          {preview ? (
            <div className="issue-reader card p-3 text-secondary text-ink-300 min-h-16">
              {comment.trim() ? (
                <Md text={comment} onOpen={onOpen} />
              ) : (
                <span className="text-ink-500">
                  {t("Write a comment to preview it.")}
                </span>
              )}
            </div>
          ) : (
            <div className="relative">
              {mentionMatches.length > 0 && (
                <MentionPicker
                  placement="below"
                  candidates={mentionMatches}
                  highlighted={mentionHiClamped}
                  onHighlight={setMentionHi}
                  onSelect={completeMention}
                />
              )}
              <textarea
                ref={commentRef}
                id="issue-comment"
                disabled={busy}
                className="field w-full !h-auto py-2 text-secondary"
                rows={3}
                value={comment}
                onChange={(e) => {
                  setMentionOffFor(null);
                  setCaret(e.target.selectionStart ?? e.target.value.length);
                  setComment(e.target.value);
                }}
                onClick={(e) => setCaret(e.currentTarget.selectionStart ?? e.currentTarget.value.length)}
                onKeyUp={(e) => setCaret(e.currentTarget.selectionStart ?? e.currentTarget.value.length)}
                onSelect={(e) => setCaret(e.currentTarget.selectionStart ?? e.currentTarget.value.length)}
                onKeyDown={(e) => {
                  if (e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229) return;
                  if (!activeMention) return;
                  handleMentionKeyDown(e, {
                    matches: mentionMatches,
                    selectableIndices,
                    highlightedIndex: mentionHiClamped,
                    onHighlight: setMentionHi,
                    onSelect: completeMention,
                    onDismiss: () => setMentionOffFor(mentionSpanKey),
                  });
                }}
                placeholder={t("Add an update or a question…")}
              />
            </div>
          )}
          {error && (
            <p className="text-secondary text-fail m-0" role="alert">
              {error}
            </p>
          )}
          <div className="flex">
            <Button
              variant="primary"
              loading={busy}
              disabled={!comment.trim()}
              onClick={send}
            >
              {t(busy ? "Posting…" : "Post comment")}
            </Button>
          </div>
        </div>
      )}
    </section>
  );
}
