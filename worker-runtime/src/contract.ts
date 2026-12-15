/**
 * The provider-neutral contract of the Cadence hosted runtime.
 *
 * This module is the whole application-facing seam: no engine SDK type,
 * registry, hook, prompt section or provider model crosses it. The concrete
 * engine stays a private implementation detail.
 */

/**
 * Stable identity of one durable model request.
 *
 * It names the request the funding ledger keys on: the conversation, the
 * durable generation task (stable across provider retries and crash recovery)
 * and the transcript cutoff (which advances per tool round). A caller never
 * parses engine state to obtain it.
 */
export interface GenerationIdentity {
  /** Conversation id; the durable root is `"1"`. */
  readonly conversation: string;
  /** The durable generation task id. */
  readonly task: string;
  /** The transcript entry this request was cut at. */
  readonly cutoff: string;
}

/**
 * The host-verified app scope of one operation.
 *
 * `installId` names the installed app and `contextId` one of its contexts;
 * `contextId` is absent (or `null`) for an installation-only binding. The host
 * proves both against its own canonical store before it submits, so the runtime
 * only validates the shape and never accepts a scope from model output or from
 * a browser field. Home is the absence of a scope, not a scope with empty
 * parts.
 *
 * Both parts follow the board's binding grammar (1–128 characters of
 * `[A-Za-z0-9_-]`), so the binding the transcript projects is exactly the
 * `{install_id, context_id?}` object a retry can send back.
 */
export type AppScope = {
  readonly installId: string;
  readonly contextId?: string;
};

/** One stored transcript entry, as the board renders it. */
export interface ThreadEntry {
  seq: number;
  role: string;
  kind: string;
  text: string;
  /** The recorded id of an operator input or host notice, never inferred from text. */
  message?: string;
  /** When the engine recorded this message (ISO 8601). Absent when it has no real time. */
  created?: string;
  payload?: {
    redacted?: true;
    tool_use_id?: string;
    is_error?: true;
    /** Safe terminal failure projection; never raw provider diagnostics. */
    status?: "failed";
    error?: string;
    /**
     * The verified app binding of an operator input, in the board's own stored
     * shape (`{install_id, context_id?}`), so a retry can send the original
     * binding back unchanged.
     */
    app?: { install_id: string; context_id?: string };
    /** A host's artifact card, with the board's `kind: "artifact"`; never the content. */
    id?: string;
    version?: number;
    kind?: string;
    title?: string;
    bytes?: number;
    digest?: string;
  };
}

/**
 * The minimal per-call surface a tool receives. Deliberately not the engine's
 * task model, registry or `executeTool` authority: a tool can identify its
 * stable key and read the run clock, nothing more.
 */
export interface ToolInvocation {
  readonly conversationId: number;
  readonly taskId: number;
  /** Epoch milliseconds, from the engine's run clock. */
  now(): number;
  /**
   * The app scope of the turn this call belongs to: the common scope of every
   * input of the run, as those operations were admitted. Absent for a Home
   * operation. A call with no active run to attribute it to is refused, never
   * run as Home.
   */
  readonly app?: AppScope;
}

/** Per-call cancellation surface. */
export interface ToolContext {
  readonly abortSignal?: AbortSignal;
}

/** A tool result presented to the model; only text is projected to the board. */
export type ToolContent =
  | { readonly type: "text"; readonly text: string }
  | {
      readonly type: "image";
      /** Base64-encoded image bytes, without a data URL prefix. */
      readonly data: string;
      readonly mimeType: "image/png" | "image/jpeg" | "image/webp";
    };

/** What a tool returns to the model. */
export interface ToolResult {
  /** Text and optional bounded image parts; omitted means no output of its own. */
  readonly output?: readonly ToolContent[];
  readonly isError?: boolean;
  /** Host-selected lower snake case code (at most 48 characters); only retained for errors, never model output. */
  readonly reasonCode?: string;
}

// Private engine record metadata, not part of the board or model message.
export const HOST_TOOL_FAILURE_REASON_KEY = "cadenceHostReasonCode";
export const MAX_TOOL_FAILURE_REASON_LENGTH = 48;

export function isToolFailureReasonCode(value: unknown): value is string {
  return typeof value === "string"
    && value.length <= MAX_TOOL_FAILURE_REASON_LENGTH
    && /^[a-z][a-z0-9_]*$/.test(value);
}

