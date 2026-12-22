import { useCallback, useEffect, useId, useState } from "react";
import Button from "../../ui/Button";
import { IconCheck, IconWarning } from "../../ui/icons";
import { ApiError } from "../../lib/apiError";
import { useTranslate } from "../../lib/locale";
import {
  workspaceApps,
  type AgentProfileSummary,
  type AppAgentSelection,
} from "./workspaceApps";
import {
  deleteWabaAiRule,
  readWabaAiControlState,
  saveWabaAiPolicy,
  setWabaChatPause,
  upsertWabaAiRule,
  type WabaAiControlState,
  type WabaChatMode,
  type WabaRuleScope,
  type WabaUnknownFallback,
  type WhatsAppProvider,
} from "./whatsappSettings";
import {
  HIRE_WHATSAPP_CS_HREF,
  handleSpaNavigation,
  WhatsAppAgentStatusCard,
  WhatsAppMissingAgentCard,
} from "./WhatsAppAiAgentStatusCard";
import {
  defaultRuleMode,
  teachKnowledgeGapPrompt,
  WhatsAppAiAdvancedAccordion,
  WhatsAppAiModePolicyCard,
} from "./WhatsAppAiPolicyPanels";
import WhatsAppAiDebugSection, {
  formatErr,
  isProfileRequiredError,
} from "./WhatsAppAiDebugSection";
import WhatsAppAiOnboardHero from "./WhatsAppAiOnboardHero";

export type WhatsAppSettingsTab = "ai" | "connection" | "debug";

type AppAgentReadState =
  | { supported: true; selection: AppAgentSelection }
  | { supported: false };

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

  // Policy draft fields
  const [unknownFallback, setUnknownFallback] = useState<WabaUnknownFallback>("acknowledge");
  const [ackTemplate, setAckTemplate] = useState("");
  const [escalationChannel, setEscalationChannel] = useState("");

  // Optional scoped override draft
  const [overrideScope, setOverrideScope] = useState<Exclude<WabaRuleScope, "default">>("chat");
  const [overrideKey, setOverrideKey] = useState("");
  const [overrideMode, setOverrideMode] = useState<WabaChatMode>("off");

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
    setEditFallbackOpen(false);
    const controller = new AbortController();
    void refreshAiState(controller.signal);
    return () => controller.abort();
  }, [refreshAiState]);

  if (!loaded || (!state && !loadError)) {
    return null;
  }

  if (loadError && !state) {
    if (loadErrorCode === "waba_agent_profile_required") {
      return (
        <section className="wa-ai-stack" aria-labelledby={headingId}>
          <h2 id={headingId} className="sr-only">
            {t("AI Agent & Auto-Response")}
          </h2>
          <WhatsAppMissingAgentCard isOwner={isOwner} alertMessage={loadError} />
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

  const renderModeAndPolicyList = (isPendingSetup: boolean) => (
    <WhatsAppAiModePolicyCard
      isPendingSetup={isPendingSetup}
      isOwner={isOwner}
      state={state}
      currentDefaultMode={currentDefaultMode}
      activeRoutine={activeRoutine}
      anyAutoReplyTool={anyAutoReplyTool}
      busy={busy}
      editFallbackOpen={editFallbackOpen}
      unknownFallback={unknownFallback}
      ackTemplate={ackTemplate}
      escalationChannel={escalationChannel}
      onModeChange={(mode) => void handleModeChange(mode)}
      onToggleEditFallback={() => {
        if (!editFallbackOpen && state.policy) syncPolicyDraft(state);
        setEditFallbackOpen((open) => !open);
      }}
      onUnknownFallbackChange={setUnknownFallback}
      onAckTemplateChange={setAckTemplate}
      onEscalationChannelChange={setEscalationChannel}
      onSavePolicy={() => void handleSavePolicy()}
      onCancelEditFallback={() => setEditFallbackOpen(false)}
      onOpenOnboardingChat={launchOnboardingChat}
    />
  );

  const renderAdvancedAccordion = () => (
    <WhatsAppAiAdvancedAccordion
      isOwner={isOwner}
      pauses={state.pauses}
      scopedRules={scopedRules}
      anyAutoReplyTool={anyAutoReplyTool}
      advancedOpen={advancedOpen}
      busy={busy}
      overrideScope={overrideScope}
      overrideKey={overrideKey}
      overrideMode={overrideMode}
      onToggleOpen={() => setAdvancedOpen((open) => !open)}
      onOverrideScopeChange={setOverrideScope}
      onOverrideKeyChange={setOverrideKey}
      onOverrideModeChange={setOverrideMode}
      onAddOverride={() => void handleAddOverride()}
      onDeleteRule={(ruleId) => void handleDeleteRule(ruleId)}
      onResumeChat={(conversationId) => void handleResumeChat(conversationId)}
      onOpenOnboardingChat={launchOnboardingChat}
    />
  );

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

  const debugSection = isOwner ? (
    <WhatsAppAiDebugSection
      key={installId}
      installId={installId}
      active={view === "debug"}
      isOwner={isOwner}
      state={state}
      activeProvider={activeProvider}
      hasActiveRoutine={activeRoutine !== null}
      wabaProfileRequired={wabaProfileRequired}
      onProfileRequired={() => setWabaProfileRequired(true)}
      refreshAiState={refreshAiState}
      onStartSetup={() => launchOnboardingChat("Set up my WhatsApp CS Agent")}
      hireHref={HIRE_WHATSAPP_CS_HREF}
      onNavigate={handleSpaNavigation}
    />
  ) : null;

  return (
    <>
      {debugSection}
      {view !== "debug" && (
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

      <WhatsAppAgentStatusCard
        installId={installId}
        isOwner={isOwner}
        boundAgent={boundAgent}
        boundProfile={boundProfile}
        activeWhatsappProfile={activeWhatsappProfile}
        activeRoutine={activeRoutine}
        noWabaProfile={noWabaProfile}
        appAgentSupported={appAgentState?.supported === true}
        bindingBusy={bindingBusy}
        actionBusy={busy !== null}
        onBindAgent={(profileId) => void handleBindAgent(profileId)}
      />

      {!activeRoutine ? (
        <>
          {!noWabaProfile && (
            <WhatsAppAiOnboardHero
              headingId={headingId}
              isOwner={isOwner}
              onStartSetup={() => launchOnboardingChat("Set up my WhatsApp CS Agent")}
              onOpenDebug={onSwitchTab ? () => onSwitchTab("debug") : undefined}
            />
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
      )}
    </>
  );
}
