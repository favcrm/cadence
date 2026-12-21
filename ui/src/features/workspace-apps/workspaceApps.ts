import { ApiError } from "../../lib/api";
import { sessionHeaders } from "../../lib/sessionKey";
import { onPrivateReadsPaused, privateFetch, privateReadsAllowed, privateSessionGeneration, withPrivateOperation } from "../../lib/privateSession";
import type { Agent } from "../../lib/types";
import { parseCatalogGrant, parseCatalogTools, type CatalogEffect } from "./platformCatalog";
import {
  part,
  request,
} from "./workspaceAppLifecycle";
import {
  type UpgradeApplyBody,
  type UpgradeCheckBody,
} from "./workspaceAppExplorer";
import {
  coalesceInFlightRead,
  createWorkspaceAppsSnapshotReaders,
  installationListReads,
} from "./workspaceAppsCache";
import type {
  AppBinding,
  AppContext,
  AppEffect,
  BindingCreate,
  CapabilityQuote,
  CommittedInstallation,
  Connection,
  CreateRun,
  ImageAsset,
  ImageReceipt,
  Installation,
  InstallTeam,
  PlatformToolRequest,
  SourceReceipt,
  StartRun,
  TextArtifact,
  ToolReceipt,
  UpgradeProposal,
  WorkspaceOutbox,
  WorkspaceRun,
} from "./workspaceAppsTypes";
import {
  ORIGINAL_MEDIA_BYTES_MAX,
  ORIGINAL_MEDIA_TIMEOUT_MS,
  ORIGINAL_MIME,
  appAgentSelection,
  appAutonomyPolicy,
  appResponseError,
  parseAgentProfileSummaries,
  parseStandingGrant,
  platformToolRequest,
  type AgentProfileSummary,
  type AppAgentSelection,
  type AppAutonomyPolicy,
  type AppStandingGrant,
  type PublishDestination,
} from "./workspaceAppsParsers";

export type { Agent };
export type {
  AccessDiff,
  ActionMapping,
  AppBinding,
  AppContext,
  AppEffect,
  ArtifactReceipt,
  BindingChange,
  BindingDrift,
  CapabilityQuote,
  CatalogueLocator,
  CommittedInstallation,
  CompatibilityCheck,
  CompatibilityReceipt,
  Connection,
  CreateRun,
  DeclaredView,
  DeclaredViewCard,
  DeclaredViewCardAction,
  DeclaredViewCardActionRun,
  DeclaredViewCardActionStyle,
  DeclaredViewCardField,
  DeclaredViewCardIcon,
  ImageAsset,
  ImageReceipt,
  Installation,
  InstallTeam,
  Listing,
  ListingData,
  PlatformToolRequest,
  SetupStep,
  SlotDeclaration,
  SourcePost,
  SourceReceipt,
  StartRun,
  TextArtifact,
  ToolReceipt,
  UpgradeProposal,
  WorkspaceOutbox,
  WorkspaceRun,
} from "./workspaceAppsTypes";
export { ORIGINAL_MEDIA_BYTES_MAX };
export type {
  AgentProfileSummary,
  AppAgentSelection,
  AppAutonomyPolicy,
  AppStandingGrant,
  PublishDestination,
};

export {
  APPS_CHANGED_EVENT,
  applyHostedLifecycleToHome,
  applyHostedLifecycleToList,
  catalogUpdateHref,
  compareSemverVersions,
  hostedLifecycleFromEvent,
  isSafeCatalogId,
  notifyAppsChanged,
  pendingCatalogUpdates,
  publishHostedLifecycle,
} from "./workspaceAppLifecycle";
export type {
  CatalogCard,
  CatalogUpdateHint,
  FavoritesPayload,
  HomeInstallation,
} from "./workspaceAppLifecycle";
export { appExplorer } from "./workspaceAppExplorer";
export type {
  FilesUploadBody,
  HostedAppRequestState,
  InstallCheck,
  InstallRequest,
  RemovePreview,
  UpgradeApplyBody,
  UpgradeBody,
  UpgradeCheckBody,
} from "./workspaceAppExplorer";

/** Keep child-facing manifest aliases out of operator identity fields on RPC. */
function toolActionBody<T extends { alias: string }>(body: T): Omit<T, "alias"> & { tool_alias: string } {
  const { alias, ...fields } = body;
  if ("tool_alias" in fields) throw new Error("tool_alias is host-owned request data");
  return { ...fields, tool_alias: alias };
}
const installation = (id: string) => `/api/app-installations/${part(id)}`;
const run = (id: string) => `/api/app-runs/${part(id)}`;
const effect = (id: string) => `/api/app-effects/${part(id)}`;

