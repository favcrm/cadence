import { useEffect, useState } from "react";
import { api } from "../../../lib/api";
import { useTranslate } from "../../../lib/locale";

/** The daemon's own custody facts, stated as reported — never inferred from
 *  a stored flag and never presented as protection when isolation is absent. */
export function CustodyStatusPanel({ canWrite }: { canWrite: boolean }) {
  const t = useTranslate();
  const [custody, setCustody] = useState<{
    configured: boolean;
    unlocked: boolean;
    fenced: boolean;
    isolation: string;
    protected: boolean;
  } | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let live = true;
    api
      .connectionCustodyStatus()
      .then((reply) => {
        if (live) setCustody(reply.custody);
      })
      .catch(() => {
        if (live) setFailed(true);
      });
    return () => {
      live = false;
    };
  }, []);
  const isolated = custody !== null && custody.isolation !== "none";
  return (
    <section className="card px-4 py-3.5 min-w-0" aria-labelledby="custody-title" data-custody-panel>
      <h2 id="custody-title" className="text-cardtitle font-medium text-ink-100">{t("Credential custody")}</h2>
      {custody === null ? (
        <p className="text-label text-ink-500 mt-2" role={failed ? "alert" : "status"}>
          {failed
            ? t("The daemon did not report custody state — treat protected entry as unavailable.")
            : t("Reading custody state…")}
        </p>
      ) : (
        <dl className="mt-2 space-y-1 text-label min-w-0">
          <div className="flex flex-wrap gap-x-2">
            <dt className="text-ink-500">{t("Encrypted store")}</dt>
            <dd className="text-ink-200">{custody.configured ? t("configured") : t("not configured")}</dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt className="text-ink-500">{t("Key session")}</dt>
            <dd className="text-ink-200">
              {custody.fenced ? t("fenced") : custody.unlocked ? t("unlocked") : t("locked")}
            </dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt className="text-ink-500">{t("Runtime isolation")}</dt>
            <dd className={isolated ? "text-ink-200" : "text-warn"}>
              {isolated ? custody.isolation : t("none — encrypted storage only, not isolated from same-account agents")}
            </dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt className="text-ink-500">{t("Protected entry")}</dt>
            <dd className={custody.protected && isolated ? "text-ink-200" : "text-warn"}>
              {custody.protected && isolated
                ? t("the daemon reports a protected profile")
                : t("unavailable — protected enrollment/verification will refuse")}
            </dd>
          </div>
          <div className="flex flex-wrap gap-x-2">
            <dt className="text-ink-500">{t("Loaded runtime")}</dt>
            <dd className="text-ink-400">{t("not reported by this daemon")}</dd>
          </div>
        </dl>
      )}
      <p className="text-micro text-ink-500 mt-2 break-words">
        {t("These are the daemon's reported facts. Encryption alone does not isolate a same-account agent, and a stored flag is not a verified runtime.")}
        {canWrite ? "" : " " + t("Read-only access — nothing here can be changed.")}
      </p>
    </section>
  );
}
