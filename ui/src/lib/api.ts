import { sendMasterMessageViaSocket } from "./boardSocket";
import { ApiError, errorMessage } from "./apiError";
import { sessionHeaders } from "./sessionKey";
import {
  notifyPrivateSessionRequired,
  privateFetch,
  usingPrivateOperation,
  type PrivateOperation,
} from "./privateSession";
import {
  get,
  post,
  refusedUpload,
  unwrapPostJson,
  write,
  type KickoffOptions,
  type WriteResp,
} from "./api/http";
import {
  connectionProviders,
  connectionProviderConnect,
  calendarSetup,
  calendarConnect,
  calendarAssets,
  calendarPin,
  calendarDisconnect,
  connectionCustodyStatus,
  connections,
  connection,
  connectionSites,
  connectionSelectSite,
  connectionClearSite,
  connectionAssets,
  connectionSelectAsset,
  connectionCreate,
  connectionVisibility,
  connectionRotate,
  connectionRevoke,
  customMcpList,
  customMcpCreate,
  customMcpOAuthStart,
  customMcpSync,
  customMcpUpdateTools,
  customMcpEnableReviewedRead,
  customMcpAllowCatalogReads,
  customMcpAcceptDrift,
  customMcpRotateAuth,
  customMcpUpdateGuide,
  customMcpImportGuide,
  customMcpRevoke,
  tempChannelsList,
  tempChannelDetail,
  tempChannelDecide,
  tempChannelRotatePeer,
  tempChannelClose,
  connectionCheck,
  connectionTest,
} from "./api/connections";
import {
  normalizeCredentialRequest,
  credentialRequests,
  credentialRequest,
  credentialRequestCreate,
  credentialRequestSession,
  credentialRequestSubmit,
  credentialRequestCancel,
  credentialEntryPrepare,
  protectedEntry,
  protectedManagementSession,
  protectedManagementAction,
  protectedManagementStatus,
} from "./api/credentials";
import {
  projects,
  createProject,
  updateProject,
  archivedProjects,
  archivedProjectIssues,
  projectLifecycle,
  archiveProject,
  restoreProject,
  upsertMilestone,
  projectFinancials,
  upsertBudgetLine,
  proposeVariation,
  approveVariation,
  draftQuotation,
  awardVendorQuote,
  advanceClientQuote,
  submitBill,
  draftClientInvoice,
  approveVendorBill,
  uploadProjectFinancialFile,
  assignVendor,
  createShareLink,
  revokeShareLink,
  projectPolicy,
  setProjectPolicyNative,
  setProjectPolicyHosted,
  projectReviewWorkflow,
  saveProjectReviewWorkflow,
  projectContext,
  workflows,
  workflowPreview,
  workflowPropose,
  milestones,
  projectTimeline,
} from "./api/projects";
import {
  submitDeliverable,
  decideDeliverable,
  moveStage,
  mergeDelivery,
  declineDelivery,
  approvalGate,
  approvalRequests,
  approvalRequest,
  rejectApprovalRequest,
  startManagedReviews,
  approveAndMerge,
  sendBackApproval,
  sendApprovalStepUp,
  verifyApprovalStepUp,
  approveHead,
  approvalState,
  revokeApproval,
  updateStatus,
  updateBanner,
  updateCheck,
  startUpdate,
  lane,
  laneAsk,
  laneInstruct,
  laneInterrupt,
  laneStop,
  laneUnfence,
  laneReassign,
  laneSnapshots,
  laneSnapshotDiff,
  laneSnapshotUndo,
  localDaemons,
  localDispatch,
  localDispatchCancel,
  localDispatchRetry,
} from "./api/delivery";
import {
  memberAssistState,
  memberAssistProfileUpdate,
  memberAssistInstructions,
  memberAssistHistory,
  memberAssistSend,
  memberAssistMemoryGet,
  memberAssistMemoryEdit,
  memberAssistMemoryUndo,
  memberAssistMorningBriefGet,
  memberAssistMorningBriefSet,
  appChatDescriptor,
  assistantActions,
  assistantOperations,
  assistantPrepare,
  assistantOperation,
  assistantDecision,
  assistantPermissions,
  assistantRevoke,
  assistantBlock,
  conversationList,
  conversationCreate,
  permissionAllowOnce,
  permissionAlways,
  permissionReject,
  permissionRules,
  permissionRevoke,
  needDecide,
} from "./api/assistant";
import {
  agentAct,
  registerAgent,
  createAgentProfile,
  agentProfile,
  saveAgentProfile,
  workspaceSkills,
  workspaceSkill,
  draftWorkspaceSkill,
  dryRunWorkspaceSkill,
  approveWorkspaceSkill,
  revokeWorkspaceSkill,
  deleteWorkspaceSkill,
  agentRoles,
  setAgentInstructions,
  setAgentSkills,
  setAgentTools,
  masterSummary,
  masterState,
  masterIdentityUpdate,
  masterInstructions,
  masterCommand,
  masterModels,
  agentSettings,
  saveAgentSettings,
  refreshAgentCatalog,
  syncAgentProfiles,
  previewAgentLaunch,
} from "./api/agents";
import type {
  MyWorkMembership,
  MyWorkPayload,
  TenderReview,
  TenderReviewCommand,
} from "./api/types";
import type {
  AgentAccess,
  AgentDetail,
  AgentsPayload,
  AppDetail,
  AppOutputsPayload,
  AppRunsPayload,
  AppsPayload,
  Health,
  IssueCard,
  IssueDetail,
  IssueHistoryEntry,
  TicketSubTask,
  MemoryCard,
  MemoryDetail,
  Meta,
  OutboxDetail,
  OutboxList,
  Overview,
  ThreadRef,
} from "./types";

