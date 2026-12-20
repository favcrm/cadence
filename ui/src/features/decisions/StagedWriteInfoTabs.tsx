import { useState } from "react";
import {
  askedBy,
  auditTime,
  externalToolReceipt,
  failureReason,
  isExternalToolDecision,
  isUncertain,
  outcomeOf,
  reasonText,
  stagedDomainLabel,
  type StagedDomain,
  type StagedWrite,
} from "./stagedWrite";
import { withPrivateOperation } from "../../lib/privateSession";
import { sessionHeaders } from "../../lib/sessionKey";
import { openIncomingDelivery } from "../canvas/canvasStore";
import { parseIncomingDeliveryRead } from "../canvas/incomingDelivery";
import { B, fill, type Say } from "./stagedWriteDetailHelpers";

export const toolReceipt = (write: StagedWrite | null | undefined) =>
  write && isExternalToolDecision(write) ? externalToolReceipt(write) : null;

export function OverviewTab({ write, domain, via, t }: { write: StagedWrite; domain: StagedDomain; via: string; t: Say }) {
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

export function EvidenceTab({ write, t, onClose }: { write: StagedWrite; t: Say; onClose: () => void }) {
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

export function AuditTab({ write, t }: { write: StagedWrite; t: Say }) {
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
