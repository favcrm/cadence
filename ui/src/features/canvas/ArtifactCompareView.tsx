import { useMemo, useRef } from "react";
import { useTranslate } from "../../lib/locale";
import ArtifactView, { imageDataUrl, type HtmlView, type Loaded } from "./ArtifactView";
import {
  decodeArtifactText,
  diffArtifactText,
  type ComparableArtifactKind,
  type CompareMode,
  type TextDiffResult,
} from "./artifactCompare";

type BytesState =
  | { status: "loading" }
  | { status: "ready"; data: Loaded }
  | { status: "failed"; error: string };

function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function CompareSummaryBadge({
  kind,
  baseState,
  headState,
}: {
  kind: ComparableArtifactKind;
  baseState: BytesState;
  headState: BytesState;
}) {
  const t = useTranslate();
  const textDelta: TextDiffResult | null = useMemo(() => {
    if ((kind !== "md" && kind !== "csv") || baseState.status !== "ready" || headState.status !== "ready") {
      return null;
    }
    return diffArtifactText(
      decodeArtifactText(baseState.data.bytes),
      decodeArtifactText(headState.data.bytes),
    );
  }, [kind, baseState, headState]);

  if (baseState.status === "loading" || headState.status === "loading") {
    return <span className="cv-compare-badge">{t("Loading…")}</span>;
  }
  if (baseState.status === "failed" || headState.status === "failed") {
    return <span className="cv-compare-badge cv-compare-badge-warn">{t("Unavailable")}</span>;
  }
  if (textDelta) {
    if (textDelta.addedCount === 0 && textDelta.removedCount === 0) {
      return <span className="cv-compare-badge">{t("No changes")}</span>;
    }
    return (
      <span className="cv-compare-badge" data-canvas-compare-delta>
        <span className="cv-delta-add">+{textDelta.addedCount}</span>
        <span className="cv-delta-sep">/</span>
        <span className="cv-delta-del">-{textDelta.removedCount}</span>
      </span>
    );
  }
  const diffBytes = headState.data.bytes.byteLength - baseState.data.bytes.byteLength;
  const sign = diffBytes > 0 ? "+" : "";
  return (
    <span className="cv-compare-badge" data-canvas-compare-delta>
      {diffBytes === 0 ? t("Same size") : `${sign}${formatSize(Math.abs(diffBytes))}`}
    </span>
  );
}

