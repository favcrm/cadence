export type TurnFailureKind =
  | "credits"
  | "tpm_rate_limit"
  | "context_overflow"
  | "compaction_failed"
  | "auth_expired"
  | "generic";

export interface TurnFailureView {
  kind: TurnFailureKind;
  title: string;
  detail: string;
  canRetry: boolean;
}

const COMPACTION_FAILED_RE = /could not be compacted|compaction failed|failed to compact/i;
const CREDITS_RE =
  /credit balance is too low|insufficient[_ ]quota|insufficient credits|out of credits|quota exceeded|billing is not set up|payment required|\bhttp\s*402\b|^402\b/i;
const BILLING_SETUP_RE = /billing is not set up/i;
const RATE_LIMIT_RE =
  /rate[_ ]?limit|too many requests|tokens per minute|requests per minute|\btpm\b|\brpm\b|\b429\b/i;
const CONTEXT_OVERFLOW_RE =
  /context[_ ]?length[_ ]?exceeded|maximum context length|context window|prompt is too long|too many tokens|exceeds? (?:the )?(?:max(?:imum)? )?(?:context|token)|request too large/i;
const AUTH_EXPIRED_RE =
  /invalid_grant|token (?:has )?expired|refresh token|re-?authenticate|reconnect (?:this |your )?(?:account|connection|integration)|oauth.*expired|authentication expired|\b401\b.*(?:token|oauth|auth|unauthorized)/i;

const TRAILING_BILLING_NOISE_RE =
  /\s*Please go to Plans\s*&\s*Billing to upgrade or purchase credits\.?/i;

function firstJsonCandidate(raw: string): string | null {
  const start = raw.indexOf("{");
  const end = raw.lastIndexOf("}");
  if (start === -1 || end <= start) return null;
  return raw.slice(start, end + 1);
}

function readErrorMessageFromJson(value: unknown): string | null {
  if (!value || typeof value !== "object") return null;
  const obj = value as Record<string, unknown>;
  if (obj.error && typeof obj.error === "object") {
    const nested = obj.error as Record<string, unknown>;
    if (typeof nested.message === "string" && nested.message.trim()) return nested.message.trim();
  }
  if (typeof obj.error === "string" && obj.error.trim()) return obj.error.trim();
  if (typeof obj.message === "string" && obj.message.trim()) return obj.message.trim();
  if (typeof obj.detail === "string" && obj.detail.trim()) return obj.detail.trim();
  return null;
}

/**
 * Extracts a concise human-readable message from raw HTTP+JSON provider errors
 * without throwing on malformed payloads.
 */
export function extractProviderErrorText(raw: string): { text: string; extractedFromJson: boolean } {
  const trimmed = raw.trim();
  if (!trimmed) return { text: "", extractedFromJson: false };
  const candidate = firstJsonCandidate(trimmed);
  if (candidate) {
    try {
      const parsed: unknown = JSON.parse(candidate);
      const extracted = readErrorMessageFromJson(parsed);
      if (extracted) {
        const cleaned = extracted.replace(TRAILING_BILLING_NOISE_RE, "").trim() || extracted;
        return { text: cleaned, extractedFromJson: true };
      }
    } catch {
      // Malformed JSON or truncated payload — fall back to trimmed raw text.
    }
  }
  return { text: trimmed, extractedFromJson: false };
}

/**
 * Normalizes and classifies raw provider/runtime errors into user-readable
 * copy and class-specific recovery semantics for `TurnBar`.
 */
export function classifyTurnFailure(rawReason: string): TurnFailureView {
  const trimmed = rawReason.trim();
  const { text: extracted, extractedFromJson } = extractProviderErrorText(trimmed);
  const haystack = extracted && extracted !== trimmed ? `${trimmed}\n${extracted}` : trimmed;

  if (COMPACTION_FAILED_RE.test(haystack)) {
    return {
      kind: "compaction_failed",
      title: "Context couldn't be compacted",
      detail: trimmed,
      canRetry: false,
    };
  }

  if (CREDITS_RE.test(haystack)) {
    if (BILLING_SETUP_RE.test(haystack)) {
      return {
        kind: "credits",
        title: "Billing not set up",
        detail: trimmed,
        canRetry: false,
      };
    }
    return {
      kind: "credits",
      title: "Model credits exhausted",
      detail: "Switch to another model to continue in this thread.",
      canRetry: false,
    };
  }

  if (RATE_LIMIT_RE.test(haystack)) {
    return {
      kind: "tpm_rate_limit",
      title: "Rate limit reached",
      detail: "Provider rate limit (tokens or requests per minute). Wait a moment and retry, or switch models.",
      canRetry: true,
    };
  }

  if (CONTEXT_OVERFLOW_RE.test(haystack)) {
    return {
      kind: "context_overflow",
      title: "Context limit reached",
      detail: "Compact this thread to continue, or start a new chat.",
      canRetry: false,
    };
  }

  if (AUTH_EXPIRED_RE.test(haystack)) {
    return {
      kind: "auth_expired",
      title: "Connection expired",
      detail: "Reconnect this integration in Settings, then retry.",
      canRetry: true,
    };
  }

  return {
    kind: "generic",
    title: "Failed",
    detail: extractedFromJson ? extracted : trimmed,
    canRetry: true,
  };
}
