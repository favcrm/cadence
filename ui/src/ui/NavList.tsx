import { Fragment, useId, useState, type ReactNode } from "react";
import type { AppNav, AppNavEntry } from "../features/app-shell/appNav";
import { updateSidebarPrefs, useSidebarPrefs } from "../features/app-shell/sidebarPrefs";
import { ProjectPinMark } from "../features/projects/ProjectPin";
import { projectDisplayName } from "../features/projects/projectCreate";
import { prefetchAppScope, prefetchWorkspaceApp } from "../features/workspace-apps/workspaceApps";
import { navMatches } from "../features/issues/model";
import { navItems, type Route, type Screen } from "../lib/router";
import type { Project } from "../lib/types";
import Link from "./Link";
import { IconAgents, IconApps, IconCaret, IconDocuments, IconHome, IconMyWork, IconOutbox, IconProjects, IconSettings, IconWiki, IconThreads } from "./icons";
import { AppGlyph } from "../features/explorer/shared";
import { useLocale } from "../lib/locale";
import { useAssistantUnread } from "../features/app-shell/chat/assistantUnread";
import { useWhatsAppUnread } from "../features/app-shell/whatsappUnread";
import { useChannelsUnread } from "../features/threads/channelsUnread";

const prefetchApp = (app: Pick<AppNavEntry, "installId" | "kind">) => {
  if (app.kind === "social-content") prefetchWorkspaceApp(app.installId);
  else prefetchAppScope(app.installId);
};

const NAV_ICONS: Record<string, ReactNode> = {
  home: <IconHome size={16} />,
  myWork: <IconMyWork size={16} />,
  projects: <IconProjects size={16} />,
  wiki: <IconWiki size={16} />,
  documents: <IconDocuments size={16} />,
  apps: <IconApps size={16} />,
  agents: <IconAgents size={16} />,
  threads: <IconThreads size={16} />,
  outbox: <IconOutbox size={16} />,
  settings: <IconSettings size={16} />,
};

/** A folding region (CAD-1692): animates its height through
 *  `grid-template-rows`, and is `inert` while folded so its links leave
 *  the tab order and the accessibility tree. */
function Fold({ id, open, children }: { id: string; open: boolean; children: ReactNode }) {
  return (
    <div id={id} className="navfold" data-open={open ? "" : undefined} aria-hidden={!open} inert={!open}>
      <div className="navfold-in">{children}</div>
    </div>
  );
}

/** The chevron button beside a nav row; the row's link keeps navigating. */
function Disclosure({ open, controls, label, hidden = false, onToggle }: { open: boolean; controls: string; label: string; hidden?: boolean; onToggle: () => void }) {
  return (
    <button
      type="button"
      className="navdisc"
      aria-expanded={open}
      aria-controls={controls}
      aria-label={label}
      aria-hidden={hidden || undefined}
      tabIndex={hidden ? -1 : undefined}
      title={label}
      onClick={onToggle}
    >
      <IconCaret size={12} />
    </button>
  );
}

interface NavListProps {
  screen: Screen;
  /** A project shortcut, not the directory, is the current page. */
  projectOpen?: boolean;
  /** The href of a main-nav route (scope and drawer carried along). */
  navHref: (route: Route) => string;
  /** Host-owned installed-apps menu (CAD-784, CAD-1116), or null before it is known. */
  appMenu?: AppNav | null;
  warmAppOnIntent?: (installId: string, href: string) => boolean;
  /** Landmark name; the phone menu is "Workspace". */
  label?: string;
  /** The phone menu closes itself when a link is followed. */
  onNavigate?: () => void;
  /** Pending To do items for the Home row's badge (CAD-1216); hidden at 0 or unknown. */
  homeCount?: number;
  homeCountPartial?: boolean;
  /** The board does not serve the wiki (see wikiAvailable); do not advertise it there. */
  noWiki?: boolean;
  /** Additional nav screens unsupported on this board (see boardSupports). */
  hiddenScreens?: readonly Screen[];
  /** Desktop rail hides nested rows without changing their stored fold state. */
  rail?: boolean;
}

