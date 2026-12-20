import { useContext, useState } from "react";
import { useTranslate } from "../../lib/locale";
import type { ThreadRef } from "../../lib/types";
import Md from "../../ui/Md";
import { attachMeta } from "../app-shell/chat/attach";
import { askLabel } from "../canvas/askRefs";
import { useImageConversation } from "../canvas/imageConversation";
import { openWorkbook } from "../canvas/canvasStore";
import { hostedOrigin } from "../auth/hosted";
import AttachmentMedia, { openAttachmentInTab } from "./AttachmentMedia";
import PdfPageAction, { PdfPageTarget } from "./PdfPageAction";
import { ACTION_MARK } from "./formModel";
import { stepSummary, type PendingAttachment, type ThreadEntry } from "./thread";
import { carriesSecret } from "../app-shell/chat/directive";
import { fileKind } from "./fileKind";

/**
 * CAD-1782: the assistant's reasoning, collapsed. The answer follows as its
 * own row, so reasoning is context rather than part of the reply.
 */
export function ThinkingNote({ entry }: { entry: ThreadEntry }) {
  const t = useTranslate();
  const [open, setOpen] = useState(false);
  // Guard 10 applies to what is shown, not only to what is interpreted: a
  // reasoning block carrying `confirm_token`/`request_id` is withheld whole,
  // in the app pane and on Home alike.
  const withheld = carriesSecret(entry.text);
  const shown = withheld ? t("Reasoning withheld — it contained a request token.") : entry.text;
  return (
    <div className="steps thinknote min-w-0" data-kind="thinking" data-open={open || undefined}>
      <button
        type="button"
        className="steps-head"
        aria-expanded={open}
        onClick={() => setOpen((o) => !o)}
      >
        <span className="steps-caret num shrink-0" aria-hidden>
          ›
        </span>
        <span className="shrink-0">{t("Thinking")}</span>
        <span className="num truncate min-w-0 text-ink-500">· {stepSummary(shown)}</span>
      </button>
      <div className="steps-body">
        <div className="steps-inner">
          <div
            className="text-secondary text-ink-400 italic whitespace-pre-wrap break-words min-w-0"
            data-thinking-body
          >
            {shown}
          </div>
        </div>
      </div>
    </div>
  );
}

/**
 * A system entry too long for the divider line (CAD-551 r2): the
 * session's bootstrap briefing or another multi-line note, closed by
 * default, opened into left-aligned GFM — never centred text.
 */
export function SystemNote({
  entry,
  briefing,
  onOpenIssue,
}: {
  entry: ThreadEntry;
  briefing: boolean;
  onOpenIssue?: (id: string) => void;
}) {
  const t = useTranslate();
  const [open, setOpen] = useState(false);
  return (
    <div className="steps sysnote min-w-0" data-kind={briefing ? "briefing" : "system-note"} data-open={open || undefined}>
      <button
        type="button"
        className="steps-head"
        aria-expanded={open}
        onClick={() => setOpen((o) => !o)}
      >
        <span className="steps-caret num shrink-0" aria-hidden>
          ›
        </span>
        <span className="shrink-0">{briefing ? t("Session briefing") : t("Details")}</span>
        <span className="num truncate min-w-0 text-ink-500">· {stepSummary(entry.text)}</span>
      </button>
      <div className="steps-body">
        <div className="steps-inner">
          <div className="issue-reader text-secondary text-ink-300 break-words min-w-0" data-briefing-body>
            <Md text={entry.text} onOpen={onOpenIssue} />
          </div>
        </div>
      </div>
    </div>
  );
}

/** CAD-2285: an operator message citing a form is that form's answer. */
export const isFormAnswer = (refs: ThreadRef[]): boolean => refs.some((r) => r.kind === "surface");
/** The answer's readable lines; the A2UI action after them is for the master. */
export const formAnswerText = (text: string, refs: ThreadRef[]): string =>
  isFormAnswer(refs) ? text.split(ACTION_MARK)[0] : text;

