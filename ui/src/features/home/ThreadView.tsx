import { createContext, memo, useContext, useEffect, useId, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { useTranslate } from "../../lib/locale";
import { AssistantFace, useAssistantActor } from "../assistant/AssistantIdentity";
import { displayName } from "../assistant/identity";
import type { ThreadRef } from "../../lib/types";
import Md, { healStreamingMarkdown } from "../../ui/Md";
import "../app-shell/app-shell.css";
import HireProposalCard from "../agents/HireProposalCard";
import TicketProposalCard from "../agents/TicketProposalCard";
import ArtifactCard from "../canvas/ArtifactCard";
import ImageBlock from "../canvas/ImageBlock";
import VideoBlock from "../canvas/VideoBlock";
import { ThreadPermission } from "./PermissionCard";
import AgentSurface from "./AgentSurface";
import AppInstallCard from "./AppInstallCard";
import { ConnectCard } from "./ConnectCard";
import { ContextReceiptCard } from "./ContextReceiptCard";
import { IssueCard } from "./IssueCard";
import { BusinessCardEntry } from "./BusinessCards";
import { IncomingDeliveryCard } from "./IncomingDeliveryCard";
import { MeetingCaptureCard } from "./MeetingCaptureCard";
import { MorningBriefCard } from "./MorningBriefCard";
import { ProjectCard } from "./ProjectCard";
import { RecordCard } from "./RecordCard";
import { ViewCard } from "./ViewCard";
import { WikiCard } from "./WikiCard";
import { AccessRequestCard } from "./AccessRequestCard";
import { ShareRequestCard } from "./ShareRequestCard";
import { formReceipt } from "./operatorText";
import { elapsedSecs, formatElapsed } from "./turnText";
import { toolSteps, type PendingAttachment, type ThreadEntry, type ThreadItem } from "./thread";
import { carriesSecret } from "../app-shell/chat/directive";
import { useConversationPreview, useHasConversationPreview } from "../app-shell/chat/conversationPreview";
import { useSmoothedPreview } from "../app-shell/chat/useSmoothedPreview";
import { AttachmentNamesContext, HomeTurnStagedCards, TurnSkillDraftCards, TurnSources, TurnStagedCards } from "./TurnRichCards";
import { PrivateRemindersContext, ReminderDelivery, ReminderReceipts } from "./ReminderCard";
import { turnSources } from "./turnCards";
import type { StagedSource } from "../../ui/StagedChip";
import { failureReason, hasPendingExternalUncertainty, reasonText, type StagedWrite } from "../decisions/stagedWrite";
import {
  activeRoundSteps,
  buildTurnTimeline,
  EMPTY_ACTIVE_STEPS,
  lastCreated,
  stampMs,
  time,
  traceDigest,
  type Density,
  type LiveStepRow,
} from "./threadTraceModel";
import { MakeSkillButton, StepsGroup, ToolRows, TraceStatusIcon } from "./ThreadStepsView";
import { Bubble, CopyControl, OperatorInline, OperatorText } from "./ThreadOperatorMessage";
import {
  AttachmentRows,
  entryAttachments,
  entryRefs,
  formAnswerText,
  isFormAnswer,
  pendingAttachments,
  RefChips,
  SystemNote,
  ThinkingNote,
  turnFailure,
} from "./ThreadEntryParts";

export { time } from "./threadTraceModel";
export type { Density } from "./threadTraceModel";
export { Bubble, OperatorText } from "./ThreadOperatorMessage";
export {
  entryAttachments,
  entryRefs,
  pendingAttachments,
  type EntryAttachment,
} from "./ThreadEntryParts";

/** One thread item: bubble, commentary, tool steps, permission card or system line. */
export function ThreadItemView({
  item,
  readOnly,
  density = "full",
  highlightSkillCommand,
  onOpenIssue,
  onRetry,
  onDiscard,
  onReusePrompt,
  onRerunPrompt,
  turnBusy = false,
  activity,
}: {
  item: ThreadItem;
  density?: Density;
  highlightSkillCommand?: boolean;
  readOnly: boolean;
  onOpenIssue?: (id: string) => void;
  onRetry: (
    message: string,
    text: string,
    refs?: ThreadRef[],
    attachments?: PendingAttachment[],
    conversation?: string,
  ) => void;
  onDiscard: (message: string) => void;
  onReusePrompt?: (text: string, refs?: ThreadRef[]) => void;
  onRerunPrompt?: (text: string, refs?: ThreadRef[]) => void;
  turnBusy?: boolean;
  /** CAD-1462: the item's own header activity — rendered right-aligned
   *  on its bubble's name row. Only an `answer` bubble carries it (in-
   *  flight tools/commentary get a standalone name row instead). */
  activity?: ReactNode;
}) {
  const t = useTranslate();
  const actor = useAssistantActor();
  const compact = density === "compact";
  const bodyText = compact ? "text-secondary" : "text-body";
  switch (item.type) {
    case "operator": {
      const refs = entryRefs(item.entry.payload);
      const files = entryAttachments(item.entry.payload);
      // CAD-2362: an answer the form card shows (threadItems checked the card
      // reads it) is one receipt line; the stored text (the model's copy) is
      // unchanged. Any other answer keeps its bubble and the caption.
      const receipt = item.formShown ? formReceipt(item.entry.text) : null;
      if (receipt) {
        const at = time(item.entry.created);
        return (
          <div className="min-w-0 text-right" data-chat-message="user" data-form-receipt>
            <span className="form-receipt">
              <span className="sr-only">{t("You")}: </span>
              <span aria-hidden>↳ </span>
              {t("Answered with the form")}
              {receipt.map((line, i) => (
                <span key={i} className="form-receipt-line"> · {line}</span>
              ))}
              {at ? <span className="num text-ink-500"> · {at}</span> : null}
            </span>
          </div>
        );
      }
      const promptText = formAnswerText(item.entry.text, refs);
      const canCopyPrompt = promptText.trim() !== "";
      return (
        <Bubble who={t("You")} at={time(item.entry.created)} me>
          <div className={`chat-bubble ${bodyText} text-ink-100`}>
            <OperatorText text={promptText} highlightSkillCommand={highlightSkillCommand} />
            <AttachmentRows files={files} sent />
          </div>
          {!item.formUnbound && isFormAnswer(refs) && <div className="text-micro text-ink-500 mt-1">{t("Answered with the form")}</div>}
          <RefChips refs={refs} onOpenIssue={onOpenIssue} />
          {canCopyPrompt && !isFormAnswer(refs) && (
            <div className="turn-user-actions" data-user-turn-actions>
              <CopyControl text={promptText} label={t("Copy message")} userCopy />
              {!readOnly && onReusePrompt && (
                <button
                  type="button"
                  className="lnk"
                  data-user-edit
                  onClick={() => onReusePrompt(promptText, refs.length ? refs : undefined)}
                >
                  {t("Edit & resend")}
                </button>
              )}
              {!readOnly && onRerunPrompt && (
                <button
                  type="button"
                  className="lnk"
                  data-user-rerun
                  disabled={turnBusy || undefined}
                  onClick={() => onRerunPrompt(promptText, refs.length ? refs : undefined)}
                >
                  {t("Re-run")}
                </button>
              )}
            </div>
          )}
        </Bubble>
      );
    }
    case "pending": {
      // CAD-1485 round 3 (member surface only): a `delivery:
      // "unconfirmed"` pending row opted into the honest unknown-
      // delivery label — never "not sent", since the daemon may have
      // committed. Absent the marker every surface keeps the Master
      // "not sent" reading unchanged.
      const pendingAt =
        item.pending.state === "failed"
          ? item.pending.delivery === "unconfirmed"
            ? t("Delivery unconfirmed")
            : t("not sent")
          : item.pending.state === "sent"
            ? t("queued")
            : t("sending…");
      return (
        <Bubble
          who={t("You")}
          at={pendingAt}
          me
          atAlways
        >
          <div
            className={`chat-bubble ${bodyText} ${
              item.pending.state === "failed" ? "text-ink-200" : "text-ink-300"
            }`}
            data-pending={item.pending.state}
          >
            <OperatorText
              text={formAnswerText(item.pending.text, item.pending.refs ?? [])}
              highlightSkillCommand={highlightSkillCommand && item.pending.state === "sent"}
            />
            <AttachmentRows files={pendingAttachments(item.pending.attachments)} />
          </div>
          <RefChips refs={item.pending.refs ?? []} onOpenIssue={onOpenIssue} />
          {item.pending.state === "failed" && (
            <div className="text-micro text-fail mt-1 break-words">
              {item.pending.delivery === "unconfirmed" ? t("The send may still have been delivered — retry sends the same message once.") : item.pending.error}{" "}
              <button
                className="lnk"
                onClick={() =>
                  onRetry(
                    item.pending.message,
                    item.pending.text,
                    item.pending.refs,
                    item.pending.attachments,
                    item.pending.conversation,
                  )
                }
              >
                {t("Retry")}
              </button>{" "}
              ·{" "}
              <button className="lnk" onClick={() => onDiscard(item.pending.message)}>
                {t("Discard")}
              </button>
            </div>
          )}
        </Bubble>
      );
    }
    case "thinking":
      return <ThinkingNote entry={item.entry} />;
    case "commentary":
      return (
        <div
          className={`text-secondary text-ink-400 italic whitespace-pre-wrap break-words`}
          data-kind="commentary"
        >
          {item.entry.text}
        </div>
      );
    case "tools":
      return <StepsGroup entries={item.entries} density={density} />;
    case "artifact":
      return <ArtifactCard entry={item.entry} density={density} />;
    case "image":
      return <ImageBlock entry={item.entry} />;
    case "video":
      return <VideoBlock entry={item.entry} />;
    case "hire":
      return <HireProposalCard entry={item.entry} reason={item.reason} />;
    case "ticket":
      return <TicketProposalCard entry={item.entry} onOpenIssue={onOpenIssue} readOnly={readOnly} />;
    case "form":
      return <AgentSurface entry={item.entry} status={item.status} density={density} onOpenIssue={onOpenIssue} />;
    case "connect":
      return <ConnectCard entry={item.entry} density={density} />;
    case "record":
      return <RecordCard entry={item.entry} density={density} />;
    case "view":
      return <ViewCard entry={item.entry} density={density} />;
    case "project":
      return <ProjectCard entry={item.entry} density={density} />;
    case "issue":
      return <IssueCard entry={item.entry} density={density} />;
    case "wiki":
      return <WikiCard entry={item.entry} density={density} />;
    case "business_card":
      return <BusinessCardEntry entry={item.entry} readOnly={readOnly} />;
    case "meeting_capture":
      return <MeetingCaptureCard entry={item.entry} density={density} />;
    case "app_install":
      return <AppInstallCard entry={item.entry} density={density} />;
    case "share":
      return <ShareRequestCard entry={item.entry} density={density} />;
    case "access":
      return <AccessRequestCard entry={item.entry} density={density} />;
    case "context_receipt":
      return <ContextReceiptCard entry={item.entry} />;
    case "incoming_delivery":
      return <IncomingDeliveryCard entry={item.entry} density={density} />;
    case "answer": {
      // A failed turn carries its reason in payload.error and no text: say
      // why, instead of an empty bubble. No Retry here — the turn ran.
      const failure = turnFailure(item.entry, t);
      return (
        <Bubble who={displayName(actor.read, actor.scope, t)} at={time(item.entry.created)} live={activity}>
          {failure && (
            <div className={`answer-fail mt-0.5 ${bodyText} text-fail break-words`} role="alert" data-kind="turn-failure">
              {failure}
            </div>
          )}
          {item.entry.text.trim() !== "" && (
            <div className={`chat-bubble issue-reader ${bodyText} text-ink-200`} data-kind="answer">
              <Md text={item.entry.text} onOpen={onOpenIssue} />
            </div>
          )}
        </Bubble>
      );
    }
    case "system": {
      const e = item.entry;
      if (e.kind === "reminder") {
        if (!e.message?.startsWith("morning_brief:")) {
          return <ReminderDelivery entry={e} density={density} />;
        }
        if (e.role !== "system") {
          return <div data-kind="system" className="whitespace-pre-wrap break-words text-ink-400">{e.text}</div>;
        }
        return <MorningBriefCard entry={e} density={density} onOpenIssue={onOpenIssue} />;
      }
      if (e.payload?.source === "permission") {
        return <ThreadPermission text={e.text} readOnly={readOnly} />;
      }
      // The bootstrap prompt lands as a system message — the daemon's
      // briefing for the master, hundreds of lines of markdown. It is
      // context for the turn, not chat: one collapsed note, GFM inside.
      // Anything multi-line gets the same treatment — a divider row
      // centres one line, never a wall of text.
      const briefing =
        e.payload?.source === "bootstrap" || e.message === "bootstrap-master";
      if (briefing || e.text.includes("\n") || e.text.length > 240) {
        return <SystemNote entry={e} briefing={briefing} onOpenIssue={onOpenIssue} />;
      }
      if (e.kind === "tool_approval_decision") {
        return <ToolDecisionDivider entry={e} />;
      }
      return (
        <div className="flex items-center gap-2 text-micro text-ink-500 min-w-0" data-kind="system">
          <span className="h-px flex-1 bg-ink-700" />
          <span className="min-w-0 max-w-[85%] whitespace-pre-wrap break-words text-center">
            {typeof item.entry.payload?.from === "string" ? `${item.entry.payload.from}: ` : ""}
            {e.text}
          </span>
          <span className="h-px flex-1 bg-ink-700" />
        </div>
      );
    }
  }
}

const DECISION_ERROR_CODES: ReadonlyMap<string, string> = new Map([
  ["record_exists", "Already exists"],
  ["period_closed", "Period closed"],
  ["not_found", "Not found"],
]);

function formatDecisionErrorCode(code: string, t: (text: string) => string): string {
  const mapped = DECISION_ERROR_CODES.get(code);
  if (mapped) return t(mapped);
  return code.replaceAll("_", " ");
}

/**
 * Compact user-side receipt chip for a server-proven tool approval continuation
 * (`app_call`, `action_batch`, or legacy fallback when no write metadata is attached).
 * Clicking opens the write's detail drawer when an inspector callback is provided.
 */
export function ToolDecisionDivider({
  entry,
  write,
  onInspect,
}: {
  entry: ThreadEntry;
  write?: StagedWrite;
  onInspect?: (id: string, opener: HTMLElement) => void;
}) {
  const t = useTranslate();
  const payload = entry.payload ?? null;
  const decidedWrite = write && write.status !== "pending" ? write : undefined;

  let tone: "ok" | "fail" | "muted" = "muted";
  let glyph = "•";
  let label = t("Tool decision recorded.");
  let subject: string | null = null;
  const app = decidedWrite?.app?.trim() || null;
  const decidedAt = decidedWrite?.decidedAt;
  const at =
    decidedAt !== null && decidedAt !== undefined && Number.isFinite(decidedAt)
      ? new Date(decidedAt).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false })
      : null;

  if (decidedWrite) {
    subject = decidedWrite.title.trim() || null;
    if (decidedWrite.status === "denied") {
      tone = "muted";
      glyph = "×";
      label = t("Rejected");
    } else if (decidedWrite.result?.ok === false) {
      tone = "fail";
      glyph = "!";
      const detail = reasonText(failureReason(decidedWrite), t).trim();
      label = detail ? `${t("Approved — failed")} (${detail})` : t("Approved — failed");
    } else {
      tone = "ok";
      glyph = "✓";
      label = decidedWrite.result?.grantId
        ? t("Auto-approved by grant {id}").replace("{id}", () => decidedWrite.result!.grantId!)
        : t("Approved");
    }
  } else if (payload?.decision === "rejected") {
    tone = "muted";
    glyph = "×";
    label = t("Rejected");
  } else if (payload?.decision === "approved") {
    if (payload.outcome === "failed") {
      tone = "fail";
      glyph = "!";
      const code = typeof payload.error_code === "string" && payload.error_code.trim() !== ""
        ? formatDecisionErrorCode(payload.error_code.trim(), t)
        : "";
      label = code ? `${t("Approved — failed")} (${code})` : t("Approved — failed");
    } else {
      tone = "ok";
      glyph = "✓";
      label = typeof (payload as { grant_id?: unknown }).grant_id === "string" && (payload as { grant_id: string }).grant_id
        ? t("Auto-approved by grant {id}").replace("{id}", () => (payload as { grant_id: string }).grant_id)
        : t("Approved");
    }
  }

  const body = (
    <>
      <span className="decision-pill-glyph" aria-hidden="true">{glyph}</span>
      <span>{label}</span>
      {app && (
        <>
          <span aria-hidden="true">·</span>
          <bdi className="decision-pill-app">{app}</bdi>
        </>
      )}
      {subject && (
        <>
          <span aria-hidden="true">·</span>
          <bdi className="decision-pill-subject">{subject}</bdi>
        </>
      )}
      {at && <time className="decision-pill-time num">{at}</time>}
      {decidedWrite && onInspect && (
        <span className="decision-pill-chevron" aria-hidden="true">›</span>
      )}
    </>
  );

  return (
    <div
      className="min-w-0 flex justify-end"
      data-kind="system"
      data-chat-message={decidedWrite ? "user" : undefined}
    >
      {decidedWrite && onInspect ? (
        <button
          type="button"
          className="decision-pill decision-pill-btn min-w-0 max-w-[92%] break-words"
          data-decision-pill={tone}
          aria-label={[label, app, subject].filter(Boolean).join(" · ")}
          title={t("View details")}
          onClick={(event) => onInspect(decidedWrite.id, event.currentTarget)}
        >
          {body}
        </button>
      ) : (
        <span className="decision-pill min-w-0 max-w-[92%] break-words" data-decision-pill={tone}>
          {body}
        </span>
      )}
    </div>
  );
}