export type { AppFileUploadProjection } from "./api/assistant";
export type { KickoffOptions, WriteResp } from "./api/http";
export type {
  ApprovalRequestAction,
  ApprovalRequestState,
  ApproveCardState,
  ApproveCardView,
  AssignmentContext,
  GateChecklistItem,
  HostedApprovalRequest,
  HostedCheckProof,
  HostedCountedVerdict,
  HostedManagedReview,
  HostedMergeReceipt,
  HostedReviewReceipt,
  HostedSendBackReceipt,
  HostedStepUpChallenge,
  HostedStepUpVerified,
  InstructionsRead,
  MasterIdentityUpdate,
  MasterIdentityUpdateResult,
  MasterPermissionRequest,
  MasterPermissionRule,
  MemberAssistHistory,
  MemberAssistProfileAction,
  MemberAssistProfileRequest,
  MemberAssistProfileResult,
  MemberAssistSend,
  MemberAssistState,
  MemberAssistantIdentity,
  MemberAssistantMemoryEditRequest,
  MemberAssistantMemoryEditResult,
  MemberAssistantMemoryFile,
  MemberAssistantMemoryHistoryEntry,
  MemberAssistantMemorySnapshot,
  MemberAssistantMemoryTopic,
  MemberAssistantMemoryUndoResult,
  MemberAssistantMorningBrief,
  MemberAssistantMorningBriefResult,
  MemberAssistantMorningBriefSetRequest,
  MorningBriefScheduleDays,
  MyWorkIssue,
  MyWorkMembership,
  MyWorkPayload,
  TenderReview,
  TenderReviewCommand,
} from "./api/types";

/** The native daemon-minted retained-file row `POST /api/chat/upload` answers
 *  (CAD-1168): the id is the only handle; metadata is server-derived. A hosted
 *  board answers `HostedChatFileReceipt` instead. */
export interface NativeChatFileRow {
  id: string;
  sha256: string;
  size: number;
  mime: string;
  name: string;
  scope: string;
  context_id: string;
  uploader: string;
  user_id: string;
  thread_id: string;
  location_version: 1;
  created: number;
}

/** The hosted tenant board's `POST /api/chat/upload` receipt (AOS-510,
 *  agenticos-v2 `upload-routes.ts`): no native scope/user/thread proofs
 *  exist there, only the `chf-` id, the content hash and the conversation
 *  the file was stored under. A send names it by `attachments: [{id}]`. */
export interface HostedChatFileReceipt {
  id: string;
  sha256: string;
  size: number;
  mime: string;
  name: string;
  conversation: string;
  created: number;
}

/** A send carries only `{id}`; the composer store also keeps `name` and `mime`, which both receipts carry. */
export type ChatFileRow = NativeChatFileRow | HostedChatFileReceipt;

/** Validate the upload receipt (native ChatFile::to_json or the hosted receipt) before a row can become
 *  ready. This checks the wire shape only; native scope proofs remain the
 *  authority for upload and later reads. */