/** The subjects an operator bubble cites (CAD-574 `refs`) — one chip
 *  each under the text, except a form answer's `surface` ref, which the
 *  bubble names instead. An `issue` ref is a real link to its page so a
 *  result sent with citations is one tap from the work it names
 *  (CAD-1574); other kinds stay a label. */
export function RefChips({ refs: all, onOpenIssue }: { refs: ThreadRef[]; onOpenIssue?: (id: string) => void }) {
  const t = useTranslate();
  const refs = all.filter((r) => r.kind !== "surface");
  if (refs.length === 0) return null;
  return (
    <span className="refsrow" aria-label={t("cited rows")}>
      {refs.map((r) =>
        r.kind === "issue" && onOpenIssue ? (
          <span key={`${r.kind}:${r.id}`} className="refchip num" title={`${r.kind}:${r.id}`}>
            {r.kind}:
            <button type="button" className="lnk num" onClick={() => onOpenIssue(r.id)}>
              {r.id}
            </button>
          </span>
        ) : (
          <span key={`${r.kind}:${r.id}`} className="refchip num" title={`${r.kind}:${r.id}`}>
            {askLabel(r)}
          </span>
        ),
      )}
    </span>
  );
}

/** The reason a `turn_result` failed (its `payload.error`), or null when
 *  the turn did not fail. `billing_unavailable` names the owner's action;
 *  other reasons are shown as the daemon gave them. */
export function turnFailure(entry: ThreadEntry, t: (english: string) => string): string | null {
  const p = entry.payload;
  const error = typeof p?.error === "string" ? p.error.trim() : "";
  if (p?.status !== "failed" && !error) return null;
  if (error.includes("billing_unavailable"))
    return t("Assistant could not run: billing is not set up for this company. The company owner needs to set up billing.");
  return error ? `${t("Assistant could not finish this turn")}: ${error}` : t("Assistant could not finish this turn.");
}

/** CAD-1168: `payload.attachments` as typed rows — a malformed value
 *  reads as none. The stored row carries only daemon-resolved metadata
 *  ({id,name,size,mime,sha256}); the UI never makes a path or URL of it. */
export interface EntryAttachment {
  id: string;
  name: string;
  size: number;
  mime: string;
}

export function entryAttachments(payload: unknown): EntryAttachment[] {
  const arr = (payload as { attachments?: unknown } | null)?.attachments;
  if (!Array.isArray(arr)) return [];
  return arr.filter(
    (a): a is EntryAttachment =>
      !!a &&
      typeof a === "object" &&
      typeof (a as EntryAttachment).id === "string" &&
      typeof (a as EntryAttachment).name === "string" &&
      typeof (a as EntryAttachment).size === "number" &&
      typeof (a as EntryAttachment).mime === "string",
  );
}

/** Optimistic attachment rows carried on a pending send while it awaits its
 *  stored `operator` entry. Entries that carry `{id}` only (for example a retry
 *  seeded from a legacy envelope) omit chips until the stored row arrives. */
export function pendingAttachments(attachments?: PendingAttachment[]): EntryAttachment[] {
  if (!Array.isArray(attachments)) return [];
  return attachments.filter(
    (a): a is EntryAttachment =>
      !!a &&
      typeof a.id === "string" &&
      typeof a.name === "string" &&
      typeof a.size === "number" &&
      typeof a.mime === "string",
  );
}

/** CAD-1462: past this many sent files the extras sit behind a +N more
 *  disclosure — the same collapse point the draft strip uses. */
const SENT_CHIP_LIMIT = 3;

/** The operator bubble's retained files as the mock's `.sentchips` row:
 *  compact read-only chips — extension tag, name, `size · kind` — that
 *  wrap beside the bubble and collapse past three behind a
 *  keyboard-accessible +N more. CAD-2219 adds the file itself above the
 *  row: an image thumbnail (lightbox on click) or an inline video, and a
 *  PDF chip opens the board's own inline read in a new tab. A file that
 *  the board cannot serve keeps the plain chip; no remove or retry
 *  affordance — these already sent. */