/** CAD-2436: the failure's lead ("Assistant could not finish this turn:")
 *  as the alert's title line and the reason under it. The text content is
 *  unchanged: the split keeps every character, separator included. */
function FailureText({ text }: { text: string }) {
  const at = text.indexOf(": ");
  if (at <= 0) return <span className="answer-fail-title">{text}</span>;
  return (
    <>
      <span className="answer-fail-title">{text.slice(0, at + 1)}</span>
      <span className="answer-fail-body">{text.slice(at + 1)}</span>
    </>
  );
}

/** Three typing dots plus the current step. The transport sends whole
 *  entries, never token deltas, so there is no skeleton and no fabricated
 *  answer body. The row is not its own live region: it mounts inside the
 *  thread's `role="log"` list, which already announces the addition. */

function TypingDots({ label }: { label: string }) {
  const t = useTranslate();
  const actor = useAssistantActor();
  return (
    <div className="typing" data-kind="typing">
      <span className="typing-dots" aria-hidden>
        <i />
        <i />
        <i />
      </span>
      <span className="typing-step">{label}</span>
      <span className="sr-only">{`${displayName(actor.read, actor.scope, t)} ${t("is typing")}`}</span>
    </div>
  );
}

export const TraceRenderObserverContext = createContext<(() => void) | null>(null);

