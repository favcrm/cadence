import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { useTranslate } from "../../lib/locale";
import type { AgentFeedItem, DocumentFollowUp } from "../../lib/types";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import AgentAvatar, { agentLook } from "../agents/AgentAvatar";
import { useAssistantActor } from "../assistant/AssistantIdentity";
import { displayName } from "../assistant/identity";
import DrawerShell from "../app-shell/shared/DrawerShell";
import { ageText, externalToolDestination, externalToolReceipt, failureReason, isExternalToolDecision, isUncertain, isolate, outcomeOf, reasonText, titleOf, type StagedWrite } from "../decisions/stagedWrite";
import CheckActionStatus from "../decisions/CheckActionStatus";
import ReviewBlocks from "../decisions/ReviewBlocks";
import { deriveReviewBlocks } from "../decisions/reviewBlockModel";
import { McpActivityAudit, McpActivityFields } from "../decisions/McpActivityDetail";
import { mcpActivityTitle } from "../decisions/mcpActivity";
import type { Attempt } from "../decisions/useDecisions";
import { agentWorkHref } from "./agentUpdateModel";
import { feedToneForState, formatFeedAge, isLiveFeedState } from "./feedRailModel";
import { ageWords, metaLine, updateTitle, type HomeNeed } from "./needs";
import { decidedWriteStatusLabel } from "./railModel";

export type RailFeedTarget =
  | { kind: "feed_item"; item: AgentFeedItem }
  | { kind: "document"; doc: DocumentFollowUp & { outcome: "approved" | "delivered" } }
  | { kind: "staged_receipt"; write: StagedWrite }
  | { kind: "missing_receipt"; id: string }
  | { kind: "info_need"; need: HomeNeed };

export function canCheckActivityReceipt(write: StagedWrite, attempt?: Attempt): boolean {
  return isExternalToolDecision(write) && (
    (write.status === "pending" && attempt?.phase === "unconfirmed") ||
    externalToolReceipt(write).execution === "Tool execution unconfirmed"
  );
}

/**
 * Read-only / talk-to-agent detail drawer for Home Activity.
 * Never renders approval mutations (`Approve`, `Approve & send`, `Request changes`).
 */
