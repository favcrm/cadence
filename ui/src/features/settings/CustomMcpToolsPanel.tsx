import type { Dispatch, ReactNode, SetStateAction } from "react";
import { useTranslate } from "../../lib/locale";
import type {
  CustomMcpConnectionSummary,
  CustomMcpToolMode,
  CustomMcpToolPin,
} from "../../lib/types";
import Button from "../../ui/Button";
import { IconRefresh, IconWarning } from "../../ui/icons";
import {
  customMcpCheckedText,
  customMcpCheckOutcomeView,
  customMcpPendingAnnotationRisk,
  customMcpPendingChangeLabel,
  customMcpSyncedText,
  customMcpToolModeLabel,
  isToolDestructiveHint,
  isToolReadOnlyHint,
  schemaParamSummary,
} from "./customMcpView";
import { MetaRow, statusChipClass } from "./customMcpDrawerPrimitives";

export function CustomMcpToolsPanel({
  connection,
  canEdit,
  isOAuth,
  isStandingCatalog,
  hasDrift,
  tools,
  modeDraft,
  setModeDraft,
  toolsDirty,
  detailsLoading,
  detailsError,
  needsDetails,
  busyAction,
  okBanner,
  disconnectControl,
  onAllowCatalogReads,
  onSyncTools,
  onReconnectOAuth,
  onOpenAuthTab,
  onAcceptDrift,
  onAcceptToolDrift,
  onSaveToolModes,
}: {
  connection: CustomMcpConnectionSummary;
  canEdit: boolean;
  isOAuth: boolean;
  isStandingCatalog: boolean;
  hasDrift: boolean;
  tools: CustomMcpToolPin[];
  modeDraft: Record<string, CustomMcpToolMode>;
  setModeDraft: Dispatch<SetStateAction<Record<string, CustomMcpToolMode>>>;
  toolsDirty: boolean;
  detailsLoading: boolean;
  detailsError: string | null;
  needsDetails: boolean;
  busyAction: string | null;
  okBanner: ReactNode;
  disconnectControl: ReactNode;
  onAllowCatalogReads: () => void;
  onSyncTools: () => void;
  onReconnectOAuth: () => void;
  onOpenAuthTab: () => void;
  onAcceptDrift: () => void;
  onAcceptToolDrift: (pin: CustomMcpToolPin) => void;
  onSaveToolModes: () => void;
}) {
  const t = useTranslate();
  const checkOutcome = customMcpCheckOutcomeView(connection.last_check_outcome);

  return (
    <div className="space-y-3 min-w-0">
      {okBanner}
      {isStandingCatalog && (
        <div className="rounded border border-ink-700 bg-ink-850 px-3 py-2 space-y-2">
          <p className="text-label font-medium text-ink-100">{t(connection.standing_read_access === "allowed" ? "Connected · Read access" : "Read access")}</p>
          <p className="text-micro text-ink-300">{t(connection.standing_read_access === "allowed"
            ? "Atlas can read in your chats. Other people, agents and scheduled runs cannot use this access."
            : "Atlas can use this read access only in your chats.")}</p>
          {canEdit && connection.connected_by_you && connection.standing_read_access === "confirm" && (
            <>
              <p className="text-micro text-ink-300">{t("Use your existing sign-in and make this connection personal. Atlas can read until you disconnect.")}</p>
              <Button size="sm" variant="primary" loading={busyAction === "catalog"} disabled={busyAction !== null} onClick={onAllowCatalogReads}>{t("Allow Atlas read access")}</Button>
            </>
          )}
          {disconnectControl}
        </div>
      )}
      <div className="flex flex-wrap items-center justify-between gap-2 rounded border border-ink-700 bg-ink-850 px-3 py-2">
        <dl className="text-micro text-ink-300 space-y-0.5 min-w-0">
          <MetaRow label={t("Endpoint")} value={connection.endpoint_url} />
          <MetaRow label={t("Snapshot")} value={`v${connection.snapshot_revision}${connection.server_name ? ` · ${connection.server_name}` : ""}${connection.server_version ? ` (${connection.server_version})` : ""}`} />
          <MetaRow label={t("Last synced")} value={customMcpSyncedText(connection.last_synced_at)} />
          {(connection.last_checked_at != null || checkOutcome) && (
            <MetaRow
              label={t("Last checked")}
              value={(
                <span className="inline-flex flex-wrap items-center gap-1.5">
                  <span className="num">{customMcpCheckedText(connection.last_checked_at ?? null)}</span>
                  {checkOutcome && (
                    <span className={`chip ${statusChipClass(checkOutcome.tone)}`}>{t(checkOutcome.label)}</span>
                  )}
                </span>
              )}
            />
          )}
        </dl>
        {canEdit && (
          <Button size="sm" variant="secondary" loading={busyAction === "sync"} disabled={busyAction !== null} icon={<IconRefresh size={13} />} onClick={onSyncTools}>
            {busyAction === "sync" ? t("Syncing…") : t("Sync tools")}
          </Button>
        )}
      </div>
      {connection.status === "auth_expired" && (
        <div className="rounded border border-fail/40 bg-fail/10 px-3 py-2 space-y-1.5" role="alert">
          <p className="text-label font-medium text-fail">{t("Authorization expired")}</p>
          <p className="text-micro text-ink-200 break-words">
            {t("The remote server rejected the stored credentials. Reconnect or rotate credentials before running tools.")}
          </p>
          {canEdit && (
            <div className="flex flex-wrap gap-2 pt-1">
              {isOAuth ? (
                <Button size="sm" variant="primary" loading={busyAction === "oauth"} onClick={onReconnectOAuth}>{t("Reconnect via OAuth")}</Button>
              ) : (
                <Button size="sm" variant="primary" onClick={onOpenAuthTab}>{t("Update credentials")}</Button>
              )}
            </div>
          )}
        </div>
      )}
      {hasDrift && (
        <div className="rounded border border-warn/40 bg-warn/10 px-3 py-2 space-y-1.5" role="status">
          <div className="flex items-center gap-1.5 text-label font-medium text-warn">
            <IconWarning size={14} /><span>{t("Server contract drift detected")}</span>
          </div>
          <p className="text-micro text-ink-200 break-words">
            {t("Unchanged tools keep working while drifted tools and instructions wait for owner review. Previously auto-read tools that changed have failed closed to Ask approval.")}
          </p>
          {connection.instructions_drifted && (
            <p className="text-micro text-warn break-words">
              {t("Includes pending upstream server instructions.")}
            </p>
          )}
          {canEdit && (
            <Button size="sm" variant="primary" loading={busyAction === "drift"} disabled={busyAction !== null} onClick={onAcceptDrift}>
              {busyAction === "drift" ? t("Accepting…") : t("Accept all changes & pin revision")}
            </Button>
          )}
        </div>
      )}
      {detailsLoading ? (
        <p className="text-label text-ink-400" role="status">{t("Loading tools…")}</p>
      ) : detailsError && needsDetails ? (
        <p className="text-label text-fail" role="alert">{detailsError}</p>
      ) : tools.length === 0 ? (
        <p className="text-label text-ink-400">{t("No tools are currently pinned for this server. Run Sync tools after sign-in finishes.")}</p>
      ) : (
        <ul className="custmcp-tools" aria-label={t("Pinned MCP tools")}>
          {tools.map((pin) => {
            const currentMode = modeDraft[pin.tool_name] ?? pin.mode;
            const params = schemaParamSummary(pin.input_schema);
            const isRemovedDrift = pin.drifted && pin.pending_change === "removed";
            const riskNote = customMcpPendingAnnotationRisk(pin);
            const rowBusyKey = `drift:${pin.tool_name}`;
            return (
              <li key={pin.tool_name} className="custmcp-tool" data-drifted={pin.drifted ? "true" : undefined} data-pending-change={pin.pending_change ?? undefined}>
                <div className="flex flex-wrap items-start justify-between gap-2 min-w-0">
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-1.5 min-w-0">
                      <code className="num text-label font-medium text-ink-100 break-all">{pin.tool_name}</code>
                      {isToolReadOnlyHint(pin) && <span className="chip bg-ink-800 text-ink-300">{t("Read-only hint")}</span>}
                      {isToolDestructiveHint(pin) && <span className="chip custmcp-chip-warn">{t("Destructive hint")}</span>}
                      {pin.drifted && <span className="chip custmcp-chip-warn">{t(customMcpPendingChangeLabel(pin.pending_change))}</span>}
                    </div>
                    {pin.description && <p className="text-micro text-ink-400 mt-1 break-words">{pin.description}</p>}
                    {pin.drifted && pin.pending_description !== null && (
                      <p className="text-micro text-warn mt-1 break-words">{t("Pending description")}: {pin.pending_description}</p>
                    )}
                    {isRemovedDrift && (
                      <p className="text-micro text-warn mt-1 break-words">{t("Removed upstream. Accepting removes this tool from the pinned snapshot.")}</p>
                    )}
                    {riskNote && (
                      <p className="text-micro text-warn mt-1 break-words">{t(riskNote)}</p>
                    )}
                    {params.length > 0 && <p className="text-micro text-ink-500 mt-1 num break-words">{t("Args")}: {params.join(", ")}</p>}
                  </div>
                  <div className="flex flex-col items-end gap-1.5 shrink-0">
                    {canEdit ? (
                      <div className="custmcp-mode-group" role="radiogroup" aria-label={`${pin.tool_name} ${t("mode")}`}>
                        {(["off", "approval", "read"] as const).map((modeOpt) => (
                          <button
                            key={modeOpt} type="button" role="radio" aria-checked={currentMode === modeOpt}
                            disabled={busyAction !== null || isRemovedDrift} className="custmcp-mode-btn"
                            onClick={() => setModeDraft((cur) => ({ ...cur, [pin.tool_name]: modeOpt }))}
                          >
                            {t(customMcpToolModeLabel(modeOpt))}
                          </button>
                        ))}
                      </div>
                    ) : (
                      <span className="chip bg-ink-800 text-ink-300 shrink-0">{t(customMcpToolModeLabel(pin.mode))}</span>
                    )}
                    {canEdit && pin.drifted && (
                      <Button
                        size="sm"
                        variant={isRemovedDrift ? "danger" : "secondary"}
                        loading={busyAction === rowBusyKey}
                        disabled={busyAction !== null}
                        aria-label={`${t(isRemovedDrift ? "Remove tool" : "Accept")} ${pin.tool_name}`}
                        onClick={() => onAcceptToolDrift(pin)}
                      >
                        {busyAction === rowBusyKey
                          ? t(isRemovedDrift ? "Removing…" : "Accepting…")
                          : t(isRemovedDrift ? "Remove tool" : "Accept")}
                      </Button>
                    )}
                  </div>
                </div>
              </li>
            );
          })}
        </ul>
      )}
      {canEdit && toolsDirty && (
        <div className="flex flex-wrap items-center gap-2 pt-2 border-t border-ink-700">
          <Button size="sm" variant="primary" loading={busyAction === "tools"} disabled={busyAction !== null} onClick={onSaveToolModes}>
            {busyAction === "tools" ? t("Saving…") : t("Save tool modes")}
          </Button>
          <Button size="sm" variant="ghost" disabled={busyAction !== null} onClick={() => setModeDraft(Object.fromEntries(tools.map((pin) => [pin.tool_name, pin.mode])))}>
            {t("Reset")}
          </Button>
        </div>
      )}
    </div>
  );
}