/** One disclosure for the turn's evidence: borderless trigger, chronological
 *  1px vertical rail, grouped consecutive calls, and lazy per-step detail
 *  drawers. Wrapped in `memo` so streamed preview tokens never re-render it. */
const TurnTrace = memo(function TurnTrace({
  items, steps, running, writing = false, paused = false, summary, errors, elapsed, failed, answered, density = "full", activeSteps = EMPTY_ACTIVE_STEPS,
}: {
  items: ThreadItem[];
  steps: number;
  running: boolean;
  writing?: boolean;
  paused?: boolean;
  summary: string;
  errors: number;
  elapsed: string | null;
  failed: boolean;
  answered: boolean;
  density?: Density;
  activeSteps?: readonly LiveStepRow[];
}) {
  const t = useTranslate();
  useContext(TraceRenderObserverContext)?.();
  const [open, setOpen] = useState(failed);
  const id = useId();
  useEffect(() => {
    if (failed) setOpen(true);
  }, [failed]);
  const capturedSteps = useMemo(
    () =>
      running || paused || failed || errors > 0
        ? []
        : items.flatMap((it) => (it.type === "tools" ? toolSteps(it.entries).filter((s) => s.done && !s.error && !s.refused) : [])),
    [items, running, paused, failed, errors],
  );
  const workingSteps = running && !writing;
  const status: "ok" | "fail" | "wait" | "live" = paused ? "wait" : workingSteps ? "live" : failed || errors > 0 ? "fail" : "ok";
  const title = paused ? t("Waiting for approval")
    : workingSteps ? t("Working")
      : failed ? t("Stopped")
        : elapsed ? `${t("Worked for")} ${elapsed}`
          : answered || writing ? t("Finished") : t("Reasoning");
  return (
    <div className="steps turntrace min-w-0" data-kind="turn-trace" data-density={density} data-open={open || undefined} data-running={workingSteps || undefined} data-writing={(running && writing) || undefined}>
      <div className="steps-head-row flex flex-wrap items-center justify-between gap-2 min-w-0">
        <button type="button" className="steps-head turntrace-head min-w-0" aria-expanded={open} aria-controls={id} onClick={() => setOpen((o) => !o)}>
          <TraceStatusIcon state={status} />
          <span className={`turntrace-title shrink-0 ${workingSteps && !paused ? "turntrace-shimmer" : ""}`}>{title}</span>
          {summary !== "" && <span className="turntrace-summary truncate min-w-0" title={summary}>· {summary}</span>}
          <span className="turntrace-count num shrink-0" data-warn={errors > 0 || undefined}>
            {steps} {steps === 1 ? t("step") : t("steps")}{errors > 0 ? ` · ${errors} ${errors === 1 ? t("error") : t("errors")}` : ""}
          </span>
          <span className="steps-caret num shrink-0" aria-hidden>›</span>
        </button>
        {capturedSteps.length >= 2 && <MakeSkillButton steps={capturedSteps} />}
      </div>
      {running && !open && activeSteps.length === 1 && (
        <div className="turntrace-live-step" data-waiting={paused || undefined}><span className="truncate">{activeSteps[0]!.label}</span></div>
      )}
      {running && !open && activeSteps.length > 1 && (() => {
        const openCount = activeSteps.filter((step) => step.status === "running").length;
        const badgeText =
          openCount < activeSteps.length
            ? `${openCount}/${activeSteps.length} ${t("running")} · ${t("parallel")}`
            : `${activeSteps.length} ${t("parallel")}`;
        return (
          <div className="turntrace-live-step" data-waiting={paused || undefined} data-parallel={activeSteps.length}>
            <div className="turntrace-live-rows">
              <span className="turntrace-live-badge num">{badgeText}</span>
              {activeSteps.slice(0, 4).map((step) => {
                const markCls =
                  step.status === "running"
                    ? "step-live"
                    : step.status === "refused"
                      ? "text-warn"
                      : step.status === "error"
                        ? "text-fail"
                        : "text-ok";
                const markChar =
                  step.status === "running"
                    ? "◌"
                    : step.status === "refused"
                      ? "⊘"
                      : step.status === "error"
                        ? "✕"
                        : "✓";
                return (
                  <span key={step.key} className="turntrace-live-row" data-step-status={step.status}>
                    <span aria-hidden className={`turntrace-live-mark ${markCls}`}>{markChar}</span>
                    <span className="turntrace-live-label">{step.label}</span>
                    {step.dur !== null && <span className="turntrace-live-dur num">{step.dur}</span>}
                  </span>
                );
              })}
              {activeSteps.length > 4 && (
                <span className="turntrace-live-more num">+{activeSteps.length - 4} {t("more")}</span>
              )}
            </div>
          </div>
        );
      })()}
      <div className="steps-body" id={id} inert={!open} aria-hidden={!open}>
        <div className="turntrace-wrap">
          <ol className="turntrace-list">
            {items.map((item) => {
              if (item.type === "tools") {
                return <li key={item.key} className="turntrace-item" data-item-key={item.key}><ToolRows entries={item.entries} /></li>;
              }
              if (item.type !== "thinking" && item.type !== "commentary") return null;
              const withheld = carriesSecret(item.entry.text);
              return (
                <li key={item.key} className="turntrace-item" data-item-key={item.key}>
                  <div className="turntrace-note">
                    <div className="turntrace-kicker num">{item.type === "thinking" ? t("Reasoning") : t("Worker note")}</div>
                    <p className="turntrace-text">
                      {/* CAD-2436: a note's inline Markdown is rendered, as in the operator's bubble. */}
                      {withheld
                        ? item.type === "thinking"
                          ? t("Reasoning withheld — it contained a request token.")
                          : t("Note withheld — it contained a request token.")
                        : <OperatorInline text={item.entry.text} />}
                    </p>
                  </div>
                </li>
              );
            })}
          </ol>
        </div>
      </div>
    </div>
  );
}, (prev, next) => {
  if (
    !Object.is(prev.items, next.items) ||
    prev.steps !== next.steps ||
    prev.running !== next.running ||
    prev.writing !== next.writing ||
    prev.paused !== next.paused ||
    prev.summary !== next.summary ||
    prev.errors !== next.errors ||
    prev.elapsed !== next.elapsed ||
    prev.failed !== next.failed ||
    prev.answered !== next.answered ||
    prev.density !== next.density
  ) {
    return false;
  }
  const prevSteps = prev.activeSteps ?? EMPTY_ACTIVE_STEPS;
  const nextSteps = next.activeSteps ?? EMPTY_ACTIVE_STEPS;
  return (
    prevSteps.length === nextSteps.length &&
    prevSteps.every((step, index) => {
      const nextStep = nextSteps[index]!;
      return (
        step.key === nextStep.key &&
        step.label === nextStep.label &&
        step.status === nextStep.status &&
        step.dur === nextStep.dur
      );
    })
  );
});

