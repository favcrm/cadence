import type { ReactNode } from "react";
import { useTranslate } from "../../lib/locale";

export default function WikiDocumentHeader({ breadcrumb, title, titleId, metadata, primary, secondary }: {
  breadcrumb: ReactNode;
  title: string;
  titleId?: string;
  metadata?: ReactNode;
  primary?: ReactNode;
  secondary?: ReactNode;
}) {
  const t = useTranslate();
  return <header className="wk-document-header">
    {breadcrumb}
    <h1 className="wk-document-title" id={titleId}>{title}</h1>
    {metadata && <div className="wk-document-meta">{metadata}</div>}
    {(primary || secondary) && <div className="wk-document-actions">
      {primary}
      {secondary && <details className="wk-document-more"><summary className="btn">{t("More")}</summary><div className="wk-document-menu">{secondary}</div></details>}
    </div>}
  </header>;
}
