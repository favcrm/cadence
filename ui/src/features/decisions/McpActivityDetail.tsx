import { mcpFieldValue, type McpActivity } from "./mcpActivity";
import { auditTime, isolate, visible, type StagedWrite } from "./stagedWrite";

type Say = (english: string) => string;

const priceLabels = { RETAIL: "Retail", BRONZE: "Bronze", SILVER: "Silver", GOLD: "Gold" };

export function PriceComparison({ activity, pending, applied = false, t }: { activity: McpActivity; pending: boolean; applied?: boolean; t: Say }) {
  const review = activity.priceReview;
  if (review === undefined) return null;
  if (!review) return <p className="issue-peek-note warn" role="alert">{t("Incomplete price review. Ask Atlas for a new preview.")}</p>;
  const label = t("Price changes (HKD)");
  return (
      <div className="dx-price-review" role="region" aria-label={label} tabIndex={0}>
        <table>
          <caption>{label}</caption>
          <thead><tr><th scope="col">{t("SKU")}</th><th scope="col">{t("Price")}</th><th scope="col">{t(pending ? "Current price" : "Before")}</th><th scope="col">{t(applied ? "After" : "Proposed price")}</th></tr></thead>
          <tbody>
            {review.changes.map(([sku, tier, before, after]) => (
              <tr key={`${sku}:${tier}`}>
                <th scope="row"><bdi>{isolate(visible(sku))}</bdi></th>
                <td>{t(priceLabels[tier])}</td>
                <td>{before === null ? t("Unset") : (before / 100).toFixed(2)}</td>
                <td><strong>{after === null ? t("Unset") : (after / 100).toFixed(2)}</strong></td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
  );
}

export function McpActivityFields({ activity, t }: { activity?: McpActivity; t: Say }) {
  if (!activity?.fields.length) return null;
  return (
    <section aria-label={t("Request details")}>
      <h4 className="rv-h">{t("Request details")}</h4>
      <dl className="dx-kv-card dx-tool-fields">
        {activity.fields.map((field) => (
          <div key={field.label}>
            <dt>{t(field.label)}</dt>
            <dd><bdi>{isolate(mcpFieldValue(field, t))}</bdi></dd>
          </div>
        ))}
      </dl>
    </section>
  );
}

export function McpActivityAudit({ write, mcp, t }: { write: StagedWrite; mcp: NonNullable<StagedWrite["customMcp"]>; t: Say }) {
  const operation = mcp.activity?.operation ?? mcp.tool;
  return (
    <>
      <dl className="dx-kv-card">
        <div className="dx-kv-line"><dt>{t("Request ID")}</dt><dd><bdi>{isolate(write.id)}</bdi></dd></div>
        {mcp.activity?.priceReview?.receipt && <div className="dx-kv-line"><dt>{t("Operation ID")}</dt><dd><bdi>{isolate(mcp.activity.priceReview.receipt.operationId)}</bdi></dd></div>}
        <div className="dx-kv-line"><dt>{t("Destination")}</dt><dd><bdi>{isolate(mcp.endpointHost)}</bdi></dd></div>
        <div className="dx-kv-line"><dt>{t("Operation")}</dt><dd><bdi>{isolate(operation)}</bdi></dd></div>
        {operation !== mcp.tool && <div className="dx-kv-line"><dt>{t("Called through")}</dt><dd><bdi>{isolate(mcp.tool)}</bdi></dd></div>}
        <div className="dx-kv-line"><dt>{t("Snapshot revision")}</dt><dd>{mcp.snapshotRevision}</dd></div>
        <div className="dx-kv-line"><dt>{t("Authority")}</dt><dd>{t("Workspace owner only")}</dd></div>
        <div className="dx-kv-line"><dt>{t("Staged")}</dt><dd>{auditTime(write.createdAt, t)}</dd></div>
        {write.decidedAt !== null && <div className="dx-kv-line"><dt>{t("Decided")}</dt><dd>{auditTime(write.decidedAt, t)}</dd></div>}
      </dl>
      <pre className="rv-tech dx-raw" tabIndex={0}>
        {write.result?.code ? `${t("code")}: ${isolate(write.result.code)}\n\n` : ""}
        <bdi>{isolate(write.raw)}</bdi>
      </pre>
    </>
  );
}
