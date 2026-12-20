import { ApiError } from "../../lib/api";
import {
  parseGrantReceipt,
  parseMemberAccess,
  parseRevokeReceipt,
  type MemberAccess,
  type MemberAccessGrant,
  type RevokeReceipt,
} from "../explorer/memberAccess";
import {
  part,
  request,
  type CatalogCard,
  type FavoritesPayload,
  type HomeInstallation,
} from "./workspaceAppLifecycle";
import type {
  AccessDiff,
  CatalogueLocator,
  CommittedInstallation,
  CompatibilityReceipt,
  Installation,
} from "./workspaceAppsTypes";

/** `app_favorites_get` / `app_favorites_put` as the daemon sends them. */
interface DaemonFavorites {
  owner?: string; is_default?: boolean;
  favorites?: { install_id: string; position?: number; opened_at?: number | null }[];
}

function favoritesFromDaemon(raw: DaemonFavorites): FavoritesPayload {
  const rows = [...(raw.favorites ?? [])].sort((a, b) => (a.position ?? 0) - (b.position ?? 0));
  const recent = rows.filter((r) => typeof r.opened_at === "number")
    .sort((a, b) => (b.opened_at as number) - (a.opened_at as number)).map((r) => r.install_id);
  return { favorites: rows.map((r) => r.install_id), workspace_default: [], recent };
}

export interface InstallRequest {
  id: string; catalog_id: string; requested_by: string; at: number;
}

export type HostedAppRequestState = "not_requested" | "pending" | "installed";

async function hostedAppRequest(appId: string, submit = false): Promise<HostedAppRequestState> {
  const receipt = await request<unknown>(`/api/app-requests/${part(appId)}`, undefined, submit ? {} : undefined);
  const state = receipt && typeof receipt === "object" && "state" in receipt ? receipt.state : null;
  if (state === "pending" || state === "installed" || (!submit && state === "not_requested")) return state;
  throw new ApiError("Invalid app request status", 502);
}

/** The remove sheet's `remove-preview` payload. */
export interface RemovePreview {
  install_id: string; name: string; title: string;
  personal_data: boolean; generation: string; digest: string;
  keeps?: { data?: string };
}

/** The `install-check` receipt: what an install would admit, before it
 * writes anything (CAD-1186/1194). `catalogue`/`access_diff`/
 * `compatibility` ride the same daemon reply the upgrade proposal reports. */
export interface InstallCheck {
  schema: number; name: string; version: string; digest: string;
  files: string[]; committed: false; notes: string[];
  secret_warnings: { rule: string; line: number; column: number; redacted: string; severity: string }[];
  catalogue?: CatalogueLocator | null;
  access_diff?: AccessDiff;
  compatibility?: CompatibilityReceipt;
}

/** The upload transport's body: a flat `{path: utf8}` bundle map, or
 * (CAD-1942) a catalogue locator alone — the board fetches and verifies
 * that release itself — plus the selected release's expected digest. */
export type FilesUploadBody = { expected_digest?: string } & (
  | { files: Record<string, string>; catalogue?: never; replace_removed_private?: never }
  | { catalogue: CatalogueLocator; files?: never; replace_removed_private?: boolean }
);

/** An upgrade body is a `files` map, a legacy `source`, or (CAD-1942) a
 * catalogue locator alone whose release the board fetches — the same
 * closed shape `workspace_upgrade_transport` admits. */
export type UpgradeBody = {
  expected_digest: string; expected_generation: string;
  catalogue?: CatalogueLocator; catalogue_resolution?: "manual";
} & ({ files: Record<string, string> } | { source: string } | { catalogue: CatalogueLocator });

/** A files-mode upgrade check pins the install's recorded digest and the
 * catalog generation it was read under; a checked apply adds the new
 * bundle digest and a retained request id. */
export type UpgradeCheckBody = UpgradeBody;
export type UpgradeApplyBody = UpgradeBody & {
  expected_new_digest: string;
  request_id: string;
  automatic?: true;
  observed_approval?: "approved";
};

type HomeReadCoalescer = (
  authority: "operator" | "member" | "viewer",
  signal?: AbortSignal,
) => Promise<{ installations: HomeInstallation[] }>;

let homeReadCoalescer: HomeReadCoalescer | null = null;

export function setHomeReadCoalescer(coalescer: HomeReadCoalescer | null): void {
  homeReadCoalescer = coalescer;
}

