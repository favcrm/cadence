import { useCallback, useEffect, useId, useState, type MouseEvent } from "react";
import Button from "../../ui/Button";
import { IconLock, IconRefresh, IconWarning } from "../../ui/icons";
import { ApiError } from "../../lib/apiError";
import { useTranslate } from "../../lib/locale";
import {
  readWabaDebugStatus,
  triggerWabaDebug,
  type WabaAiControlState,
  type WabaDebugStatusView,
  type WabaDebugTriggerResult,
  type WhatsAppProvider,
} from "./whatsappSettings";

const DEFAULT_DEBUG_JID = "debug:00000001@s.whatsapp.net";

export function isProfileRequiredError(err: unknown): boolean {
  return err instanceof ApiError && err.code === "waba_agent_profile_required";
}

export function formatErr(err: unknown, fallback: string): string {
  if (err instanceof ApiError && err.message.trim()) return err.message;
  if (err instanceof Error && err.message.trim()) return err.message;
  return fallback;
}

export default function WhatsAppAiDebugSection({
  installId,
  active,
  isOwner,
  state,
  activeProvider,
  hasActiveRoutine,
  wabaProfileRequired,
  onProfileRequired,
  refreshAiState,
  onStartSetup,
  hireHref,
  onNavigate,
}: {
  installId: string;
  active: boolean;
  isOwner: boolean;
  state: WabaAiControlState;
  activeProvider: WhatsAppProvider | null;
  hasActiveRoutine: boolean;
  wabaProfileRequired: boolean;
  onProfileRequired: () => void;
  refreshAiState: (signal?: AbortSignal) => Promise<void>;
  onStartSetup: () => void;
  hireHref: string;
  onNavigate: (href: string) => (event: MouseEvent<HTMLAnchorElement>) => void;
}) {
  const t = useTranslate();
  const debugHeadingId = useId();

  const [debugTraceOpen, setDebugTraceOpen] = useState(false);
  const [debugStatus, setDebugStatus] = useState<WabaDebugStatusView | null>(null);
  const [debugBusy, setDebugBusy] = useState<string | null>(null);
  const [debugError, setDebugError] = useState<string | null>(null);
  const [debugConversationId, setDebugConversationId] = useState(DEFAULT_DEBUG_JID);
  const [debugPreset, setDebugPreset] = useState<"known" | "unknown" | "takeover" | "custom">("known");
  const [debugMessage, setDebugMessage] = useState("What are your business hours?");
  const [debugDryRun, setDebugDryRun] = useState(true);
  const [debugLastResult, setDebugLastResult] = useState<WabaDebugTriggerResult | null>(null);

  const refreshDebug = useCallback(
    async (signal?: AbortSignal) => {
      if (!isOwner) return;
      try {
        const next = await readWabaDebugStatus(installId, signal);
        if (signal?.aborted) return;
        setDebugStatus(next);
        setDebugError(null);
      } catch (err) {
        if (signal?.aborted) return;
        setDebugError(formatErr(err, t("Could not load debug status.")));
      }
    },
    [installId, isOwner, t],
  );

  useEffect(() => {
    if (!isOwner || !active) return;
    const controller = new AbortController();
    void refreshDebug(controller.signal);
    return () => controller.abort();
  }, [isOwner, active, state, refreshDebug]);

  if (!active || !isOwner) {
    return null;
  }

  const runDebugTrigger = async () => {
    if (!isOwner || debugBusy !== null) return;
    const conv = debugConversationId.trim() || DEFAULT_DEBUG_JID;
    const actionName = debugPreset === "takeover" ? "takeover" : "inbound";
    setDebugBusy(actionName);
    setDebugError(null);
    try {
      const payload: Parameters<typeof triggerWabaDebug>[1] =
        debugPreset === "takeover"
          ? { action: "simulate_human_reply", conversation_id: conv }
          : {
              action: "simulate_inbound",
              preset: debugPreset,
              message: debugMessage,
              conversation_id: conv,
              provider: activeProvider,
              dry_run: debugDryRun,
            };
      const result = await triggerWabaDebug(installId, payload);
      setDebugLastResult(result);
      await Promise.all([refreshAiState(), refreshDebug()]);
    } catch (err) {
      if (isProfileRequiredError(err)) {
        onProfileRequired();
        setDebugError(
          t(
            "Add and bind a WhatsApp AI specialist (@whatsapp-cs) before enabling WhatsApp AI auto-reply.",
          ),
        );
      } else {
        setDebugError(formatErr(err, t("Debug trigger failed.")));
      }
    } finally {
      setDebugBusy(null);
    }
  };

  const handleClearDebug = async () => {
    if (!isOwner || debugBusy !== null) return;
    setDebugBusy("clear");
    setDebugError(null);
    try {
      const result = await triggerWabaDebug(installId, { action: "clear" });
      setDebugLastResult(result);
      await Promise.all([refreshAiState(), refreshDebug()]);
    } catch (err) {
      setDebugError(formatErr(err, t("Could not clear debug data.")));
    } finally {
      setDebugBusy(null);
    }
  };

  return (
    <section className="wa-ai-stack" aria-labelledby={debugHeadingId}>
      <section className="wa-conn-card wa-debug-card">
        <div className="wa-conn-head">
          <div className="wa-conn-identity">
            <span className="wa-section-icon" aria-hidden="true">
              <IconLock size={18} />
            </span>
            <div className="wa-conn-identity-text">
              <h2 id={debugHeadingId}>{t("Test & Debug Simulator")}</h2>
              <p>
                {t(
                  "Runs against synthetic debug:* threads only — simulates inbound messages, knowledge gaps, and human takeover without messaging customers.",
                )}
              </p>
            </div>
          </div>
        </div>

        {debugError && (
          <div className="wa-feedback" data-tone="bad" role="alert">
            <IconWarning size={15} className="wa-feedback-icon" />
            <span className="wa-feedback-text">{debugError}</span>
            {wabaProfileRequired && (
              <a
                className="btn btn-sm"
                href={hireHref}
                onClick={onNavigate(hireHref)}
              >
                {t("Add @whatsapp-cs")}
              </a>
            )}
          </div>
        )}

        <div className="wa-debug-presets" role="group" aria-label={t("Scenario preset")}>
          {(
            [
              { value: "known", label: t("Known FAQ") },
              { value: "unknown", label: t("Unknown question") },
              { value: "takeover", label: t("Human takeover") },
              { value: "custom", label: t("Custom message") },
            ] as const
          ).map((preset) => (
            <button
              key={preset.value}
              type="button"
              className="wa-seg-btn"
              data-selected={debugPreset === preset.value ? "true" : undefined}
              onClick={() => {
                setDebugPreset(preset.value);
                if (preset.value === "known") setDebugMessage("What are your business hours?");
                else if (preset.value === "unknown") {
                  setDebugMessage("Can I get a custom enterprise SLA refund exception?");
                }
              }}
            >
              {preset.label}
            </button>
          ))}
        </div>

        {debugPreset !== "takeover" && (
          <label className="wa-ai-field wa-ai-field--wide">
            <span>{t("Simulated customer message")}</span>
            <input
              type="text"
              aria-label={t("Simulated customer message")}
              value={debugMessage}
              onChange={(e) => setDebugMessage(e.target.value)}
            />
          </label>
        )}

        <div className="wa-debug-bar">
          {debugPreset !== "takeover" ? (
            <label className="wa-debug-checkbox">
              <input
                type="checkbox"
                checked={debugDryRun}
                onChange={(e) => setDebugDryRun(e.target.checked)}
              />
              <span>{t("Dry run (gate check only — uncheck for live synthetic run)")}</span>
            </label>
          ) : (
            <span className="wa-empty-hint">
              {t("Simulates an operator replying in WhatsApp and activates the 30-minute pause.")}
            </span>
          )}

          <div className="wa-actions-row">
            <Button
              type="button"
              size="sm"
              variant="ghost"
              icon={<IconRefresh size={13} />}
              disabled={debugBusy !== null}
              onClick={() => void refreshDebug()}
            >
              {t("Refresh Traces")}
            </Button>
            <Button
              type="button"
              size="sm"
              variant="ghost"
              disabled={debugBusy !== null}
              onClick={() => void handleClearDebug()}
            >
              {t("Clear")}
            </Button>
            <Button
              type="button"
              size="sm"
              variant="primary"
              loading={debugBusy === "inbound" || debugBusy === "takeover"}
              disabled={debugBusy !== null}
              onClick={() => void runDebugTrigger()}
            >
              {t("Run Test")}
            </Button>
          </div>
        </div>

        {debugLastResult && (
          <div className="wa-debug-result" role="status">
            <div className="wa-list-row-top">
              <strong>
                {t("Last Run")}: {debugLastResult.action}
                {debugLastResult.dry_run ? " (dry_run)" : " (live synthetic)"}
              </strong>
              {!hasActiveRoutine && (
                <Button
                  type="button"
                  size="sm"
                  variant="primary"
                  onClick={onStartSetup}
                >
                  {t("Start Setup in Chat")}
                </Button>
              )}
            </div>
            {debugLastResult.gate && (
              <div className="wa-debug-meta">
                <span>
                  gate={debugLastResult.gate.action} · reason={debugLastResult.gate.reason} · mode=
                  {debugLastResult.gate.effectiveMode ?? "none"}
                </span>
              </div>
            )}
            {debugLastResult.simulated_outcome && <p>{debugLastResult.simulated_outcome}</p>}
          </div>
        )}
      </section>

      <div className="wa-accordion" data-open={debugTraceOpen ? "true" : "false"}>
        <button
          type="button"
          className="wa-accordion-trigger"
          aria-expanded={debugTraceOpen}
          onClick={() => setDebugTraceOpen((open) => !open)}
        >
          <span className="wa-accordion-left">
            <span className="wa-accordion-chevron" aria-hidden="true">▸</span>
            <span>{t("Inspect trace & raw JSON")}</span>
          </span>
          <span className="wa-accordion-meta">
            {debugConversationId.trim() || DEFAULT_DEBUG_JID}
            {debugStatus ? ` · ${debugStatus.traces.length} traces` : ""}
          </span>
        </button>

        {debugTraceOpen && (
          <div className="wa-accordion-body">
            <label className="wa-ai-field wa-ai-field--wide">
              <span>{t("Synthetic conversation ID")}</span>
              <input
                type="text"
                aria-label={t("Synthetic conversation ID")}
                value={debugConversationId}
                onChange={(e) => setDebugConversationId(e.target.value)}
              />
            </label>

            {debugLastResult?.delivery_result && (
              <pre className="wa-debug-pre">
                {JSON.stringify(debugLastResult.delivery_result, null, 2)}
              </pre>
            )}

            {debugStatus && debugStatus.traces.length > 0 ? (
              <ul className="wa-ai-list">
                {debugStatus.traces.slice(0, 8).map((trace) => (
                  <li key={trace.trace_id} className="wa-ai-list-item">
                    <div className="wa-ai-list-main">
                      <span className="wa-badge muted">{trace.kind}</span>
                      <code>{trace.conversation_id}</code>
                      <span className="wa-debug-trace-payload">
                        {JSON.stringify(trace.payload)}
                      </span>
                    </div>
                  </li>
                ))}
              </ul>
            ) : (
              <p className="wa-empty-hint">{t("No debug traces recorded yet.")}</p>
            )}
          </div>
        )}
      </div>
    </section>
  );
}
