import type { StoredAgentProfile } from "../../lib/types";
import { toolGroupOn, withEnabledGroup } from "./profileTools";

export type GuardTier = "allow" | "ask" | "never";

export type GuardRowId =
  | "wiki_knowledge"
  | "internal_work"
  | "waba_replies"
  | "channel_lifecycle"
  | "crm_accounting"
  | "compliance_lock";

export interface GuardPolicyRow {
  id: GuardRowId;
  label: string;
  description: string;
  allowedTiers: readonly GuardTier[];
  lockedFloor?: string;
  memberSafe: boolean;
}

export type ToolEnableState = Pick<StoredAgentProfile, "disabled_tools" | "enabled_tools">;

export const GUARD_TIER_LABELS: Record<GuardTier, string> = {
  allow: "Allow",
  ask: "Ask first",
  never: "Never",
};

export const GUARD_POLICY_ROWS: readonly GuardPolicyRow[] = [
  {
    id: "wiki_knowledge",
    label: "Read company Wiki & rate sheets",
    description: "Reads shared pages and extracted files allowed by workspace Wiki rules",
    allowedTiers: ["allow"],
    lockedFloor: "Governed by workspace Wiki ACLs",
    memberSafe: true,
  },
  {
    id: "internal_work",
    label: "Create internal cards & drafts",
    description: "Creates tickets, comments, and internal workspace drafts with no external send",
    allowedTiers: ["allow", "never"],
    memberSafe: true,
  },
  {
    id: "waba_replies",
    label: "Send Official Meta WABA replies",
    description: "Never turns off WABA drafting and auto-reply; Ask first stages replies via @guard; Allow permits autonomous Auto replies",
    allowedTiers: ["allow", "ask", "never"],
    lockedFloor: "Ask first stages via @guard",
    memberSafe: false,
  },
  {
    id: "channel_lifecycle",
    label: "WhatsApp lifecycle & channel actions",
    description: "Staging WABA connection lifecycle or channel actions always routes through owner approval",
    allowedTiers: ["ask", "never"],
    lockedFloor: "Always requires @guard (Allow locked)",
    memberSafe: false,
  },
  {
    id: "crm_accounting",
    label: "CRM updates & accounting drafts",
    description: "Ask first stages accounting drafts for review; Allow enables Tier-1 CRM hygiene updates",
    allowedTiers: ["allow", "ask", "never"],
    memberSafe: false,
  },
  {
    id: "compliance_lock",
    label: "Unofficial WhatsApp QR / unapproved charges",
    description: "Non-official linked-device WhatsApp bridges and unapproved billing mutations are permanently blocked",
    allowedTiers: ["never"],
    lockedFloor: "Platform compliance lock (Never)",
    memberSafe: false,
  },
];

export function resolveGuardTier(profile: ToolEnableState, rowId: GuardRowId): GuardTier {
  switch (rowId) {
    case "wiki_knowledge":
      return "allow";
    case "internal_work":
      return toolGroupOn(profile, "cadence_writes") ? "allow" : "never";
    case "waba_replies":
      if (toolGroupOn(profile, "whatsapp_auto_reply")) return "allow";
      if (toolGroupOn(profile, "whatsapp_stage")) return "ask";
      return "never";
    case "channel_lifecycle":
      return toolGroupOn(profile, "whatsapp_manage") || toolGroupOn(profile, "channels_post")
        ? "ask"
        : "never";
    case "crm_accounting":
      if (toolGroupOn(profile, "crm_hygiene_write")) return "allow";
      if (toolGroupOn(profile, "crm_accounting_drafts")) return "ask";
      return "never";
    case "compliance_lock":
      return "never";
  }
}

function setGroups(
  profile: ToolEnableState,
  updates: readonly [string, boolean][],
): string[] {
  let enabled = [...(profile.enabled_tools ?? [])];
  for (const [group, on] of updates) {
    enabled = withEnabledGroup({ enabled_tools: enabled }, group, on);
  }
  return enabled;
}

export function applyGuardTier(
  profile: ToolEnableState,
  rowId: GuardRowId,
  nextTier: GuardTier,
): { ok: true; enabledTools: string[] } | { ok: false; reason: string } {
  const row = GUARD_POLICY_ROWS.find((r) => r.id === rowId);
  if (!row) return { ok: false, reason: "Unknown capability group." };
  if (!row.allowedTiers.includes(nextTier)) {
    if (rowId === "compliance_lock") {
      return {
        ok: false,
        reason: "Platform policy permanently blocks unofficial WhatsApp QR bridges and unapproved charges.",
      };
    }
    if (rowId === "channel_lifecycle") {
      return { ok: false, reason: "WhatsApp lifecycle changes always require owner approval." };
    }
    if (rowId === "wiki_knowledge") {
      return { ok: false, reason: "Wiki read scope follows workspace ACLs." };
    }
    return {
      ok: false,
      reason: "Internal card drafts do not require pre-send @guard escalation.",
    };
  }

  switch (rowId) {
    case "wiki_knowledge":
      return { ok: true, enabledTools: [...(profile.enabled_tools ?? [])] };
    case "internal_work":
      return {
        ok: true,
        enabledTools: setGroups(profile, [["cadence_writes", nextTier === "allow"]]),
      };
    case "waba_replies":
      if (nextTier === "never") {
        return {
          ok: true,
          enabledTools: setGroups(profile, [
            ["whatsapp_stage", false],
            ["whatsapp_auto_reply", false],
          ]),
        };
      }
      if (nextTier === "ask") {
        return {
          ok: true,
          enabledTools: setGroups(profile, [
            ["whatsapp_stage", true],
            ["whatsapp_auto_reply", false],
          ]),
        };
      }
      return {
        ok: true,
        enabledTools: setGroups(profile, [
          ["whatsapp_stage", true],
          ["whatsapp_auto_reply", true],
        ]),
      };
    case "channel_lifecycle":
      if (nextTier === "ask") {
        return {
          ok: true,
          enabledTools: setGroups(profile, [["whatsapp_manage", true]]),
        };
      }
      return {
        ok: true,
        enabledTools: setGroups(profile, [
          ["whatsapp_manage", false],
          ["channels_post", false],
        ]),
      };
    case "crm_accounting":
      if (nextTier === "never") {
        return {
          ok: true,
          enabledTools: setGroups(profile, [
            ["crm_accounting_drafts", false],
            ["crm_hygiene_write", false],
          ]),
        };
      }
      if (nextTier === "ask") {
        return {
          ok: true,
          enabledTools: setGroups(profile, [
            ["crm_accounting_drafts", true],
            ["crm_hygiene_write", false],
          ]),
        };
      }
      return {
        ok: true,
        enabledTools: setGroups(profile, [
          ["crm_accounting_drafts", true],
          ["crm_hygiene_write", true],
        ]),
      };
    case "compliance_lock":
      return {
        ok: false,
        reason: "Platform policy permanently blocks unofficial WhatsApp QR bridges and unapproved charges.",
      };
  }
}
