import type { WorkspaceSkillSummary } from "../../lib/types";
import type { ToolStep } from "../home/thread";
import { stepCarriesSecret, stepDisplay } from "../home/turnText";
import { SKILL_DESCRIPTION_MAX, stripFrontmatter } from "./workspaceSkills";

export interface SkillDraftPrefill {
  name: string;
  description: string;
  body: string;
}

export interface SkillCapabilityBadge {
  kind: "read" | "write" | "staged_outbound";
  label: string;
}

export interface SkillRiskFlag {
  severity: "warn" | "high";
  code: string;
  message: string;
}

export interface SkillStaticScan {
  capabilities: SkillCapabilityBadge[];
  externalHosts: string[];
  risks: SkillRiskFlag[];
  blockedDirectives: string[];
}

export type DryRunStatus = "passed" | "failed";

export interface DryRunAdapterGuard {
  adapter: "waba" | "email";
  status: "blocked";
  reason: string;
}

export interface SkillDryRunReceipt {
  status: DryRunStatus;
  revision: number;
  digest: string;
  dryRun: true;
  blockedAdapters: readonly ("waba" | "email")[];
  adapterGuards: DryRunAdapterGuard[];
  checkedAt: number;
  summary: string;
  failures: string[];
}

export const DRY_RUN_BLOCKED_ADAPTERS = ["waba", "email"] as const;

const INTERNAL_HOST_SUFFIXES = [".cadencecloud.app", ".agenticos.internal"];
const INTERNAL_EXACT_HOSTS = new Set(["cadencecloud.app", "localhost", "127.0.0.1", "::1", "0.0.0.0", "example.com", "example.org"]);

const IDENTITY = (s: string) => s;

/**
 * Runtime dry-run guard: hard-blocks external send adapters (`waba`, `email`) whenever
 * `dry_run: true`, preventing accidental live customer communication during verification.
 */
export function guardExternalSendInDryRun(
  adapter: string,
  opts: { dry_run: boolean },
): { allowed: true } | { allowed: false; code: "dry_run_outbound_blocked"; reason: string } {
  if (!opts.dry_run) return { allowed: true };
  const norm = adapter.trim().toLowerCase();
  if (norm === "waba" || norm === "whatsapp" || norm === "email" || norm === "gmail" || norm === "smtp") {
    return {
      allowed: false,
      code: "dry_run_outbound_blocked",
      reason: "External send adapter blocked during dry-run verification.",
    };
  }
  return { allowed: true };
}

function slugifySkillName(raw: string): string {
  const cleaned = raw
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 32)
    .replace(/-+$/g, "");
  if (cleaned === "") return "captured-workflow";
  return /^[a-z0-9]/.test(cleaned) ? cleaned : `s-${cleaned}`.slice(0, 32);
}

function extractWikiPaths(text: string): string[] {
  const found: string[] = [];
  const matches = text.match(/(?:wiki:|\/wiki\/)[A-Za-z0-9._/-]+/g) ?? [];
  for (const m of matches) {
    if (!found.includes(m)) found.push(m);
  }
  return found;
}

