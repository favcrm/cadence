import { useCallback, useEffect, useId, useRef, useState } from "react";
import { api, ApiError, type TenderReview, type TenderReviewCommand } from "../../lib/api";
import { useLocale } from "../../lib/locale";
import { onPrivateReadsPaused, privateReadsAllowed, privateSessionGeneration, usingPrivateOperation } from "../../lib/privateSession";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import { saveBytes } from "../canvas/ArtifactView";
import { deliverableDisplayName } from "./Evidence";
import { safeWikiPath, wikiRevisionHref } from "../wiki/citations";
import type { IssuePageProps } from "./issuePageProps";

type Action = TenderReview["actions"][number];

type Props = {
  id: string;
  files: { name: string; size: number }[];
  readOnly: boolean;
  evidenceHref: string;
  onWrite: IssuePageProps["onWrite"];
  onRefresh: () => void;
};

export function TenderReviewCard({ id, files, readOnly, evidenceHref, onWrite, onRefresh }: Props) {
  const { t, formatNumber } = useLocale();
  const [review, setReview] = useState<TenderReview | null>(null);
  const [loading, setLoading] = useState(true);
  const [hidden, setHidden] = useState(false);
  const [error, setError] = useState("");
  const [mustRecheck, setMustRecheck] = useState(false);
  const [saving, setSaving] = useState(false);
  const [downloading, setDownloading] = useState(false);
  const sequence = useRef(0);
  const privacyEpoch = useRef(0);
  const loadingRef = useRef(false);
  const savingRef = useRef(false);
  const downloadingRef = useRef(false);
  const tRef = useRef(t);
  tRef.current = t;
  const clearPrivateDetails = useCallback(() => {
    privacyEpoch.current++;
    sequence.current++;
    loadingRef.current = false;
    savingRef.current = false;
    downloadingRef.current = false;
    setDownloading(false);
    setReview(null);
    setHidden(false);
    setError("");
    setMustRecheck(true);
    setLoading(false);
    setSaving(false);
  }, []);
  const refresh = useCallback(async () => {
    if (savingRef.current) return;
    const request = ++sequence.current;
    downloadingRef.current = false;
    setDownloading(false);
    loadingRef.current = true;
    setLoading(true);
    setError("");
    try {
      const next = await api.tenderReview(id);
      if (request !== sequence.current) return;
      setReview(next);
      setHidden(false);
      setMustRecheck(false);
    } catch (err) {
      if (request !== sequence.current) return;
      if (err instanceof ApiError && (err.status === 401 || err.status === 403)) {
        clearPrivateDetails();
      } else if (err instanceof ApiError && (err.status === 404 || (err.status === 501 && err.code === "not_implemented"))) {
        setReview(null);
        setHidden(true);
      } else {
        setMustRecheck(true);
        setError(err instanceof Error ? err.message : tRef.current("Could not load review."));
      }
    } finally {
      if (request === sequence.current) {
        loadingRef.current = false;
        setLoading(false);
      }
    }
  }, [id, clearPrivateDetails]);
  useEffect(() => {
    setReview(null);
    setHidden(false);
    setSaving(false);
    void refresh();
    return () => { sequence.current++; savingRef.current = false; };
  }, [refresh]);
  useEffect(() => onPrivateReadsPaused(clearPrivateDetails), [clearPrivateDetails]);

  const update = async (command: TenderReviewCommand) => {
    if (savingRef.current || loadingRef.current || mustRecheck || readOnly || !review?.can_update) return;
    savingRef.current = true;
    const request = ++sequence.current;
    downloadingRef.current = false;
    setDownloading(false);
    setSaving(true);
    setError("");
    try {
      const next = await api.updateTenderReview(id, command);
      if (request !== sequence.current) return;
      setReview(next);
      onRefresh();
    } catch (err) {
      if (request !== sequence.current) return;
      if (err instanceof ApiError && (err.status === 401 || err.status === 403)) {
        clearPrivateDetails();
      } else {
        setMustRecheck(true);
        setError(`${err instanceof Error ? err.message : tRef.current("Could not update review.")} ${tRef.current("Recheck sources before making another change.")}`);
      }
    } finally {
      if (request === sequence.current) {
        savingRef.current = false;
        setSaving(false);
      }
    }
  };

  const download = async () => {
    if (!review?.summary || review.status === "stale" || mustRecheck || loadingRef.current || savingRef.current || downloadingRef.current || !privateReadsAllowed()) return;
    const request = sequence.current;
    const revision = review.revision;
    const generation = privateSessionGeneration();
    downloadingRef.current = true;
    setDownloading(true);
    setError("");
    try {
      await usingPrivateOperation(undefined, async (op) => {
        const bytes = await api.tenderClientDrafts(id, revision, op);
        op.assertCurrent();
        if (request !== sequence.current || generation !== privateSessionGeneration()) return;
        saveBytes(bytes, "application/zip", `client-drafts-v${revision}.zip`);
      });
    } catch (err) {
      if (request !== sequence.current || generation !== privateSessionGeneration()) return;
      if (err instanceof ApiError && (err.status === 401 || err.status === 403)) {
        clearPrivateDetails();
      } else if (err instanceof ApiError && err.status === 404 && err.code === "not_found") {
        clearPrivateDetails();
        setHidden(true);
      } else if (err instanceof ApiError && err.status === 409) {
        setMustRecheck(true);
        setError(tRef.current("Drafts changed or sources are stale. Recheck sources before downloading."));
      } else {
        setError(err instanceof Error ? err.message : tRef.current("Could not download client drafts."));
      }
    } finally {
      if (request === sequence.current) {
        downloadingRef.current = false;
        setDownloading(false);
      }
    }
  };

  if (hidden) return null;
  const pending = review?.actions.filter((action) => action.status !== "verified").length ?? 0;
  const governingSourceChanged = review?.actions.some((action) => action.kind === "source" && action.id !== "rate-source") ?? false;
  const locked = readOnly || !review?.can_update || mustRecheck || loading || saving;
  const status = review?.status === "stale"
    ? t("Source changed · review required")
    : mustRecheck ? t("Recheck required")
    : review?.status === "ready"
      ? t("Ready for human approval")
      : `${t("Draft ready")} · ${formatNumber(pending)} ${pending === 1 ? t("action needed") : t("actions needed")}`;
  const pdfs = files.filter((file) => /\.pdf$/i.test(file.name));
  return (
    <section className="card p-4 grid min-w-0 gap-3" aria-label={t("Resolve & Recheck")}>
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="min-w-0">
          <h2 className="text-cardtitle font-semibold text-ink-100 m-0">{t("Resolve & Recheck")}</h2>
          {review && <p className="text-secondary text-ink-300 m-0 mt-1" role="status">{status}</p>}
        </div>
        <Button size="sm" loading={loading} disabled={saving} onClick={() => void refresh()}>{t("Recheck sources")}</Button>
      </div>
      {loading && !review && <p className="text-secondary text-ink-400 m-0" role="status">{t("Loading…")}</p>}
      {error && <p className="text-secondary text-warn m-0" role="alert">{error}</p>}
      {review && <>
        <p className="text-micro text-ink-400 m-0 break-words">{review.reference} · {t("Revision")} {formatNumber(review.revision)}</p>
        {(readOnly || !review.can_update) && <p className="text-secondary text-ink-400 m-0">{t("Read only")}</p>}
        {governingSourceChanged && <p className="text-secondary text-warn m-0">{t("The governing source changed. A revised specialist draft is required.")}</p>}
        {review.summary && <details className="border-t border-ink-850 pt-2 min-w-0">
          <summary className="lnk cursor-pointer text-label font-medium py-1.5">{t("Review & Download")}</summary>
          <div className="grid min-w-0 gap-2 pt-2">
            <p className="text-secondary text-ink-300 m-0 break-words">
              <strong>{t("Deadline")}:</strong> {review.summary.deadline.date}{review.summary.deadline.time && ` · ${review.summary.deadline.time}`} · {review.summary.deadline.source}
            </p>
            <p className="text-secondary text-ink-300 m-0 break-words"><strong>{t("Base price")}:</strong> {review.summary.base.currency} {review.summary.base.amount ?? t("Unresolved")}</p>
            <p className="text-secondary text-ink-300 m-0 break-words"><strong>{t("Payment terms")}:</strong> {review.summary.payment.status === "sourced" ? review.summary.payment.text : t("Unresolved")}</p>
            <p className="text-secondary text-ink-300 m-0 break-words">
              <strong>{t("Change since last revision")}:</strong> {review.summary.change.kind === "initial"
                ? t("Initial draft")
                : review.summary.change.kind === "regenerated"
                ? t("Regenerated draft")
                : `${review.summary.change.kind === "rate" ? t("Rate confirmed") : t("Declaration confirmed")}: ${review.summary.change.label}`}
            </p>
            {review.summary.optional_unpriced > 0 && <p className="text-secondary text-ink-300 m-0">
              {formatNumber(review.summary.optional_unpriced)} {review.summary.optional_unpriced === 1 ? t("unpriced option · not blocking") : t("unpriced options · not blocking")}
            </p>}
            <p className="text-secondary text-ink-400 m-0">{t("Drafts only: presentation and quotation. The private checklist and PDF attachments are not included. Nothing is approved or sent.")}</p>
            {(review.status === "stale" || mustRecheck || loading || saving) && <p className="text-secondary text-warn m-0" role="status">{t("Download unavailable while sources are stale or being rechecked. Recheck sources before downloading.")}</p>}
            <div><Button size="sm" loading={downloading} disabled={review.status === "stale" || mustRecheck || loading || saving || downloading} onClick={() => void download()}>{t("Download client drafts")}</Button></div>
          </div>
        </details>}
        <ul className="list-none m-0 p-0 grid min-w-0 gap-3">
          {review.actions.map((action) => <li key={action.id} className="border-t border-ink-850 pt-3 min-w-0 grid gap-1.5">
            <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
              <strong className="text-label text-ink-100 break-words">{action.label}</strong>
              <span className={`text-micro font-medium ${action.status === "verified" ? "text-ok" : "text-warn"}`}>{action.status === "verified" ? t("Verified") : action.status === "stale" ? t("Stale") : t("Open")}</span>
            </div>
            <p className="text-secondary text-ink-400 m-0 break-words">{t("Owner")}: {action.owner}</p>
            <p className="text-secondary text-ink-300 m-0 [overflow-wrap:anywhere]">{t("Evidence")}: {action.evidence}</p>
            {action.source && <EvidenceSource action={action} />}
            {review.can_update && !readOnly && action.status === "open" && action.kind === "rate" && action.line != null && !governingSourceChanged &&
              <details className="min-w-0">
                <summary className="lnk cursor-pointer text-label py-1.5">{t("Add rate evidence")}</summary>
                <RateForm key={`${action.id}:${review.revision}`} action={action} revision={review.revision} disabled={locked} onSubmit={update} />
              </details>}
            {review.can_update && !readOnly && action.status === "open" && action.kind === "declaration" && review.status !== "stale" &&
              <details className="min-w-0">
                <summary className="lnk cursor-pointer text-label py-1.5">{t("Review signed declaration")}</summary>
                <DeclarationForm key={`${action.id}:${review.revision}`} id={id} revision={review.revision} pdfs={pdfs} evidenceHref={evidenceHref} disabled={locked} onSubmit={update} onWrite={onWrite} onRefresh={onRefresh} onAccessDenied={clearPrivateDetails} privacyEpoch={privacyEpoch} />
              </details>}
          </li>)}
        </ul>
        <div className="border-t border-ink-850 pt-3 min-w-0 grid gap-1">
          <strong className="text-label text-ink-100">{t("Current draft files")}</strong>
          {Object.entries(review.files).map(([kind, name]) => <p key={kind} className="text-secondary text-ink-300 m-0 break-words">{t(kind === "presentation" ? "Presentation" : kind === "quotation" ? "Quotation" : "Checklist")}: {deliverableDisplayName(name)}</p>)}
          <p className="text-micro text-ink-400 m-0">{t("Earlier drafts remain on this ticket.")} <Link className="lnk" href={evidenceHref}>{t("Open Files & Links")}</Link></p>
        </div>
      </>}
    </section>
  );
}

