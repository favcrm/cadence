import { useEffect, useState, type ReactNode } from "react";
import { fmtBytes } from "../../lib/fmt";
import type { Route } from "../../lib/router";
import { useTranslate } from "../../lib/locale";
import { onPrivateReadsPaused, privateReadsAllowed, privateSessionGeneration } from "../../lib/privateSession";
import Button from "../../ui/Button";
import { wiki, WikiError, type WikiExtractedResponse, type WikiPage } from "./api";
import WikiSourcePreview from "./WikiSourcePreview";
import { baseName } from "./paths";
import { relTime } from "./history";
import { kindLabel, type PreviewKind } from "./preview";
import { Crumbs, Failure, Note, useWikiBlobSource } from "./shared";
import WikiDocumentHeader from "./WikiDocumentHeader";
import { statusText, whoLabel } from "./hosted";
import { WikiFileLoadingStage } from "./WikiLoading";

export function BlobPane({ page, blob, navHref, hosted, viewerSub, accessButton, accessPanel }: {
  page: WikiPage;
  blob: PreviewKind;
  navHref: (route: Route) => string;
  hosted?: boolean;
  viewerSub?: string | null;
  accessButton?: ReactNode;
  accessPanel?: ReactNode;
}) {
  const t = useTranslate();
  const { src, download, error, loading } = useWikiBlobSource(page.path, blob, true);
  const name = baseName(page.path);
  const status = statusText(page.status);
  const supportsBotView = hosted === true || page.status != null;
  const [view, setView] = useState<"original" | "extracted">("original");
  const [extractedState, setExtractedState] = useState<{
    status: "idle" | "loading" | "ready" | "unavailable" | "error";
    data: WikiExtractedResponse | null;
    error: string | null;
  }>({ status: "idle", data: null, error: null });
  const [refreshTick, setRefreshTick] = useState(0);

  useEffect(() => {
    setView("original");
    setExtractedState({ status: "idle", data: null, error: null });
  }, [page.path, page.rev]);

  useEffect(() => {
    if (!supportsBotView || view !== "extracted") return;
    let cancelled = false;
    const generation = privateSessionGeneration();
    const stop = onPrivateReadsPaused(() => {
      cancelled = true;
      setExtractedState({ status: "idle", data: null, error: null });
    });
    setExtractedState({ status: "loading", data: null, error: null });
    wiki
      .extracted(page.path)
      .then((data) => {
        if (cancelled || generation !== privateSessionGeneration() || !privateReadsAllowed()) return;
        setExtractedState({ status: "ready", data, error: null });
      })
      .catch((err: unknown) => {
        if (cancelled || generation !== privateSessionGeneration()) return;
        if (err instanceof WikiError && (err.status === 404 || err.status === 501)) {
          setExtractedState({ status: "unavailable", data: null, error: null });
          return;
        }
        setExtractedState({
          status: "error",
          data: null,
          error: err instanceof Error ? err.message : String(err),
        });
      });
    return () => {
      cancelled = true;
      stop();
    };
  }, [page.path, page.rev, refreshTick, supportsBotView, view]);

  const effectiveStatus = extractedState.data?.status ?? page.status;
  const effectiveReason = extractedState.data?.status_reason ?? page.status_reason;
  const effectiveStatusMeta = statusText(effectiveStatus);
  const ocrWarningBanner = effectiveStatusMeta?.warn ? (
    <Note warn>
      <strong>{t("Bots cannot read text from this file yet.")}</strong>{" "}
      {t("Upload a searchable PDF or source spreadsheet/document so assistants can cite prices and terms.")}
      {effectiveReason ? <span className="num"> ({effectiveReason})</span> : null}
    </Note>
  ) : null;

  return (
    <div className="wk-file-preview">
      <WikiDocumentHeader
        breadcrumb={<Crumbs path={page.path} hrefFor={(path) => navHref({ screen: "wiki", mode: "browse", path: path || null, query: null })} />}
        title={name}
        metadata={<>
          <span className="chip bg-ink-800 text-ink-300">{kindLabel(name, page.mime)}</span>
          {page.size != null && <p className="wk-meta">{fmtBytes(page.size)}</p>}
          {page.mime && <p className="wk-meta">{page.mime}</p>}
          {page.edited_by && <p className="wk-meta">{t("uploaded by")} {whoLabel(page.edited_by, viewerSub, t, hosted)}</p>}
          {status && <p className="wk-meta">{t(status.text)}{page.status_reason ? ` — ${page.status_reason}` : ""}</p>}
          {page.mtime && <p className="wk-meta">{relTime(page.mtime)}</p>}
        </>}
        primary={download && <a className="btn btn-primary" href={download} download={name}>{t("Download")}</a>}
        secondary={<>
          <Button href={navHref({ screen: "wiki", mode: "search", path: null, query: null })}>{t("Search")}</Button>
          {accessButton}
        </>}
      />
      {accessPanel}
      {ocrWarningBanner}
      {supportsBotView && (
        <div className="wk-blob-tabs" role="tablist" aria-label={t("File inspection mode")}>
          <button
            type="button"
            role="tab"
            aria-selected={view === "original"}
            className={`wk-blob-tab${view === "original" ? " on" : ""}`}
            onClick={() => setView("original")}
          >
            {t("Original preview")}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={view === "extracted"}
            className={`wk-blob-tab${view === "extracted" ? " on" : ""}`}
            onClick={() => setView("extracted")}
          >
            {t("Bot view")}
          </button>
        </div>
      )}
      {view === "extracted" && supportsBotView ? (
        extractedState.status === "loading" ? (
          <WikiFileLoadingStage label="Loading extracted text…" />
        ) : extractedState.status === "unavailable" ? (
          <Note>{t("Extracted bot view is unavailable on this board.")}</Note>
        ) : extractedState.status === "error" ? (
          <Failure what="could not load extracted text" error={extractedState.error ?? "Unknown error"} />
        ) : extractedState.data?.status === "pending" ? (
          <Note>
            {t("Text extraction is still queued. Check again in a moment.")}{" "}
            <Button onClick={() => setRefreshTick((n) => n + 1)}>{t("Refresh")}</Button>
          </Note>
        ) : extractedState.data && extractedState.data.extracted.trim() !== "" ? (
          <div className="wk-extracted-wrap">
            <div className="wk-extracted-meta">
              <span className="chip bg-ink-800 text-ink-300">
                {extractedState.data.status ?? "indexed"}
              </span>
              {extractedState.data.rev && (
                <span className="wk-meta num">
                  {t("Revision")} {extractedState.data.rev.slice(0, 12)}
                </span>
              )}
              <span className="wk-meta num">
                {extractedState.data.char_count ?? extractedState.data.extracted.length} {t("chars")}
              </span>
              <span className="wk-meta num">
                ~{extractedState.data.estimated_tokens ?? Math.ceil(extractedState.data.extracted.length / 4)} {t("tokens")}
              </span>
            </div>
            <WikiSourcePreview
              key={JSON.stringify([page.path, extractedState.data.rev ?? page.rev, "extracted"])}
              text={extractedState.data.extracted}
              format="text"
              label={t("Extracted text")}
              footLabel={t("Indexed text seen by assistants")}
            />
          </div>
        ) : (
          <Note warn>
            {t("No searchable text was extracted from this file.")}
            {effectiveReason ? ` (${effectiveReason})` : ""}
          </Note>
        )
      ) : error ? <Failure what="could not open this file" error={error} /> : loading ? <WikiFileLoadingStage label="Loading file contents…" /> : <div className="wk-pstage">
        {blob === "image" && src ? (
          <img className="wk-img" src={src} alt={name} />
        ) : blob === "video" && src ? (
          <video className="wk-video" src={src} controls preload="metadata">
            <track kind="captions" />
          </video>
        ) : blob === "pdf" && src ? (
          // Chrome's PDF viewer will not run in a fully sandboxed frame, and the sandbox stays:
          // the blob opens in its own tab, where the browser's isolated viewer renders it.
          <a className="btn btn-primary" href={src} target="_blank" rel="noopener noreferrer">{t("Open PDF")}</a>
        ) : (
          <div className="wk-no-preview">
            <strong>{t("No inline preview")}</strong>
            <p className="wk-ebody">{download
              ? t("Download the original to open it in another app.")
              : t("This file type cannot be displayed here.")}</p>
          </div>
        )}
      </div>}
    </div>
  );
}
