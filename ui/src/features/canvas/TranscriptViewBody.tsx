import { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useTranslate } from "../../lib/locale";
import { IconClose } from "../../ui/icons";
import RowMenu, { type RowMenuItem } from "../../ui/RowMenu";
import { composerDraftState, requestComposerFocus, setComposerRefs } from "../app-shell/chat/composerStore";
import {
  chunkIndexForOffset,
  formatOffsetMmSs,
  retryMeetingChunk,
  toggleMeetingRowMarker,
  useOptionalMeetingSession,
  type MeetingMarkerKind,
  type MeetingTranscriptChunk,
} from "../home/meetingCaptureStore";
import { makeTranscriptRef } from "./askRefs";
import type { TranscriptViewRef } from "./canvasStore";

export { chunkIndexForOffset };

type TranscriptFilter = "all" | "decisions" | "actions" | "failed";

export default function TranscriptViewBody({
  view,
  onOpenMinutes,
  tabRow,
  composerKey,
  sheet,
  expanded,
  canExpand,
  onExpand,
  onClose,
  onPaneClose,
}: {
  onOpenMinutes?: () => void;
  tabRow?: HTMLElement | null;
  view: TranscriptViewRef;
  composerKey: string | null;
  sheet: boolean;
  expanded: boolean;
  canExpand: boolean;
  onExpand: () => void;
  onClose: () => void;
  onPaneClose?: () => void;
}) {
  const t = useTranslate();
  const session = useOptionalMeetingSession(view.sessionId);
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<TranscriptFilter>("all");
  const [copied, setCopied] = useState(false);
  const highlightRowRef = useRef<HTMLLIElement | null>(null);

  const chunks = session?.chunks ?? [];
  const markers = session?.markers ?? [];
  const doneCount = chunks.filter((c) => c.status === "done").length;
  const failedCount = chunks.filter((c) => c.status === "failed").length;
  const isLive = session?.phase === "recording";

  const markerKindsByChunk = useMemo(() => {
    const map = new Map<number, Set<MeetingMarkerKind>>();
    if (chunks.length === 0) return map;
    for (const marker of markers) {
      const idx = chunkIndexForOffset(chunks, marker.offsetMs);
      if (idx < 0) continue;
      let kinds = map.get(idx);
      if (!kinds) {
        kinds = new Set<MeetingMarkerKind>();
        map.set(idx, kinds);
      }
      kinds.add(marker.kind);
    }
    return map;
  }, [chunks, markers]);

  const { decisionChunkCount, actionChunkCount } = useMemo(() => {
    let decisions = 0;
    let actions = 0;
    for (const kinds of markerKindsByChunk.values()) {
      if (kinds.has("decision")) decisions += 1;
      if (kinds.has("action")) actions += 1;
    }
    return { decisionChunkCount: decisions, actionChunkCount: actions };
  }, [markerKindsByChunk]);

  const needle = query.trim().toLowerCase();
  const visibleChunks = useMemo(() => {
    return chunks.filter((chunk) => {
      const kinds = markerKindsByChunk.get(chunk.index);
      if (filter === "decisions" && !kinds?.has("decision")) return false;
      if (filter === "actions" && !kinds?.has("action")) return false;
      if (filter === "failed" && chunk.status !== "failed") return false;
      if (needle) {
        const ts = formatOffsetMmSs(chunk.startOffsetMs).toLowerCase();
        if (!chunk.text.toLowerCase().includes(needle) && !ts.includes(needle)) return false;
      }
      return true;
    });
  }, [chunks, markerKindsByChunk, filter, needle]);

  const highlightedIndex =
    session?.highlightOffsetMs !== null && session?.highlightOffsetMs !== undefined
      ? chunkIndexForOffset(chunks, session.highlightOffsetMs)
      : -1;

  useEffect(() => {
    if (!session || session.highlightSeq === 0 || highlightedIndex < 0) return;
    highlightRowRef.current?.scrollIntoView?.({ block: "center" });
  }, [session?.highlightSeq, highlightedIndex]);

  const citeSegment = (chunk: MeetingTranscriptChunk) => {
    if (!composerKey) return;
    const timestamp = formatOffsetMmSs(chunk.startOffsetMs);
    const ref = makeTranscriptRef({
      sessionId: view.sessionId,
      title: session?.title ?? view.title,
      timestamp,
      offsetMs: chunk.startOffsetMs,
      passage: chunk.text,
    });
    const prevRefs = composerDraftState(composerKey).refs;
    setComposerRefs(composerKey, [...prevRefs, ref]);
    requestComposerFocus(composerKey);
    if (sheet) onClose();
  };

  const copyTranscript = () => {
    const lines = chunks
      .filter((c) => c.status === "done" && c.text.trim() !== "")
      .map((c) => `[${formatOffsetMmSs(c.startOffsetMs)}] ${c.text.trim()}`);
    if (lines.length === 0) return;
    void navigator.clipboard
      ?.writeText(lines.join("\n"))
      .then(() => {
        setCopied(true);
        window.setTimeout(() => setCopied(false), 1600);
      })
      .catch(() => undefined);
  };

  const pillLabel = isLive ? "LIVE" : session?.phase === "paused" ? "PAUSE" : "TXT";
  const subParts = [
    formatOffsetMmSs(session?.elapsedMs ?? 0),
    session?.language ?? "",
    `${doneCount} ${t("chunks synced")}`,
  ].filter(Boolean);

  const docked = tabRow !== undefined;
  const badge = <span title={subParts.join(" · ")} className={`arttype cv-tr-badge num${isLive ? " is-live" : ""}`}>{pillLabel}</span>;
  const viewActions: RowMenuItem[] = [];
  if (onOpenMinutes) viewActions.push({ key: "minutes", label: t("Open Minutes"), onSelect: onOpenMinutes });
  if (doneCount > 0) viewActions.push({ key: "copy", label: t(copied ? "Copied" : "Copy"), onSelect: copyTranscript });
  if (!sheet && canExpand) viewActions.push({ key: "expand", label: t(expanded ? "Collapse canvas" : "Expand canvas"), onSelect: onExpand });

  return (
    <div className="cv-board-wrap" data-transcript-view data-session-id={view.sessionId}>
      {docked ? (tabRow && createPortal(<>
        {badge}
        {viewActions.length > 0 && <span className="cv-fold"><RowMenu label={t("More actions")} items={viewActions} /></span>}
        {!sheet && <button type="button" className="cv-iconbtn" onClick={onClose} aria-label={t("Close canvas")}><IconClose size={12} /></button>}
      </>, tabRow)) : <header className="cv-head">
        {sheet ? (
          <button
            type="button"
            className="cv-iconbtn cv-back"
            onClick={onClose}
            aria-label={t("Back to chat")}
          >
            <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
              <path d="m15 18-6-6 6-6" />
            </svg>
          </button>
        ) : null}
        {badge}
        <span className="cv-title">
          <b title={session?.title ?? view.title}>{session?.title ?? view.title}</b>
          <span className="num">{subParts.join(" · ")}</span>
        </span>
        {!sheet ? (
          <>
            <button
              type="button"
              className="cv-iconbtn"
              onClick={onExpand}
              disabled={!canExpand}
              aria-pressed={expanded}
              aria-label={t("Expand canvas")}
              title={t("Expand canvas")}
            >
              <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
                {expanded ? <path d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5" /> : <path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5" />}
              </svg>
            </button>
            <button
              type="button"
              className="cv-iconbtn"
              onClick={onPaneClose ?? onClose}
              aria-label={t(onPaneClose ? "Close pane" : "Close canvas")}
              title={onPaneClose ? t("Close pane — the view stays in the tabs") : undefined}
            >
              <IconClose size={12} />
            </button>
          </>
        ) : null}
        {onOpenMinutes || doneCount > 0 ? (
          <div className="cv-tools">
            {onOpenMinutes ? (
              <button
                type="button"
                className="btn btn-ghost btn-sm"
                onClick={onOpenMinutes}
                data-tr-minutes
              >
                {t("Open Minutes")}
              </button>
            ) : null}
            {doneCount > 0 ? (
              <button
                type="button"
                className="btn btn-ghost btn-sm"
                onClick={copyTranscript}
                data-tr-copy
              >
                {copied ? t("Copied") : t("Copy")}
              </button>
            ) : null}
          </div>
        ) : null}
      </header>}

      <div className="cv-tr-toolbar">
        <input
          type="search"
          className="cv-tr-search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={t("Filter transcript…")}
          aria-label={t("Filter transcript…")}
          data-tr-search
        />
        <div className="cv-filter-bar" role="group" aria-label={t("Transcript filters")}>
          <button
            type="button"
            className="cv-filter-chip"
            aria-pressed={filter === "all"}
            onClick={() => setFilter("all")}
            data-tr-filter="all"
          >
            {t("All")}
          </button>
          <button
            type="button"
            className="cv-filter-chip"
            aria-pressed={filter === "decisions"}
            onClick={() => setFilter("decisions")}
            data-tr-filter="decisions"
          >
            {decisionChunkCount > 0 ? `${t("Decisions")} (${decisionChunkCount})` : t("Decisions")}
          </button>
          <button
            type="button"
            className="cv-filter-chip"
            aria-pressed={filter === "actions"}
            onClick={() => setFilter("actions")}
            data-tr-filter="actions"
          >
            {actionChunkCount > 0 ? `${t("Actions")} (${actionChunkCount})` : t("Actions")}
          </button>
          {failedCount > 0 ? (
            <button
              type="button"
              className="cv-filter-chip"
              aria-pressed={filter === "failed"}
              onClick={() => setFilter("failed")}
              data-tr-filter="failed"
            >
              {t("Failed")} ({failedCount})
            </button>
          ) : null}
        </div>
      </div>

      <div className="cv-body cv-tr-scroll" data-canvas-body>
        {visibleChunks.length === 0 ? (
          <div className="cv-board-empty" data-tr-empty>
            <p className="text-label text-ink-300 m-0">
              {chunks.length === 0
                ? isLive
                  ? t("Listening for speech… First segment arrives after 10 seconds.")
                  : t("No transcript segments yet.")
                : t("No matching transcript segments.")}
            </p>
          </div>
        ) : (
          <ol className="cv-tr-list" data-tr-list>
            {visibleChunks.map((chunk) => {
              const ts = formatOffsetMmSs(chunk.startOffsetMs);
              const kinds = markerKindsByChunk.get(chunk.index);
              const hasDecision = Boolean(kinds?.has("decision"));
              const hasAction = Boolean(kinds?.has("action"));
              const highlighted = chunk.index === highlightedIndex && (session?.highlightSeq ?? 0) > 0;
              return (
                <li
                  key={`${chunk.index}-${chunk.requestId}`}
                  ref={highlighted ? highlightRowRef : undefined}
                  className="cv-tr-row"
                  data-chunk-index={chunk.index}
                  data-chunk-status={chunk.status}
                  data-highlighted={highlighted ? "true" : undefined}
                >
                  <div className="cv-tr-gutter">
                    <span className="cv-tr-ts num" data-tr-ts>
                      [{ts}]
                    </span>
                    {hasDecision ? (
                      <span className="cv-tr-marker num is-decision" data-tr-marker="decision">
                        {t("Decision")}
                      </span>
                    ) : null}
                    {hasAction ? (
                      <span className="cv-tr-marker num is-action" data-tr-marker="action">
                        {t("Action")}
                      </span>
                    ) : null}
                  </div>
                  <div className="cv-tr-content">
                    {chunk.status === "done" ? (
                      chunk.text ? (
                        <p className="cv-tr-text"><bdi>{chunk.text}</bdi></p>
                      ) : (
                        <p className="cv-tr-muted text-micro">{t("No speech detected in this segment.")}</p>
                      )
                    ) : chunk.status === "failed" ? (
                      <div className="cv-tr-fail">
                        <span className="text-micro text-fail">
                          {chunk.errorText ? t(chunk.errorText) : t("Segment failed to transcribe.")}
                        </span>
                        {chunk.audioBase64 ? (
                          <button
                            type="button"
                            className="btn btn-ghost btn-sm"
                            onClick={() => retryMeetingChunk(view.sessionId, chunk.index)}
                            data-tr-retry={chunk.index}
                          >
                            {t("Retry")}
                          </button>
                        ) : null}
                      </div>
                    ) : (
                      <p className="cv-tr-muted text-micro" data-tr-pending>
                        {chunk.status === "transcribing" ? t("Transcribing segment…") : t("Queued for transcription…")}
                      </p>
                    )}
                  </div>
                  {chunk.status === "done" && chunk.text ? (
                    <div className="cv-tr-row-actions">
                      <button
                        type="button"
                        className={`btn btn-ghost btn-sm cv-tr-tag is-decision${hasDecision ? " is-active" : ""}`}
                        aria-pressed={hasDecision}
                        onClick={() => toggleMeetingRowMarker(view.sessionId, "decision", chunk.startOffsetMs)}
                        data-tr-toggle-decision={chunk.index}
                      >
                        {t(hasDecision ? "Decision" : "+ Decision")}
                      </button>
                      <button
                        type="button"
                        className={`btn btn-ghost btn-sm cv-tr-tag is-action${hasAction ? " is-active" : ""}`}
                        aria-pressed={hasAction}
                        onClick={() => toggleMeetingRowMarker(view.sessionId, "action", chunk.startOffsetMs)}
                        data-tr-toggle-action={chunk.index}
                      >
                        {t(hasAction ? "Action" : "+ Action")}
                      </button>
                      {composerKey ? (
                        <button
                          type="button"
                          className="btn btn-ghost btn-sm cv-tr-cite"
                          onClick={() => citeSegment(chunk)}
                          data-tr-cite={chunk.index}
                        >
                          {t("+ Cite in chat")}
                        </button>
                      ) : null}
                    </div>
                  ) : null}
                </li>
              );
            })}
          </ol>
        )}
      </div>

      <footer className="cv-foot">
        <span>
          {isLive
            ? t("Live transcription · 10s segments")
            : session?.phase === "submitted"
              ? t("Submitted to assistant for Meeting Minutes")
              : t("Live transcript")}
        </span>
      </footer>
    </div>
  );
}
