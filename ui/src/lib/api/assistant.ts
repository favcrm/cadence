import type { PrivateOperation } from "../privateSession";
import { get, post } from "./http";
import type {
  InstructionsRead,
  MasterPermissionRequest,
  MasterPermissionRule,
  MemberAssistHistory,
  MemberAssistProfileRequest,
  MemberAssistProfileResult,
  MemberAssistSend,
  MemberAssistState,
  MemberAssistantMemoryEditRequest,
  MemberAssistantMemoryEditResult,
  MemberAssistantMemorySnapshot,
  MemberAssistantMemoryUndoResult,
  MemberAssistantMorningBriefResult,
  MemberAssistantMorningBriefSetRequest,
} from "./types";

/** Native-served capability state; a hint only, never upload authority. */
export interface AppFileUploadProjection {
  declared: boolean;
  available: boolean;
}

/** CAD-1485: `POST /api/member-assistant/state` — the signed-in member's
 *  own assistant surface state (binding + bound conversation id). The
 *  public session cookie is the only credential; the board mints the
 *  assistant envelope server-side. Body is `{}`. */
export const memberAssistState = () =>
  post<MemberAssistState>(`/api/member-assistant/state`, {});

/** CAD-2269 / AOS-570: `POST /api/member-assistant/profile` — fenced
 *  actor-bound personal identity and bootstrap lifecycle update. */
export const memberAssistProfileUpdate = (body: MemberAssistProfileRequest) =>
  post<MemberAssistProfileResult>(`/api/member-assistant/profile`, body);

/** CAD-2354: `POST /api/member-assistant/instructions` — the caller's own
 *  instructions and the revision to write at. A board without it answers 404/405. */
export const memberAssistInstructions = () =>
  post<InstructionsRead<number>>(`/api/member-assistant/instructions`, {});

/** `POST /api/member-assistant/history` — a page of the member's bound
 *  conversation. Positions are opaque; the binding owns the thread. */
export const memberAssistHistory = (page: {
  after?: string;
  before?: string;
  tail?: boolean;
  limit?: number;
}) => post<MemberAssistHistory>(`/api/member-assistant/history`, { ...page });

/** `POST /api/member-assistant/send` — send `text` to the member's own
 *  assistant. `message` is the client-chosen idempotent id a retry
 *  reuses (one message, not two). Optional `attachments` carry
 *  retained `chf-` upload ids from `POST /api/chat/upload`. */
export const memberAssistSend = (text: string, message: string, attachments?: { id: string }[]) =>
  post<MemberAssistSend>(
    `/api/member-assistant/send`,
    attachments && attachments.length > 0 ? { text, message, attachments } : { text, message },
  );

/** CAD-2834: `POST /api/member-assistant/memory-get` — inspect editable
 *  `SOUL.md`, `USER.md`, `MEMORY.md`, topics, and `.memory-history.jsonl`. */
export const memberAssistMemoryGet = () =>
  post<MemberAssistantMemorySnapshot>(`/api/member-assistant/memory-get`, {});

/** CAD-2834: `POST /api/member-assistant/memory-edit` — CAS-guarded edit
 *  to one editable personal-assistant file (`SOUL.md`, `USER.md`, `MEMORY.md`,
 *  or `memory/<slug>.md`). */
export const memberAssistMemoryEdit = (body: MemberAssistantMemoryEditRequest) =>
  post<MemberAssistantMemoryEditResult>(`/api/member-assistant/memory-edit`, body);

/** CAD-2834: `POST /api/member-assistant/memory-undo` — 1-click undo of
 *  one `.memory-history.jsonl` change. */
export const memberAssistMemoryUndo = (history_id: string) =>
  post<MemberAssistantMemoryUndoResult>(`/api/member-assistant/memory-undo`, { history_id });

/** CAD-3091: `POST /api/member-assistant/morning-brief-get` — read the
 *  signed-in user's Daily Morning Brief preference. */
export const memberAssistMorningBriefGet = () =>
  post<MemberAssistantMorningBriefResult>(`/api/member-assistant/morning-brief-get`, {});

/** CAD-3091: `POST /api/member-assistant/morning-brief-set` — update the
 *  signed-in user's Daily Morning Brief preference. */
export const memberAssistMorningBriefSet = (body: MemberAssistantMorningBriefSetRequest) =>
  post<MemberAssistantMorningBriefResult>(`/api/member-assistant/morning-brief-set`, body);

/** `GET /api/app-installations/<id>/chat-descriptor` (CAD-1110): the installed
 *  package's `app-chat.json`, pinned to the digest its install consented to. A
 *  404 means no descriptor (plain shared chat). */
export const appChatDescriptor = (installId: string) =>
  get<{ descriptor: unknown; digest: unknown; app: unknown; file_upload?: AppFileUploadProjection }>(
    `/api/app-installations/${encodeURIComponent(installId)}/chat-descriptor`,
  );

