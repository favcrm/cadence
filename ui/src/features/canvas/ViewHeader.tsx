import { useCallback, useId, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useTranslate } from "../../lib/locale";
import { navigate } from "../../lib/useLocation";
import type { DeclaredViewCardIcon } from "../workspace-apps/workspaceApps";
import RowMenu, { type RowMenuItem } from "../../ui/RowMenu";
import { IconClose } from "../../ui/icons";
import { ViewCardIcon } from "./ViewCardIcon";

export interface ViewHeaderProps {
  mark: ReactNode;
  back: { onBack: () => void; expanded: boolean } | null;
  title: string | null;
  appName: string;
  options: string;
  note: string | null;
  open: { label: string; href: string; onOpen: () => void } | null;
  expand: { expanded: boolean; enabled: boolean; onToggle: () => void } | null;
  pane?: { onMoveToTab: () => void } | null;
  editing?: boolean;
  edit?: { active: boolean; label: string; onToggle: () => void } | null;
  primaryAction?: { label: string; icon?: DeclaredViewCardIcon; onClick: () => void } | null;
  onClose: () => void;
  tabRow?: HTMLElement | null;
}

export default function ViewHeader({ mark, back, title, appName, options, note, open, expand, pane = null, editing = false, edit = null, primaryAction = null, onClose, tabRow }: ViewHeaderProps) {
  const t = useTranslate();
  const overflow = useRef<HTMLSpanElement | null>(null);
  const restoreOverflowFocus = useRef(false);
  // A newly visible tab can move the menu into a portal. Capture focus before
  // React removes the old trigger, and leave it alone if the user moved on.
  const attachOverflow = useCallback((node: HTMLSpanElement | null) => {
    if (node === null && overflow.current?.contains(document.activeElement)) restoreOverflowFocus.current = true;
    overflow.current = node;
    if (node !== null && restoreOverflowFocus.current) {
      restoreOverflowFocus.current = false;
      if (document.activeElement === document.body) node.querySelector("button")?.focus();
    }
  }, []);
  const tip = useId();
  const docked = tabRow !== undefined && pane === null;
  const visiblePrimary = !editing ? primaryAction : null;
  const visibleEdit = !editing && !visiblePrimary ? edit : null;
  const folded: RowMenuItem[] = [];
  if (pane) folded.push({ key: "tab", label: t("Move to tab"), onSelect: pane.onMoveToTab });
  if (edit && !visibleEdit) folded.push({ key: "edit", label: edit.label, onSelect: edit.onToggle });
  if (open) folded.push({ key: "open", label: open.label, hint: editing ? undefined : (note ?? undefined), onSelect: () => { open.onOpen(); navigate(open.href); } });
  if (expand?.enabled) folded.push({ key: "expand", label: t(expand.expanded ? "Collapse canvas" : "Expand canvas"), onSelect: expand.onToggle });
  const actions = <>
    <span className="cv-meta" data-view-options title={[appName, options].filter(Boolean).join(" · ")}>
      {editing ? <span className="cv-editing" data-canvas-editing>{t("Editing")}</span> : note === null ? null : <span className="cv-ro" tabIndex={0} aria-describedby={tip} data-read-only>{t("Read-only")}<span id={tip} className="cv-tip" role="tooltip">{note}</span></span>}
    </span>
    {visiblePrimary ? (
      <button type="button" className="btn btn-primary cv-head-action" data-canvas-card-action onClick={visiblePrimary.onClick}>
        {visiblePrimary.icon ? <ViewCardIcon icon={visiblePrimary.icon} size={13} /> : null}
        <span>{visiblePrimary.label}</span>
      </button>
    ) : visibleEdit ? (
      <button type="button" className="btn btn-ghost cv-edit-btn" data-canvas-edit-toggle onClick={visibleEdit.onToggle}>
        {visibleEdit.label}
      </button>
    ) : null}
    {folded.length ? <span ref={attachOverflow} className="cv-fold"><RowMenu label={t("More actions")} items={folded} /></span> : null}
    {back && !back.expanded ? null : <button type="button" className="cv-iconbtn" onClick={onClose} aria-label={t("Close canvas")}><IconClose size={12} /></button>}
  </>;
  if (docked) return tabRow ? createPortal(actions, tabRow) : null;
  return <header className="cv-head cv-vhead" data-view-header>
    <div className="cv-vrow">
      {back ? <button type="button" className="cv-iconbtn cv-back" data-expanded={back.expanded || undefined} onClick={() => {
        back.onBack();
        if (back.expanded) requestAnimationFrame(() => overflow.current?.querySelector("button")?.focus());
      }} aria-label={t("Back to chat")}>
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden><path d="m15 18-6-6 6-6" /></svg>
        {back.expanded ? <><span>{t("Back to chat")}</span><kbd>Esc</kbd></> : null}
      </button> : null}
      {back?.expanded ? null : mark}
      {title === null ? null : <b className="cv-vtitle" title={title}>{title}</b>}
      <span className="cv-gap" />
      {actions}
    </div>
  </header>;
}