export function decodeChatFileRow(value: unknown): ChatFileRow {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new Error("upload returned an invalid attachment receipt — retry or remove the file");
  }
  const row = value as Record<string, unknown>;
  // The two receipts are told apart by `conversation`, which no native row
  // carries. A row naming it is held to the hosted shape alone and may not
  // also carry native identity fields; neither shape borrows the other's.
  if ("conversation" in row) return decodeHostedReceipt(row);
  if (
    typeof row.id !== "string" || !/^chf-[0-9a-f]{32}$/.test(row.id) ||
    typeof row.sha256 !== "string" || !/^[0-9a-f]{64}$/.test(row.sha256) ||
    typeof row.size !== "number" || !Number.isSafeInteger(row.size) || row.size <= 0 ||
    typeof row.mime !== "string" || row.mime.length === 0 ||
    typeof row.name !== "string" || row.name.trim().length === 0 ||
    typeof row.scope !== "string" || row.scope.length === 0 ||
    typeof row.context_id !== "string" ||
    typeof row.uploader !== "string" || row.uploader.length === 0 ||
    typeof row.user_id !== "string" || !/^acu-[0-9a-f]{32}$/.test(row.user_id) ||
    typeof row.thread_id !== "string" || row.thread_id.length === 0 ||
    row.location_version !== 1 ||
    typeof row.created !== "number" || !Number.isFinite(row.created)
  ) {
    throw new Error("upload returned an invalid attachment receipt — retry or remove the file");
  }
  return row as unknown as NativeChatFileRow;
}

function decodeHostedReceipt(row: Record<string, unknown>): HostedChatFileReceipt {
  if (
    typeof row.id !== "string" || !/^chf-[0-9a-f]{32}$/.test(row.id) ||
    typeof row.sha256 !== "string" || !/^[0-9a-f]{64}$/.test(row.sha256) ||
    typeof row.size !== "number" || !Number.isSafeInteger(row.size) || row.size <= 0 ||
    typeof row.mime !== "string" || row.mime.length === 0 ||
    typeof row.name !== "string" || row.name.trim().length === 0 ||
    typeof row.conversation !== "string" || row.conversation.length === 0 ||
    typeof row.created !== "number" || !Number.isFinite(row.created) ||
    ["scope", "context_id", "uploader", "user_id", "thread_id", "location_version"].some((k) => k in row)
  ) {
    throw new Error("upload returned an invalid attachment receipt — retry or remove the file");
  }
  return row as unknown as HostedChatFileReceipt;
}

/** Immutable native selector for a retained file. Home may carry its
 *  real conversation id without an app binding; app destinations also
 *  carry the install and optional context. */
export type ChatFileDestination =
  | { install_id: string; conversation: string; context_id?: string }
  | { conversation: string };

/** `GET /api/threads/<alias>` — `thread` is null until the first message. */
export interface ThreadPage {
  alias?: string;
  thread: { id: string; alias: string; created: string; updated: string } | null;
  entries: unknown[];
  cursor?: number;
  /** Backward reads (`tail`/`before`): older entries remain. */
  more_before?: boolean;
  /** Backward reads: the lowest seq the page scanned — the `before`
   *  continuation past rows a projection filtered out. */
  scanned_before?: number;
  /** Forward reads: the scan filled the page, so raw rows may remain. */
  more_after?: boolean;
  /** Cloud content is incomplete/unavailable; ordinary rows and cursors remain usable. */
  cloud_withheld?: string;
  /** CAD-1700: the complete thread's newest visible assistant reply seq
   *  (0 when none), independent of the page cursor. */
  reply_seq?: number;
}

export { ApiError } from "./apiError";

/** A plan decision's request: approve takes nothing, reject a reason. */
export function planDecision(
  epic: string,
  verb: "approve" | "reject",
  reason?: string,
): { path: string; body: { reason?: string } } {
  const path = `/api/plans/${encodeURIComponent(epic)}/${verb}`;
  if (verb === "approve") return { path, body: {} };
  const why = (reason ?? "").trim();
  if (!why) throw new ApiError("a rejection needs a reason", 400, { code: "reason_required" });
  return { path, body: { reason: why } };
}

export { normalizeCredentialRequest };

