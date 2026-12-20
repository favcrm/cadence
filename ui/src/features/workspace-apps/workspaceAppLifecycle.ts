import { ApiError } from "../../lib/api";
import { privateFetch, privateReadsAllowed, withPrivateOperation } from "../../lib/privateSession";
import { sessionHeaders } from "../../lib/sessionKey";
import type { AppDisplayI18n, ListingDisplayLocale } from "./appLocale";
import type { ScreenNavigation } from "./screen/screenProtocol";
import { appResponseError } from "./workspaceAppsParsers";
import type { CatalogueLocator, Installation, Listing, ListingData, SetupStep } from "./workspaceAppsTypes";

export const part = encodeURIComponent;

/** Reads are abortable and uncached so receipts never outlive an operator session. */
export async function request<T>(
  path: string,
  signal?: AbortSignal,
  body?: object,
  postEmpty = false,
  methodOverride?: "GET" | "POST" | "PUT",
): Promise<T> {
  return withPrivateOperation(async (operation) => {
    const read = methodOverride ? methodOverride === "GET" : body === undefined && !postEmpty;
    const response = await privateFetch(path, {
      method: methodOverride ?? (read ? "GET" : "POST"),
      credentials: "same-origin", cache: "no-store",
      headers: read ? sessionHeaders() : {
        "Content-Type": "application/json", "X-Cadence-Board": "1", ...sessionHeaders(),
      },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    }, operation);
    operation.assertCurrent();
    const value = await response.json().catch(() => null);
    operation.assertCurrent();
    if (!response.ok) throw appResponseError(response, value);
    if (value === null) throw new ApiError("The server returned an invalid app receipt", 502);
    return value as T;
  }, signal);
}

// ---------- CAD-1129: the apps Explorer lifecycle & catalog types ----------

/** Fired after an install, remove or restore so the sidebar's app list
 * re-reads at once instead of waiting for the next navigation. */
export const APPS_CHANGED_EVENT = "cadence:apps-changed";

type AppsChangedListener = (change?: Installation) => void;
const appsChangedListeners = new Set<AppsChangedListener>();

export function onAppsChanged(listener: AppsChangedListener): () => void {
  appsChangedListeners.add(listener);
  return () => { appsChangedListeners.delete(listener); };
}

function replaceHostedRow<T extends { install_id: string }>(rows: T[] | null, change: Installation, project: (row: T) => T | null): T[] | null {
  const index = rows?.findIndex((row) => row.install_id === change.install_id) ?? -1;
  if (!rows || index < 0) return rows;
  const next = rows.slice();
  const row = project(next[index]);
  if (row === null) next.splice(index, 1);
  else next[index] = row;
  return next;
}

/** Apply only the verified lifecycle fields to a previously observed row. */
export function applyHostedLifecycleToList(rows: Installation[] | null, change: Installation): Installation[] | null {
  return replaceHostedRow(rows, change, (row) => {
    // A concurrent replacement is not a restore of the retained package.
    // Drop its stale launch metadata until the normal list read verifies it.
    if (typeof change.digest === "string" && change.digest !== row.digest) return null;
    return {
      ...row, state: change.state, executable: change.executable, removed_at: change.removed_at, restore_until: change.restore_until,
    };
  });
}

export function applyHostedLifecycleToHome(rows: HomeInstallation[] | null, change: Installation): HomeInstallation[] | null {
  return replaceHostedRow(rows, change, (row) => ({
    ...row,
    restore_until: change.restore_until,
    attention: change.state === "removed"
      ? { state: "removed", message: "Removed", action: "restore", count: 0 }
      : change.state === "disabled"
        ? { state: "off", message: "Disabled", action: "restore", count: 0 }
        : { state: "ok", message: null, action: null, count: 0 },
  }));
}

export function hostedLifecycleFromEvent(event: Event): Installation | undefined {
  return (event as CustomEvent<Installation | undefined>).detail;
}

export function publishHostedLifecycle(change: Installation): void {
  if (!privateReadsAllowed()) return;
  appsChanged(change);
}

export function notifyAppsChanged(): void {
  appsChanged();
}

export function appsChanged(change?: Installation): void {
  for (const listener of appsChangedListeners) listener(change);
  try {
    window.dispatchEvent(change ? new window.CustomEvent(APPS_CHANGED_EVENT, { detail: change }) : new Event(APPS_CHANGED_EVENT));
  } catch { /* no window in a test */ }
}

const CANONICAL_SEMVER = /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/;
const SAFE_CATALOG_ID = /^[A-Za-z0-9._-]{1,64}$/;

/** Numeric semver compare; `null` when either side is not plain `X.Y.Z`. */
export function compareSemverVersions(a: string, b: string): number | null {
  if (!CANONICAL_SEMVER.test(a) || !CANONICAL_SEMVER.test(b)) return null;
  const left = a.split(".").map(BigInt);
  const right = b.split(".").map(BigInt);
  for (let i = 0; i < 3; i += 1) {
    if (left[i] > 18446744073709551615n || right[i] > 18446744073709551615n) return null;
  }
  for (let i = 0; i < 3; i += 1) {
    if (left[i] !== right[i]) return left[i] < right[i] ? -1 : 1;
  }
  return 0;
}

