import { Window } from "happy-dom";

const win = new Window({ url: "http://127.0.0.1/" });
Object.assign(globalThis, {
  window: win,
  document: win.document,
  Element: win.Element,
  HTMLElement: win.HTMLElement,
  SVGElement: win.SVGElement,
  Node: win.Node,
  Event: win.Event,
  MouseEvent: win.MouseEvent,
  KeyboardEvent: win.KeyboardEvent,
  CustomEvent: win.CustomEvent,
  MutationObserver: win.MutationObserver,
  addEventListener: win.addEventListener.bind(win),
  removeEventListener: win.removeEventListener.bind(win),
  IS_REACT_ACT_ENVIRONMENT: true,
});

import React from "react";
import { createRoot } from "react-dom/client";
import AgentTabBody, { type TabContext } from "../src/features/agents/AgentTabs";
import {
  GUARD_POLICY_ROWS,
  GUARD_TIER_LABELS,
  applyGuardTier,
  resolveGuardTier,
} from "../src/features/agents/guardPolicyMatrix";
import { translateUiText } from "../src/lib/locale";
import type { StoredAgentProfile } from "../src/lib/types";

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(msg);
}

const profile = (extra: Partial<StoredAgentProfile> = {}): StoredAgentProfile => ({
  id: "ap_guard",
  name: "Support",
  role: "support",
  responsibilities: "Customer care",
  skills: [],
  status: "active",
  revision: 1,
  created_at: 1,
  updated_at: 1,
  created_by: "owner",
  catalogue: null,
  model: "m",
  ...extra,
});

