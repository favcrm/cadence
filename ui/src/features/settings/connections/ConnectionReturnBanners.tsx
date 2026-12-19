import type {
  Connection,
  ConnectionProvider,
  CustomMcpConnectionSummary,
} from "../../../lib/types";
import { useTranslate } from "../../../lib/locale";
import Button from "../../../ui/Button";
import Link from "../../../ui/Link";
import {
  connectedBannerText,
  hostedAccount,
  type HostedReturn,
  providerServiceLabel,
  serviceLabel,
  visibilityBadge,
} from "../connectionsView";
import {
  customMcpAuthLabel,
  customMcpStatusView,
  type CustomMcpReturn,
} from "../customMcpView";
import { connectionAddProviderHref } from "./shared";

export function CustomMcpReturnBanner({
  returned,
  connection,
  onDismiss,
}: {
  returned: CustomMcpReturn;
  connection: CustomMcpConnectionSummary | null;
  onDismiss: () => void;
}) {
  const t = useTranslate();
  const ok = returned.outcome === "connected";
  const label = connection?.name ?? t("Custom MCP server");
  const text = ok
    ? connection
      ? (connection.tools_summary.total === 1
          ? t("{label} connected · 1 pinned tool ready for review.")
          : t("{label} connected · {count} pinned tools ready for review.")
        )
          .replace("{label}", () => label)
          .replace("{count}", String(connection.tools_summary.total))
      : t("{label} sign-in finished — check your Custom MCP servers below.").replace("{label}", () => label)
    : returned.outcome === "cancelled"
      ? t("Custom MCP OAuth sign-in was cancelled. Nothing was changed.")
      : t("Couldn't complete Custom MCP OAuth sign-in. Nothing was changed.");
  return (
    <div
      className="card px-3 py-2 mb-3 flex flex-wrap items-center gap-2 min-w-0"
      role={ok ? "status" : "alert"}
      data-state={ok ? "hosted-connected" : "hosted-failed"}
    >
      <span className={`text-label break-words min-w-0 flex-1 ${ok ? "text-ok" : "text-fail"}`}>
        {text}
      </span>
      <Button size="sm" variant="ghost" onClick={onDismiss}>{t("Dismiss")}</Button>
    </div>
  );
}

export function CustomMcpServerList({
  rows,
  highlightId,
  readOnly,
  onOpen,
}: {
  rows: CustomMcpConnectionSummary[];
  highlightId: string | null;
  readOnly: boolean;
  onOpen: (row: CustomMcpConnectionSummary) => void;
}) {
  const t = useTranslate();
  return (
    <div className="space-y-1.5 min-w-0" data-connections-group="custom-mcp">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="slabel">
          {readOnly ? t("Shared Custom MCP servers (read-only)") : t("Custom MCP servers")}
        </h2>
      </div>
      <ul className="settings-rows" aria-label={t("Custom MCP servers")}>
        {rows.map((row) => {
          const status = customMcpStatusView(row);
          const statusClass =
            status.tone === "ok"
              ? "custmcp-chip-ok"
              : status.tone === "warn"
                ? "custmcp-chip-warn"
                : status.tone === "fail"
                  ? "custmcp-chip-fail"
                  : "bg-ink-800 text-ink-400";
          const toolCountLabel =
            row.tools_summary.total === 1
              ? t("{n} tool").replace("{n}", "1")
              : t("{n} tools").replace("{n}", String(row.tools_summary.total));
          return (
            <li key={row.id}>
              <button
                type="button"
                className="settings-row"
                data-record-id={row.id}
                data-new={row.id === highlightId ? "true" : undefined}
                onClick={() => onOpen(row)}
              >
                <span className="settings-row-text">
                  <b>{row.name}</b>
                  <small className="num">
                    {row.endpoint_host} · {t(customMcpAuthLabel(row.auth_kind))} · {toolCountLabel}
                  </small>
                </span>
                <span className="conn-row-chips">
                  <span className="chip bg-ink-800 text-ink-300">
                    {t(visibilityBadge({ visibility: row.visibility }))}
                  </span>
                  <span className={`chip ${statusClass}`}>{t(status.label)}</span>
                </span>
              </button>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

/** CAD-2428: the return from a hosted connect — what happened, in the owner's words. */
export function HostedReturnBanner({
  returned,
  row,
  provider,
  onDismiss,
}: {
  returned: HostedReturn;
  row: Connection | null;
  provider: ConnectionProvider | null;
  onDismiss: () => void;
}) {
  const t = useTranslate();
  const label =
    (row ? hostedAccount(row)?.label : null) ??
    (provider ? providerServiceLabel(provider) : serviceLabel(returned.toolkit));
  const ok = returned.outcome === "connected";
  return (
    <div
      className="card px-3 py-2 mb-3 flex flex-wrap items-center gap-2 min-w-0"
      role={ok ? "status" : "alert"}
      data-state={ok ? "hosted-connected" : "hosted-failed"}
    >
      <span className={`text-label break-words min-w-0 flex-1 ${ok ? "text-ok" : "text-fail"}`}>
        {ok
          ? connectedBannerText(label, row, t)
          : t("Couldn't connect {label}. Nothing was changed.").replace("{label}", () => label)}
      </span>
      {!ok && (
        <Link href={connectionAddProviderHref(returned.toolkit)} className="settings-quiet">
          {t("Retry")}
        </Link>
      )}
      <Button size="sm" variant="ghost" onClick={onDismiss}>{t("Dismiss")}</Button>
    </div>
  );
}
