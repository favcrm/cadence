import { useState, type ReactNode } from "react";
import { McpActivityAudit, McpActivityFields, PriceComparison } from "./McpActivityDetail";
import { failureReason, hasPendingExternalUncertainty, knowledgeConflictChange, reasonText, sentFields, type StagedWrite } from "./stagedWrite";
import KnowledgeConflictCard from "./KnowledgeConflictCard";
import type { DecisionNotice } from "./useDecisions";
import AgentProfileCreatePreview from "./AgentProfileCreatePreview";
import ReviewBlocks from "./ReviewBlocks";
import { deriveReviewBlocks } from "./reviewBlockModel";
import { B, ChangeRow, fill, noticeText, type Say } from "./stagedWriteDetailHelpers";

export interface ApprovalsTabProps {
  write: StagedWrite;
  notice: DecisionNotice | null;
  state: ReactNode;
  pending: boolean;
  notStarted: boolean;
  off: boolean;
  decisionOff: boolean;
  denyOpen: boolean;
  onToggleDenyOpen: () => void;
  denyReason: string;
  onDenyReasonChange: (next: string) => void;
  alwaysOpen: boolean;
  alwaysTtl: number;
  onAlwaysTtlChange: (ttl: number) => void;
  onConfirmAlways: () => void;
  onCancelAlways: () => void;
  homeTool: boolean;
  legacyReview: boolean;
  t: Say;
}