/** Generic app-assistant/v1 discovery, durable operations and scoped permissions. */
export const assistantActions = (installId: string, contextId: string) =>
  get<{ contract: "app-assistant/v1"; actions: unknown[]; descriptor_digest: string; prepare?: unknown }>(
    `/api/app-installations/${encodeURIComponent(installId)}/assistant/actions?context_id=${encodeURIComponent(contextId)}`,
  );

export const assistantOperations = (installId: string, contextId: string) =>
  get<{ operations: unknown[] }>(
    `/api/app-installations/${encodeURIComponent(installId)}/assistant/operations?context_id=${encodeURIComponent(contextId)}`,
  );

export const assistantPrepare = (
  installId: string,
  body: {
    context_id: string;
    action_id: "media.refine.prepare";
    request_id: string;
    input: { asset_id: string; revision: number; sha256: string; instructions: string };
  },
) => post<{ operation: unknown }>(`/api/app-installations/${encodeURIComponent(installId)}/assistant/operations`, body);

export const assistantOperation = (installId: string, operationId: string) =>
  get<{ operation: unknown }>(
    `/api/app-installations/${encodeURIComponent(installId)}/assistant/operations/${encodeURIComponent(operationId)}`,
  );

export const assistantDecision = (
  installId: string,
  operationId: string,
  body: { decision: "allow_once" | "allow_always" | "deny"; expected_revision: number },
) =>
  post<{ operation: unknown }>(
    `/api/app-installations/${encodeURIComponent(installId)}/assistant/operations/${encodeURIComponent(operationId)}/decision`,
    body,
  );

export const assistantPermissions = (installId: string, contextId: string) =>
  get<{ permissions: unknown[] }>(
    `/api/app-installations/${encodeURIComponent(installId)}/assistant/permissions?context_id=${encodeURIComponent(contextId)}`,
  );

export const assistantRevoke = (installId: string, permissionId: string, body: { expected_revision: number }) =>
  post<{ permission: unknown }>(
    `/api/app-installations/${encodeURIComponent(installId)}/assistant/permissions/${encodeURIComponent(permissionId)}/revoke`,
    body,
  );

export const assistantBlock = (
  installId: string,
  contextId: string,
  body: { action_id: string; resource_id: string },
) =>
  post<{ permission: unknown }>(
    `/api/app-installations/${encodeURIComponent(installId)}/assistant/permissions/block?context_id=${encodeURIComponent(contextId)}`,
    body,
  );

/** `GET /api/app-installations/<id>/conversations` (CAD-1098; wire shape owned by conversationClient). */
export const conversationList = (installId: string) =>
  get<Record<string, unknown>>(`/api/app-installations/${encodeURIComponent(installId)}/conversations`);

/**
 * `POST` the same path: `context_id` is the proven context the
 * conversation is made under (the daemon proves install, context and
 * campaign); `subject` (`campaign:<id>`) is idempotent, none always makes a new one.
 */
export const conversationCreate = (
  installId: string,
  contextId: string,
  subject?: string,
  operation?: PrivateOperation,
) =>
  post<Record<string, unknown>>(
    `/api/app-installations/${encodeURIComponent(installId)}/conversations`,
    {
      // The context is optional: General and New need none.
      ...(contextId !== "" ? { context_id: contextId } : {}),
      ...(subject ? { subject } : {}),
    },
    operation,
  );

/** Operator decisions on a master permission request (CAD-615). */
export const permissionAllowOnce = (id: string) =>
  post<Record<string, unknown>>(`/api/master/permissions/${encodeURIComponent(id)}/allow-once`, {});

export const permissionAlways = (id: string, scope: "exact" | "prefix", tail: string[]) =>
  post<Record<string, unknown>>(`/api/master/permissions/${encodeURIComponent(id)}/always`, { scope, tail });

export const permissionReject = (id: string, dontAskAgain: boolean) =>
  post<Record<string, unknown>>(`/api/master/permissions/${encodeURIComponent(id)}/reject`, {
    dont_ask_again: dontAskAgain,
  });

export const permissionRules = () =>
  get<{ requests: MasterPermissionRequest[]; rules: MasterPermissionRule[] }>("/api/master/permissions");

export const permissionRevoke = (id: string) =>
  post<Record<string, unknown>>(`/api/master/permissions/rules/${encodeURIComponent(id)}/revoke`, {});

/**
 * `POST /api/needs/<verb>` — the rail's snooze/dismiss (CAD-574);
 * operator-only, relayed to the daemon's `needs_dismiss`. `secs` is
 * the snooze window (86400 or 604800); dismiss takes none.
 */
export const needDecide = (verb: "snooze" | "dismiss", kind: string, id: string, secs?: number) =>
  post<Record<string, unknown>>(
    `/api/needs/${verb}`,
    secs !== undefined ? { kind, id, secs } : { kind, id },
  );