export const appExplorer = {
  catalog: (signal?: AbortSignal) => request<{ catalog: CatalogCard[] }>("/api/app-catalog", signal),
  entry: (id: string, signal?: AbortSignal) => request<CatalogCard>(`/api/app-catalog/${part(id)}`, signal),
  home: (signal?: AbortSignal, authority?: "operator" | "member" | "viewer") =>
    authority && homeReadCoalescer
      ? homeReadCoalescer(authority, signal)
      : request<{ installations: HomeInstallation[] }>("/api/app-home", signal),
  favorites: async (signal?: AbortSignal) => favoritesFromDaemon(await request<DaemonFavorites>("/api/app-favorites", signal)),
  requests: (signal?: AbortSignal) =>
    request<{ requests: InstallRequest[]; request_counts?: Record<string, number> }>("/api/app-requests", signal),
  hostedRequestStatus: (appId: string) => hostedAppRequest(appId),
  requestHostedInstall: (appId: string) => hostedAppRequest(appId, true),
  /** CAD-1194: the read-only install proposal. `source` is a path or a
   * Git URL (`builtin:<catalog id>` is the retired source form and is
   * refused); the returned `digest` is the pin every install below must
   * carry. */
  installCheck: (source: string) => request<InstallCheck>("/api/app-installations/check", undefined, { source }),
  /** Install a checked source (a Git URL) — the workspace install route,
   * pinned to the checked digest so changed bytes are refused. */
  installSource: (source: string, expectedDigest: string) =>
    request<Installation>("/api/app-installations", undefined, { source, expected_digest: expectedDigest }),
  /** The guarded install check: the board stages the posted bundle, or the
   * catalogue release it fetches itself, and the daemon reports what it
   * would admit without writing anything. The reply's `digest` must equal
   * the release's. */
  uploadCheck: (body: FilesUploadBody, signal?: AbortSignal) =>
    request<InstallCheck>("/api/app-installations/upload/check", signal, body),
  /** The guarded install: the same bundle or catalogue locator, pinned to
   * the checked `expected_digest`. The reply is the committed installation
   * record. */
  upload: (body: FilesUploadBody, signal?: AbortSignal) =>
    request<CommittedInstallation>("/api/app-installations/upload", signal, body),
  gitCheck: (url: string) => request<CatalogCard>("/api/app-catalog/git-check", undefined, { url }),
  putFavorites: async (installIds: string[]) => favoritesFromDaemon(await request<DaemonFavorites>("/api/app-favorites", undefined, { install_ids: installIds })),
  putFavoritesDefault: async (installIds: string[]) => favoritesFromDaemon(await request<DaemonFavorites>("/api/app-favorites/default", undefined, { install_ids: installIds })),
  opened: (installId: string) => request<unknown>("/api/app-favorites/opened", undefined, { install_id: installId }),
  requestInstall: (catalogId: string) => request<InstallRequest>("/api/app-catalog/request", undefined, { catalog_id: catalogId }),
  dismissRequest: (id: string) => request<unknown>("/api/app-requests/dismiss", undefined, { id }),
  updateCheck: (installId: string) => request<{ has_update: boolean; digest: string; access_change?: { state: string; added?: string[]; removed?: string[] } }>(`/api/app-installations/${part(installId)}/update-check`, undefined, {}),
  automaticUpdates: (installId: string, signal?: AbortSignal) =>
    request<{ install_id: string; automatic: boolean }>(`/api/app-installations/${part(installId)}/automatic-updates`, signal),
  setAutomaticUpdates: (installId: string, automatic: boolean) =>
    request<{ install_id: string; automatic: boolean }>(`/api/app-installations/${part(installId)}/automatic-updates`, undefined, { automatic }),
  removePreview: (installId: string) => request<RemovePreview>(`/api/app-installations/${part(installId)}/remove-preview`, undefined, {}),
  remove: (installId: string, body: { expected_generation: string; expected_digest: string; request_id: string }) => request<unknown>(`/api/app-installations/${part(installId)}/remove`, undefined, body),
  restore: (installId: string) => request<{ restored: boolean; digest: string }>(`/api/app-installations/${part(installId)}/restore`, undefined, {}),
  hostedRemove: (installId: string) => request<unknown>(`/api/app-installations/${part(installId)}/remove`, undefined, undefined, true),
  hostedRestore: (installId: string) => request<unknown>(`/api/app-installations/${part(installId)}/restore`, undefined, undefined, true),
  /** CAD-2215: exact-conversation member access. The read is validated
   * before it reaches a screen, so a malformed answer is an error, not an
   * empty grant list. `members` is the daemon-verified live roster (or
   * null when this session cannot prove it); `grant_reason` is "" only
   * when a grant may proceed. */
  memberAccess: async (installId: string, signal?: AbortSignal): Promise<MemberAccess> =>
    parseMemberAccess(await request<unknown>(`/api/app-installations/${part(installId)}/member-access`, signal)),
  /** One exact member and one exact conversation; the pinned digest is the
   * one the operator reviewed. */
  grantMemberAccess: async (
    installId: string,
    body: { member_sub: string; conversation_id: string; expected_digest: string },
  ): Promise<MemberAccessGrant> =>
    parseGrantReceipt(await request<unknown>(`/api/app-installations/${part(installId)}/member-access`, undefined, body)),
  /** Revoke exactly that member from exactly that conversation. */
  revokeMemberAccess: async (
    installId: string,
    body: { member_sub: string; conversation_id: string },
  ): Promise<RevokeReceipt> =>
    parseRevokeReceipt(await request<unknown>(`/api/app-installations/${part(installId)}/member-access/revoke`, undefined, body)),
};
