import { useId, useState, type ReactNode } from "react";
import { useTranslate } from "../../lib/locale";
import { isolate, type StagedWrite } from "../decisions/stagedWrite";
import type { Attempt, Verb } from "../decisions/useDecisions";
import type { HomeNeed } from "./needs";
import { inlineApprovalVerb, isInlineQuickApprovable } from "./railModel";
import TodoCard from "./TodoCard";

function attemptErrorText(attempt: Attempt | undefined, t: (english: string) => string): string | null {
  if (!attempt || attempt.phase === "busy") return null;
  if (attempt.phase === "refused") return attempt.message;
  if (attempt.phase === "access") return t("Only the owner can approve or deny this.");
  if (attempt.phase === "elsewhere") return t("Already decided elsewhere.");
  if (attempt.phase === "unconfirmed") return t("Decision outcome unconfirmed — open full review to check.");
  return t("Snapshot could not be prepared — try again.");
}

function formatRawPreview(raw: string): string {
  try {
    return JSON.stringify(JSON.parse(raw), null, 2);
  } catch {
    return raw;
  }
}

function PreviewBody({ write, t }: { write: StagedWrite; t: (english: string) => string }): ReactNode {
  const preview = write.connected?.preview ?? write.customMcp?.preview;
  if (preview && preview.fields.length > 0) {
    return (
      <div className="staged-acc-preview">
        {preview.account && (
          <div className="staged-acc-row">
            <span className="staged-acc-k">{t("Account")}</span>
            <span className="staged-acc-v"><bdi>{isolate(preview.account)}</bdi></span>
          </div>
        )}
        {preview.fields.slice(0, 6).map((field, i) => (
          <div key={`${field.label}:${i}`} className="staged-acc-row">
            <span className="staged-acc-k"><bdi>{isolate(field.label)}</bdi></span>
            <span className="staged-acc-v"><bdi>{isolate(field.value)}</bdi></span>
          </div>
        ))}
      </div>
    );
  }

  if (write.changes.length > 0) {
    return (
      <div className="staged-acc-diff">
        {write.changes.slice(0, 4).map((change) => (
          <div key={change.field} className="staged-acc-diff-row">
            <span className="staged-acc-k"><bdi>{isolate(change.label || change.field)}</bdi></span>
            <span className="staged-acc-diff-vals">
              {change.before !== undefined && change.before !== null && (
                <>
                  <span className="staged-acc-was"><bdi>{isolate(change.before)}</bdi></span>
                  <span aria-hidden="true"> → </span>
                </>
              )}
              <span className="staged-acc-now">
                <bdi>{isolate(change.after ?? t("(cleared)"))}</bdi>
              </span>
            </span>
          </div>
        ))}
        {write.changes.length > 4 && (
          <div className="text-micro text-ink-500">
            +{write.changes.length - 4} {t("more changes")}
          </div>
        )}
      </div>
    );
  }

  const fallback = write.reason ?? write.target?.label;
  return fallback ? (
    <p className="staged-acc-summary"><bdi>{isolate(fallback)}</bdi></p>
  ) : (
    <p className="staged-acc-summary text-ink-500">{t("Open full review to inspect payload details.")}</p>
  );
}

/**
 * Staged approval row inside Activity -> Pending approval with an optional
 * quick-preview accordion while preserving direct TodoCard drawer opening.
 */
export default function StagedApprovalCard({
  need,
  write,
  attempt,
  doneText,
  readOnly,
  externalApprovalReceipts,
  onOpen,
  onOpenFull,
  onDecide,
}: {
  need: HomeNeed;
  write: StagedWrite;
  attempt?: Attempt;
  doneText: string | undefined;
  readOnly: boolean;
  externalApprovalReceipts: boolean;
  onOpen: (need: HomeNeed, opener: HTMLElement) => void;
  onOpenFull: (id: string, opener: HTMLElement) => void;
  onDecide: (id: string, verb: Verb) => void;
}) {
  const t = useTranslate();
  const [expanded, setExpanded] = useState(false);
  const [showJson, setShowJson] = useState(false);
  const previewId = useId();
  const busy = attempt?.phase === "busy";
  const attemptErr = attemptErrorText(attempt, t);
  const quickApprovable = !readOnly && isInlineQuickApprovable(write, externalApprovalReceipts);
  const approveVerb = inlineApprovalVerb(write);

  const inlineToggle = (
    <div className="staged-acc-toggle-wrap">
      <button
        type="button"
        className="staged-acc-toggle lnk"
        data-staged-preview-toggle={write.id}
        aria-expanded={expanded}
        aria-controls={previewId}
        onClick={() => setExpanded((open) => !open)}
      >
        {t(expanded ? "Hide preview" : "Quick preview")}
      </button>
    </div>
  );

  const belowCard = expanded ? (
    <div className="staged-acc-body" id={previewId} data-staged-preview={write.id}>
      <PreviewBody write={write} t={t} />
      {showJson && write.raw && (
        <pre className="staged-acc-json">{formatRawPreview(write.raw)}</pre>
      )}
      {attemptErr && (
        <p className="staged-acc-err" role="alert">
          <bdi>{isolate(attemptErr)}</bdi>
        </p>
      )}
      <div className="staged-acc-actions">
        <div className="staged-acc-meta-btns">
          {write.raw && (
            <button
              type="button"
              className="staged-acc-ghost"
              data-staged-json-toggle={write.id}
              aria-expanded={showJson}
              onClick={() => setShowJson((v) => !v)}
            >
              {t(showJson ? "Hide JSON" : "JSON")}
            </button>
          )}
          <button
            type="button"
            className="staged-acc-ghost"
            data-staged-full-review={write.id}
            onClick={(event) => onOpenFull(write.id, event.currentTarget)}
          >
            {t("Full review")} ↗
          </button>
        </div>
        {quickApprovable && (
          <div className="staged-acc-decide-btns">
            <button
              type="button"
              className="staged-acc-deny"
              disabled={busy}
              data-staged-quick-deny={write.id}
              onClick={() => onDecide(write.id, "deny")}
            >
              {t("Deny")}
            </button>
            <button
              type="button"
              className="staged-acc-approve"
              disabled={busy}
              data-staged-quick-approve={write.id}
              onClick={() => onDecide(write.id, "approve")}
            >
              {busy ? t("Working…") : t(approveVerb)}
            </button>
          </div>
        )}
      </div>
    </div>
  ) : null;

  return (
    <TodoCard
      need={need}
      doneText={doneText}
      approving={busy}
      inlineToggle={inlineToggle}
      belowCard={belowCard}
      onOpen={onOpen}
    />
  );
}