export default function ArtifactCompareView({
  kind,
  title,
  baseVersion,
  headVersion,
  baseState,
  headState,
  mode,
  htmlView,
}: {
  kind: ComparableArtifactKind;
  title: string;
  baseVersion: number;
  headVersion: number;
  baseState: BytesState;
  headState: BytesState;
  mode: CompareMode;
  htmlView: HtmlView;
}) {
  const t = useTranslate();
  const baseRef = useRef<HTMLDivElement | null>(null);
  const headRef = useRef<HTMLDivElement | null>(null);

  const textDiff = useMemo(() => {
    if ((kind !== "md" && kind !== "csv") || baseState.status !== "ready" || headState.status !== "ready") {
      return null;
    }
    return diffArtifactText(
      decodeArtifactText(baseState.data.bytes),
      decodeArtifactText(headState.data.bytes),
    );
  }, [kind, baseState, headState]);

  if (baseState.status === "loading" || headState.status === "loading") {
    return (
      <p className="text-label text-ink-500 p-3" role="status" data-canvas-compare-loading>
        {t("Loading comparison…")}
      </p>
    );
  }
  if (headState.status === "failed") {
    return (
      <p className="text-label text-fail p-3" role="alert">
        {headState.error}
      </p>
    );
  }
  if (baseState.status === "failed") {
    return (
      <p className="text-label text-fail p-3" role="alert">
        {baseState.error}
      </p>
    );
  }

  if (kind === "md" || kind === "csv") {
    if (mode === "split") {
      return (
        <div className="cv-compare-split" data-canvas-split>
          <section className="cv-split-pane" aria-label={`${title} v${baseVersion}`}>
            <header className="cv-split-pane-head">
              <span className="cv-split-tag">v{baseVersion}</span>
              <span className="cv-split-role">{t("Baseline")}</span>
            </header>
            <div className="cv-split-pane-body">
              <ArtifactView kind={kind} title={`${title} v${baseVersion}`} data={baseState.data} contentRef={baseRef} />
            </div>
          </section>
          <section className="cv-split-pane cv-split-pane-headver" aria-label={`${title} v${headVersion}`}>
            <header className="cv-split-pane-head">
              <span className="cv-split-tag cv-split-tag-head">v{headVersion}</span>
              <span className="cv-split-role">{t("In view")}</span>
            </header>
            <div className="cv-split-pane-body">
              <ArtifactView kind={kind} title={`${title} v${headVersion}`} data={headState.data} contentRef={headRef} />
            </div>
          </section>
        </div>
      );
    }

    if (!textDiff || (textDiff.addedCount === 0 && textDiff.removedCount === 0)) {
      return (
        <div className="cv-compare-diff" data-canvas-diff>
          <p className="cv-compare-empty" data-canvas-diff-empty>
            {t("No changes between v{base} and v{head}.")
              .replace("{base}", String(baseVersion))
              .replace("{head}", String(headVersion))}
          </p>
        </div>
      );
    }

    return (
      <div className="cv-compare-diff" data-canvas-diff>
        {textDiff.truncated ? (
          <p className="cv-compare-note">
            {t("Large revision diff condensed to changed sections.")}
          </p>
        ) : null}
        <div className="cv-diff-table" role="region" aria-label={t("Line changes")}>
          {textDiff.entries.map((entry, idx) => {
            if (entry.kind === "fold") {
              return (
                <div key={`fold-${idx}`} className="cv-diff-fold">
                  {t("… {n} unchanged lines …").replace("{n}", String(entry.count))}
                </div>
              );
            }
            const sign = entry.kind === "added" ? "+" : entry.kind === "removed" ? "-" : " ";
            const cls =
              entry.kind === "added"
                ? "cv-diff-row cv-diff-add"
                : entry.kind === "removed"
                  ? "cv-diff-row cv-diff-del"
                  : "cv-diff-row cv-diff-ctx";
            return (
              <div key={`${entry.kind}-${entry.oldLine ?? "x"}-${entry.newLine ?? "x"}-${idx}`} className={cls}>
                <span className="cv-diff-num">{entry.oldLine ?? ""}</span>
                <span className="cv-diff-num">{entry.newLine ?? ""}</span>
                <span className="cv-diff-sign" aria-hidden>{sign}</span>
                <span className="cv-diff-code">{entry.text || " "}</span>
              </div>
            );
          })}
        </div>
      </div>
    );
  }

  if (kind === "html") {
    return (
      <div className="cv-compare-split cv-compare-html" data-canvas-html-split>
        <section className="cv-split-pane" aria-label={`${title} v${baseVersion}`}>
          <header className="cv-split-pane-head">
            <span className="cv-split-tag">v{baseVersion}</span>
            <span className="cv-split-role">{t("Baseline")}</span>
          </header>
          <div className="cv-split-pane-body cv-split-frame-wrap">
            <ArtifactView
              kind="html"
              title={`${title} v${baseVersion}`}
              data={baseState.data}
              contentRef={baseRef}
              htmlView={htmlView}
            />
          </div>
        </section>
        <section className="cv-split-pane cv-split-pane-headver" aria-label={`${title} v${headVersion}`}>
          <header className="cv-split-pane-head">
            <span className="cv-split-tag cv-split-tag-head">v{headVersion}</span>
            <span className="cv-split-role">{t("In view")}</span>
          </header>
          <div className="cv-split-pane-body cv-split-frame-wrap">
            <ArtifactView
              kind="html"
              title={`${title} v${headVersion}`}
              data={headState.data}
              contentRef={headRef}
              htmlView={htmlView}
            />
          </div>
        </section>
      </div>
    );
  }

  return (
    <div className="cv-compare-split cv-compare-images" data-canvas-image-split>
      <figure className="cv-split-pane" aria-label={`${title} v${baseVersion}`}>
        <header className="cv-split-pane-head">
          <span className="cv-split-tag">v{baseVersion}</span>
          <span className="cv-split-role">{formatSize(baseState.data.bytes.byteLength)}</span>
        </header>
        <div className="cv-split-pane-body cv-split-img-wrap">
          <img className="cv-compare-img" src={imageDataUrl(baseState.data)} alt={`${title} v${baseVersion}`} />
        </div>
      </figure>
      <figure className="cv-split-pane cv-split-pane-headver" aria-label={`${title} v${headVersion}`}>
        <header className="cv-split-pane-head">
          <span className="cv-split-tag cv-split-tag-head">v{headVersion}</span>
          <span className="cv-split-role">{formatSize(headState.data.bytes.byteLength)}</span>
        </header>
        <div className="cv-split-pane-body cv-split-img-wrap">
          <img className="cv-compare-img" src={imageDataUrl(headState.data)} alt={`${title} v${headVersion}`} />
        </div>
      </figure>
    </div>
  );
}
