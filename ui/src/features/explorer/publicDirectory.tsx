import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import Link from "../../ui/Link";
import Button from "../../ui/Button";
import Select from "../../ui/Select";
import { useLocale } from "../../lib/locale";
import { useHref, navigate } from "../../lib/useLocation";
import {
  appExplorer,
  compareSemverVersions,
  workspaceApps,
  APPS_CHANGED_EVENT,
  type HomeInstallation,
  type Installation,
} from "../workspace-apps/workspaceApps";
import { extractAccessNoteEntries, localizedAppCategory, localizedAppSummary, localizedAppTagline, localizedAppTitle, pickLocaleEntry } from "../workspace-apps/appLocale";
import { loadFailureMessage, loadWithBackoff } from "../workspace-apps/installationsLoad";
import { onPrivateReadsPaused, onPrivateSessionReset, privateReadsAllowed, privateSessionGeneration } from "../../lib/privateSession";
import { installationAppHref } from "../apps/appViewModel";
import { AppTile, AppTileSkeletons } from "../apps/AppTile";
import { AppGlyph } from "./shared";
import ReleasePanel, { InstalledActions } from "./releasePanel";
import { canOpenInstall } from "./installAccess";
import { ListingScreenshotsCard } from "./ListingScreenshotsCard";
import {
  loadPublicApp,
  loadPublicApps,
  loadPublicVersions,
  publicAppAssetUrl,
  selectedRelease,
  type InstallRef,
  type PublicApp,
  type PublicVersions,
} from "./publicDirectoryApi";
import type { Viewer } from "../projects/work";
import "./publicDirectory.css";

export {
  loadPublicApp,
  loadPublicApps,
  loadPublicVersions,
  parsePublicApp,
  parsePublicList,
  parsePublicVersions,
  publicAppAssetUrl,
  selectedRelease,
  type InstallRef,
  type PublicApp,
  type PublicListing,
  type PublicRelease,
  type PublicScreenshot,
  type PublicSetupItem,
  type PublicVersions,
} from "./publicDirectoryApi";

/** The verified operator list, or the member-readable home rows — never a
 * privileged read for a member, and refreshable for readback. */