async function main() {
  // 1. Pure resolution + translation checks
  assert(resolveGuardTier(profile(), "wiki_knowledge") === "allow", "wiki_knowledge defaults to allow");
  assert(resolveGuardTier(profile(), "internal_work") === "never", "internal_work never without cadence_writes");
  assert(
    resolveGuardTier(profile({ enabled_tools: ["cadence_writes"] }), "internal_work") === "allow",
    "cadence_writes maps internal_work to allow",
  );
  assert(
    resolveGuardTier(profile({ enabled_tools: ["whatsapp_stage"] }), "waba_replies") === "ask",
    "whatsapp_stage alone maps waba_replies to ask",
  );
  assert(
    resolveGuardTier(profile({ enabled_tools: ["whatsapp_stage", "whatsapp_auto_reply"] }), "waba_replies") === "allow",
    "whatsapp_auto_reply maps waba_replies to allow",
  );
  assert(resolveGuardTier(profile(), "compliance_lock") === "never", "compliance_lock always never");

  const askWaba = applyGuardTier(profile({ enabled_tools: ["whatsapp_read"] }), "waba_replies", "ask");
  assert(askWaba.ok && askWaba.enabledTools.includes("whatsapp_stage") && askWaba.enabledTools.includes("whatsapp_read"), "ask preserves unrelated whatsapp_read");

  assert(
    JSON.stringify(GUARD_POLICY_ROWS.map((r) => r.id)) ===
      JSON.stringify([
        "wiki_knowledge",
        "internal_work",
        "waba_replies",
        "channel_lifecycle",
        "crm_accounting",
        "compliance_lock",
      ]),
    "GUARD_POLICY_ROWS exposes the exact 6 expected capability IDs",
  );
  const channelAsk = applyGuardTier(profile({ enabled_tools: ["channels_post"] }), "channel_lifecycle", "ask");
  assert(
    channelAsk.ok && channelAsk.enabledTools.includes("whatsapp_manage") && channelAsk.enabledTools.includes("channels_post"),
    "channel_lifecycle ask enables whatsapp_manage while preserving channels_post",
  );
  const channelNever = applyGuardTier(profile({ enabled_tools: ["whatsapp_manage", "channels_post"] }), "channel_lifecycle", "never");
  assert(
    channelNever.ok && !channelNever.enabledTools.includes("whatsapp_manage") && !channelNever.enabledTools.includes("channels_post"),
    "channel_lifecycle never disables both whatsapp_manage and channels_post",
  );

  const blocked = applyGuardTier(profile(), "compliance_lock", "allow");
  assert(!blocked.ok, "compliance_lock refuses allow tier");

  for (const row of GUARD_POLICY_ROWS) {
    assert(translateUiText(row.label, "zh-TW") !== row.label, `zh-TW missing for label: ${row.label}`);
    assert(translateUiText(row.description, "zh-TW") !== row.description, `zh-TW missing for description: ${row.description}`);
    if (row.lockedFloor) {
      assert(translateUiText(row.lockedFloor, "zh-TW") !== row.lockedFloor, `zh-TW missing for lockedFloor: ${row.lockedFloor}`);
    }
  }
  for (const tier of Object.values(GUARD_TIER_LABELS)) {
    assert(translateUiText(tier, "zh-TW") !== tier, `zh-TW missing for tier: ${tier}`);
  }

  // 2. Mounted GuardPolicyMatrix interactions
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const saved: string[][] = [];
  const toasts: string[] = [];

  const mountHosted = async (enabled: string[]) => {
    const c = {
      alias: "ap_guard",
      hired: { id: "ap_guard", alias: "support" },
      hostedBoard: true,
      role: null,
      roleRead: "read",
      writable: true,
      operator: true,
      toast: (_k: string, text: string) => toasts.push(text),
      doc: {
        kind: "hosted",
        read: "ready",
        profile: profile({ enabled_tools: enabled }),
        saveEnabledTools: async (tools: string[]) => {
          saved.push(tools);
          return { kind: "saved" };
        },
      },
    } as unknown as TabContext;
    await React.act(async () => {
      root.render(React.createElement(AgentTabBody, { tab: "tools", c }));
    });
  };

  try {
    await mountHosted(["whatsapp_read"]);
    const matrix = host.querySelector('[data-work-panel="guard-policy-matrix"]');
    assert(Boolean(matrix), "GuardPolicyMatrix renders inside Tools tab");
    assert(host.querySelectorAll("[data-guard-row]").length === 6, "all 6 plain-English capability rows render");
    assert(Boolean(host.querySelector('[data-work-panel="opt-in-tools"]')), "OptInTools stays intact below matrix");

    const wabaAsk = [...host.querySelectorAll('[data-guard-row="waba_replies"] button')].find((b) => b.textContent === "Ask first") as HTMLButtonElement | undefined;
    assert(Boolean(wabaAsk), "waba_replies Ask first button exists");
    await React.act(async () => {
      wabaAsk?.click();
    });
    assert(saved.length === 1 && saved[0].includes("whatsapp_stage") && saved[0].includes("whatsapp_read"), "Ask first persists whatsapp_stage while keeping whatsapp_read");

    const lockAllow = [...host.querySelectorAll('[data-guard-row="compliance_lock"] button')].find((b) => b.textContent === "Allow") as HTMLButtonElement | undefined;
    assert(Boolean(lockAllow), "compliance_lock Allow button exists");
    await React.act(async () => {
      lockAllow?.click();
    });
    assert(saved.length === 1, "locked compliance tier sends 0 saveEnabledTools calls");
    assert(
      host.querySelector(".gm-refusal")?.textContent?.includes("permanently blocks"),
      "clicking locked compliance tier shows clear refusal notice",
    );

    // 3. Personal non-operator member view locks owner-only rows while leaving internal_work writable
    const personalCtx = {
      alias: "master",
      hired: null,
      hostedBoard: true,
      role: null,
      roleRead: "read",
      writable: true,
      operator: false,
      toast: () => {},
      doc: {
        kind: "personal",
        read: "ready",
        personalEnabledTools: [],
        saveEnabledTools: async (tools: string[]) => {
          saved.push(tools);
          return { kind: "saved" };
        },
      },
    } as unknown as TabContext;
    await React.act(async () => {
      root.render(React.createElement(AgentTabBody, { tab: "tools", c: personalCtx }));
    });
    const wabaRow = host.querySelector('[data-guard-row="waba_replies"]');
    assert(wabaRow?.textContent?.includes("Workspace owner only"), "owner-only row flags Workspace owner only for non-operator personal profile");
    assert((wabaRow?.querySelector("button") as HTMLButtonElement | null)?.disabled === true, "owner-only row buttons are disabled for non-operator");
    const internalAllow = [...host.querySelectorAll('[data-guard-row="internal_work"] button')].find((b) => b.textContent === "Allow") as HTMLButtonElement | undefined;
    assert(internalAllow?.disabled === false, "member-safe internal_work stays enabled for member");
  } finally {
    await React.act(async () => root.unmount());
  }
}

void main()
  .then(() => console.log("guard policy matrix checks passed"))
  .catch((error: unknown) => {
    console.error(error);
    (globalThis as typeof globalThis & { process: { exitCode: number } }).process.exitCode = 1;
  });
