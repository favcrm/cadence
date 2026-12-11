import { useEffect, useState } from "react";
import { ApiError } from "../../lib/apiError";
import { useTranslate } from "../../lib/locale";
import Button from "../../ui/Button";
import type { ToastMsg } from "../../ui/Toast";

export const ORG_POLICY_MODES = ["optional", "owners_only", "required"] as const;
export type OrgAuthPolicyMode = (typeof ORG_POLICY_MODES)[number];

const GRACE_PERIOD_DAYS = [0, 7, 14, 30] as const;

export type OrgTwoFactorMemberStatus = {
  userId: string;
  name: string;
  email: string;
  role: "owner" | "member";
  twoFactorEnabled: boolean;
};

export type OrgAuthPolicyDetail = {
  policy: {
    requireTwoFactor: boolean;
    mode: OrgAuthPolicyMode;
    gracePeriodDays: number;
    enforcementStartsAt: string | null;
    revision: number;
    updatedAt: string | null;
  };
  readiness: {
    totalMembers: number;
    enrolledMembers: number;
    pendingMembers: OrgTwoFactorMemberStatus[];
    totalOwners: number;
    enrolledOwners: number;
    pendingOwners: OrgTwoFactorMemberStatus[];
  };
};

export type PolicyDraft = { mode: OrgAuthPolicyMode; gracePeriodDays: number };

const ORG_POLICY_MODE_COPY: Record<
  OrgAuthPolicyMode,
  { chipLabel: string; radioLabel: string; description: string }
> = {
  optional: {
    chipLabel: "Optional",
    radioLabel: "Optional",
    description: "Optional — members choose whether to enable two-factor authentication.",
  },
  owners_only: {
    chipLabel: "Owners only",
    radioLabel: "Owners only",
    description: "Owners only — workspace owners must enroll and verify two-factor authentication.",
  },
  required: {
    chipLabel: "2FA required",
    radioLabel: "All members",
    description: "All members — every member must enroll and verify two-factor authentication.",
  },
};

export function isOrgAuthPolicyMode(value: unknown): value is OrgAuthPolicyMode {
  return value === "optional" || value === "owners_only" || value === "required";
}

export function formatTemplate(template: string, values: Record<string, string>): string {
  let out = template;
  for (const [token, value] of Object.entries(values)) {
    out = out.replace(token, () => value);
  }
  return out;
}

export function parseFutureMs(iso: string | null | undefined, nowMs = Date.now()): number | null {
  if (!iso) return null;
  const ms = Date.parse(iso);
  return Number.isFinite(ms) && ms > nowMs ? ms : null;
}