function EvidenceSource({ action }: { action: Action }) {
  const { t } = useLocale();
  const source = action.source!;
  const path = safeWikiPath(source.path);
  const href = path && (action.kind === "source" || action.status === "open"
    ? `/wiki/${path.split("/").map(encodeURIComponent).join("/")}`
    : wikiRevisionHref(path, { at: source.rev }));
  return <p className="text-micro text-ink-400 m-0 break-words">
    {t("Source")}: {href
      ? <Link className="lnk" href={href}>{source.path.split("/").at(-1)}</Link>
      : source.path}
    {" · "}{t("Revision")} <span title={source.rev}>{source.rev.slice(0, 8)}</span>
  </p>;
}

function RateForm({ action, revision, disabled, onSubmit }: { action: Action; revision: number; disabled: boolean; onSubmit: (command: TenderReviewCommand) => void }) {
  const { t } = useLocale();
  const uid = useId();
  const [rate, setRate] = useState("");
  const [evidence, setEvidence] = useState("");
  const [invalid, setInvalid] = useState<"rate" | "evidence" | null>(null);
  return <form noValidate className="grid min-w-0 gap-2 mt-1" aria-label={action.label} onSubmit={(event) => {
    event.preventDefault();
    const next = !/^\d{1,29}(?:\.\d{1,2})?$/.test(rate) ? "rate"
      : !evidence.trim() || /[\r\n]/.test(evidence) ? "evidence" : null;
    setInvalid(next);
    if (next) {
      (event.currentTarget.elements.namedItem(next) as HTMLElement | null)?.focus();
    } else if (action.line != null) {
      onSubmit({ revision, action: "confirm_rate", line: action.line, rate, evidence });
    }
  }}>
    <p className="text-micro text-ink-400 m-0">{t("Use the selected line and copy its exact row from the current pinned rate schedule.")}</p>
    <label className="slabel" htmlFor={`${uid}-rate`}>{t("Unit rate (decimal)")}</label>
    <input id={`${uid}-rate`} name="rate" className="field w-full min-w-0" inputMode="decimal"
      aria-invalid={invalid === "rate"} aria-describedby={invalid === "rate" ? `${uid}-error` : undefined}
      required maxLength={32} value={rate} onChange={(event) => { setRate(event.target.value); setInvalid(null); }} disabled={disabled} />
    <label className="slabel" htmlFor={`${uid}-row`}>{t("Exact schedule row")}</label>
    <textarea id={`${uid}-row`} name="evidence" className="field w-full min-w-0 !h-auto py-2" rows={2}
      aria-invalid={invalid === "evidence"} aria-describedby={invalid === "evidence" ? `${uid}-error` : undefined}
      required maxLength={2048} value={evidence} onChange={(event) => { setEvidence(event.target.value); setInvalid(null); }} disabled={disabled} />
    {invalid && <p id={`${uid}-error`} className="text-secondary text-warn m-0" role="alert">
      {invalid === "rate" ? t("Enter a rate with up to two decimal places.") : t("Copy one exact row from the rate schedule.")}
    </p>}
    <div><Button size="sm" type="submit" variant="secondary" disabled={disabled}>{t("Confirm rate")}</Button></div>
  </form>;
}

