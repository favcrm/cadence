import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import type * as BarModule from "../src/features/app-shell/chat/TurnBar";
import type * as FailureModule from "../src/features/app-shell/chat/turnFailure";
import type * as StateModule from "../src/features/app-shell/chat/turnBarState";
import { LocaleTextProvider } from "../src/lib/localeText";
import { translateUiText } from "../src/lib/locale";
import type { MasterState } from "../src/lib/types";
import type { ThreadEntry } from "../src/features/home/thread";

declare function require(name: string): any;

const { TurnBar } = require("../src/features/app-shell/chat/TurnBar") as typeof BarModule;
const { classifyTurnFailure, extractProviderErrorText } =
  require("../src/features/app-shell/chat/turnFailure") as typeof FailureModule;
const { turnBarState } = require("../src/features/app-shell/chat/turnBarState") as typeof StateModule;

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(`turnBarRecovery: ${message}`);
}

function equal(a: unknown, b: unknown, message: string): void {
  if (JSON.stringify(a) !== JSON.stringify(b)) {
    throw new Error(`turnBarRecovery: ${message}: got ${JSON.stringify(a)}, expected ${JSON.stringify(b)}`);
  }
}

// 1. Failure extraction & classification across all six kinds.
{
  const anthropicCredits =
    '400 {"type":"error","error":{"type":"invalid_request_error","message":"Your credit balance is too low to access the Anthropic API. Please go to Plans & Billing to upgrade or purchase credits."}}';
  const c = classifyTurnFailure(anthropicCredits);
  equal(c.kind, "credits", "Anthropic low credit JSON classifies as credits");
  equal(c.canRetry, false, "credits failure marks canRetry false");
  check(c.title === "Model credits exhausted", "credits failure has concise title");
  check(!c.detail.includes('{"type":"error"'), "credits detail strips raw JSON");

  const billing =
    "Assistant could not run: billing is not set up for this company. The company owner needs to set up billing.";
  const b = classifyTurnFailure(billing);
  equal(b.kind, "credits", "billing setup sentence classifies as credits");
  equal(b.detail, billing, "billing setup detail keeps the exact runtime sentence");

  const tpm =
    '429 {"type":"error","error":{"type":"rate_limit_error","message":"This request would exceed your organization\'s rate limit of 30,000 input tokens per minute"}}';
  const r = classifyTurnFailure(tpm);
  equal(r.kind, "tpm_rate_limit", "429 TPM rate limit never falls into context_overflow");
  equal(r.canRetry, true, "TPM rate limit allows retry");

  const ctx =
    '400 {"error":{"message":"This model\'s maximum context length is 200000 tokens. However, your messages resulted in 214500 tokens (context_length_exceeded)"}}';
  const o = classifyTurnFailure(ctx);
  equal(o.kind, "context_overflow", "context_length_exceeded classifies as context_overflow");
  equal(o.canRetry, false, "context_overflow disables futile bare retry");

  const compactErr =
    "The conversation could not be compacted. Start a fresh conversation or split the task and retry.";
  const cf = classifyTurnFailure(compactErr);
  equal(cf.kind, "compaction_failed", "compaction failure has its own kind");
  equal(cf.detail, compactErr, "compaction failure preserves exact sentence");
  equal(cf.canRetry, false, "compaction failure suppresses retry");

  const oauth = "Google Drive call failed: invalid_grant (Token has been expired or revoked.)";
  const a = classifyTurnFailure(oauth);
  equal(a.kind, "auth_expired", "invalid_grant classifies as auth_expired");
  equal(a.canRetry, true, "auth_expired allows retry after reconnecting");

  const json500 = '502 {"error":{"message":"Upstream gateway timed out"}}';
  const gJson = classifyTurnFailure(json500);
  equal(gJson.kind, "generic", "502 classifies as generic");
  equal(gJson.detail, "Upstream gateway timed out", "raw JSON 502 unwraps clean error message");
  check(extractProviderErrorText("not json {broken").text === "not json {broken", "malformed JSON does not throw");

  const plainUnknown = "upstream 503: provider exploded";
  const gPlain = classifyTurnFailure(plainUnknown);
  equal(gPlain.kind, "generic", "plain unknown text is generic");
  equal(gPlain.detail, plainUnknown, "plain unknown text stays verbatim");
}