/**
 * One declared capability.
 *
 * `execute` is a method, so a typed handler (`RuntimeTool<{issueId: string}>`)
 * assigns to `RuntimeTool` without a cast. `parameters` is a plain JSON
 * schema; the engine validates the original arguments without coercion before `execute`.
 */
export interface RuntimeTool<Input = unknown> {
  readonly name: string;
  readonly description: string;
  readonly parameters: Readonly<Record<string, unknown>>;
  /** Whether an interrupted execution may rerun on recovery. Default `unsafe`. */
  readonly replay?: "safe" | "unsafe";
  /** Whether concurrent calls in one round may overlap. Defaults to `sequential` (fail-closed) when omitted. */
  readonly executionMode?: "parallel" | "sequential";
  /** Stop after two schema-rejected rounds for this tool without a clean success in between. */
  readonly retryInvalidInputOnce?: true;
  /** Map the first schema error's original JSON pointer and keyword to a private failure reason code. */
  readonly schemaFailureReason?: (path: string, keyword: string) => string | undefined;
  execute(
    input: Input,
    invocation: ToolInvocation,
    context: ToolContext,
  ): Promise<ToolResult>;
}

/**
 * One named group of tools. The system prompt and skill profile belong to the
 * runtime, so an application never supplies sections or hooks.
 */
export interface RuntimeTools {
  readonly name: string;
  readonly tools?: readonly RuntimeTool[];
}

/**
 * The committed assistant identity a host has for one conversation.
 *
 * This is domain data only: the host resolves and validates its own canonical
 * store and supplies the result. The runtime decides how the committed identity
 * reaches the model and never accepts a prompt string, a model message, an
 * engine hook or an SDK type through this seam.
 *
 * - `personal` is actor-private: it belongs to the actor who owns the
 *   conversation. `user_name` and `preferences` are private context and must
 *   not be copied into any public projection.
 * - `workspace` is the shared operator-managed coordinator identity. It has no
 *   personal address or preferences.
 * - `company_agent` is one company agent's identity and job, not a tool grant
 *   or the member's private profile.
 * - `agent_profile` is an external session's profile context, not an
 *   authenticated agent, tool grant or the member's private profile.
 */
export interface WorkspaceCompanyContext {
  /** Bounded overview from `wiki/global/COMPANY.md` (<= 1200 chars); scrubbed and framed as untrusted data at render time. */
  readonly company_summary?: string | null;
  /** Bounded workspace norms from `wiki/global/SOUL.md` (<= 800 chars); scrubbed and framed as untrusted data at render time. */
  readonly company_soul?: string | null;
}

export type AssistantIdentityContext =
  | {
      readonly scope: "personal";
      readonly profile: {
        readonly identity: {
          readonly name: string | null;
          readonly tone: string | null;
          readonly look: string;
          readonly revision: number;
        };
        readonly bootstrap_state:
          "pending" | "complete" | "skipped" | "deferred";
        readonly bootstrap_kind?: "owner" | "member" | null;
        readonly user_name: string | null;
        readonly preferences: string | null;
        readonly memory_index?: string | null;
      };
      /** The host's avatar catalogue, in its own established order. */
      readonly avatarLooks: readonly string[];
      /** Shared, read-only workspace company context (`wiki/global/`). */
      readonly workspaceContext?: WorkspaceCompanyContext;
      /**
       * The member's own managed instructions for their assistant: guidance
       * rendered after the identity, not tools, permissions or authority.
       * At most 8000 characters; whitespace-only is absent.
       */
      readonly instructions?: string;
    }
  | {
      readonly scope: "workspace";
      readonly identity: {
        readonly name: string | null;
        readonly tone: string | null;
        readonly look: string;
        readonly revision: string;
      };
      /** Shared, read-only workspace company context (`wiki/global/`). */
      readonly workspaceContext?: WorkspaceCompanyContext;
      /**
       * The owner-managed instructions for the company Master only: guidance
       * rendered after the identity, not tools, permissions or authority.
       * At most 8000 characters; whitespace-only is absent.
       */
      readonly instructions?: string;
    }
  | {
      readonly scope: "company_agent";
      readonly identity: {
        readonly name: string | null;
        readonly look: string;
        /** Plain text, trimmed, 1–2000 characters; only newline controls allowed. */
        readonly responsibilities: string;
        readonly revision: string;
      };
      /** Shared, read-only workspace company context (`wiki/global/`). */
      readonly workspaceContext?: WorkspaceCompanyContext;
    }
  | {
      readonly scope: "agent_profile";
      readonly profile: {
        readonly name: string;
        readonly role: string;
        readonly instructions: string;
        readonly skills: readonly string[];
        readonly revision: number;
      };
    };

