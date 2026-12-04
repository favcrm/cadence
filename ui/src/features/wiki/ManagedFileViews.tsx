import { useEffect, useRef, useState, type ReactNode } from "react";
import { fmtBytes } from "../../lib/fmt";
import { useTranslate } from "../../lib/locale";
import { onPrivateReadsPaused } from "../../lib/privateSession";
import type { Route } from "../../lib/router";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import ConfirmDialog from "../app-shell/shared/ConfirmDialog";
import ArtifactView, { downloadName, saveBytes, useArtifactBytes } from "../canvas/ArtifactView";
import { ARTIFACT_KINDS, type ArtifactKind } from "../canvas/canvasStore";
import { approve, archive, restore } from "../documents/documentsClient";
import { getManagedFile, listManagedFiles, type WikiManagedFile } from "./managedFiles";
import WikiDocumentHeader from "./WikiDocumentHeader";
import { WikiFileHeaderSkeleton, WikiFileLoadingStage, WikiListSkeleton } from "./WikiLoading";
import WikiReader from "./WikiReader";

export function managedRoute(row: WikiManagedFile): Route {
  return { screen: "wiki", mode: "browse", path: null, query: null, file: row.file.id, version: row.file.version };
}

type ManagedListFilter = { path?: string; archived?: boolean; query?: string; issue?: string; protectedFiles?: boolean };

export function useManagedFiles({ path, archived, query, issue, protectedFiles }: ManagedListFilter, enabled = true) {
  const [rows, setRows] = useState<WikiManagedFile[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setRows(null);
    setError(null);
    if (!enabled) return;
    const controller = new AbortController();
    void listManagedFiles(issue !== undefined
      ? { issue }
      : { ...(protectedFiles ? { scope: "protected" as const } : { path: path ?? "" }), archived, q: query },
    controller.signal)
      .then((files) => { if (!controller.signal.aborted) setRows(files); })
      .catch((e) => { if (!controller.signal.aborted) setError(e instanceof Error ? e.message : String(e)); });
    return () => controller.abort();
  }, [path, archived, query, issue, enabled, protectedFiles]);
  useEffect(() => onPrivateReadsPaused(() => { setRows(null); setError(null); }), []);
  return { rows, error };
}

export function ManagedList({ navHref, empty, ...filter }: ManagedListFilter & { navHref: (route: Route) => string; empty?: ReactNode }) {
  const t = useTranslate();
  const { rows, error } = useManagedFiles(filter);
  const linked = filter.issue !== undefined;
  return <>
    <p className="sr-only" role="status">{!rows && !error ? t("Loading files…") : null}</p>
    {error ? <p role="alert" className="text-fail">{error}</p>
      : !rows ? <ManagedFileListCard linked={linked} protectedFiles={filter.protectedFiles}>
        <div aria-busy="true"><WikiListSkeleton variant="managed" /></div>
      </ManagedFileListCard>
      : rows.length ? <ManagedFileResults rows={rows} linked={linked} protectedFiles={filter.protectedFiles} navHref={navHref} />
      : empty ?? (filter.archived ? <p className="text-secondary text-ink-400">{t("No archived files.")}</p> : null)}
  </>;
}

function ManagedFileListCard({ linked, protectedFiles, children }: { linked: boolean; protectedFiles?: boolean; children: ReactNode }) {
  const t = useTranslate();
  return (
    <section className="card min-w-0 p-3">
      <h2 className="text-cardtitle font-semibold text-ink-100">{t(linked ? "Linked files" : protectedFiles ? "Restricted files" : "Workspace files")}</h2>
      {children}
    </section>
  );
}

export function ManagedFileResults({ rows, linked = false, protectedFiles = false, navHref }: { rows: WikiManagedFile[]; linked?: boolean; protectedFiles?: boolean; navHref: (route: Route) => string }) {
  return (
    <ManagedFileListCard linked={linked} protectedFiles={protectedFiles}>
      <ul className="list-none m-0 p-0">
        {rows.map((row) => (
          <li key={`${row.file.id}:${row.file.version}`} className="wk-managed-record">
            <Link className="text-accent hover:underline" href={navHref(managedRoute(row))}>{row.file.title} · v{row.file.version}</Link>
          </li>
        ))}
      </ul>
    </ManagedFileListCard>
  );
}

type FileAction = "approve" | "archive" | "restore";

const preparingPreview = <WikiFileLoadingStage label="Preparing preview…" embedded />;

