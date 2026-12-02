export {};
/**
 * CAD-1031: one compact nav row list for the desktop sidebar and the
 * phone menu. NavList/ProjectList render to static markup; the real-App
 * phone-menu behaviour (nesting, closing on click) stays in
 * crmAppMenu.test.ts.
 */
declare function require(name: string): any;

function assert(value: unknown, why: string): asserts value {
  if (!value) throw new Error(why);
}
function equal(actual: unknown, expected: unknown, why: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`${why}: expected ${e}, got ${a}`);
}

const loader = require("module"), originalRequire = loader.prototype.require;
loader.prototype.require = function (this: unknown, id: string) {
  if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
  if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
  return originalRequire.apply(this, arguments);
};
const React = require("react") as typeof import("react");
const { renderToStaticMarkup } = require("react-dom/server") as typeof import("react-dom/server");
const { LocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
const { NavList: NavListView, ProjectList: ProjectListView } = require("../src/ui/NavList") as typeof import("../src/ui/NavList");
const { NavigationProvider } = require("../screen-ui/src/navigation") as typeof import("../screen-ui/src/navigation");
const { hostNavigation } = require("../src/ui/hostNavigation") as typeof import("../src/ui/hostNavigation");
const NavList = (props: React.ComponentProps<typeof NavListView>) =>
  React.createElement(NavigationProvider, { adapter: hostNavigation, children: React.createElement(NavListView, props) });
const ProjectList = (props: React.ComponentProps<typeof ProjectListView>) =>
  React.createElement(NavigationProvider, { adapter: hostNavigation, children: React.createElement(ProjectListView, props) });
const { NAV } = require("../src/lib/router") as typeof import("../src/lib/router");
const fs = require("fs");

const hrefs = (html: string) => Array.from(html.matchAll(/<a [^>]*href="([^"]*)"/g)).map((m) => m[1]);
const navHref = (route: { screen: string }) => `/${route.screen}`;
const appMenu = {
  apps: [
    {
      installId: "install-crm", title: "CRM", href: "/crm?s", current: true,
      sections: [
        { label: "Customers", href: "/crm?c", current: false },
        { label: "Segments", href: "/crm?s", current: true },
      ],
    },
    { installId: "install-soc", title: "Social Content", href: "/soc", current: false, sections: null },
  ],
};
const nav = (screen: React.ComponentProps<typeof NavListView>["screen"], menu: typeof appMenu | null, label?: string, projectOpen = false) =>
  renderToStaticMarkup(React.createElement(LocaleProvider, null, React.createElement(NavList, { screen, navHref, appMenu: menu, label, projectOpen })));

// Same items, whichever landmark hosts the list (desktop "Primary", phone "Workspace").
equal(hrefs(nav("home", null)), hrefs(nav("home", null, "Workspace")), "desktop and phone render the same rows");
equal(hrefs(nav("home", null)).length, NAV.length, "one row per NAV item");
assert(nav("home", null, "Workspace").includes('aria-label="Workspace"'), "phone landmark is named Workspace");
assert(!nav("home", null).includes("navlink-sub"), "no sub rows without an app menu");
assert(!nav("home", null).includes("data-parent-current"), "no parent marker without an app menu");
assert(!nav("projects", null, undefined, true).includes('aria-current="page"'), "the directory is distinct from the open project");

const prefsMod = require("../src/features/app-shell/sidebarPrefs") as typeof import("../src/features/app-shell/sidebarPrefs");
const { readSidebarPrefs, updateSidebarPrefs, noteAppScreen, DEFAULT_SIDEBAR_PREFS, SIDEBAR_PREFS_KEY } = prefsMod;
const set = (p: Partial<typeof DEFAULT_SIDEBAR_PREFS>) => updateSidebarPrefs(() => ({ ...DEFAULT_SIDEBAR_PREFS, ...p }));

// Without an app menu the Apps row is the plain current page.
const plain = nav("apps", null);
assert(/<a [^>]*aria-current="page"[^>]*>(?:(?!<\/a>).)*Apps/.test(plain), "Apps is aria-current=page without a menu");
assert(!plain.includes("data-parent-current"), "no data-parent-current without a menu");

// With an app menu expanded, the sub row carries the accent; Apps is a quiet parent.
set({ appsOpen: true, openApps: ["install-crm"] });
const withMenu = nav("apps", appMenu);
const apps = /<a [^>]*>(?:(?!<\/a>).)*Apps(?:(?!<\/a>).)*<\/a>/.exec(withMenu)![0];
assert(apps.includes('aria-current="true"') && apps.includes("data-parent-current"), "Apps is the quiet parent");
assert(!apps.includes('aria-current="page"'), "parent does not take the accent");
assert(/class="navlink navlink-sub"[^>]*aria-current="page"[^>]*>Segments|aria-current="page"[^>]*class="navlink navlink-sub"[^>]*>Segments/.test(withMenu), "current sub row carries aria-current=page");
assert(withMenu.includes('aria-label="CRM sections"'), "sub list is its own landmark");
assert(/<a [^>]*href="\/crm\?s"[^>]*class="navlink navlink-sub"|<a [^>]*class="navlink navlink-sub"[^>]*href="\/crm\?s"/.test(withMenu), "each installed app is a link row");
assert(hrefs(withMenu).includes("/soc"), "an app without sections still lists");
assert(!/aria-label="Social Content sections"/.test(withMenu), "no sections list for an app that declares none");
assert(!withMenu.includes("slabel"), "no separate app heading");
// An open app without sections takes the accent alone; Apps is the quiet parent.
const social = nav("apps", { apps: [{ ...appMenu.apps[1], current: true }] });
assert(!/<a [^>]*aria-current="page"[^>]*>(?:(?!<\/a>).)*Apps(?:(?!<\/a>).)*<\/a>/.test(social), "Apps is not page-current when an app row is");
assert(/aria-current="page"[^>]*>(?:(?!<\/a>).)*Social Content/.test(social), "the open app row is page-current");
// Off the Apps screen the parent marker is absent even when a menu is passed.
assert(!nav("home", appMenu).includes("data-parent-current") && !nav("home", appMenu).includes('aria-current="true"'), "parent marker only when Apps is current");
set({});

type ShortcutsProps = React.ComponentProps<typeof ProjectListView>;
const projectList = (projects: ShortcutsProps["projects"], extra: Partial<ShortcutsProps> = {}) =>
  renderToStaticMarkup(React.createElement(LocaleProvider, null, React.createElement(ProjectList, { project: null, projectHref: (k: string) => `/p/${k}`, projects, ...extra })));
assert(projectList([], { projectsError: "boom" }).includes("could not load projects"), "a load error stays visible");

// CAD-1692 / CAD-2514: per-browser fold and pin state. The store is shared by the
// desktop sidebar and the phone menu; static markup reads its snapshot.
const mem = (raw: string | null) => ({ getItem: (k: string) => (k === SIDEBAR_PREFS_KEY ? raw : null) });
equal(readSidebarPrefs(null), DEFAULT_SIDEBAR_PREFS, "no storage means the defaults");
equal(readSidebarPrefs({ getItem: () => { throw new Error("blocked"); } }), DEFAULT_SIDEBAR_PREFS, "throwing storage means the defaults");
equal(readSidebarPrefs(mem("{not json")), DEFAULT_SIDEBAR_PREFS, "malformed storage means the defaults");
equal(readSidebarPrefs(mem('{"appsOpen":"no","pinned":["a",3,"a",""],"openApps":["x","x",""],"recent":["b",null,"b","c"]}')),
  { ...DEFAULT_SIDEBAR_PREFS, pinned: ["a"], openApps: ["x"], recent: ["b", "c"] }, "wrong-typed fields fall back; ids keep only unique non-empty strings");
equal(readSidebarPrefs(mem('{"collapsed":true,"appsOpen":true,"closedApps":[],"projectsOpen":false,"pinned":["a"],"showAll":true}')),
  { ...DEFAULT_SIDEBAR_PREFS, collapsed: true, pinned: ["a"] },
  "legacy storage preserves pins without treating show-all as a pin expansion");

const pick = (html: string, re: RegExp) => (re.exec(html) ?? [""])[0];

// Apps fold: defaults calm (collapsed); the Apps link still navigates; a separate button folds the tree.
set({});
const defaultFolded = nav("apps", appMenu);
assert(/<button[^>]*aria-expanded="false"[^>]*aria-label="Expand apps"/.test(defaultFolded), "Apps starts collapsed by default");
assert(/<button[^>]*aria-expanded="false"[^>]*aria-label="Expand CRM sections"/.test(defaultFolded), "app sections start collapsed by default");
set({ appsOpen: true, openApps: ["install-crm"] });
const open = nav("apps", appMenu);
assert(/<button[^>]*class="navdisc"[^>]*aria-expanded="true"[^>]*aria-label="Collapse apps"/.test(open), "Apps has an expanded disclosure button");
assert(/<a [^>]*href="\/apps"[^>]*>(?:(?!<\/a>).)*Apps(?:(?!<\/a>).)*<\/a>/.test(open), "the Apps label stays a link to the Apps page");
assert(/<button[^>]*aria-expanded="true"[^>]*aria-label="Collapse CRM sections"/.test(open), "an app with sections has its own disclosure");
assert(!/aria-label="[^"]*Social Content sections"/.test(open), "an app without sections has none");
set({ appsOpen: false });
const folded = nav("apps", appMenu);
assert(/<button[^>]*aria-expanded="false"[^>]*aria-label="Expand apps"/.test(folded), "folded Apps says so");
const foldedTree = pick(folded, /<div [^>]*class="navfold"[^>]*>/);
assert(foldedTree.includes('aria-hidden="true"') && /inert=""|inert=/.test(foldedTree), "the folded tree is hidden and inert");
assert(!/<div class="navtree"><a /.test(folded), "a folded Apps tree has no peek row");
assert(/<a [^>]*href="\/apps"[^>]*aria-current="page"/.test(folded), "the Apps parent is current while its tree is folded");
set({ appsOpen: false });
assert(!/<div class="navtree"><a /.test(nav("home", appMenu)), "folded off an app screen, no peek row");
set({ appsOpen: true, openApps: [] });
const crmClosed = nav("apps", appMenu);
assert(/<button[^>]*aria-expanded="false"[^>]*aria-label="Expand CRM sections"/.test(crmClosed), "a closed app's sections say so");
assert(/<div [^>]*class="navfold"[^>]*aria-hidden="true"[^>]*><div class="navfold-in"><nav aria-label="CRM sections"/.test(crmClosed), "a closed app's sections are folded");

// Entering an app reopens Apps and switches open sections to that active app
// (accordion). Loading straight onto an app page, staying, and leaving never do.
const { resetPrivateSession: resetSession, allowPrivateReads: allowReads } = require("../src/lib/privateSession") as typeof import("../src/lib/privateSession");
const expanded = () => /aria-label="Collapse apps"/.test(nav("apps", appMenu));
const crmOpen = () => /aria-label="Collapse CRM sections"/.test(nav("apps", appMenu));
// (a) Reload onto an app page: unresolved first, then resolved — a load, not an entry.
resetSession(); allowReads();
set({ appsOpen: false, openApps: [] });
noteAppScreen(true, null);
noteAppScreen(true, "install-crm");
assert(!expanded() && !crmOpen(), "loading onto an app page keeps the folds");
noteAppScreen(true, "install-crm");
assert(!expanded(), "staying on one app keeps the fold");
noteAppScreen(true, "install-soc");
assert(expanded() && !crmOpen(), "switching to another app unfolds Apps and folds previous app sections");
set({ appsOpen: false, openApps: [] });
noteAppScreen(false, null);
assert(!expanded(), "leaving an app keeps a fold");
noteAppScreen(true, "install-crm");
assert(expanded() && crmOpen(), "entering an app unfolds Apps and its sections");
// (b) Reload onto Home, then enter an app before the installed-app list answers.
resetSession(); allowReads();
set({ appsOpen: false, openApps: [] });
noteAppScreen(false, null);
noteAppScreen(true, null);
assert(!expanded(), "an unresolved app screen decides nothing yet");
noteAppScreen(true, "install-crm");
assert(expanded() && crmOpen(), "entry from Home counts once the app resolves, even if the list was still loading");

const projects = ["alpha", "beta", "gamma", "delta", "eps", "zeta", "eta"].map((key) => ({ key }));
assert(!projectList(projects).includes("Project shortcuts"), "unvisited, unpinned projects do not fill the sidebar");
const { noteProjectVisit } = prefsMod;
set({ pinned: ["gamma", "alpha", "gone"] });
for (const key of ["delta", "eps", "beta", "gamma", "zeta", "beta", "gone", "unavailable"]) noteProjectVisit(key);
equal(hrefs(projectList([...projects, { key: "gone", archived: true }])), ["/p/gamma", "/p/alpha", "/p/beta", "/p/zeta", "/p/eps"],
  "stable pins and the newest three unpinned visits exclude duplicates and archived projects");
const activeProject = projectList(projects, { project: "eta" });
equal(hrefs(activeProject), ["/p/gamma", "/p/alpha", "/p/eta", "/p/beta", "/p/zeta"], "a direct project visit is visible immediately");
assert(activeProject.includes('aria-current="page" title="eta"'), "the current project is identifiable");
set({ pinned: projects.map((item) => item.key) });
equal(hrefs(projectList(projects)), ["/p/alpha", "/p/beta", "/p/gamma", "/p/delta", "/p/eps"], "five pins are shown before overflow expands");
assert(projectList(projects).includes("Show 2 more pins"), "the overflow counts only hidden pins");
equal(hrefs(projectList(projects, { project: "eta" })), ["/p/alpha", "/p/beta", "/p/gamma", "/p/delta", "/p/eps", "/p/eta"],
  "the active pin remains visible even outside the first five");

// A confirmed identity change drops both pins and visits from the old session.
set({ pinned: ["alpha"], recent: ["beta"], appsOpen: true, openApps: ["install-crm"] });
resetSession();
allowReads();
assert(!projectList(projects).includes("Project shortcuts"), "a session reset clears shortcuts");
assert(/aria-label="Expand apps"/.test(nav("apps", appMenu)), "a session reset restores calm collapsed Apps");

// One row style: the phone menu no longer carries its own grid.
const app = fs.readFileSync("src/App.tsx", "utf8");
assert(!app.includes("grid-cols-2 sm:grid-cols-4"), "App.tsx has no second nav grid");
assert(app.includes("<NavList"), "the phone menu renders NavList");

console.log("sidebar nav checks passed");