export function useBoardInstalls(viewer: Viewer): {
  rows: InstallRef[] | null;
  error: string | null;
  loading: boolean;
  retry: () => void;
  refresh: () => Promise<InstallRef[] | null>;
  accept: (row: Installation) => void;
} {
  const operator = viewer.operator === true;
  const signedIn = viewer.operator !== null;
  const [rows, setRows] = useState<InstallRef[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [tick, setTick] = useState(0);
  const generation = useRef(0);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; generation.current += 1; };
  }, []);
  useEffect(() => {
    const clear = () => {
      generation.current += 1;
      setRows(null); setError(null); setLoading(false);
      setTick((n) => n + 1);
    };
    const stopReset = onPrivateSessionReset(clear);
    const stopPause = onPrivateReadsPaused(clear);
    return () => { stopReset(); stopPause(); };
  }, []);

  // A committed install elsewhere in this session re-reads the private
  // rows — never while reads are paused, never for a guest, and never in a
  // session older than the listener (reset re-subscribes on the tick it
  // bumps; each settled read is guarded by `generation` on commit).
  useEffect(() => {
    if (!signedIn) return;
    const epoch = privateSessionGeneration();
    const bump = () => {
      if (!privateReadsAllowed() || privateSessionGeneration() !== epoch) return;
      setTick((n) => n + 1);
    };
    window.addEventListener(APPS_CHANGED_EVENT, bump);
    return () => window.removeEventListener(APPS_CHANGED_EVENT, bump);
  }, [signedIn, tick]);

  const read = useCallback((signal: AbortSignal, shared: boolean): Promise<InstallRef[]> => {
    const fromOperator = (list: Installation[]): InstallRef[] => list
      .map((row) => ({
        install_id: row.install_id, name: row.name, title: row.title, version: row.version,
        digest: row.digest, catalog_generation: row.catalog_generation, project_link: row.project_link,
        state: row.state, removed: row.removed, catalogue: row.catalogue, project: row.project_link ?? undefined,
        source_kind: row.source_kind ?? null,
        i18n: row.i18n, listing: row.listing,
      }));
    const fromHome = (home: HomeInstallation[]): InstallRef[] => home
      .map((row) => ({
        install_id: row.install_id, name: row.name, title: row.title, version: row.version,
        project_link: row.project ?? "", removed: null, catalogue: row.catalogue ?? null, project: row.project,
        state: row.attention?.state === "removed" ? "removed" : row.attention?.state === "off" ? "disabled" : undefined,
        source_kind: row.source_kind ?? null,
        i18n: row.i18n, listing: row.listing,
      }));
    const once = () => operator
      ? workspaceApps.installations(signal, shared).then(fromOperator)
      : appExplorer.home(signal, shared ? (viewer.readOnly ? "viewer" : "member") : undefined).then((home) => {
        if (!Array.isArray(home?.installations)) throw new Error("Installed apps could not be checked.");
        return fromHome(home.installations);
      });
    return loadWithBackoff(once, { signal });
  }, [operator, viewer.readOnly]);

  useEffect(() => {
    if (!signedIn || !privateReadsAllowed()) { setRows(null); setError(null); setLoading(false); return; }
    const controller = new AbortController();
    const gen = ++generation.current;
    setLoading(true);
    read(controller.signal, true).then(
      (list) => { if (!controller.signal.aborted && generation.current === gen) { setRows(list); setError(null); } },
      (cause: unknown) => { if (!controller.signal.aborted && generation.current === gen) setError(loadFailureMessage(cause)); },
    ).finally(() => { if (!controller.signal.aborted && generation.current === gen) setLoading(false); });
    return () => controller.abort();
  }, [signedIn, tick, read, viewer.access, viewer.readOnly]);

  const refresh = useCallback(async (): Promise<InstallRef[] | null> => {
    const controller = new AbortController();
    const gen = ++generation.current;
    setLoading(true);
    try {
      const list = await read(controller.signal, false);
      if (!mounted.current || generation.current !== gen) return null;
      setRows(list);
      setError(null);
      return list;
    } catch (cause: unknown) {
      if (mounted.current && generation.current === gen) setError(loadFailureMessage(cause));
      return null;
    } finally {
      if (mounted.current && generation.current === gen) setLoading(false);
    }
  }, [read]);
  const accept = (row: Installation) => {
    const confirmed: InstallRef = {
      install_id: row.install_id, name: row.name, title: row.title, version: row.version,
      digest: row.digest, catalog_generation: row.catalog_generation, project_link: row.project_link,
      state: row.state, removed: row.removed, catalogue: row.catalogue, project: row.project_link ?? undefined,
      source_kind: row.source_kind ?? null,
      i18n: row.i18n, listing: row.listing,
    };
    setRows((current) => [...(current ?? []).filter((item) => item.install_id !== row.install_id), confirmed]);
    setError(null);
  };
  return { rows, error, loading, retry: () => setTick((n) => n + 1), refresh, accept };
}


function usePublicList() {
  const [apps, setApps] = useState<PublicApp[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tick, setTick] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    setError(null);
    loadPublicApps(controller.signal)
      .then((rows) => { if (!controller.signal.aborted) setApps(rows); })
      .catch((e: unknown) => {
        if (!controller.signal.aborted) setError(e instanceof Error ? e.message : "The public directory didn't load.");
      });
    return () => controller.abort();
  }, [tick]);
  return { apps, error, retry: () => setTick((n) => n + 1) };
}

/** `/apps/catalog/<id>` — with the installation the card stands for when the
 * workspace names it unambiguously. */
function catalogDetailHref(appId: string, installId: string | null): string {
  const base = `/apps/catalog/${encodeURIComponent(appId)}`;
  return installId ? `${base}?installation=${encodeURIComponent(installId)}` : base;
}

