import {
  isPlainJsonObject,
  parseAppDisplayI18n,
  parseListingDisplayI18n,
  type AppDisplayI18n,
  type ListingDisplayLocale,
} from "../workspace-apps/appLocale";
import type { Installation } from "../workspace-apps/workspaceApps";
import { sessionHeaders } from "../../lib/sessionKey";
import type { InstallLifecycleState } from "./installAccess";

export type PublicSetupItem = {
  slot: string;
  label: string;
  help: string;
};

export type PublicScreenshot = {
  file: string;
  caption?: string;
};

export type PublicListing = {
  tagline?: string;
  icon?: string;
  screenshots?: PublicScreenshot[];
  category?: string;
  tags?: string[];
  publisher?: string;
  description?: string;
  highlights?: string[];
  setup?: PublicSetupItem[];
  stores?: string[];
  personalData?: boolean;
  accessNotes?: string[];
  i18n?: Record<string, ListingDisplayLocale>;
};

export type PublicApp = {
  id: string;
  app: string;
  title: string;
  summary: string;
  version: string;
  listing: PublicListing;
  publisherVerified?: boolean;
  i18n?: AppDisplayI18n | null;
  digest: string | null;
  installable: boolean;
};

/** One row of the closed `/versions` document. `installable` and a null
 * `unavailableReason` must agree — the same pair the daemon requires. */
export type PublicRelease = {
  version: string;
  digest: string;
  installable: boolean;
  unavailableReason: string | null;
  release_notes: string | null;
};

/** The served versions document (exactly the four keys the daemon admits). */
export type PublicVersions = {
  app_id: string;
  app: string;
  recommended_version: string | null;
  releases: PublicRelease[];
};

/** The install rows a viewer may know: the operator's verified list, or a
 * member's readable `/api/app-home` rows (never privileged fields). */
export type InstallRef = Pick<
  Installation,
  "install_id" | "name" | "title" | "removed" | "catalogue"
> & Partial<Pick<Installation, "version" | "digest" | "catalog_generation" | "project_link" | "i18n" | "listing" | "source_kind">> & {
  project?: string;
  /** The tenant's lifecycle word; only an active row can open its app route. */
  state?: InstallLifecycleState;
};

const DIGEST = /^sha256:[0-9a-f]{64}$/;
const PUBLIC_ASSET_FILE = /^assets\/[A-Za-z0-9_-]+\.svg$/;
const MAX_PUBLIC_SCREENSHOTS = 10;
/** The proxy's admitted id and version token charsets — a stricter client
 * pattern would reject releases the closed catalogue serves. */
const CATALOG_ID = /^[A-Za-z0-9._-]{1,64}$/;
const VERSION_TOKEN = /^[A-Za-z0-9._+-]{1,40}$/;
const UNAVAILABLE_REASONS = new Set(["digest_unverified", "artifact_unavailable", "app_disabled", "release_disabled", "host_incompatible"]);

const FORBIDDEN_PUBLIC_KEYS = new Set(["cost", "price", "pricing", "artifact", "path", "__proto__", "prototype", "constructor"]);
const MAX_PUBLIC_SCAN_DEPTH = 32;
const MAX_PUBLIC_SCAN_NODES = 4096;

function hasUnsafePublicStructure(value: unknown, depth = 0, state = { nodes: 0 }): boolean {
  if (depth > MAX_PUBLIC_SCAN_DEPTH) return true;
  if (value === null || typeof value !== "object") return false;
  if (++state.nodes > MAX_PUBLIC_SCAN_NODES) return true;
  if (Array.isArray(value)) return value.some((item) => hasUnsafePublicStructure(item, depth + 1, state));
  if (!isPlainJsonObject(value)) return true;
  return Object.keys(value).some((k) => FORBIDDEN_PUBLIC_KEYS.has(k) || hasUnsafePublicStructure(value[k], depth + 1, state));
}