/** The one nav row list: the desktop sidebar and the phone menu both
 *  render it, so there is a single row style. */
export function NavList({ screen, projectOpen = false, navHref, appMenu = null, warmAppOnIntent, label = "Primary", onNavigate, homeCount = 0, homeCountPartial = false, noWiki = false, hiddenScreens, rail = false }: NavListProps) {
  const { t } = useLocale();
  const items = navItems(noWiki, hiddenScreens);
  const prefs = useSidebarPrefs();
  const foldId = useId();
  // CAD-1700: a quiet dot where an assistant reply waits unseen.
  const assistantUnread = useAssistantUnread();
  const whatsappUnread = useWhatsAppUnread();
  const channelsUnread = useChannelsUnread();
  const apps = appMenu?.apps ?? [];
  const warm = (app: AppNavEntry, href: string) => {
    if (!warmAppOnIntent?.(app.installId, href)) prefetchApp(app);
  };
  const currentApp = apps.find((a) => a.current) ?? null;
  const totalWaUnread = apps.reduce((sum, app) => {
    const entry = whatsappUnread.get(app.installId);
    return sum + (entry?.available ? entry.totalUnread : 0);
  }, 0);
  const homeBadge = homeCount > 0 ? `${homeCount}${homeCountPartial ? "+" : ""}` : null;
  return (
    <nav className="grid gap-[2px]" aria-label={t(label)}>
      {items.map((item) => {
        const here = navMatches(screen, item.screen) && !(item.screen === "projects" && projectOpen && !rail);
        const railLabel = item.screen === "home"
          ? [t(item.label), homeBadge !== null ? `${homeBadge} ${t("waiting for you")}` : "", assistantUnread.has("home") ? t("New assistant reply") : ""].filter(Boolean).join(" · ")
          : item.screen === "threads"
            ? [t(item.label), channelsUnread > 0 ? `${channelsUnread} ${t("Unread channel messages")}` : ""].filter(Boolean).join(" · ")
            : t(item.label);
        if (item.screen !== "apps" || apps.length === 0) {
          return (
            <Fragment key={item.screen}>
              <Link
                href={navHref(item.route)}
                onClick={onNavigate}
                className="navlink"
                data-rail-label={railLabel}
                aria-label={rail ? railLabel : undefined}
                aria-current={here ? "page" : undefined}
              >
                {NAV_ICONS[item.screen]}
                <span className="navlabel">{t(item.label)}</span>
                {item.screen === "home" && homeBadge !== null && (
                  <span className="navbadge num" title={`${homeBadge} ${t("waiting for you")}`}>
                    {homeBadge}
                  </span>
                )}
                {item.screen === "home" && assistantUnread.has("home") && (
                  <span className="navdot" role="img" aria-label={t("New assistant reply")} />
                )}
                {item.screen === "threads" && channelsUnread > 0 && (
                  <span
                    className="navbadge navbadge-accent num"
                    aria-label={`${channelsUnread} ${t("Unread channel messages")}`}
                  >
                    {channelsUnread > 99 ? "99+" : channelsUnread}
                  </span>
                )}
              </Link>
              {item.screen === "apps" && appMenu?.notice && <AppNotice notice={appMenu.notice} rail={rail} />}
            </Fragment>
          );
        }
        // With an app open under Apps the most specific row carries the accent;
        // the parent stays current for assistive tech only.
        const open = prefs.appsOpen;
        const parent = here && currentApp !== null && open && !rail;
        const appsBadgeText = totalWaUnread > 99 ? "99+" : String(totalWaUnread);
        const appsLabel = [
          currentApp && here ? `${t(item.label)} · ${currentApp.title}` : t(item.label),
          totalWaUnread > 0 ? `${totalWaUnread} ${t("Unread WhatsApp messages")}` : "",
        ].filter(Boolean).join(" · ");
        return (
          <div key={item.screen} className="navgroup">
            <div className="navrow">
              <Link
                href={navHref(item.route)}
                onClick={onNavigate}
                className="navlink"
                data-rail-label={appsLabel}
                aria-label={rail ? appsLabel : undefined}
                aria-current={here ? (parent ? "true" : "page") : undefined}
                data-parent-current={parent ? "" : undefined}
              >
                {NAV_ICONS[item.screen]}
                <span className="navlabel">{t(item.label)}</span>
                {totalWaUnread > 0 && (!open || rail) && (
                  <span
                    className="navbadge navbadge-accent num"
                    aria-label={`${totalWaUnread} ${t("Unread WhatsApp messages")}`}
                  >
                    {appsBadgeText}
                  </span>
                )}
              </Link>
              <Disclosure
                open={open}
                controls={foldId}
                label={t(open ? "Collapse apps" : "Expand apps")}
                hidden={rail}
                onToggle={() => updateSidebarPrefs((p) => ({ ...p, appsOpen: !p.appsOpen }))}
              />
            </div>
            {appMenu?.notice && <AppNotice notice={appMenu.notice} rail={rail} />}
            {/* The Apps parent is current while the tree is folded or the rail is compact. */}
            <Fold id={foldId} open={open && !rail}>
              <div className="navtree">
                {apps.map((app) => {
                  const sectionsOpen = prefs.openApps.includes(app.installId);
                  const sectionsId = `${foldId}-${app.installId}`;
                  return (
                    <div key={app.installId} className="navgroup">
                      <div className="navrow">
                        <Link
                          href={app.href}
                          onClick={onNavigate}
                          onMouseEnter={() => warm(app, app.href)}
                          onFocus={() => warm(app, app.href)}
                          className="navlink navlink-sub"
                          title={app.title}
                          aria-current={here && app.current ? (app.sections ? "true" : "page") : undefined}
                          data-parent-current={here && app.current && app.sections ? "" : undefined}
                        >
                          <AppGlyph name={app.kind ?? app.installId} title={app.title} size="xs" />
                          <span className="truncate">{app.title}</span>
                          {(() => {
                            const entry = whatsappUnread.get(app.installId);
                            const count = entry?.available ? entry.totalUnread : 0;
                            if (count <= 0) return null;
                            return (
                              <span
                                className="navbadge navbadge-accent num"
                                aria-label={`${count} ${t("Unread WhatsApp messages")}`}
                              >
                                {count > 99 ? "99+" : count}
                              </span>
                            );
                          })()}
                          {assistantUnread.has(app.installId) && (
                            <span className="navdot" role="img" aria-label={t("New assistant reply")} />
                          )}
                        </Link>
                        {app.sections && (
                          <Disclosure
                            open={sectionsOpen}
                            controls={sectionsId}
                            label={`${t(sectionsOpen ? "Collapse" : "Expand")} ${app.title} ${t("sections")}`}
                            hidden={rail}
                            onToggle={() => updateSidebarPrefs((p) => ({
                              ...p,
                              openApps: p.openApps.includes(app.installId)
                                ? p.openApps.filter((id) => id !== app.installId)
                                : [...p.openApps, app.installId],
                            }))}
                          />
                        )}
                      </div>
                      {app.sections && (
                        <Fold id={sectionsId} open={sectionsOpen && !rail}>
                          <nav aria-label={`${app.title} ${t("sections")}`} className="navtree">
                            {app.sections.map((s) => (
                              <Link
                                key={s.label}
                                href={s.href}
                                onClick={onNavigate}
                                onMouseEnter={() => warm(app, s.href)}
                                onFocus={() => warm(app, s.href)}
                                className="navlink navlink-sub"
                                aria-current={s.current && app.current ? "page" : undefined}
                              >
                                {t(s.label)}
                              </Link>
                            ))}
                          </nav>
                        </Fold>
                      )}
                    </div>
                  );
                })}
              </div>
            </Fold>
          </div>
        );
      })}
    </nav>
  );
}