/**
 * The current public projection of one board thread.
 *
 * `metadata` is application-owned business identity (for example a public
 * workspace/actor identity projection). The runtime composes it under its own
 * header fields, so a business field can never replace the model, provider,
 * session, turn or queue state. Private per-actor context does not belong here.
 */
export interface ThreadContext {
  readonly conversationId: string;
  readonly metadata: Readonly<Record<string, unknown>>;
}

/**
 * What the host application supplies to one hosted conversation.
 *
 * `requestModel` is the only model path: the runtime never calls a provider,
 * holds provider credentials or chooses a fallback route.
 */
/** A host's addition to the board's thread entries; see `projectThread`. */
export type ThreadProjection = (
  entries: readonly ThreadEntry[],
) => readonly ThreadEntry[];

/**
 * One skill a workspace owner approved (CAD-2395), as the host serves it.
 *
 * `name` follows the bundle tag grammar; `description` is one plain line of at
 * most 240 characters; `body` is the SKILL.md instructions; `references` are
 * `references/<leaf>` text files; `version` names the approved revision (for
 * example its digest). Sizes follow the bundle grammar's skill caps. The
 * runtime lists the skill as `ws-<name>` after its bundled skills, frames
 * everything it returns as untrusted guidance, and drops an entry that breaks
 * a rule rather than truncating it.
 */
export interface WorkspaceSkill {
  readonly name: string;
  readonly description: string;
  readonly body: string;
  readonly references: readonly { readonly path: string; readonly content: string }[];
  readonly version: string;
}