export function formatFutureDate(iso: string | null | undefined): string | null {
  const ms = parseFutureMs(iso);
  return ms !== null ? new Date(ms).toLocaleDateString() : null;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function parseMemberStatuses(raw: unknown): OrgTwoFactorMemberStatus[] {
  if (!Array.isArray(raw)) return [];
  const out: OrgTwoFactorMemberStatus[] = [];
  for (const entry of raw) {
    if (!isRecord(entry) || typeof entry.userId !== "string" || typeof entry.email !== "string") {
      continue;
    }
    out.push({
      userId: entry.userId,
      name: typeof entry.name === "string" ? entry.name : "",
      email: entry.email,
      role: entry.role === "owner" ? "owner" : "member",
      twoFactorEnabled: entry.twoFactorEnabled === true,
    });
  }
  return out;
}

export function parseWorkspacePolicyDetail(payload: unknown): OrgAuthPolicyDetail {
  if (!isRecord(payload) || !isRecord(payload.policy) || !isRecord(payload.readiness)) {
    throw new Error("unexpected workspace policy");
  }
  const p = payload.policy;
  const r = payload.readiness;
  if (
    typeof p.requireTwoFactor !== "boolean" ||
    typeof p.revision !== "number" ||
    typeof r.totalMembers !== "number" ||
    typeof r.enrolledMembers !== "number"
  ) {
    throw new Error("unexpected workspace policy");
  }
  const mode: OrgAuthPolicyMode = isOrgAuthPolicyMode(p.mode)
    ? p.mode
    : p.requireTwoFactor
      ? "required"
      : "optional";
  const gracePeriodDays = typeof p.gracePeriodDays === "number" ? p.gracePeriodDays : 0;
  const enforcementStartsAt = typeof p.enforcementStartsAt === "string" ? p.enforcementStartsAt : null;
  const updatedAt = typeof p.updatedAt === "string" ? p.updatedAt : null;
  const pendingMembers = parseMemberStatuses(r.pendingMembers);
  const pendingOwners = Array.isArray(r.pendingOwners)
    ? parseMemberStatuses(r.pendingOwners)
    : pendingMembers.filter((m) => m.role === "owner");
  const totalOwners = typeof r.totalOwners === "number" ? r.totalOwners : pendingOwners.length;
  const enrolledOwners = typeof r.enrolledOwners === "number" ? r.enrolledOwners : 0;

  return {
    policy: {
      requireTwoFactor: p.requireTwoFactor,
      mode,
      gracePeriodDays,
      enforcementStartsAt,
      revision: p.revision,
      updatedAt,
    },
    readiness: {
      totalMembers: r.totalMembers,
      enrolledMembers: r.enrolledMembers,
      pendingMembers,
      totalOwners,
      enrolledOwners,
      pendingOwners,
    },
  };
}

function defaultGraceDaysFor(detail: OrgAuthPolicyDetail, nextMode: OrgAuthPolicyMode): number {
  if (nextMode === "optional") return 0;
  if (detail.policy.mode === nextMode) return detail.policy.gracePeriodDays;
  const pendingInScope =
    nextMode === "owners_only"
      ? detail.readiness.pendingOwners.length
      : detail.readiness.pendingMembers.length;
  return pendingInScope > 0 ? 7 : 0;
}

/** Workspace owner section in Settings → Security for managing org 2FA policy and rollout grace period. */
export default function WorkspaceTwoFactorPolicy({
  detail,
  idPrefix,
  onSavePolicy,
  onReloadPolicy,
  onPolicyUpdated,
  onRefreshSecurity,
  onToast,
  translateError,
}: {
  detail: OrgAuthPolicyDetail;
  idPrefix: string;
  onSavePolicy(body: {
    mode: OrgAuthPolicyMode;
    gracePeriodDays: number;
    expectedRevision: number;
  }): Promise<OrgAuthPolicyDetail>;
  onReloadPolicy(): Promise<OrgAuthPolicyDetail | null>;
  onPolicyUpdated(next: OrgAuthPolicyDetail): void;
  onRefreshSecurity(): Promise<void>;
  onToast(kind: ToastMsg["kind"], text: string): void;
  translateError(error: unknown, fallback: string): string;
}) {
  const t = useTranslate();
  const [draft, setDraft] = useState<PolicyDraft>({
    mode: detail.policy.mode,
    gracePeriodDays: detail.policy.gracePeriodDays,
  });
  const [confirm, setConfirm] = useState<PolicyDraft | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setDraft({
      mode: detail.policy.mode,
      gracePeriodDays: detail.policy.gracePeriodDays,
    });
  }, [detail.policy.mode, detail.policy.gracePeriodDays]);

  async function applyWorkspacePolicy(next: PolicyDraft) {
    if (saving) return;
    setSaving(true);
    setError(null);
    try {
      const updated = await onSavePolicy({
        mode: next.mode,
        gracePeriodDays: next.mode === "optional" ? 0 : next.gracePeriodDays,
        expectedRevision: detail.policy.revision,
      });
      onPolicyUpdated(updated);
      setDraft({ mode: updated.policy.mode, gracePeriodDays: updated.policy.gracePeriodDays });
      setConfirm(null);
      onToast("ok", t("Workspace security policy updated."));
      try {
        await onRefreshSecurity();
      } catch {
        // Policy saved; personal security state will refresh on next mount.
      }
    } catch (failure) {
      if (failure instanceof ApiError && failure.code === "version_conflict") {
        setConfirm(null);
        setError(translateError(failure, "Could not update workspace security policy."));
        try {
          const latest = await onReloadPolicy();
          if (latest) {
            onPolicyUpdated(latest);
            setDraft({ mode: latest.policy.mode, gracePeriodDays: latest.policy.gracePeriodDays });
          }
        } catch {
          // Keep conflict notice visible.
        }
        return;
      }
      if (failure instanceof ApiError && failure.code === "owner_two_factor_required") {
        setConfirm(null);
      }
      setError(translateError(failure, "Could not update workspace security policy."));
    } finally {
      setSaving(false);
    }
  }

  const activeGraceDate = formatFutureDate(detail.policy.enforcementStartsAt);
  const singleOwnerRisk =
    detail.readiness.enrolledOwners < 2 &&
    (detail.policy.mode !== "optional" ||
      draft.mode !== "optional" ||
      (confirm !== null && confirm.mode !== "optional"));
  const hasPendingChange =
    draft.mode !== detail.policy.mode ||
    (draft.mode !== "optional" && draft.gracePeriodDays !== detail.policy.gracePeriodDays);

  return (
    <section className="security-section" aria-labelledby={`${idPrefix}-org-policy`}>
      <div className="security-row-head">
        <div className="security-row-meta">
          <h2 id={`${idPrefix}-org-policy`} className="text-cardtitle font-medium text-ink-100">
            {t("Workspace two-factor policy")}
          </h2>
          <div className="security-status-line">
            <span
              className={`security-chip ${detail.policy.mode !== "optional" ? "security-chip-ok" : ""}`}
            >
              {t(ORG_POLICY_MODE_COPY[detail.policy.mode].chipLabel)}
            </span>
            {activeGraceDate && (
              <span className="security-chip security-chip-warn">
                {formatTemplate(t("Grace period until {date}"), { "{date}": activeGraceDate })}
              </span>
            )}
          </div>
          <p className="mt-1.5 text-label leading-relaxed text-ink-400">
            {t(
              "Configure whether two-factor authentication is optional, required for workspace owners only, or required for all members.",
            )}
          </p>
        </div>

        {confirm === null && (
          <div className="security-actions">
            {detail.policy.mode === "optional" && !hasPendingChange ? (
              <Button
                variant="primary"
                disabled={saving}
                onClick={() => {
                  setError(null);
                  const next = {
                    mode: "required" as const,
                    gracePeriodDays: defaultGraceDaysFor(detail, "required"),
                  };
                  setDraft(next);
                  setConfirm(next);
                }}
              >
                {t("Require 2FA for all members")}
              </Button>
            ) : (
              <>
                {hasPendingChange && (
                  <Button
                    variant="primary"
                    disabled={saving}
                    onClick={() => {
                      setError(null);
                      setConfirm({
                        mode: draft.mode,
                        gracePeriodDays: draft.mode === "optional" ? 0 : draft.gracePeriodDays,
                      });
                    }}
                  >
                    {t("Apply policy")}
                  </Button>
                )}
                {detail.policy.mode !== "optional" && draft.mode !== "optional" && (
                  <Button
                    disabled={saving}
                    onClick={() => {
                      setError(null);
                      const next = { mode: "optional" as const, gracePeriodDays: 0 };
                      setDraft(next);
                      setConfirm(next);
                    }}
                  >
                    {t("Make 2FA optional")}
                  </Button>
                )}
              </>
            )}
          </div>
        )}
      </div>

      <div className="security-panel security-panel-wide">
        <div className="security-field">
          <span className="text-label font-medium text-ink-300">{t("Enforcement scope")}</span>
          <div className="security-mode-group" role="radiogroup" aria-label={t("Enforcement scope")}>
            {ORG_POLICY_MODES.map((modeOption) => (
              <button
                key={modeOption}
                type="button"
                role="radio"
                aria-checked={draft.mode === modeOption}
                disabled={saving}
                className="security-mode-btn"
                onClick={() => {
                  setError(null);
                  setConfirm(null);
                  setDraft({
                    mode: modeOption,
                    gracePeriodDays: defaultGraceDaysFor(detail, modeOption),
                  });
                }}
              >
                {t(ORG_POLICY_MODE_COPY[modeOption].radioLabel)}
              </button>
            ))}
          </div>
          <p className="text-label text-ink-400">{t(ORG_POLICY_MODE_COPY[draft.mode].description)}</p>
        </div>

        {draft.mode !== "optional" && (
          <div className="security-field">
            <label htmlFor={`${idPrefix}-org-grace`} className="text-label font-medium text-ink-300">
              {t("Rollout grace period")}
            </label>
            <select
              id={`${idPrefix}-org-grace`}
              value={draft.gracePeriodDays}
              disabled={saving}
              className="security-select"
              onChange={(e) => {
                setConfirm(null);
                setDraft((prev) => ({ ...prev, gracePeriodDays: Number(e.target.value) }));
              }}
            >
              {GRACE_PERIOD_DAYS.map((days) => (
                <option key={days} value={days}>
                  {days === 0
                    ? t("Immediate (no grace period)")
                    : formatTemplate(t("{days} days"), { "{days}": String(days) })}
                </option>
              ))}
            </select>
          </div>
        )}
      </div>

      {singleOwnerRisk && (
        <div role="status" className="security-banner security-banner-warn">
          {t(
            "Single-owner lockout risk: fewer than 2 owners have 2FA enrolled. Add a backup owner or store backup codes safely before enforcing.",
          )}
        </div>
      )}

      <dl className="security-readiness-grid">
        <div>
          <dt className="text-micro text-ink-400">{t("Owner readiness")}</dt>
          <dd className="mt-0.5 text-label font-medium text-ink-100">
            {formatTemplate(t("{enrolled} of {total} owners enrolled"), {
              "{enrolled}": String(detail.readiness.enrolledOwners),
              "{total}": String(detail.readiness.totalOwners),
            })}
          </dd>
        </div>
        <div>
          <dt className="text-micro text-ink-400">{t("Member readiness")}</dt>
          <dd className="mt-0.5 text-label font-medium text-ink-100">
            {formatTemplate(t("{enrolled} of {total} members enrolled"), {
              "{enrolled}": String(detail.readiness.enrolledMembers),
              "{total}": String(detail.readiness.totalMembers),
            })}
          </dd>
        </div>
      </dl>

      {detail.readiness.pendingMembers.length > 0 && (
        <div className="security-panel security-panel-wide">
          <p className="text-label font-medium text-ink-300">
            {t("Members without 2FA yet")} ({detail.readiness.pendingMembers.length})
          </p>
          <ul className="security-pending-list">
            {detail.readiness.pendingMembers.map((member) => (
              <li key={member.userId} className="security-pending-item">
                <span>
                  <strong className="font-medium text-ink-100">{member.name || member.email}</strong>{" "}
                  · {t(member.role)}
                </span>
                <span className="font-mono text-ink-400">{member.email}</span>
              </li>
            ))}
          </ul>
        </div>
      )}

      {confirm !== null && (
        <div className="security-panel security-panel-wide">
          {confirm.mode !== "optional" && (
            <p className="text-label text-ink-300">
              {t(
                confirm.gracePeriodDays > 0
                  ? "Members without 2FA can keep working until the grace deadline; already-enrolled members still verify 2FA on sign-in."
                  : "In-scope members without 2FA will be prompted to set up an authenticator app before opening this workspace.",
              )}
            </p>
          )}
          <div className="security-actions">
            <Button
              variant="primary"
              loading={saving}
              onClick={() => void applyWorkspacePolicy(confirm)}
            >
              {t(confirm.mode !== "optional" ? "Confirm policy change" : "Confirm optional policy")}
            </Button>
            <Button
              variant="ghost"
              disabled={saving}
              onClick={() => {
                setDraft({
                  mode: detail.policy.mode,
                  gracePeriodDays: detail.policy.gracePeriodDays,
                });
                setConfirm(null);
              }}
            >
              {t("Cancel")}
            </Button>
          </div>
        </div>
      )}

      {error && (
        <p role="alert" className="security-error mt-3">
          {error}
        </p>
      )}
    </section>
  );
}