function DeclarationForm({ id, revision, pdfs, evidenceHref, disabled, onSubmit, onWrite, onRefresh, onAccessDenied, privacyEpoch }: { id: string; revision: number; pdfs: Props["files"]; evidenceHref: string; disabled: boolean; onSubmit: (command: TenderReviewCommand) => void; onWrite: Props["onWrite"]; onRefresh: () => void; onAccessDenied: () => void; privacyEpoch: { current: number } }) {
  const { t } = useLocale();
  const uid = useId();
  const [file, setFile] = useState("");
  const [signed, setSigned] = useState(false);
  const [uploading, setUploading] = useState(false);
  const [error, setError] = useState("");
  const [invalid, setInvalid] = useState<"file" | "signed" | null>(null);
  const uploadSequence = useRef(0);
  useEffect(() => () => { uploadSequence.current++; }, []);
  useEffect(() => {
    if (file && !pdfs.some((pdf) => pdf.name === file)) {
      setFile("");
      setSigned(false);
    }
  }, [file, pdfs]);
  return <form noValidate className="grid min-w-0 gap-2 mt-1" aria-label={t("Confirm signed declaration")} onSubmit={(event) => {
    event.preventDefault();
    const next = !pdfs.some((pdf) => pdf.name === file) ? "file" : !signed ? "signed" : null;
    setInvalid(next);
    if (next) (event.currentTarget.elements.namedItem(next) as HTMLElement | null)?.focus();
    else onSubmit({ revision, action: "confirm_declaration", file, signed: true });
  }}>
    <p className="text-micro text-ink-400 m-0">{t("Preview the PDF and check its signature before confirming.")} <Link className="lnk" href={evidenceHref}>{t("Open Files & Links")}</Link></p>
    <label className="slabel" htmlFor={`${uid}-upload`}>{t("Attach signed PDF")}</label>
    <input id={`${uid}-upload`} name="upload" type="file" accept=".pdf,application/pdf" disabled={disabled || uploading} className="text-secondary min-w-0 w-full"
      aria-invalid={!!error} aria-describedby={error ? `${uid}-upload-error` : undefined} onChange={(event) => {
      const selected = event.target.files?.[0];
      event.target.value = "";
      if (!selected) return;
      const request = ++uploadSequence.current;
      const session = privateSessionGeneration();
      const epoch = privacyEpoch.current;
      const current = () => request === uploadSequence.current && epoch === privacyEpoch.current && session === privateSessionGeneration() && privateReadsAllowed();
      setFile(""); setSigned(false); setInvalid(null);
      setUploading(true); setError("");
      void (async () => {
        try {
          if (!/\.pdf$/i.test(selected.name) || await selected.slice(0, 5).text() !== "%PDF-") {
            if (current()) setError(t("Choose a PDF file with a valid PDF header."));
            return;
          }
          if (!current()) return;
          const result = await api.attach(id, selected.name, selected);
          if (!current()) return;
          onWrite(result, `${id} attach ${selected.name}`);
          onRefresh();
        } catch (err) {
          if (!current()) return;
          if (err instanceof ApiError && (err.status === 401 || err.status === 403)) onAccessDenied();
          else setError(err instanceof Error ? err.message : t("Could not attach file."));
        } finally {
          if (current()) setUploading(false);
        }
      })();
    }} />
    {uploading && <p role="status" className="text-micro text-ink-400 m-0">{t("Uploading…")}</p>}
    {error && <p id={`${uid}-upload-error`} role="alert" className="text-secondary text-warn m-0">{error}</p>}
    <label className="slabel" htmlFor={`${uid}-pdf`}>{t("On-ticket PDF")}</label>
    <select id={`${uid}-pdf`} name="file" className="field w-full min-w-0"
      required aria-invalid={invalid === "file"} aria-describedby={invalid === "file" ? `${uid}-error` : undefined}
      value={file} disabled={disabled || uploading} onChange={(event) => { setFile(event.target.value); setSigned(false); setInvalid(null); }}>
      <option value="">{t("Select a PDF")}</option>
      {pdfs.map((pdf) => <option key={pdf.name} value={pdf.name}>{deliverableDisplayName(pdf.name)}</option>)}
    </select>
    <label className="text-secondary text-ink-300 flex items-start gap-2"><input type="checkbox" name="signed"
      required aria-invalid={invalid === "signed"} aria-describedby={invalid === "signed" ? `${uid}-error` : undefined}
      checked={signed} disabled={disabled || uploading} onChange={(event) => { setSigned(event.target.checked); setInvalid(null); }} />
      {t("I have seen the authorized signature on this PDF.")}</label>
    {invalid && <p id={`${uid}-error`} className="text-secondary text-warn m-0" role="alert">
      {invalid === "file" ? t("Choose the signed PDF on this ticket.") : t("Verify the signature before confirming.")}
    </p>}
    <div><Button size="sm" type="submit" variant="secondary" disabled={disabled || uploading}>{t("Confirm declaration")}</Button></div>
  </form>;
}
