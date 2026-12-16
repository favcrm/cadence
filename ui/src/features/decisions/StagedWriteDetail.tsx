import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import DrawerShell from "../app-shell/shared/DrawerShell";
import PriceReviewDrawer from "./PriceReviewDrawer";
import { useWriteBlock } from "../auth/WriteGate";
import { READ_ONLY_COPY } from "../home/AnswerForm";
import { useTranslate } from "../../lib/localeText";
import { McpActivityAudit, McpActivityFields, PriceComparison } from "./McpActivityDetail";
import { mcpActivityTitle } from "./mcpActivity";
import { ageText, approvable, askedBy, auditTime, externalToolReceipt, failureReason, hasPendingExternalUncertainty, isExternalToolDecision, isLegacyExternalRequest, isUncertain, isolate, knowledgeConflictChange, outcomeOf, reasonText, sentFields, stagedDomain, stagedDomainLabel, titleOf, visible, type StagedChange, type StagedDomain, type StagedWrite } from "./stagedWrite";
import KnowledgeConflictCard from "./KnowledgeConflictCard";
import type { DecisionNotice, DecideResult, DecisionsState, DecisionsStore, Verb } from "./useDecisions";
import { partitionGroupQueue, summarizeWriteDelta } from "./stagedBatchSelect";
import AccessRequestDrawer from "./AccessRequestDrawer";
import AgentProfileCreatePreview from "./AgentProfileCreatePreview";
import { isBatchActive } from "./actionBatch";
import ActionBatchDrawer, { BatchDetailPane } from "./ActionBatchDrawer";
import ShareRequestDrawer from "./ShareRequestDrawer";
import CheckActionStatus from "./CheckActionStatus";
import ReviewBlocks from "./ReviewBlocks";
import { deriveReviewBlocks } from "./reviewBlockModel";
import { withPrivateOperation } from "../../lib/privateSession";
import { sessionHeaders } from "../../lib/sessionKey";
import { openIncomingDelivery } from "../canvas/canvasStore";
import { parseIncomingDeliveryRead } from "../canvas/incomingDelivery";
import { fmtInZone } from "../../lib/timeZone";
import type { ReminderInput } from "./stagedWrite";
import { reminderNextOccurrence, ticketReminderCondition } from "./reminderPreview";
import "../agents/routines.css";
import "./decisions.css";

type Say = (english: string) => string;

const toolReceipt = (write: StagedWrite | null | undefined) =>
  write && isExternalToolDecision(write) ? externalToolReceipt(write) : null;

/** The record link is the API's word; only a same-origin path or an https link is followed. */
function safeLink(href: string | null): string | null {
  if (href === null) return null;
  if (href.startsWith("/") && !href.startsWith("//")) return href;
  return href.startsWith("https://") ? href : null;
}

/** Text from the API is isolated: a bidi override in it cannot reach the words around it. */
const B = ({ children }: { children: ReactNode }) => <bdi>{typeof children === "string" ? isolate(children) : children}</bdi>;

/** Fill `{name}` in a translated template with a node. */
function fill(template: string, values: Record<string, ReactNode>): ReactNode[] {
  return template.split(/(\{\w+\})/).map((part, i) => {
    const key = /^\{(\w+)\}$/.exec(part)?.[1];
    return key !== undefined && key in values ? <span key={i}>{values[key]}</span> : part;
  });
}

/** A value shown as data: wrapped, never cut, never styled as UI. `empty`: nothing was there to clear. */
function Data({ v, t, empty = false }: { v: string | null | undefined; t: Say; empty?: boolean }) {
  if (v === null) return <em className="dx-none">{empty ? t("Empty") : t("(cleared)")}</em>;
  if (v === "") return <em className="dx-none">{t("(empty text)")}</em>;
  if (v === undefined) return null;
  return (
    <span className="dx-v">
      <B>{v}</B>
    </span>
  );
}

function ChangeRow({ change, update, create, t }: { change: StagedChange; update: boolean; create: boolean; t: Say }) {
  // A create has nothing to compare with: its fields are just the values.
  const compared = change.kind !== "added" || update;
  return (
    <div className="dx-row">
      <dt>
        <B>{change.label.trim() === "" ? t("(unnamed field)") : change.label}</B>
      </dt>
      <dd>
        {compared && (
          <>
            {change.before === null || change.before === undefined ? (
              <span className="dx-was">—</span>
            ) : (
              <span className="dx-was">
                <Data v={change.before} t={t} />
              </span>
            )}{" "}
            <span aria-hidden="true">→</span>{" "}
          </>
        )}
        <span className="dx-now">{change.after === undefined ? "—" : <Data v={change.after} t={t} empty={create && change.kind === "added"} />}</span>
      </dd>
    </div>
  );
}

/** FSI…PDI: the title cannot bleed into the sentence around it. */
const iso = (text: string) => `\u2068${isolate(text)}\u2069`;

export function noticeText(n: DecisionNotice, t: Say, _where: "feed" | "delivery" = "feed"): string {
  switch (n.outcome) {
    case "applied":
      if (n.share) return `${t("Shared")} · ${iso(n.title)}`;
      if (n.access) return `${t("Approved")} · ${iso(n.title)}`;
      if (n.completedLabel) return t(n.completedLabel);
      return `${t(n.effect === "send" ? "Sent" : n.effect === "draft" ? "Drafted" : "Applied")} · ${iso(n.title)}`;
    case "denied":
      if (n.share || n.access) return `${t("Declined")} · ${iso(n.title)}`;
      return `${t("Denied")} · ${iso(n.title)} · ${t("nothing ran")}`;
    case "failed":
      return t("{title} was approved but did not apply: {reason}.")
        .replace("{title}", iso(n.title))
        .replace("{reason}", reasonText(n.reason ?? "the reason is not recognised", t));
    case "unconfirmed":
      if (_where === "delivery") return t("{title}: the result could not be confirmed.").replace("{title}", iso(n.title));
      if (n.effect !== undefined) return t("{title}: the result is unconfirmed. The provider may have acted, so do not assume it did not.").replace("{title}", iso(n.title));
      return t("{title}: the result could not be confirmed.").replace("{title}", iso(n.title));
    case "still-waiting":
      if (n.effect !== undefined && n.reason !== undefined) return t("It is still waiting. The last attempt did not finish ({reason}), so check before approving again.").replace("{reason}", reasonText(n.reason, t));
      return t("It is still waiting. Nothing was recorded, so you can decide again.");
    default:
      return t("Already decided elsewhere.");
  }
}

type DetailTabId = "approvals" | "overview" | "evidence" | "audit";