export const api = {
  health: () => get<Health>("/api/health"),
  /** `withOperator` asks the server to run the operator proof (CAD-432) — once per page load.
   *  `signal` bounds the wait (CAD-1193): an aborted read is a failed
   *  probe — unknown — never a sign-out or a resolved negative. */
  meta: (withOperator = false, signal?: AbortSignal) =>
    get<Meta>(withOperator ? "/api/meta?operator=1" : "/api/meta", signal),
  overview: () => get<Overview>("/api/overview?defer=local_assignment_todos"),
  localAssignmentTodos: () => get<unknown>("/api/overview/local-assignment-todos"),
  myWork: (query: string, signal?: AbortSignal) => get<MyWorkPayload>(`/api/my-work?${query}`, signal),
  myWorkIssue: (id: string) => get<MyWorkMembership>(`/api/my-work/issues/${encodeURIComponent(id)}`),
  projects,
  createProject,
  updateProject,
  archivedProjects,
  archivedProjectIssues,
  projectLifecycle,
  archiveProject,
  restoreProject,
  upsertMilestone,
  submitDeliverable,
  decideDeliverable,
  projectFinancials,
  upsertBudgetLine,
  proposeVariation,
  approveVariation,
  draftQuotation,
  awardVendorQuote,
  advanceClientQuote,
  submitBill,
  draftClientInvoice,
  approveVendorBill,
  uploadProjectFinancialFile,
  assignVendor,
  createShareLink,
  revokeShareLink,
  projectPolicy,
  setProjectPolicyNative,
  setProjectPolicyHosted,
  projectReviewWorkflow,
  saveProjectReviewWorkflow,
  projectContext,
  issues: (project?: string) =>
    get<{ issues: IssueCard[] }>(
      project ? `/api/issues?project=${encodeURIComponent(project)}` : "/api/issues",
    ),
  issue: (id: string) => get<IssueDetail>(`/api/issues/${id}`),
  tenderReview: (id: string) => usingPrivateOperation(undefined, async (op) => {
    const response = await privateFetch(`/api/issues/${encodeURIComponent(id)}/tender-review`, {
      headers: sessionHeaders(),
      cache: "no-store",
    }, op);
    const body = await response.json().catch(() => null);
    op.assertCurrent();
    if (!response.ok) {
      notifyPrivateSessionRequired(response.status, body, op);
      throw new ApiError(errorMessage(body, `${response.status} ${response.statusText}`), response.status, {
        code: refusedUpload(body, response.status, response.statusText).code,
      });
    }
    return body as TenderReview;
  }),
  updateTenderReview: (id: string, command: TenderReviewCommand) =>
    post<TenderReview>(`/api/issues/${encodeURIComponent(id)}/tender-review`, command),
  tenderClientDrafts: (id: string, revision: number, operation?: PrivateOperation) =>
    usingPrivateOperation(operation, async (op) => {
      const response = await privateFetch(`/api/issues/${encodeURIComponent(id)}/tender-review/client-drafts?revision=${revision}`, {
        headers: sessionHeaders(),
        cache: "no-store",
      }, op);
      if (!response.ok) {
        const body = await response.json().catch(() => null);
        op.assertCurrent();
        notifyPrivateSessionRequired(response.status, body, op);
        throw new ApiError(errorMessage(body, `${response.status} ${response.statusText}`), response.status, {
          code: refusedUpload(body, response.status, response.statusText).code,
        });
      }
      const bytes = await response.arrayBuffer();
      op.assertCurrent();
      return bytes;
    }),
  history: (id: string, limit = 10) =>
    get<{ id: string; history: IssueHistoryEntry[] }>(
      `/api/issues/${id}/history?limit=${limit}`,
    ),
  file: async (id: string, operation?: PrivateOperation) => {
    return usingPrivateOperation(operation, async (op) => {
      const resp = await privateFetch(`/api/issues/${id}/file`, { headers: sessionHeaders() }, op);
      if (!resp.ok) throw new ApiError(`${resp.status} ${resp.statusText}`, resp.status);
      const text = await resp.text();
      op.assertCurrent();
      return text;
    });
  },
  agents: () => get<AgentsPayload>("/api/agents"),
  agent: (alias: string) =>
    get<AgentDetail>(`/api/agents/${encodeURIComponent(alias)}`),
  /**
   * `GET /api/agents/<alias>/access` — one agent's durable grant rows and
   * connection metadata, plus the daemon's reported custody facts. No
   * credential, ciphertext reference or provider response is included.
   */
  agentAccess: (alias: string) =>
    get<AgentAccess>(`/api/agents/${encodeURIComponent(alias)}/access`),
  memories: (opts: { project?: string; status?: string; type?: string } = {}) => {
    const q = new URLSearchParams();
    if (opts.project) q.set("project", opts.project);
    if (opts.status) q.set("status", opts.status);
    if (opts.type) q.set("type", opts.type);
    const s = q.toString();
    return get<{ memories: MemoryCard[]; memory_errors?: string[] }>(
      `/api/memories${s ? `?${s}` : ""}`,
    );
  },
  memory: (project: string, slug: string) =>
    get<MemoryDetail>(
      `/api/memories/${encodeURIComponent(project)}/${encodeURIComponent(slug)}`,
    ),
  create: (req: {
    project: string;
    title: string;
    priority?: string;
    owner?: string;
    component?: string;
    tags?: string[];
    parent?: string;
    blocked_by?: string[];
    /** CAD-140: the report/idea description, filed with the issue. */
    body?: string;
    start_date?: string;
    due_date?: string;
    work_type?: string;
    milestone?: string;
    checklist?: string[];
    /** CAD-2188: a retry with the same key answers the ticket the first call made. */
    idempotency_key?: string;
  }) => write("POST", "/api/issues", req),

  startProposal: (id: string, req: {
    project: string;
    title: string;
    body: string;
    agent: string;
    confirm_artifacts?: true;
  }) => post<unknown>(`/api/issues/proposals/${encodeURIComponent(id)}/start`, req),

  patch: (
    id: string,
    patch: {
      status?: string;
      priority?: string;
      owner?: string;
      component?: string;
      title?: string;
      body?: string;
      /** Replaces the tag list; `[]` clears it. */
      tags?: string[];
      start_date?: string;
      due_date?: string;
      work_type?: string;
      milestone?: string;
      custom_fields?: Record<string, string>;
      sub_tasks?: TicketSubTask[] | null;
    },
    ifRev?: string,
  ) => write("PATCH", `/api/issues/${id}`, { ...patch, if_rev: ifRev }),

  link: (id: string, type: string, target: string, ifRev?: string) =>
    write("POST", `/api/issues/${id}/links`, { type, target, if_rev: ifRev }),
  unlink: (id: string, type: string, target: string, ifRev?: string) =>
    write("DELETE", `/api/issues/${id}/links`, { type, target, if_rev: ifRev }),

  addRef: (
    id: string,
    kind: string,
    target: { url?: string; path?: string },
    label?: string,
    ifRev?: string,
  ) => write("POST", `/api/issues/${id}/refs`, { kind, ...target, label, if_rev: ifRev }),

  comment: (id: string, body: string, ifRev?: string) =>
    write("POST", `/api/issues/${id}/comments`, { body, if_rev: ifRev }),

  /** `GET /api/issues/<id>/kickoff` — providers, models, groups, defaults. */
  kickoffOptions: (id: string) =>
    get<KickoffOptions>(`/api/issues/${encodeURIComponent(id)}/kickoff`),

  /** `POST /api/issues/<id>/kickoff` — operator join + dispatch. */
  kickoff: (
    id: string,
    body: {
      group: string;
      provider: string;
      model?: string;
      effort?: string;
      alias?: string;
      note?: string;
    },
  ) => write("POST", `/api/issues/${encodeURIComponent(id)}/kickoff`, body),

  attach: async (id: string, name: string, data: Blob, operation?: PrivateOperation): Promise<WriteResp> => {
    return usingPrivateOperation(operation, async (op) => {
      const resp = await privateFetch(
        `/api/issues/${id}/artifacts?name=${encodeURIComponent(name)}`,
        {
          method: "POST",
          headers: {
            "Content-Type": "application/octet-stream",
            "X-Cadence-Board": "1",
            ...sessionHeaders(),
          },
          body: data,
        },
        op,
      );
      const parsed = await resp.json().catch(() => null);
      op.assertCurrent();
      if (!resp.ok) {
        throw new ApiError(
          errorMessage(parsed, `${resp.status} ${resp.statusText}`),
          resp.status,
          parsed ?? undefined,
        );
      }
      return parsed as WriteResp;
    });
  },

  artifactUrl: (id: string, name: string) =>
    `/api/issues/${id}/artifacts/${encodeURIComponent(name)}`,

  /** `GET /api/threads/<alias>` — one page after `after`. */
  thread: (
    alias: string,
    at: { after?: number; before?: number; tail?: boolean; limit?: number; conversation?: string } = {},
  ) => {
    const q = new URLSearchParams({ limit: String(at.limit ?? 200) });
    // CAD-1098: a selector only — the daemon validates it (404 creates nothing).
    if (at.conversation) q.set("conversation", at.conversation);
    if (at.tail) q.set("tail", "1");
    else if (at.before !== undefined) q.set("before", String(at.before));
    else q.set("after", String(at.after ?? 0));
    return get<ThreadPage>(`/api/threads/${encodeURIComponent(alias)}?${q.toString()}`);
  },
  /** `POST /api/threads/master/conversations {kind:"recruit"}` (CAD-1772):
   *  find-or-create the master's single Recruit conversation. */
  recruitConversation: () =>
    post<{ conversation: { id: string } }>("/api/threads/master/conversations", { kind: "recruit" }),
  /** `POST /api/threads/<alias>/messages` — `message` makes a retry idempotent.
   *  `refs` are the needs-me subjects the message cites (CAD-574 "Ask
   *  master"): they land on the entry's payload, never in the text.
   *  `app` is the shell chat's current installation/context (CAD-802):
   *  never authority — the daemon proves both against its store and
   *  stamps the verified binding on the entry, refusing anything else.
   *  `expectedRecipientUid` (CAD-1591) is an identity constraint, not
   *  authority: the contextual Threads reply pins the recorded sender it
   *  is answering, and the daemon refuses before any side effect when
   *  the alias now names a different uid. Ordinary sends omit it. */
  threadSend: async (
    alias: string,
    text: string,
    message: string,
    refs?: ThreadRef[],
    app?: { install_id: string; context_id?: string },
    conversation?: string,
    attachments?: { id: string }[],
    operation?: PrivateOperation,
    mediaRefs?: { asset_id: string; revision: number; sha256: string }[],
    expectedRecipientUid?: string,
  ): Promise<Record<string, unknown>> => {
    const payload: Record<string, unknown> = {
      text,
      message,
      ...(refs && refs.length > 0 ? { refs } : {}),
      ...(app ? { app } : {}),
      // CAD-1098: only a selector; the daemon resolves scope, subject and install.
      ...(conversation ? { conversation } : {}),
      // CAD-1168: `chf-…` ids of retained uploads — the daemon checks
      // grammar and existence, never the client's metadata.
      ...(attachments && attachments.length > 0
        ? { attachments: attachments.map((a) => ({ id: a.id })) }
        : {}),
      ...(mediaRefs && mediaRefs.length > 0 ? { media_refs: mediaRefs } : {}),
      ...(expectedRecipientUid ? { expected_recipient_uid: expectedRecipientUid } : {}),
    };
    const hasNativeOnlyContext =
      (refs !== undefined && refs.length > 0) ||
      (mediaRefs !== undefined && mediaRefs.length > 0) ||
      Boolean(expectedRecipientUid);
    if (alias === "master" && !hasNativeOnlyContext) {
      const viaSocket = await sendMasterMessageViaSocket(alias, payload, operation);
      if (viaSocket !== null) {
        return unwrapPostJson<Record<string, unknown>>(viaSocket.status, `${viaSocket.status}`, viaSocket.body);
      }
    }
    return post<Record<string, unknown>>(
      `/api/threads/${encodeURIComponent(alias)}/messages`,
      payload,
      operation,
    );
  },
  /** `POST /api/chat/upload` — one retained chat attachment (CAD-1168).
   *  Operator-only multipart; returns the native daemon row or the hosted receipt. `signal`
   *  aborts only this upload's transport (a canceled row's late answer
   *  is ignored by its caller); it never deletes a retained blob. */
  chatFileUpload: (
    file: File,
    signal?: AbortSignal,
    destination?: ChatFileDestination,
  ): Promise<ChatFileRow> => {
    if (signal?.aborted) return Promise.reject(new DOMException("upload canceled", "AbortError"));
    return usingPrivateOperation(undefined, (operation) => new Promise((resolve, reject) => {
      if (operation.signal.aborted) {
        reject(new DOMException("upload canceled", "AbortError"));
        return;
      }
      const form = new FormData();
      form.append("name", file.name);
      if (destination !== undefined) {
        form.append("conversation", destination.conversation);
        if ("install_id" in destination) {
          form.append("install_id", destination.install_id);
          if (destination.context_id !== undefined) form.append("context_id", destination.context_id);
        }
      }
      form.append("file", file, file.name);
      const xhr = new XMLHttpRequest();
      let settled = false;
      const onAbort = () => xhr.abort();
      operation.signal.addEventListener("abort", onAbort, { once: true });
      const detach = () => {
        operation.signal.removeEventListener("abort", onAbort);
        xhr.onload = null;
        xhr.onerror = null;
        xhr.onabort = null;
      };
      const settle = (done: () => void) => {
        if (settled) return;
        settled = true;
        detach();
        done();
      };
      xhr.open("POST", "/api/chat/upload");
      xhr.setRequestHeader("X-Cadence-Board", "1");
      for (const [key, value] of Object.entries(sessionHeaders())) xhr.setRequestHeader(key, value);
      xhr.onload = () => {
        const status = xhr.status;
        const statusText = xhr.statusText;
        const responseText = xhr.responseText;
        const stillCurrent = !operation.signal.aborted;
        let body: unknown = null;
        try {
          body = JSON.parse(responseText);
        } catch {
          body = null;
        }
        settle(() => {
          if (!stillCurrent) {
            reject(new DOMException("upload canceled", "AbortError"));
            return;
          }
          if (status >= 200 && status < 300) {
            try {
              resolve(decodeChatFileRow(body));
            } catch (error) {
              reject(error);
            }
            return;
          }
          if (status === 401) notifyPrivateSessionRequired(status, body, operation);
          const refusal = refusedUpload(body, status, statusText);
          reject(new ApiError(refusal.message, status, refusal.code === undefined ? undefined : { code: refusal.code }));
        });
      };
      xhr.onerror = () => {
        settle(() => reject(new ApiError("upload failed — connection lost", 0)));
      };
      xhr.onabort = () => {
        settle(() => reject(new DOMException("upload canceled", "AbortError")));
      };
      xhr.send(form);
    }), signal);
  },
  memberAssistState,
  memberAssistProfileUpdate,
  memberAssistInstructions,
  memberAssistHistory,
  memberAssistSend,
  memberAssistMemoryGet,
  memberAssistMemoryEdit,
  memberAssistMemoryUndo,
  memberAssistMorningBriefGet,
  memberAssistMorningBriefSet,
  appChatDescriptor,
  assistantActions,
  assistantOperations,
  assistantPrepare,
  assistantOperation,
  assistantDecision,
  assistantPermissions,
  assistantRevoke,
  assistantBlock,
  conversationList,
  conversationCreate,
  permissionAllowOnce,
  permissionAlways,
  permissionReject,
  permissionRules,
  permissionRevoke,
  needDecide,
  agentAct,
  registerAgent,
  createAgentProfile,
  agentProfile,
  saveAgentProfile,
  workspaceSkills,
  workspaceSkill,
  draftWorkspaceSkill,
  dryRunWorkspaceSkill,
  approveWorkspaceSkill,
  revokeWorkspaceSkill,
  deleteWorkspaceSkill,
  agentRoles,
  setAgentInstructions,
  setAgentSkills,
  setAgentTools,
  /** `POST /api/plans/<epic>/approve|reject` — operator-only (CAD-328). */
  decidePlan: (epic: string, verb: "approve" | "reject", reason?: string) => {
    let req: ReturnType<typeof planDecision>;
    try {
      req = planDecision(epic, verb, reason);
    } catch (e) {
      return Promise.reject(e);
    }
    return post<Record<string, unknown>>(req.path, req.body);
  },
  /** `POST /api/issues/<id>/answers` — the operator's answer report. */
  answer: (issue: string, question: string, text: string) =>
    write("POST", `/api/issues/${encodeURIComponent(issue)}/answers`, { question, text }),
  /**
   * `POST /api/reports` (CAD-140) — file a question, feedback, idea
   * or bug through the canonical intake path. `project` is the board
   * filed from: ideas land there, every other kind routes to the
   * `cadence` project server-side. Answers a `WriteResp`.
   */
  report: (req: {
    kind: "question" | "feedback" | "idea" | "bug";
    project: string;
    title: string;
    priority?: string;
    body?: string;
  }) => write("POST", "/api/reports", req),
  /**
   * `POST /api/ideas/<id>/decide` (CAD-140) — the operator's idea
   * decision: `approve` takes nothing, `reject` needs a reason, `park`
   * needs a `park_until` date. `expect_rev` binds the call to the
   * issue shown — a moved issue refuses with 409 `stale_view`.
   * Attribution is the board's proven connection, never a body field.
   */
  ideaDecide: (
    issue: string,
    action: "approve" | "reject" | "park",
    opts: { reason?: string; park_until?: string; expect_rev: string },
  ) =>
    post<Record<string, unknown>>(
      `/api/ideas/${encodeURIComponent(issue)}/decide`,
      {
        action,
        ...(opts?.reason ? { reason: opts.reason } : {}),
        ...(opts?.park_until ? { park_until: opts.park_until } : {}),
        ...(opts?.expect_rev ? { expect_rev: opts.expect_rev } : {}),
      },
    ),
  workflows,
  /**
   * `GET /api/apps` — every installed app, one row per `<project>/<app>`
   * (CAD-557). `?project=` scopes the list to one project.
   */
  apps: (project?: string) =>
    get<AppsPayload>(project ? `/api/apps?project=${encodeURIComponent(project)}` : "/api/apps"),
  /**
   * `GET /api/apps/<project>/<name>` — one app: guide, checked workflow
   * summaries, rubrics, bindings, install record, doctor findings.
   */
  app: (project: string, name: string) =>
    get<AppDetail>(`/api/apps/${encodeURIComponent(project)}/${encodeURIComponent(name)}`),
  /**
   * `GET /api/apps/<project>/<name>/runs` — the plans/epics proposed
   * from this app's workflows, by the recorded `plan.workflow`
   * provenance (CAD-563).
   */
  appRuns: (project: string, name: string) =>
    get<AppRunsPayload>(
      `/api/apps/${encodeURIComponent(project)}/${encodeURIComponent(name)}/runs`,
    ),
  /**
   * `GET /api/apps/<project>/<name>/outputs` — the outbox items this
   * app's runs produced (CAD-563); operator-only, like `/api/outbox`.
   */
  appOutputs: (project: string, name: string) =>
    get<AppOutputsPayload>(
      `/api/apps/${encodeURIComponent(project)}/${encodeURIComponent(name)}/outputs`,
    ),
  /**
   * `POST /api/apps/<project>/<name>/approve` — relays the daemon's
   * `app_approve`; operator-only on the board, so the body is `{}` —
   * attribution is the board's proven connection, not a field.
   */
  appApprove: (project: string, name: string) =>
    post<Record<string, unknown>>(
      `/api/apps/${encodeURIComponent(project)}/${encodeURIComponent(name)}/approve`,
      {},
    ),
  /**
   * `POST /api/apps/<project>/<name>/team` — relays the daemon's
   * `app_set_team`; operator-only. The body carries the app's default
   * team as `<input>=<agent>` pairs (CAD-577).
   */
  appSetTeam: (project: string, name: string, team: string[]) =>
    post<Record<string, unknown>>(
      `/api/apps/${encodeURIComponent(project)}/${encodeURIComponent(name)}/team`,
      { team },
    ),
  /**
   * `POST /api/apps/<project>/<name>/worker` — relays the daemon's
   * `app_add_worker`: join a new Devin worker for one team role, with a
   * unique role-prefixed alias, under the operator. Operator-only
   * (CAD-577).
   */
  appAddWorker: (project: string, name: string, role: string) =>
    post<{ alias?: string; role?: string }>(
      `/api/apps/${encodeURIComponent(project)}/${encodeURIComponent(name)}/worker`,
      { role },
    ),
  /** `GET /api/outbox` — the `local` platform's published items (operator-only). */
  outbox: () => get<OutboxList>("/api/outbox"),
  /** `GET /api/outbox?effect_id=` — one item, rendered post included. */
  outboxItem: (effectId: string) =>
    get<OutboxDetail>(`/api/outbox?effect_id=${encodeURIComponent(effectId)}`),
  connectionProviders,
  connectionProviderConnect,
  calendarSetup,
  calendarConnect,
  calendarAssets,
  calendarPin,
  calendarDisconnect,
  connectionCustodyStatus,
  connections,
  connection,
  connectionSites,
  connectionSelectSite,
  connectionClearSite,
  connectionAssets,
  connectionSelectAsset,
  connectionCreate,
  connectionVisibility,
  connectionRotate,
  connectionRevoke,
  customMcpList,
  customMcpCreate,
  customMcpOAuthStart,
  customMcpSync,
  customMcpUpdateTools,
  customMcpEnableReviewedRead,
  customMcpAllowCatalogReads,
  customMcpAcceptDrift,
  customMcpRotateAuth,
  customMcpUpdateGuide,
  customMcpImportGuide,
  customMcpRevoke,
  tempChannelsList,
  tempChannelDetail,
  tempChannelDecide,
  tempChannelRotatePeer,
  tempChannelClose,
  connectionCheck,
  connectionTest,
  credentialRequests,
  credentialRequest,
  credentialRequestCreate,
  credentialRequestSession,
  credentialRequestSubmit,
  credentialRequestCancel,
  credentialEntryPrepare,
  protectedEntry,
  protectedManagementSession,
  protectedManagementAction,
  protectedManagementStatus,
  workflowPreview,
  workflowPropose,
  milestones,
  projectTimeline,
  moveStage,
  mergeDelivery,
  declineDelivery,
  approvalGate,
  approvalRequests,
  approvalRequest,
  rejectApprovalRequest,
  startManagedReviews,
  approveAndMerge,
  sendBackApproval,
  sendApprovalStepUp,
  verifyApprovalStepUp,
  approveHead,
  approvalState,
  revokeApproval,
  masterSummary,
  masterState,
  masterIdentityUpdate,
  masterInstructions,
  masterCommand,
  masterModels,
  agentSettings,
  saveAgentSettings,
  refreshAgentCatalog,
  syncAgentProfiles,
  previewAgentLaunch,
  updateStatus,
  updateBanner,
  updateCheck,
  startUpdate,
  lane,
  laneAsk,
  laneInstruct,
  laneInterrupt,
  laneStop,
  laneUnfence,
  laneReassign,
  laneSnapshots,
  laneSnapshotDiff,
  laneSnapshotUndo,
  localDaemons,
  localDispatch,
  localDispatchCancel,
  localDispatchRetry,
};