function FileContent({ row, readOnly, choose }: { row: WikiManagedFile; readOnly: boolean; choose: (action: FileAction) => void }) {
  const t = useTranslate();
  const { id, version, title } = row.file;
  const kind = (ARTIFACT_KINDS as readonly string[]).includes(row.file.kind) ? row.file.kind as ArtifactKind : null;
  const content = useArtifactBytes("wiki:managed", id, version);
  const ref = useRef<HTMLDivElement>(null);
  const data = content.status === "ready" ? content.data : null;
  const canApprove = !readOnly && row.actions.approve && row.document?.submittedVersion === version;
  const canArchive = !readOnly && row.actions.archive;
  const canRestore = !readOnly && row.actions.restore;
  const download = data && kind ? <Button variant={canApprove ? "secondary" : "primary"} onClick={() => saveBytes(data.bytes, data.mime, downloadName(title, kind, data.mime))}>{t("Download")}</Button> : null;
  const header = (_title?: string, titleId?: string) => <WikiDocumentHeader
    breadcrumb={null}
    title={title}
    titleId={titleId}
    metadata={<>
      {kind !== "md" && <span className="chip bg-ink-800 text-ink-300">{row.file.kind.toUpperCase()}</span>}
      {kind !== "md" && row.file.bytes != null && <p className="wk-meta">{fmtBytes(row.file.bytes)}</p>}
      <p className="wk-meta">{t("Version")} {version}{row.document ? ` · ${t(row.document.stage.replaceAll("_", " "))} · ${row.document.type}` : ""}</p>
    </>}
    primary={canApprove ? <Button variant="primary" disabled={!data} onClick={() => choose("approve")}>{t("Approve")} v{version}</Button> : download}
    secondary={(canArchive || canRestore || (canApprove && download)) ? <>
      {canApprove && download}
      {canArchive && <Button onClick={() => choose("archive")}>{t("Archive")}</Button>}
      {canRestore && <Button onClick={() => choose("restore")}>{t("Restore")}</Button>}
    </> : null}
  />;
  const state = content.status === "loading" ? <WikiFileLoadingStage label="Loading file contents…" />
    : content.status === "failed" ? <p role="alert" className="text-fail">{content.error}</p> : null;
  if (kind === "md") {
    if (data) return <WikiReader text={new TextDecoder("utf-8").decode(data.bytes)} managedTitle={title} header={header} />;
    return <div className="wk-reader">
      {header()}
      <div className="wk-reader-layout">{state}</div>
    </div>;
  }
  return <div className="wk-file-preview">
    {header()}
    {data && (kind ? <div className="card min-w-0 overflow-auto p-3">
      <ArtifactView kind={kind} title={title} data={data} contentRef={ref} pendingPreview={preparingPreview} />
    </div> : <p className="text-ink-500">{t("No inline preview")}</p>)}
    {state}
  </div>;
}

export function ManagedFilePane({ id, version, readOnly, navHref, onChange }: { id: string; version: number; readOnly: boolean; navHref: (route: Route) => string; onChange?: () => void }) {
  const t = useTranslate();
  const [row, setRow] = useState<WikiManagedFile | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [action, setAction] = useState<FileAction | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const pane = useRef<HTMLElement>(null);
  useEffect(() => {
    const controller = new AbortController();
    setRow(null); setError(null);
    void getManagedFile(id, version, controller.signal).then(setRow).catch((e) => { if (!controller.signal.aborted) setError(e instanceof Error ? e.message : String(e)); });
    return () => controller.abort();
  }, [id, version, attempt]);
  useEffect(() => onPrivateReadsPaused(() => { setRow(null); setError(null); setAction(null); }), []);
  const run = async () => {
    if (!action || !row || readOnly || busy) return;
    setBusy(true);
    setActionError(null);
    try {
      const result = action === "approve" ? await approve(id, version) : action === "archive" ? await archive(id) : await restore(id);
      if (!result.ok) {
        setActionError(result.failure.message);
        return;
      }
      setAction(null);
      setAttempt((n) => n + 1);
      onChange?.();
    } catch {
      setActionError(t("Could not confirm the document change. Close and reload the file before retrying."));
    } finally {
      setBusy(false);
    }
  };
  const label = t(action === "archive" ? "Archive" : action === "restore" ? "Restore" : "Approve");
  return (
    <section className="grid min-w-0 gap-4" ref={pane}>
      <Link className="text-accent hover:underline" data-wk-file-return href={navHref({ screen: "wiki", mode: "browse", path: null, query: null })}>← {t("Files")}</Link>
      {error && (
        <p role="alert" className="text-fail">
          {error} <button className="lnk" type="button" onClick={() => {
            pane.current?.querySelector<HTMLAnchorElement>("[data-wk-file-return]")?.focus({ preventScroll: true });
            setAttempt((n) => n + 1);
          }}>{t("Retry")}</button>
        </p>
      )}
      {!row && !error && <div className="wk-file-preview">
        <WikiFileHeaderSkeleton />
        <WikiFileLoadingStage label="Opening…" />
      </div>}
      {row && <FileContent row={row} readOnly={readOnly} choose={(next) => { setActionError(null); setAction(next); }} />}
      {action && row && <ConfirmDialog
        title={t(action === "approve" ? "Approve document?" : action === "archive" ? "Archive document?" : "Restore document?")}
        body={<p>{action === "approve"
          ? t("Approve version {version} of “{title}”? A later version needs its own approval.").replace("{version}", `${version}`).replace("{title}", () => row.file.title)
          : row.file.title}</p>}
        confirmLabel={label}
        confirmVariant={action === "archive" ? "danger" : "primary"}
        pending={busy}
        error={actionError}
        onCancel={() => { if (!busy) setAction(null); }}
        onConfirm={() => void run()}
      />}
    </section>
  );
}
