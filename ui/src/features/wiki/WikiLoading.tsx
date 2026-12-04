import type { ReactNode } from "react";
import { useTranslate } from "../../lib/locale";
import { IconWiki } from "../../ui/icons";
import "./wiki-loading.css";

export function WikiListSkeleton({ variant }: { variant: "recent" | "workspace" | "managed" }) {
  const compact = variant === "managed";
  return (
    <ul className={compact ? "list-none m-0 p-0" : "wk-home-records"} aria-hidden="true">
      {[0, 1, 2].map((row) => <li key={row} className={compact ? "wk-managed-record" : undefined}>
        {compact ? (
          <div className="wk-managed-record-placeholder wk-loading-motion">
            <span className="wk-loading-fill wk-loading-row-title" />
            <span className="wk-loading-fill wk-loading-row-version" />
          </div>
        ) : (
          <div className="wk-home-record-placeholder wk-loading-motion">
            <span className="wk-home-record-icon wk-loading-fill" />
            <span className="wk-loading-row-label">
              <span className="wk-loading-fill wk-loading-row-title" />
              {variant === "recent" && <span className="wk-loading-fill wk-loading-row-path" />}
            </span>
            <span className={`wk-loading-fill ${variant === "recent" ? "wk-loading-row-date" : "wk-loading-row-badge"}`} />
            <span className="wk-home-record-arrow wk-loading-fill wk-loading-row-arrow" />
          </div>
        )}
      </li>)}
    </ul>
  );
}

export function WikiFileHeaderSkeleton({ breadcrumb }: { breadcrumb?: ReactNode }) {
  return (
    <header className="wk-document-header">
      {breadcrumb}
      <div className="wk-document-title wk-loading-title-track" aria-hidden="true"><span className="wk-loading-fill" /></div>
      <div className="wk-document-meta wk-loading-meta-track" aria-hidden="true"><span className="wk-loading-fill" /></div>
    </header>
  );
}

export function WikiFileLoadingStage({ label, embedded = false }: { label: string; embedded?: boolean }) {
  const t = useTranslate();
  return (
    <div className={embedded ? "wk-file-loading-stage" : "wk-pstage wk-file-loading-stage"}>
      <div aria-busy="true">
        <span className="wk-loading-file-icon wk-loading-motion" aria-hidden="true"><IconWiki size={20} /></span>
      </div>
      <p role="status">{t(label)}</p>
    </div>
  );
}
