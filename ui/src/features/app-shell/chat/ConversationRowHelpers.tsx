import { useState } from "react";
import { useLocale } from "../../../lib/locale";
import type { ThreadRef } from "../../../lib/types";
import type { StagedWrite } from "../../decisions/stagedWrite";
import { ThreadItemView, type Density } from "../../home/ThreadView";
import { isExternalToolDecision } from "../../home/TurnRichCards";
import { stepSummary, toolApprovalDecisionId, type PendingAttachment, type ThreadItem, type ThreadRun } from "../../home/thread";
import { activityAfterStagedTool, stagedInTurn } from "../../home/turnCards";
import CorrectionReport from "../../wiki/CorrectionReport";
import ChatFrame from "./ChatFrame";
import DirectiveCard, { ConfirmationCard } from "./DirectiveCard";
import type { ActionContext } from "./actions";
import type { AppMode } from "./conversationTypes";
import { hideIds, type Directive } from "./directive";
import type { FrameRow } from "./frames";

export const emptyToolDecisions: readonly StagedWrite[] = [];
export const noToolDecisions = () => null;
export const noToolDecisionSubscription = () => () => {};

export function computeHomeToolState(
  items: ThreadItem[],
  runs: ThreadRun[],
  toolRows: readonly StagedWrite[],
  waiting: readonly StagedWrite[],
) {
  const toolNotes = new Map<string, StagedWrite>();
  const toolsByRun = new Map<string, { all: readonly StagedWrite[]; visible: readonly StagedWrite[]; continuing: boolean }>();
  const pendingIds = new Set(waiting.map((write) => write.id));
  const decidedById = new Map(
    toolRows
      .filter((write) => write.status !== "pending" && !isExternalToolDecision(write))
      .map((write) => [write.id, write]),
  );
  const external = toolRows.filter(isExternalToolDecision);
  const externalIds = new Set(external.map((write) => write.id));
  if (external.length === 0) return { toolNotes, toolsByRun, pendingIds, externalIds, decidedById };
  const byId = new Map(external.map((write) => [write.id, write]));
  const seen = new Set<string>();
  for (const item of items) {
    if (item.type !== "operator") continue;
    const id = toolApprovalDecisionId(item.entry);
    if (id === null || seen.has(id)) continue;
    const write = byId.get(id);
    if (!write || write.status === "pending") continue;
    seen.add(id);
    toolNotes.set(item.key, write);
  }
  // A repeated request can point at the same server action. Keep its one
  // visible review (or fallback receipt) by the most recent matching turn.
  for (let i = runs.length - 1; i >= 0; i--) {
    const run = runs[i];
    if (!run.turn) continue;
    const entries = run.items.flatMap((item) => item.type === "tools" ? item.entries : item.type === "pending" ? [] : [item.entry]);
    const tools = stagedInTurn(entries, external);
    if (tools.length === 0) continue;
    const visible = tools.filter((write) => {
      if (seen.has(write.id)) return false;
      seen.add(write.id);
      return true;
    });
    toolsByRun.set(run.key, { all: tools, visible, continuing: activityAfterStagedTool(entries, tools).continuing });
  }
  return { toolNotes, toolsByRun, pendingIds, externalIds, decidedById };
}

export function visibleQuestion(items: ThreadItem[], index: number): string {
  for (let cursor = index - 1; cursor >= 0; cursor--) {
    const item = items[cursor];
    if (item.type === "operator") return item.entry.text;
    if (item.type === "pending") return item.pending.text;
  }
  return "";
}

/** Text an app directive may be read from. A thinking entry is deliberately
 *  absent: reasoning is the model's private text, never an operator message, so
 *  it can never open a confirm/frame directive. Its ids are still redacted by
 *  `hidden()` because the block is visible when expanded. */
export const itemText = (item: ThreadItem): string | null =>
  item.type === "operator" || item.type === "answer" || item.type === "commentary"
    ? item.entry.text
    : item.type === "pending"
      ? item.pending.text
      : null;

/** The same item with every internal id rewritten (host constant, D4). */
/** Alias for the grouped path: AppPane has its own `hidden` count. */
export const hideItem = (item: ThreadItem): ThreadItem => hidden(item);