export interface HostedSessionOptions {
  /**
   * Add host entries to what the board reads, on every thread path. It sees a
   * copy of the projection, and changes neither stored records nor what the
   * model receives. Absent, the runtime's entries are returned unchanged.
   *
   * Clients resume from `seq`, so a projection must be synchronous and
   * repeatable, and return ascending positive safe integers that stay stable as
   * the thread grows. Anchor an entry to the record it belongs to (a tool
   * result's `tool_use_id`, not a position), so it is present from the moment
   * that record is, and never add one at or before a `seq` a client may hold.
   * Owner and member views number differently, so derive `seq` from the entries
   * given. A batch runs only on a session commit, so state changed outside one
   * appears at the next commit or reconnect. A throw refuses the read.
   */
  readonly projectThread?: ThreadProjection;
  /** The platform default alias this deployment sends. */
  readonly modelAlias: string;
  /** Retain settlement evidence in a host-authorized dedicated conversation. */
  readonly captureOperationReplies?: boolean;
  /**
   * The model transport accepts image input. Default false: image tool results
   * become an explicit error. A host opting in must validate the resolved
   * model and image pricing for each request; this flag does not select one.
   */
  readonly acceptsToolImages?: boolean;
  /**
   * Maximum images in one model request across the entire history. Defaults
   * to one; set a higher value only when every model the alias may resolve to
   * permits it. The gateway must still validate the model and cost per call.
   */
  readonly maxImagesPerRequest?: 1 | 2 | 3 | 4;
  /**
   * Resolve the images attached to the active run's admitted operations.
   * The runtime supplies the operation ids and common app scope from its own
   * placed entries on every attempt, including retries and recovery. The host
   * must revalidate authority and retained bytes; throwing refuses the model
   * request. Images are transient and are not written into the transcript.
   */
  attachedImages?(
    input: { operationIds: readonly string[]; app: AppScope | null },
    signal?: AbortSignal,
  ): Promise<readonly Extract<ToolContent, { type: "image" }>[]>;
  /**
   * One model request through the platform proxy. The runtime relays the
   * returned bytes unchanged and only observes the served-model label.
   */
  requestModel(
    input: Record<string, unknown>,
    generation: GenerationIdentity,
    signal?: AbortSignal,
  ): Promise<Response>;
  /**
   * Resume one provider stream through the same proxy. Only an engine that
   * resumes streams calls it; without it the runtime refuses, never invents a
   * success.
   */
  resumeModel?(url: string, signal?: AbortSignal): Promise<Response>;
  readonly tools: readonly RuntimeTools[];
  /** Omit the runtime skill tools and their prompt contribution for a tool-free surface. */
  readonly builtInSkills?: false;
  /**
   * Opt in to built-in `search_history` and `read_history` tools bound strictly
   * to this conversation's own non-thinking transcript and live `authorizeTool` gate.
   */
  readonly historySearch?: boolean;
  /**
   * The workspace's approved skills, read once when the conversation's harness
   * opens (CAD-2395). Supply only approved revisions; a draft must never reach
   * here. Absent, or a throw, leaves the bundled skills exactly as they are.
   * A skill never grants, adds or selects a tool.
   */
  workspaceSkills?(): Promise<readonly WorkspaceSkill[]>;
  /**
   * Revalidate the live authority of this conversation before an execution.
   * Runs on every attempt, including a replay whose intent is already durable.
   */
  authorizeTool(name: string): Promise<void>;
  /**
   * The application's refusal for one tool name, or `undefined` to allow it.
   * Consulted for the declared intent and again for each execution.
   */
  toolRefusal(name: string): string | undefined;
  /**
   * The committed identity of this conversation's actor or workspace.
   *
   * Optional for a host without an identity feature. When supplied, the
   * runtime formats it privately, snapshots it once per operation and enforces
   * it on every actual model generation; there is no generic fallback. A
   * refusal must throw (for example a malformed or unavailable committed row),
   * so admission fails closed before new work.
   */
  identity?(): Promise<AssistantIdentityContext>;
  /**
   * The current public projection of this thread, read for each new stream
   * connection so a reconnect observes the current committed identity. A
   * refusal throws; the runtime then fails the connection instead of serving a
   * stale or partial header.
   */
  threadContext?(): Promise<ThreadContext>;
}

/** How one asked turn ended. */
export interface AskResult {
  readonly status: "done" | "unanswered";
  /** The final assistant text, when answered. */
  readonly text: string | undefined;
  readonly operationId: string | undefined;
}

/** Durable status of an exact input. Unconfirmed is never proof it did not run. */
export type OperationReply =
  | { readonly state: "answered"; readonly operationId: string; readonly text: string }
  | { readonly state: "pending" | "unanswered" | "unconfirmed"; readonly operationId: string };

/** One submission the runtime has not settled yet. */
export interface PendingOperation {
  /** The id the input was submitted under: the board's message id for a send. */
  readonly operationId: string;
  readonly status: "queued" | "running" | "parked";
}

/**
 * Read-only evidence from the engine's durable records. A settled or absent
 * result also requires the entire session to be at rest. Absence is not a
 * dispatch fence; callers must separately prevent or await admission.
 */
export type OperationSettlement =
  | {
      readonly state: "settled";
      readonly operationId: string;
      readonly conversation: string;
      readonly submission: string;
      readonly status: "done" | "unanswered";
    }
  | {
      readonly state: "absent" | "unknown";
      readonly operationId: string;
      readonly conversation: string;
    };

/** Cheap header state for a conversation. */
export interface HostedState {
  readonly running: boolean;
  /** The running operation's id, so the board can name and stop that turn. */
  readonly message: string | null;
  readonly queued: number;
  /** The queued operations' ids: stopping the running turn withdraws them. */
  readonly queuedMessages: readonly string[];
  readonly model: string;
  /**
   * The runtime's own sentence for a blocking compaction that failed and ended
   * its run without an answer, or `null`. Never provider text.
   */
  readonly compactionFailure: string | null;
}

/** A known engine failure of the latest run, not a terminal session outcome. */
export type HostedRunFailureCode =
  | "model_error"
  | "no_model"
  | "faulted"
  | "orphaned"
  | "interrupted"
  | "restart_limit"
  | "turn_limit";