export default function RailFeedDrawer({
  target,
  attempt,
  readOnly,
  onAskFeedItem,
  onAskNeed,
  onOpenIssue,
  onClose,
  onCheckDecision,
  onReviewDecision,
}: {
  target: RailFeedTarget | null;
  attempt?: Attempt;
  readOnly: boolean;
  onAskFeedItem?: (item: AgentFeedItem) => void;
  onAskNeed?: (need: HomeNeed) => void;
  onOpenIssue?: (id: string) => void;
  onCheckDecision: (id: string) => Promise<unknown>;
  onReviewDecision: (id: string) => void;
  onClose: (restoreFocus?: boolean) => void;
}) {
  const t = useTranslate();
  const actor = useAssistantActor();
  const assistantName = displayName(actor.read, actor.scope, t);
  const [rawState, setRawState] = useState<{ target: RailFeedTarget | string | null; open: boolean }>({ target: null, open: false });
  const [copyState, setCopyState] = useState<"idle" | "copied" | "failed">("idle");
  const receiptPanel = useRef<HTMLDivElement>(null);
  const rawEvidenceRef = useCallback((evidence: HTMLDivElement | null) => {
    if (!evidence) return;
    const doc = evidence.ownerDocument;
    return () => {
      if (!evidence.contains(doc.activeElement)) return;
      const panel = receiptPanel.current;
      doc.defaultView?.requestAnimationFrame(() => {
        if (!evidence.isConnected && doc.activeElement === doc.body && panel?.isConnected && !panel.closest("[data-closing]"))
          panel.focus({ preventScroll: true });
      });
    };
  }, []);
  const rawTarget = target?.kind === "staged_receipt" ? target.write.id : target?.kind === "missing_receipt" ? null : target;
  const showRaw = rawState.target === rawTarget && rawState.open;

  useLayoutEffect(() => {
    setRawState({ target: rawTarget ?? null, open: false });
  }, [rawTarget]);
  useEffect(() => {
    setCopyState("idle");
  }, [target]);

  if (!target) return null;

  if (target.kind === "feed_item") {
    const { item } = target;
    const live = isLiveFeedState(item.state);
    const tone = feedToneForState(item.state);
    const updatedMs = Date.parse(item.updated_at);
    const updatedAge = Number.isFinite(updatedMs)
      ? `${formatFeedAge(Math.max(0, (Date.now() - updatedMs) / 1000))} ${t("ago")}`
      : null;

    const copyCommand = async () => {
      const cmd = item.operator_action?.command;
      if (!cmd) return;
      if (!navigator.clipboard?.writeText) {
        setCopyState("failed");
        window.setTimeout(() => setCopyState("idle"), 1600);
        return;
      }
      try {
        await navigator.clipboard.writeText(cmd);
        setCopyState("copied");
      } catch {
        setCopyState("failed");
      }
      window.setTimeout(() => setCopyState("idle"), 1600);
    };

    return (
      <DrawerShell
        kind="feed-detail"
        label={t("Activity")}
        kicker={t("Activity")}
        scrim="board"
        modal
        trapFocus
        avatar={
          <AgentAvatar
            slug={agentLook(item.alias, item.look ? { look: item.look } : undefined)}
            look={item.look ?? undefined}
            size={36}
            still={!live}
            active={live}
          />
        }
        title={item.alias}
        subtitle={`${item.role}${item.ticket_id ? ` · ${item.ticket_id}` : ""}`}
        pills={
          <span className="s-status-pill" data-tone={tone === "muted" ? undefined : tone}>
            {t(item.state_label)}
          </span>
        }
        note={
          item.operator_action
            ? t("Operator-only terminal command — read-only on the board.")
            : t("Read-only activity")
        }
        secondary={
          item.ticket_id && onOpenIssue ? (
            <Button
              size="sm"
              variant="secondary"
              onClick={() => {
                onOpenIssue(item.ticket_id!);
                onClose(false);
              }}
            >
              {item.ticket_id} ↗
            </Button>
          ) : undefined
        }
        primary={
          onAskFeedItem && !readOnly ? (
            <Button
              size="sm"
              variant="primary"
              onClick={() => {
                onAskFeedItem(item);
                onClose(false);
              }}
            >
              {t("Ask {name}").replace("{name}", () => assistantName)} ↗
            </Button>
          ) : (
            <Button size="sm" variant="ghost" onClick={() => onClose()}>
              {t("Close")}
            </Button>
          )
        }
        tabs={[
          {
            id: "activity",
            label: t("Activity"),
            panel: (
              <div className="dx-panel">
                <div className="dx-kv-card space-y-2">
                  <div className="flex items-center justify-between gap-2">
                    <span className="rc2-verb">{item.action_verb}</span>
                    {updatedAge ? <span className="text-micro text-ink-500 num">{updatedAge}</span> : null}
                  </div>
                  <div className="font-medium text-ink-100">{item.task_title}</div>
                  <p className="text-label text-ink-300 whitespace-pre-wrap break-words">{item.latest_action}</p>
                  {(item.runner_label || item.pr_ref || item.head_sha) ? (
                    <div className="flex flex-wrap items-center gap-2 pt-1 text-micro text-ink-400 font-mono">
                      {item.runner_label ? <span>{item.runner_label}</span> : null}
                      {item.pr_ref ? <span>{item.pr_ref}</span> : null}
                      {item.head_sha ? <span>{item.head_sha.slice(0, 12)}</span> : null}
                    </div>
                  ) : null}
                </div>

                {item.operator_action ? (
                  <div className="adv-box op-warn space-y-2">
                    <div className="adv-head">
                      <strong>{t(item.operator_action.title || "Operator-only terminal command")}</strong>
                      <button type="button" className="act-btn warn" onClick={() => void copyCommand()}>
                        {copyState === "copied" ? t("Copied ✓") : copyState === "failed" ? t("Copy failed") : t("Copy CLI")}
                      </button>
                    </div>
                    <pre className="cmd-pre">{item.operator_action.command}</pre>
                    {item.operator_action.gates?.length ? (
                      <ul className="space-y-1.5 pt-1">
                        {item.operator_action.gates.map((gate) => (
                          <li key={gate.name} className="flex items-start justify-between gap-2 text-micro">
                            <span className={gate.ok ? "text-ok font-medium" : "text-warn font-medium"}>
                              {gate.ok ? "✓" : "•"} {gate.name}
                            </span>
                            <span className="text-ink-400 text-right">{gate.status}</span>
                          </li>
                        ))}
                      </ul>
                    ) : null}
                    <p className="text-micro text-ink-400">
                      {t("Run locally in your terminal — never auto-approved or executed from the board.")}
                    </p>
                  </div>
                ) : null}

                {item.steps && item.steps.length > 0 ? (
                  <div className="dx-kv-card space-y-2">
                    <div className="slabel">{t("Execution trace")}</div>
                    <ul className="space-y-1.5">
                      {item.steps.map((step, idx) => (
                        <li key={`${step.label}:${idx}`} className="flex items-center justify-between gap-2 text-label">
                          <span className="text-ink-200">{step.label}</span>
                          <span className="step-chip" data-s={step.status}>
                            {step.status}
                          </span>
                        </li>
                      ))}
                    </ul>
                  </div>
                ) : null}

                <div className="flex items-center justify-between gap-2 text-micro text-ink-500">
                  <span>{t("Work receipt only — private chats are never exposed.")}</span>
                  <Link href={agentWorkHref(item.alias)} className="lnk shrink-0" onClick={() => onClose(false)}>
                    {t("Agent profile")}
                  </Link>
                </div>
              </div>
            ),
          },
        ]}
        onClose={() => onClose()}
      />
    );
  }

  if (target.kind === "document") {
    const doc = target.doc;
    const href = `/wiki?file=${encodeURIComponent(doc.id)}&version=${doc.version}`;
    const outcome = doc.outcome === "delivered" ? t("Delivered") : t("Approved");
    return (
      <DrawerShell
        kind="feed-detail"
        label={t("Activity")}
        kicker={t("Activity")}
        scrim="board"
        modal
        trapFocus
        title={doc.title}
        subtitle={`${doc.project ? `${doc.project} · ` : ""}v${doc.version}`}
        pills={<span className="s-status-pill" data-tone="ok">{outcome}</span>}
        secondary={<Button size="sm" variant="ghost" onClick={() => onClose()}>{t("Close")}</Button>}
        primary={<Link href={href} className="btn btn-sm btn-primary" onClick={() => onClose(false)}>{t("Open in Wiki")} ↗</Link>}
        tabs={[{
          id: "detail",
          label: t("Details"),
          panel: (
            <div className="dx-panel">
              <dl className="dx-kv-card">
                <div className="dx-kv-line"><dt>{t("Version")}</dt><dd className="num">v{doc.version}</dd></div>
                {doc.project && <div className="dx-kv-line"><dt>{t("Project")}</dt><dd>{doc.project}</dd></div>}
                <div className="dx-kv-line"><dt>{t("Status")}</dt><dd>{outcome}</dd></div>
              </dl>
              <p className="text-micro text-ink-500">{t("Read-only activity")}</p>
            </div>
          ),
        }]}
        onClose={onClose}
      />
    );
  }

  if (target.kind === "staged_receipt" || target.kind === "missing_receipt") {
    const write = target.kind === "staged_receipt" ? target.write : null;
    const id = target.kind === "staged_receipt" ? target.write.id : target.id;
    const outcome = write ? outcomeOf(write) : "unconfirmed";
    const when = write ? ageText(write.decidedAt ?? write.createdAt, t) : "";
    const external = write !== null && isExternalToolDecision(write);
    const unresolved = write !== null && external && write.status === "pending" && (isUncertain(write) || attempt?.phase === "unconfirmed");
    const statusLabel = !write ? "" : external && write.status === "pending"
      ? t(unresolved ? "Decision not confirmed" : "Waiting for review")
      : decidedWriteStatusLabel(write, outcome, t);
    const receipt = write && external ? externalToolReceipt(write) : null;
    const checkable = !write || canCheckActivityReceipt(write, attempt);
    const destination = write ? externalToolDestination(write) : null;
    const mcp = write?.customMcp;
    const activity = mcp?.activity;
    const resultText = !write || !mcp ? null
      : unresolved || outcome === "unconfirmed" ? "The provider may have acted. Check the result before requesting this again."
      : outcome === "failed" ? failureReason(write)
      : outcome === "denied" && write.externalApprovalReceipts ? "The request was declined. The tool did not run."
      : outcome === "applied" ? activity?.success ?? "The provider confirmed the tool ran."
      : null;

    return (
      <DrawerShell
        kind="feed-detail"
        label={t("Activity")}
        kicker={t("Activity")}
        scrim="board"
        modal
        trapFocus
        title={write ? <bdi>{isolate(activity ? mcpActivityTitle(activity, t) : titleOf(write, t))}</bdi> : t("Receipt unavailable")}
        subtitle={write ? `${mcp?.connectionName ?? statusLabel} · ${when}` : undefined}
        pills={write ? <>
          <span className="s-status-pill" data-tone={checkable || outcome === "failed" || outcome === "unconfirmed" ? "warn" : outcome === "denied" ? "muted" : "ok"}>{statusLabel}</span>
          {activity?.impact && <span className="dx-domain-chip">{t(activity.impact)}</span>}
        </> : undefined}
        note={t("Read-only activity")}
        primary={<Button size="sm" variant="ghost" onClick={() => onClose()}>{t("Close")}</Button>}
        tabs={[{
          id: "detail",
          label: t("Details"),
          panel: (
            <div className="dx-panel" ref={receiptPanel} tabIndex={-1}>
              {!write && <p role="status">{t("The latest list does not include this request. Its outcome is still unknown.")}</p>}
              {resultText && (
                <section className="dx-kv-card dx-tool-effect" aria-label={t("What happened")}>
                  <h4 className="rv-h">{t("What happened")}</h4>
                  <p>{outcome === "failed" ? reasonText(resultText, t) : t(resultText)}</p>
                </section>
              )}
              <McpActivityFields activity={activity} t={t} />
              {receipt && (
                <dl className="dx-kv-card">
                  {destination && !mcp && <div className="dx-kv-line"><dt>{t("Destination")}</dt><dd><bdi>{isolate(destination)}</bdi></dd></div>}
                  {unresolved && !receipt.decision && <div className="dx-kv-line"><dt>{t("Decision")}</dt><dd>{t("Decision not confirmed")}</dd></div>}
                  {receipt.decision && <div className="dx-kv-line"><dt>{t("Decision")}</dt><dd>{t(receipt.decision)}</dd></div>}
                  {receipt.execution && <div className="dx-kv-line"><dt>{t("Tool result")}</dt><dd>{mcp && outcome === "applied" ? statusLabel : t(receipt.execution)}</dd></div>}
                </dl>
              )}
              {mcp && write?.decisionReason && <p className="rv-note m-0">{t("Decision note")}: <bdi>{isolate(write.decisionReason)}</bdi></p>}
              {checkable && <CheckActionStatus onCheck={() => onCheckDecision(id)} returnFocusTo={receiptPanel} />}
              {write && write.status === "pending" && !unresolved && !isUncertain(write) && (
                <Button size="sm" onClick={() => onReviewDecision(write.id)}>{t("Review")}</Button>
              )}
              {write?.batch && (
                <dl className="dx-kv-card">
                  <div className="dx-kv-line">
                    <dt>{t("Completed")}</dt>
                    <dd className="num">{write.batch.completedCount} / {write.batch.totalCount}</dd>
                  </div>
                  {write.batch.failedCount > 0 && (
                    <div className="dx-kv-line">
                      <dt>{t("Failed")}</dt>
                      <dd className="num">{write.batch.failedCount}</dd>
                    </div>
                  )}
                  {write.batch.decisionReason && (
                    <div className="dx-kv-line">
                      <dt>{t("Decision note")}</dt>
                      <dd><bdi>{isolate(write.batch.decisionReason)}</bdi></dd>
                    </div>
                  )}
                </dl>
              )}
              {write && !mcp && (() => {
                const appLabel = write.app?.trim() || null;
                const targetLabel = write.target?.label?.trim() || null;
                const resultRecord = write.result?.record?.id?.trim() || write.result?.ticket?.trim() || null;
                const recordValue = targetLabel && resultRecord && targetLabel !== resultRecord
                  ? `${targetLabel} (${resultRecord})`
                  : targetLabel ?? resultRecord;
                const reasonLabel = write.reason?.trim() || null;
                if (!appLabel && !recordValue && !reasonLabel) return null;
                return (
                  <dl className="dx-kv-card">
                    {appLabel && <div className="dx-kv-line"><dt>{t("App")}</dt><dd><bdi>{isolate(appLabel)}</bdi></dd></div>}
                    {recordValue && <div className="dx-kv-line"><dt>{t("Record")}</dt><dd><bdi>{isolate(recordValue)}</bdi></dd></div>}
                    {reasonLabel && <div className="dx-kv-line"><dt>{t("Reason")}</dt><dd><bdi>{isolate(reasonLabel)}</bdi></dd></div>}
                  </dl>
                );
              })()}
              {write && !mcp && (() => {
                const reviewBlocks = deriveReviewBlocks(write);
                if (reviewBlocks !== null) {
                  return (
                    <section aria-label={t("Fields")}>
                      <h4 className="rv-h">{t("Fields")}</h4>
                      <ReviewBlocks blocks={reviewBlocks} t={t} />
                    </section>
                  );
                }
                if (write.changes.length === 0) return null;
                return (
                  <section aria-label={t("Fields")}>
                    <h4 className="rv-h">{t("Fields")}</h4>
                    <dl className="dx-kv-card">
                      {write.changes.map((c, i) => {
                        const label = c.label.trim() === "" ? t("(unnamed field)") : c.label;
                        const before = c.before === null || c.before === undefined ? null : isolate(c.before);
                        const after = c.after === null || c.after === undefined ? "—" : isolate(c.after);
                        return (
                          <div className="dx-kv-line" key={`${i}:${c.kind}:${c.field}`}>
                            <dt><bdi>{isolate(label)}</bdi></dt>
                            <dd>{before !== null ? <><bdi>{before}</bdi> → <bdi>{after}</bdi></> : <bdi>{after}</bdi>}</dd>
                          </div>
                        );
                      })}
                    </dl>
                  </section>
                );
              })()}
              {!resultText && write && (outcome === "failed" || (checkable && isUncertain(write))) && (
                <p className="text-label text-ink-300">{reasonText(failureReason(write), t)}</p>
              )}
              {write && (outcome === "failed" || external || write.raw.trim() !== "") && (
                <div className="dx-why" ref={rawEvidenceRef}>
                  <button type="button" className="lnk dx-rawbtn" aria-expanded={showRaw} onClick={() => setRawState({ target: rawTarget ?? null, open: !showRaw })}>
                    {mcp ? t("Technical details & audit") : showRaw ? t("Hide raw") : t("Show raw")}
                  </button>
                  {showRaw && (mcp ? <McpActivityAudit write={write} mcp={mcp} t={t} /> : (
                    <pre className="rv-tech dx-raw" tabIndex={0}>
                      {write.result?.code ? `${t("code")}: ${write.result.code}\n\n` : ""}
                      {write.raw}
                    </pre>
                  ))}
                </div>
              )}
            </div>
          ),
        }]}
        onClose={onClose}
      />
    );
  }

  const need = target.need;
  return (
    <DrawerShell
      kind="feed-detail"
      label={t("Activity")}
      kicker={t("Activity")}
      scrim="board"
      modal
      trapFocus
      title={updateTitle(need)}
      subtitle={metaLine(need)}
      note={t("Read-only activity")}
      secondary={need.issue && onOpenIssue ? (
        <Button size="sm" variant="secondary" onClick={() => { onOpenIssue(need.issue!); onClose(false); }}>
          {need.issue} ↗
        </Button>
      ) : undefined}
      primary={onAskNeed && !readOnly ? (
        <Button size="sm" variant="primary" onClick={() => { onAskNeed(need); onClose(false); }}>
          {t("Ask {name}").replace("{name}", () => assistantName)} ↗
        </Button>
      ) : (
        <Button size="sm" variant="ghost" onClick={() => onClose()}>{t("Close")}</Button>
      )}
      tabs={[{
        id: "detail",
        label: t("Details"),
        panel: (
          <div className="dx-panel">
            <dl className="dx-kv-card">
              {need.project && need.project !== "all" && <div className="dx-kv-line"><dt>{t("Project")}</dt><dd>{need.project}</dd></div>}
              {need.issue && <div className="dx-kv-line"><dt>{t("Issue")}</dt><dd className="num">{need.issue}</dd></div>}
              <div className="dx-kv-line"><dt>{t("Observed")}</dt><dd className="num">{ageWords(need.age)}</dd></div>
            </dl>
          </div>
        ),
      }]}
      onClose={onClose}
    />
  );
}
