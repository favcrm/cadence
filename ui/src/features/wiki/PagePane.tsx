import { useState, type ReactNode } from "react";
import type { Route } from "../../lib/router";
import Button from "../../ui/Button";
import { fmtBytes } from "../../lib/fmt";
import type { WikiPage } from "./api";
import { relTime } from "./history";
import { Crumbs, Note } from "./shared";
import { useTranslate } from "../../lib/locale";
import { beginPrivateOperation } from "../../lib/privateSession";
import { exportOriginal } from "./transfer";
import { baseName } from "./paths";
import { whoLabel } from "./hosted";
import WikiDocumentHeader from "./WikiDocumentHeader";
import WikiReader from "./WikiReader";
import WikiSourcePreview from "./WikiSourcePreview";
import { extOf } from "./preview";

/** The same document toolbar and reader in Wiki and project Context. */
export default function PagePane({ page, navHref, readOnly, hosted, section, citedPage, viewerSub, accessButton, accessPanel }: {
  page: WikiPage;
  navHref: (route: Route) => string;
  readOnly: boolean;
  /** A hosted Worker board: it serves a pinned page's text, not the transfer export route. */
  hosted?: boolean;
  section?: string;
  citedPage?: number;
  viewerSub?: string | null;
  accessButton?: ReactNode;
  accessPanel?: ReactNode;
}) {
  const t = useTranslate();
  const [downloadError, setDownloadError] = useState<string | null>(null);
  // Only the transport that really holds this revision's bytes offers the
  // download: the native daemon's verified export, or the text a hosted pinned
  // read already returned. A hosted historical attachment has no byte route,
  // so no button claims one.
  const hostedPinnedText = hosted === true && page.text !== undefined;
  const canDownload = Boolean(page.rev) && (hosted === true ? hostedPinnedText : true);
  const save = (blob: Blob) => {
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = baseName(page.path);
    link.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  };
  const download = async () => {
    if (!page.rev) return;
    if (hosted === true) {
      save(new Blob([page.text ?? ""], { type: "text/markdown;charset=utf-8" }));
      return;
    }
    const operation = beginPrivateOperation();
    try {
      const blob = await exportOriginal(page.path, page.rev, operation);
      operation.assertCurrent();
      save(blob);
    } catch (error) {
      if (!operation.signal.aborted) setDownloadError(error instanceof Error ? error.message : String(error));
    } finally {
      operation.dispose();
    }
  };
  const edit = <Button variant={page.historical || readOnly ? "secondary" : "primary"} disabled={readOnly}
    title={readOnly ? t("Sign in with editing access to edit") : undefined}
    href={readOnly ? undefined : navHref({ screen: "wiki", mode: "edit", path: page.path, query: null })}>{t("Edit")}</Button>;
  const current = page.historical ? <Button variant="primary" href={navHref({ screen: "wiki", mode: "browse", path: page.path, query: null })}>{t("Open the current revision")}</Button> : null;
  const downloadAction = page.historical && canDownload ? <Button onClick={() => void download()}>{t("Download original")}</Button> : null;
  const name = baseName(page.path);
  const ext = extOf(name);
  const isSource = ext === "json" || ext === "txt" || ext === "log";
  const header = (title?: string, titleId?: string) => <>
    <WikiDocumentHeader
      breadcrumb={<Crumbs path={page.path} hrefFor={(path) => navHref({ screen: "wiki", mode: "browse", path: path || null, query: null })} />}
      title={isSource ? name : title ?? name.replace(/\.(?:md|markdown|txt)$/i, "")}
      titleId={titleId}
      metadata={<>
        {isSource && <span className="chip bg-ink-800 text-ink-300">{ext.toUpperCase()}</span>}
        {isSource && page.size != null && <p className="wk-meta">{fmtBytes(page.size)}</p>}
        {page.historical && <p className="wk-meta">{t("Pinned revision")} <span className="num">{page.rev}</span></p>}
        {section && <p className="wk-meta">{t("Cited section")}: {section}</p>}
        {citedPage !== undefined && <p className="wk-meta">{t("Cited page")}: {citedPage}</p>}
        {(page.edited_by || page.mtime) && <p className="wk-meta">
          {page.edited_by && <>{t("Edited by")} <b>{whoLabel(page.edited_by, viewerSub, t, hosted)}</b></>}
          {page.edited_by && page.mtime && " · "}{relTime(page.mtime)}
        </p>}
      </>}
      primary={current ?? (!readOnly ? edit : downloadAction)}
      secondary={<>
        <Button href={navHref({ screen: "wiki", mode: "search", path: null, query: null })}>{t("Search")}</Button>
        <Button href={navHref({ screen: "wiki", mode: "history", path: page.path, query: null })}>{t("History")}</Button>
        {(current || readOnly) && edit}
        {downloadAction && (current || !readOnly) && downloadAction}
        {accessButton}
      </>}
    />
    {accessPanel}
    {page.historical && <Note>{t("Open the current revision to read the live page.")}</Note>}
    {downloadError && <Note warn>{downloadError}</Note>}
  </>;
  const empty = <p className="text-ink-500">{page.historical
    ? canDownload
      ? t("This revision has no page text. Download the pinned original.")
      : t("This board cannot serve this file’s historical bytes.")
    : t("This page is empty.")}</p>;
  if (isSource) return <div className="wk-file-preview">
    {header()}
    {page.text === undefined ? empty : page.text === "" ? <p className="text-ink-500">{t("This file is empty.")}</p> :
      <WikiSourcePreview key={JSON.stringify([page.path, page.rev, page.historical])} text={page.text} format={ext === "json" ? "json" : "text"} />}
  </div>;
  return <WikiReader path={page.path} text={page.text ?? ""} header={header} fallback={empty} />;
}
