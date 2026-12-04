import { useEffect, useRef, useState } from "react";
import { ApiError } from "../../lib/api";
import { useTranslate } from "../../lib/locale";
import { onPrivateReadsPaused, onPrivateSessionReset } from "../../lib/privateSession";
import Button from "../../ui/Button";
import { workspaceApps, type AppStandingGrant } from "./workspaceApps";

type Failure = "sign-in" | "unavailable";

function formatScope(scope: Record<string, string | number | boolean>): string {
  const entries = Object.entries(scope);
  if (entries.length === 0) return "—";
  return entries.map(([k, v]) => `${k}: ${String(v)}`).join(", ");
}

function formatWhen(iso: string | null): string {
  if (!iso) return "—";
  const parsed = Date.parse(iso);
  if (!Number.isFinite(parsed)) return iso;
  return new Date(parsed).toLocaleString();
}

export function StandingApprovalsCard({ app, busy }: { app: string; busy: boolean }) {
  const t = useTranslate();
  const inFlight = useRef<AbortController | null>(null);
  const [grants, setGrants] = useState<AppStandingGrant[] | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const [pending, setPending] = useState(true);
  const [revokingId, setRevokingId] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [reload, setReload] = useState(0);

  useEffect(() => {
    const controller = new AbortController();
    inFlight.current = controller;
    setPending(true);
    setFailure(null);
    const clearPrivate = () => {
      inFlight.current?.abort();
      inFlight.current = null;
      setGrants(null);
      setFailure("sign-in");
      setPending(false);
    };
    const stopPause = onPrivateReadsPaused(clearPrivate);
    const stopReset = onPrivateSessionReset(clearPrivate);
    void (async () => {
      try {
        const list = await workspaceApps.listAppGrants(app, controller.signal);
        if (!controller.signal.aborted) setGrants(list);
      } catch (error) {
        if (!controller.signal.aborted) {
          setFailure(error instanceof ApiError && error.status === 401 ? "sign-in" : "unavailable");
        }
      } finally {
        if (inFlight.current === controller) {
          inFlight.current = null;
          setPending(false);
        }
      }
    })();
    return () => {
      inFlight.current?.abort();
      inFlight.current = null;
      stopPause();
      stopReset();
    };
  }, [app, reload]);

  async function handleRevoke(grantId: string) {
    if (busy || revokingId !== null) return;
    setRevokingId(grantId);
    setNotice(null);
    try {
      const updated = await workspaceApps.revokeAppGrant(app, grantId);
      setGrants((prev) =>
        prev
          ? prev.map((g) => (g.id === grantId ? updated ?? { ...g, revoked_at: new Date().toISOString() } : g))
          : prev,
      );
      setNotice(t("Standing approval revoked."));
    } catch (error) {
      if (error instanceof ApiError && [401, 403].includes(error.status)) {
        setFailure(error.status === 401 ? "sign-in" : "unavailable");
      } else {
        setNotice(t("Standing approval could not be revoked. Check current grants before retrying."));
      }
    } finally {
      setRevokingId(null);
    }
  }

  const activeGrants = (grants ?? []).filter((g) => !g.revoked_at);

  return (
    <section className="card mcard wa-stack" aria-label={t("Standing approvals")} data-standing-approvals>
      <h3>{t("Standing approvals")}</h3>
      <p className="wa-muted">
        {t("Bounded auto-approval grants created via Always. Ledger postings, period close/reopen, and document voids never qualify.")}
      </p>
      {failure && (
        <div className="wa-stack">
          <p className="wa-alert" role="alert">
            {failure === "sign-in"
              ? t("Sign in again as workspace owner to manage standing approvals.")
              : t("Standing approvals are unavailable on this board.")}
          </p>
          <Button
            onClick={() => {
              setFailure(null);
              setPending(true);
              setReload((n) => n + 1);
            }}
          >
            {t("Retry")}
          </Button>
        </div>
      )}
      {pending && grants === null && !failure && <p role="status">{t("Loading…")}</p>}
      {notice && <p role="status" className="wa-muted">{notice}</p>}
      {grants !== null && !failure && (
        activeGrants.length === 0 ? (
          <p className="wa-muted">{t("No active standing approvals.")}</p>
        ) : (
          <ul className="wa-stack" data-standing-grant-list>
            {activeGrants.map((grant) => (
              <li key={grant.id} className="wa-stack" data-standing-grant-id={grant.id}>
                <div>
                  <strong>{grant.operation}</strong> · <span>{grant.target_table}</span>
                  <span className="wa-muted"> ({grant.id})</span>
                </div>
                <div className="wa-muted">
                  <span>{t("Scope")}: {formatScope(grant.scope)}</span>
                  {grant.max_lines !== null && <span> · {t("Max lines")}: {grant.max_lines}</span>}
                  {grant.max_amount_minor !== null && <span> · {t("Max amount")}: {grant.max_amount_minor}</span>}
                </div>
                <div className="wa-muted">
                  <span>{t("Expires")}: {formatWhen(grant.expires_at)}</span>
                  {grant.last_used_at && <span> · {t("Last used")}: {formatWhen(grant.last_used_at)}</span>}
                </div>
                <div>
                  <Button
                    disabled={busy || revokingId !== null}
                    loading={revokingId === grant.id}
                    onClick={() => void handleRevoke(grant.id)}
                  >
                    {revokingId === grant.id ? t("Revoking…") : t("Revoke")}
                  </Button>
                </div>
              </li>
            ))}
          </ul>
        )
      )}
    </section>
  );
}