function listingOf(value: unknown): PublicListing | null {
  if (value === undefined || value === null) return {};
  if (!isPlainJsonObject(value)) return null;
  const row = value;
  const rawList = Array.isArray(row.can) ? row.can : Array.isArray(row.highlights) ? row.highlights : undefined;
  const highlights = rawList
    ? rawList.filter((item): item is string => typeof item === "string")
    : undefined;
  const tags = Array.isArray(row.tags)
    ? row.tags.filter((item): item is string => typeof item === "string")
    : undefined;
  const pubObj = isPlainJsonObject(row.publisher) ? row.publisher.name : row.publisher;
  const publisher = typeof pubObj === "string" && pubObj ? pubObj : undefined;
  const description = typeof row.about === "string" && row.about
    ? row.about
    : typeof row.description === "string" && row.description
      ? row.description
      : undefined;
  const tagline = typeof row.tagline === "string" && row.tagline ? row.tagline : undefined;
  const icon = typeof row.icon === "string" && PUBLIC_ASSET_FILE.test(row.icon) ? row.icon : undefined;
  const parsedScreenshots = Array.isArray(row.screenshots)
    ? row.screenshots
        .filter((s): s is Record<string, unknown> => isPlainJsonObject(s) && typeof s.file === "string" && PUBLIC_ASSET_FILE.test(s.file))
        .slice(0, MAX_PUBLIC_SCREENSHOTS)
        .map((s) => ({
          file: s.file as string,
          ...(typeof s.caption === "string" && s.caption.trim() ? { caption: s.caption.trim() } : {}),
        }))
    : [];
  const screenshots = parsedScreenshots.length > 0 ? parsedScreenshots : undefined;
  const setup = Array.isArray(row.setup)
    ? row.setup
        .filter((s): s is Record<string, unknown> => isPlainJsonObject(s))
        .filter((s) => typeof s.label === "string" && typeof s.help === "string")
        .map((s) => ({ slot: typeof s.slot === "string" ? s.slot : s.label as string, label: s.label as string, help: s.help as string }))
    : undefined;
  const dataObj = isPlainJsonObject(row.data) ? row.data : null;
  const stores = dataObj && Array.isArray(dataObj.stores)
    ? dataObj.stores.filter((item): item is string => typeof item === "string")
    : undefined;
  const personalData = dataObj && typeof dataObj.personal === "boolean" ? dataObj.personal : undefined;
  const accessObj = isPlainJsonObject(row.access_notes) ? row.access_notes : null;
  const accessNotes = accessObj
    ? Object.values(accessObj).filter((item): item is string => typeof item === "string" && !!item)
    : undefined;
  let i18n: Record<string, ListingDisplayLocale> | undefined;
  if (row.i18n !== undefined && row.i18n !== null) {
    const parsedListingI18n = parseListingDisplayI18n(row.i18n, { wire: true });
    if (!parsedListingI18n) return null;
    if (Object.keys(parsedListingI18n).length > 0) i18n = parsedListingI18n;
  }
  return {
    tagline,
    ...(icon ? { icon } : {}),
    ...(screenshots ? { screenshots } : {}),
    category: typeof row.category === "string" ? row.category : undefined,
    tags,
    publisher,
    description,
    highlights,
    setup,
    stores,
    personalData,
    accessNotes,
    ...(i18n ? { i18n } : {}),
  };
}

export function parsePublicApp(value: unknown): PublicApp | null {
  if (!isPlainJsonObject(value)) return null;
  const row = value;
  if (typeof row.installable !== "boolean") return null;
  if (typeof row.id !== "string" || !CATALOG_ID.test(row.id) || row.id.startsWith(".") || row.id.includes("..") || typeof row.app !== "string" || typeof row.title !== "string") return null;
  if (typeof row.summary !== "string" || typeof row.version !== "string") return null;
  if (row.digest !== null && (typeof row.digest !== "string" || !DIGEST.test(row.digest))) return null;
  if (row.installable && row.digest === null) return null;
  if (row.publisherVerified !== undefined && typeof row.publisherVerified !== "boolean") return null;
  if (hasUnsafePublicStructure(row)) return null;
  let parsedI18n: AppDisplayI18n | undefined;
  if (row.i18n !== undefined && row.i18n !== null) {
    const parsed = parseAppDisplayI18n(row.i18n, { wire: true });
    if (!parsed) return null;
    if (Object.keys(parsed).length > 0) parsedI18n = parsed;
  }
  const listing = listingOf(row.listing);
  if (!listing) return null;
  return {
    id: row.id,
    app: row.app,
    title: row.title,
    summary: row.summary,
    version: row.version,
    listing,
    ...(typeof row.publisherVerified === "boolean" ? { publisherVerified: row.publisherVerified } : {}),
    ...(parsedI18n ? { i18n: parsedI18n } : {}),
    digest: row.digest as string | null,
    installable: row.installable,
  };
}

/**
 * Pinned URL for a declared bundle SVG asset (`assets/<name>.svg`). Requires a
 * verified release digest; returns `undefined` for browse-only or invalid files.
 */
export function publicAppAssetUrl(
  app: Pick<PublicApp, "id" | "version" | "digest">,
  file: string | undefined,
): string | undefined {
  if (!file || !PUBLIC_ASSET_FILE.test(file) || !app.digest) return undefined;
  const query = new URLSearchParams({
    version: app.version,
    digest: app.digest,
    file,
  });
  return `/api/public-apps/${encodeURIComponent(app.id)}/asset?${query.toString()}`;
}

export function parsePublicList(body: unknown): PublicApp[] {
  if (!body || typeof body !== "object" || !("ok" in body) || body.ok !== true || !("data" in body)) throw new Error("The catalogue returned an invalid response.");
  const data = body.data;
  if (!data || typeof data !== "object" || !("apps" in data) || !Array.isArray(data.apps)) throw new Error("The catalogue returned an invalid response.");
  const apps: PublicApp[] = [];
  const ids = new Set<string>();
  for (const value of data.apps) {
    const app = parsePublicApp(value);
    if (!app) throw new Error("The catalogue returned an invalid app.");
    if (ids.has(app.id)) throw new Error("The catalogue returned duplicate apps.");
    ids.add(app.id);
    apps.push(app);
  }
  return apps;
}