/** The Approvals tab body for one write. Keyed by write.id, so its disclosure states are its own. */
function ApprovalsTab({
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
}: {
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
}) {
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

function OverviewTab({ write, domain, via, t }: { write: StagedWrite; domain: StagedDomain; via: string; t: Say }) {
  const name = write.origin?.label ?? write.proposer?.label ?? t("The assistant");
  const originText = askedBy(write, t) ?? t("the assistant");
  return (
    <div className="wi-panel dx-panel">
      <section className="dx-sec" aria-label={t("Overview")}>
        <h4 className="rv-h">{t("What this request does")}</h4>
        <div className="dx-kv-card">
          <dl className="dx-kv-list">
            <div className="dx-kv-line">
              <dt>{t("Domain")}</dt>
              <dd>{t(stagedDomainLabel(domain))}</dd>
            </div>
            <div className="dx-kv-line">
              <dt>{t("Kind")}</dt>
              <dd>{
                write.kind === "create_issue" ? t("Issue proposal")
                : write.kind === "agent_profile_propose_create" ? t("Propose new agent")
                : write.kind === "agent_knowledge_propose_write" ? t("Update agent knowledge")
                : write.kind === "reminder_propose" ? t("Private reminder")
                : write.customMcp ? t("Custom MCP tool")
                : write.connected ? t("Connected action")
                : write.cli ? t("Cadence command")
                : write.whatsapp?.category === "lifecycle" ? t("WhatsApp lifecycle")
                : write.whatsapp?.category === "broadcast" ? t("WhatsApp broadcast")
                : write.whatsapp?.category === "handoff" ? t("WhatsApp handoff")
                : write.whatsapp ? t("WhatsApp message")
                : t("App write")
              }</dd>
            </div>
            <div className="dx-kv-line">
              <dt>{t("Surface")}</dt>
              <dd>{write.app ? <B>{write.app}</B> : t("Workspace board")}</dd>
            </div>
            <div className="dx-kv-line">
              <dt>{t("Target record")}</dt>
              <dd>
                {write.target ? (
                  <>
                    <B>{write.target.label}</B>
                    {write.target.id ? (
                      <>
                        {" · "}
                        <span className="dx-id">
                          <B>{write.target.id}</B>
                        </span>
                      </>
                    ) : null}
                  </>
                ) : (
                  t("New item")
                )}
              </dd>
            </div>
            <div className="dx-kv-line">
              <dt>{t("Asked by")}</dt>
              <dd><B>{originText}</B></dd>
            </div>
            <div className="dx-kv-line">
              <dt>{t("Channel")}</dt>
              <dd>
                <B>{via}</B>
              </dd>
            </div>
          </dl>
        </div>
      </section>
      {write.reason !== null && (
        <section className="dx-sec">
          <h4 className="rv-h">{fill(t("{name}'s note · not verified"), { name: <B>{name}</B> })}</h4>
          <blockquote className="dx-quote">
            <B>{write.reason}</B>
          </blockquote>
        </section>
      )}
    </div>
  );
}

function EvidenceTab({ write, t, onClose }: { write: StagedWrite; t: Say; onClose: () => void }) {
  const [raw, setRaw] = useState(!write.changesComplete);
  const [sourceError, setSourceError] = useState(false);
  const openSource = async () => {
    const source = write.source;
    if (!source) return;
    setSourceError(false);
    try {
      const value = await withPrivateOperation(async (operation) => {
        const response = await operation.fetch(`/api/incoming-deliveries/${encodeURIComponent(source.endpoint_id)}/${encodeURIComponent(source.delivery_id)}`, { headers: sessionHeaders(), cache: "no-store" });
        if (!response.ok) return null;
        const body: unknown = await response.json();
        operation.assertCurrent();
        return parseIncomingDeliveryRead(body, source.endpoint_id, source.delivery_id);
      });
      if (!value) { setSourceError(true); return; }
      openIncomingDelivery(value.delivery);
      onClose();
    } catch {
      setSourceError(true);
    }
  };
  return (
    <div className="wi-panel dx-panel">
      {write.source && <section className="dx-sec">
        <h4 className="rv-h">{t("Source")}</h4>
        <button type="button" className="rv-dlnk" onClick={() => void openSource()}>{t("Open delivery")}</button>
        {sourceError && <p role="status">{t("Incoming delivery unavailable.")}</p>}
      </section>}
      <section className="dx-sec" aria-label={t("Evidence")}>
        <h4 className="rv-h">{t("Recorded comparison")}</h4>
        <div className="dx-kv-card">
          <dl className="dx-kv-list">
            <div className="dx-kv-line">
              <dt>{t("Fields listed")}</dt>
              <dd>{String(write.changes.length)}</dd>
            </div>
            <div className="dx-kv-line">
              <dt>{t("Unchanged fields")}</dt>
              <dd>{String(write.unchangedCount)}</dd>
            </div>
            <div className="dx-kv-line">
              <dt>{t("Summary coverage")}</dt>
              <dd>{write.changesComplete ? t("Complete") : t("Incomplete — check raw call")}</dd>
            </div>
          </dl>
        </div>
      </section>
      {(write.consent !== null || write.effects.length > 0) && (
        <section className="dx-sec">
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
        </section>
      )}
      <section className="dx-sec">
        <h4 className="rv-h">{t("Exact staged payload")}</h4>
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
      </section>
    </div>
  );
}

function AuditTab({ write, t }: { write: StagedWrite; t: Say }) {
  const [rawCode, setRawCode] = useState(false);
  const outcome = outcomeOf(write);
  const receipt = write.result;
  return (
    <div className="wi-panel dx-panel">
      <section className="dx-sec" aria-label={t("Audit")}>
        <h4 className="rv-h">{t("Approval gate & receipt")}</h4>
        <div className="dx-kv-card">
          <dl className="dx-kv-list">
            <div className="dx-kv-line">
              <dt>{t("Request ID")}</dt>
              <dd>
                <span className="dx-id">
                  <B>{write.id}</B>
                </span>
              </dd>
            </div>
            <div className="dx-kv-line">
              <dt>{t("Authority")}</dt>
              <dd>{t("Workspace owner only")}</dd>
            </div>
            <div className="dx-kv-line">
              <dt>{t("Status")}</dt>
              <dd>{t(outcome)}</dd>
            </div>
            <div className="dx-kv-line">
              <dt>{t("Staged")}</dt>
              <dd>{auditTime(write.createdAt, t)}</dd>
            </div>
            <div className="dx-kv-line">
              <dt>{t("Decided")}</dt>
              <dd>{write.decidedAt !== null ? auditTime(write.decidedAt, t) : t("Waiting for owner")}</dd>
            </div>
            {write.decisionReason ? (
              <div className="dx-kv-line">
                <dt>{t("Decision note")}</dt>
                <dd>
                  <B>{write.decisionReason}</B>
                </dd>
              </div>
            ) : null}
            {receipt ? (
              <div className="dx-kv-line">
                <dt>{t("Execution receipt")}</dt>
                <dd>
                  {receipt.ticket ? (
                    <B>{receipt.ticket}</B>
                  ) : receipt.record?.id ? (
                    <B>{receipt.record.id}</B>
                  ) : receipt.ok === false ? (
                    isUncertain(write)
                      ? `${t("Result not confirmed")}: ${reasonText(failureReason(write), t)}`
                      : `${t("Did not apply")}: ${reasonText(failureReason(write), t)}`
                  ) : receipt.ok ? (
                    receipt.archivedTrash ? (
                      <>
                        {t("Applied")} · <span className="num"><B>{receipt.archivedTrash}</B></span>
                      </>
                    ) : (
                      t("Applied")
                    )
                  ) : (
                    t("Did not apply")
                  )}
                </dd>
              </div>
            ) : null}
          </dl>
        </div>
        {receipt?.code && (
          <div>
            <button type="button" className="rv-dlnk dx-rawbtn" aria-expanded={rawCode} onClick={() => setRawCode((r) => !r)}>
              {rawCode ? t("Hide raw") : t("Show raw")}
            </button>
            {rawCode && (
              <pre className="rv-tech dx-raw" tabIndex={0}>
                <B>{receipt.code}</B>
              </pre>
            )}
          </div>
        )}
      </section>
      <p className="rv-note">{t("Approved writes run at most once as the workspace owner. Denials run nothing.")}</p>
    </div>
  );
}

/** How long a newly shown inline item ignores Approve and Always allow. */
export const ARM_MS = 800;
/** Shorter visible arming delay in StagedWriteDetail so accidental double-clicks are blocked without feeling broken. */
const DRAWER_ARM_MS = 400;

/**
 * CAD-2186: one staged write in the shared DrawerShell, with the queue of
 * what is waiting. The shell is mounted once per opening: deciding advances
 * the queue by changing props, so the drawer never re-opens, and Show raw is
 * state inside the body, so opening it touches nothing else.
 */
export default function StagedWriteDetail({
  decisions,
  store,
  queue,
  at,
  readOnly,
  home = false,
  batchInPane = false,
  initialView = "single",
  onAt,
  onClose,
}: {
  decisions: DecisionsState;
  store: DecisionsStore;
  /** The ids that were waiting when the detail opened ("n of m" does not recount). */
  queue: readonly string[];
  at: number;
  readOnly: boolean;
  home?: boolean;
  batchInPane?: boolean;
  initialView?: "single" | "overview";
  onAt: (index: number) => void;
  onClose: () => void;
}) {
  const t = useTranslate();
  const block = useWriteBlock(readOnly);
  const id = queue[at] ?? "";
  const write = decisions.rows.find((r) => r.id === id) ?? null;
  const notice = decisions.notice?.actionId === id ? decisions.notice : null;
  const attempt = decisions.attempts.get(id);
  const busy = [...decisions.attempts.values()].find((a) => a.phase === "busy");
  const pending = write?.status === "pending";
  const activeBatch = write?.kind === "action_batch" && write.batch != null && isBatchActive(write.batch);
  const lost = decisions.phase === "unavailable" || attempt?.phase === "access";
  // Our own decision leaves "pending" a moment before the queue advances.
  const mine = useRef<string | null>(null);
  // This drawer may reopen while its own request from a previous mount settles.
  const resumed = useRef<string | null>(attempt?.phase === "busy" ? id : null);
  const receipt = toolReceipt(write);
  const providerUncertain = receipt?.execution === "Tool execution unconfirmed";
  const uncertain = providerUncertain || attempt?.phase === "unconfirmed";
  const legacyExternal = write !== null && isLegacyExternalRequest(write, decisions.externalApprovalReceipts);
  const approvalRefresh = write !== null && isExternalToolDecision(write) ? decisions.approvalRefresh : "idle";
  const showApprovalRefresh = approvalRefresh !== "idle" && pending && !uncertain && !legacyExternal && !lost && block === null && busy === undefined;
  const approveButton = useRef<HTMLButtonElement>(null);
  const legacyReview = home === true && legacyExternal && !uncertain && !lost;
  // Unsure of our own decision wins over "decided elsewhere": Check again reports the real outcome.
  const elsewhere = !lost && !uncertain && !pending && !activeBatch && mine.current !== id && resumed.current !== id;
  const idRef = useRef(id);
  const scope = useRef(0);
  if (idRef.current !== id) {
    scope.current++;
    mine.current = null;
    resumed.current = null;
  }
  idRef.current = id;
  const atRef = useRef(at);
  atRef.current = at;
  const [tab, setTab] = useState<DetailTabId>("approvals");
  const [denyOpen, setDenyOpen] = useState(false);
  const [denyReason, setDenyReason] = useState("");
  const [alwaysOpen, setAlwaysOpen] = useState(false);
  const [alwaysTtl, setAlwaysTtl] = useState(86_400);
  const retainedReminder = attempt?.phase === "busy" || attempt?.phase === "unconfirmed" ? attempt.reminder : undefined;
  const [reminderDraft, setReminder] = useState<ReminderInput | undefined>(retainedReminder ?? write?.reminder);
  const reminder = retainedReminder ?? reminderDraft;
  const [reminderError, setReminderError] = useState(false);
  const [previewAt, setPreviewAt] = useState(Date.now);
  const reminderDue = useMemo(
    () => reminder ? reminderNextOccurrence(reminder, previewAt) : null,
    [reminder, previewAt],
  );
  const editReminder = (draft: ReminderInput) => {
    setReminder(draft);
    setPreviewAt(Date.now());
    setReminderError(false);
  };
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const canShowGroupOverview = queue.length > 1 && !batchInPane;
  const groupSessionKey = `${initialView}:${batchInPane ? "pane" : "modal"}:${queue.join("\u0000")}`;
  const groupPartition = useMemo(
    () => (canShowGroupOverview ? partitionGroupQueue(queue, decisions) : { ready: [], guarded: [] }),
    [canShowGroupOverview, queue, decisions],
  );
  const canStartOverview = canShowGroupOverview && initialView === "overview" && groupPartition.ready.length > 0;
  const [batchView, setBatchView] = useState<"overview" | "single">(() =>
    canStartOverview ? "overview" : "single",
  );
  const [deselectedIds, setDeselectedIds] = useState<Set<string>>(() => new Set());
  const [batchRunning, setBatchRunning] = useState(false);
  const [batchOutcomes, setBatchOutcomes] = useState<Record<string, { verb: Verb; status: "running" | DecideResult }>>({});
  const [batchProgress, setBatchProgress] = useState<{
    verb: Verb;
    done: number;
    total: number;
    stoppedReason: string | null;
  } | null>(null);

  const canStartOverviewRef = useRef(canStartOverview);
  canStartOverviewRef.current = canStartOverview;
  const prevGroupSessionKey = useRef(groupSessionKey);
  useEffect(() => {
    if (prevGroupSessionKey.current === groupSessionKey) return;
    prevGroupSessionKey.current = groupSessionKey;
    setBatchView(canStartOverviewRef.current ? "overview" : "single");
    setDeselectedIds(new Set());
    setBatchRunning(false);
    setBatchOutcomes({});
    setBatchProgress(null);
  }, [groupSessionKey]);
  const readyRows = useMemo(() => {
    if (!canShowGroupOverview) return [];
    const out: typeof groupPartition.ready = [];
    const seen = new Set<string>();
    for (const item of groupPartition.ready) {
      seen.add(item.id);
      out.push(item);
    }
    for (const item of groupPartition.guarded) {
      if (batchOutcomes[item.id] !== undefined && !seen.has(item.id)) {
        out.push({ id: item.id, index: item.index, write: item.write });
      }
    }
    return out.sort((a, b) => a.index - b.index);
  }, [canShowGroupOverview, groupPartition, batchOutcomes]);
  const guardRows = useMemo(
    () => (canShowGroupOverview ? groupPartition.guarded.filter((item) => batchOutcomes[item.id] === undefined) : []),
    [canShowGroupOverview, groupPartition, batchOutcomes],
  );
  const pendingReadyRows = useMemo(
    () => readyRows.filter((item) => item.write?.status === "pending" && batchOutcomes[item.id] === undefined),
    [readyRows, batchOutcomes],
  );
  const selectedPending = useMemo(
    () => pendingReadyRows.filter((item) => !deselectedIds.has(item.id)),
    [pendingReadyRows, deselectedIds],
  );

  const toggleGroupItem = (itemId: string) => {
    if (block !== null || readOnly || batchRunning) return;
    setDeselectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(itemId)) next.delete(itemId);
      else next.add(itemId);
      return next;
    });
  };

  const selectAllReady = () => {
    if (block !== null || readOnly || batchRunning) return;
    setDeselectedIds(new Set());
  };

  const clearAllReady = () => {
    if (block !== null || readOnly || batchRunning) return;
    setDeselectedIds(new Set(pendingReadyRows.map((item) => item.id)));
  };

  const jumpToItem = (index: number) => {
    if (batchRunning) return;
    onAt(index);
    setBatchView("single");
  };

  const runGroupBatch = async (verb: Verb, clicks = 1) => {
    if (clicks > 1 || block !== null || readOnly || batchRunning || busy !== undefined) return;
    const targets = selectedPending.map((item) => ({
      id: item.id,
      label: item.write ? titleOf(item.write, t) : item.id,
    }));
    if (targets.length === 0) return;
    setBatchRunning(true);
    setBatchProgress({ verb, done: 0, total: targets.length, stoppedReason: null });
    let stopped: string | null = null;
    for (let i = 0; i < targets.length; i += 1) {
      if (!alive.current) return;
      const target = targets[i]!;
      setBatchOutcomes((prev) => ({ ...prev, [target.id]: { verb, status: "running" } }));
      const outcome = await store.decide(target.id, verb);
      if (!alive.current) return;
      setBatchOutcomes((prev) => ({ ...prev, [target.id]: { verb, status: outcome } }));
      if (outcome !== "decided") {
        stopped =
          outcome === "unconfirmed"
            ? t("Stopped on \"{title}\": outcome unconfirmed. Inspect it individually before continuing.").replace("{title}", target.label)
            : outcome === "elsewhere"
              ? t("Stopped on \"{title}\": already decided elsewhere.").replace("{title}", target.label)
              : outcome === "access"
                ? t("Only the workspace owner can decide this batch.")
                : outcome === "refused"
                  ? t("Stopped on \"{title}\": request was refused by the board.").replace("{title}", target.label)
                  : t("Decisions are currently unavailable.");
        setBatchProgress({ verb, done: i + 1, total: targets.length, stoppedReason: stopped });
        break;
      }
      setBatchProgress({ verb, done: i + 1, total: targets.length, stoppedReason: null });
    }
    if (alive.current) setBatchRunning(false);
  };
  useEffect(() => {
    if (!reminderDraft && write?.reminder) setReminder(write.reminder);
  }, [write?.reminder, reminderDraft]);

  // A new item is a new subject: land on its title (the first mount is the shell's), and reset tab + deny note.
  const first = useRef(true);
  useEffect(() => {
    setTab("approvals");
    setDenyOpen(false);
    setDenyReason("");
    setAlwaysOpen(false);
    setAlwaysTtl(write?.grantSuggestion?.default_ttl_seconds ?? 86_400);
    setReminder(retainedReminder ?? write?.reminder);
    setReminderError(false);
    setPreviewAt(Date.now());
    if (first.current) {
      first.current = false;
      return;
    }
    document.querySelector<HTMLElement>(batchInPane ? ".dx-batch-pane h3" : '.crm-drawer[data-drawer="staged"] .crm-drawer-title')?.focus();
  }, [id]);

  /** The next item that is still waiting, else close. Nothing is decided by moving on. */
  const advance = () => {
    scope.current++;
    mine.current = null;
    const s = store.currentDecisions();
    for (let j = atRef.current + 1; j < queue.length; j++) {
      if (s.pending.some((p) => p.id === queue[j])) {
        onAt(j);
        return;
      }
    }
    onClose();
  };

  const run = async (work: () => Promise<string>, mode?: "check") => {
    const activeId = idRef.current;
    const activeScope = scope.current;
    mine.current = activeId;
    const result = await work();
    if (!alive.current || idRef.current !== activeId || scope.current !== activeScope) return;
    if (result === "decided") {
      const latest = store.currentDecisions().rows.find((r) => r.id === activeId);
      if (latest?.customMcp?.activity?.priceReview !== undefined) return;
      if (
        (latest?.kind === "action_batch" && (latest.batch?.status === "running" || latest.batch?.status === "partial_failed")) ||
        (mode === "check" && toolReceipt(latest)?.execution === "Tool execution unconfirmed")
      ) {
        mine.current = null;
        return;
      }
      advance();
    } else {
      mine.current = null;
    }
  };
  // A queued advance is not armed at once so a rapid second click on the previous item
  // cannot land on this one; first open is immediately armed.
  const lastArmedId = useRef(id);
  const armedAt = useRef(0);
  const [armed, setArmed] = useState(true);
  const arming = !armed || lastArmedId.current !== id;
  useEffect(() => {
    if (lastArmedId.current === id) {
      armedAt.current = 0;
      setArmed(true);
      return;
    }
    lastArmedId.current = id;
    armedAt.current = Date.now() + DRAWER_ARM_MS;
    setArmed(false);
    const timer = window.setTimeout(() => setArmed(true), DRAWER_ARM_MS);
    return () => window.clearTimeout(timer);
  }, [id]);
  const toggleDenyOpen = () => {
    setDenyOpen((prev) => {
      if (prev) setDenyReason("");
      return !prev;
    });
  };
  const act = (verb: Verb, forId: string, clicks: number) => {
    if (clicks > 1 || arming || Date.now() < armedAt.current) return;
    // The click is for the row that was on screen when the handler was made.
    if (forId !== idRef.current) return;
    if (block !== null || !pending || busy !== undefined || lost || uncertain || legacyExternal || approvalRefresh !== "idle") return;
    if (verb === "approve" && write !== null && !approvable(write)) return;
    if (verb === "approve" && write?.kind === "reminder_propose") {
      const now = Date.now();
      if (reminder && !("when" in reminder) && reminderDue !== null && reminderDue * 1000 <= now) {
        setPreviewAt(now);
        return;
      }
      if (!reminder || (!("when" in reminder) && reminderDue === null) || !reminder.text.trim()) {
        setReminderError(true);
        return;
      }
      setReminderError(false);
    }
    const reason = verb === "deny" && denyOpen ? denyReason : undefined;
    setAlwaysOpen(false);
    void run(() => store.decide(forId, verb, reason, verb === "approve" ? reminder : undefined));
  };
  const confirmAlways = () => {
    if (!write || !write.canAlwaysGrant || !write.grantSuggestion) return;
    if (block !== null || !pending || busy !== undefined || lost || uncertain || legacyExternal || approvalRefresh !== "idle") return;
    if (!approvable(write)) return;
    const suggestion = write.grantSuggestion;
    setAlwaysOpen(false);
    void run(
      () =>
        store.decide(write.id, "approve", undefined, undefined, {
          consent_confirmed: true,
          scope: suggestion.scope,
          ...(suggestion.max_lines !== undefined ? { max_lines: suggestion.max_lines } : {}),
          ...(suggestion.max_amount_minor !== undefined ? { max_amount_minor: suggestion.max_amount_minor } : {}),
          ttl_seconds: alwaysTtl,
        }),
    );
  };
  const check = async () => {
    if (busy !== undefined) return;
    const control = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    await run(() => store.checkDecision(idRef.current), "check");
    if (control) document.defaultView?.requestAnimationFrame(() => {
      if (!control.isConnected && document.activeElement === document.body)
        document.querySelector<HTMLElement>(batchInPane ? ".dx-batch-pane h3" : '.crm-drawer[data-drawer="staged"] .crm-drawer-title')?.focus({ preventScroll: true });
    });
  };
  const skip = () => {
    if (busy !== undefined) return;
    store.clearNotice();
    advance();
  };

  const n = queue.length;
  const label = t("Decision");
  if (batchInPane && (!write || write.kind !== "action_batch" || !write.batch)) {
    const toldElsewhere = attempt?.phase === "elsewhere";
    return (
      <BatchDetailPane
        title={lost || toldElsewhere ? label : t("Receipt unavailable")}
        busy={busy !== undefined}
        onClose={onClose}
        foot={
          <div className="crm-drawer-actions">
            {!lost && !toldElsewhere && <CheckActionStatus key={id} onCheck={check} />}
            {!lost && <button type="button" className="btn btn-sm" disabled={busy !== undefined} onClick={advance}>{t("Continue")}</button>}
          </div>
        }
      >
        <p className="issue-peek-note warn m-0" role="alert">
          {lost
            ? t("Only the workspace owner can decide this request.")
            : toldElsewhere
              ? t("Already decided elsewhere.")
              : t("The latest list does not include this request. Its outcome is still unknown.")}
        </p>
      </BatchDetailPane>
    );
  }
  if (canShowGroupOverview && batchView === "overview") {
    const rowTitle = (itemWrite: StagedWrite | null, fallbackId: string) => {
      if (!itemWrite) return fallbackId;
      const itemMcp = home ? itemWrite.customMcp : null;
      const itemActivity = itemMcp?.activity;
      const itemTool = home && (itemWrite.kind === "connected_effect" || itemWrite.kind === "custom_mcp_effect");
      const itemPreviewTitle = itemWrite.customMcp?.preview?.title ?? itemWrite.connected?.preview?.title;
      if (itemActivity) return mcpActivityTitle(itemActivity, t);
      if (itemTool) return visible(itemPreviewTitle ?? itemWrite.customMcp?.tool ?? itemWrite.connected?.slug ?? itemWrite.title);
      return titleOf(itemWrite, t);
    };
    const firstWrite = readyRows[0]?.write ?? guardRows[0]?.write ?? write;
    const groupDomain = firstWrite ? stagedDomain(firstWrite) : "workspace";
    const groupTitle = firstWrite?.app
      ? `${isolate(firstWrite.app)} (${queue.length})`
      : t("{n} requests to review").replace("{n}", String(queue.length));
    const readyCount = pendingReadyRows.length;
    const guardCount = guardRows.length;
    const batchDisabled = block !== null || readOnly || batchRunning || busy !== undefined;
    const outcomeLabel = (status: "running" | DecideResult, verb: Verb) => {
      if (status === "running") return verb === "approve" ? t("Applying…") : t("Declining…");
      if (status === "decided") return verb === "approve" ? t("Applied") : t("Declined");
      if (status === "unconfirmed") return t("Unconfirmed");
      if (status === "elsewhere") return t("Decided elsewhere");
      if (status === "refused") return t("Refused");
      if (status === "access") return t("Owner required");
      return t("Unavailable");
    };
    const allSelected = pendingReadyRows.length > 0 && selectedPending.length === pendingReadyRows.length;

    return (
      <DrawerShell
        kind="staged"
        modal
        trapFocus
        scrim="board"
        size="md"
        preventClose={batchRunning || busy !== undefined}
        label={label}
        title={groupTitle}
        subtitle={
          <span className="dx-asked">
            {readyCount > 0
              ? t("{ready} ready to apply · {guard} need individual review")
                  .replace("{ready}", String(readyCount))
                  .replace("{guard}", String(guardCount))
              : t("{guard} requests require individual review").replace("{guard}", String(guardCount))}
          </span>
        }
        pills={
          <>
            <span className="dx-domain-chip" data-domain={groupDomain}>{t(stagedDomainLabel(groupDomain))}</span>
            <span className="dx-domain-chip num">{queue.length} {t("items")}</span>
          </>
        }
        onClose={onClose}
        foot={
          <>
            <div className="crm-drawer-actions">
              <button
                type="button"
                className="btn btn-sm btn-primary"
                data-batch-apply
                disabled={batchDisabled || selectedPending.length === 0 || undefined}
                aria-busy={(batchRunning && batchProgress?.verb === "approve") || undefined}
                title={block !== null ? t(READ_ONLY_COPY) : undefined}
                onClick={(e) => void runGroupBatch("approve", e.detail)}
              >
                {batchRunning && batchProgress?.verb === "approve"
                  ? t("Applying {done} of {total}…")
                      .replace("{done}", String(batchProgress.done))
                      .replace("{total}", String(batchProgress.total))
                  : t("Apply {n} selected").replace("{n}", String(selectedPending.length))}
              </button>
              <button
                type="button"
                className="btn btn-sm"
                data-batch-decline
                disabled={batchDisabled || selectedPending.length === 0 || undefined}
                aria-busy={(batchRunning && batchProgress?.verb === "deny") || undefined}
                title={block !== null ? t(READ_ONLY_COPY) : undefined}
                onClick={(e) => void runGroupBatch("deny", e.detail)}
              >
                {batchRunning && batchProgress?.verb === "deny"
                  ? t("Declining {done} of {total}…")
                      .replace("{done}", String(batchProgress.done))
                      .replace("{total}", String(batchProgress.total))
                  : t("Decline {n} selected").replace("{n}", String(selectedPending.length))}
              </button>
              <button type="button" className="btn btn-sm btn-ghost" disabled={batchRunning || undefined} onClick={onClose}>
                {t("Close")}
              </button>
            </div>
            <span className="crm-drawer-note num" aria-live="polite">
              {selectedPending.length} / {pendingReadyRows.length} {t("selected")}
            </span>
          </>
        }
      >
        <div className="dx-group-surface" data-batch-overview>
          <div className="dx-view-seg" role="group" aria-label={t("Review mode")}>
            <button
              type="button"
              className="dx-view-btn"
              data-batch-view="overview"
              aria-pressed="true"
              onClick={() => setBatchView("overview")}
            >
              {t("Group summary")}
            </button>
            <button
              type="button"
              className="dx-view-btn"
              data-batch-view="single"
              aria-pressed="false"
              disabled={batchRunning || undefined}
              onClick={() => setBatchView("single")}
            >
              {t("Step 1-by-1")}
            </button>
          </div>

          {block !== null && (
            <p className="issue-peek-note warn m-0" role="status">
              {t(READ_ONLY_COPY)}
            </p>
          )}

          {batchProgress && (
            <div
              className={`dx-batch-run-prog${batchProgress.stoppedReason ? " is-stopped" : ""}`}
              role={batchProgress.stoppedReason ? "alert" : "status"}
              data-batch-progress
            >
              <div className="dx-batch-run-meta">
                <span>
                  {batchProgress.stoppedReason
                    ? batchProgress.stoppedReason
                    : batchRunning
                      ? t("{verb} {done} of {total}…")
                          .replace("{verb}", batchProgress.verb === "approve" ? t("Applying") : t("Declining"))
                          .replace("{done}", String(batchProgress.done))
                          .replace("{total}", String(batchProgress.total))
                      : t("Completed {done} of {total}.")
                          .replace("{done}", String(batchProgress.done))
                          .replace("{total}", String(batchProgress.total))}
                </span>
                <span className="num">{batchProgress.done}/{batchProgress.total}</span>
              </div>
              <div className="dx-batch-run-track" aria-hidden="true">
                <div
                  className="dx-batch-run-fill"
                  style={{ width: `${Math.round((batchProgress.done / Math.max(1, batchProgress.total)) * 100)}%` }}
                />
              </div>
            </div>
          )}

          <section className="dx-group-sec" data-batch-ready aria-label={t("Ready to apply")}>
            <header className="dx-group-head">
              <h4>{t("Ready to apply")} ({readyRows.length})</h4>
              {pendingReadyRows.length > 0 && !batchDisabled && (
                <button
                  type="button"
                  className="dx-group-selall"
                  data-batch-toggle-all
                  onClick={allSelected ? clearAllReady : selectAllReady}
                >
                  {allSelected ? t("Clear") : t("Select all")}
                </button>
              )}
            </header>
            {readyRows.length === 0 ? (
              <p className="dx-group-empty">
                {t("No requests in this group qualify for bulk apply. Review each item below individually.")}
              </p>
            ) : (
              <ul className="dx-group-list">
                {readyRows.map((item) => {
                  const outcome = batchOutcomes[item.id];
                  const isPending = item.write?.status === "pending" && outcome === undefined;
                  const checked = isPending && !deselectedIds.has(item.id);
                  const title = rowTitle(item.write, item.id);
                  const summary = item.write ? summarizeWriteDelta(item.write, t) : "";
                  return (
                    <li
                      key={item.id}
                      className={`dx-group-row${outcome?.status === "decided" ? " is-done" : outcome && outcome.status !== "running" ? " is-warn" : ""}`}
                      data-batch-row={item.id}
                    >
                      <label className="dx-group-checkwrap">
                        <input
                          type="checkbox"
                          className="dx-group-check"
                          checked={checked}
                          disabled={batchDisabled || !isPending}
                          onChange={() => toggleGroupItem(item.id)}
                          aria-label={title}
                        />
                        <span className="dx-group-copy">
                          <span className="dx-group-title">{title}</span>
                          {summary && <span className="dx-group-delta">{summary}</span>}
                        </span>
                      </label>
                      <div className="dx-group-row-end">
                        {outcome && (
                          <span className="dx-group-outcome" data-outcome={outcome.status}>
                            {outcomeLabel(outcome.status, outcome.verb)}
                          </span>
                        )}
                        <button
                          type="button"
                          className="dx-group-inspect"
                          data-batch-inspect={item.id}
                          disabled={batchRunning || undefined}
                          onClick={() => jumpToItem(item.index)}
                        >
                          {t("Inspect")} ›
                        </button>
                      </div>
                    </li>
                  );
                })}
              </ul>
            )}
          </section>

          {guardRows.length > 0 && (
            <section className="dx-group-sec" data-batch-locked aria-label={t("Requires individual review")}>
              <header className="dx-group-head">
                <h4>{t("Requires individual review")} ({guardRows.length})</h4>
              </header>
              <ul className="dx-group-list">
                {guardRows.map((item) => {
                  const title = rowTitle(item.write, item.id);
                  return (
                    <li key={item.id} className="dx-group-row dx-guard-card" data-batch-guard={item.id}>
                      <div className="dx-group-copy">
                        <span className="dx-group-title">{title}</span>
                        <span className="dx-guard-reason">{t(item.reason)}</span>
                      </div>
                      <button
                        type="button"
                        className="btn btn-sm dx-guard-btn"
                        data-batch-review-item={item.id}
                        disabled={batchRunning || undefined}
                        onClick={() => jumpToItem(item.index)}
                      >
                        {t("Review")} ›
                      </button>
                    </li>
                  );
                })}
              </ul>
            </section>
          )}
        </div>
      </DrawerShell>
    );
  }
  if (write === null) {
    const toldElsewhere = attempt?.phase === "elsewhere";
    // Gone from the list: nothing to approve here.
    return (
      <DrawerShell
        kind="staged"
        modal
        trapFocus
        scrim="board"
        size="md"
        label={label}
        title={lost || toldElsewhere ? label : t("Receipt unavailable")}
        foot={
          <div className="crm-drawer-actions">
            {!lost && !toldElsewhere && <CheckActionStatus key={id} onCheck={check} />}
            <button type="button" className={`btn btn-sm${lost || toldElsewhere ? " btn-primary" : ""}`} onClick={lost ? onClose : advance}>
              {lost ? t("Close") : t("Continue")}
            </button>
          </div>
        }
        onClose={onClose}
      >
        <p className="issue-peek-note warn m-0" role="alert">
          {lost
            ? t("Only the workspace owner can decide this request.")
            : toldElsewhere
              ? t("Already decided elsewhere.")
              : t("The latest list does not include this request. Its outcome is still unknown.")}
        </p>
      </DrawerShell>
    );
  }

  // AOS-779: grouped ActionBatch drawer with sample preview, progress bar, and Retry Failed Only.
  if (write.kind === "action_batch" && write.batch) {
    const gone = elsewhere || attempt?.phase === "elsewhere";
    return (
      <ActionBatchDrawer
        write={write}
        conversation={store.conversation}
        attempt={attempt}
        notice={notice}
        busy={busy !== undefined}
        lost={lost}
        uncertain={uncertain}
        elsewhere={gone}
        block={block}
        at={at}
        inPane={batchInPane}
        total={n}
        onApprove={(clicks) => {
          if (clicks <= 1 && Date.now() >= armedAt.current && write.id === idRef.current) {
            void run(() => store.decide(write.id, "approve"));
          }
        }}
        onDeny={(reason, clicks) => {
          if (clicks <= 1 && Date.now() >= armedAt.current && write.id === idRef.current) {
            void run(() => store.decide(write.id, "deny", reason));
          }
        }}
        onRetryFailed={(clicks) => {
          if (clicks <= 1 && Date.now() >= armedAt.current && write.id === idRef.current) {
            void run(() => store.retryBatchFailed(write.id));
          }
        }}
        onRefresh={() => {
          void store.reloadDecisions();
        }}
        onCheck={check}
        onContinue={advance}
        onSkip={skip}
        onClose={onClose}
      />
    );
  }

  // AOS-711: a member's request for an owner-only report has its own drawer and its own routes.
  if (write.share) {
    const gone = elsewhere || attempt?.phase === "elsewhere";
    const open = (clicks: number) => clicks <= 1 && !arming && Date.now() >= armedAt.current && block === null && pending && busy === undefined && !lost && !uncertain && !gone;
    return (
      <ShareRequestDrawer
        write={write}
        attempt={attempt}
        busy={busy !== undefined}
        lost={lost}
        uncertain={uncertain}
        elsewhere={gone}
        block={block}
        at={at}
        total={n}
        onShare={(clicks) => { if (open(clicks)) void run(() => store.decideShare(write.id, "share")); }}
        onDecline={(note, clicks) => { if (open(clicks)) void run(() => store.decideShare(write.id, "decline", note)); }}
        onCheck={check}
        onContinue={advance}
        onSkip={skip}
        onClose={onClose}
      />
    );
  }

  // AOS-816: project & wiki access requests use AccessRequestDrawer + /api/access-requests/:id/{approve,decline}.
  if (write.access) {
    const gone = elsewhere || attempt?.phase === "elsewhere";
    const open = (clicks: number) => clicks <= 1 && !arming && Date.now() >= armedAt.current && block === null && pending && busy === undefined && !lost && !uncertain && !gone;
    return (
      <AccessRequestDrawer
        write={write}
        attempt={attempt}
        busy={busy !== undefined}
        lost={lost}
        uncertain={uncertain}
        elsewhere={gone}
        block={block}
        at={at}
        total={n}
        onApprove={(scope, duration, clicks) => {
          if (open(clicks)) void run(() => store.decideAccess(write.id, "approve", { scope, duration }));
        }}
        onDecline={(note, clicks) => {
          if (open(clicks)) void run(() => store.decideAccess(write.id, "decline", { note }));
        }}
        onCheck={check}
        onContinue={advance}
        onSkip={skip}
        onClose={onClose}
      />
    );
  }

  const state = lost ? (
    <p className="issue-peek-note err m-0" role="alert">
      {t("Only the workspace owner can decide this request.")}
    </p>
  ) : providerUncertain ? (
    <p className="issue-peek-note warn m-0" role="status">
      {receipt?.decision && <>{t(receipt.decision)} · </>}
      {t("Tool execution unconfirmed")} · {t("The provider may have acted.")}
    </p>
  ) : elsewhere || attempt?.phase === "elsewhere" ? (
    <p className="issue-peek-note warn m-0" role="alert">
      {t("This was already decided elsewhere. The list has been refreshed.")}
    </p>
  ) : uncertain ? (
    <p className="issue-peek-note warn m-0" role="alert">
      {t("We could not confirm the result. It may already have gone through, so do not approve again; check first.")}
      {legacyExternal && <> {t("External decisions require a newer board API.")} {t("For a request staged before the upgrade, check its original outcome before starting a fresh request.")}</>}
    </p>
  ) : legacyExternal && !legacyReview ? (
    <p className="issue-peek-note warn m-0" role="status">
      {t("External decisions require a newer board API.")}
      {" "}{t("For a request staged before the upgrade, check its original outcome before starting a fresh request.")}
    </p>
  ) : block !== null && !legacyReview ? (
    <p className="issue-peek-note warn m-0" role="status">
      {t(READ_ONLY_COPY)}
    </p>
  ) : null;

  const via = write.source ? t("from an incoming delivery")
    : write.origin === null ? t(store.conversation === null ? "in Home" : "in this conversation")
    : t("via {via}").replace("{via}", write.origin.via.toLowerCase() === "cli" ? "CLI" : write.origin.via);
  const link = safeLink(write.recordLink);
  const homeMcp = home ? write.customMcp : null;
  const activity = homeMcp?.activity;
  if (write.customMcp?.activity?.priceReview !== undefined && !legacyReview) {
    return <PriceReviewDrawer key={id} write={write} store={store} decisions={decisions}
      blocked={block !== null || lost || legacyExternal} busy={busy !== undefined}
      uncertain={uncertain} arming={arming} onDecide={act} onCheck={check} onClose={onClose} />;
  }
  const where = [homeMcp?.connectionName ?? write.app, write.target?.label].filter((p): p is string => !!p).join(" · ");
  const domain = stagedDomain(write);
  const off = block !== null || busy !== undefined || lost || uncertain || legacyExternal || !pending;
  // A read pauses submissions, not editing the note or standing approval scope.
  const decisionOff = off || approvalRefresh !== "idle";
  const homeTool = home && (write.kind === "connected_effect" || write.kind === "custom_mcp_effect");
  const previewTitle = write.customMcp?.preview?.title ?? write.connected?.preview?.title;
  const spin = (verb: Verb) => busy?.phase === "busy" && busy.verb === verb && attempt?.phase === "busy";
  const approvalPanel = (
    <ApprovalsTab
      key={write.id}
      write={write}
      notice={notice}
      state={state}
      pending={pending}
      notStarted={busy === undefined && !lost && !uncertain && !legacyExternal}
      off={off}
      decisionOff={decisionOff}
      denyOpen={denyOpen}
      onToggleDenyOpen={toggleDenyOpen}
      denyReason={denyReason}
      onDenyReasonChange={setDenyReason}
      alwaysOpen={alwaysOpen}
      alwaysTtl={alwaysTtl}
      onAlwaysTtlChange={setAlwaysTtl}
      onConfirmAlways={confirmAlways}
      onCancelAlways={() => setAlwaysOpen(false)}
      homeTool={homeTool}
      legacyReview={legacyReview}
      t={t}
    />
  );

  const queuePill = n > 1 ? <span className="dx-domain-chip num">{t("{n} of {m}").replace("{n}", String(at + 1)).replace("{m}", String(n))}</span> : null;

  return (
    <DrawerShell
      kind="staged"
      modal
      trapFocus
      scrim="board"
      size="md"
      preventClose={busy !== undefined}
      label={label}
      title={<B>{activity ? mcpActivityTitle(activity, t) : homeTool ? visible(previewTitle ?? write.customMcp?.tool ?? write.connected?.slug ?? write.title) : titleOf(write, t)}</B>}
      subtitle={
        <>
          <B>{where}</B>
          {write.target?.id ? <span className="dx-id">{where ? " · " : ""}<B>{write.target.id}</B></span> : null}
          {link && (
            <>
              {" · "}
              <a className="lnk" href={link}>
                {t("Open record")} ↗
              </a>
            </>
          )}
          <div className="dx-asked">
            {t("Asked by")}{" "}
            <B>{askedBy(write, t) ?? t("the assistant")}</B>
            , <B>{via}</B> · {ageText(write.createdAt, t)}
          </div>
        </>
      }
      pills={homeMcp || legacyReview ? (
        <>
          {pending && !uncertain && !legacyExternal && !lost && <span className="s-status-pill" data-tone="warn">{t("Awaiting approval")}</span>}
          {legacyReview && <span className="s-status-pill" data-tone="warn">{t("Outcome unconfirmed")}</span>}
          {activity?.impact && <span className="dx-domain-chip">{t(activity.impact)}</span>}
          {!legacyReview && queuePill}
        </>
      ) : (
        <>
          <span className="dx-domain-chip" data-domain={domain}>{t(stagedDomainLabel(domain))}</span>
          {queuePill}
        </>
      )}
      tab={tab}
      onTab={(next) => setTab(next as DetailTabId)}
      tabs={homeMcp ? undefined : [
        {
          id: "approvals",
          label: t("Approvals"),
          panel: (
            <>
              {canShowGroupOverview && initialView === "overview" && (
                <div className="dx-view-seg dx-view-seg-inline" role="group" aria-label={t("Review mode")}>
                  <button
                    type="button"
                    className="dx-view-btn"
                    data-batch-view="overview"
                    aria-pressed="false"
                    disabled={busy !== undefined || undefined}
                    onClick={() => setBatchView("overview")}
                  >
                    {t("Group summary")}
                  </button>
                  <button
                    type="button"
                    className="dx-view-btn"
                    data-batch-view="single"
                    aria-pressed="true"
                    onClick={() => setBatchView("single")}
                  >
                    {t("Step 1-by-1")}
                  </button>
                </div>
              )}
              {write.kind === "reminder_propose" && reminder && (
                <section className="dx-sec rtn-drawer-form" aria-label={t("Review reminder")}>
                  <h4 className="rv-h">{t("Review reminder")}</h4>
                  <div className="rtn-field">
                    <label htmlFor="reminder-text">{t("Reminder text")}</label>
                    <textarea id="reminder-text" className="rtn-input" maxLength={2000} value={reminder.text} disabled={off} onChange={(e) => editReminder({ ...reminder, text: e.target.value })} />
                  </div>
                  {"when" in reminder ? (
                    <>
                      <p className="text-label">{ticketReminderCondition(reminder.when, t)}</p>
                      <p className="text-label">{t("Once")}</p>
                      {reminder.already_at_target && <p className="text-label">{t("Already at this status. The reminder waits for the next change into it.")}</p>}
                    </>
                  ) : (<>
                  <div className="rtn-field">
                    <label htmlFor="reminder-zone">{t("Timezone (IANA)")}</label>
                    <input id="reminder-zone" className="rtn-input" value={reminder.timezone} disabled={off} onChange={(e) => editReminder({ ...reminder, timezone: e.target.value })} />
                  </div>
                  {"at" in reminder ? (
                    <div className="rtn-field">
                      <label htmlFor="reminder-at">{t("Date and time with offset")}</label>
                      <input id="reminder-at" className="rtn-input" value={reminder.at} disabled={off} onChange={(e) => editReminder({ ...reminder, at: e.target.value })} aria-describedby="reminder-at-hint" />
                      <small id="reminder-at-hint">{t("Use ISO local time with an explicit offset, for example 2030-02-01T09:00+08:00.")}</small>
                    </div>
                  ) : (
                    <>
                      <div className="rtn-field">
                        <label htmlFor="reminder-day">{t("Every week on")}</label>
                        <select id="reminder-day" className="rtn-input" value={reminder.weekday} disabled={off} onChange={(e) => editReminder({ ...reminder, weekday: Number(e.target.value) })}>
                          {["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"].map((day, i) => <option key={day} value={i}>{t(day)}</option>)}
                        </select>
                      </div>
                      <div className="rtn-field">
                        <label htmlFor="reminder-time">{t("Time")}</label>
                        <input id="reminder-time" type="time" className="rtn-input" value={`${String(reminder.hour).padStart(2, "0")}:${String(reminder.minute).padStart(2, "0")}`} disabled={off} onChange={(e) => {
                          const match = /^(\d\d):(\d\d)$/.exec(e.target.value);
                          if (match) editReminder({ ...reminder, hour: Number(match[1]), minute: Number(match[2]) });
                        }} />
                      </div>
                    </>
                  )}
                  </>)}
                  <p className="text-label">
                    {t("Delivers to this private chat.")}
                  </p>
                  {pending && !("when" in reminder) && (
                    <p className="text-label" role="status">
                      {reminderDue === null
                        ? t("Enter a valid future schedule to preview the next occurrence.")
                        : <>{t("Next occurrence:")} {fmtInZone(reminderDue, reminder.timezone)} ({reminder.timezone})</>}
                    </p>
                  )}
                  {reminderError && <p className="text-label text-fail" role="alert">{t("when" in reminder ? "Enter reminder text." : "Enter reminder text and a valid IANA timezone. A one-time reminder must be in the future and its offset must match that timezone.")}</p>}
                  {!reminderError && attempt?.phase === "refused" && (
                    <p className="text-label text-fail" role="alert">{t(attempt.message)}</p>
                  )}
                </section>
              )}
              {approvalPanel}
            </>
          ),
        },
        {
          id: "overview",
          label: t("Overview"),
          panel: <OverviewTab write={write} domain={domain} via={via} t={t} />,
        },
        {
          id: "evidence",
          label: t("Evidence"),
          panel: <EvidenceTab key={write.id} write={write} t={t} onClose={onClose} />,
        },
        {
          id: "audit",
          label: t("Audit"),
          panel: <AuditTab key={write.id} write={write} t={t} />,
        },
      ]}
      foot={
        <>
          {showApprovalRefresh && (
            <p className={`issue-peek-note ${approvalRefresh === "failed" ? "warn" : ""} m-0`} role="status">
              {t(approvalRefresh === "refreshing" ? "Refreshing request…" : "Could not refresh this request. No decision was sent.")}
            </p>
          )}
          <div className="crm-drawer-actions">
            {legacyReview ? null : !providerUncertain && (elsewhere || attempt?.phase === "elsewhere") ? (
              <button type="button" className="btn btn-sm btn-primary" onClick={advance}>
                {t("Continue")}
              </button>
            ) : uncertain ? (
              <CheckActionStatus key={id} onCheck={check} />
            ) : legacyExternal ? null : (
              <>
                <button
                  ref={approveButton}
                  type="button"
                  className="btn btn-sm btn-primary"
                  aria-disabled={decisionOff || arming || !approvable(write) || (write.kind === "reminder_propose" && (!reminder || (!("when" in reminder) && reminderDue === null))) || undefined}
                  data-arming={arming || undefined}
                  aria-busy={spin("approve") || undefined}
                  title={block !== null ? t(READ_ONLY_COPY) : !approvable(write) ? t("This request cannot be reviewed, so it cannot be approved.") : undefined}
                  onClick={(e) => act("approve", write.id, e.detail)}
                >
                  {spin("approve") ? (
                    <>
                      <span className="btn-spin" aria-hidden="true" />
                      {t("Approving…")}
                    </>
                  ) : arming ? (
                    t("Arming…")
                  ) : (
                    t(
                      knowledgeConflictChange(write) !== null
                        ? "Keep New (Approve)"
                        : homeTool
                          ? activity?.approveLabel ?? "Allow once"
                          : "Approve",
                    )
                  )}
                </button>
                {showApprovalRefresh && approvalRefresh === "failed" && (
                  <CheckActionStatus purpose="request" onCheck={() => store.reloadDecisions()} returnFocusTo={approveButton} />
                )}
                {activity?.priceReview === undefined && write.canAlwaysGrant && write.grantSuggestion && (
                  <button
                    type="button"
                    className="btn btn-sm"
                    data-always-grant
                    aria-expanded={alwaysOpen}
                    aria-disabled={decisionOff || arming || !approvable(write) || undefined}
                    onClick={() => {
                      if (!decisionOff && !arming && approvable(write)) setAlwaysOpen((prev) => !prev);
                    }}
                  >
                    {t("Always…")}
                  </button>
                )}
                <button
                  type="button"
                  className="btn btn-sm"
                  aria-disabled={decisionOff || arming || undefined}
                  data-arming={arming || undefined}
                  aria-busy={spin("deny") || undefined}
                  title={block !== null ? t(READ_ONLY_COPY) : undefined}
                  onClick={(e) => act("deny", write.id, e.detail)}
                >
                  {spin("deny") ? (
                    <>
                      <span className="btn-spin" aria-hidden="true" />
                      {t("Denying…")}
                    </>
                  ) : (
                    t(
                      knowledgeConflictChange(write) !== null
                        ? "Keep Old (Deny)"
                        : homeTool
                          ? activity?.priceReview !== undefined ? "Reject" : "Don’t allow"
                          : "Deny",
                    )
                  )}
                </button>
              </>
            )}
            <button type="button" className="btn btn-sm btn-ghost" aria-disabled={busy !== undefined || undefined} onClick={legacyReview ? onClose : skip}>
              {t(legacyReview ? "Close" : homeMcp ? "Decide later" : "Not now")}
            </button>
          </div>
          {!legacyReview && (
            <span className="crm-drawer-note" aria-live="polite">
              {t("{n} of {m}").replace("{n}", String(at + 1)).replace("{m}", String(n))}
            </span>
          )}
        </>
      }
      onClose={onClose}
    >
      {homeMcp ? (
        <>
          {canShowGroupOverview && initialView === "overview" && (
            <div className="dx-view-seg dx-view-seg-inline" role="group" aria-label={t("Review mode")}>
              <button
                type="button"
                className="dx-view-btn"
                data-batch-view="overview"
                aria-pressed="false"
                disabled={busy !== undefined || undefined}
                onClick={() => setBatchView("overview")}
              >
                {t("Group summary")}
              </button>
              <button
                type="button"
                className="dx-view-btn"
                data-batch-view="single"
                aria-pressed="true"
                onClick={() => setBatchView("single")}
              >
                {t("Step 1-by-1")}
              </button>
            </div>
          )}
          {approvalPanel}
        </>
      ) : null}
    </DrawerShell>
  );
}
