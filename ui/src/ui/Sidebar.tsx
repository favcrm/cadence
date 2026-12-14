import { useState, type FocusEvent, type MouseEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";
import type { AppNav } from "../features/app-shell/appNav";
import type { Route, Screen } from "../lib/router";
import type { Project } from "../lib/types";
import { Logo } from "./Logo";
import { NavList, ProjectList } from "./NavList";
import { useLocale } from "../lib/locale";

interface Props {
  collapsed: boolean;
  onExpand: () => void;
  screen: Screen;
  /** The href of a main-nav route (scope and drawer carried along). */
  navHref: (route: Route) => string;
  /** The project page on screen, or null when this screen is not one. */
  project: string | null;
  /** Opens that project's page. Never filters the current screen. */
  projectHref: (key: string) => string;
  projects: Project[];
  /** Set when the project list never loaded. */
  projectsError?: string | null;
  /** CAD-313: this browser's operator session — null while unknown. */
  signedIn?: boolean | null;
  /** The signed-in account row; App owns its data. */
  account?: ReactNode;
  /** Non-privileged board actions while no signed-in account row is available. */
  recovery?: ReactNode;
  /** Compact trial progress card placed above the account footer when expanded. */
  trialBanner?: ReactNode;
  /** The account dialog is open: raise the aside over the page's own layers, only then. */
  accountOpen?: boolean;
  /** Nested submenu for the verified active installation, or null
   *  when no installation workspace is on screen. Host-owned App
   *  menu (CAD-784): sections arrive as data with real hrefs — the
   *  sidebar never invents entries from the bare route. */
  appMenu?: AppNav | null;
  warmAppOnIntent?: (installId: string, href: string) => boolean;
  /** Pending To do items, for the Home row's badge. */
  homeCount?: number;
  homeCountPartial?: boolean;
  /** The board does not serve the wiki (see wikiAvailable); do not advertise it there. */
  noWiki?: boolean;
  /** Additional nav screens unsupported on this board (see boardSupports). */
  hiddenScreens?: readonly Screen[];
}

export default function Sidebar({ screen, navHref, project, projectHref, projects, projectsError, signedIn = null, account, recovery, trialBanner, accountOpen = false, appMenu = null, warmAppOnIntent, homeCount = 0, homeCountPartial, noWiki = false, hiddenScreens, collapsed, onExpand }: Props) {
  const { t } = useLocale();
  const [tip, setTip] = useState<{ text: string; top: number; left: number } | null>(null);
  const showTip = (target: EventTarget | null) => {
    if (!collapsed || !(target instanceof Element)) return;
    const link = target.closest<HTMLElement>("[data-rail-label]");
    if (!link) return;
    const rect = link.getBoundingClientRect();
    setTip({ text: link.dataset.railLabel ?? "", top: rect.top + rect.height / 2, left: rect.right + 10 });
  };
  const hideTip = (event: MouseEvent | FocusEvent) => {
    if (!(event.relatedTarget instanceof Element) || !event.relatedTarget.closest("[data-rail-label]")) setTip(null);
  };
  return (
    // Keep `<aside>` unclipped (`min-w-0`, never `overflow-x-hidden`) so the 16rem AccountMenu dialog overflows cleanly past the 208px/64px sidebar border; `.sidebar-scroll` owns horizontal clipping.
    <aside id="desktop-sidebar" data-account-open={accountOpen || undefined} data-sidebar-rail={collapsed || undefined}
      className={`hidden lg:flex sticky top-0 ${accountOpen ? "z-[35]" : ""} h-screen min-w-0 flex-col border-r border-ink-700 bg-ink-875 px-[14px] pt-[16px] pb-1`}
      onMouseOver={(event) => showTip(event.target)} onMouseOut={hideTip}
      onFocus={(event) => showTip(event.target)} onBlur={hideTip}>
      <div className="sidebar-scroll min-h-0 flex-1 overflow-y-auto overflow-x-hidden" onScroll={() => setTip(null)}>
        <div className="sidebar-brand">
          {collapsed ? (
            <button type="button" className="sidebar-logo-button" aria-label={t("Expand sidebar")} aria-expanded="false" aria-controls="desktop-sidebar" onClick={onExpand}>
              <Logo size={25} />
            </button>
          ) : (
            <span className="sidebar-brand-title inline-flex items-center text-ink-100">
              <Logo size={25} />
            </span>
          )}
          <span className="sidebar-brand-text ml-2 text-ink-100 text-[17px] font-semibold tracking-[-.035em]" aria-hidden={collapsed || undefined}>
            cadence<span className="text-ink-400 font-normal"> board</span>
          </span>
        </div>
        <NavList screen={screen} projectOpen={project !== null} navHref={navHref} appMenu={appMenu} warmAppOnIntent={warmAppOnIntent} homeCount={homeCount} homeCountPartial={homeCountPartial} noWiki={noWiki} hiddenScreens={hiddenScreens} rail={collapsed} />
        <div className="sidebar-projects" aria-hidden={collapsed || undefined} inert={collapsed || undefined}>
          <div className="sidebar-projects-in">
            <ProjectList project={project} projectHref={projectHref} projects={projects} projectsError={projectsError} />
          </div>
        </div>
      </div>
      <div data-sidebar-footer className="pt-1 border-t border-ink-700 text-label text-ink-500">
        {signedIn === true ? (
          <>
            {!collapsed && trialBanner}
            {account}
          </>
        ) : (
          <>
            {!collapsed && <div className="px-2 leading-9 truncate">{signedIn === false ? t("not signed in · read only") : "…"}</div>}
            {recovery}
          </>
        )}
      </div>
      {tip && createPortal(<span className="sidebar-tooltip" role="tooltip" style={{ top: tip.top, left: tip.left }}>{tip.text}</span>, document.body)}
    </aside>
  );
}