/** Isolated live preview subscriber so token-delta frames never re-render
 *  `ThreadTurn` or `TurnTrace`. */
function LiveTurnPreview({
  previewConversation,
  previewTransform,
  streaming,
  stagedPending,
  continuing,
  hasTrace,
  density,
  onOpenIssue,
  fallbackLabel,
}: {
  previewConversation: string | null;
  previewTransform?: (text: string) => string;
  streaming: boolean;
  stagedPending: boolean;
  continuing: boolean;
  hasTrace: boolean;
  density: Density;
  onOpenIssue?: (id: string) => void;
  fallbackLabel: string;
}) {
  const t = useTranslate();
  const preview = useConversationPreview(previewConversation, streaming);
  const generating = streaming && (!stagedPending || continuing || preview !== null);
  const previewText =
    preview === null || previewTransform === undefined ? preview : previewTransform(preview);
  const displayedPreview = useSmoothedPreview(previewText, generating);
  const shownPreviewText = displayedPreview ?? previewText;
  const hasPreview = previewText !== null && previewText.trim() !== "";
  const hasVisiblePreview = shownPreviewText !== null && shownPreviewText.trim() !== "";

  return (
    <>
      {hasVisiblePreview && shownPreviewText !== null && (
        <>
          {generating && (
            <div className="turn-streaming-phase num" data-streaming-phase="writing">
              {t("Writing response…")}
            </div>
          )}
          <div
            className="answer"
            data-kind="preview"
            data-streaming={generating ? "true" : undefined}
            aria-live="off"
          >
            <div className={`answer-body issue-reader ${density === "compact" ? "text-secondary" : "text-body"}`}>
              <Md text={healStreamingMarkdown(shownPreviewText)} onOpen={onOpenIssue} idTokens />
            </div>
          </div>
        </>
      )}
      {generating && !hasTrace && !hasPreview && (
        <TypingDots label={fallbackLabel} />
      )}
    </>
  );
}