export function AttachmentRows({ files, sent = false }: { files: EntryAttachment[]; sent?: boolean }) {
  const t = useTranslate();
  const conversation = useImageConversation();
  const pageTarget = useContext(PdfPageTarget);
  // The attachment read exists on the hosted board only; a local board keeps
  // the chips exactly as they were.
  const hosted = hostedOrigin(typeof window === "undefined" ? null : window.location.hostname);
  const [expanded, setExpanded] = useState(false);
  if (files.length === 0) return null;
  const collapsed = !expanded && files.length > SENT_CHIP_LIMIT;
  const shown = collapsed ? files.slice(0, SENT_CHIP_LIMIT) : files;
  return (
    <>
      <AttachmentMedia files={files} conversation={conversation} hosted={hosted} />
      <div className="sentchips" data-entry-attachments>
        {shown.map((f) => {
          const title = `${f.name} · ${f.size} B · ${f.mime}`;
          // CAD-2436: a file tile — a type badge coloured by kind, the full
          // name, and its size and type on a quiet second line.
          const body = (
            <>
              <span className="sentchip-ext" aria-hidden>
                {sentExt(f.name)}
              </span>
              <span className="sentchip-text">
                <span className="sentchip-name">{f.name}</span>
                <span className="sentchip-meta">{attachMeta(f.name, f.size, t)}</span>
              </span>
            </>
          );
          if (f.mime === "application/pdf" && conversation !== null) {
            if (sent && pageTarget?.destination.conversation === conversation) {
              return (
                <PdfPageAction key={`${f.id}:${pageTarget.key}:${conversation}`} source={{ file: f, conversation }}
                  target={pageTarget} tileTitle={title}>
                  {body}
                </PdfPageAction>
              );
            }
            if (hosted) {
              return (
                <button key={f.id} type="button" className="sentchip" data-kind="pdf"
                  title={`${title} — ${t("(opens in a new tab)")}`}
                  onClick={() => openAttachmentInTab(f.id, conversation)}>
                  {body}
                </button>
              );
            }
          }
          if (sent && hosted && conversation !== null && f.mime === "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet") {
            return (
              <button key={f.id} type="button" className="sentchip" data-kind="text"
                title={`${title} — ${t("Preview workbook")}`} onClick={() => openWorkbook(conversation, f)}>
                {body}
              </button>
            );
          }
          return (
            <span key={f.id} className="sentchip" data-kind={fileKind(f.mime)} title={title}>
              {body}
            </span>
          );
        })}
        {collapsed && (
          <button
            type="button"
            className="lnk app-chat-more"
            aria-expanded="false"
            onClick={() => setExpanded(true)}
          >
            +{files.length - shown.length} {t("more")}
          </button>
        )}
        {expanded && files.length > SENT_CHIP_LIMIT && (
          <button
            type="button"
            className="lnk app-chat-more"
            aria-expanded="true"
            onClick={() => setExpanded(false)}
          >
            {t("Show less")}
          </button>
        )}
      </div>
    </>
  );
}

/** The chip's type tag — the uppercased extension, `FILE` when a name
 *  has none. */
function sentExt(name: string): string {
  const parts = name.split(".");
  const ext = parts.length > 1 ? parts[parts.length - 1].trim() : "";
  return ext ? ext.toUpperCase().slice(0, 5) : "FILE";
}

/** `payload.refs` as typed refs — a malformed value reads as none. */
export function entryRefs(payload: unknown): ThreadRef[] {
  const arr = (payload as { refs?: unknown } | null)?.refs;
  if (!Array.isArray(arr)) return [];
  return arr.filter(
    (r): r is ThreadRef =>
      !!r && typeof r === "object" &&
      typeof (r as ThreadRef).kind === "string" &&
      typeof (r as ThreadRef).id === "string",
  );
}
