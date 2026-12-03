import { mcpFieldValue, type McpActivity } from "./mcpActivity";
import { auditTime, isolate, type StagedWrite } from "./stagedWrite";

type Say = (english: string) => string;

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
