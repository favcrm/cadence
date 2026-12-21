import { EMAIL_CONNECTIONS_HREF, EMAIL_SENDING_HREF, type Route } from "./routeTypes";

function segment(value: string): string | null {
  try {
    const decoded = decodeURIComponent(value);
    return decoded === "" ? null : decoded;
  } catch {
    return null;
  }
}

/** Decode the segments from `from` on; empty and malformed ones drop out. */
function pathFrom(parts: string[], from: number): string {
  return parts
    .slice(from)
    .map(segment)
    .filter((s): s is string => s !== null)
    .join("/");
}

/**
 * The wiki's paths (CAD-581). `edit`, `history`, `upload`, `search` and
 * `trash` are reserved first segments — the modes' homes; anything else is
 * a path into the store, which `browse` opens by its kind. No fixed wiki
 * root is named `trash`, so the reservation cannot shadow a real folder.
 */
function matchWiki(parts: string[]): Route {
  const mode = parts[1];
  if (mode === undefined) return { screen: "wiki", mode: "browse", path: null, query: null };
  if (mode === "search") {
    const query = pathFrom(parts, 2);
    return { screen: "wiki", mode: "search", path: null, query: query || null };
  }
  if (mode === "edit" || mode === "history" || mode === "upload") {
    return { screen: "wiki", mode, path: pathFrom(parts, 2) || null, query: null };
  }
  // CAD-2018: the Trash screen is one operator screen. A landing's identity
  // is the board's row, not a URL: `from` may be null, so a selector in the
  // path would be a second, weaker identity.
  if (mode === "trash") {
    return { screen: "wiki", mode: "trash", path: null, query: null };
  }
  return { screen: "wiki", mode: "browse", path: pathFrom(parts, 1) || null, query: null };
}

const REQUEST_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

