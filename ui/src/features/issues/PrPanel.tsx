import SafeLink from "../../ui/SafeLink";
import { useRef, useState } from "react";
import { api } from "../../lib/api";
import { useTranslate } from "../../lib/locale";
import { fmtTime } from "../../lib/fmt";
import { validateWebUrl } from "../../lib/urlInput";
import type { IssueDetail } from "../../lib/types";
import Button from "../../ui/Button";
import Md from "../../ui/Md";
import { ciRunUrlRefs, prRef, verdictNoteRefs } from "./model";
import { type IssuePageProps as Props } from "./issuePageProps";
import { HostedPrGateSection } from "../home/HostedMergeGate";

export function PrPanel({
  detail,
  readOnly,
  onWrite,
  onError,
}: {
  detail: IssueDetail;
  readOnly: boolean;
  onWrite: Props["onWrite"];
  onError: Props["onError"];
}) {
  const t = useTranslate();
  const pr = prRef(detail.refs);
  const reports = detail.reports ?? [];
  const verdictNotes = verdictNoteRefs(detail.refs);
  const ciLinks = ciRunUrlRefs(detail.refs);
  const [url, setUrl] = useState("");
  const [urlError, setUrlError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const pending = useRef(false);
  return (
    <div className="grid gap-5">
      <section className="card p-4 grid gap-3">
        <h2 className="text-cardtitle font-semibold text-ink-100 m-0">
          {pr?.label ?? "No pull request yet"}
        </h2>
        {pr ? (
          <>
            <p className="text-secondary text-ink-400 m-0">
              View live checks and merge queue status on the pull request.
            </p>
            {pr.href ? (
              <SafeLink className="lnk text-secondary break-all" href={pr.href}>
                {pr.href}
              </SafeLink>
            ) : (
              <p className="text-secondary text-ink-400 m-0">
                This reference has no URL.
              </p>
            )}
          </>
        ) : (
          <>
            <p className="text-secondary text-ink-400 m-0">
              Link a pull request to keep its reviews and delivery evidence
              together.
            </p>
            {!readOnly && (
              <form
                className="issue-pr-form"
                noValidate
                onSubmit={async (e) => {
                  e.preventDefault();
                  if (pending.current || readOnly) return;
                  const checked = validateWebUrl(url, { allowHttp: false });
                  if (!checked.ok) {
                    setUrlError(t(checked.error));
                    return;
                  }
                  setUrlError(null);
                  setUrl(checked.url);
                  pending.current = true;
                  setBusy(true);
                  try {
                    const result = await api.addRef(
                      detail.id,
                      "pr",
                      { url: checked.url },
                      undefined,
                      detail.rev,
                    );
                    onWrite(result, `${detail.id} ref pr`);
                    setUrl("");
                  } catch (e) {
                    onError(e, "ref");
                  } finally {
                    pending.current = false;
                    setBusy(false);
                  }
                }}
              >
                <label className="grid gap-1.5 min-w-0">
                  <span className="slabel">Pull request URL</span>
                  <input
                    className="field w-full min-w-0"
                    type="url"
                    required
                    disabled={busy}
                    value={url}
                    aria-invalid={urlError !== null || undefined}
                    onChange={(e) => {
                      setUrl(e.target.value);
                      if (urlError !== null) setUrlError(null);
                    }}
                    placeholder="https://github.com/…/pull/1"
                  />
                </label>
                {urlError !== null && (
                  <p className="text-label text-fail m-0" role="alert">
                    {urlError}
                  </p>
                )}
                <Button type="submit" loading={busy} disabled={!url.trim()}>
                  Add PR
                </Button>
              </form>
            )}
          </>
        )}
      </section>
      {pr && (pr.href || pr.label) && (
        <HostedPrGateSection
          detail={detail}
          prRef={pr.href ?? pr.label}
          readOnly={readOnly}
        />
      )}
      {ciLinks.length > 0 && (
        <section className="card p-4 grid gap-2.5">
          <h2 className="text-cardtitle font-semibold text-ink-100 m-0">
            {t("Workflow & CI runs")}
          </h2>
          <ul className="list-none m-0 p-0 grid gap-1.5">
            {ciLinks.map((ref, idx) => (
              <li key={`ci-link-${idx}`} className="text-secondary num min-w-0">
                <SafeLink className="lnk break-all" href={ref.url!}>
                  {ref.label ?? ref.url} ↗
                </SafeLink>
              </li>
            ))}
          </ul>
        </section>
      )}
      <section className="grid gap-3">
        <h2 className="text-cardtitle font-semibold text-ink-100 m-0">
          {t("Review reports & verdict notes")}
        </h2>
        {reports.length === 0 && verdictNotes.length === 0 ? (
          <p className="text-secondary text-ink-400 m-0">
            {t("No review reports recorded on this issue.")}
          </p>
        ) : (
          <>
            {reports.map((r) => (
              <article key={r.name} className="card p-4 grid gap-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <b className="text-ink-100">{r.agent ?? r.name}</b>
                  <span className="chip bg-ink-800 text-ink-300">
                    {r.kind ?? "report"}
                  </span>
                </div>
                {r.at && (
                  <time className="num text-micro text-ink-500" dateTime={r.at}>
                    {fmtTime(r.at)}
                  </time>
                )}
                {r.body && (
                  <div className="issue-reader">
                    <Md text={r.body} />
                  </div>
                )}
              </article>
            ))}
            {verdictNotes.length > 0 && (
              <ul className="list-none m-0 p-0 grid gap-2">
                {verdictNotes.map((note, idx) => (
                  <li key={`verdict-note-${idx}`} className="card px-4 py-3 flex flex-wrap items-center justify-between gap-2">
                    <div className="min-w-0">
                      <div className="text-label font-medium text-ink-100 truncate">
                        {note.label ?? note.path}
                      </div>
                      {note.path && (
                        <div className="text-micro text-ink-400 num truncate">{note.path}</div>
                      )}
                    </div>
                    <span className="chip bg-ink-800 text-ink-300 shrink-0">{t("Note")}</span>
                  </li>
                ))}
              </ul>
            )}
          </>
        )}
      </section>
    </div>
  );
}