/** CAD-2363: the running turn's one clock, beside the assistant's name. The
 *  tick is decorative (CAD-1419: no elapsed-second screen-reader chatter);
 *  the trace and the dock say the turn is working. */
function TurnClock({ since, showDot = true }: { since: number; showDot?: boolean }) {
  const t = useTranslate();
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);
  return (
    <span className="turn-clock num" data-turn-clock aria-hidden>
      {showDot && <span className="workdot live" />}
      {formatElapsed((now - since) / 1000, t)}
    </span>
  );
}

/** The answer surface: the existing Markdown renderer, on the turn's one
 *  tonal bubble. Tables, callouts and code chips are scoped styles on
 *  `.answer`; the Markdown itself is never forked. Copy lives in the turn
 *  head, so the bubble carries no chrome of its own. */
function AnswerSurface({
  entry,
  density,
  onOpenIssue,
  earlier = false,
}: {
  entry: ThreadEntry;
  density: Density;
  onOpenIssue?: (id: string) => void;
  /** An older transcript's last note, shown as its reply. */
  earlier?: boolean;
}) {
  const t = useTranslate();
  const failure = turnFailure(entry, t);
  return (
    <>
      {failure && (
        <div
          className="answer-fail text-fail break-words"
          role="alert"
          data-kind="turn-failure"
        >
          <FailureText text={failure} />
        </div>
      )}
      {entry.text.trim() !== "" && (
        <section
          className="answer"
          data-kind="answer"
          data-earlier={earlier || undefined}
          aria-label={t("Assistant answer")}
        >
          {earlier && (
            <div className="answer-head">
              <span className="answer-earlier num">{t("Earlier transcript")}</span>
            </div>
          )}
          <div className={`answer-body issue-reader ${density === "compact" ? "text-secondary" : "text-body"}`}>
            <Md text={entry.text} onOpen={onOpenIssue} idTokens />
          </div>
        </section>
      )}
    </>
  );
}

