import { useCallback, useEffect, useId, useState } from "react";
import Button from "../../ui/Button";
import { IconCheck, IconInfo, IconLock, IconRefresh, IconThreads, IconWarning } from "../../ui/icons";
import { ApiError } from "../../lib/apiError";
import { useTranslate } from "../../lib/locale";
import {
  deleteWabaAiRule,
  readWabaAiControlState,
  readWabaDebugStatus,
  saveWabaAiPolicy,
  setWabaChatPause,
  triggerWabaDebug,
  upsertWabaAiRule,
  type WabaAiControlState,
  type WabaChatMode,
  type WabaChatRuleView,
  type WabaDebugStatusView,
  type WabaDebugTriggerResult,
  type WabaRuleScope,
  type WabaUnknownFallback,
  type WhatsAppProvider,
} from "./whatsappSettings";

const MODE_OPTIONS: ReadonlyArray<{ value: WabaChatMode; label: string; hint: string }> = [
  { value: "auto", label: "Auto-reply", hint: "Grounded FAQ replies, escalates unknowns" },
  { value: "mention", label: "@Mention only", hint: "Replies only when mentioned" },
  { value: "assist", label: "Copilot", hint: "Drafts suggested replies for review" },
  { value: "read_only", label: "Read-only", hint: "Reads context without sending" },
  { value: "off", label: "Off", hint: "AI paused across chats" },
];

const DEFAULT_DEBUG_JID = "debug:00000001@s.whatsapp.net";

function isDebugParamEnabled(): boolean {
  if (typeof window === "undefined") return false;
  try {
    return new URLSearchParams(window.location.search).get("debug") === "1";
  } catch {
    return false;
  }
}

function formatErr(err: unknown, fallback: string): string {
  if (err instanceof ApiError && err.message.trim()) return err.message;
  if (err instanceof Error && err.message.trim()) return err.message;
  return fallback;
}

function defaultRuleMode(rules: readonly WabaChatRuleView[]): WabaChatMode {
  const def = rules.find((r) => r.scope === "default");
  return def ? def.mode : "auto";
}

function modeBadgeTone(mode: WabaChatMode): "ok" | "warn" | "muted" {
  if (mode === "auto" || mode === "mention") return "ok";
  if (mode === "assist") return "warn";
  return "muted";
}

function modeLabel(mode: WabaChatMode): string {
  return MODE_OPTIONS.find((item) => item.value === mode)?.label ?? mode;
}