function releaseOf(value: unknown): PublicRelease {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("The catalogue returned an invalid release.");
  const row = value as Record<string, unknown>;
  if (typeof row.version !== "string" || !VERSION_TOKEN.test(row.version)) throw new Error("The catalogue returned an invalid release.");
  if (typeof row.digest !== "string" || !DIGEST.test(row.digest)) throw new Error("The catalogue returned an invalid release.");
  if (typeof row.installable !== "boolean") throw new Error("The catalogue returned an invalid release.");
  const reason = row.unavailableReason;
  if (reason !== null && (typeof reason !== "string" || !UNAVAILABLE_REASONS.has(reason))) throw new Error("The catalogue returned an invalid release.");
  if (row.installable !== (reason === null)) throw new Error("The catalogue returned an invalid release.");
  const notes = row.release_notes;
  if (notes !== null && typeof notes !== "string") throw new Error("The catalogue returned an invalid release.");
  return {
    version: row.version,
    digest: row.digest,
    installable: row.installable,
    unavailableReason: reason as string | null,
    release_notes: notes as string | null,
  };
}

/** The served shape is exactly `app_id`/`app`/`recommended_version`/`releases`
 * — the same closed document the daemon's eligibility check admits. */
export function parsePublicVersions(body: unknown, id: string, app: string): PublicVersions {
  if (!body || typeof body !== "object" || Array.isArray(body)) throw new Error("The catalogue returned invalid versions.");
  const row = body as Record<string, unknown>;
  if (Object.keys(row).length !== 4) throw new Error("The catalogue returned invalid versions.");
  if (row.app_id !== id || row.app !== app) throw new Error("The catalogue returned versions for another app.");
  if (row.recommended_version !== null && (typeof row.recommended_version !== "string" || !VERSION_TOKEN.test(row.recommended_version))) throw new Error("The catalogue returned invalid versions.");
  if (!Array.isArray(row.releases) || row.releases.length > 500) throw new Error("The catalogue returned invalid versions.");
  const releases = row.releases.map(releaseOf);
  const names = new Set(releases.map((item) => item.version));
  if (names.size !== releases.length) throw new Error("The catalogue returned conflicting releases.");
  if (row.recommended_version !== null && !names.has(row.recommended_version)) throw new Error("The catalogue returned invalid versions.");
  return {
    app_id: row.app_id,
    app: row.app,
    recommended_version: row.recommended_version as string | null,
    releases,
  };
}

async function boardGet(path: string, signal: AbortSignal): Promise<Response> {
  try {
    return await fetch(path, {
      credentials: "same-origin",
      cache: "no-store",
      signal,
      headers: { "X-Cadence-Board": "1", ...sessionHeaders() },
    });
  } catch (error) {
    if (signal.aborted) throw error;
    throw new Error("The public directory didn't load.");
  }
}

export async function loadPublicApps(signal: AbortSignal): Promise<PublicApp[]> {
  const response = await boardGet("/api/public-apps", signal);
  if (!response.ok) throw new Error("The public directory didn't load.");
  return parsePublicList(await response.json());
}

export async function loadPublicApp(id: string, signal: AbortSignal): Promise<PublicApp | null> {
  const response = await boardGet(`/api/public-apps/${encodeURIComponent(id)}`, signal);
  if (response.status === 404) return null;
  if (!response.ok) throw new Error("The public app didn't load.");
  const body = await response.json() as { ok?: unknown; data?: { app?: unknown } };
  const app = body.ok === true ? parsePublicApp(body.data?.app) : null;
  if (!app || app.id !== id) throw new Error("The catalogue returned an invalid app.");
  return app;
}

export async function loadPublicVersions(app: PublicApp, signal: AbortSignal): Promise<PublicVersions> {
  const response = await boardGet(`/api/public-apps/${encodeURIComponent(app.id)}/versions`, signal);
  if (!response.ok) throw new Error("The published versions didn't load.");
  return parsePublicVersions(await response.json(), app.id, app.app);
}

/** A requested release or the directory's explicit recommendation.
 * Missing metadata never chooses a different release for the user. */
export function selectedRelease(versions: PublicVersions | null, requested: string | null): { release: PublicRelease | null; missing: boolean } {
  if (versions === null) return { release: null, missing: false };
  const releases = versions.releases;
  const byVersion = (version: string | null) => releases.find((item) => item.version === version) ?? null;
  if (requested !== null) return { release: byVersion(requested), missing: byVersion(requested) === null };
  if (versions.recommended_version) {
    const rec = byVersion(versions.recommended_version);
    if (rec?.installable) return { release: rec, missing: false };
  }
  return { release: null, missing: false };
}