/** Independent of visible entries: a denied empty page is not empty history. */
export function CloudContentNotice({ withheld }: { withheld: string | null | undefined }) {
  const t = useTranslate();
  return (
    <div role="status" className="text-label text-ink-400" data-kind="cloud-withheld">
      {withheld != null ? t("Cloud content unavailable") : null}
    </div>
  );
}

/**
 * Reconnecting (CAD-1782): one quiet line at the top of the thread. The last
 * saved turn stays readable exactly as it was — no stale answer border, no
 * relabelled card, no warning fill. Retry reopens the page's stream.
 */
export function StreamBanner({ onRetry, progress }: {
  onRetry: () => void;
  progress?: "reconnecting" | "stopped";
}) {
  const t = useTranslate();
  const message = progress === undefined
    ? t("Reconnecting — showing the last saved turn")
    : t(progress === "stopped" ? "Live progress unavailable" : "Live progress unavailable — reconnecting");
  return (
    <div className="streambanner" role="status" data-kind={progress === undefined ? "stale" : "live-progress"}>
      {progress !== "stopped" && <span className="banner-spinner" aria-hidden />}
      <span>{message}</span>
      <button type="button" className="lnk streambanner-retry" onClick={onRetry}>
        {t("Retry")}
      </button>
    </div>
  );
}

/**
 * One assistant turn on Home (the worker-transcript revamp): one quiet head,
 * one collapsed trace, one Markdown answer, then its artifact cards. The flat
 * items still exist for the canvas feed; this is only the paint.
 *
 * `running` comes from the host's turn state, never from the items: a turn
 * with no answer is not assumed to be streaming (an aborted turn is not).
 */