export default function WhatsAppAiControlSection({
  installId,
  isOwner,
  activeProvider,
  onChanged,
  onOpenSetupChat,
}: {
  installId: string;
  isOwner: boolean;
  activeProvider: WhatsAppProvider | null;
  onChanged?: () => void;
  onOpenSetupChat?: () => void;
}) {
  const t = useTranslate();
  const headingId = useId();
  const debugHeadingId = useId();

  const [state, setState] = useState<WabaAiControlState | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [setupHintVisible, setSetupHintVisible] = useState(false);

  // Policy draft fields
  const [unknownFallback, setUnknownFallback] = useState<WabaUnknownFallback>("acknowledge");
  const [ackTemplate, setAckTemplate] = useState("");
  const [escalationChannel, setEscalationChannel] = useState("");

  // Optional scoped override draft
  const [overrideScope, setOverrideScope] = useState<Exclude<WabaRuleScope, "default">>("chat");
  const [overrideKey, setOverrideKey] = useState("");
  const [overrideMode, setOverrideMode] = useState<WabaChatMode>("off");

  // Debug simulator (owner only)
  const [debugOpen, setDebugOpen] = useState(() => isOwner && isDebugParamEnabled());
  const [debugStatus, setDebugStatus] = useState<WabaDebugStatusView | null>(null);
  const [debugBusy, setDebugBusy] = useState<string | null>(null);
  const [debugError, setDebugError] = useState<string | null>(null);
  const [debugConversationId, setDebugConversationId] = useState(DEFAULT_DEBUG_JID);
  const [debugPreset, setDebugPreset] = useState<"known" | "unknown" | "custom">("known");
  const [debugMessage, setDebugMessage] = useState("What are your business hours?");
  const [debugDryRun, setDebugDryRun] = useState(true);
  const [debugLastResult, setDebugLastResult] = useState<WabaDebugTriggerResult | null>(null);

  const syncPolicyDraft = useCallback((next: WabaAiControlState) => {
    if (!next.policy) return;
    setUnknownFallback(next.policy.unknown_fallback);
    setAckTemplate(next.policy.acknowledge_template);
    setEscalationChannel(next.policy.escalation_channel ?? "");
  }, []);

  const refreshAiState = useCallback(
    async (signal?: AbortSignal) => {
      try {
        const next = await readWabaAiControlState(installId, signal);
        if (signal?.aborted) return;
        setState(next);
        setLoadError(null);
        if (next) syncPolicyDraft(next);
      } catch (err) {
        if (signal?.aborted) return;
        setLoadError(formatErr(err, t("Could not load AI Agent settings.")));
      } finally {
        if (!signal?.aborted) setLoaded(true);
      }
    },
    [installId, syncPolicyDraft, t],
  );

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
    setLoaded(false);
    setState(null);
    setLoadError(null);
    setNotice(null);
    setActionError(null);
    setDebugStatus(null);
    setDebugLastResult(null);
    const controller = new AbortController();
    void refreshAiState(controller.signal);
    return () => controller.abort();
  }, [refreshAiState]);

  useEffect(() => {
    if (!isOwner) {
      setDebugOpen(false);
      return;
    }
    if (isDebugParamEnabled()) {
      setDebugOpen(true);
    }
  }, [installId, isOwner]);

  useEffect(() => {
    if (!isOwner || !debugOpen || !loaded || !state) return;
    const controller = new AbortController();
    void refreshDebug(controller.signal);
    return () => controller.abort();
  }, [isOwner, debugOpen, loaded, state, refreshDebug]);

  if (!loaded || (!state && !loadError)) {
    return null;
  }

  if (loadError && !state) {
    return (
      <section className="wa-conn-card wa-ai-card" aria-labelledby={headingId}>
        <div className="wa-feedback" data-tone="warn" role="status">
          <IconWarning size={15} className="wa-feedback-icon" />
          <span className="wa-feedback-text">{loadError}</span>
        </div>
      </section>
    );
  }

  if (!state) return null;

  const currentDefaultMode = defaultRuleMode(state.rules);
  const scopedRules = state.rules.filter((r) => r.scope !== "default");
  const activeRoutine = state.routines.find((r) => r.status === "enabled") ?? state.routines[0] ?? null;
  const anyAutoReplyTool = state.routines.some((r) => r.auto_reply_tool_enabled);

  const handleModeChange = async (mode: WabaChatMode) => {
    if (!isOwner || busy !== null) return;
    setBusy(`mode:${mode}`);
    setActionError(null);
    setNotice(null);
    try {
      await upsertWabaAiRule(installId, { scope: "default", scope_key: "", mode });
      await refreshAiState();
      setNotice(t("Default AI response mode updated."));
      onChanged?.();
    } catch (err) {
      setActionError(formatErr(err, t("Could not update AI response mode.")));
    } finally {
      setBusy(null);
    }
  };

  const handleSavePolicy = async () => {
    if (!isOwner || busy !== null) return;
    setBusy("policy");
    setActionError(null);
    setNotice(null);
    try {
      await saveWabaAiPolicy(installId, {
        unknown_fallback: unknownFallback,
        acknowledge_template: ackTemplate,
        escalation_channel: escalationChannel.trim() || null,
      });
      await refreshAiState();
      setNotice(t("Unknown-question escalation policy saved."));
      onChanged?.();
    } catch (err) {
      setActionError(formatErr(err, t("Could not save escalation policy.")));
    } finally {
      setBusy(null);
    }
  };

  const handleResumeChat = async (conversationId: string) => {
    if (!isOwner || busy !== null) return;
    setBusy(`resume:${conversationId}`);
    setActionError(null);
    setNotice(null);
    try {
      await setWabaChatPause(installId, conversationId, { action: "resume" });
      await refreshAiState();
      if (debugOpen) await refreshDebug();
      setNotice(t("AI auto-reply resumed for chat."));
      onChanged?.();
    } catch (err) {
      setActionError(formatErr(err, t("Could not resume AI for chat.")));
    } finally {
      setBusy(null);
    }
  };

  const handleAddOverride = async () => {
    const key = overrideKey.trim();
    if (!isOwner || busy !== null || !key) return;
    setBusy("add-rule");
    setActionError(null);
    setNotice(null);
    try {
      await upsertWabaAiRule(installId, {
        scope: overrideScope,
        scope_key: key,
        mode: overrideMode,
      });
      setOverrideKey("");
      await refreshAiState();
      setNotice(t("Chat rule saved."));
      onChanged?.();
    } catch (err) {
      setActionError(formatErr(err, t("Could not save chat rule.")));
    } finally {
      setBusy(null);
    }
  };

  const handleDeleteRule = async (ruleId: string) => {
    if (!isOwner || busy !== null) return;
    setBusy(`del:${ruleId}`);
    setActionError(null);
    setNotice(null);
    try {
      await deleteWabaAiRule(installId, ruleId);
      await refreshAiState();
      setNotice(t("Chat rule removed."));
      onChanged?.();
    } catch (err) {
      setActionError(formatErr(err, t("Could not delete chat rule.")));
    } finally {
      setBusy(null);
    }
  };

  const handleOpenOnboarding = () => {
    setSetupHintVisible(true);
    onOpenSetupChat?.();
  };

  const runDebugTrigger = async (
    actionName: string,
    payload: Parameters<typeof triggerWabaDebug>[1],
  ) => {
    if (!isOwner || debugBusy !== null) return;
    setDebugBusy(actionName);
    setDebugError(null);
    try {
      const result = await triggerWabaDebug(installId, payload);
      setDebugLastResult(result);
      await Promise.all([refreshAiState(), refreshDebug()]);
    } catch (err) {
      setDebugError(formatErr(err, t("Debug trigger failed.")));
    } finally {
      setDebugBusy(null);
    }
  };

  return (
    <>
      <section className="wa-conn-card wa-ai-card" aria-labelledby={headingId}>
        <div className="wa-conn-head">
          <div className="wa-conn-identity">
            <span className="wa-section-icon" aria-hidden="true">
              <IconThreads size={18} />
            </span>
            <div className="wa-conn-identity-text">
              <h2 id={headingId}>{t("AI Agent & Auto-Response")}</h2>
              <p>
                {t(
                  "Replies from grounded business knowledge, pauses automatically when a human takes over, and escalates unknowns.",
                )}
              </p>
            </div>
          </div>
          <div className="wa-conn-head-right">
            <span className="wa-status-pill" data-tone={modeBadgeTone(currentDefaultMode)}>
              {t(modeLabel(currentDefaultMode))}
            </span>
            {isOwner && (
              <Button type="button" size="sm" variant="primary" onClick={handleOpenOnboarding}>
                {t("Set up CS Agent in Chat")}
              </Button>
            )}
          </div>
        </div>

        {setupHintVisible && (
          <div className="wa-feedback" data-tone="info" role="status">
            <IconInfo size={15} className="wa-feedback-icon" />
            <span className="wa-feedback-text">
              {t(
                "Ask in Assistant chat: \"Set up my WhatsApp CS Agent\" to collect Business Basics, FAQs & Policies, Tone & Guardrails, and Escalation Rules in 4 steps.",
              )}
            </span>
          </div>
        )}

        {actionError && (
          <div className="wa-feedback" data-tone="bad" role="alert">
            <IconWarning size={15} className="wa-feedback-icon" />
            <span className="wa-feedback-text">{actionError}</span>
          </div>
        )}

        {notice && (
          <div className="wa-feedback" data-tone="ok" role="status">
            <IconCheck size={15} className="wa-feedback-icon" />
            <span className="wa-feedback-text">{notice}</span>
          </div>
        )}

        <div className="wa-rows">
          <div className="wa-ai-row">
            <div className="wa-ai-row-meta">
              <strong>{t("CS Agent Routine")}</strong>
              <span>
                {activeRoutine
                  ? `${activeRoutine.name} (@${activeRoutine.agent_alias}) · ${
                      anyAutoReplyTool
                        ? t("WhatsApp Auto-Reply enabled")
                        : t("Enable WhatsApp Auto-Reply in Agent Profile → Tools")
                    }`
                  : t("No inbound WABA routine configured yet — start CS setup in chat.")}
              </span>
            </div>
            <span className="wa-status-pill" data-tone={anyAutoReplyTool ? "ok" : "warn"}>
              {anyAutoReplyTool ? t("Ready") : t("Setup needed")}
            </span>
          </div>

          <div className="wa-ai-row wa-ai-row--stack">
            <div className="wa-ai-row-meta">
              <strong>{t("Default Reply Behavior")}</strong>
              <span>{t("Applies to all inbound WhatsApp chats unless overridden below.")}</span>
            </div>
            <div className="wa-ai-mode-pills" role="group" aria-label={t("Default Reply Behavior")}>
              {MODE_OPTIONS.map((opt) => {
                const selected = currentDefaultMode === opt.value;
                return (
                  <button
                    key={opt.value}
                    type="button"
                    className="wa-ai-mode-pill"
                    data-selected={selected ? "true" : undefined}
                    aria-pressed={selected}
                    disabled={!isOwner || busy !== null}
                    title={t(opt.hint)}
                    onClick={() => void handleModeChange(opt.value)}
                  >
                    {t(opt.label)}
                  </button>
                );
              })}
            </div>
          </div>

          <div className="wa-ai-row wa-ai-row--stack">
            <div className="wa-ai-row-meta">
              <strong>{t("When Agent Doesn't Know")}</strong>
              <span>
                {t(
                  "Never guess ungrounded answers. Either acknowledge & notify a human, or stay silent while pausing AI for this chat.",
                )}
              </span>
            </div>
            <div className="wa-ai-policy-grid">
              <label className="wa-ai-field">
                <span>{t("Fallback action")}</span>
                <select
                  aria-label={t("Fallback action")}
                  value={unknownFallback}
                  disabled={!isOwner || busy !== null}
                  onChange={(e) => setUnknownFallback(e.target.value as WabaUnknownFallback)}
                >
                  <option value="acknowledge">{t("Acknowledge politely & notify owner")}</option>
                  <option value="silent">{t("Stay silent & notify owner")}</option>
                </select>
              </label>
              <label className="wa-ai-field">
                <span>{t("Escalation target (optional)")}</span>
                <input
                  type="text"
                  aria-label={t("Escalation target")}
                  placeholder={t("e.g. Owner approval card or #cs-escalations")}
                  value={escalationChannel}
                  disabled={!isOwner || busy !== null}
                  onChange={(e) => setEscalationChannel(e.target.value)}
                />
              </label>
              {unknownFallback === "acknowledge" && (
                <label className="wa-ai-field wa-ai-field--wide">
                  <span>{t("Holding reply template")}</span>
                  <input
                    type="text"
                    aria-label={t("Holding reply template")}
                    value={ackTemplate}
                    disabled={!isOwner || busy !== null}
                    onChange={(e) => setAckTemplate(e.target.value)}
                  />
                </label>
              )}
              {isOwner && (
                <div className="wa-ai-policy-actions">
                  <Button
                    type="button"
                    size="sm"
                    variant="secondary"
                    disabled={busy !== null}
                    onClick={() => void handleSavePolicy()}
                  >
                    {busy === "policy" ? t("Saving...") : t("Save fallback policy")}
                  </Button>
                </div>
              )}
            </div>
          </div>

          {state.pauses.length > 0 && (
            <div className="wa-ai-row wa-ai-row--stack">
              <div className="wa-ai-row-meta">
                <strong>{t("Paused Chats")} ({state.pauses.length})</strong>
                <span>{t("Chats temporarily handed over to humans or awaiting missing knowledge.")}</span>
              </div>
              <ul className="wa-ai-list">
                {state.pauses.map((pause) => {
                  const isGap = pause.reason === "knowledge_gap";
                  return (
                    <li
                      key={pause.conversation_id}
                      className="wa-ai-list-item"
                      data-pause-reason={pause.reason}
                    >
                      <div className="wa-ai-list-main">
                        <code>{pause.conversation_id}</code>
                        <span
                          className="wa-status-pill"
                          data-tone={isGap ? "warn" : "muted"}
                        >
                          {isGap ? t("Knowledge gap") : pause.reason || t("Paused")}
                        </span>
                      </div>
                      {isOwner && (
                        <Button
                          type="button"
                          size="sm"
                          variant="ghost"
                          disabled={busy !== null}
                          onClick={() => void handleResumeChat(pause.conversation_id)}
                        >
                          {t("Resume AI")}
                        </Button>
                      )}
                    </li>
                  );
                })}
              </ul>
            </div>
          )}

          <div className="wa-ai-row wa-ai-row--stack">
            <div className="wa-ai-row-meta">
              <strong>{t("Per-Chat & Channel Overrides")}</strong>
              <span>{t("Override the default reply mode for specific phone JIDs or channels.")}</span>
            </div>
            {scopedRules.length > 0 && (
              <ul className="wa-ai-list">
                {scopedRules.map((rule) => (
                  <li key={rule.rule_id} className="wa-ai-list-item">
                    <div className="wa-ai-list-main">
                      <span>{rule.scope}</span>
                      <code>{rule.scope_key}</code>
                      <span className="wa-status-pill" data-tone={modeBadgeTone(rule.mode)}>
                        {t(modeLabel(rule.mode))}
                      </span>
                    </div>
                    {isOwner && (
                      <Button
                        type="button"
                        size="sm"
                        variant="ghost"
                        disabled={busy !== null}
                        onClick={() => void handleDeleteRule(rule.rule_id)}
                      >
                        {t("Remove")}
                      </Button>
                    )}
                  </li>
                ))}
              </ul>
            )}
            {isOwner && (
              <div className="wa-ai-add-rule">
                <select
                  aria-label={t("Override scope")}
                  value={overrideScope}
                  disabled={busy !== null}
                  onChange={(e) => setOverrideScope(e.target.value as Exclude<WabaRuleScope, "default">)}
                >
                  <option value="chat">{t("Chat JID")}</option>
                  <option value="channel">{t("Channel")}</option>
                  <option value="tag">{t("Tag")}</option>
                </select>
                <input
                  type="text"
                  aria-label={t("Override target")}
                  placeholder={t("e.g. 85290000001@s.whatsapp.net or linked")}
                  value={overrideKey}
                  disabled={busy !== null}
                  onChange={(e) => setOverrideKey(e.target.value)}
                />
                <select
                  aria-label={t("Override mode")}
                  value={overrideMode}
                  disabled={busy !== null}
                  onChange={(e) => setOverrideMode(e.target.value as WabaChatMode)}
                >
                  {MODE_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value}>
                      {t(opt.label)}
                    </option>
                  ))}
                </select>
                <Button
                  type="button"
                  size="sm"
                  variant="secondary"
                  disabled={busy !== null || !overrideKey.trim()}
                  onClick={() => void handleAddOverride()}
                >
                  {t("Add rule")}
                </Button>
              </div>
            )}
          </div>
        </div>
      </section>

      {isOwner && (
        <section className="wa-conn-card wa-debug-card" aria-labelledby={debugHeadingId}>
          <div className="wa-conn-head">
            <div className="wa-conn-identity">
              <span className="wa-section-icon" aria-hidden="true">
                <IconLock size={18} />
              </span>
              <div className="wa-conn-identity-text">
                <h2 id={debugHeadingId}>{t("Debug Simulator (Owner Only)")}</h2>
                <p>
                  {t(
                    "Simulate inbound customer messages, human takeovers, and unknown-knowledge gates without texting a live device.",
                  )}
                </p>
              </div>
            </div>
            <div className="wa-conn-head-right">
              <Button
                type="button"
                size="sm"
                variant="secondary"
                aria-expanded={debugOpen}
                onClick={() => setDebugOpen((v) => !v)}
              >
                {debugOpen ? t("Hide Debug Simulator") : t("Open Debug Simulator")}
              </Button>
            </div>
          </div>

          {debugOpen && (
            <div className="wa-debug-body">
              {debugError && (
                <div className="wa-feedback" data-tone="bad" role="alert">
                  <IconWarning size={15} className="wa-feedback-icon" />
                  <span className="wa-feedback-text">{debugError}</span>
                </div>
              )}

              <div className="wa-ai-policy-grid">
                <label className="wa-ai-field">
                  <span>{t("Synthetic conversation ID")}</span>
                  <input
                    type="text"
                    aria-label={t("Synthetic conversation ID")}
                    value={debugConversationId}
                    onChange={(e) => setDebugConversationId(e.target.value)}
                  />
                </label>
                <label className="wa-ai-field">
                  <span>{t("Scenario preset")}</span>
                  <select
                    aria-label={t("Scenario preset")}
                    value={debugPreset}
                    onChange={(e) => {
                      const next = e.target.value as "known" | "unknown" | "custom";
                      setDebugPreset(next);
                      if (next === "known") setDebugMessage("What are your business hours?");
                      else if (next === "unknown") {
                        setDebugMessage("Can I get a custom enterprise SLA refund exception?");
                      }
                    }}
                  >
                    <option value="known">{t("Known FAQ question")}</option>
                    <option value="unknown">{t("Unknown question (knowledge gap)")}</option>
                    <option value="custom">{t("Custom message")}</option>
                  </select>
                </label>
                <label className="wa-ai-field wa-ai-field--wide">
                  <span>{t("Simulated customer message")}</span>
                  <input
                    type="text"
                    aria-label={t("Simulated customer message")}
                    value={debugMessage}
                    onChange={(e) => setDebugMessage(e.target.value)}
                  />
                </label>
                <label className="wa-debug-checkbox">
                  <input
                    type="checkbox"
                    checked={debugDryRun}
                    onChange={(e) => setDebugDryRun(e.target.checked)}
                  />
                  <span>
                    {t(
                      "Dry run (evaluate rule gate only — uncheck to dispatch live synthetic run on debug:* ID)",
                    )}
                  </span>
                </label>
              </div>

              <div className="wa-actions-row">
                <Button
                  type="button"
                  size="sm"
                  variant="primary"
                  disabled={debugBusy !== null}
                  onClick={() =>
                    void runDebugTrigger("inbound", {
                      action: "simulate_inbound",
                      preset: debugPreset,
                      message: debugMessage,
                      conversation_id: debugConversationId.trim() || DEFAULT_DEBUG_JID,
                      provider: activeProvider,
                      dry_run: debugDryRun,
                    })
                  }
                >
                  {debugBusy === "inbound" ? t("Running...") : t("Trigger Inbound")}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="secondary"
                  disabled={debugBusy !== null}
                  onClick={() =>
                    void runDebugTrigger("takeover", {
                      action: "simulate_human_reply",
                      conversation_id: debugConversationId.trim() || DEFAULT_DEBUG_JID,
                    })
                  }
                >
                  {t("Simulate Human Takeover")}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  disabled={debugBusy !== null}
                  onClick={() => void runDebugTrigger("clear", { action: "clear" })}
                >
                  {t("Clear Debug Data")}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  disabled={debugBusy !== null}
                  onClick={() => void refreshDebug()}
                >
                  <IconRefresh size={14} />
                  <span>{t("Refresh Traces")}</span>
                </Button>
              </div>

              {debugLastResult && (
                <div className="wa-debug-result" role="status">
                  <strong>
                    {t("Last Run")}: {debugLastResult.action}
                    {debugLastResult.dry_run ? " (dry_run)" : " (live synthetic)"}
                  </strong>
                  {debugLastResult.gate && (
                    <div className="wa-debug-meta">
                      <span>
                        gate={debugLastResult.gate.action} · reason={debugLastResult.gate.reason} · mode=
                        {debugLastResult.gate.effectiveMode ?? "none"}
                      </span>
                    </div>
                  )}
                  {debugLastResult.simulated_outcome && (
                    <p>{debugLastResult.simulated_outcome}</p>
                  )}
                  {debugLastResult.delivery_result && (
                    <pre className="wa-debug-pre">
                      {JSON.stringify(debugLastResult.delivery_result, null, 2)}
                    </pre>
                  )}
                </div>
              )}

              {debugStatus && debugStatus.traces.length > 0 && (
                <div className="wa-debug-traces">
                  <strong>
                    {t("Recent Debug Traces")} ({debugStatus.traces.length})
                  </strong>
                  <ul className="wa-ai-list">
                    {debugStatus.traces.slice(0, 8).map((trace) => (
                      <li key={trace.trace_id} className="wa-ai-list-item">
                        <div className="wa-ai-list-main">
                          <span className="wa-status-pill" data-tone="muted">
                            {trace.kind}
                          </span>
                          <code>{trace.conversation_id}</code>
                          <span className="wa-debug-trace-payload">
                            {JSON.stringify(trace.payload)}
                          </span>
                        </div>
                      </li>
                    ))}
                  </ul>
                </div>
              )}
            </div>
          )}
        </section>
      )}
    </>
  );
}