// 2. Per-class TurnBar rendered actions & suppression of futile Retry.
const fullActions: BarModule.TurnBarActions = {
  onCancel: () => undefined,
  onRetry: () => undefined,
  onSwitchModel: () => undefined,
  onCompact: () => undefined,
  onNewChat: () => undefined,
  onReconnect: () => undefined,
  onReview: () => undefined,
};

const renderFailed = (reason: string, actions: BarModule.TurnBarActions = fullActions, reconnecting = false) =>
  renderToStaticMarkup(
    createElement(
      LocaleTextProvider,
      { value: (s: string) => translateUiText(s, "en") },
      createElement(TurnBar, {
        state: { kind: "failed", reason, message: "m1" },
        reconnecting,
        actions,
      }),
    ),
  );

{
  const creditsHtml = renderFailed('400 {"error":{"message":"Your credit balance is too low"}}');
  check(creditsHtml.includes('data-failure-kind="credits"'), "credits bar exposes failure kind");
  check(creditsHtml.includes("data-turn-switch-model"), "credits bar shows Switch model");
  check(!creditsHtml.includes("data-turn-retry"), "credits bar suppresses futile Retry");
  check(!creditsHtml.includes("data-turn-upgrade"), "credits bar omits Upgrade plan when onUpgrade is absent");

  const creditsUpgradeHtml = renderFailed('400 {"error":{"message":"Your credit balance is too low"}}', {
    ...fullActions,
    onUpgrade: () => undefined,
  });
  check(creditsUpgradeHtml.includes("data-turn-upgrade"), "credits bar renders primary Upgrade plan when onUpgrade is set");
  check(creditsUpgradeHtml.includes('class="tb-btn tb-btn-primary"'), "Upgrade plan uses primary button emphasis");
  check(creditsUpgradeHtml.includes("Upgrade your plan or add extra usage to continue."), "credits bar shows actionable upgrade detail");
  check(creditsUpgradeHtml.includes("data-turn-switch-model"), "credits bar keeps secondary Switch model fallback");

  const creditsZhHtml = renderToStaticMarkup(
    createElement(
      LocaleTextProvider,
      { value: (s: string) => translateUiText(s, "zh-TW") },
      createElement(TurnBar, {
        state: { kind: "failed", reason: "insufficient_quota", message: "m1" },
        reconnecting: false,
        actions: { ...fullActions, onUpgrade: () => undefined },
      }),
    ),
  );
  check(creditsZhHtml.includes("模型額度已用盡"), "credits bar localizes title in zh-TW");
  check(creditsZhHtml.includes("升級方案"), "credits bar localizes Upgrade plan button in zh-TW");
  check(creditsZhHtml.includes("請升級方案或加購額外用量以繼續對話。"), "credits bar localizes upgrade detail in zh-TW");

  const overflowHtml = renderFailed("context_length_exceeded: prompt is too long");
  check(overflowHtml.includes('data-failure-kind="context_overflow"'), "overflow bar exposes failure kind");
  check(overflowHtml.includes("data-turn-compact"), "overflow bar shows Compact & continue");
  check(overflowHtml.includes("data-turn-new-chat"), "overflow bar shows New chat");
  check(!overflowHtml.includes("data-turn-retry"), "overflow bar omits bare Retry when compact/new exist");

  const overflowFallbackHtml = renderFailed("prompt is too long", { onRetry: () => undefined, onReview: () => undefined });
  check(overflowFallbackHtml.includes("data-turn-retry"), "overflow bar falls back to Retry when neither compact nor new chat is available");

  const compactionHtml = renderFailed(
    "The conversation could not be compacted. Start a fresh conversation or split the task and retry.",
  );
  check(compactionHtml.includes('data-failure-kind="compaction_failed"'), "compaction_failed bar exposes failure kind");
  check(compactionHtml.includes("data-turn-new-chat"), "compaction_failed bar offers New chat");
  check(compactionHtml.includes("data-turn-switch-model"), "compaction_failed bar offers Switch model");
  check(!compactionHtml.includes("data-turn-retry"), "compaction_failed bar omits futile Retry");

  const rateLimitHtml = renderFailed("429 Too Many Requests: tokens per minute exceeded");
  check(rateLimitHtml.includes('data-failure-kind="tpm_rate_limit"'), "TPM limit exposes failure kind");
  check(rateLimitHtml.includes("data-turn-retry"), "TPM limit offers Retry");
  check(rateLimitHtml.includes("data-turn-switch-model"), "TPM limit offers Switch model");
  check(!rateLimitHtml.includes("data-turn-compact"), "TPM limit never suggests compaction");

  const authHtml = renderFailed("OAuth refresh token expired (invalid_grant)");
  check(authHtml.includes('data-failure-kind="auth_expired"'), "auth_expired exposes failure kind");
  check(authHtml.includes("data-turn-reconnect"), "auth_expired offers Reconnect");
  check(authHtml.includes("data-turn-retry"), "auth_expired offers Retry");

  const genericHtml = renderFailed("upstream 503: provider exploded");
  check(genericHtml.includes('data-failure-kind="generic"'), "generic exposes failure kind");
  check(genericHtml.includes("data-turn-retry"), "generic offers Retry");

  const readOnlyHtml = renderFailed("429 rate limit", { onReview: () => undefined });
  check(!readOnlyHtml.includes("data-turn-retry") && !readOnlyHtml.includes("data-turn-switch-model"), "read-only hides all mutating recovery buttons");

  const reconnectingHtml = renderFailed("429 rate limit", fullActions, true);
  check(reconnectingHtml.includes('data-stale="true"'), "reconnecting marks bar stale");
  check(!reconnectingHtml.includes("data-turn-retry") && !reconnectingHtml.includes("data-turn-switch-model"), "reconnecting hides all action buttons");
}