export function ThreadTurn({
  items,
  running = false,
  readOnly = false,
  density = "full",
  allowLegacy = false,
  onOpenIssue,
  after,
  head = true,
  continued = false,
  copy = true,
  previewConversation = null,
  previewTransform,
  startedAt = null,
  clock = true,
  homeTools,
}: {
  items: ThreadItem[];
  /** CAD-2363: when this turn started (ms) — the stamp of the row just before
   *  it, so a send queued behind another turn starts when that turn ended.
   *  The live clock counts from it and the finished "Thought for" measures
   *  from it, so the two agree. Absent: the trace's first entry. */
  startedAt?: number | null;
  /** False on a later segment of the same send (`clockRuns`): one clock per turn. */
  clock?: boolean;
  running?: boolean;
  readOnly?: boolean;
  density?: Density;
  /** The conversation whose live preview text this turn may paint, when the
   *  host has one. Absent (an app that never sends previews) changes nothing. */
  previewConversation?: string | null;
  /** Presentation rewrite for the live preview, exactly what this surface
   *  already applies to committed text (an app pane's id redaction). Home
   *  passes nothing and paints the server's text unchanged. */
  previewTransform?: (text: string) => string;
  /** Only a transcript with no `turn_result` anywhere may treat its last
   *  worker note as an older answer; a new transcript's intermediate note
   *  must stay in the trace. */
  allowLegacy?: boolean;
  onOpenIssue?: (id: string) => void;
  /** Plan cards and the correction report, under the answer. */
  after?: ReactNode;
  /** False for a continuation segment: one head per turn, on its first run. */
  head?: boolean;
  /** True for an earlier segment of a split turn; the answer lands on a later one. */
  continued?: boolean;
  /** False in a pane that copies from its header: refused directives stay
   *  inert, with no control in the row. */
  copy?: boolean;
  homeTools?: { source: StagedSource; all: readonly StagedWrite[]; visible: readonly StagedWrite[]; continuing: boolean };
}) {
  const t = useTranslate();
  const actor = useAssistantActor();
  const privateReminders = useContext(PrivateRemindersContext);
  const { segments, toolEntries, shown, legacy, artifacts } = useMemo(
    () => buildTurnTimeline(items, allowLegacy, running),
    [items, allowLegacy, running],
  );

  const stagedTools = homeTools?.all;
  // Streaming is a turn the host says is running AND that has no answer yet:
  // a turn whose answer already landed keeps its finished look.
  const streaming = running && shown === null;
  const hasLivePreview = useHasConversationPreview(previewConversation, streaming);
  const hasPreview = Boolean(stagedTools?.length) && !homeTools?.continuing ? hasLivePreview : false;
  // Staging pauses that tool. A newer trace step or live preview can prove
  // that independent work has started while the review card is still pending.
  const generating = streaming && (!stagedTools?.length || homeTools?.continuing || hasPreview);
  const decisions = homeTools?.source.currentDecisions();
  const paused = !generating && !!stagedTools?.some((write) => decisions?.pending.includes(write) &&
    !hasPendingExternalUncertainty(write) && decisions.attempts.get(write.id)?.phase !== "unconfirmed");
  // CAD-2548 / CAD-2838: data cards (record, view, connect, artifact, ticket) wait for the
  // answer like TurnSources and TurnStagedCards. Image and video job cards
  // show their own progress and forms are unchanged, so both stay live.
  const dataCards: ThreadItem[] = artifacts.filter(
    (item) =>
      item.type === "record" ||
      item.type === "view" ||
      item.type === "connect" ||
      item.type === "artifact" ||
      item.type === "ticket",
  );
  const shownCards = streaming
    ? artifacts.filter((item) => !dataCards.includes(item) && item.type !== "context_receipt")
    : artifacts;
  const sawStreaming = useRef(false);
  if (streaming) sawStreaming.current = true;
  const fade = sawStreaming.current;
  const attachmentNames = useContext(AttachmentNamesContext);
  const { traceMeta, hasTrace, headAt, startMs, elapsed } = useMemo(() => {
    const meta = new Map<
      string,
      { steps: number; digest: { summary: string; errors: number }; activeSteps: readonly LiveStepRow[] }
    >();
    let firstIntroEntry: ThreadEntry | undefined;
    let lastTraceKey: string | null = null;
    for (const seg of segments) {
      if (seg.kind !== "trace") continue;
      lastTraceKey = seg.key;
      const stepCount = seg.items.reduce(
        (count, item) => count + (item.type === "tools" ? toolSteps(item.entries).length : 1),
        0,
      );
      if (firstIntroEntry === undefined) {
        const intro = seg.items.find((item) => item.type === "thinking") ?? seg.items[0];
        firstIntroEntry =
          intro === undefined ? undefined : intro.type === "tools" ? intro.entries[0] : intro.entry;
      }
      meta.set(seg.key, {
        steps: stepCount,
        digest: traceDigest(seg.items, t),
        activeSteps: EMPTY_ACTIVE_STEPS,
      });
    }
    if (lastTraceKey !== null && generating) {
      const lastSeg = segments.find((seg) => seg.key === lastTraceKey);
      const lastEntry = meta.get(lastTraceKey);
      if (lastSeg?.kind === "trace" && lastEntry) {
        lastEntry.activeSteps = activeRoundSteps(lastSeg.items, t);
      }
    }
    const sMs = startedAt ?? stampMs(firstIntroEntry?.created);
    const elapsedFor = streaming ? null : elapsedSecs(sMs, stampMs(shown?.entry.created));
    return {
      traceMeta: meta,
      hasTrace: lastTraceKey !== null,
      headAt: shown?.entry.created ?? lastCreated(items),
      startMs: sMs,
      elapsed: elapsedFor === null ? null : formatElapsed(elapsedFor, t),
    };
  }, [segments, t, startedAt, streaming, shown, items, generating]);
  const lastTraceKey = useMemo(() => {
    for (let i = segments.length - 1; i >= 0; i--) {
      if (segments[i]!.kind === "trace") return segments[i]!.key;
    }
    return null;
  }, [segments]);
  const fallbackLabel = t("Thinking…");
  const failed = shown != null && turnFailure(shown.entry, t) !== null;
  return (
    <div className="turn min-w-0" data-kind="turn" data-turn-state={paused ? "awaiting-approval" : generating ? "running" : "complete"} data-turn-continued={continued || undefined}>
      {head && (
        <div className="turn-head">
          <AssistantFace size={16} />
          <span className="turn-name">{displayName(actor.read, actor.scope, t)}</span>
          {generating && clock && startMs !== null ? (
            <TurnClock since={startMs} showDot={!hasTrace} />
          ) : (
            <span className="turn-time num">{generating ? t("now") : time(headAt)}</span>
          )}
          {copy && shown && shown.entry.text.trim() !== "" && <CopyControl text={shown.entry.text} />}
        </div>
      )}
      {segments.map((seg) => {
        if (seg.kind === "commentary") {
          return (
            <div
              key={seg.key}
              className="answer turn-commentary"
              data-kind="commentary"
              data-item-key={seg.key}
            >
              <div className={`answer-body issue-reader ${density === "compact" ? "text-secondary" : "text-body"}`}>
                <Md text={seg.entry.text} onOpen={onOpenIssue} idTokens />
              </div>
            </div>
          );
        }
        const meta = traceMeta.get(seg.key)!;
        const isLastTrace = seg.key === lastTraceKey;
        return (
          <TurnTrace
            key={seg.key}
            items={seg.items}
            steps={meta.steps}
            running={generating && isLastTrace}
            writing={generating && isLastTrace && hasLivePreview}
            paused={paused && isLastTrace}
            summary={meta.digest.summary}
            errors={meta.digest.errors}
            elapsed={isLastTrace && !streaming ? elapsed : null}
            failed={failed && isLastTrace}
            answered={shown != null}
            density={density}
            activeSteps={meta.activeSteps}
          />
        );
      })}
      {/* Its name row and trace say the turn is live; this is the only
          place in-flight delta text renders before committing into the timeline. */}
      {streaming && (
        <LiveTurnPreview
          previewConversation={previewConversation}
          previewTransform={previewTransform}
          streaming={streaming}
          stagedPending={Boolean(stagedTools?.length)}
          continuing={Boolean(homeTools?.continuing)}
          hasTrace={hasTrace}
          density={density}
          onOpenIssue={onOpenIssue}
          fallbackLabel={fallbackLabel}
        />
      )}
      {shown && (
        <div data-item-key={shown.key}>
          <AnswerSurface entry={shown.entry} density={density} onOpenIssue={onOpenIssue} earlier={legacy !== null} />
        </div>
      )}
      {/* CAD-2441: what the finished turn read, then what it staged. Both
          come from its recorded tool calls and results, never its prose. */}
      {shown && !streaming && (
        <TurnSources
          sources={turnSources(toolEntries, attachmentNames)}
          onOpenIssue={onOpenIssue}
          artifacts={artifacts.flatMap((item) => (item.type === "artifact" ? [item.entry] : []))}
        />
      )}
      {homeTools
        ? <HomeTurnStagedCards toolEntries={toolEntries} density={density} source={homeTools.source} tools={homeTools.visible} streaming={streaming} />
        : !streaming && <TurnStagedCards toolEntries={toolEntries} density={density} />}
      {!streaming && <TurnSkillDraftCards toolEntries={toolEntries} density={density} />}
      {!streaming && privateReminders && <ReminderReceipts entries={toolEntries} density={density} />}
      {shownCards.length > 0 && (
        <div className="turn-artifacts">
          {shownCards.map((item) => {
            // CAD-2548: a card that appears when a live turn's answer commits
            // fades in, staggered; history never mounts in the streaming state.
            const fadeIndex = fade ? dataCards.indexOf(item) : -1;
            const fadeProps = fadeIndex < 0 ? {} : { className: "turn-card-in", style: { "--i": fadeIndex } as CSSProperties };
            return item.type === "form" ? (
              <div key={item.key} data-item-key={item.key}>
                <AgentSurface entry={item.entry} status={item.status} density={density} onOpenIssue={onOpenIssue} />
              </div>
            ) : item.type === "connect" ? (
              <div key={item.key} data-item-key={item.key} {...fadeProps}><ConnectCard entry={item.entry} density={density} /></div>
            ) : item.type === "record" ? (
              <div key={item.key} data-item-key={item.key} {...fadeProps}><RecordCard entry={item.entry} density={density} /></div>
            ) : item.type === "view" ? (
              <div key={item.key} data-item-key={item.key} {...fadeProps}><ViewCard entry={item.entry} density={density} /></div>
            ) : item.type === "project" ? (
              <div key={item.key} data-item-key={item.key} {...fadeProps}><ProjectCard entry={item.entry} density={density} /></div>
            ) : item.type === "issue" ? (
              <div key={item.key} data-item-key={item.key} {...fadeProps}><IssueCard entry={item.entry} density={density} /></div>
            ) : item.type === "wiki" ? (
              <div key={item.key} data-item-key={item.key} {...fadeProps}><WikiCard entry={item.entry} density={density} /></div>
            ) : item.type === "business_card" ? (
              <div key={item.key} data-item-key={item.key} {...fadeProps}><BusinessCardEntry entry={item.entry} readOnly={readOnly} /></div>
            ) : item.type === "incoming_delivery" ? (
              <div key={item.key} data-item-key={item.key}><IncomingDeliveryCard entry={item.entry} density={density} /></div>
            ) : item.type === "meeting_capture" ? (
              <div key={item.key} data-item-key={item.key} {...fadeProps}><MeetingCaptureCard entry={item.entry} density={density} /></div>
            ) : item.type === "app_install" ? (
              <div key={item.key} data-item-key={item.key} {...fadeProps}><AppInstallCard entry={item.entry} density={density} /></div>
            ) : item.type === "ticket" ? (
              <div key={item.key} data-item-key={item.key} {...fadeProps}>
                <TicketProposalCard entry={item.entry} onOpenIssue={onOpenIssue} readOnly={readOnly} density={density} />
              </div>
            ) : item.type === "share" ? (
              <div key={item.key} data-item-key={item.key}><ShareRequestCard entry={item.entry} density={density} /></div>
            ) : item.type === "access" ? (
              <div key={item.key} data-item-key={item.key}><AccessRequestCard entry={item.entry} density={density} /></div>
            ) : item.type === "context_receipt" ? (
              <div key={item.key} data-item-key={item.key}><ContextReceiptCard entry={item.entry} /></div>
            ) : item.type === "artifact" || item.type === "image" || item.type === "video" ? (
              <div key={item.key} data-item-key={item.key} {...(item.type === "artifact" ? fadeProps : { className: "turn-image" })}>
                {item.type === "image" ? <ImageBlock entry={item.entry} /> : item.type === "video" ? <VideoBlock entry={item.entry} /> : <ArtifactCard entry={item.entry} density={density} />}
              </div>
            ) : null;
          })}
        </div>
      )}
      {after}
    </div>
  );
}