export function PublicDirectory({ viewer, afterListings, requestCounts }: {
  viewer: Viewer;
  afterListings?: (publishedIds: ReadonlySet<string>) => ReactNode;
  requestCounts?: Readonly<Record<string, number>>;
}) {
  const { locale, t } = useLocale();
  const { apps, error, retry } = usePublicList();
  const installs = useBoardInstalls(viewer);
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState("all");
  const [availability, setAvailability] = useState("all");
  const known = installs.rows !== null && installs.error === null;
  const availabilityUnknown = availability !== "all" && !known;
  const publishedIds = useMemo(() => new Set(apps?.map((app) => app.id)), [apps]);
  const categories = useMemo(() => {
    const set = new Set((apps ?? []).map((app) => app.listing.category).filter((c): c is string => !!c));
    return [...set].sort((a, b) => a.localeCompare(b));
  }, [apps]);
  const installsByName = useMemo(() => {
    const map = new Map<string, InstallRef[]>();
    for (const row of installs.rows ?? []) {
      if (row.state === "removed" || row.removed != null) continue;
      const list = map.get(row.name) ?? [];
      list.push(row);
      map.set(row.name, list);
    }
    return map;
  }, [installs.rows]);
  const localizedById = useMemo(() => new Map(
    (apps ?? []).map((app) => [
      app.id,
      {
        title: localizedAppTitle({ title: app.title, i18n: app.i18n, listing: app.listing }, locale, t),
        tagline:
          localizedAppTagline({ tagline: app.listing.tagline, i18n: app.i18n, listing: app.listing }, locale, t) ||
          localizedAppSummary({ summary: app.summary, i18n: app.i18n, listing: app.listing }, locale, t),
      },
    ]),
  ), [apps, locale, t]);
  const needle = query.trim().toLowerCase();
  const shown = availabilityUnknown ? [] : (apps ?? []).filter((app) => {
    if (category !== "all" && app.listing.category !== category) return false;
    if (availability !== "all" && (availability === "installed") !== installsByName.has(app.app)) return false;
    if (!needle) return true;
    const localized = localizedById.get(app.id);
    const hay = [
      app.title,
      localized?.title,
      app.summary,
      localized?.tagline,
      app.app,
      app.listing.tagline,
      app.listing.publisher,
      ...(app.listing.tags ?? []),
    ]
      .filter(Boolean)
      .join(" ")
      .toLowerCase();
    return hay.includes(needle);
  });
  const canInstall = viewer.operator === true && !viewer.readOnly;
  return (
    <section className="pubdir" aria-label={t("Public apps")}>
      <p className="text-secondary text-ink-400 mb-3">
        {t("Find apps for your workspace.")}
      </p>
      {!canInstall && viewer.operator !== null && (
        <p className="text-label text-ink-400 mb-3" role="status">{t("You can browse. Installing needs the host operator.")}</p>
      )}
      {viewer.operator === null && (
        <p className="mb-3"><a className="btn btn-primary btn-sm" href={`/__platform/login?to=${encodeURIComponent(window.location.href)}`}>{t("Sign in to install")}</a></p>
      )}
      <div className="pubdir-tools">
        <input className="field" value={query} onChange={(e) => setQuery(e.target.value)} placeholder={t("Search apps")} aria-label={t("Search apps")} />
        <div className="pubdir-category">
          <Select
            full
            value={category}
            onChange={setCategory}
            aria-label={t("Category")}
            options={[
              { value: "all", label: t("All categories") },
              ...categories.map((item) => ({ value: item, label: localizedAppCategory(item, locale) })),
            ]}
          />
        </div>
        <div className="pubdir-category">
          <Select full aria-label={t("Installation status")} value={availability} onChange={setAvailability} options={[
            { value: "all", label: t("All apps") },
            { value: "installed", label: t("Installed") },
            { value: "available", label: t("Not installed") },
          ]} />
        </div>
      </div>
      {apps && !availabilityUnknown && (
        <p className="pubdir-count text-label text-ink-500">
          {shown.length === 1 ? t("1 app") : t("{count} apps").replace("{count}", String(shown.length))}
        </p>
      )}
      {error && (
        <div className="err card px-4 py-3 mb-4 text-label" role="alert">
          {t(error)} <Button onClick={retry}>{t("Try again")}</Button>
        </div>
      )}
      {apps === null && !error && <AppTileSkeletons label={t("Loading published apps…")} />}
      {apps !== null && availabilityUnknown && (
        <p className="pubdir-empty" role="status">{t(installs.error ? "Installation unavailable" : "Checking this board…")}</p>
      )}
      {apps !== null && !availabilityUnknown && shown.length === 0 && !error && <p className="pubdir-empty">{t("No published apps match.")}</p>}
      {shown.length > 0 && <div className="apps-grid">
        {shown.map((app) => {
          const rows = installsByName.get(app.app) ?? [];
          const only = rows.length === 1 ? rows[0] : null;
          const installed = known && rows.length > 0;
          const hasUpdate = known && !installs.loading && only !== null &&
            canOpenInstall(only.state, only.removed) && app.installable &&
            typeof only.version === "string" && compareSemverVersions(app.version, only.version) === 1;
          const localized = localizedById.get(app.id);
          const requestCount = canInstall ? requestCounts?.[app.id] ?? 0 : 0;
          return <AppTile key={app.id}
            name={app.app}
            iconSrc={publicAppAssetUrl(app, app.listing.icon)}
            title={localized?.title ?? app.title}
            summary={localized?.tagline ?? app.listing.tagline ?? app.summary}
            version={`v${app.version}`}
            status={t(!known ? "Not checked" : hasUpdate ? "Update available" : installed ? "Installed" : "Not installed")}
            tone={hasUpdate ? "info" : installed ? "" : "muted"}
            href={catalogDetailHref(app.id, only?.install_id ?? null)}
            meta={requestCount > 0
              ? <span className="card-publisher">{requestCount === 1
                ? t("1 app request")
                : t("{count} app requests").replace("{count}", String(requestCount))}</span>
              : undefined}
          />;
        })}
      </div>}
      {(apps !== null || error !== null) && afterListings?.(publishedIds)}
    </section>
  );
}