export type CatalogUpdateHint = {
  catalogId: string;
  latestVersion: string;
  digest: string | null;
};

export function isSafeCatalogId(id: string | null | undefined): id is string {
  return typeof id === "string" && SAFE_CATALOG_ID.test(id) && !id.startsWith(".") && !id.includes("..");
}

export function catalogUpdateHref(catalogId: string, installId: string): string {
  return `/apps/catalog/${encodeURIComponent(catalogId)}?${new URLSearchParams({ installation: installId })}`;
}

/**
 * Derive actionable marketplace update hints keyed by `install_id`. Requires a
 * strictly newer SemVer (`compareSemverVersions === 1`) when the installed version
 * is known so every hint opens a real update action in the catalog panel.
 */
export function pendingCatalogUpdates(
  cards: readonly CatalogCard[] | null | undefined,
  installed?: readonly {
    install_id: string;
    version?: string | null;
    state?: string | null;
    attention?: { state: string };
  }[] | null,
): Map<string, CatalogUpdateHint> {
  const updates = new Map<string, CatalogUpdateHint>();
  if (!cards?.length) return updates;
  const byInstall = installed?.length
    ? new Map(installed.map((row) => [row.install_id, row]))
    : null;
  for (const card of cards) {
    if (
      card.update_available !== true ||
      card.retired === true ||
      card.state === "removed" ||
      card.state === "off" ||
      !isSafeCatalogId(card.id) ||
      typeof card.install_id !== "string" ||
      !card.install_id ||
      typeof card.version !== "string" ||
      compareSemverVersions(card.version, card.version) !== 0
    ) {
      continue;
    }
    const row = byInstall?.get(card.install_id);
    if (row) {
      const attState = row.attention?.state;
      if (
        row.state === "removed" ||
        row.state === "disabled" ||
        row.state === "off" ||
        attState === "removed" ||
        attState === "off"
      ) {
        continue;
      }
      if (typeof row.version === "string" && row.version.length > 0) {
        if (compareSemverVersions(card.version, row.version) !== 1) continue;
      }
    }
    updates.set(card.install_id, {
      catalogId: card.id,
      latestVersion: card.version,
      digest: typeof card.digest === "string" ? card.digest : null,
    });
  }
  return updates;
}

/** One catalog card. The built-in catalog is retired (CAD-1422): a
 *  daemon row is a tombstone (`retired`, `retired_reason`) for a
 *  catalog id a historical install or open request still names; the
 *  only live card is the operator's checked Git entry. */
export interface CatalogCard {
  id: string; source_kind: "builtin" | "git"; name: string; title: string;
  version?: string; tagline?: string; digest?: string; trust: "cadence" | "unreviewed";
  /** CAD-1422: the built-in source is retired — `retired_reason` says why. */
  retired?: boolean; retired_reason?: string;
  state?: "available" | "installed" | "off" | "requested" | "removed";
  install_id?: string; removed?: boolean; restorable?: boolean; requested_by_me?: boolean; request_count?: number;
  update_available?: boolean; featured?: boolean;
  /** Git check's resolved repository and commit. */
  source_url?: string; commit?: string; dir?: string;
  listing?: Listing;
  access?: { icon: string; title: string; sentence: string; chip?: unknown; note?: string }[];
  never?: string;
  about?: string; can?: string[]; screenshots?: { file: string; caption?: string }[];
  setup?: SetupStep[]; data?: ListingData; access_notes?: Record<string, string>;
  i18n?: Record<string, ListingDisplayLocale> | null;
  changes?: { version: string; notes: string[]; keeps?: string }[];
}

/** The Apps home's one row per live install (CAD-1129 H3). */
export interface HomeInstallation {
  install_id: string; name: string; title: string;
  /** Legacy project association, when the install has one — two
   *  same-name installs keep it visible so a reader can tell them
   *  apart (the old `/apps` list's `Project:` chip). */
  project?: string;
  tagline?: string; icon?: string;
  navigation?: ScreenNavigation | null;
  screen_launch_tag?: string | null;
  i18n?: AppDisplayI18n | null;
  /** The readable manifest record, when the row carries one: the
   *  installed version, the bundle's own listing copy and the recorded
   *  catalogue locator (null/absent on a path or Git install). */
  version?: string; listing?: Listing | null; catalogue?: CatalogueLocator | null;
  source_kind?: "private" | null;
  restore_until?: number | null;
  attention: {
    state: "ok" | "setup" | "update" | "off" | "attention" | "removed";
    message: string | null; action: string | null; count: number;
  };
}

/** The pinned apps as the board uses them: install ids in pin order, and
 * the same ids by most recently opened. */
export interface FavoritesPayload {
  favorites: string[]; workspace_default: string[]; recent: string[];
}
