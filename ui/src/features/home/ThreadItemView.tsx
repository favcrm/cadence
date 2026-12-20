import type { ReactNode } from "react";
import { useTranslate } from "../../lib/locale";
import { useAssistantActor } from "../assistant/AssistantIdentity";
import { displayName } from "../assistant/identity";
import type { ThreadRef } from "../../lib/types";
import Md from "../../ui/Md";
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
import type { PendingAttachment, ThreadEntry, ThreadItem } from "./thread";
import { ReminderDelivery } from "./ReminderCard";
import { failureReason, reasonText, type StagedWrite } from "../decisions/stagedWrite";
import { time, type Density } from "./threadTraceModel";
import { StepsGroup } from "./ThreadStepsView";
import { Bubble, CopyControl, OperatorText } from "./ThreadOperatorMessage";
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