/** What an install row claims for its catalogue locator: an id, nothing, or
 * an unreadable shape. A malformed locator is neither a match nor proof the
 * id is absent — it defers the miss verdict rather than inventing one. */
type RowCatalogue = { kind: "id"; id: string } | { kind: "none" } | { kind: "malformed" };
function rowCatalogue(row: InstallRef): RowCatalogue {
  const locator = row.catalogue;
  if (locator === null || locator === undefined) return { kind: "none" };
  if (typeof locator !== "object" || Array.isArray(locator) || typeof locator.id !== "string") return { kind: "malformed" };
  return { kind: "id", id: locator.id };
}

/** The catalogue record a failed public lookup may still stand for: only
 * installations whose recorded `catalogue.id` names this page's id (an exact
 * `?installation=` picks inside them — never another install). It carries no
 * published metadata, so no release/version check is offered. */
function LocalInstallPanel({ id, appError, onRetry, rows, installsError, onRetryInstalls, recordsUnreadable, installationParam, operator }: {
  id: string;
  appError: string | null;
  onRetry: () => void;
  rows: InstallRef[] | null;
  installsError: string | null;
  onRetryInstalls: () => void;
  recordsUnreadable: boolean;
  installationParam: string | null;
  operator: boolean;
}) {
  const { locale, t } = useLocale();
  const catalogued = (rows ?? []).filter((row) => {
    const claim = rowCatalogue(row);
    return claim.kind === "id" && claim.id === id;
  });
  const named = installationParam !== null ? catalogued.find((row) => row.install_id === installationParam) ?? null : null;
  const installParamMissing = installationParam !== null && rows !== null && named === null;
  // Only a claimant with a readable install_id may be chosen or linked.
  const chooser = installationParam === null && catalogued.length > 1
    ? catalogued.filter((row) => typeof row.install_id === "string")
    : null;
  const install = installationParam !== null ? named : catalogued.length === 1 ? catalogued[0] : null;
  // A claimant without a readable install_id stays a fact row — no Open,
  // Manage or chooser link can name it.
  const addressable = install !== null && typeof install.install_id === "string" ? install : null;
  const removed = addressable !== null && (addressable.state === "removed" ||
    (addressable.removed != null && addressable.removed !== 0));
  // A disabled or removed install has no openable route: offering Open there
  // sends the reader to "Unknown installation".
  const openable = addressable !== null && canOpenInstall(addressable.state, addressable.removed);
  const openHref = addressable && openable
    ? installationAppHref(rows?.filter((row) => row.state !== "removed"), addressable.install_id)
    : null;
  const titleSource = install ?? catalogued[0];
  const title = titleSource ? localizedAppTitle(titleSource, locale, t) : id;
  return (
    <article className="pub-detail" aria-label={title}>
      <p className="pub-back"><Link href="/apps/explore">{t("All published apps")}</Link></p>
      {appError !== null ? (
        <div className="err card px-4 py-3 mb-4 text-label" role="alert">
          {t(appError)} <Button onClick={onRetry}>{t("Try again")}</Button>
        </div>
      ) : (
        <p className="pub-note" role="status">{t("This app is not listed in the public directory.")}</p>
      )}
      {catalogued.length > 0 && (
        <aside className="pub-install-panel" aria-label={t("Installed app")}>
          <h2 className="pub-panel-title">{title}</h2>
          {installParamMissing && (
            <p className="pub-note" role="status">
              {t("The linked installation is not in this workspace.")}
            </p>
          )}
          {chooser && (
            <div className="pub-note" role="status">
              <p>
                {t("This app has more than one installation. Choose which one to review — none is picked for you.")}
              </p>
              <ul className="pub-chooser">
                {chooser.map((row) => (
                  <li key={row.install_id}>
                    <Link
                      replace
                      href={`/apps/catalog/${encodeURIComponent(id)}?${new URLSearchParams({ installation: row.install_id })}`}
                    >
                      {localizedAppTitle(row, locale, t)} · {row.version ?? "—"}
                      {row.project ? ` · ${row.project}` : ""}
                    </Link>
                  </li>
                ))}
              </ul>
            </div>
          )}
          {addressable && (
            <>
              <dl className="pub-facts">
                <div>
                  <dt>{t("Installed")}</dt>
                  <dd>{addressable.version ?? "—"}</dd>
                </div>
              </dl>
              {removed ? (
                <p className="pub-note" role="status">{t("This installation was removed and cannot be opened or changed here.")}</p>
              ) : (
                <div className="pub-actions">
                  <InstalledActions install={addressable} openHref={openHref} operator={operator} />
                </div>
              )}
            </>
          )}
          <p className="pub-caption">
            {t(removed ? "This removed installation is retained in the workspace." : "The installed copy stays usable. Published versions and update checks return when the catalogue answers.")}
          </p>
        </aside>
      )}
      {recordsUnreadable && (
        <p className="pub-note" role="status">
          {t("Some installed-app records could not be fully read — check again before assuming this app is absent.")}{" "}
          <Button size="sm" onClick={onRetryInstalls}>{t("Retry")}</Button>
        </p>
      )}
      {installsError && (
        <p className="pub-note" role="alert">
          {t("Installed apps could not be checked. Retry before installing.")}{" "}
          <Button size="sm" onClick={onRetryInstalls}>{t("Retry")}</Button>
        </p>
      )}
    </article>
  );
}

