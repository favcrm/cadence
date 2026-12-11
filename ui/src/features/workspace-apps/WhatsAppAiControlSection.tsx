import { useCallback, useEffect, useId, useState, type MouseEvent } from "react";
import Button from "../../ui/Button";
import { IconCheck, IconLock, IconRefresh, IconThreads, IconWarning } from "../../ui/icons";
import { ApiError } from "../../lib/apiError";
import { useTranslate } from "../../lib/locale";
import { navigate } from "../../lib/useLocation";
import {
  workspaceApps,
  type AgentProfileSummary,
  type AppAgentSelection,
} from "./workspaceApps";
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

export type WhatsAppSettingsTab = "ai" | "connection" | "debug";

const HIRE_WHATSAPP_CS_HREF = "/agents?recruit=1&role=whatsapp-cs";

type AppAgentReadState =
  | { supported: true; selection: AppAgentSelection }
  | { supported: false };

function isProfileRequiredError(err: unknown): boolean {
  return err instanceof ApiError && err.code === "waba_agent_profile_required";
}

function handleSpaNavigation(href: string) {
  return (event: MouseEvent<HTMLAnchorElement>) => {
    if (
      event.metaKey ||
      event.ctrlKey ||
      event.shiftKey ||
      event.altKey ||
      event.button !== 0
    ) {
      return;
    }
    event.preventDefault();
    navigate(href);
  };
}

const MODE_OPTIONS: ReadonlyArray<{ value: WabaChatMode; label: string; hint: string }> = [
  { value: "auto", label: "Auto-Reply", hint: "Replies automatically from grounded FAQs; escalates unknowns." },
  { value: "assist", label: "Copilot", hint: "Drafts suggested replies in Inbox for review." },
  { value: "mention", label: "@Mention", hint: "Replies only when mentioned." },
  { value: "read_only", label: "Read-only", hint: "Reads context without sending." },
  { value: "off", label: "Off", hint: "AI stays silent on inbound chats." },
];

const DEFAULT_DEBUG_JID = "debug:00000001@s.whatsapp.net";

function formatErr(err: unknown, fallback: string): string {
  if (err instanceof ApiError && err.message.trim()) return err.message;
  if (err instanceof Error && err.message.trim()) return err.message;
  return fallback;
}

function defaultRuleMode(rules: readonly WabaChatRuleView[]): WabaChatMode {
  const def = rules.find((r) => r.scope === "default");
  return def ? def.mode : "auto";
}

function modeLabel(mode: WabaChatMode): string {
  return MODE_OPTIONS.find((item) => item.value === mode)?.label ?? mode;
}

function modeHint(mode: WabaChatMode): string {
  return MODE_OPTIONS.find((item) => item.value === mode)?.hint ?? "";
}

function safeConversationId(raw: string): string | null {
  const trimmed = raw.trim();
  return /^[A-Za-z0-9_.:@+-]{1,120}$/.test(trimmed) ? trimmed : null;
}

function teachKnowledgeGapPrompt(conversationId: string): string {
  const safe = safeConversationId(conversationId);
  return safe
    ? `Teach FAQ for ${safe} (knowledge gap) and resume AI`
    : "Teach FAQ for a paused WhatsApp chat (knowledge gap) and resume AI";
}

