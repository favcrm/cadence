import { useEffect, useRef, useState } from "react";
import { useTranslate } from "../../lib/locale";
import { IconMore } from "../../ui/icons";
import DrawerShell from "../app-shell/shared/DrawerShell";
import { sizeLabel } from "./ArtifactCard";
import { openPdfInTab, saveBytes } from "./ArtifactView";
import PdfDocumentView from "./PdfDocumentView";

/** Full-height board-scrim PDF overlay drawer used both over Canvas views and full-page app screens. */
export default function PdfOverlayDrawer({
  title,
  bytes,
  mime = "application/pdf",
  fileName,
  loading = false,
  error = null,
  onClose,
  scope = "canvas",
}: {
  title: string;
  bytes: ArrayBuffer | null;
  mime?: string;
  fileName?: string;
  loading?: boolean;
  error?: string | null;
  onClose: () => void;
  scope?: "canvas" | "screen";
}) {
  const t = useTranslate();
  const [fullWidth, setFullWidth] = useState(false);
  const [pageCount, setPageCount] = useState(0);
  const [menuOpen, setMenuOpen] = useState(false);
  const menuWrapRef = useRef<HTMLDivElement | null>(null);
  const menuBtnRef = useRef<HTMLButtonElement | null>(null);
  const previousFocusRef = useRef<HTMLElement | null>(
    typeof document !== "undefined" && document.activeElement instanceof HTMLElement ? document.activeElement : null,
  );

  useEffect(() => {
    const prev = previousFocusRef.current;
    return () => {
      if (prev && prev.isConnected) {
        prev.focus({ preventScroll: true });
      }
    };
  }, []);

  useEffect(() => {
    setPageCount(0);
  }, [bytes]);

  useEffect(() => {
    if (!bytes) setMenuOpen(false);
  }, [bytes]);

  useEffect(() => {
    if (!menuOpen) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (target && menuWrapRef.current?.contains(target)) return;
      setMenuOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopImmediatePropagation();
      setMenuOpen(false);
      menuBtnRef.current?.focus({ preventScroll: true });
    };
    document.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown, true);
    };
  }, [menuOpen]);

  const displayName = fileName?.trim() || title;
  const downloadTargetName = displayName.toLowerCase().endsWith(".pdf") ? displayName : `${displayName}.pdf`;
  const widthLabel = t(fullWidth ? "Default width" : "Full width");

  const subtitleText = loading
    ? t("Loading PDF preview…")
    : error
      ? "PDF"
      : bytes && pageCount > 0
        ? `${sizeLabel(bytes.byteLength)} · ${pageCount} ${t("Pages")}`
        : bytes
          ? `PDF · ${sizeLabel(bytes.byteLength)}`
          : "PDF";

  const headerActions = (
    <>
      {bytes ? (
        <button
          type="button"
          className="btn btn-primary btn-sm cv-pdf-dl-btn"
          aria-label={t("Download")}
          title={t("Download")}
          onClick={() => saveBytes(bytes, mime, downloadTargetName)}
        >
          <svg
            viewBox="0 0 24 24"
            width="14"
            height="14"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.8"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="M12 4v11m0 0-4-4m4 4 4-4M5 19h14" />
          </svg>
          <span className="cv-pdf-dl-label">{t("Download")}</span>
        </button>
      ) : null}
      <button
        type="button"
        className="btn btn-sm btn-ghost btn-icon cv-pdf-width-btn"
        aria-pressed={fullWidth}
        aria-label={widthLabel}
        title={widthLabel}
        onClick={() => setFullWidth((v) => !v)}
      >
        <svg
          viewBox="0 0 24 24"
          width="14"
          height="14"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.8"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          {fullWidth ? (
            <path d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5" />
          ) : (
            <path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5" />
          )}
        </svg>
      </button>
      {bytes ? (
        <div className="cv-pdf-menu-wrap" ref={menuWrapRef}>
          <button
            ref={menuBtnRef}
            type="button"
            className="btn btn-sm btn-ghost btn-icon cv-pdf-more-btn"
            aria-label={t("More actions")}
            title={t("More actions")}
            aria-haspopup="menu"
            aria-expanded={menuOpen}
            onClick={() => setMenuOpen((v) => !v)}
          >
            <IconMore size={15} />
          </button>
          {menuOpen ? (
            <div className="s-drawer-pop crm-drawer-pop cv-pdf-menu-pop" role="menu" aria-label={t("More actions")}>
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  setMenuOpen(false);
                  openPdfInTab(bytes);
                }}
              >
                {t("Open in new tab")}
              </button>
            </div>
          ) : null}
        </div>
      ) : null}
    </>
  );

  return (
    <DrawerShell
      kind="pdf-preview"
      label={displayName}
      scrim="board"
      portal
      modal
      trapFocus
      size="lg"
      className="cv-pdf-drawer-shell"
      scrimClassName="cv-pdf-scrim"
      closeLabel={t("Close")}
      dataAttributes={{
        "data-pdf-overlay": "",
        "data-scope": scope,
        "data-full": fullWidth ? "true" : undefined,
      }}
      avatar={<span className="arttype cv-pdf-badge">PDF</span>}
      title={<span title={displayName}>{displayName}</span>}
      subtitle={<span className="num">{subtitleText}</span>}
      headerActions={headerActions}
      onClose={onClose}
    >
      {loading ? (
        <div className="cv-pdf-state">
          <p className="text-label text-ink-400" role="status">{t("Loading PDF preview…")}</p>
        </div>
      ) : error ? (
        <div className="cv-pdf-state">
          <p className="text-label text-fail" role="alert">{error}</p>
        </div>
      ) : bytes ? (
        <PdfDocumentView
          title={displayName}
          bytes={bytes}
          onOpenTab={() => openPdfInTab(bytes)}
          onDownload={() => saveBytes(bytes, mime, downloadTargetName)}
          compact
          toolbarPlacement="floating"
          onPageCount={setPageCount}
        />
      ) : null}
    </DrawerShell>
  );
}
