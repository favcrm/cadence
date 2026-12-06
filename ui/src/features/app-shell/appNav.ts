import { onPrivateSessionReset } from "../../lib/privateSession";
import {
  localizedAppTitle,
  localizedSectionLabel,
  type AppDisplayI18n,
  type ListingDisplayLocale,
  type TranslateFn,
} from "../workspace-apps/appLocale";
import type { ScreenNavigation } from "../workspace-apps/screen/screenProtocol";
import { setQueryParams } from "../workspace-apps/screen/routeParams";

/** One installed app in the board's Apps menu (CAD-1116). */
export interface AppNavEntry {
  installId: string;
  /** Verified app package name/kind (used for consistent app iconography across locales). */
  kind?: string;
  title: string;
  /** The installation itself. */
  href: string;
  /** The app on screen right now. */
  current: boolean;
  /** Section rows, shown for the active or last-used app; null when its screen declares none. */
  sections: AppMenuSection[] | null;
}

/** One section row under an app in the Apps menu. */
export interface AppMenuSection {
  label: string;
  href: string;
  current: boolean;
}

/** Shown under Apps when the installed-app list could not be refreshed. */
export interface AppNavNotice {
  text: string;
  /** A busy daemon is being retried automatically; the manual retry follows if that fails. */
  retrying: boolean;
  onRetry: () => void;
}

export interface AppNav {
  apps: AppNavEntry[];
  notice?: AppNavNotice | null;
}

/** An installation the host has verified: from the installation list or the shell's receipt. */
export interface VerifiedApp {
  installId: string;
  kind: string;
  title: string;
  /** Declared or consumed-mount navigation, pinned to verified package bytes by the host. */
  navigation?: ScreenNavigation | null;
  i18n?: AppDisplayI18n | null;
  listing?: {
    tagline?: string | null;
    i18n?: Record<string, ListingDisplayLocale> | null;
  } | null;
}

/** Section rows for an app whose mounted screen declares navigation. */
interface KindSections {
  sections: [string, string][];
  /** The section the URL query names; the default when it names none. */
  fromSearch: (search: string) => string;
  href: (base: string, section: string) => string;
}

/** Section navigation and app breadcrumbs share the same context-preserving URL. */
export function appSectionHref(base: string, navigation: ScreenNavigation | null, section = navigation?.default_section): string {
  const [path, search] = base.split("?");
  const query = new URLSearchParams(search ?? "");
  if (navigation) {
    if (section === navigation.default_section) query.delete(navigation.section_query);
    else if (section !== undefined) query.set(navigation.section_query, section);
  }
  query.delete("appview");
  query.delete("record");
  query.delete("segment");
  // CAD-2555: a declared view's params belong to the page they were set on.
  setQueryParams(query, {});
  const next = query.toString();
  return path + (next ? `?${next}` : "");
}

/** The section the URL is on, for a screen that declares sections. */
function declaredSections(
  navigation: ScreenNavigation,
  locale = "en",
  t?: TranslateFn,
): KindSections {
  return {
    sections: navigation.sections.map((s) => [s.id, localizedSectionLabel(s, locale, t)]),
    fromSearch: search => {
      const selected = new URLSearchParams(search).get(navigation.section_query);
      return navigation.sections.find(s => s.id === selected)?.id ?? navigation.default_section;
    },
    href: (base, section) => appSectionHref(base, navigation, section),
  };
}
export function sectionFromSearch(search: string, navigation?: ScreenNavigation | null): string | null {
  return navigation ? declaredSections(navigation).fromSearch(search) : null;
}

export interface LastApp {
  installId: string;
  section: string | null;
  appKey?: string | null;
  sectionQuery?: string | null;
}

const LAST_APP_KEY = "cadence.apps.last";

onPrivateSessionReset(() => {
  try { safeStorage()?.removeItem(LAST_APP_KEY); }
  catch { /* Storage may be blocked; the next private shell starts without app state. */ }
});