/** Content-free durable evidence for one hosted execution generation. */
export interface HostedSessionSummary {
  /** Opaque and stable within the host across eviction and subsequent operations. */
  readonly sessionId: string;
  /** First and latest recorded activity, in Unix milliseconds. Null if unrecorded. */
  readonly startedAt: number | null;
  readonly lastActivityAt: number | null;
  /** Open does not imply running. Reset is a verified boundary, not a successful run. */
  readonly status: "open" | "reset";
  /** Time of the closing reset, if that reset recorded a time. */
  readonly endedAt: number | null;
  readonly lastRunFailureCode: HostedRunFailureCode | null;
}

export type HostedSessionInspection =
  | { readonly state: "observed"; readonly session: HostedSessionSummary }
  | { readonly state: "unobserved" | "unknown" };

export type HostedInputSettlement =
  | { outcome: "answered" }
  | { outcome: "unanswered"; reason: HostedRunFailureCode | "aborted" | "reset" | "stale" | "nothing_to_answer" | null };

/** Committed observations, not inferred turn outcomes. No conversation content. */
export type HostedTurnDiagnosticEvent = { at: number | null } & (
  | { kind: "input"; messageId: string; settlement: HostedInputSettlement | null }
  | { kind: "tool_call"; toolName: string; toolUseId: string }
  | { kind: "tool_result"; toolName: string | null; toolUseId: string; outcome: "ok" | "error"; reasonCode?: string }
  | {
      kind: "model_attempt";
      model: string | null;
      responseModel: string | null;
      stopReason: "stop" | "length" | "toolUse" | "error" | "aborted" | "pending" | "deferred" | null;
      httpStatus: number | null;
      providerCode: "auth" | "rate-limit" | "not-found" | "bad-request" | "provider-error" | "gateway-error" | "unknown" | null;
    }
  | { kind: "evidence_gap"; code: "record_too_large" | "too_many_events" | "identifier_unavailable" }
);

export interface HostedTurnDiagnosticsPage {
  events: HostedTurnDiagnosticEvent[];
  /** Exclusive position for the next (older) page of the same runtime generation. */
  nextBefore: number | null;
}

/** Shown when a blocking compaction failed and its run ended without an answer. */
export const COMPACTION_FAILURE_TEXT =
  "The conversation could not be compacted. Start a fresh conversation or split the task and retry.";

/**
 * CAD-2430: the same sentence naming why, by the runtime's own category, so an
 * operator can tell a summary that ran too long from an interrupted or
 * unavailable model. Never provider text. The engine does not repeat a failed
 * compaction for the next message, so sending again continues the conversation.
 */
const COMPACTION_FAILURE_BY_REASON: Readonly<Record<string, string>> = {
  output_limit:
    "The conversation could not be compacted: its summary ran past the length limit. Send your message again to continue, or start a fresh conversation.",
  interrupted:
    "The conversation could not be compacted: summarizing it was interrupted. Send your message again to continue, or start a fresh conversation.",
  no_model:
    "The conversation could not be compacted: no model is available to summarize it. Send your message again to continue, or start a fresh conversation.",
  model_error:
    "The conversation could not be compacted: the model could not write its summary. Send your message again to continue, or start a fresh conversation.",
};

/** The board sentence for a failed blocking compaction, by reason category. */
export function compactionFailureText(reason: string): string {
  return COMPACTION_FAILURE_BY_REASON[reason] ?? COMPACTION_FAILURE_TEXT;
}

/**
 * The entry kind this runtime stores an operator submission as, and the
 * metadata kind an application records a chat message under.
 */
export const BOARD_MESSAGE_KIND = "tenant.board.message";

/** A host-authored reminder: visible in the board thread, not a model message. */
export const BOARD_REMINDER_KIND = "tenant.board.reminder";

/**
 * Version of the bundled operational skill catalog that applications stamp
 * onto domain drafts. The engine fingerprints its rendered catalog separately.
 */
export const OPERATIONAL_SKILL_VERSION = "tenant-operations-1";

/** Whether a turn is running and how many inputs are queued. */
export interface MasterStatus {
  readonly running: boolean;
  readonly queued: number;
  /** The running turn's message id. Absent or null means it is not known. */
  readonly message?: string | null;
  /** The runtime's own sentence for a failed blocking compaction, or null. */
  readonly compactionFailure?: string | null;
}
