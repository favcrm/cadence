import { useEffect, useRef, useState } from "react";
import Button from "../../ui/Button";
import Switch from "../../ui/Switch";
import { ApiError } from "../../lib/apiError";
import { onPrivateReadsPaused, onPrivateSessionReset } from "../../lib/privateSession";
import { useTranslate } from "../../lib/locale";
import { workspaceApps, type AppAutonomyPolicy } from "./workspaceApps";

type FailureKind = "sign-in" | "forbidden" | "unavailable" | null;
type NoticeKind = "saved" | "conflict" | "error" | null;

/**
 * CAD-3025: Owner controls for `/api/apps/:app/autonomy` (`tier1_auto_apply`
 * and `read_only` kill switch). Degrades quietly on 404/501 for older boards
 * and fails closed on 401/403 or private-read pause/reset.
 */
export function AppAutonomySettings({ appName, busy }: { appName: string; busy: boolean }) {
  const t = useTranslate();
  const inFlight = useRef<AbortController | null>(null);
  const saveFlight = useRef<AbortController | null>(null);
  const epoch = useRef(0);
  const [policy, setPolicy] = useState<AppAutonomyPolicy | null>(null);
  const [draftReadOnly, setDraftReadOnly] = useState<boolean | null>(null);
  const [draftTier1, setDraftTier1] = useState<boolean | null>(null);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [unavailable, setUnavailable] = useState(false);
  const [failure, setFailure] = useState<FailureKind>(null);
  const [notice, setNotice] = useState<NoticeKind>(null);
  const [errorText, setErrorText] = useState<string | null>(null);
  const [reload, setReload] = useState(0);

  useEffect(() => {
    const controller = new AbortController();
    const currentEpoch = epoch.current;
    inFlight.current = controller;
    setLoading(true);
    setFailure(null);
    setUnavailable(false);

    const clearPrivate = () => {
      epoch.current += 1;
      inFlight.current?.abort();
      inFlight.current = null;
      saveFlight.current?.abort();
      saveFlight.current = null;
      setPolicy(null);
      setDraftReadOnly(null);
      setDraftTier1(null);
      setNotice(null);
      setErrorText(null);
      setUnavailable(false);
      setFailure("sign-in");
      setLoading(false);
      setSaving(false);
    };
    const stopPause = onPrivateReadsPaused(clearPrivate);
    const stopReset = onPrivateSessionReset(() => {
      clearPrivate();
      setFailure(null);
      setLoading(true);
      setReload((count) => count + 1);
    });

    void workspaceApps
      .appAutonomy(appName, controller.signal)
      .then((next) => {
        if (controller.signal.aborted || epoch.current !== currentEpoch) return;
        setPolicy(next);
        setDraftReadOnly(null);
        setDraftTier1(null);
      })
      .catch((error: unknown) => {
        if (controller.signal.aborted || epoch.current !== currentEpoch) return;
        setPolicy(null);
        setNotice(null);
        setErrorText(null);
        if (error instanceof ApiError && (error.status === 404 || error.status === 501)) {
          setUnavailable(true);
          return;
        }
        if (error instanceof ApiError && error.status === 401) {
          setFailure("sign-in");
          return;
        }
        if (error instanceof ApiError && error.status === 403) {
          setFailure("forbidden");
          return;
        }
        setFailure("unavailable");
      })
      .finally(() => {
        if (inFlight.current === controller) {
          inFlight.current = null;
          setLoading(false);
        }
      });

    return () => {
      controller.abort();
      if (inFlight.current === controller) inFlight.current = null;
      stopPause();
      stopReset();
    };
  }, [appName, reload]);

  useEffect(() => () => {
    saveFlight.current?.abort();
    saveFlight.current = null;
  }, []);

  if (unavailable) return null;

  const readOnly = draftReadOnly ?? policy?.read_only ?? false;
  const tier1AutoApply = draftTier1 ?? policy?.tier1_auto_apply ?? false;
  const dirty = policy !== null && (readOnly !== policy.read_only || tier1AutoApply !== policy.tier1_auto_apply);
  const canSave = policy !== null && dirty && !busy && !saving && !loading;

  async function save() {
    if (!canSave || !policy) return;
    const currentEpoch = epoch.current;
    saveFlight.current?.abort();
    const controller = new AbortController();
    saveFlight.current = controller;
    setSaving(true);
    setNotice(null);
    setErrorText(null);
    try {
      const updated = await workspaceApps.setAppAutonomy(
        appName,
        {
          read_only: readOnly,
          tier1_auto_apply: tier1AutoApply,
          if_rev: policy.revision,
        },
        controller.signal,
      );
      if (controller.signal.aborted || epoch.current !== currentEpoch) return;
      setPolicy(updated);
      setDraftReadOnly(null);
      setDraftTier1(null);
      setNotice("saved");
    } catch (error: unknown) {
      if (controller.signal.aborted || epoch.current !== currentEpoch) return;
      if (error instanceof ApiError && error.status === 409) {
        setNotice("conflict");
        setReload((count) => count + 1);
      } else if (error instanceof ApiError && error.status === 401) {
        setPolicy(null);
        setNotice(null);
        setFailure("sign-in");
      } else if (error instanceof ApiError && error.status === 403) {
        setPolicy(null);
        setNotice(null);
        setFailure("forbidden");
      } else {
        setNotice("error");
        setErrorText(error instanceof ApiError ? error.message : t("Autonomy update failed."));
      }
    } finally {
      if (saveFlight.current === controller) {
        saveFlight.current = null;
        setSaving(false);
      }
    }
  }

  return (
    <section className="card mcard wa-stack" aria-label={t("App autonomy")}>
      <h3>{t("App autonomy")}</h3>
      <p className="wa-muted">
        {t("Controls whether agents can auto-apply low-risk hygiene updates and lets you pause all agent writes.")}
      </p>
      {failure && (
        <div className="wa-stack">
          <p className="wa-alert" role="alert">
            {failure === "sign-in"
              ? t("Sign in again to manage app autonomy settings.")
              : failure === "forbidden"
                ? t("Only a workspace owner can inspect or update app autonomy settings.")
                : t("App autonomy settings are currently unavailable.")}
          </p>
          {failure !== "forbidden" && (
            <Button
              onClick={() => {
                setFailure(null);
                setReload((count) => count + 1);
              }}
            >
              {t("Retry")}
            </Button>
          )}
        </div>
      )}
      {loading && !policy && !failure && <p role="status">{t("Loading…")}</p>}
      {notice && (
        <p role={notice === "saved" ? "status" : "alert"} className={notice === "saved" ? "wa-muted" : "wa-alert"}>
          {notice === "saved"
            ? t("App autonomy saved.")
            : notice === "conflict"
              ? t("Autonomy settings changed on the server. Review the refreshed state before saving again.")
              : (errorText ?? t("Autonomy update failed."))}
        </p>
      )}
      {policy && (
        <form
          noValidate
          className="wa-stack"
          onSubmit={(event) => {
            event.preventDefault();
            void save();
          }}
        >
          {policy.global_read_only && (
            <p className="wa-alert" role="status">
              {t("Workspace-wide read-only mode is active; agent writes for this app are paused.")}
            </p>
          )}
          <div className="swrow">
            <div className="min-w-0">
              <div className="text-label font-medium text-ink-100">{t("Auto-apply Tier-1 hygiene writes")}</div>
              <p className="wa-muted">
                {t("Notes, tasks, activities, and source tags run without waiting for approval; high-risk actions still require review.")}
              </p>
            </div>
            <Switch
              checked={tier1AutoApply}
              disabled={busy || saving || loading}
              label={t("Auto-apply Tier-1 hygiene writes")}
              onToggle={() => {
                setNotice(null);
                setDraftTier1(!tier1AutoApply);
              }}
            />
          </div>
          <div className="swrow">
            <div className="min-w-0">
              <div className="text-label font-medium text-ink-100">{t("Read-only kill switch")}</div>
              <p className="wa-muted">
                {t("Blocks all agent and MCP writes to this app while keeping reads available.")}
              </p>
            </div>
            <Switch
              checked={readOnly}
              disabled={busy || saving || loading}
              label={t("Read-only kill switch")}
              onToggle={() => {
                setNotice(null);
                setDraftReadOnly(!readOnly);
              }}
            />
          </div>
          <p className="wa-muted">
            {t("Effective state:")}{" "}
            {policy.effective_read_only
              ? t("Read-only")
              : policy.effective_tier1_auto_apply
                ? t("Tier-1 auto-apply enabled")
                : t("Review required for writes")}
          </p>
          {dirty && <p className="wa-muted">{t("Autonomy changes not saved.")}</p>}
          <Button type="submit" variant="primary" loading={saving} disabled={!canSave}>
            {t("Save autonomy")}
          </Button>
        </form>
      )}
    </section>
  );
}