export function matchRoute(pathname: string): Route {
  const parts = pathname.split("/").filter(Boolean);
  const [head, a, b, ...rest] = parts;
  if (head === "wiki") return matchWiki(parts);
  // CAD-1085: the trusted credential-entry page. Only a canonical lowercase
  // request UUID is a route; the page itself proves the session.
  if (head === "connections" && a === "enroll" && b && rest.length === 0 && REQUEST_ID.test(b)) {
    return { screen: "credentialEntry", requestId: b };
  }
  if (head === "connections" && a === "authorize" && b && rest.length === 0 && REQUEST_ID.test(b)) {
    return { screen: "credentialAuthorize", requestId: b };
  }
  if (head === "projects" && b === "issues" && rest.length === 1) {
    const slug = a ? segment(a) : null;
    const issueId = segment(rest[0]);
    if (slug && issueId) return { screen: "issue", project: slug, id: issueId, tab: "overview" };
  }
  if (rest.length === 0 || (head === "settings" && a === "connections" && rest.length <= 2)) {
    if (!head && !a && rest.length === 0) return { screen: "home" };
    if (head === "index.html" && !a && rest.length === 0) return { screen: "home" };
    if (head === "projects") {
      if (!a) return { screen: "projects", slug: null, section: "overview" };
      const slug = segment(a);
      if (slug && !b) return { screen: "projects", slug, section: "overview" };
      if (slug && (b === "overview" || b === "timeline" || b === "issues" || b === "plan" || b === "context" || b === "epics" || b === "milestones" || b === "workflows" || b === "documents" || b === "financials" || b === "settings")) {
        return { screen: "projects", slug, section: b };
      }
    }
    if (head === "apps") {
      // CAD-1129: the Apps home's siblings — the Explorer
      // (`/apps/explore`), one catalog app (`/apps/catalog/<id>`) and
      // the operator's manage tab (`/apps/manage/<install_id>`). The
      // bare `/apps/<a>` shape is reserved for these reserved words so
      // a project named "explore"/"catalog"/"manage" never collides.
      // The remaining bare `/apps/<key>` shape opens an installed package key;
      // project-qualified `/apps/<project>/<name>` links remain legacy details.
      if (!a) return { screen: "apps", project: null, name: null };
      if (a === "explore" && !b) return { screen: "appsExplore" };
      if (a === "catalog" && b) {
        const id = segment(b);
        if (id && !rest.length) return { screen: "appsCatalog", id };
      }
      if (a === "manage" && b) {
        const installId = segment(b);
        if (installId && /^[A-Za-z0-9_-]{1,128}$/.test(installId) && !rest.length) {
          return { screen: "appsManage", installId };
        }
      }
      const project = segment(a);
      const name = b ? segment(b) : null;
      if (project && name) return { screen: "apps", project, name };
      if (
        !b && project &&
        !["explore", "catalog", "manage"].includes(project) &&
        /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/.test(project) &&
        project !== "." && project !== ".."
      ) {
        return { screen: "workspaceAppKey", appKey: project };
      }
    }
    if (head === "app-installations" && a && !b) {
      const installId = segment(a);
      if (installId && /^[A-Za-z0-9_-]{1,128}$/.test(installId)) return { screen: "workspaceApp", installId };
    }
    if (head === "agents" && !b) {
      if (!a) return { screen: "agents", alias: null };
      const alias = segment(a);
      if (alias) return { screen: "agents", alias };
    }
    if (head === "agents" && a === "profile" && b && !rest.length) {
      const profileId = segment(b);
      if (profileId && /^ap_[A-Za-z0-9_-]+$/.test(profileId)) return { screen: "agents", alias: null, profileId };
    }
    if ((head === "threads" || head === "channels") && !a) return { screen: "threads" };
    if (head === "setup" && !a) return { screen: "setup" };
    if (head === "login" && !a) return { screen: "login" };
    // `?item=<effect_id>` deep-links one published item (CAD-546).
    if (head === "outbox" && !a) return { screen: "outbox" };
    if (head === "activity" && !a) return { screen: "activity" };
    if (head === "my-work" && !a) return { screen: "myWork" };
    if (head === "documents" && !a) return { screen: "documents", archived: false };
    // `!b` keeps the original one-segment shape; the connections
    // section alone may carry its /new, /new/<provider> and
    // /account/<id> sub-pages (bounded to one extra segment above).
    if (head === "settings" && (!b || a === "connections")) {
      if (!a) return { screen: "settings", section: "models" };
      if (a === "memory") return { screen: "settings", section: "memory" };
      if (a === "update") return { screen: "settings", section: "update" };
      if (a === "account") return { screen: "settings", section: "account" };
      if (a === "preferences") return { screen: "settings", section: "preferences" };
      if (a === "security") return { screen: "settings", section: "security" };
      if (a === "support") return { screen: "settings", section: "support" };
      if (a === "permissions") return { screen: "settings", section: "permissions" };
      if (a === "email") return { screen: "settings", section: "connections", page: { kind: "email", focusSenders: true } };
      if (a === "general") return { screen: "settings", section: "general" };
      if (a === "members") return { screen: "settings", section: "members" };
      if (a === "documents") return { screen: "settings", section: "documents" };
      if (a === "daemons") return { screen: "settings", section: "daemons" };
      if (a === "custody") return { screen: "settings", section: "custody" };
      if (a === "templates") return { screen: "settings", section: "templates" };
      if (a === "connections") {
        if (!b) return { screen: "settings", section: "connections" };
        // CAD-1319: the dedicated pages — the add chooser, one pinned
        // service's setup and one connection's detail. `parts` dropped
        // empty segments, so the RAW path is re-checked here: an
        // internal `//` (a dropped empty segment) must not normalize
        // into a valid sub-page. A trailing slash still normalizes,
        // like every other route; the index above is untouched.
        const rawSegs = pathname.split("/").slice(1);
        const emptyInternal = rawSegs.some((s, i) => s === "" && i < rawSegs.length - 1);
        if (!emptyInternal) {
          if (b === "email" && rest.length === 2 && rest[0] === "account") {
            const id = segment(rest[1]);
            if (id) return { screen: "settings", section: "connections", page: { kind: "emailAccount", id } };
          }
          if (b === "email" && (rest.length === 0 || (rest.length === 1 && rest[0] === "senders"))) {
            return { screen: "settings", section: "connections", page: { kind: "email", focusSenders: rest.length === 1 } };
          }
          if (b === "new" && rest.length === 0) {
            return { screen: "settings", section: "connections", page: { kind: "add" } };
          }
          if (b === "new" && rest.length === 1) {
            const provider = segment(rest[0]);
            if (provider) {
              return { screen: "settings", section: "connections", page: { kind: "addProvider", provider } };
            }
          }
          if (b === "account" && rest.length === 1) {
            const id = segment(rest[0]);
            if (id) {
              return { screen: "settings", section: "connections", page: { kind: "detail", id } };
            }
          }
        }
      }
    }
  }
  return { screen: "notFound", path: pathname };
}