/** Per-browser memory of the last-used app and its section. Storage that is
 *  missing or throws means no memory, never an error. */
export function readLastApp(storage: Pick<Storage, "getItem"> | null = safeStorage()): LastApp | null {
  try {
    const raw = storage?.getItem(LAST_APP_KEY);
    if (!raw) return null;
    const v = JSON.parse(raw) as Partial<LastApp>;
    if (typeof v.installId !== "string" || v.installId === "") return null;
    const appKey = typeof v.appKey === "string" && v.appKey !== "" ? v.appKey : undefined;
    const sectionQuery =
      typeof v.sectionQuery === "string" && /^[a-z][a-z0-9_-]{0,31}$/.test(v.sectionQuery)
        ? v.sectionQuery
        : undefined;
    return {
      installId: v.installId,
      section: typeof v.section === "string" ? v.section : null,
      ...(appKey ? { appKey } : {}),
      ...(sectionQuery ? { sectionQuery } : {}),
    };
  } catch {
    return null;
  }
}

export function writeLastApp(last: LastApp, storage: Pick<Storage, "setItem"> | null = safeStorage()): void {
  try {
    storage?.setItem(LAST_APP_KEY, JSON.stringify(last));
  } catch {
    // Private mode or blocked storage: the menu still works, it just forgets.
  }
}

function safeStorage(): Storage | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
}

/**
 * The Apps menu data. Pure. `apps` must come only from the verified
 * installation list or receipt, never the route. Any installed app whose
 * package declares screen navigation lists its sections persistently across
 * screens, while the active or remembered app highlights/restores its section.
 */
export function buildAppNav(input: {
  apps: VerifiedApp[];
  onAppScreen: boolean;
  activeId: string | null;
  /** Current href of the active app (context kept) and its search. */
  activeHref: string;
  last: LastApp | null;
  installHref: (installId: string) => string;
  hiddenSections?: (app: VerifiedApp) => ReadonlySet<string> | null;
  locale?: string;
  t?: TranslateFn;
}): AppNav {
  const { apps, onAppScreen, activeId, activeHref, last, installHref, hiddenSections, locale = "en", t } = input;
  return {
    apps: apps.map((app) => {
      const decl = app.navigation ? declaredSections(app.navigation, locale, t) : null;
      const hidden = hiddenSections?.(app) ?? null;
      const visibleSections = decl
        ? hidden && hidden.size > 0
          ? decl.sections.filter(([key]) => !hidden.has(key))
          : decl.sections
        : null;
      const active = onAppScreen && app.installId === activeId;
      const isLast = !active && app.installId === last?.installId;
      let sections: AppMenuSection[] | null = null;
      let href = active ? activeHref : installHref(app.installId);
      if (decl && visibleSections) {
        const base = active ? activeHref : installHref(app.installId);
        const rawActiveSection = active
          ? decl.fromSearch(activeHref.includes("?") ? activeHref.slice(activeHref.indexOf("?")) : "")
          : null;
        const rememberedSection =
          last?.section && (!hidden || !hidden.has(last.section))
            ? last.section
            : null;
        const current = active
          ? rawActiveSection && (!hidden || !hidden.has(rawActiveSection))
            ? rawActiveSection
            : visibleSections[0]?.[0] ?? null
          : isLast
            ? (rememberedSection ?? visibleSections[0]?.[0] ?? null)
            : null;
        sections = visibleSections.map(([key, label]) => ({
          label,
          href: decl.href(base, key),
          current: active ? current === key : false,
        }));
        // The app link of a remembered app returns to its last visible section.
        if (isLast && current !== null) {
          const matchedIndex = visibleSections.findIndex(([key]) => key === current);
          if (matchedIndex >= 0) href = sections[matchedIndex].href;
        }
      }
      return {
        installId: app.installId,
        kind: app.kind,
        title: localizedAppTitle(app, locale, t),
        href,
        current: active,
        sections,
      };
    }),
  };
}
