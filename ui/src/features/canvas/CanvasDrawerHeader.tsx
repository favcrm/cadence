import type { ReactNode } from "react";
import { useTranslate } from "../../lib/locale";
import { IconClose } from "../../ui/icons";
import type { HtmlView } from "./ArtifactView";
import { KIND_LABEL } from "./ArtifactCard";
import { HTML_VIEWS } from "./canvasDrawerHelpers";
import { openIssueView, selectVersion, type ArtifactTab } from "./canvasStore";

export interface CanvasDrawerHeaderProps {
  tab: ArtifactTab;
  sheet: boolean;
  expanded: boolean;
  canExpand: boolean;
  changing: boolean;
  updating: string | null;
  showTools: boolean;
  versions: number[];
  comparable: boolean;
  comparing: boolean;
  htmlView: HtmlView;
  htmlViewDisabled: boolean;
  image: boolean;
  composerKey: string | null;
  openTranscriptButton: ReactNode;
  saveAsTemplateButton: ReactNode;
  onExpand: () => void;
  onClose: () => void;
  onPaneClose?: () => void;
  onToggleCompare: () => void;
  onHtmlView: (view: HtmlView) => void;
  onAskToChange: () => void;
  onDownload: () => void;
}

export function CanvasDrawerHeader({
  tab,
  sheet,
  expanded,
  canExpand,
  changing,
  updating,
  showTools,
  versions,
  comparable,
  comparing,
  htmlView,
  htmlViewDisabled,
  image,
  composerKey,
  openTranscriptButton,
  saveAsTemplateButton,
  onExpand,
  onClose,
  onPaneClose,
  onToggleCompare,
  onHtmlView,
  onAskToChange,
  onDownload,
}: CanvasDrawerHeaderProps) {
  const t = useTranslate();
  return (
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
              onClick={onToggleCompare}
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
                  disabled={htmlViewDisabled}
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
            <button type="button" className="btn btn-ghost" disabled={!composerKey || changing} onClick={onAskToChange}>
              {t("Ask to change")}
            </button>
            {saveAsTemplateButton}
            <button type="button" className="btn" disabled={changing} onClick={onDownload}>
              {t("Download")}
            </button>
          </>
        ) : null}
      </span>
      ) : null}
      {sheet && !image ? (
        <span className="cv-tools">
          {openTranscriptButton}
          <button type="button" className="btn btn-ghost" disabled={!composerKey || changing} onClick={onAskToChange}>
            {t("Ask to change")}
          </button>
          {saveAsTemplateButton}
          <button type="button" className="btn" disabled={changing} onClick={onDownload}>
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
  );
}