export function hidden(item: ThreadItem): ThreadItem {
  switch (item.type) {
    case "operator":
    case "answer":
    case "commentary":
    case "thinking":
      return { ...item, entry: { ...item.entry, text: hideIds(item.entry.text) } };
    case "pending":
      return { ...item, pending: { ...item.pending, text: hideIds(item.pending.text) } };
    case "tools":
      return { ...item, entries: item.entries.map((e) => ({ ...e, text: hideIds(e.text) })) };
    default:
      return item;
  }
}

/**
 * The live preview goes through the same `hideIds` rewrite as committed app
 * text (CAD-2228). A trailing `ctx-` that has no identifier character yet is
 * held back: the next frame completes it and the whole identifier is
 * rewritten, so a chunk boundary can never paint a partial id in place of a
 * later raw one.
 */
export function redactPreview(text: string): string {
  const redacted = hideIds(text);
  return /\bctx-$/.test(redacted) ? redacted.slice(0, -"ctx-".length) : redacted;
}

/** Copy the already-projected answer, never the raw transcript entry. */
export function CopyAnswerButton({ text, label, copiedLabel, inlineLabel }: { text: string; label: string; copiedLabel: string; inlineLabel?: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <button
      type="button"
      className={inlineLabel ? "lnk text-micro app-chat-answer-copy" : "app-chat-iconbtn"}
      data-chat-header-copy={inlineLabel ? undefined : true}
      aria-label={copied ? copiedLabel : label}
      title={copied ? copiedLabel : label}
      onClick={() => {
        void navigator.clipboard
          ?.writeText(text)
          .then(() => {
            setCopied(true);
            window.setTimeout(() => setCopied(false), 1600);
          })
          .catch(() => undefined);
      }}
    >
      {copied ? (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="m5 12.5 4.5 4.5L19 7.5" />
        </svg>
      ) : (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <rect x="8" y="8" width="11" height="11" rx="2" />
          <path d="M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2" />
        </svg>
      )}
      {inlineLabel && (copied ? copiedLabel : inlineLabel)}
    </button>
  );
}

export function AppRow({
  item,
  directive,
  frame,
  mode,
  density,
  readOnly,
  actions,
  onFail,
  onRetry,
  onDiscard,
  onReusePrompt,
  onRerunPrompt,
  turnBusy = false,
  question = "",
}: {
  item: ThreadItem;
  directive: Directive | null;
  frame: FrameRow | undefined;
  mode: AppMode;
  density: Density;
  readOnly: boolean;
  actions: ActionContext;
  onFail: (tag: string) => void;
  onRetry: (
    message: string,
    text: string,
    refs?: ThreadRef[],
    attachments?: PendingAttachment[],
  ) => void;
  onDiscard: (message: string) => void;
  onReusePrompt?: (text: string, refs?: ThreadRef[]) => void;
  onRerunPrompt?: (text: string, refs?: ThreadRef[]) => void;
  turnBusy?: boolean;
  question?: string;
}) {
  const { t } = useLocale();
  if (directive?.kind === "card") return <DirectiveCard card={directive.card} fields={directive.fields} actions={actions} />;
  if (directive?.kind === "confirmation") return <ConfirmationCard />;
  if (directive?.kind === "frame" && frame) {
    if (frame.state === "closed") return <p className="text-micro text-ink-500" data-chat-frame-state="closed">{t("Preview closed")}</p>;
    if (frame.state === "updated") return <p className="text-micro text-ink-500" data-chat-frame-state="updated">{t("Preview updated above")}</p>;
    return (
      <ChatFrame
        installId={mode.installId}
        tag={frame.tag}
        size={frame.size}
        directive={{ kind: frame.match, data: frame.data }}
        onFail={onFail}
      />
    );
  }
  // Plain text: a failed or refused directive reads as its message.
  if (item.type === "system" && item.entry.payload?.source !== "permission") {
    return <p className="text-micro text-ink-500">· {hideIds(stepSummary(item.entry.text))}</p>;
  }
  const shown = hidden(item);
  return (
    <>
      <ThreadItemView
        item={shown}
        density={density}
        readOnly={readOnly}
        onRetry={onRetry}
        onDiscard={onDiscard}
        onReusePrompt={onReusePrompt}
        onRerunPrompt={onRerunPrompt}
        turnBusy={turnBusy}
      />
      {shown.type === "answer" && <CorrectionReport question={hideIds(question)} answer={shown.entry.text} />}
    </>
  );
}