export default function WhatsAppAiControlSection({
  installId,
  isOwner,
  activeProvider,
  view = "ai",
  onSwitchTab,
  onChanged,
  onOpenSetupChat,
}: {
  installId: string;
  isOwner: boolean;
  activeProvider: WhatsAppProvider | null;
  view?: "ai" | "debug";
  onSwitchTab?: (tab: WhatsAppSettingsTab) => void;
  onChanged?: () => void;
  onOpenSetupChat?: (prompt?: string) => void;
}) {
  const t = useTranslate();
  const headingId = useId();
  const debugHeadingId = useId();

  const [state, setState] = useState<WabaAiControlState | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [loadErrorCode, setLoadErrorCode] = useState<string | null>(null);
  const [appAgentState, setAppAgentState] = useState<AppAgentReadState | null>(null);
  const [profileSummaries, setProfileSummaries] = useState<AgentProfileSummary[] | null>(null);
  const [wabaProfileRequired, setWabaProfileRequired] = useState(false);
  const [bindingBusy, setBindingBusy] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  // Progressive-disclosure states
  const [manualSetupOpen, setManualSetupOpen] = useState(false);
  const [editFallbackOpen, setEditFallbackOpen] = useState(false);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [debugTraceOpen, setDebugTraceOpen] = useState(false);

  // Policy draft fields
  const [unknownFallback, setUnknownFallback] = useState<WabaUnknownFallback>("acknowledge");
  const [ackTemplate, setAckTemplate] = useState("");
  const [escalationChannel, setEscalationChannel] = useState("");

  // Optional scoped override draft
  const [overrideScope, setOverrideScope] = useState<Exclude<WabaRuleScope, "default">>("chat");
  const [overrideKey, setOverrideKey] = useState("");
  const [overrideMode, setOverrideMode] = useState<WabaChatMode>("off");

  // Debug simulator (owner only)
  const [debugStatus, setDebugStatus] = useState<WabaDebugStatusView | null>(null);
  const [debugBusy, setDebugBusy] = useState<string | null>(null);
  const [debugError, setDebugError] = useState<string | null>(null);
  const [debugConversationId, setDebugConversationId] = useState(DEFAULT_DEBUG_JID);
  const [debugPreset, setDebugPreset] = useState<"known" | "unknown" | "takeover" | "custom">("known");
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
        const [aiResult, agentResult, profilesResult] = await Promise.allSettled([
          readWabaAiControlState(installId, signal),
          workspaceApps.appAgent(installId, signal),
          workspaceApps.activeAgentProfileSummaries(signal),
        ]);
        if (signal?.aborted) return;

        if (agentResult.status === "fulfilled") {
          setAppAgentState({ supported: true, selection: agentResult.value });
        } else {
          setAppAgentState({ supported: false });
        }

        if (profilesResult.status === "fulfilled") {
          setProfileSummaries(profilesResult.value);
        } else {
          setProfileSummaries(null);
        }

        if (aiResult.status === "rejected") {
          const err = aiResult.reason;
          if (isProfileRequiredError(err)) {
            setLoadErrorCode("waba_agent_profile_required");
            setWabaProfileRequired(true);
            setLoadError(
              t(
                "Add and bind a WhatsApp AI specialist (@whatsapp-cs) before enabling WhatsApp AI auto-reply.",
              ),
            );
          } else {
            setLoadErrorCode(err instanceof ApiError ? (err.code ?? null) : null);
            setLoadError(formatErr(err, t("Could not load AI Agent settings.")));
          }
          return;
        }

        const next = aiResult.value;
        setState(next);
        setLoadError(null);
        setLoadErrorCode(null);
        if (
          agentResult.status === "fulfilled" &&
          agentResult.value.agent !== null &&
          !agentResult.value.stale
        ) {
          setWabaProfileRequired(false);
        }
        if (next) syncPolicyDraft(next);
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
    setLoadErrorCode(null);
    setAppAgentState(null);
    setProfileSummaries(null);
    setWabaProfileRequired(false);
    setNotice(null);
    setActionError(null);
    setDebugStatus(null);
    setDebugLastResult(null);
    setEditFallbackOpen(false);
    const controller = new AbortController();
    void refreshAiState(controller.signal);
    return () => controller.abort();
  }, [refreshAiState]);

  useEffect(() => {
    if (!isOwner || view !== "debug" || !loaded || !state) return;
    const controller = new AbortController();
    void refreshDebug(controller.signal);
    return () => controller.abort();
  }, [isOwner, view, loaded, state, refreshDebug]);

  if (!loaded || (!state && !loadError)) {
    return null;
  }

  const renderMissingAgentCard = (alertMessage?: string) => (
    <section
      className="wa-conn-card wa-agent-status-card is-empty"
      data-waba-agent-status="missing"
    >
      <div className="wa-conn-head">
        <div className="wa-conn-identity">
          <span className="wa-section-icon wa-section-icon--warn" aria-hidden="true">
            <IconWarning size={18} />
          </span>
          <div className="wa-conn-identity-text">
            <div className="wa-agent-status-title-row">
              <h3>{t("Add a WhatsApp AI specialist (@whatsapp-cs)")}</h3>
              <span className="wa-badge warn">{t("No WABA agent profile")}</span>
            </div>
            <p>
              {alertMessage ??
                t(
                  "WhatsApp AI auto-reply requires a dedicated WhatsApp CS Agent profile rather than your Personal Assistant.",
                )}
            </p>
          </div>
        </div>
        <div className="wa-conn-head-right">
          {isOwner ? (
            <a
              className="btn btn-primary btn-sm"
              href={HIRE_WHATSAPP_CS_HREF}
              onClick={handleSpaNavigation(HIRE_WHATSAPP_CS_HREF)}
            >
              {t("Add @whatsapp-cs")}
            </a>
          ) : (
            <span className="wa-badge muted">
              {t("Ask a workspace owner to add @whatsapp-cs in Agents.")}
            </span>
          )}
        </div>
      </div>
    </section>
  );

  if (loadError && !state) {
    if (loadErrorCode === "waba_agent_profile_required") {
      return (
        <section className="wa-ai-stack" aria-labelledby={headingId}>
          <h2 id={headingId} className="sr-only">
            {t("AI Agent & Auto-Response")}
          </h2>
          {renderMissingAgentCard(loadError)}
        </section>
      );
    }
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
  const gapPause = state.pauses.find((p) => p.reason === "knowledge_gap") ?? null;

  const reportAiError = (err: unknown, fallback: string, setter: (msg: string | null) => void) => {
    if (isProfileRequiredError(err)) {
      setWabaProfileRequired(true);
      setter(
        t(
          "Add and bind a WhatsApp AI specialist (@whatsapp-cs) before enabling WhatsApp AI auto-reply.",
        ),
      );
      return;
    }
    setter(formatErr(err, fallback));
  };

  const handleBindAgent = async (profileId: string) => {
    if (!isOwner || bindingBusy || !appAgentState?.supported) return;
    setBindingBusy(true);
    setActionError(null);
    setNotice(null);
    try {
      await workspaceApps.setAppAgent(installId, appAgentState.selection, profileId);
      setWabaProfileRequired(false);
      await refreshAiState();
      setNotice(t("WhatsApp AI specialist bound."));
      onChanged?.();
    } catch (err) {
      reportAiError(err, t("Could not bind WhatsApp AI specialist."), setActionError);
    } finally {
      setBindingBusy(false);
    }
  };

  const handleModeChange = async (mode: WabaChatMode) => {
    if (!isOwner || busy !== null) return;
    setBusy(`mode:${mode}`);
    setActionError(null);
    setNotice(null);
    try {
      await upsertWabaAiRule(installId, { scope: "default", scope_key: "", mode });
      await refreshAiState();
      setNotice(t("Reply mode updated."));
      onChanged?.();
    } catch (err) {
      reportAiError(err, t("Could not update reply mode."), setActionError);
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
      setEditFallbackOpen(false);
      setNotice(t("Unknown-question escalation policy saved."));
      onChanged?.();
    } catch (err) {
      reportAiError(err, t("Could not save escalation policy."), setActionError);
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
      if (view === "debug") await refreshDebug();
      setNotice(t("AI auto-reply resumed for chat."));
      onChanged?.();
    } catch (err) {
      reportAiError(err, t("Could not resume AI for chat."), setActionError);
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
      setNotice(t("Chat override saved."));
      onChanged?.();
    } catch (err) {
      reportAiError(err, t("Could not save chat rule."), setActionError);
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
      setNotice(t("Chat override removed."));
      onChanged?.();
    } catch (err) {
      reportAiError(err, t("Could not delete chat rule."), setActionError);
    } finally {
      setBusy(null);
    }
  };

  const launchOnboardingChat = (prompt = "Set up my WhatsApp CS Agent") => {
    onOpenSetupChat?.(prompt);
  };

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
      reportAiError(err, t("Debug trigger failed."), setDebugError);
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

  const fallbackTarget = state.policy?.escalation_channel?.trim() || t("workspace owner");
  const fallbackSummary =
    (state.policy?.unknown_fallback ?? unknownFallback) === "silent"
      ? t("Stay silent & notify {target}").replace("{target}", () => fallbackTarget)
      : t("Acknowledge politely & notify {target}").replace("{target}", () => fallbackTarget);

  const renderModeAndPolicyList = (isPendingSetup: boolean) => (
    <div className="wa-list-card">
      <div className="wa-list-row">
        <div className="wa-list-row-top">
          <div className="wa-row-info">
            <strong className="wa-row-title-inline">
              <span>{t("Reply mode")}</span>
              {isPendingSetup && (
                <span className="wa-badge warn">{t("Pending onboarding")}</span>
              )}
            </strong>
            <span>{t(modeHint(currentDefaultMode))}</span>
          </div>
          <div className="wa-seg" role="radiogroup" aria-label={t("Reply mode")}>
            {MODE_OPTIONS.map((opt) => {
              const selected = currentDefaultMode === opt.value;
              return (
                <button
                  key={opt.value}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  className="wa-seg-btn"
                  data-selected={selected ? "true" : undefined}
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
      </div>

      <div className="wa-list-row">
        <div className="wa-list-row-top">
          <div className="wa-row-info">
            <strong>{t("When AI doesn’t know")}</strong>
            <span>{fallbackSummary}</span>
          </div>
          {isOwner && (
            <Button
              type="button"
              size="sm"
              variant="secondary"
              aria-expanded={editFallbackOpen}
              onClick={() => {
                if (!editFallbackOpen && state.policy) syncPolicyDraft(state);
                setEditFallbackOpen((open) => !open);
              }}
            >
              {editFallbackOpen ? t("Close") : t("Edit")}
            </Button>
          )}
        </div>

        {editFallbackOpen && isOwner && (
          <div className="wa-inline-drawer">
            <div className="wa-ai-policy-grid">
              <label className="wa-ai-field">
                <span>{t("Fallback action")}</span>
                <select
                  aria-label={t("Fallback action")}
                  value={unknownFallback}
                  disabled={busy !== null}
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
                  disabled={busy !== null}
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
                    disabled={busy !== null}
                    onChange={(e) => setAckTemplate(e.target.value)}
                  />
                </label>
              )}
            </div>
            <div className="wa-inline-drawer-actions">
              <Button
                type="button"
                size="sm"
                variant="ghost"
                disabled={busy !== null}
                onClick={() => setEditFallbackOpen(false)}
              >
                {t("Cancel")}
              </Button>
              <Button
                type="button"
                size="sm"
                variant="primary"
                loading={busy === "policy"}
                disabled={busy !== null}
                onClick={() => void handleSavePolicy()}
              >
                {t("Save policy")}
              </Button>
            </div>
          </div>
        )}
      </div>

      {!isPendingSetup && activeRoutine && (
        <div className="wa-list-row">
          <div className="wa-list-row-top">
            <div className="wa-row-info">
              <strong>{t("Knowledge & routine")}</strong>
              <span>
                {activeRoutine.name} (@{activeRoutine.agent_alias}) ·{" "}
                {anyAutoReplyTool
                  ? t("WhatsApp Auto-Reply enabled")
                  : t("Enable WhatsApp Auto-Reply in Agent Profile → Tools")}
              </span>
            </div>
            {isOwner && (
              <Button
                type="button"
                size="sm"
                variant="secondary"
                onClick={() =>
                  launchOnboardingChat("Update my WhatsApp CS Agent knowledge, FAQs, and tone")
                }
              >
                {t("Update in Chat")}
              </Button>
            )}
          </div>
        </div>
      )}
    </div>
  );

  const renderAdvancedAccordion = () => {
    const meta = t("{pauses} paused · {rules} overrides · 3/10m cap")
      .replace("{pauses}", () => String(state.pauses.length))
      .replace("{rules}", () => String(scopedRules.length));

    return (
      <div className="wa-accordion" data-open={advancedOpen ? "true" : "false"}>
        <button
          type="button"
          className="wa-accordion-trigger"
          aria-expanded={advancedOpen}
          onClick={() => setAdvancedOpen((open) => !open)}
        >
          <span className="wa-accordion-left">
            <span className="wa-accordion-chevron" aria-hidden="true">▸</span>
            <span>{t("Advanced rules, paused chats & safety limits")}</span>
          </span>
          <span className="wa-accordion-meta">{meta}</span>
        </button>

        {advancedOpen && (
          <div className="wa-accordion-body">
            <div className="wa-ai-section-block">
              <div className="wa-ai-row-meta">
                <strong>{t("Paused Chats")} ({state.pauses.length})</strong>
                <span>{t("Chats temporarily paused for human takeover or missing FAQ knowledge.")}</span>
              </div>
              {state.pauses.length > 0 ? (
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
                          <span className={isGap ? "wa-badge warn" : "wa-badge muted"}>
                            {isGap ? t("Knowledge gap") : pause.reason || t("Paused")}
                          </span>
                        </div>
                        {isOwner && (
                          <div className="wa-actions-row">
                            {isGap && (
                              <Button
                                type="button"
                                size="sm"
                                variant="secondary"
                                onClick={() =>
                                  launchOnboardingChat(teachKnowledgeGapPrompt(pause.conversation_id))
                                }
                              >
                                {t("Teach & Resume")}
                              </Button>
                            )}
                            <Button
                              type="button"
                              size="sm"
                              variant="ghost"
                              disabled={busy !== null}
                              onClick={() => void handleResumeChat(pause.conversation_id)}
                            >
                              {t("Resume AI")}
                            </Button>
                          </div>
                        )}
                      </li>
                    );
                  })}
                </ul>
              ) : (
                <p className="wa-empty-hint">{t("No paused chats.")}</p>
              )}
            </div>

            <div className="wa-ai-section-block">
              <div className="wa-ai-row-meta">
                <strong>{t("Per-Chat & Channel Overrides")}</strong>
                <span>{t("Override the default reply mode for specific phone JIDs, tags, or channels.")}</span>
              </div>
              {scopedRules.length > 0 && (
                <ul className="wa-ai-list">
                  {scopedRules.map((rule) => (
                    <li key={rule.rule_id} className="wa-ai-list-item">
                      <div className="wa-ai-list-main">
                        <span className="wa-badge muted">{rule.scope}</span>
                        <code>{rule.scope_key}</code>
                        <span className="wa-badge accent">{t(modeLabel(rule.mode))}</span>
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

            <div className="wa-mini-row">
              <span>
                <strong>{t("Safety bounds")}:</strong>{" "}
                {t("Auto-pause 30m after human reply · Max 3 auto-replies / 10m · Grounded answers only")}
              </span>
              <span className={anyAutoReplyTool ? "wa-badge ok" : "wa-badge warn"}>
                {anyAutoReplyTool ? t("Auto-Reply Tool On") : t("Auto-Reply Tool Off")}
              </span>
            </div>
          </div>
        )}
      </div>
    );
  };

  if (view === "debug") {
    if (!isOwner) return null;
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
                  href={HIRE_WHATSAPP_CS_HREF}
                  onClick={handleSpaNavigation(HIRE_WHATSAPP_CS_HREF)}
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
                {!activeRoutine && (
                  <Button
                    type="button"
                    size="sm"
                    variant="primary"
                    onClick={() => launchOnboardingChat("Set up my WhatsApp CS Agent")}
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

  const boundAgent =
    appAgentState?.supported && !appAgentState.selection.stale
      ? appAgentState.selection.agent
      : null;
  const activeWhatsappProfile =
    profileSummaries?.find((p) => p.status === "active" && p.catalogue === "whatsapp-cs") ?? null;
  const boundProfile = boundAgent
    ? profileSummaries?.find((p) => p.id === boundAgent.id) ?? null
    : null;
  const noWabaProfile =
    wabaProfileRequired ||
    (profileSummaries !== null && !activeWhatsappProfile && !boundAgent) ||
    (appAgentState?.supported === true && !boundAgent && !activeWhatsappProfile && !activeRoutine);

  const renderWabaAgentStatusCard = () => {
    if (boundAgent) {
      const manageHref = `/apps/manage/${encodeURIComponent(installId)}`;
      return (
        <section
          className="wa-conn-card wa-agent-status-card is-bound"
          data-waba-agent-status="bound"
        >
          <div className="wa-conn-head">
            <div className="wa-conn-identity">
              <span className="wa-section-icon" aria-hidden="true">
                <IconCheck size={18} />
              </span>
              <div className="wa-conn-identity-text">
                <div className="wa-agent-status-title-row">
                  <h3>{t("WhatsApp AI specialist")}</h3>
                  <span className="wa-badge ok">{t("Bound")}</span>
                </div>
                <p>
                  @{boundAgent.name}
                  {boundProfile?.catalogue === "whatsapp-cs"
                    ? " · @whatsapp-cs"
                    : activeRoutine
                      ? ` · ${activeRoutine.name}`
                      : ""}
                </p>
              </div>
            </div>
            {isOwner && (
              <div className="wa-conn-head-right">
                <a
                  className="btn btn-secondary btn-sm"
                  href={manageHref}
                  onClick={handleSpaNavigation(manageHref)}
                >
                  {t("Manage agent")}
                </a>
              </div>
            )}
          </div>
        </section>
      );
    }

    if (activeWhatsappProfile) {
      const manageHref = `/apps/manage/${encodeURIComponent(installId)}`;
      return (
        <section
          className="wa-conn-card wa-agent-status-card is-unbound"
          data-waba-agent-status="unbound"
        >
          <div className="wa-conn-head">
            <div className="wa-conn-identity">
              <span className="wa-section-icon wa-section-icon--warn" aria-hidden="true">
                <IconWarning size={18} />
              </span>
              <div className="wa-conn-identity-text">
                <div className="wa-agent-status-title-row">
                  <h3>{t("No specialist bound to WhatsApp")}</h3>
                  <span className="wa-badge warn">{t("Unassigned")}</span>
                </div>
                <p>
                  {t(
                    "@{name} is ready in your workspace. Bind it as the default WhatsApp AI agent so auto-replies use your CS specialist instead of Personal Assistant.",
                  ).replace("{name}", () => activeWhatsappProfile.name)}
                </p>
              </div>
            </div>
            {isOwner && (
              <div className="wa-conn-head-right">
                {appAgentState?.supported ? (
                  <Button
                    type="button"
                    size="sm"
                    variant="primary"
                    loading={bindingBusy}
                    disabled={busy !== null || bindingBusy}
                    onClick={() => void handleBindAgent(activeWhatsappProfile.id)}
                  >
                    {t("Bind @{name}").replace("{name}", () => activeWhatsappProfile.name)}
                  </Button>
                ) : (
                  <a
                    className="btn btn-primary btn-sm"
                    href={manageHref}
                    onClick={handleSpaNavigation(manageHref)}
                  >
                    {t("Manage agent")}
                  </a>
                )}
              </div>
            )}
          </div>
        </section>
      );
    }

    if (noWabaProfile) {
      return renderMissingAgentCard();
    }

    return null;
  };

  return (
    <section className="wa-ai-stack" aria-labelledby={headingId}>
      {actionError && (
        <div className="wa-feedback" data-tone="bad" role="alert">
          <IconWarning size={15} className="wa-feedback-icon" />
          <span className="wa-feedback-text">{actionError}</span>
          {wabaProfileRequired && isOwner && (
            <a
              className="btn btn-sm"
              href={HIRE_WHATSAPP_CS_HREF}
              onClick={handleSpaNavigation(HIRE_WHATSAPP_CS_HREF)}
            >
              {t("Add @whatsapp-cs")}
            </a>
          )}
        </div>
      )}

      {notice && (
        <div className="wa-feedback" data-tone="ok" role="status">
          <IconCheck size={15} className="wa-feedback-icon" />
          <span className="wa-feedback-text">{notice}</span>
        </div>
      )}

      {renderWabaAgentStatusCard()}

      {!activeRoutine ? (
        <>
          {!noWabaProfile && (
            <section className="wa-conn-card wa-onboard-hero">
              <div className="wa-onboard-hero-copy">
                <h2 id={headingId}>{t("Set up your WhatsApp CS Agent")}</h2>
                <p>
                  {t(
                    "Start setup in Assistant chat to share your business info, FAQs, and tone using guided A2UI forms. Automatic replies stay paused until you review and activate.",
                  )}
                </p>
              </div>
              <div className="wa-onboard-actions">
                {isOwner ? (
                  <>
                    <Button
                      type="button"
                      variant="primary"
                      icon={<IconThreads size={14} />}
                      onClick={() => launchOnboardingChat("Set up my WhatsApp CS Agent")}
                    >
                      {t("Start Setup in Chat")}
                    </Button>
                    {onSwitchTab && (
                      <Button
                        type="button"
                        variant="ghost"
                        onClick={() => onSwitchTab("debug")}
                      >
                        {t("Test dry-run gate")}
                      </Button>
                    )}
                  </>
                ) : (
                  <span className="wa-badge muted">
                    {t("Ask a workspace owner to run CS Agent setup")}
                  </span>
                )}
              </div>
              <div className="wa-onboard-foot">
                <span>{t("Grounded answers only")}</span>
                <span aria-hidden="true">·</span>
                <span>{t("Pauses 30m on human takeover")}</span>
                <span aria-hidden="true">·</span>
                <span>{t("Escalates unknown questions")}</span>
              </div>
            </section>
          )}
          {noWabaProfile && (
            <h2 id={headingId} className="sr-only">
              {t("AI Agent & Auto-Response")}
            </h2>
          )}

          <div className="wa-accordion" data-open={manualSetupOpen ? "true" : "false"}>
            <button
              type="button"
              className="wa-accordion-trigger"
              aria-expanded={manualSetupOpen}
              onClick={() => setManualSetupOpen((open) => !open)}
            >
              <span className="wa-accordion-left">
                <span className="wa-accordion-chevron" aria-hidden="true">▸</span>
                <span>{t("Configure defaults manually")}</span>
              </span>
              <span className="wa-accordion-meta">{t("Reply mode · Fallback · Advanced")}</span>
            </button>
            {manualSetupOpen && (
              <div className="wa-accordion-body">
                {renderModeAndPolicyList(true)}
                {renderAdvancedAccordion()}
              </div>
            )}
          </div>
        </>
      ) : (
        <>
          <h2 id={headingId} className="sr-only">
            {t("AI Agent & Auto-Response")}
          </h2>

          {gapPause && (
            <div className="wa-attention-strip" role="status">
              <div className="wa-attention-text">
                <strong>{t("1 chat waiting for an answer")}</strong>
                <span> · </span>
                <code>{gapPause.conversation_id}</code>
              </div>
              {isOwner && (
                <div className="wa-actions-row">
                  <Button
                    type="button"
                    size="sm"
                    variant="primary"
                    onClick={() =>
                      launchOnboardingChat(teachKnowledgeGapPrompt(gapPause.conversation_id))
                    }
                  >
                    {t("Teach & Resume")}
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    variant="secondary"
                    disabled={busy !== null}
                    onClick={() => void handleResumeChat(gapPause.conversation_id)}
                  >
                    {t("Resume AI")}
                  </Button>
                </div>
              )}
            </div>
          )}

          {renderModeAndPolicyList(false)}
          {renderAdvancedAccordion()}
        </>
      )}
    </section>
  );
}