function AppNotice({ notice, rail = false }: { notice: NonNullable<AppNav["notice"]>; rail?: boolean }) {
  const { t } = useLocale();
  if (rail) {
    const label = `${t(notice.text)}${notice.retrying ? "" : ` · ${t("Retry")}`}`;
    return <div role="status" className="rail-notice">{notice.retrying ? <span aria-label={label}>!</span> : <button type="button" aria-label={label} data-rail-label={label} onClick={notice.onRetry}>!</button>}</div>;
  }
  return (
    <div role="status" className="ml-[10px] border-l border-ink-700 pl-[6px] py-[3px] text-label text-ink-400">
      {t(notice.text)}{" "}
      {!notice.retrying && (
        <button type="button" onClick={notice.onRetry} className="text-accent hover:underline">
          {t("Retry")}
        </button>
      )}
    </div>
  );
}

type ShortcutProject = Pick<Project, "key" | "name" | "archived">;

interface ProjectListProps {
  project: string | null;
  projectHref: (key: string) => string;
  projects: readonly ShortcutProject[];
  projectsError?: string | null;
  onNavigate?: () => void;
}

const PIN_PREVIEW = 5;
const RECENT_PREVIEW = 3;

/** One list: saved pins, then the most recently opened unpinned projects. */
export function ProjectList({ project, projectHref, projects, projectsError, onNavigate }: ProjectListProps) {
  const { t, formatNumber } = useLocale();
  const { pinned: pinKeys, recent: recentKeys } = useSidebarPrefs();
  const [pinsExpanded, setPinsExpanded] = useState(false);
  const byKey = new Map<string, ShortcutProject>();
  for (const item of projects) {
    if (!item.archived) byKey.set(item.key, item);
  }
  const pins = pinKeys.flatMap((key) => byKey.get(key) ?? []);
  const preview = pins.filter((item, index) => index < PIN_PREVIEW || item.key === project);
  const pinned = pinsExpanded ? pins : preview;
  const hiddenPins = pins.length - preview.length;
  const recent: ShortcutProject[] = [];
  const active = project ? byKey.get(project) : undefined;
  if (active && !pinKeys.includes(active.key)) recent.push(active);
  for (const key of recentKeys) {
    if (recent.length === RECENT_PREVIEW) break;
    if (key === project || pinKeys.includes(key)) continue;
    const item = byKey.get(key);
    if (item) recent.push(item);
  }

  const row = (item: ShortcutProject, isPinned: boolean) => {
    const name = projectDisplayName(item);
    return (
      <li key={item.key}>
        <Link
          href={projectHref(item.key)}
          onClick={onNavigate}
          className={`proj ${project === item.key ? "on" : ""}`}
          aria-current={project === item.key ? "page" : undefined}
          title={name}
          aria-label={isPinned ? `${name} (${t("Pinned")})` : undefined}
        >
          <IconProjects size={16} />
          <span className="flex-1 truncate">{name}</span>
          {isPinned && <ProjectPinMark />}
        </Link>
      </li>
    );
  };
  return (
    <>
      {(pinned.length > 0 || recent.length > 0) && (
        <ul className="project-shortcuts" aria-label={t("Project shortcuts")}>
          {[
            ...pinned.map((item) => row(item, true)),
            ...(hiddenPins > 0 ? [<li key=" more">
              <button type="button" className="projmore" aria-expanded={pinsExpanded} onClick={() => setPinsExpanded(!pinsExpanded)}>
                {pinsExpanded ? t("Show fewer pins") : t(hiddenPins === 1 ? "Show 1 more pin" : "Show {count} more pins").replace("{count}", formatNumber(hiddenPins))}
              </button>
            </li>] : []),
            ...recent.map((item) => row(item, false)),
          ]}
        </ul>
      )}
      {projectsError && (
        <p className="mx-[11px] mt-1 text-micro text-fail" role="alert" title={projectsError}>
          {t("could not load projects")}
        </p>
      )}
    </>
  );
}