/** The Approvals tab body for one write. Keyed by write.id, so its disclosure states are its own. */
export function ApprovalsTab({
  write,
  notice,
  state,
  pending,
  notStarted,
  off,
  decisionOff,
  denyOpen,
  onToggleDenyOpen,
  denyReason,
  onDenyReasonChange,
  alwaysOpen,
  alwaysTtl,
  onAlwaysTtlChange,
  onConfirmAlways,
  onCancelAlways,
  homeTool,
  legacyReview,
  t,
}: ApprovalsTabProps) {
  // An incomplete summary opens the raw call: that is the source of truth.
  const [raw, setRaw] = useState(!write.changesComplete);
  // No comparison was made when the summary is incomplete: `added` then means "value sent".
  const update = write.target !== null && write.changesComplete;
  const heading = update ? t("Changes compared with the current record") : write.connected !== null || write.customMcp != null || write.cli || write.whatsapp != null ? t("Arguments") : write.target !== null ? t("Values sent") : t("Fields");
  const name = write.origin?.label ?? write.proposer?.label ?? t("The assistant");
  const unchanged = write.unchangedCount;
  // A create lists what the call sent; the store's own defaults fold into one closed disclosure.
  const sent = update ? null : sentFields(write);
  const main = sent === null ? write.changes : write.changes.filter((c) => sent.has(c.field));
  const folded = sent === null || main.length === 0 ? [] : write.changes.filter((c) => !sent.has(c.field));
  const shown = folded.length === 0 ? write.changes : main;
  const [defaults, setDefaults] = useState(false);
  const mcp = homeTool ? write.customMcp : null;
  const activity = mcp?.activity;
  const effectHeading = t(legacyReview ? "What was requested" : "What will happen");
  // Read-only activity normally uses the compact summary; some operations keep their argument list.
  const showArguments = activity?.priceReview === undefined && (activity?.impact !== "Read only" || activity.showArguments === true);
  const reviewBlocks = showArguments ? deriveReviewBlocks(write, { changes: shown, update }) : null;
  return (
    <div className="wi-panel dx-panel">
      {notice && (
        <p className={`issue-peek-note ${notice.outcome === "applied" || notice.outcome === "denied" ? "ok" : "warn"} m-0`} role="status">
          {noticeText(notice, t)}
        </p>
      )}
      {write.result?.grantId && (
        <p className="issue-peek-note ok m-0" role="status" data-auto-approved-grant={write.result.grantId}>
          {t("Auto-approved by grant {id}").replace("{id}", () => write.result!.grantId!)}
        </p>
      )}
      {state}
      {mcp && (
        <>
          <section className="dx-kv-card dx-tool-effect" aria-label={effectHeading}>
            <h4 className="rv-h">{effectHeading}</h4>
            <p>{t(activity?.effect ?? (legacyReview ? "The assistant requested this tool." : "Runs the requested tool once. Review the exact request before allowing it."))}</p>
            {notStarted && pending && write.result === null && <p className="rv-note m-0">{t("Nothing has run yet.")}</p>}
          </section>
          <McpActivityFields activity={activity} t={t} />
          {activity && <PriceComparison activity={activity} pending={pending} t={t} />}
        </>
      )}
      {homeTool && !mcp && (
        <section aria-label={legacyReview ? effectHeading : t("Request details")}>
          <h4 className="rv-h">{legacyReview ? effectHeading : t("Request details")}</h4>
          <div className="dx-kv-card">
            <dl className="dx-kv-list">
              <div className="dx-kv-line">
                <dt>{t("Connection")}</dt>
                <dd><B>{write.app ?? ""}</B></dd>
              </div>
              <div className="dx-kv-line">
                <dt>{t("Tool")}</dt>
                <dd><B>{write.customMcp?.tool ?? write.connected?.slug ?? write.title}</B></dd>
              </div>
              {!legacyReview && (
                <div className="dx-kv-line">
                  <dt>{t("Allow once")}</dt>
                  <dd>{t("This request only")}</dd>
                </div>
              )}
            </dl>
          </div>
        </section>
      )}
      {legacyReview && (
        <section className="dx-kv-card dx-tool-effect" aria-label={t("Evidence")}>
          <h4 className="rv-h">{t("Evidence")}</h4>
          <p>{t("There is no confirmed execution outcome for this request.")}</p>
          <p className="rv-note m-0">{t("This older request cannot be approved here. Check its original outcome before asking again.")}</p>
        </section>
      )}
      {write.whatsapp?.providerLabel && (
        <p className="rv-note m-0" data-whatsapp-provider={write.whatsapp.provider ?? undefined}>
          {t("WhatsApp mode")}: <B>{t(write.whatsapp.providerLabel)}</B>
        </p>
      )}
      {write.whatsapp?.destructive && write.whatsapp.warning && (
        <p className="issue-peek-note warn m-0" role="alert" data-whatsapp-warning={write.whatsapp.operation}>
          {t(write.whatsapp.warning)}
        </p>
      )}
      {!mcp && notStarted && (write.connected !== null || write.customMcp != null) && write.status === "pending" && write.result === null && (
        <p className="rv-note m-0">
          {write.customMcp != null
            ? t("Approving runs this pinned Custom MCP tool once on {host} (snapshot v{rev}). Nothing has run yet.")
                .replace("{host}", () => write.customMcp!.endpointHost)
                .replace("{rev}", String(write.customMcp.snapshotRevision))
            : t(write.connected!.effect === "send" ? "Approving sends this once. Nothing has been sent yet." : "Approving drafts this once. Nothing has been drafted yet.")}
        </p>
      )}
      {!legacyReview && (write.connected !== null || write.customMcp != null || write.whatsapp != null) && write.status === "pending" && write.result?.ok === false && !hasPendingExternalUncertainty(write) && (
        <p className="issue-peek-note warn m-0" role="status">
          {t("The last approval attempt did not finish: {reason}. It is still waiting; check before approving again.").replace("{reason}", reasonText(failureReason(write), t))}
        </p>
      )}
      {notStarted && write.cli && write.status === "pending" && write.changesComplete && write.result === null && (
        <p className="rv-note m-0">{t("Approving runs this once as the workspace owner. Nothing has run yet.")}</p>
      )}
      {write.cli && !write.changesComplete && (
        <p className="issue-peek-note warn m-0" role="status">
          {t("This request cannot be reviewed here: its full list of changes is not available. Approve is off. Check the raw call, then deny it or ask for it to be staged again.")}
        </p>
      )}
      {write.cli === undefined && !write.changesComplete && (
        <p className="issue-peek-note warn m-0" role="status">
          {t("This summary may be incomplete. Check the raw call.")}
        </p>
      )}
      {write.cli?.summary && (
        <p className="rv-note m-0">
          {t("Summary")}: <B>{write.cli.summary}</B>
        </p>
      )}
      {showArguments && write.kind === "agent_profile_propose_create" && write.agentProfileCreate && (
        <section aria-label={t("Proposed agent")}>
          <h4 className="rv-h">{t("Proposed agent")}</h4>
          <AgentProfileCreatePreview key={write.id} proposal={write.agentProfileCreate} />
        </section>
      )}
      {showArguments && knowledgeConflictChange(write) !== null && (
        <KnowledgeConflictCard key={write.id} write={write} />
      )}
      {showArguments && write.kind !== "agent_profile_propose_create" && knowledgeConflictChange(write) === null && (reviewBlocks !== null || write.changes.length > 0 || write.changesComplete) && (
        <section aria-label={heading}>
          <h4 className="rv-h">{heading}</h4>
          {reviewBlocks !== null ? (
            <ReviewBlocks blocks={reviewBlocks} t={t} />
          ) : write.changes.length > 0 ? (
            <dl className="dx-chg">
              {shown.map((c, i) => (
                <ChangeRow key={`${i}:${c.kind}:${c.field}`} change={c} update={update} create={write.target === null} t={t} />
              ))}
            </dl>
          ) : (
            <p className="rv-note">{homeTool ? t("No arguments.") : t("No fields change.")}</p>
          )}
          {(reviewBlocks !== null || write.changes.length > 0) && folded.length > 0 && (
            <>
              <button type="button" className="rv-dlnk dx-rawbtn dx-defaults" aria-expanded={defaults} onClick={() => setDefaults((d) => !d)}>
                {(folded.length === 1 ? t("{n} default also set") : t("{n} defaults also set")).replace("{n}", String(folded.length))}
              </button>
              {defaults && (
                <dl className="dx-chg dx-folded">
                  {folded.map((c) => (
                    <ChangeRow key={`${c.kind}:${c.field}`} change={c} update={update} create={write.target === null} t={t} />
                  ))}
                </dl>
              )}
            </>
          )}
          {unchanged > 0 && (
            <p className="rv-note">
              {(unchanged === 1 ? t("{n} field unchanged") : t("{n} fields unchanged")).replace("{n}", String(unchanged))}
            </p>
          )}
        </section>
      )}
      {write.reason !== null && (
        <div>
          <p className="rv-note dx-qh">{fill(t("{name}'s note · not verified"), { name: <B>{name}</B> })}</p>
          <blockquote className="dx-quote">
            <B>{write.reason}</B>
          </blockquote>
        </div>
      )}
      {write.consent !== null && (
        <p className="rv-note dx-consent">
          <span>{t("Consent supplied with this write · reported, not verified")}</span>
          {write.consent.map(([k, v]) => (
            <span key={k} className="dx-kv">
              <B>{k.replace(/_/g, " ")}</B>: <B>{v}</B>
            </span>
          ))}
        </p>
      )}
      {write.effects.length > 0 && (
        <p className="rv-note dx-eff">
          {write.effects.map((e, i) => (
            <span key={i}>
              {i > 0 && " · "}
              <B>{e}</B>
            </span>
          ))}
        </p>
      )}
      {pending && !off && alwaysOpen && write.canAlwaysGrant && write.grantSuggestion && (
        <section className="dx-sec" aria-label={t("Standing approval scope")} data-standing-confirm>
          <h4 className="rv-h">{t("Standing approval scope")}</h4>
          <div className="dx-kv-card">
            <dl className="dx-kv-list">
              <div className="dx-kv-line">
                <dt>{t("Action")}</dt>
                <dd><B>{`${write.grantSuggestion.operation} · ${write.grantSuggestion.target_table}`}</B></dd>
              </div>
              {Object.entries(write.grantSuggestion.scope).map(([k, v]) => (
                <div key={k} className="dx-kv-line">
                  <dt><B>{k.replace(/_/g, " ")}</B></dt>
                  <dd><B>{String(v)}</B></dd>
                </div>
              ))}
              {write.grantSuggestion.max_lines !== undefined && (
                <div className="dx-kv-line">
                  <dt>{t("Max lines")}</dt>
                  <dd><B>{String(write.grantSuggestion.max_lines)}</B></dd>
                </div>
              )}
              {write.grantSuggestion.max_amount_minor !== undefined && (
                <div className="dx-kv-line">
                  <dt>{t("Max amount")}</dt>
                  <dd><B>{String(write.grantSuggestion.max_amount_minor)}</B></dd>
                </div>
              )}
            </dl>
          </div>
          <label className="wa-field">
            <span>{t("Duration")}</span>
            <select
              data-standing-ttl
              value={alwaysTtl}
              onChange={(e) => onAlwaysTtlChange(Number(e.target.value))}
            >
              <option value={86_400}>{t("24 hours")}</option>
              <option value={604_800}>{t("7 days")}</option>
              <option value={2_592_000}>{t("30 days")}</option>
            </select>
          </label>
          <div className="crm-drawer-actions">
            <button type="button" className="btn btn-sm btn-primary" data-standing-confirm-btn aria-disabled={decisionOff || undefined} onClick={onConfirmAlways}>
              {t("Confirm standing approval")}
            </button>
            <button type="button" className="btn btn-sm btn-ghost" onClick={onCancelAlways}>
              {t("Cancel")}
            </button>
          </div>
        </section>
      )}
      {pending && !off && (
        <div>
          <button type="button" className="rv-dlnk dx-rawbtn dx-deny-toggle" aria-expanded={denyOpen} onClick={onToggleDenyOpen}>
            {denyOpen ? t("Hide deny note") : t("Add deny note (optional)")}
          </button>
          {denyOpen && (
            <div className="dx-deny-box">
              <textarea
                value={denyReason}
                onChange={(e) => onDenyReasonChange(e.target.value)}
                maxLength={500}
                rows={2}
                placeholder={t("Why are you denying this request? (optional)")}
                aria-label={t("Deny note (optional)")}
              />
            </div>
          )}
        </div>
      )}
      {mcp ? (
        <details className="dx-tool-audit">
          <summary>{t("Technical details & audit")}</summary>
          <McpActivityAudit write={write} mcp={mcp} t={t} />
        </details>
      ) : (
        <div>
          <button type="button" className="rv-dlnk dx-rawbtn" aria-expanded={raw} onClick={() => setRaw((r) => !r)}>
            {raw ? t("Hide raw") : t("Show raw")}
          </button>
          {raw && (
            <pre className="rv-tech dx-raw" tabIndex={0}>
              <B>{write.raw}</B>
            </pre>
          )}
        </div>
      )}
    </div>
  );
}