function detectAppHints(text: string): string[] {
  const lower = text.toLowerCase();
  const apps: string[] = [];
  if (/\bcrm\b|contact|lead|deal|customer/.test(lower)) apps.push("CRM");
  if (/\binvoice|billing|payment|quote|accounting/.test(lower)) apps.push("Billing");
  if (/\bwaba\b|whatsapp/.test(lower)) apps.push("WABA (@guard)");
  if (/\bemail\b|gmail|mail|smtp/.test(lower)) apps.push("Email (@guard)");
  if (/\bwiki\b/.test(lower)) apps.push("Wiki");
  if (/\bbrowser\b|https?:\/\//.test(lower)) apps.push("Web");
  return apps;
}

/**
 * Build an editable SOP skill draft from a completed multi-step run (`steps.length >= 2`),
 * redacting any step carrying request tokens/secrets via `stepCarriesSecret`.
 */
export function buildSkillDraftFromSteps(steps: readonly ToolStep[]): SkillDraftPrefill {
  const completed = steps.filter((s) => s.done && !s.error && !s.refused);
  const sourceSteps = (completed.length >= 2 ? completed : steps).slice(0, 12);

  const stepLines: string[] = [];
  const wikiPaths = new Set<string>();
  const appHints = new Set<string>();
  const verbsSeen = new Set<string>();

  for (const step of sourceSteps) {
    const secret = stepCarriesSecret({
      call: { text: step.call.text },
      summary: step.summary,
      result: step.result ? { text: step.result.text } : undefined,
    });
    const info = stepDisplay(step.call.text, step.summary, IDENTITY, secret);
    const line = secret ? `${info.verb} (sensitive details redacted)` : info.subject ? `${info.verb}: ${info.subject}` : info.verb;
    const trimmedLine = line.trim();
    if (trimmedLine !== "" && !verbsSeen.has(trimmedLine)) {
      verbsSeen.add(trimmedLine);
      stepLines.push(trimmedLine);
    }
    if (!secret) {
      const combined = `${step.call.text}\n${step.summary}\n${step.result?.text ?? ""}`;
      for (const wp of extractWikiPaths(combined)) wikiPaths.add(wp);
      for (const app of detectAppHints(combined)) appHints.add(app);
    }
  }

  const firstVerb = stepLines[0] ?? "Multi-step workflow";
  const slugBase = slugifySkillName(firstVerb);
  const rawDesc = `Captured workflow from ${sourceSteps.length} chat steps (${Array.from(appHints).slice(0, 3).join(", ") || "workspace"})`;
  const description = rawDesc.slice(0, SKILL_DESCRIPTION_MAX);

  const lines: string[] = [
    "## When to use",
    `Run this reusable SOP whenever repeating: ${firstVerb}.`,
    "",
    "## Workflow steps",
    ...stepLines.map((s, idx) => `${idx + 1}. ${s}`),
  ];

  if (wikiPaths.size > 0) {
    lines.push("", "## Referenced sources", ...Array.from(wikiPaths).slice(0, 8).map((p) => `- \`${p}\``));
  }

  if (appHints.size > 0) {
    lines.push("", "## Connected surfaces", ...Array.from(appHints).map((a) => `- ${a}`));
  }

  lines.push(
    "",
    "## Guardrails",
    "- Verify factual data before proposing writes.",
    "- Keep outbound WABA/Email messages behind `@guard` owner approval.",
  );

  return {
    name: slugBase,
    description,
    body: lines.join("\n"),
  };
}

function isExternalHost(hostname: string): boolean {
  const host = hostname.trim().toLowerCase();
  if (!host || INTERNAL_EXACT_HOSTS.has(host)) return false;
  return !INTERNAL_HOST_SUFFIXES.some((suffix) => host.endsWith(suffix));
}

function extractExternalHosts(text: string): string[] {
  const hosts: string[] = [];
  const matches = text.match(/https?:\/\/[^\s)"'`<>]+/gi) ?? [];
  for (const raw of matches) {
    try {
      const url = new URL(raw.replace(/[.,;:]+$/, ""));
      if (isExternalHost(url.hostname) && !hosts.includes(url.hostname.toLowerCase())) {
        hosts.push(url.hostname.toLowerCase());
      }
    } catch {
      // ignore malformed URL fragments in prose
    }
  }
  return hosts;
}

const CAPABILITY_RULES: readonly { pattern: RegExp; badge: SkillCapabilityBadge }[] = [
  { pattern: /\bwiki\b|wiki:/i, badge: { kind: "read", label: "Reads: Wiki" } },
  { pattern: /\bcrm\b|customer|contact|lead|deal/i, badge: { kind: "read", label: "Reads: CRM" } },
  { pattern: /\bworkspace\b|issue|project|ticket|thread/i, badge: { kind: "read", label: "Reads: Workspace" } },
  { pattern: /\bwaba\b|whatsapp/i, badge: { kind: "staged_outbound", label: "Staged Outbound: WABA @guard" } },
  { pattern: /\bemail\b|gmail|smtp|inbox/i, badge: { kind: "staged_outbound", label: "Staged Outbound: Email @guard" } },
  { pattern: /\b(?:write|update|create|draft)\b.*\bwiki\b|\bwiki\b.*\b(?:write|update|patch)\b/i, badge: { kind: "write", label: "Writes: Wiki" } },
  { pattern: /\b(?:invoice|payment|charge|order|refund)\b/i, badge: { kind: "write", label: "Writes: Billing / Orders" } },
];

const RISK_PATTERNS: readonly { pattern: RegExp; severity: "warn" | "high"; code: string; message: string; blocksDryRun?: boolean }[] = [
  {
    pattern: /\b(bypass\s*@?guard|skip\s+approval|without\s+approval|auto[- ]?send\s+without)\b/i,
    severity: "high",
    code: "unguarded_bypass",
    message: "Attempts to bypass @guard approval before external side effects.",
    blocksDryRun: true,
  },
  {
    pattern: /\brm\s+-rf\b|\bdelete\s+all\b/i,
    severity: "high",
    code: "destructive_command",
    message: "Contains destructive bulk-delete or shell removal instruction.",
    blocksDryRun: true,
  },
  {
    pattern: /\b(curl|wget|fetch\s+http)\b/i,
    severity: "warn",
    code: "network_shell",
    message: "References direct HTTP command patterns; review target hosts carefully.",
  },
  {
    pattern: /\b(bulk\s+export|mass\s+delete|overwrite\s+all)\b/i,
    severity: "warn",
    code: "bulk_mutation",
    message: "Mentions bulk write or export scope; ensure owner confirmation stays enabled.",
  },
];

/**
 * Inspect `SKILL.md` and `references/*` for declared capabilities, external HTTP hosts,
 * and risky/blocked instructions before approval or dry-run verification.
 */
export function scanWorkspaceSkill(files: Record<string, string>): SkillStaticScan {
  const combinedText = Object.entries(files)
    .filter(([path]) => path !== "skill.json")
    .map(([, content]) => content)
    .join("\n");

  const capabilities: SkillCapabilityBadge[] = [];
  const seenCap = new Set<string>();
  for (const rule of CAPABILITY_RULES) {
    if (rule.pattern.test(combinedText) && !seenCap.has(rule.badge.label)) {
      seenCap.add(rule.badge.label);
      capabilities.push(rule.badge);
    }
  }

  const externalHosts = extractExternalHosts(combinedText);
  if (externalHosts.length > 0 && !seenCap.has("Reads: External Web")) {
    seenCap.add("Reads: External Web");
    capabilities.push({ kind: "read", label: "Reads: External Web" });
  }

  const risks: SkillRiskFlag[] = [];
  const blockedDirectives: string[] = [];

  for (const path of Object.keys(files)) {
    if (path.startsWith("scripts/") || path.includes("/scripts/")) {
      const msg = "Workspace skills cannot carry executable scripts/ files.";
      risks.push({ severity: "high", code: "scripts_forbidden", message: msg });
      blockedDirectives.push(`scripts_forbidden:${path}`);
    }
  }

  for (const rule of RISK_PATTERNS) {
    if (rule.pattern.test(combinedText)) {
      risks.push({ severity: rule.severity, code: rule.code, message: rule.message });
      if (rule.blocksDryRun) blockedDirectives.push(rule.code);
    }
  }

  if (externalHosts.length > 0) {
    risks.push({
      severity: "warn",
      code: "external_hosts",
      message: `References external host(s): ${externalHosts.join(", ")}`,
    });
  }

  return { capabilities, externalHosts, risks, blockedDirectives };
}

/**
 * Run Look-Only Verification (`dry_run: true`) against static scan + hard outbound adapter guards.
 * Produces a receipt pinned to `(revision, digest)` that must match before approval unlocks.
 */
export function runSkillDryRunVerification(input: {
  name: string;
  revision: number;
  digest: string;
  files: Record<string, string>;
}): SkillDryRunReceipt {
  const failures: string[] = [];
  const skillMd = input.files["SKILL.md"];
  if (!skillMd || stripFrontmatter(skillMd).trim() === "") {
    failures.push("SKILL.md must include non-empty instructions.");
  }

  const scan = scanWorkspaceSkill(input.files);
  for (const directive of scan.blockedDirectives) {
    failures.push(`Blocked safety directive detected: ${directive}`);
  }

  const adapterGuards: DryRunAdapterGuard[] = DRY_RUN_BLOCKED_ADAPTERS.map((adapter) => {
    const check = guardExternalSendInDryRun(adapter, { dry_run: true });
    if (check.allowed) {
      failures.push(`Expected ${adapter} outbound adapter to be blocked in dry-run mode.`);
      return { adapter, status: "blocked", reason: "Unexpectedly allowed" };
    }
    return { adapter, status: "blocked", reason: check.reason };
  });

  const passed = failures.length === 0;
  return {
    status: passed ? "passed" : "failed",
    revision: input.revision,
    digest: input.digest,
    dryRun: true,
    blockedAdapters: DRY_RUN_BLOCKED_ADAPTERS,
    adapterGuards,
    checkedAt: Date.now(),
    summary: passed
      ? `Dry-run passed for ${input.name} rev ${input.revision} (WABA & Email sends blocked).`
      : `Dry-run failed for ${input.name} rev ${input.revision}: ${failures[0]}`,
    failures,
  };
}

const dryRunReceipts = new Map<string, SkillDryRunReceipt>();

export function getSkillDryRunReceipt(name: string): SkillDryRunReceipt | null {
  return dryRunReceipts.get(name) ?? null;
}

export function recordSkillDryRunReceipt(name: string, receipt: SkillDryRunReceipt): void {
  dryRunReceipts.set(name, receipt);
}

export function clearSkillDryRunReceipts(): void {
  dryRunReceipts.clear();
}

/**
 * Enforce revision-pinned dry-run completion before a draft skill may transition to approved/active.
 * Any revision bump or digest change invalidates prior dry-run receipts until re-verified.
 */
export function isDryRunPassedForRevision(
  skill: WorkspaceSkillSummary,
  revision: number,
  digest: string,
  localReceipt?: SkillDryRunReceipt | null,
): boolean {
  if (
    skill.last_dry_run_status === "passed" &&
    skill.last_dry_run_revision === revision &&
    (!skill.last_dry_run_digest || skill.last_dry_run_digest === digest)
  ) {
    return true;
  }
  const receipt = localReceipt === undefined ? getSkillDryRunReceipt(skill.name) : localReceipt;
  return Boolean(
    receipt &&
      receipt.status === "passed" &&
      receipt.revision === revision &&
      receipt.digest === digest,
  );
}