export function CatalogDetailSkeleton({ label }: { label: string }) {
  const { t } = useLocale();
  return <article className="pub-detail">
    <div className="pub-back"><Link href="/apps/explore">{t("All published apps")}</Link></div>
    <p className="sr-only" role="status">{label}</p>
    <div aria-hidden="true">
      <header className="pub-heading pub-skeleton-heading">
        <span className="app-skeleton" /><span className="app-skeleton" /><span className="app-skeleton" /><span className="app-skeleton" />
      </header>
      <div className="pub-layout">
        <div className="app-skeleton pub-skeleton-cover" />
        <div className="card pub-install-panel pub-skeleton-workspace">
          <span className="app-skeleton" /><span className="app-skeleton" /><span className="app-skeleton" />
        </div>
      </div>
    </div>
  </article>;
}

export function PublicAppDetail({ id, viewer, onResolved }: { id: string; viewer: Viewer; onResolved?: (found: boolean) => void }) {
  const { locale, t } = useLocale();
  const [app, setApp] = useState<PublicApp | null | undefined>(undefined);
  const [appError, setAppError] = useState<string | null>(null);
  const [appTick, setAppTick] = useState(0);
  const [versions, setVersions] = useState<PublicVersions | null>(null);
  const [versionsError, setVersionsError] = useState<string | null>(null);
  const [versionsTick, setVersionsTick] = useState(0);
  const installs = useBoardInstalls(viewer);
  const href = useHref();
  const params = new URLSearchParams(href.includes("?") ? href.slice(href.indexOf("?") + 1) : "");
  const versionParam = params.get("version");
  const installationParam = params.get("installation");
  const signedIn = viewer.operator !== null;
  const operator = viewer.operator === true && !viewer.readOnly;

  // A new catalogue id restarts the lookup; `appTick` is only the explicit
  // retry and keeps the failed answer (with any local install) on screen.
  useEffect(() => {
    setApp(undefined); setAppError(null);
    setVersions(null); setVersionsError(null);
  }, [id]);

  useEffect(() => {
    const controller = new AbortController();
    loadPublicApp(id, controller.signal)
      .then((row) => {
        if (controller.signal.aborted) return;
        setAppError(null);
        setApp(row);
        // A miss is not yet a verdict: a signed-in workspace may still hold
        // an install recorded against this catalogue id. The effect below
        // hands off to the retired-catalog detail only when it does not.
        if (row !== null) onResolved?.(true);
      })
      .catch((e: unknown) => {
        if (controller.signal.aborted) return;
        setAppError(e instanceof Error ? e.message : "Could not load the app.");
      });
    return () => controller.abort();
  }, [id, appTick]);

  useEffect(() => {
    if (!app) return;
    setVersions(null); setVersionsError(null);
    const controller = new AbortController();
    loadPublicVersions(app, controller.signal)
      .then((doc) => { if (!controller.signal.aborted) setVersions(doc); })
      .catch((e: unknown) => { if (!controller.signal.aborted) setVersionsError(e instanceof Error ? e.message : "The published versions didn't load."); });
    return () => controller.abort();
  }, [app, versionsTick]);

  /** Installations recorded against this catalogue id — the only records a
   * failed lookup may stand for. An install that never claimed this
   * catalogue entry is not offered in its place. */
  const catalogued = useMemo(
    () => (installs.rows ?? []).filter((row) => {
      const claim = rowCatalogue(row);
      return claim.kind === "id" && claim.id === id;
    }),
    [installs.rows, id],
  );
  /** Any unreadable locator defers the miss verdict: a malformed record
   * could be this app, so it is never counted as confirmed absence. */
  const recordsUnreadable = useMemo(
    () => (installs.rows ?? []).some((row) => rowCatalogue(row).kind === "malformed"),
    [installs.rows],
  );
  /** The workspace answer is still unread (first private read in flight). */
  const installsPending = signedIn && installs.rows === null && installs.error === null;
  /** Absence is confirmed only by a complete, readable private answer — a
   * guest's empty set, an errored read or a malformed record never counts. */
  const confirmedMiss =
    app === null &&
    !installsPending &&
    installs.error === null &&
    catalogued.length === 0 &&
    (!signedIn || (installs.rows !== null && !recordsUnreadable));

  // A public 404 hands off to the retired-catalog detail only once the
  // workspace's own records are settled and none claims this catalogue id;
  // a matching install keeps the page instead of being swallowed.
  useEffect(() => {
    if (confirmedMiss) onResolved?.(false);
  }, [confirmedMiss, onResolved]);

  if (app === null && installsPending) return <CatalogDetailSkeleton label={t("Checking this board…")} />;
  if (app === null || appError !== null) {
    if (confirmedMiss) return <p role="status">{t("No such app.")}</p>;
    return (
      <LocalInstallPanel
        id={id}
        appError={appError}
        onRetry={() => setAppTick((n) => n + 1)}
        rows={installs.rows}
        installsError={installs.error}
        onRetryInstalls={installs.retry}
        recordsUnreadable={recordsUnreadable}
        installationParam={installationParam}
        operator={operator}
      />
    );
  }
  if (app === undefined) return <CatalogDetailSkeleton label={t("Loading…")} />;

  // The same name, or the catalogue id recorded on the install — an
  // installation that claims neither is never treated as this app.
  const matching = (installs.rows ?? []).filter((row) => {
    if (row.name === app.app) return true;
    const claim = rowCatalogue(row);
    return claim.kind === "id" && claim.id === app.id;
  });
  const named = installationParam !== null ? matching.find((row) => row.install_id === installationParam) ?? null : null;
  const installParamMissing = installationParam !== null && installs.rows !== null && named === null;
  const chooser = installationParam === null && matching.length > 1 ? matching : null;
  const install = installationParam !== null ? named : matching.length === 1 ? matching[0] : null;
  const openHref =
    install && canOpenInstall(install.state, install.removed)
      ? installationAppHref(installs.rows?.filter((row) => row.state !== "removed"), install.install_id)
      : null;
  const { release, missing } = selectedRelease(versions, versionParam);

  const selectVersion = (version: string) => {
    if (version === versionParam) return;
    const next = new URLSearchParams(params);
    next.set("version", version);
    navigate(`/apps/catalog/${encodeURIComponent(app.id)}?${next}`, { replace: true });
  };

  const locListing = pickLocaleEntry(app.listing.i18n, locale);
  const displayTitle = localizedAppTitle(
    { title: app.title, i18n: app.i18n, listing: app.listing },
    locale,
    t,
  );
  const displaySummary = localizedAppSummary(
    { summary: app.summary, i18n: app.i18n, listing: app.listing },
    locale,
    t,
  );
  const displayIntro = localizedAppTagline(
    { tagline: app.listing.tagline, i18n: app.i18n, listing: app.listing },
    locale,
    t,
  ) || displaySummary;
  const displayDescription = locListing?.about ?? app.listing.description ?? displaySummary;
  const highlights = locListing?.can ?? app.listing.highlights ?? [];
  const accessNotes = extractAccessNoteEntries(locListing?.access_notes, app.listing.accessNotes);
  const assetPin = {
    id: app.id,
    version: release?.version ?? app.version,
    digest: release?.digest ?? app.digest,
  };
  const iconSrc = publicAppAssetUrl(assetPin, app.listing.icon);
  return (
    <article className="pub-detail" aria-label={displayTitle}>
      <p className="pub-back"><Link href="/apps/explore">{t("All published apps")}</Link></p>
      <header className="pub-hero">
        <AppGlyph name={app.app} iconSrc={iconSrc} title={displayTitle} size="xl" />
        <div className="pub-hero-copy">
          <div className="pub-hero-eyebrow">
            {app.listing.category && (
              <span className="pub-category">{localizedAppCategory(app.listing.category, locale)}</span>
            )}
            <span className="pub-publisher">
              {app.listing.publisher
                ? t("By {publisher}").replace("{publisher}", () => app.listing.publisher!)
                : app.app}
            </span>
            {app.publisherVerified === true ? (
              <span className="pub-verified">
                <svg aria-hidden="true" viewBox="0 0 16 16">
                  <path d="M8 1.5 13 3.6v4.1c0 3.2-2.1 5.6-5 6.8-2.9-1.2-5-3.6-5-6.8V3.6L8 1.5Z" />
                  <path d="m5.6 8.2 1.7 1.7 3.2-3.4" />
                </svg>
                {t("Verified publisher")}
              </span>
            ) : (
              <span className="pub-unverified">{t("Publisher not verified")}</span>
            )}
            {release && <span className="pub-ver-chip">v{release.version}</span>}
          </div>
          <h1 id="pub-title" tabIndex={-1}>{displayTitle}</h1>
          {displayIntro && <p className="pub-intro">{displayIntro}</p>}
        </div>
      </header>
      <div className="pub-layout">
        <div className="pub-story">
          <section className="card pub-card">
            <h2>{t("About this app")}</h2>
            <p className="pub-card-copy">{displayDescription}</p>
          </section>
          {app.listing.screenshots && app.listing.screenshots.length > 0 && (
            <ListingScreenshotsCard
              assetPin={assetPin}
              screenshots={app.listing.screenshots}
              appTitle={displayTitle}
            />
          )}
          {highlights.length > 0 && (
            <section className="card pub-card">
              <h2>{t("What you can do")}</h2>
              <ul className="pub-cap-grid">
                {highlights.map((item, idx) => (
                  <li key={`${idx}:${item}`} className="pub-cap-item">
                    <svg aria-hidden="true" viewBox="0 0 20 20"><path d="m4 10 4 4 8-9" /></svg>
                    <span>{item}</span>
                  </li>
                ))}
              </ul>
            </section>
          )}
          {(release?.release_notes || (versions?.releases.length ?? 0) > 1) && (
            <section className="card pub-card">
              <div className="pub-card-head">
                <h2>{t("What’s new")}</h2>
                {(versions?.releases.length ?? 0) > 1 ? (
                  <div className="pub-ver-pills" role="group" aria-label={t("Versions")}>
                    {(versions?.releases ?? []).slice(0, 5).map((item) => (
                      <button
                        key={item.version}
                        type="button"
                        className={item.version === release?.version ? "pub-ver-pill pub-ver-pill-active" : "pub-ver-pill"}
                        aria-pressed={item.version === release?.version}
                        onClick={() => selectVersion(item.version)}
                      >
                        v{item.version}
                      </button>
                    ))}
                  </div>
                ) : (
                  release && <span className="pub-release-label">v{release.version}</span>
                )}
              </div>
              {release?.release_notes && <p className="pub-card-copy">{release.release_notes}</p>}
            </section>
          )}
          {app.listing.setup && app.listing.setup.length > 0 && (
            <section className="card pub-card">
              <h2>{t("What you approve")}</h2>
              <ul className="pub-plain">
                {app.listing.setup.map((item) => (
                  <li key={item.slot}><b>{item.label}</b> — {item.help}</li>
                ))}
              </ul>
            </section>
          )}
          {((app.listing.stores && app.listing.stores.length > 0) || (accessNotes && accessNotes.length > 0)) && (
            <section className="card pub-card">
              <h2>{t("Your data")}</h2>
              {app.listing.stores && app.listing.stores.length > 0 && (
                <ul className="pub-plain">
                  {app.listing.stores.map((item) => <li key={item}>{item}</li>)}
                  {app.listing.personalData && <li><b>{t("Contains personal data.")}</b></li>}
                </ul>
              )}
              {accessNotes && accessNotes.length > 0 && (
                <>
                  <h3 className="pub-subhead">{t("Access notes")}</h3>
                  <ul className="pub-plain">{accessNotes.map(([slotKey, item]) => <li key={slotKey}>{item}</li>)}</ul>
                </>
              )}
              <p className="pub-shield">
                {t("Host keeps credentials private — apps receive only scoped handles, never raw tokens or secrets.")}
              </p>
            </section>
          )}
        </div>
        <ReleasePanel
          app={app}
          release={release}
          versions={versions}
          versionsError={versionsError}
          onRetryVersions={() => setVersionsTick((n) => n + 1)}
          install={install}
          installsReady={installs.rows !== null && !installs.loading}
          installsError={installs.error}
          onRetryInstalls={installs.retry}
          refreshInstalls={installs.refresh}
          onApplied={installs.accept}
          openHref={openHref}
          operator={operator}
          signedIn={viewer.operator !== null}
          chooser={chooser}
          installParamMissing={installParamMissing}
          onSelectVersion={selectVersion}
        />
      </div>
      {missing && versionParam && (
        <p className="pub-note" role="status">{t("{version} is not a published release here.").replace("{version}", versionParam)}</p>
      )}
    </article>
  );
}