// 3. turnBarState + TurnBar retrying support without perturbing idle/working.
{
  const ownEntries: ThreadEntry[] = [
    { seq: 1, role: "operator", kind: "message", text: "hi", message: "m1" },
  ];
  const master = (extra: Partial<MasterState>): MasterState =>
    ({
      alias: "master",
      provider: "cadence",
      endpoint_kind: "durable_object",
      live: true,
      session: { id: "c1" },
      identity: { name: "Master" } as any,
      ...extra,
    }) as MasterState;

  const retrying = turnBarState(
    {
      master: master({
        turn: {
          state: "retrying",
          message: "m1",
          conversation: "c1",
          since: 1_700_000_000,
          retry: { attempt: 2, max_attempts: 4, retry_after_secs: 15, reason: "429 TPM rate limit" },
        },
      }),
      entries: ownEntries,
      pendingMessages: [],
      awaitingApproval: false,
      reconnecting: false,
    },
    "c1",
  );
  equal(
    retrying,
    {
      kind: "retrying",
      attempt: 2,
      maxAttempts: 4,
      nextAtMs: 1_700_000_015_000,
      reason: "429 TPM rate limit",
      cancelMessage: "m1",
    },
    "retrying turn computes attempt, nextAtMs, reason, and own cancelMessage",
  );

  const retryingReconnecting = turnBarState(
    {
      master: master({
        turn: {
          state: "retrying",
          message: "m1",
          conversation: "c1",
          retry: { attempt: 1, max_attempts: 3 },
        },
      }),
      entries: ownEntries,
      pendingMessages: [],
      awaitingApproval: false,
      reconnecting: true,
    },
    "c1",
  );
  equal(retryingReconnecting.kind === "retrying" ? retryingReconnecting.cancelMessage : "wrong", null, "reconnecting withholds cancelMessage");

  const approvalWins = turnBarState(
    {
      master: master({
        turn: { state: "retrying", message: "m1", conversation: "c1", retry: { attempt: 1 } },
      }),
      entries: ownEntries,
      pendingMessages: [],
      awaitingApproval: true,
      reconnecting: false,
    },
    "c1",
  );
  equal(approvalWins, { kind: "approval" }, "awaitingApproval outranks retrying");

  const retryHtml = renderToStaticMarkup(
    createElement(TurnBar, {
      state: {
        kind: "retrying",
        attempt: 2,
        maxAttempts: 4,
        nextAtMs: Date.now() + 12_000,
        reason: '429 {"error":{"message":"TPM limit"}}',
        cancelMessage: "m1",
      },
      reconnecting: false,
      actions: fullActions,
    }),
  );
  check(retryHtml.includes('data-state="retrying"'), "retrying renders data-state=retrying");
  check(retryHtml.includes("Retrying (2/4)"), "retrying renders attempt counter");
  check(retryHtml.includes("TPM limit") && !retryHtml.includes('{"error"'), "retrying cleans JSON error text");
  check(retryHtml.includes("Cancel"), "retrying renders Cancel when writable");
}