export function routePath(route: Route): string {
  switch (route.screen) {
    case "workspaceApp":
      // CAD-1438: kept only so the compatibility route round-trips; no
      // producer emits it anymore.
      return `/app-installations/${encodeURIComponent(route.installId)}`;
    case "workspaceAppKey":
      return `/apps/${encodeURIComponent(route.appKey)}`;
    case "home":
      return "/";
    case "projects": {
      if (!route.slug) return "/projects";
      const base = `/projects/${encodeURIComponent(route.slug)}`;
      return route.section === "overview" ? base : `${base}/${route.section}`;
    }
    case "issue":
      return `/projects/${encodeURIComponent(route.project)}/issues/${encodeURIComponent(route.id)}`;
    case "apps":
      if (!route.project) return "/apps";
      return route.name
        ? `/apps/${encodeURIComponent(route.project)}/${encodeURIComponent(route.name)}`
        : "/apps";
    case "appsExplore":
      return "/apps/explore";
    case "appsCatalog":
      return `/apps/catalog/${encodeURIComponent(route.id)}`;
    case "appsManage":
      return `/apps/manage/${encodeURIComponent(route.installId)}`;
    case "agents":
      return route.profileId
        ? `/agents/profile/${encodeURIComponent(route.profileId)}`
        : route.alias ? `/agents/${encodeURIComponent(route.alias)}` : "/agents";
    case "threads":
      return "/threads";
    case "wiki": {
      const path = route.path ? route.path.split("/").map(encodeURIComponent).join("/") : "";
      if (route.mode === "search") {
        return route.query ? `/wiki/search/${encodeURIComponent(route.query)}` : "/wiki/search";
      }
      // CAD-2018: one Trash screen; no landing selector rides the URL.
      if (route.mode === "trash") return "/wiki/trash";
      if (route.mode === "browse") return path ? `/wiki/${path}` : "/wiki";
      return path ? `/wiki/${route.mode}/${path}` : `/wiki/${route.mode}`;
    }
    case "setup":
      return "/setup";
    case "credentialEntry":
      return `/connections/enroll/${encodeURIComponent(route.requestId)}`;
    case "credentialAuthorize":
      return `/connections/authorize/${encodeURIComponent(route.requestId)}`;
    case "login":
      return "/login";
    case "outbox":
      return "/outbox";
    case "activity":
      return "/activity";
    case "myWork":
      return "/my-work";
    case "documents":
      return "/documents";
    case "settings":
      if (route.section === "account") return "/settings/account";
      if (route.section === "preferences") return "/settings/preferences";
      if (route.section === "security") return "/settings/security";
      if (route.section === "support") return "/settings/support";
      if (route.section === "memory") return "/settings/memory";
      if (route.section === "update") return "/settings/update";
      if (route.section === "permissions") return "/settings/permissions";
      if (route.section === "connections") {
        if (route.page?.kind === "email") return route.page.focusSenders ? EMAIL_SENDING_HREF : EMAIL_CONNECTIONS_HREF;
        if (route.page?.kind === "emailAccount") return `/settings/connections/email/account/${encodeURIComponent(route.page.id)}`;
        if (route.page?.kind === "add") return "/settings/connections/new";
        if (route.page?.kind === "addProvider") {
          return `/settings/connections/new/${encodeURIComponent(route.page.provider)}`;
        }
        if (route.page?.kind === "detail") {
          return `/settings/connections/account/${encodeURIComponent(route.page.id)}`;
        }
        return "/settings/connections";
      }
      if (route.section === "email") return EMAIL_CONNECTIONS_HREF;
      if (route.section === "general") return "/settings/general";
      if (route.section === "members") return "/settings/members";
      if (route.section === "documents") return "/settings/documents";
      if (route.section === "daemons") return "/settings/daemons";
      if (route.section === "custody") return "/settings/custody";
      if (route.section === "templates") return "/settings/templates";
      return "/settings";
    case "notFound":
      return route.path;
  }
}