/** Reads are abortable and uncached so receipts never outlive an operator session. */

/** Read a response body, refusing (and cancelling) past the byte bound or a Content-Length mismatch. */
async function readBounded(response: Response): Promise<ArrayBuffer> {
  const invalid = () => new ApiError("The server returned an invalid original image", 502);
  const declared = response.headers.get("Content-Length");
  if (declared !== null && (!/^\d+$/.test(declared) || Number(declared) > ORIGINAL_MEDIA_BYTES_MAX)) throw invalid();
  const reader = response.body?.getReader();
  if (!reader) throw invalid();
  const chunks: Uint8Array[] = [];
  let total = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      total += value.byteLength;
      if (total > ORIGINAL_MEDIA_BYTES_MAX) { await reader.cancel().catch(() => {}); throw invalid(); }
      chunks.push(value);
    }
  } finally {
    reader.releaseLock();
  }
  if (declared !== null && Number(declared) !== total) throw invalid();
  const out = new Uint8Array(total);
  let at = 0;
  for (const chunk of chunks) { out.set(chunk, at); at += chunk.byteLength; }
  return out.buffer as ArrayBuffer;
}

export const workspaceApps = {
  appAutonomy: async (app: string, signal?: AbortSignal): Promise<AppAutonomyPolicy> => {
    const value = await request<unknown>(`/api/apps/${encodeURIComponent(app)}/autonomy`, signal);
    return appAutonomyPolicy(value);
  },
  setAppAutonomy: async (
    app: string,
    body: { read_only?: boolean; tier1_auto_apply?: boolean; if_rev?: number },
    signal?: AbortSignal,
  ): Promise<AppAutonomyPolicy> => {
    const updated = appAutonomyPolicy(
      await request<unknown>(
        `/api/apps/${encodeURIComponent(app)}/autonomy`,
        signal,
        body,
        false,
        "PUT",
      ),
    );
    const expectedApp = app === "*" ? "_all" : app;
    if (
      updated.app !== expectedApp ||
      (body.read_only !== undefined && updated.read_only !== body.read_only) ||
      (body.tier1_auto_apply !== undefined && updated.tier1_auto_apply !== body.tier1_auto_apply)
    ) {
      throw new ApiError("The app autonomy change could not be verified", 502);
    }
    return updated;
  },
  listAppGrants: async (app: string, signal?: AbortSignal): Promise<AppStandingGrant[]> => {
    const value = await request<unknown>(`/api/apps/${encodeURIComponent(app)}/grants`, signal);
    if (typeof value !== "object" || value === null || !("grants" in value) || !Array.isArray(value.grants)) {
      throw new ApiError("The server returned an invalid standing grants response", 502);
    }
    return value.grants.map(parseStandingGrant).filter((item): item is AppStandingGrant => item !== null);
  },
  revokeAppGrant: async (app: string, grantId: string, signal?: AbortSignal): Promise<AppStandingGrant | null> => {
    const value = await request<unknown>(
      `/api/apps/${encodeURIComponent(app)}/grants/${encodeURIComponent(grantId)}/revoke`,
      signal,
      undefined,
      true,
    );
    if (typeof value === "object" && value !== null && "grant" in value) {
      return parseStandingGrant((value as { grant: unknown }).grant);
    }
    return null;
  },
  appAgent: async (id: string, signal?: AbortSignal) => {
    const value = await request<unknown>(`${installation(id)}/agent`, signal);
    if (typeof value !== "object" || value === null || !("stale" in value) || typeof value.stale !== "boolean")
      throw new ApiError("The server returned an invalid app agent selection", 502);
    return appAgentSelection(value, id, value.stale);
  },
  setAppAgent: async (id: string, previous: AppAgentSelection, profileId: string | null, signal?: AbortSignal) => {
    const selected = appAgentSelection(await request<unknown>(`${installation(id)}/agent`, signal, {
      expected_digest: previous.digest, expected_revision: previous.revision, profile_id: profileId,
    }), id, false);
    if (selected.digest !== previous.digest || selected.revision !== previous.revision + 1 ||
      (selected.agent?.id ?? null) !== profileId)
      throw new ApiError("The app agent change could not be verified", 502);
    return selected;
  },
  activeAgentProfileSummaries: async (signal?: AbortSignal): Promise<AgentProfileSummary[]> =>
    parseAgentProfileSummaries(await request<unknown>("/api/agent-profiles", signal)),
  activeAgentProfiles: async (signal?: AbortSignal) => {
    const summaries = parseAgentProfileSummaries(await request<unknown>("/api/agent-profiles", signal));
    const profiles = new Map<string, string>();
    for (const profile of summaries) {
      if (profile.status !== "active") continue;
      profiles.set(profile.id, profile.name);
    }
    return profiles;
  },
  /** CAD-1290: the host-composed AgenticOS connect link; `hosted:false` on a local board.
   *  `inlineConsent` is forwarded only when the board's own consent read proves the central
   *  capability exists, so an older daemon never receives a field it does not accept. */
  connectLink: (id: string, returnTo: string, signal?: AbortSignal, toolkit?: string, inlineConsent?: boolean) =>
    request<{ hosted: boolean; url?: string; unavailable?: boolean }>(`${installation(id)}/publishing/connect-link`, signal, { return_to: returnTo, ...(toolkit ? { toolkit } : {}), ...(inlineConsent ? { inline_consent: true } : {}) }),
  /** The owner-scoped publishing consent read. Its shape is the host's contract with the board:
   *  `{available, consents:[{destination_id, toolkit, state:"allowed"|"none"}]}`; an older board
   *  answers 404 and the caller treats that as unavailable, never as "no consent". */
  consentStatus: (id: string, signal?: AbortSignal) =>
    request<unknown>(`${installation(id)}/publishing/consent`, signal),
  /** Ask the board to record the owner's consent for the account this install publishes to. */
  consentAllow: (id: string, body: { destination_id: string }) =>
    request<unknown>(`${installation(id)}/publishing/consent`, undefined, body),
  destinations: (id: string, signal?: AbortSignal) =>
    request<{ unavailable: boolean; destinations: PublishDestination[] }>(`${installation(id)}/publishing/destinations`, signal),
  useDestination: (id: string, body: { destination_id: string; toolkit?: string; timezone?: string; request_id?: string; expected_revision?: number; context_id?: string }) =>
    request<{ binding: AppBinding }>(`${installation(id)}/publishing/use`, undefined, body),
  /** CAD-1939: retire one binding (one destination) at the revision the caller read. */
  revokeBinding: (id: string, bindingId: string, expectedRevision: number) =>
    request<{ binding: AppBinding }>(`${installation(id)}/bindings/${part(bindingId)}/revoke`, undefined, { expected_revision: expectedRevision }),
  platformToolRequests: async (id: string, digest: string, signal?: AbortSignal): Promise<PlatformToolRequest[] | null> => {
    let value: unknown;
    try {
      value = await request<unknown>(`${installation(id)}/platform-tool-requests`, signal);
    } catch (error) {
      // Older boards have no route; an installation-specific 404 remains an error.
      if (error instanceof ApiError && (error.status === 501 ||
        (error.status === 404 && /^(404(?: Not Found)?|not found)$/i.test(error.message)))) return null;
      throw error;
    }
    if (!value || typeof value !== "object" || !("requests" in value) || !Array.isArray(value.requests))
      throw new ApiError("Invalid tool access requests", 502);
    const rows = value.requests.map((row: unknown) => platformToolRequest(row, id));
    if (rows.some((row: PlatformToolRequest) => row.state !== "pending"))
      throw new ApiError("Invalid tool access requests", 502);
    if (rows.some((row: PlatformToolRequest) => row.bundle_digest !== digest))
      throw new ApiError("App changed while loading tool access requests", 409, { code: "installation_stale" });
    return rows;
  },
  decidePlatformToolRequest: async (target: PlatformToolRequest, decision: "approve" | "deny") => {
    const value = await request<unknown>(`${installation(target.install_id)}/platform-tool-requests/${part(target.id)}/decision`, undefined, { decision });
    if (!value || typeof value !== "object" || !("request" in value)) throw new ApiError("Invalid tool access decision", 502);
    const row = platformToolRequest(value.request, target.install_id);
    if (row.id !== target.id || row.slot !== target.slot ||
        row.bundle_digest !== target.bundle_digest || row.tool_slug !== target.tool_slug ||
        row.state !== (decision === "approve" ? "approved" : "denied"))
      throw new ApiError("Invalid tool access decision", 502);
    return row;
  },
  platformTools: async (id: string, slot: string, effect: CatalogEffect, signal?: AbortSignal) => {
    const query = new URLSearchParams({ slot });
    return parseCatalogTools(await request<unknown>(`${installation(id)}/platform-tools?${query}`, signal), effect);
  },
  bindPlatformTool: async (id: string, body: { slot: string; tool_slug: string; expected_digest: string; request_id: string; connection_id?: string }, effect: CatalogEffect) =>
    parseCatalogGrant(await request<unknown>(`${installation(id)}/platform-tools/bind`, undefined, body), {
      installId: id, digest: body.expected_digest, slot: body.slot, slug: body.tool_slug, effect,
      ...(body.connection_id === undefined ? {} : { connectionId: body.connection_id }),
    }),
  revokePlatformTool: async (id: string, bindingId: string, revision: number, expected: { digest: string; slot: string; slug: string; effect: CatalogEffect; connectionId?: string }) => {
    const receipt = parseCatalogGrant(await request<unknown>(`${installation(id)}/bindings/${part(bindingId)}/revoke`, undefined, { expected_revision: revision }), { installId: id, ...expected });
    if (receipt.id !== bindingId || receipt.state !== "revoked" || receipt.revision !== revision + 1)
      throw new ApiError("The tool revocation could not be verified.", 502);
    return receipt;
  },
  installations: (signal?: AbortSignal, shared = false) => shared
    ? coalesceInFlightRead(installationListReads, "operator", (sharedSignal) => request<Installation[]>("/api/app-installations", sharedSignal), signal)
    : request<Installation[]>("/api/app-installations", signal),
  detail: (id: string, signal?: AbortSignal) => request<Installation>(installation(id), signal),
  upgradeCheck: (id: string, body: UpgradeCheckBody, signal?: AbortSignal) =>
    request<UpgradeProposal>(`${installation(id)}/upgrade/check`, signal, body),
  upgrade: (id: string, body: UpgradeApplyBody, signal?: AbortSignal) =>
    request<CommittedInstallation>(`${installation(id)}/upgrade`, signal, body),
  contexts: async (id: string, signal?: AbortSignal) => (await request<{ contexts: AppContext[] }>(`${installation(id)}/contexts`, signal)).contexts,
  bindings: async (id: string, contextId?: string, signal?: AbortSignal) => (await request<{ bindings: AppBinding[] }>(contextId ? `${installation(id)}/contexts/${part(contextId)}/bindings` : `${installation(id)}/bindings`, signal)).bindings,
  connections: async (signal?: AbortSignal) => (await request<{ connections: Connection[] }>("/api/connections", signal)).connections,
  agents: async (signal?: AbortSignal) => (await request<{ agents: Agent[] }>("/api/agents", signal)).agents,
  runs: async (id: string, contextId?: string, signal?: AbortSignal) => {
    const query = new URLSearchParams({ install_id: id });
    if (contextId) query.set("context_id", contextId);
    return (await request<{ runs: WorkspaceRun[] }>(`/api/app-runs?${query}`, signal)).runs;
  },
  effects: async (id: string, contextId?: string, signal?: AbortSignal) => (await request<{ effects: AppEffect[] }>(contextId ? `${installation(id)}/contexts/${part(contextId)}/effects` : `${installation(id)}/effects`, signal)).effects,
  approveInstall: (id: string, digest: string) => request<unknown>(`${installation(id)}/approve`, undefined, { digest }),
  createContext: async (id: string, body: { label: string; input_defaults: Record<string, string>; request_id: string }) => (await request<{ context: AppContext }>(`${installation(id)}/contexts`, undefined, body)).context,
  updateContext: async (id: string, contextId: string, body: { expected_revision: number; label: string; input_defaults: Record<string, string> }) => (await request<{ context: AppContext }>(`${installation(id)}/contexts/${part(contextId)}/update`, undefined, body)).context,
  createBinding: async (id: string, body: BindingCreate) => (await request<{ binding: AppBinding }>(`${installation(id)}/bindings`, undefined, body)).binding,
  updateBinding: async (id: string, bindingId: string, body: { expected_revision: number; connection_id: string }) => (await request<{ binding: AppBinding }>(`${installation(id)}/bindings/${part(bindingId)}/update`, undefined, body)).binding,
  createRun: (body: CreateRun) => request<WorkspaceRun>("/api/app-runs", undefined, body),
  getRun: (id: string, signal?: AbortSignal) => request<WorkspaceRun>(run(id), signal),
  startRun: (body: StartRun) => request<WorkspaceRun>("/api/app-runs/start", undefined, body),
  team: async (id: string, signal?: AbortSignal) => (await request<{ team: InstallTeam | null }>(`${installation(id)}/team`, signal)).team,
  setTeam: async (id: string, body: { owner_pm: string; roles: Record<string, string>; expected_revision: number }) => (await request<{ team: InstallTeam }>(`${installation(id)}/team`, undefined, body)).team,
  approveRun: (id: string, digest: string) => request<WorkspaceRun>(`${run(id)}/approve`, undefined, { digest }),
  dispatchRun: (id: string) => request<WorkspaceRun>(`${run(id)}/dispatch`, undefined, {}),
  capabilityResults: async (id: string, signal?: AbortSignal) => (await request<{ results: SourceReceipt[] }>(`${run(id)}/capability-results`, signal)).results,
  imageResults: async (id: string, signal?: AbortSignal) => (await request<{ results: ImageReceipt[] }>(`${run(id)}/capability-results`, signal)).results,
  capabilityResult: (id: string, signal?: AbortSignal) => request<SourceReceipt>(`/api/app-capability-results/${part(id)}`, signal),
  capabilityAsset: (id: string, signal?: AbortSignal) => request<ImageAsset>(`/api/app-capability-results/${part(id)}/asset`, signal),
  bindingQuote: (id: string, slot: string, contextId?: string, signal?: AbortSignal, model?: string) => {
    const base = contextId ? `${installation(id)}/contexts/${part(contextId)}/bindings/${part(slot)}/quote` : `${installation(id)}/bindings/${part(slot)}/quote`;
    return request<CapabilityQuote>(model ? `${base}?model=${encodeURIComponent(model)}` : base, signal);
  },
  /** CAD-1177: invoke one declared screen tool through the host broker,
   *  bound to the live mount's action context. The frame supplies only
   *  alias/input/request_id; install/digest/slot/binding are server-side. */
  invokeTool: (body: { action_token: string; alias: string; input: Record<string, unknown>; request_id: string; generation_scope?: {operation:"caption"|"image";draft_id:string;revision:number} }) =>
    request<{ receipt?: ToolReceipt; generation_intent?: {request_id:string;operation:string;draft_id?:string;revision?:number;input_digest:string;state:"pending"|"uncertain";updated_at:number}; replayed: boolean }>("/api/app-screen-tools/invoke", undefined, toolActionBody(body)),
  /** CAD-1177: retire a mount's action handle on teardown/remount. The
   *  host sends the mount's action_token; the daemon revokes only a
   *  context the proven session owns. Best-effort — never blocks unmount. */
  revokeTool: (body: { action_token: string }) =>
    request<{ revoked: boolean }>("/api/app-screen-tools/revoke", undefined, body),
  /** The retained receipts for one installation (operator read). */
  toolResults: async (id: string, contextId?: string, signal?: AbortSignal) => (await request<{ results: ToolReceipt[] }>(`/api/app-screen-tools/results?install_id=${part(id)}${contextId?`&context_id=${part(contextId)}`:""}`, signal)).results,
  /** CAD-1365: `media.read` relay for a live `screen-media.v1` mount —
   *  the workspace catalog's bounded metadata page. The body is exactly
   *  `{action_token, input}`; the route refuses any scope/credential
   *  field and adds the proven session itself. */
  mediaRead: (body: { action_token: string; input: Record<string, unknown> }) =>
    request<Record<string, unknown>>(
      "/api/app-media/read", undefined, body),
  mediaChatAttach: (body: { action_token: string; asset_id: string; expected_revision: number; conversation_id: string | null }) =>
    request<{ asset_id: string; revision: number; host_command: {
      operation: "media.chat.attach"; conversation_id: string | null;
      args: { install_id: string; context_id: string; asset_id: string; revision: number; sha256: string; media_type: string; title: string; preview: string };
    } }>("/api/app-media/chat-attach", undefined, body),
  /** CAD-1365: `media.publish` relay — the frozen curation intent
   *  `{action_token, asset_id, expected_revision, request_id}` only. */
  mediaPublish: (body: { action_token: string; asset_id: string; expected_revision: number; request_id: string }) =>
    request<Record<string, unknown>>("/api/app-media/publish", undefined, body),
  /** CAD-1962: `media.import` relay — exactly `{action_token,
   *  receipt_id, request_id}`. The daemon copies the receipt's verified
   *  bytes into workspace custody and answers with the new draft asset. */
  mediaImport: (body: { action_token: string; receipt_id: string; request_id: string }) =>
    request<Record<string, unknown>>("/api/app-media/import", undefined, body),
  socialDraftAction: (operation: "create"|"list"|"show"|"update"|"discard"|"sources/show"|"sources/page"|"sources/get"|"sources/save"|"brands/list"|"brands/show"|"models/list"|"radar/show"|"radar/save"|"radar/scan"|"effect-stage"|"confirm"|"schedule"|"reschedule"|"cancel", body: Record<string, unknown> & { alias: string }) =>
    request<Record<string, unknown>>(`/api/app-social-drafts/${operation}`, undefined, toolActionBody(body)),
  /** SOC-32: the host-owned image upload door. `file` goes as multipart; the
   *  daemon re-proves the live mount/context/slot, normalises the image and
   *  returns its durable asset id plus a small display preview. */
  uploadSocialImage: async (body:{action_token:string;alias:string;file:File}):Promise<{asset_id:string;mime:string;width:number;height:number;size_bytes:number;digest:string}> => {
    const generation = privateSessionGeneration();
    const controller = new AbortController();
    const unsubscribe = onPrivateReadsPaused(() => controller.abort());
    try {
      return await withPrivateOperation(async (op) => {
        const form = new FormData();
        form.append("action_token", body.action_token);
        form.append("alias", body.alias);
        form.append("name", body.file.name);
        form.append("file", body.file, body.file.name);
        const response = await privateFetch("/api/app-social-drafts/image", { method: "POST", credentials: "same-origin", cache: "no-store", signal: controller.signal,
          headers: { "X-Cadence-Board": "1", ...sessionHeaders() }, body: form }, op);
        const value = await response.json().catch(() => null);
        op.assertCurrent();
        if (!response.ok) throw appResponseError(response, value);
        if (controller.signal.aborted || !privateReadsAllowed() || generation !== privateSessionGeneration()) throw new DOMException("The private session changed", "AbortError");
        const row = value as Record<string, unknown> | null;
        if (!row || typeof row.asset_id !== "string" || !["image/jpeg", "image/png"].includes(String(row.mime)) ||
            !Number.isSafeInteger(row.width) || !Number.isSafeInteger(row.height) || !Number.isSafeInteger(row.size_bytes) || typeof row.digest !== "string") {
          throw new ApiError("The server returned an invalid social image receipt", 502);
        }
        return { asset_id: row.asset_id, mime: String(row.mime), width: row.width as number, height: row.height as number, size_bytes: row.size_bytes as number, digest: row.digest };
      }, controller.signal);
    } finally { unsubscribe(); }
  },
  socialUploadedAsset: async (body:{action_token:string;alias:string;asset_id:string}):Promise<{bytes:ArrayBuffer;mime:string}> => {
    const generation = privateSessionGeneration();
    const controller = new AbortController();
    const unsubscribe = onPrivateReadsPaused(() => controller.abort());
    try {
      return await withPrivateOperation(async (op) => {
        const response = await privateFetch("/api/app-social-drafts/uploaded", { method: "POST", credentials: "same-origin", cache: "no-store", signal: controller.signal,
          headers: { "Content-Type": "application/json", "X-Cadence-Board": "1", ...sessionHeaders() }, body: JSON.stringify(toolActionBody({action_token: body.action_token, alias: body.alias, asset_id: body.asset_id})) }, op);
        if (!response.ok) throw appResponseError(response, await response.json().catch(() => null));
        const mime = response.headers.get("Content-Type") ?? "";
        if (!["image/jpeg", "image/png"].includes(mime)) throw new ApiError("The server returned an invalid social image", 502);
        const bytes = await response.arrayBuffer();
        op.assertCurrent();
        if (controller.signal.aborted || !privateReadsAllowed() || generation !== privateSessionGeneration()) throw new DOMException("The private session changed", "AbortError");
        return { bytes, mime };
      }, controller.signal);
    } finally { unsubscribe(); }
  },
  socialDraftAsset: async (body:{action_token:string;alias:string;draft_id:string}):Promise<{bytes:ArrayBuffer;mime:string}> => {
    const generation = privateSessionGeneration();
    const controller = new AbortController();
    const unsubscribe = onPrivateReadsPaused(() => controller.abort());
    try {
      return await withPrivateOperation(async (op) => {
        const response = await privateFetch("/api/app-social-drafts/asset", { method: "POST", credentials: "same-origin", cache: "no-store", signal: controller.signal,
          headers: { "Content-Type": "application/json", "X-Cadence-Board": "1", ...sessionHeaders() }, body: JSON.stringify(toolActionBody(body)) }, op);
        if (!response.ok) throw appResponseError(response, await response.json().catch(() => null));
        const mime = response.headers.get("Content-Type") ?? "";
        if (!["image/jpeg", "image/png"].includes(mime)) throw new ApiError("The server returned an invalid social image", 502);
        const bytes = await response.arrayBuffer();
        op.assertCurrent();
        if (controller.signal.aborted || !privateReadsAllowed() || generation !== privateSessionGeneration()) {
          throw new DOMException("The private session changed", "AbortError");
        }
        return { bytes, mime };
      }, controller.signal);
    } finally { unsubscribe(); }
  },
  /** CAD-1365: the native original bytes for `{action_token, asset_id}` only. The response is bounded
   *  (10 MiB, allowlisted image MIME) and the request lifetime is capped; the caller owns the bytes. */
  originalMedia: async (body: { action_token: string; asset_id: string }): Promise<{ bytes: ArrayBuffer; mime: string }> => {
    const generation = privateSessionGeneration();
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), ORIGINAL_MEDIA_TIMEOUT_MS);
    const unsubscribe = onPrivateReadsPaused(() => controller.abort());
    try {
      return await withPrivateOperation(async (op) => {
        const response = await privateFetch("/api/app-media/original", { method: "POST", credentials: "same-origin", cache: "no-store", signal: controller.signal,
          headers: { "Content-Type": "application/json", "X-Cadence-Board": "1", ...sessionHeaders() }, body: JSON.stringify(body) }, op);
        if (!response.ok) throw appResponseError(response, await response.json().catch(() => null));
        const mime = response.headers.get("Content-Type") ?? "";
        if (!ORIGINAL_MIME.includes(mime)) throw new ApiError("The server returned an invalid original image", 502);
        const bytes = await readBounded(response);
        op.assertCurrent();
        if (controller.signal.aborted || !privateReadsAllowed() || generation !== privateSessionGeneration()) {
          throw new DOMException("The private session changed", "AbortError");
        }
        return { bytes, mime };
      }, controller.signal);
    } finally { clearTimeout(timer); unsubscribe(); }
  },
  artifact: (id: string, signal?: AbortSignal) => request<TextArtifact>(`/api/app-run-artifacts/${part(id)}`, signal),
  stageEffect: async (id: string, body: { artifact_id: string; slot: string; request_id: string; title: string }) => (await request<{ effect: AppEffect }>(`${run(id)}/effects`, undefined, body)).effect,
  decideEffect: async (id: string, body: { digest: string; decision: "accept" | "decline" }) => (await request<{ effect: AppEffect }>(`${effect(id)}/decide`, undefined, body)).effect,
  resolveEffect: async (id: string, body: { digest: string; resolution: "close" | "acknowledge" }) => (await request<{ effect: AppEffect }>(`${effect(id)}/resolve`, undefined, body)).effect,
  outbox: (id: string, signal?: AbortSignal) => request<WorkspaceOutbox>(`/api/outbox?effect_id=${part(id)}`, signal),
};

export {
  dropAppCatalogSnapshot,
  dropInstallationsSnapshot,
  dropWorkspaceAppSnapshot,
  readAppCatalogCached,
  readAppCatalogSnapshot,
  readAppFavoritesFresh,
  readAppFavoritesSnapshot,
  readAppHomeFresh,
  readAppHomeSnapshot,
  readInstallationsSnapshot,
  readWorkspaceAppSnapshot,
  writeAppFavoritesSnapshot,
  writeWorkspaceAppSnapshot,
} from "./workspaceAppsCache";
export type { WorkspaceAppSnapshot } from "./workspaceAppsCache";

const snapshotReaders = createWorkspaceAppsSnapshotReaders(workspaceApps);
export const {
  readAppScopeFresh,
  readWorkspaceScreenSnapshotFresh,
  readWorkspaceAppSnapshotFresh,
  prefetchAppScope,
  prefetchWorkspaceApp,
  readInstallationsGuarded,
} = snapshotReaders;
