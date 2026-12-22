import Button from "../../ui/Button";
import { useTranslate } from "../../lib/locale";
import type {
  WabaAiControlState,
  WabaChatMode,
  WabaChatRuleView,
  WabaRuleScope,
  WabaUnknownFallback,
} from "./whatsappSettings";

export const MODE_OPTIONS: ReadonlyArray<{ value: WabaChatMode; label: string; hint: string }> = [
  { value: "auto", label: "Auto-Reply", hint: "Replies automatically from grounded FAQs; escalates unknowns." },
  { value: "assist", label: "Copilot", hint: "Drafts suggested replies in Inbox for review." },
  { value: "mention", label: "@Mention", hint: "Replies only when mentioned." },
  { value: "read_only", label: "Read-only", hint: "Reads context without sending." },
  { value: "off", label: "Off", hint: "AI stays silent on inbound chats." },
];

export function defaultRuleMode(rules: readonly WabaChatRuleView[]): WabaChatMode {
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

export function teachKnowledgeGapPrompt(conversationId: string): string {
  const safe = safeConversationId(conversationId);
  return safe
    ? `Teach FAQ for ${safe} (knowledge gap) and resume AI`
    : "Teach FAQ for a paused WhatsApp chat (knowledge gap) and resume AI";
}

export function WhatsAppAiModePolicyCard({
  isPendingSetup,
  isOwner,
  state,
  currentDefaultMode,
  activeRoutine,
  anyAutoReplyTool,
  busy,
  editFallbackOpen,
  unknownFallback,
  ackTemplate,
  escalationChannel,
  onModeChange,
  onToggleEditFallback,
  onUnknownFallbackChange,
  onAckTemplateChange,
  onEscalationChannelChange,
  onSavePolicy,
  onCancelEditFallback,
  onOpenOnboardingChat,
}: {
  isPendingSetup: boolean;
  isOwner: boolean;
  state: WabaAiControlState;
  currentDefaultMode: WabaChatMode;
  activeRoutine: WabaAiControlState["routines"][number] | null;
  anyAutoReplyTool: boolean;
  busy: string | null;
  editFallbackOpen: boolean;
  unknownFallback: WabaUnknownFallback;
  ackTemplate: string;
  escalationChannel: string;
  onModeChange: (mode: WabaChatMode) => void;
  onToggleEditFallback: () => void;
  onUnknownFallbackChange: (value: WabaUnknownFallback) => void;
  onAckTemplateChange: (value: string) => void;
  onEscalationChannelChange: (value: string) => void;
  onSavePolicy: () => void;
  onCancelEditFallback: () => void;
  onOpenOnboardingChat: (prompt: string) => void;
}) {
  const t = useTranslate();

  const fallbackTarget = state.policy?.escalation_channel?.trim() || t("workspace owner");
  const fallbackSummary =
    (state.policy?.unknown_fallback ?? unknownFallback) === "silent"
      ? t("Stay silent & notify {target}").replace("{target}", () => fallbackTarget)
      : t("Acknowledge politely & notify {target}").replace("{target}", () => fallbackTarget);

  return (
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
                  onClick={() => void onModeChange(opt.value)}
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
              onClick={onToggleEditFallback}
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
                  onChange={(e) => onUnknownFallbackChange(e.target.value as WabaUnknownFallback)}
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
                  onChange={(e) => onEscalationChannelChange(e.target.value)}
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
                    onChange={(e) => onAckTemplateChange(e.target.value)}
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
                onClick={onCancelEditFallback}
              >
                {t("Cancel")}
              </Button>
              <Button
                type="button"
                size="sm"
                variant="primary"
                loading={busy === "policy"}
                disabled={busy !== null}
                onClick={() => void onSavePolicy()}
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
                  onOpenOnboardingChat("Update my WhatsApp CS Agent knowledge, FAQs, and tone")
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
}

export function WhatsAppAiAdvancedAccordion({
  isOwner,
  pauses,
  scopedRules,
  anyAutoReplyTool,
  advancedOpen,
  busy,
  overrideScope,
  overrideKey,
  overrideMode,
  onToggleOpen,
  onOverrideScopeChange,
  onOverrideKeyChange,
  onOverrideModeChange,
  onAddOverride,
  onDeleteRule,
  onResumeChat,
  onOpenOnboardingChat,
}: {
  isOwner: boolean;
  pauses: WabaAiControlState["pauses"];
  scopedRules: WabaChatRuleView[];
  anyAutoReplyTool: boolean;
  advancedOpen: boolean;
  busy: string | null;
  overrideScope: Exclude<WabaRuleScope, "default">;
  overrideKey: string;
  overrideMode: WabaChatMode;
  onToggleOpen: () => void;
  onOverrideScopeChange: (scope: Exclude<WabaRuleScope, "default">) => void;
  onOverrideKeyChange: (key: string) => void;
  onOverrideModeChange: (mode: WabaChatMode) => void;
  onAddOverride: () => void;
  onDeleteRule: (ruleId: string) => void;
  onResumeChat: (conversationId: string) => void;
  onOpenOnboardingChat: (prompt: string) => void;
}) {
  const t = useTranslate();

  const meta = t("{pauses} paused · {rules} overrides · 3/10m cap")
    .replace("{pauses}", () => String(pauses.length))
    .replace("{rules}", () => String(scopedRules.length));

  return (
    <div className="wa-accordion" data-open={advancedOpen ? "true" : "false"}>
      <button
        type="button"
        className="wa-accordion-trigger"
        aria-expanded={advancedOpen}
        onClick={onToggleOpen}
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
              <strong>{t("Paused Chats")} ({pauses.length})</strong>
              <span>{t("Chats temporarily paused for human takeover or missing FAQ knowledge.")}</span>
            </div>
            {pauses.length > 0 ? (
              <ul className="wa-ai-list">
                {pauses.map((pause) => {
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
                                onOpenOnboardingChat(teachKnowledgeGapPrompt(pause.conversation_id))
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
                            onClick={() => void onResumeChat(pause.conversation_id)}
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
                        onClick={() => void onDeleteRule(rule.rule_id)}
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
                  onChange={(e) => onOverrideScopeChange(e.target.value as Exclude<WabaRuleScope, "default">)}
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
                  onChange={(e) => onOverrideKeyChange(e.target.value)}
                />
                <select
                  aria-label={t("Override mode")}
                  value={overrideMode}
                  disabled={busy !== null}
                  onChange={(e) => onOverrideModeChange(e.target.value as WabaChatMode)}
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
                  onClick={() => void onAddOverride()}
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
}
