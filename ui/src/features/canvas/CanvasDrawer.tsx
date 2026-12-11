import { useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { tabbable } from "tabbable";
import { useTranslate } from "../../lib/locale";
import { onPrivateReadsPaused, privateReadsAllowed } from "../../lib/privateSession";
import { navigate, useHref } from "../../lib/useLocation";
import { IconClose, IconSearch, IconThreads } from "../../ui/icons";
import { AppGlyph } from "../explorer/shared";
import { WriteGate } from "../auth/WriteGate";
import { requestComposerFocus, setComposerRefs } from "../app-shell/chat/composerStore";
import {
  consumeSaveAsTemplateRequest,
  extractHtmlPlaceholders,
  onSaveAsTemplateRequested,
  parameterizeHtmlForTemplate,
  requestCanvasTemplateReview,
  stageCanvasTemplatePrefill,
} from "../templates/canvasTemplateDraft";
import { templatesApi } from "../templates/templatesApi";
import ArtifactView, { downloadName, htmlFrameDocument, saveBytes, useArtifactBytes, type HtmlView } from "./ArtifactView";
import ArtifactCompareView, { CompareSummaryBadge } from "./ArtifactCompareView";
import {
  defaultBaseVersion,
  isComparableArtifactKind,
  isTextCompareKind,
  type ComparableArtifactKind,
  type CompareMode,
} from "./artifactCompare";
import { KIND_LABEL, sizeLabel } from "./ArtifactCard";
import { makeAskRef } from "./askRefs";
import AppViewBody from "./AppViewBody";
import IssueViewBody from "./IssueViewBody";
import ProjectViewBody from "./ProjectViewBody";
import RecordViewBody from "./RecordViewBody";
import IncomingDeliveryBody from "./IncomingDeliveryBody";
import TranscriptViewBody from "./TranscriptViewBody";
import WikiViewBody from "./WikiViewBody";
import { jumpToTranscriptTimestamp, minutesSessionId, syncMinutesMarkers } from "../home/meetingCaptureStore";
import { findWorksApp } from "./worksApp";
import WorkbookPreview from "./workbook/WorkbookPreview";
import { installedAppHref } from "../apps/appViewModel";
import { readInstallationsGuarded, readInstallationsSnapshot, type Installation } from "../workspace-apps/workspaceApps";
import { stageWorksImportFile } from "../workspace-apps/screen/screenFileDownload";
import { attachmentHref } from "../home/AttachmentMedia";
import { AgentSurfaceSnapshot } from "../home/AgentSurface";
import { isCurrentAgentSurface } from "../home/surfaceCanvas";
import BrowserPanel, { BrowserTabLabel } from "./BrowserPanel";
import PdfOverlayDrawer from "./PdfOverlayDrawer";
import { canvasChrome, setCanvasFull, setChatPeek, useCanvasChrome } from "./canvasChrome";
import PaneStage from "./PaneStage";
import ViewHeader from "./ViewHeader";
import { closeBrowserDrawer, focusBrowser, hideBrowser, isBrowserPanelShown, tabVisible, useBrowserTab } from "./browserStore";
import {
  canvasSnapshot,
  clampWidth,
  closeDrawer,
  closePdfOverlay,
  defaultWidthFor,
  closeTab,
  drawerLayout,
  focusTab,
  openIssueView,
  openWikiView,
  readWidth,
  selectVersion,
  transcriptViewId,
  openAppViewEditable,
  useCanvas,
  writeWidth,
  isArtifactTab,
  type ArtifactTab,
  type DrawerLayout,
  type Surface,
  type Working,
} from "./canvasStore";

/** Versions the store keeps per artifact (the daemon prunes older ones). */
const KEPT_VERSIONS = 20;

const FOOT: Record<string, string[]> = {
  html: ["sandboxed frame", "no scripts · no network"],
  md: ["board Markdown renderer", "no raw HTML"],
  pdf: ["inline PDF"],
  image: ["inline image"],
  csv: ["table · first 2,000 rows · 50 columns"],
  docx: ["Word document"],
  xlsx: ["Excel workbook"],
  pptx: ["PowerPoint deck"],
};

const HTML_SOURCE_FOOT = ["source", "read-only"];
const HTML_VIEWS: readonly [HtmlView, string][] = [
  ["rendered", "Rendered"],
  ["source", "HTML"],
];
const FOCUS_MODAL = "dialog:modal, [aria-modal='true']";

function useViewport(): number {
  const [w, setW] = useState(() => window.innerWidth);
  useEffect(() => {
    const on = () => setW(window.innerWidth);
    window.addEventListener("resize", on);
    return () => window.removeEventListener("resize", on);
  }, []);
  return w;
}

/** The stable app workspace box; the assistant lives beyond its right edge. */
function appWorkspaceBounds(): { left: number; right: number; top: number } | null {
  const pane = document.querySelector<HTMLElement>("#app-shell-workspace");
  const bounds = pane?.getBoundingClientRect();
  return bounds && bounds.width > 0 ? { left: bounds.left, right: bounds.right, top: bounds.top } : null;
}

/** The passage the operator selected inside the document, or "". */
function selectedPassage(root: HTMLElement | null): string {
  const sel = window.getSelection();
  if (!root || !sel || sel.isCollapsed || !sel.anchorNode || !root.contains(sel.anchorNode)) return "";
  return sel.toString().trim().slice(0, 1200);
}

function cssEscape(value: string): string {
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") return CSS.escape(value);
  return value.replace(/(["\\])/g, "\\$1");
}

function defaultTemplateSlug(title: string): string {
  const slug = title
    .toLowerCase()
    .replace(/\.[a-z0-9]+$/i, "")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48);
  return slug || "quotation-draft";
}

function focusFallback(fallbackArtifactId?: string | null): void {
  const target = document.querySelector<HTMLElement>("#app-shell-chat-box, [data-composer] textarea")
    ?? (fallbackArtifactId ? document.querySelector<HTMLElement>(`[data-artifact="${cssEscape(fallbackArtifactId)}"]`) : null)
    ?? document.querySelector<HTMLElement>("main button, main a, main input, nav a, button");
  target?.focus();
}

/** A control that takes typed text: Esc leaves it before it leaves anything else. */
function isTextField(el: Element | null): boolean {
  return el instanceof HTMLElement && (el.isContentEditable || el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement || el instanceof HTMLInputElement);
}

function Body({ conversation, tab, composerKey, working, sheet, expanded, canExpand, onExpand, onClose, onPaneClose, htmlView, onHtmlView, hosted, templateReviewEnabled, transcriptIds, onLinkMinutes, onJumpTimestamp, onOpenTranscript }: {
  conversation: string;
  tab: ArtifactTab;
  composerKey: string | null;
  working: Working | null;
  sheet: boolean;
  expanded: boolean;
  canExpand: boolean;
  onExpand: () => void;
  onClose: () => void;
  /** In a pane: the × returns the view to its tab instead of closing the canvas. */
  onPaneClose?: () => void;
  hosted: boolean;
  templateReviewEnabled: boolean;
  htmlView: HtmlView;
  onHtmlView: (view: HtmlView) => void;
  transcriptIds: ReadonlySet<string>;
  onLinkMinutes: (artifactKey: string, sessionId: string) => void;
  onJumpTimestamp: (sessionId: string, offsetMs: number) => void;
  onOpenTranscript?: (sessionId: string) => void;
}) {
  const t = useTranslate();
  const writeGate = useContext(WriteGate);
  const state = useArtifactBytes(conversation, tab.id, tab.selected);
  const contentRef = useRef<HTMLDivElement | null>(null);
  const info = tab.versions[tab.selected];
  // A version whose size is unknown shows none, never another version's.
  const size = info?.bytes;
  const [comparing, setComparing] = useState(false);
  const [baseVersion, setBaseVersion] = useState<number | null>(null);
  const [compareMode, setCompareMode] = useState<CompareMode>(() =>
    isTextCompareKind(tab.kind) ? "changes" : "split",
  );
  const [saveOpen, setSaveOpen] = useState(false);
  const [tplForm, setTplForm] = useState({ name: "", kind: "quotation" as "quotation" | "invoice", currency: "HKD", taxBps: "0", discountBps: "0", customerLiteral: "", confirmed: false });
  const [tplBusy, setTplBusy] = useState(false);
  const [tplError, setTplError] = useState<string | null>(null);
  const [tplSaved, setTplSaved] = useState<{ name: string; version: number; sha256: string; html: string; specJson: string; sampleHtml?: string } | null>(null);
  const saveLifecycle = useRef(0);
  const patchForm = (patch: Partial<typeof tplForm>) => setTplForm((f) => ({ ...f, ...patch }));
  const isOffice = tab.kind === "docx" || tab.kind === "xlsx" || tab.kind === "pptx";
  const [worksApp, setWorksApp] = useState<Installation | null>(() =>
    hosted && isOffice && writeGate === null ? findWorksApp(readInstallationsSnapshot()) : null,
  );

  const minutes = useMemo(() => {
    if (tab.kind !== "md" || state.status !== "ready") return null;
    const text = new TextDecoder("utf-8").decode(state.data.bytes);
    const sessionId = minutesSessionId(text);
    return sessionId === null ? null : { text, sessionId };
  }, [tab.kind, state]);
  const artifactKey = minutesArtifactKey(conversation, tab);
  useEffect(() => {
    if (!minutes) return;
    onLinkMinutes(artifactKey, minutes.sessionId);
    if (transcriptIds.has(minutes.sessionId)) syncMinutesMarkers(minutes.sessionId, minutes.text);
  }, [artifactKey, minutes, onLinkMinutes, transcriptIds]);
  const openTranscriptButton =
    minutes && transcriptIds.has(minutes.sessionId) && onOpenTranscript ? (
      <button
        type="button"
        className="btn btn-ghost"
        data-art-open-transcript
        onClick={() => onOpenTranscript(minutes.sessionId)}
      >
        {t("Open Transcript")}
      </button>
    ) : null;
  const jumpTimestamp = useMemo(() => {
    if (!minutes || !transcriptIds.has(minutes.sessionId)) return undefined;
    return (offsetMs: number) => onJumpTimestamp(minutes.sessionId, offsetMs);
  }, [minutes, transcriptIds, onJumpTimestamp]);

  useEffect(() => {
    if (!hosted || !isOffice || writeGate !== null) {
      setWorksApp(null);
      return;
    }
    const cached = findWorksApp(readInstallationsSnapshot());
    if (cached) { setWorksApp(cached); return; }
    const controller = new AbortController();
    readInstallationsGuarded(controller.signal)
      .then((rows) => { if (!controller.signal.aborted) setWorksApp(findWorksApp(rows)); })
      .catch(() => {});
    return () => controller.abort();
  }, [hosted, isOffice, writeGate]);

  const openInWorks = hosted && worksApp && isOffice && state.status === "ready"
    ? () => {
        const baseHref = installedAppHref(worksApp.name);
        if (!baseHref) return;
        const officeKind = tab.kind as "docx" | "xlsx" | "pptx";
        const section = officeKind === "xlsx" ? "sheets" : officeKind === "pptx" ? "decks" : "docs";
        const sectionQuery = worksApp.navigation?.section_query || "works";
        stageWorksImportFile({
          installId: worksApp.install_id,
          fileName: downloadName(tab.title, officeKind, state.data.mime),
          mimeType: state.data.mime,
          bytes: state.data.bytes,
        });
        openAppViewEditable({
          installId: worksApp.install_id,
          tag: "works",
          contextId: "default",
          appLabel: worksApp.title || "Works",
          title: tab.title,
          route: {
            section,
            view: "list",
            record_id: null,
            segment_id: null,
          },
          href: `${baseHref}?install=${encodeURIComponent(worksApp.install_id)}&ctx=default&${encodeURIComponent(sectionQuery)}=${section}`,
        });
      }
    : undefined;

  useEffect(() => {
    const reset = () => { saveLifecycle.current += 1; setSaveOpen(false); setTplBusy(false); setTplError(null); setTplSaved(null); };
    // Body is keyed by artifact version. Reset on revocation, not on effect
    // replay: replay would clear a Save as Template request just consumed.
    const unsubscribe = onPrivateReadsPaused(reset);
    return () => {
      saveLifecycle.current += 1;
      unsubscribe();
    };
  }, []);

  useEffect(() => {
    if (tab.kind !== "html") return;
    const maybeOpen = () => {
      if (!consumeSaveAsTemplateRequest(tab.id)) return;
      setTplError(null);
      setTplSaved(null);
      setTplForm((f) => ({ ...f, name: f.name.trim() ? f.name : defaultTemplateSlug(tab.title) }));
      setSaveOpen(true);
    };
    maybeOpen();
    return onSaveAsTemplateRequested(maybeOpen);
  }, [tab.id, tab.title, tab.kind]);

  const htmlSourceText = tab.kind === "html" && state.status === "ready" ? new TextDecoder().decode(state.data.bytes) : "";
  const detectedPlaceholders = tab.kind === "html" && saveOpen && htmlSourceText ? extractHtmlPlaceholders(htmlSourceText) : null;

  const submitSaveTemplate = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!privateReadsAllowed() || !htmlSourceText || writeGate !== null) return;
    const cleanName = tplForm.name.trim().toLowerCase();
    if (!cleanName) return setTplError(t("Template name is required."));
    const taxRateBps = Number.parseInt(tplForm.taxBps.trim() || "0", 10);
    const discountBps = Number.parseInt(tplForm.discountBps.trim() || "0", 10);
    if (!Number.isFinite(taxRateBps) || taxRateBps < 0 || !Number.isFinite(discountBps) || discountBps < 0) {
      return setTplError(t("Tax and discount bps must be non-negative integers."));
    }
    const prepared = parameterizeHtmlForTemplate(htmlSourceText, { customerLiteral: tplForm.customerLiteral });
    const spec = {
      kind: tplForm.kind,
      fields: prepared.scalars.map((key) => ({ key, label: key, kind: "text", required: true })),
      fixed_text: {},
      calculation: { confirmed: tplForm.confirmed, currency: tplForm.currency.trim() || "HKD", tax_rate_bps: taxRateBps, discount_bps: discountBps },
    };
    const token = saveLifecycle.current;
    setTplBusy(true);
    setTplError(null);
    try {
      const created = await templatesApi.createHtml(cleanName, prepared.html, spec);
      if (token !== saveLifecycle.current || !privateReadsAllowed()) return;
      let sampleHtml: string | undefined;
      if (!hosted) {
        try {
          const s = await templatesApi.sample(created.template.name, created.template.version, "html");
          if (token !== saveLifecycle.current || !privateReadsAllowed()) return;
          sampleHtml = s.html ?? (s.html_base64 ? new TextDecoder().decode(Uint8Array.from(atob(s.html_base64), (c) => c.charCodeAt(0))) : undefined);
        } catch {}
      }
      setTplSaved({ name: created.template.name, version: created.template.version, sha256: created.template.content_sha256, html: prepared.html, specJson: JSON.stringify(spec, null, 2), sampleHtml });
    } catch (cause) {
      if (token === saveLifecycle.current && privateReadsAllowed()) setTplError(cause instanceof Error ? cause.message : t("Couldn’t save template."));
    } finally {
      if (token === saveLifecycle.current) setTplBusy(false);
    }
  };
  // "updating v1 → v2" only while this turn has asked to add a version to
  // this artifact and it has not landed; once it has, "updated to v2".
  // A put still waiting for its result wins, so a second put of the same
  // artifact in one turn shows its own chip.
  const putThisTurn = !!working && tab.turn !== null && tab.turn === working.turn;
  // Only a put waiting on this artifact touches it: any other running turn
  // leaves this document finished, downloadable and open to a change request.
  const changing = !!working && working.updating.includes(tab.id);
  const updating = !working
    ? null
    : working.updating.includes(tab.id)
      ? `${t("updating")} v${tab.latest} → v${tab.latest + 1}`
      : putThisTurn && tab.latest > 1
        ? `${t("updated to")} v${tab.latest}`
        : null;

  const download = () => {
    if (state.status !== "ready") return;
    saveBytes(state.data.bytes, state.data.mime, downloadName(tab.title, tab.kind, state.data.mime));
  };

  // Ask to change: a reference chip in the composer, never a send. On a phone
  // the sheet closes so the composer shows.
  const first = Math.max(1, tab.latest - KEPT_VERSIONS + 1);
  const versions: number[] = [];
  for (let v = first; v <= tab.latest; v++) versions.push(v);

  const comparable = versions.length > 1 && isComparableArtifactKind(tab.kind);
  const effectiveBase = comparable
    ? baseVersion !== null && versions.includes(baseVersion) && baseVersion !== tab.selected
      ? baseVersion
      : defaultBaseVersion(versions, tab.selected)
    : null;
  const baseState = useArtifactBytes(
    conversation,
    tab.id,
    effectiveBase ?? tab.selected,
    comparing && comparable && effectiveBase !== null,
  );

  useEffect(() => {
    setComparing(false);
    setBaseVersion(null);
    setCompareMode(isTextCompareKind(tab.kind) ? "changes" : "split");
  }, [tab.id, tab.kind]);

  useEffect(() => {
    if (!comparable && comparing) setComparing(false);
  }, [comparable, comparing]);

  const askToChange = () => {
    if (!composerKey) return;
    const passage = selectedPassage(contentRef.current);
    const compareFallback =
      !passage && comparing && effectiveBase !== null
        ? `Comparing v${effectiveBase} → v${tab.selected}`
        : passage;
    setComposerRefs(composerKey, [makeAskRef({ artifact: tab.id, version: tab.selected, title: tab.title, passage: compareFallback })]);
    requestComposerFocus(composerKey);
    if (sheet) onClose();
  };
  // An image is asked about in the chat and downloaded from its own overlay,
  // so its header keeps no Ask to change or Download, its footer no hash, and
  // its version picker only a choice between versions.
  const image = tab.kind === "image";
  const showTools = !image || versions.length > 1;
  const saveAsTemplateButton = tab.kind === "html" && state.status === "ready" ? (
    <button
      type="button"
      className="btn btn-ghost"
      disabled={changing || writeGate !== null}
      onClick={() => {
        setTplForm((f) => ({ ...f, name: f.name.trim() ? f.name : defaultTemplateSlug(tab.title) }));
        setSaveOpen((open) => !open);
      }}
    >
      {t("Save as Template")}
    </button>
  ) : null;
  return (
    <>
      <header className="cv-head">
        {sheet ? (
          <button type="button" className="cv-iconbtn cv-back" onClick={onClose} aria-label={t("Back to chat")}>
            <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
              <path d="m15 18-6-6 6-6" />
            </svg>
          </button>
        ) : null}
        <span className="arttype">{KIND_LABEL[tab.kind] ?? "FILE"}</span>
        {tab.sourceIssue ? (
          <button
            type="button"
            className="cv-art-back"
            data-artifact-back-issue={tab.sourceIssue.issue}
            onClick={() =>
              openIssueView({
                issue: tab.sourceIssue!.issue,
                project: tab.sourceIssue!.project ?? null,
                title: tab.sourceIssue!.title,
              })
            }
          >
            ← {tab.sourceIssue.issue}
          </button>
        ) : null}
        <span className="cv-title">
          <b>{tab.title}</b>
          <span>
            <span className={`artbadge ${changing ? "" : "ok"}`} role="status">{changing ? t("drafting") : t("ready")}</span>
            {updating ? <span className="artbadge">{updating}</span> : null}
            {tab.kind} · v{tab.selected}
          </span>
        </span>
        {!sheet ? (
          <>
            <button
              type="button"
              className="cv-iconbtn"
              onClick={onExpand}
              disabled={!canExpand}
              aria-pressed={expanded}
              aria-label={t("Expand canvas")}
              title={t("Expand canvas")}
            >
              <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
                {expanded ? <path d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5" /> : <path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5" />}
              </svg>
            </button>
            <button type="button" className="cv-iconbtn" onClick={onPaneClose ?? onClose} aria-label={t(onPaneClose ? "Close pane" : "Close canvas")} title={onPaneClose ? t("Close pane — the view stays in the tabs") : undefined}>
              <IconClose size={12} />
            </button>
          </>
        ) : null}
        {showTools ? (
        <span className="cv-tools">
          <span className="cv-pick">
            <span className="vers" role="group" aria-label={t("Version")}>
              {versions.map((v) => (
                <button key={v} type="button" aria-pressed={v === tab.selected} onClick={() => selectVersion(tab.id, v)}>
                  v{v}
                </button>
              ))}
            </span>
            {comparable ? (
              <button
                type="button"
                className="btn btn-ghost cv-compare-toggle"
                data-canvas-compare-toggle
                aria-pressed={comparing}
                onClick={() => setComparing((prev) => !prev)}
              >
                {t("Compare")}
              </button>
            ) : null}
            {tab.kind === "html" ? (
              <span className="vers cv-view" role="group" aria-label={t("View")}>
                {HTML_VIEWS.map(([view, label]) => (
                  <button
                    key={view}
                    type="button"
                    aria-pressed={view === htmlView}
                    disabled={state.status !== "ready"}
                    onClick={() => onHtmlView(view)}
                  >
                    {t(label)}
                  </button>
                ))}
              </span>
            ) : null}
          </span>
          {!sheet && !image ? (
            <>
              {openTranscriptButton}
              <button type="button" className="btn btn-ghost" disabled={!composerKey || changing} onClick={askToChange}>
                {t("Ask to change")}
              </button>
              {saveAsTemplateButton}
              <button type="button" className="btn" disabled={changing} onClick={download}>
                {t("Download")}
              </button>
            </>
          ) : null}
        </span>
        ) : null}
        {sheet && !image ? (
          <span className="cv-tools">
            {openTranscriptButton}
            <button type="button" className="btn btn-ghost" disabled={!composerKey || changing} onClick={askToChange}>
              {t("Ask to change")}
            </button>
            {saveAsTemplateButton}
            <button type="button" className="btn" disabled={changing} onClick={download}>
              {t("Download")}
            </button>
          </span>
        ) : null}
        {changing ? (
          <div className="cv-bar" aria-hidden data-canvas-working>
            <i className="cv-bar-run" />
          </div>
        ) : null}
      </header>
      {comparing && comparable && effectiveBase !== null ? (
        <div className="cv-compare-strip" data-canvas-compare-strip>
          <div className="cv-compare-versions">
            <label className="cv-compare-field">
              <span className="cv-compare-lbl">{t("Baseline")}</span>
              <select
                className="cv-compare-select"
                aria-label={t("Baseline version")}
                value={String(effectiveBase)}
                onChange={(e) => setBaseVersion(Number(e.target.value))}
              >
                {versions
                  .filter((v) => v !== tab.selected)
                  .map((v) => (
                    <option key={v} value={String(v)}>
                      v{v}
                    </option>
                  ))}
              </select>
            </label>
            <span className="cv-compare-arrow" aria-hidden>→</span>
            <span className="cv-compare-headver">v{tab.selected}</span>
            <CompareSummaryBadge
              kind={tab.kind as ComparableArtifactKind}
              baseState={baseState}
              headState={state}
            />
          </div>
          <div className="cv-compare-actions">
            {isTextCompareKind(tab.kind) ? (
              <span className="vers cv-view" role="group" aria-label={t("Compare view")}>
                <button
                  type="button"
                  aria-pressed={compareMode === "changes"}
                  onClick={() => setCompareMode("changes")}
                >
                  {t("Changes")}
                </button>
                <button
                  type="button"
                  aria-pressed={compareMode === "split"}
                  onClick={() => setCompareMode("split")}
                >
                  {t("Split")}
                </button>
              </span>
            ) : null}
            <button
              type="button"
              className="btn btn-ghost cv-compare-exit"
              onClick={() => setComparing(false)}
            >
              {t("Done")}
            </button>
          </div>
        </div>
      ) : null}
      {saveOpen && tab.kind === "html" && state.status === "ready" ? (
        <form noValidate className="p-3 border-b border-ink-800 bg-ink-950/60 grid gap-2 text-label min-w-0 overflow-x-hidden" onSubmit={submitSaveTemplate} data-save-as-template>
          <div className="flex items-center justify-between gap-2 min-w-0">
            <strong>{t("Save as Template")}</strong>
            <button type="button" className="btn btn-ghost" onClick={() => setSaveOpen(false)}>{t("Cancel")}</button>
          </div>
          {detectedPlaceholders && (detectedPlaceholders.scalars.length > 0 || detectedPlaceholders.itemFields.length > 0) ? (
            <div className="flex flex-wrap gap-1 min-w-0">
              {detectedPlaceholders.scalars.map((k) => <code key={`s-${k}`} className="artbadge">{`{{ ${k} }}`}</code>)}
              {detectedPlaceholders.itemFields.map((k) => <code key={`i-${k}`} className="artbadge">{`{{ item.${k} }}`}</code>)}
            </div>
          ) : <p className="text-micro text-ink-400 m-0" data-auto-param-note>{t("No {{ field }} placeholders found — a {{ customer }} slot will be added automatically when saved.")}</p>}
          <div className={`grid gap-2 min-w-0 ${sheet ? "grid-cols-1" : "grid-cols-2"}`}>
            {([["Name", "name", "quotation-acme"], ["Currency", "currency", "HKD"]] as const).map(([lbl, key, ph]) => (
              <label key={key} className="grid gap-1 min-w-0"><span>{t(lbl)}</span><input className="min-w-0 w-full" value={tplForm[key]} onChange={(e) => patchForm({ [key]: e.target.value })} placeholder={ph} /></label>
            ))}
            <label className="grid gap-1 min-w-0"><span>{t("Kind")}</span><select className="min-w-0 w-full" value={tplForm.kind} onChange={(e) => patchForm({ kind: e.target.value as "quotation" | "invoice" })}><option value="quotation">{t("Quotation")}</option><option value="invoice">{t("Invoice")}</option></select></label>
            <div className="grid grid-cols-2 gap-1 min-w-0">
              {([["Tax bps", "taxBps"], ["Discount bps", "discountBps"]] as const).map(([lbl, key]) => (
                <label key={key} className="grid gap-1 min-w-0"><span>{t(lbl)}</span><input className="min-w-0 w-full" value={tplForm[key]} onChange={(e) => patchForm({ [key]: e.target.value })} /></label>
              ))}
            </div>
          </div>
          <label className="grid gap-1 min-w-0"><span>{t("Replace customer text (optional)")}</span><input className="min-w-0 w-full" value={tplForm.customerLiteral} onChange={(e) => patchForm({ customerLiteral: e.target.value })} placeholder="Northwind Ltd" /></label>
          <label className="flex items-center gap-2 min-w-0"><input type="checkbox" checked={tplForm.confirmed} onChange={(e) => patchForm({ confirmed: e.target.checked })} /><span>{t("I confirm the calculation rules above")}</span></label>
          {tplError && <p role="alert" className="text-fail break-words">{tplError}</p>}
          {tplSaved && (
            <div className="grid gap-2 min-w-0">
              <p role="status" className="artbadge ok break-all">{t("Saved")} {tplSaved.name} v{tplSaved.version} ({t("draft")}) · sha256:{tplSaved.sha256}</p>
              {tplSaved.sampleHtml && (
                <div className="grid gap-1 min-w-0" data-canvas-sample-preview>
                  <p className="text-micro text-ink-300 m-0">{t("SAMPLE: placeholder values only. This is not a document to send.")}</p>
                  <iframe className="w-full h-44 rounded border border-ink-800 bg-white" sandbox="" referrerPolicy="no-referrer" srcDoc={htmlFrameDocument(tplSaved.sampleHtml)} title={`SAMPLE HTML of ${tplSaved.name} v${tplSaved.version}`} />
                </div>
              )}
              <div className="flex justify-end">{templateReviewEnabled ? (
                <button type="button" className="btn btn-ghost" onClick={(event) => {
                  requestCanvasTemplateReview({ name: tplSaved.name, version: tplSaved.version, digest: tplSaved.sha256 }, event.currentTarget);
                  if (window.location.pathname !== "/") navigate("/");
                }}>{t("Review template")}</button>
              ) : !hosted ? (
                <button type="button" className="btn btn-ghost" data-open-in-templates onClick={() => { stageCanvasTemplatePrefill({ name: tplSaved.name, html: tplSaved.html, specJson: tplSaved.specJson }); onClose(); navigate("/settings/templates"); }}>{t("Open in Templates")}</button>
              ) : null}</div>
            </div>
          )}
          <div className="flex justify-end gap-2"><button type="submit" className="btn" disabled={tplBusy || writeGate !== null || !tplForm.name.trim() || !tplForm.confirmed}>{tplBusy ? t("Saving…") : t("Save draft v1")}</button></div>
        </form>
      ) : null}
      <div className="cv-body" data-canvas-body>
        {comparing && comparable && effectiveBase !== null ? (
          <ArtifactCompareView
            kind={tab.kind as ComparableArtifactKind}
            title={tab.title}
            baseVersion={effectiveBase}
            headVersion={tab.selected}
            baseState={baseState}
            headState={state}
            mode={isTextCompareKind(tab.kind) ? compareMode : "split"}
            htmlView={htmlView}
          />
        ) : state.status === "loading" ? (
          <p className="text-label text-ink-500 p-3">{t("Loading…")}</p>
        ) : state.status === "failed" ? (
          <p className="text-label text-fail p-3" role="alert">{state.error}</p>
        ) : state.status === "ready" ? (
          <ArtifactView
            kind={tab.kind}
            title={tab.title}
            data={state.data}
            contentRef={contentRef}
            htmlView={htmlView}
            aspect={tab.aspect}
            onOpenInWorks={openInWorks}
            onJumpTimestamp={jumpTimestamp}
            minutesSessionId={minutes?.sessionId}
          />
        ) : null}
      </div>
      {image ? null : (
      <footer className="cv-foot">
        <span>
          v{tab.selected}{size === undefined ? "" : ` · ${sizeLabel(size)}`}
          {info?.digest ? ` · sha256:${info.digest.slice(0, 6)}…${info.digest.slice(-3)}` : ""}
        </span>
        {(tab.kind === "html" && htmlView === "source" ? HTML_SOURCE_FOOT : (FOOT[tab.kind] ?? [])).map((f) => (
          <span key={f}>{t(f)}</span>
        ))}
      </footer>
      )}
    </>
  );
}

function minutesArtifactKey(conversation: string, tab: ArtifactTab): string {
  return JSON.stringify([conversation, tab.id, tab.selected]);
}

/**
 * The agent canvas (CAD-1726): one non-modal drawer docked to the right,
 * mounted once at the shell. push / cover / sheet by the room the chat keeps
 * (see `drawerLayout`); resizable by pointer and arrow keys; Esc closes; no
 * scrim, no focus trap.
 */
export default function CanvasDrawer({
  hosted = false,
  templateReviewEnabled = false,
  milestonesEnabled = true,
  wikiEnabled = false,
  hidden = false,
}: {
  hosted?: boolean;
  templateReviewEnabled?: boolean;
  milestonesEnabled?: boolean;
  wikiEnabled?: boolean;
  hidden?: boolean;
}) {
  const t = useTranslate();
  const canvas = useCanvas();
  const browser = useBrowserTab();
  const viewport = useViewport();
  // Only inspected Markdown versions with explicit session metadata are linked.
  const [minutesLinks, setMinutesLinks] = useState<Record<string, string>>({});
  useEffect(() => onPrivateReadsPaused(() => setMinutesLinks({})), []);
  const linkMinutes = useCallback((artifactKey: string, sessionId: string) => {
    setMinutesLinks((links) => links[artifactKey] === sessionId ? links : { ...links, [artifactKey]: sessionId });
  }, []);
  const transcriptIds = useMemo(() => {
    const ids = new Set<string>();
    for (const item of canvas.tabs) if (item.transcript) ids.add(item.transcript.sessionId);
    return ids;
  }, [canvas.tabs]);
  // The width the operator dragged to wins; until then each kind has its own.
  const [dragWidth, setDragWidth] = useState(readWidth);
  const [expanded, setExpanded] = useState(false);
  const [canExpand, setCanExpand] = useState(false);
  // CAD-2690: the tab bar's right end, where an app view docks its actions.
  const [tabActions, setTabActions] = useState<HTMLElement | null>(null);
  const chrome = useCanvasChrome();
  const railRef = useRef<HTMLButtonElement | null>(null);
  const pathname = useHref().split("?")[0];
  // Per artifact, held here because Body remounts when the version changes.
  const [htmlViews, setHtmlViews] = useState<Record<string, HtmlView>>({});
  // The session tab (browserStore.ts) is not an artifact: it can open the drawer
  // on its own and shares the strip, but canvasStore never models it.
  const hasBrowser = tabVisible(browser);
  const conversation = canvas.conversation ?? browser.conversation;
  const open = !hidden && conversation !== null && ((canvas.open && canvas.tabs.length > 0) || (browser.open && hasBrowser));
  const tab = canvas.tabs.find((x) => x.id === canvas.active) ?? canvas.tabs[0] ?? null;
  const showBrowser = isBrowserPanelShown(canvas, browser);
  const rootRef = useRef<HTMLElement | null>(null);
  const lastArtifactIdRef = useRef<string | null>(tab?.id ?? null);
  lastArtifactIdRef.current = tab?.id ?? lastArtifactIdRef.current;
  // Where focus goes when a control inside the drawer goes away (a closed or
  // hidden tab, or the drawer itself): the next tab, else the drawer; if the
  // drawer is gone, the composer (or the triggering artifact card). Only if
  // focus was in the drawer or nowhere: a person who is somewhere else keeps it.
  const handFocusOn = useCallback(() => {
    const at = document.activeElement;
    const mine = at === document.body || !!rootRef.current?.contains(at);
    const fallbackId = lastArtifactIdRef.current;
    const agentSurface = !showBrowser ? tab?.agentSurface : undefined;
    requestAnimationFrame(() => {
      if (!mine) return;
      const current = document.activeElement;
      if (current !== at && current !== document.body && !rootRef.current?.contains(current)) return;
      const root = rootRef.current;
      if (!root) {
        if (agentSurface?.trigger.isConnected && isCurrentAgentSurface(agentSurface.view, canvasSnapshot().conversation)) {
          agentSurface.trigger.focus({ preventScroll: true });
          return;
        }
        if (canvas.composerKey !== null) {
          requestComposerFocus(canvas.composerKey);
          return;
        }
        focusFallback(fallbackId);
        return;
      }
      (root.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]') ?? root).focus();
    });
  }, [canvas.composerKey, showBrowser, tab]);
  const handleJumpTranscriptTimestamp = useCallback((sessionId: string, offsetMs: number) => {
    handFocusOn();
    focusTab(transcriptViewId(sessionId));
    jumpToTranscriptTimestamp(sessionId, offsetMs);
  }, [handFocusOn]);
  const closeAll = useCallback(() => {
    handFocusOn();
    closeDrawer();
    closeBrowserDrawer();
  }, [handFocusOn]);
  const baseWant = dragWidth !== null ? clampWidth(dragWidth, viewport) : defaultWidthFor(showBrowser ? "html" : (tab?.kind ?? "md"), viewport);
  const pageLayout = drawerLayout(viewport, baseWant, canvas.surface, null, expanded);
  const [layout, setLayout] = useState<DrawerLayout>({ mode: "push", width: baseWant });
  const sheet = layout.mode === "sheet";
  const agentSnapshot = !showBrowser && tab?.agentSurface !== undefined;
  // A closed drawer still remembers its last measured mode.
  const agentSheet = open && agentSnapshot && sheet && pageLayout.mode === "sheet";
  const [canvasTop, setCanvasTop] = useState(0);
  const [, measureWorkspace] = useState(0);

  // A chat toggle changes the available workspace without remounting it.
  useLayoutEffect(() => {
    if (!open || canvas.surface !== "app") return;
    const workspace = document.querySelector("#app-shell-workspace");
    if (!workspace) return;
    const observer = new ResizeObserver(() => measureWorkspace((value) => value + 1));
    observer.observe(workspace);
    return () => observer.disconnect();
  }, [open, canvas.surface]);

  // Measure after layout; cover mode leaves both underlying panes unchanged.
  useLayoutEffect(() => {
    if (!open) return;
    const surface: Surface = canvas.surface;
    const workspace = surface === "app" ? appWorkspaceBounds() : null;
    const next = workspace === null ? pageLayout : drawerLayout(viewport, baseWant, surface, workspace, expanded);
    const active = document.activeElement;
    if (agentSnapshot && sheet && next.mode !== "sheet" && !expanded &&
        active?.matches(".cv-back") && rootRef.current?.contains(active)) {
      rootRef.current.focus({ preventScroll: true });
    }
    setLayout((cur) => (cur.mode === next.mode && cur.width === next.width && cur.right === next.right && cur.full === next.full ? cur : next));
    setCanvasTop(surface === "app" && next.mode === "cover" && !next.full && workspace !== null ? Math.max(0, workspace.top) : 0);
    const widest = drawerLayout(viewport, baseWant, surface, workspace, true);
    setCanExpand(expanded || widest.width > next.width);
  });

  // The page makes room (push) or steps aside through these two attributes.
  useLayoutEffect(() => {
    const root = document.documentElement;
    if (!open) {
      root.removeAttribute("data-canvas");
      root.style.removeProperty("--canvas-w");
      return;
    }
    root.setAttribute("data-canvas", layout.mode);
    root.style.setProperty("--canvas-w", `${layout.width}px`);
    return () => {
      root.removeAttribute("data-canvas");
      root.style.removeProperty("--canvas-w");
    };
  }, [open, layout.mode, layout.width]);

  // The phone snapshot covers Home. Keep the transcript laid out but take it
  // out of the focus order while the reader is in the sheet.
  useLayoutEffect(() => {
    const root = rootRef.current;
    if (!agentSheet || !root) return;
    const main = document.querySelector<HTMLElement>("[data-canvas-main]");
    let restoreMain = false;
    const activate = () => {
      if (!root.contains(document.activeElement)) {
        (root.querySelector<HTMLElement>(".cv-back") ?? root).focus({ preventScroll: true });
      }
      if (main && !main.inert) {
        main.inert = true;
        restoreMain = true;
      }
    };
    const release = () => { if (main && restoreMain) main.inert = false; };
    // Let an already-active modal finish, including its native focus return,
    // before taking the chat out of the focus order.
    const overlay = document.activeElement?.closest(FOCUS_MODAL);
    if (!overlay || root.contains(overlay)) {
      activate();
      return release;
    }
    let frame: number | undefined;
    const resume = () => {
      if (overlay.isConnected && overlay.matches(FOCUS_MODAL)) return;
      observer.disconnect();
      overlay.removeEventListener("close", resume);
      frame = requestAnimationFrame(activate);
    };
    const observer = new MutationObserver(resume);
    observer.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ["open", "aria-modal"] });
    overlay.addEventListener("close", resume);
    return () => {
      observer.disconnect();
      overlay.removeEventListener("close", resume);
      if (frame !== undefined) cancelAnimationFrame(frame);
      release();
    };
  }, [agentSheet]);

  // The board makes room for a full-width canvas: its sidebar folds, the chat steps out of sight.
  const full = open && layout.full === true;
  useEffect(() => {
    setCanvasFull(full);
    return () => setCanvasFull(false);
  }, [full]);
  useLayoutEffect(() => {
    const root = document.documentElement;
    if (full) root.setAttribute("data-canvas-full", "");
    if (full && chrome.peek) root.setAttribute("data-canvas-peek", "");
    return () => {
      root.removeAttribute("data-canvas-full");
      root.removeAttribute("data-canvas-peek");
    };
  }, [full, chrome.peek]);
  useEffect(() => {
    if (chrome.peek && canvas.composerKey !== null) requestComposerFocus(canvas.composerKey);
  }, [chrome.peek, canvas.composerKey]);
  // The peek is a drawer over the canvas: leaving the chat for the canvas (a click or the frame taking focus) shuts it.
  useEffect(() => {
    if (!chrome.peek) return;
    const away = (e: PointerEvent) => {
      const target = e.target as Element | null;
      if (target?.closest(".home-workspace, .cv-rail")) return;
      setChatPeek(false);
    };
    const leave = () => setChatPeek(false);
    document.addEventListener("pointerdown", away, true);
    window.addEventListener("blur", leave);
    return () => {
      document.removeEventListener("pointerdown", away, true);
      window.removeEventListener("blur", leave);
    };
  }, [chrome.peek]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || (e.key !== "Escape" && e.key !== "Tab")) return;
      const root = rootRef.current;
      const active = document.activeElement;
      const focusedModal = agentSheet ? active?.closest(FOCUS_MODAL) : null;
      if (focusedModal && !root?.contains(focusedModal)) return;
      if (e.key === "Tab") {
        if (!agentSheet) return;
        if (!root || (active !== document.body && !root.contains(active))) return;
        const controls = tabbable(root);
        const index = controls.findIndex((control) => control === active);
        if (index < 0 || (e.shiftKey ? index === 0 : index === controls.length - 1)) {
          e.preventDefault();
          ((e.shiftKey ? controls.at(-1) : controls[0]) ?? root).focus({ preventScroll: true });
        }
        return;
      }
      if (canvas.pdfOverlay) return;
      // The picker also handles Escape on window when it has lost focus.
      if (document.querySelector("[data-composer-picker-open]")) return;
      if (!expanded || agentSheet) {
        closeAll();
        return;
      }
      // Expanded: Esc leaves a focused field, then shuts the chat peek, then restores the split.
      if (isTextField(document.activeElement)) {
        (document.activeElement as HTMLElement).blur();
        e.preventDefault();
      } else if (canvasChrome().peek) setChatPeek(false);
      else setExpanded(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, expanded, agentSheet, closeAll, canvas.pdfOverlay]);

  useEffect(() => {
    if (!open) setExpanded(false);
  }, [open]);
  // Moving to another page puts the board back as it was.
  useEffect(() => setExpanded(false), [pathname]);
  // Attachment bytes belong to the chat page, including while another page loads.
  useLayoutEffect(() => {
    for (const tab of canvasSnapshot().tabs) if (tab.workbook) closeTab(tab.id);
  }, [pathname]);

  // The active tab stays in view, clear of the Browser tab pinned at the
  // strip's right edge (CAD-2682): when it changes, and whenever the strip
  // resizes (viewport, layout switch, first paint).
  useEffect(() => {
    const strip = rootRef.current?.querySelector<HTMLElement>(".cv-tabs");
    if (!strip) return;
    const reveal = () => {
      const tab = strip.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')?.closest<HTMLElement>(".cv-tab");
      if (!tab) return;
      tab.scrollIntoView({ block: "nearest", inline: "nearest" });
      const pinned = strip.querySelector<HTMLElement>('.cv-tab[data-kind="session"]');
      if (!pinned || pinned === tab) return;
      const hidden = tab.getBoundingClientRect().right - pinned.getBoundingClientRect().left;
      if (hidden > 0) strip.scrollLeft += hidden;
    };
    reveal();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(reveal);
    observer.observe(strip);
    return () => observer.disconnect();
  }, [canvas.active, canvas.tabs.length, showBrowser, open]);

  const commit = useCallback((px: number) => {
    const next = clampWidth(px, window.innerWidth);
    setDragWidth(next);
    writeWidth(next);
  }, []);

  const drag = useRef<{ x: number; w: number } | null>(null);
  const onPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    drag.current = { x: e.clientX, w: layout.width };
    e.currentTarget.setPointerCapture(e.pointerId);
  };
  const onPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!drag.current) return;
    setDragWidth(clampWidth(drag.current.w + (drag.current.x - e.clientX), window.innerWidth));
  };
  const onPointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!drag.current) return;
    drag.current = null;
    e.currentTarget.releasePointerCapture(e.pointerId);
    writeWidth(layout.width);
  };
  const onResizeKey = (e: React.KeyboardEvent<HTMLDivElement>) => {
    const step = e.shiftKey ? 96 : 24;
    if (e.key === "ArrowLeft") commit(layout.width + step);
    else if (e.key === "ArrowRight") commit(layout.width - step);
    else return;
    e.preventDefault();
  };
  const onTabListKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    const target = e.target as HTMLElement | null;
    if (target?.getAttribute("role") !== "tab") return;
    const tabs = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="tab"]'));
    const idx = tabs.indexOf(target as HTMLButtonElement);
    if (idx < 0 || tabs.length < 2) return;
    let nextIdx = -1;
    if (e.key === "ArrowRight") nextIdx = (idx + 1) % tabs.length;
    else if (e.key === "ArrowLeft") nextIdx = (idx - 1 + tabs.length) % tabs.length;
    else if (e.key === "Home") nextIdx = 0;
    else if (e.key === "End") nextIdx = tabs.length - 1;
    if (nextIdx < 0) return;
    e.preventDefault();
    const next = tabs[nextIdx];
    next.click();
    next.focus();
  };

  if (!open || (!tab && !showBrowser) || conversation === null) return null;

  const working = canvas.working;
  const tabbed = canvas.tabs.length + (hasBrowser ? 1 : 0) > 1;
  const toggleChat = () => {
    setChatPeek(!chrome.peek);
    if (chrome.peek) railRef.current?.focus();
  };
  return (
    <aside
      ref={rootRef}
      className="canvas-drawer"
      data-canvas-drawer
      data-mode={layout.mode}
      data-surface={canvas.surface}
      role={agentSheet ? "dialog" : undefined}
      aria-modal={agentSheet || undefined}
      aria-label={t("Canvas")}
      tabIndex={-1}
      data-full={layout.full || undefined}
      style={sheet ? undefined : { width: layout.width, right: layout.right ?? 0, top: canvasTop }}
    >
      {!sheet && !expanded ? (
        <div
          className="cv-grip"
          role="separator"
          aria-orientation="vertical"
          aria-label={t("Resize canvas")}
          aria-valuemin={360}
          aria-valuemax={Math.max(360, Math.floor(viewport * 0.6))}
          aria-valuenow={layout.width}
          tabIndex={0}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={onPointerUp}
          onPointerCancel={onPointerUp}
          onKeyDown={onResizeKey}
        />
      ) : null}
      {layout.full ? (
        <div className="cv-rail" data-chat-rail>
          <button ref={railRef} type="button" className="cv-iconbtn cv-rail-chat" aria-label={t("Assistant chat")} title={t("Assistant chat")} aria-expanded={chrome.peek} onClick={toggleChat}>
            <IconThreads size={16} />
            {chrome.unread ? <span className="cv-dot" role="status" aria-label={t("New reply waiting")} /> : null}
          </button>
        </div>
      ) : null}
      <div className="cv-main">
      {tabbed ? (
        <div className="cv-tabrow">
        {(sheet && (showBrowser || tab?.app || tab?.transcript || tab?.agentSurface)) || (expanded && !showBrowser && (tab?.app || tab?.agentSurface)) ? (
          <button type="button" className="cv-iconbtn cv-back" data-expanded={expanded || undefined} onClick={() => {
            if (sheet) closeAll();
            else {
              setExpanded(false);
              rootRef.current?.querySelector<HTMLElement>(".cv-tabactions .cv-fold button")?.focus();
            }
          }} aria-label={t("Back to chat")}>
            <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden><path d="m15 18-6-6 6-6" /></svg>
            {expanded && !sheet ? <><span>{t("Back to chat")}</span><kbd>Esc</kbd></> : null}
          </button>
        ) : null}
        <div className="cv-tabs" role="tablist" aria-label={t("Artifacts")} onKeyDown={onTabListKeyDown}>
          {canvas.tabs.map((x) => {
            const on = !showBrowser && tab !== null && x.id === tab.id;
            return (
              <span
                key={x.id}
                className="cv-tab"
                data-active={on || undefined}
              >
                <button type="button" role="tab" aria-selected={on} className="cv-tab-label" onClick={() => focusTab(x.id)}>
                  {x.app ? (
                    <span className="cv-mark"><AppGlyph name={x.app.appLabel ?? x.app.tag} size="xs" /></span>
                  ) : x.transcript ? (
                    <span className="cv-tab-kind num">REC</span>
                  ) : x.project ? (
                    <span className="cv-tab-kind num">PRJ</span>
                  ) : x.issue ? (
                    <span className="cv-tab-kind num">ISS</span>
                  ) : x.wiki ? (
                    <span className="cv-tab-kind num">
                      {x.wiki.mode === "search" ? "FIND" : x.wiki.mode === "folder" ? "DIR" : "WIKI"}
                    </span>
                  ) : null}
                  <span className="cv-tab-title">{x.title}</span>
                </button>
                <button type="button" className="cv-tab-close" aria-label={`${t("Close")} ${x.title}`} onClick={() => {
                    handFocusOn();
                    closeTab(x.id);
                  }}>
                  <IconClose size={10} />
                </button>
              </span>
            );
          })}
          {hasBrowser ? (
            <span className="cv-tab" data-kind="session" data-active={showBrowser || undefined}>
              <button type="button" role="tab" id="bz-tab" aria-selected={showBrowser} aria-controls="bz-panel" className="cv-tab-label" onClick={focusBrowser}>
                <BrowserTabLabel />
              </button>
              <button
                type="button"
                className="cv-tab-close"
                aria-label={t("Hide Browser tab. The session keeps running.")}
                title={t("Hide Browser tab. The session keeps running.")}
                onClick={() => {
                  handFocusOn();
                  hideBrowser();
                }}
              >
                <IconClose size={10} />
              </button>
            </span>
          ) : null}
          {wikiEnabled ? (
            <button
              type="button"
              className="cv-iconbtn cv-wiki-tabadd"
              aria-label={t("Search Wiki in canvas")}
              title={t("Search Wiki in canvas")}
              onClick={() => openWikiView({ mode: "search", query: "" })}
            >
              <IconSearch size={12} />
            </button>
          ) : null}
        </div>
        <div className="cv-tabactions" ref={setTabActions} />
        </div>
      ) : null}
      {tab ? (
        // Kept mounted while the Browser tab is in front, so an artifact's
        // scroll position and frame survive the switch.
        <PaneStage
          tabs={canvas.tabs}
          active={tab.id}
          hidden={showBrowser}
          renderBody={(x) => {
            const minutes = x.transcript ? canvas.tabs.find((candidate) =>
              candidate.kind === "md" && isArtifactTab(candidate) &&
              minutesLinks[minutesArtifactKey(canvas.conversation ?? conversation, candidate)] === x.transcript?.sessionId) : undefined;
            const paneClose = undefined;
            return isArtifactTab(x) ? (
              <Body
                key={minutesArtifactKey(canvas.conversation ?? conversation, x)}
                conversation={canvas.conversation ?? conversation}
                tab={x}
                composerKey={canvas.composerKey}
                working={working}
                sheet={sheet}
                expanded={expanded}
                canExpand={canExpand}
                onExpand={() => setExpanded((v) => !v)}
                onClose={closeAll}
                onPaneClose={paneClose}
                hosted={hosted}
                templateReviewEnabled={templateReviewEnabled}
                htmlView={htmlViews[x.id] ?? "rendered"}
                onHtmlView={(view) => setHtmlViews((views) => ({ ...views, [x.id]: view }))}
                onJumpTimestamp={handleJumpTranscriptTimestamp}
                onOpenTranscript={(sessionId) => {
                  handFocusOn();
                  focusTab(transcriptViewId(sessionId));
                }}
                transcriptIds={transcriptIds}
                onLinkMinutes={linkMinutes}
              />
            ) : x.agentSurface && isCurrentAgentSurface(x.agentSurface.view, canvas.conversation) ? (
              <>
                <ViewHeader
                  mark={null}
                  back={sheet ? { onBack: closeAll, expanded: false } : expanded ? { onBack: () => setExpanded(false), expanded: true } : null}
                  title={x.title}
                  appName={t("Canvas")}
                  options=""
                  note={null}
                  open={null}
                  expand={sheet ? null : { expanded, enabled: canExpand, onToggle: () => setExpanded((v) => !v) }}
                  onClose={closeAll}
                  tabRow={tabbed ? (showBrowser ? null : tabActions) : undefined}
                />
                <div className="cv-body cv-agent-surface" data-canvas-body>
                  <AgentSurfaceSnapshot key={x.id} view={x.agentSurface.view} onOpenIssue={(id) => openIssueView({ issue: id })} />
                </div>
              </>
            ) : x.transcript ? (
              <TranscriptViewBody
                key={x.id}
                onOpenMinutes={minutes ? () => { handFocusOn(); focusTab(minutes.id); } : undefined}
                tabRow={tabbed ? (showBrowser ? null : tabActions) : undefined}
                view={x.transcript}
                composerKey={canvas.composerKey}
                sheet={sheet}
                expanded={expanded}
                canExpand={canExpand}
                onExpand={() => setExpanded((v) => !v)}
                onClose={closeAll}
                onPaneClose={paneClose}
              />
            ) : x.app ? (
              <AppViewBody
                key={x.id}
                tab={x}
                app={x.app}
                sheet={sheet}
                tabbed={tabbed}
                tabRow={showBrowser ? null : tabActions}
                expanded={expanded}
                canExpand={canExpand}
                onExpand={() => setExpanded((v) => !v)}
                onClose={closeAll}
                onPaneClose={paneClose}
              />
            ) : x.workbook && hosted && !showBrowser && x.workbook.conversation === canvas.conversation ? (
              <>
                <header className="cv-head">
                  {sheet ? (
                    <button type="button" className="cv-iconbtn cv-back" onClick={closeAll} aria-label={t("Back to chat")}>
                      <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
                        <path d="m15 18-6-6 6-6" />
                      </svg>
                    </button>
                  ) : null}
                  <span className="arttype">XLSX</span>
                  <span className="cv-title">
                    <b title={x.title}>{x.title}</b>
                    <span className="cv-appview-sub">{t("read-only")}</span>
                  </span>
                  {!sheet ? (
                    <>
                      <button type="button" className="cv-iconbtn" onClick={() => setExpanded((v) => !v)} disabled={!canExpand} aria-pressed={expanded} aria-label={t("Expand canvas")} title={t("Expand canvas")}>
                        <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
                          {expanded ? <path d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5" /> : <path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5" />}
                        </svg>
                      </button>
                      <button type="button" className="cv-iconbtn" onClick={paneClose ?? closeAll} aria-label={t(paneClose ? "Close pane" : "Close canvas")} title={paneClose ? t("Close pane — the view stays in the tabs") : undefined}>
                        <IconClose size={12} />
                      </button>
                    </>
                  ) : null}
                </header>
                <div className="cv-body" data-canvas-body data-workbook-preview>
                  <WorkbookPreview key={x.id} href={attachmentHref(x.workbook.id, x.workbook.conversation)} title={x.title} />
                </div>
              </>
            ) : x.project ? (
              <ProjectViewBody
                key={x.id}
                tabId={x.id}
                view={x.project}
                composerKey={canvas.composerKey}
                sheet={sheet}
                expanded={expanded}
                canExpand={canExpand}
                onExpand={() => setExpanded((v) => !v)}
                onClose={closeAll}
                onPaneClose={paneClose}
                milestonesEnabled={milestonesEnabled}
              />
            ) : x.issue ? (
              <IssueViewBody
                key={x.id}
                tabId={x.id}
                view={x.issue}
                composerKey={canvas.composerKey}
                sheet={sheet}
                expanded={expanded}
                canExpand={canExpand}
                onExpand={() => setExpanded((v) => !v)}
                onClose={closeAll}
                onPaneClose={paneClose}
              />
            ) : x.wiki ? (
              <WikiViewBody
                key={x.id}
                tabId={x.id}
                view={x.wiki}
                composerKey={canvas.composerKey}
                sheet={sheet}
                expanded={expanded}
                canExpand={canExpand}
                onExpand={() => setExpanded((v) => !v)}
                onClose={closeAll}
                onPaneClose={paneClose}
              />
            ) : x.record ? (
              <RecordViewBody
                key={x.id}
                tab={x}
                view={x.record}
                composerKey={canvas.composerKey}
                sheet={sheet}
                expanded={expanded}
                canExpand={canExpand}
                onExpand={() => setExpanded((v) => !v)}
                onClose={closeAll}
                onPaneClose={paneClose}
              />
            ) : x.incomingDelivery ? (
              <IncomingDeliveryBody key={x.id} view={x.incomingDelivery} sheet={sheet} expanded={expanded} canExpand={canExpand} onExpand={() => setExpanded((v) => !v)} onClose={closeAll} onPaneClose={paneClose} />
            ) : null;
          }}
        />
      ) : null}
      {hasBrowser ? (
        <BrowserPanel
          key={browser.conversation}
          conversation={browser.conversation ?? conversation}
          active={showBrowser}
          sheet={sheet}
          expanded={expanded}
          canExpand={canExpand}
          onExpand={() => setExpanded((x) => !x)}
          onClose={closeAll}
          tabRow={tabbed ? (showBrowser ? tabActions : null) : undefined}
        />
      ) : null}
      {canvas.pdfOverlay ? (
        <PdfOverlayDrawer
          title={canvas.pdfOverlay.title}
          bytes={canvas.pdfOverlay.bytes}
          mime={canvas.pdfOverlay.mime}
          fileName={canvas.pdfOverlay.fileName}
          loading={canvas.pdfOverlay.loading}
          error={canvas.pdfOverlay.error}
          onClose={closePdfOverlay}
          scope="canvas"
        />
      ) : null}
      </div>
    </aside>
  );
}
