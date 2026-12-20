import type { IssueCard, IssueDetail } from "../types";
import { ConditionalGet } from "../conditionalGet";
import { ApiError, errorMessage } from "../apiError";
import { sessionKey, sessionHeaders } from "../sessionKey";
import {
  bindPrivateAbort,
  privateFetch,
  privateReadsAllowed,
  privateSessionGeneration,
  usingPrivateOperation,
  type PrivateOperation,
} from "../privateSession";

const conditional = new ConditionalGet(
  (input, init) => fetch(input, init),
  () => `${sessionKey() ?? ""}:${privateSessionGeneration()}`,
);

async function readConditional<T>(path: string, signal: AbortSignal | undefined, operation: PrivateOperation | null): Promise<T> {
  const protectedRead = !path.startsWith("/api/meta");
  const generation = operation?.generation ?? privateSessionGeneration();
  if (protectedRead) operation?.assertCurrent();
  const controller = new AbortController();
  const stopCaller = signal ? bindPrivateAbort(controller, signal) : () => {};
  const stopOperation = operation ? bindPrivateAbort(controller, operation.signal) : () => {};
  const stop = () => {
    stopCaller();
    stopOperation();
  };
  try {
    if (controller.signal.aborted) throw new DOMException("The private session changed", "AbortError");
    const { response: resp, value } = await conditional.get<T>(path, sessionHeaders(), controller.signal);
    if (operation) operation.assertCurrent();
    else if (generation !== privateSessionGeneration() || (protectedRead && !privateReadsAllowed())) {
      throw new Error("Session changed during request");
    }
    if (!resp.ok && !(resp.status === 304 && value !== undefined)) {
      const body = await resp.json().catch(() => null);
      if (operation) operation.assertCurrent();
      else if (generation !== privateSessionGeneration()) throw new Error("Session changed during response");
      const code = body?.code ?? body?.error?.code;
      if (protectedRead && resp.status === 401 && (code === "board_session_required" || code === "operator_session_required") && typeof window !== "undefined") {
        window.dispatchEvent(new Event("cadence:session-required"));
      }
      throw new ApiError(
        errorMessage(body, `${resp.status} ${resp.statusText}`),
        resp.status,
        body ? { ...body, code } : undefined,
      );
    }
    if (operation) operation.assertCurrent();
    return value as T;
  } finally {
    stop();
  }
}

export async function get<T>(path: string, signal?: AbortSignal, operation?: PrivateOperation): Promise<T> {
  const protectedRead = !path.startsWith("/api/meta");
  if (!protectedRead) return readConditional<T>(path, signal, null);
  if (!operation && !privateReadsAllowed()) throw new Error("Session verification required");
  return usingPrivateOperation(operation, (op) => readConditional<T>(path, signal, op), signal);
}

export interface WriteResp {
  issue: IssueDetail;
  card: IssueCard;
  /** The write succeeded, but only a scoped GET can supply runtime state. */
  tracker_only?: boolean;
  warnings?: string[];
  /** Create only: the idempotency key answered a ticket an earlier call made. */
  replayed?: boolean;
}

/** `GET /api/issues/<id>/kickoff` — enough for the drawer confirm. */
export interface KickoffOptions {
  defaults: {
    group?: string | null;
    provider?: string | null;
    model?: string | null;
    effort?: string | null;
  };
}

/**
 * The board's write shape: non-simple content type + the custom header.
 * A cross-site page cannot send either without a preflight, and the
 * server answers no preflight — so a rejected write here means a real
 * server-side refusal, not a CORS artefact.
 */
export async function write<T extends object | undefined>(
  method: "POST" | "PATCH" | "DELETE",
  path: string,
  body?: T,
  operation?: PrivateOperation,
): Promise<WriteResp> {
  return usingPrivateOperation(operation, async (op) => {
    const resp = await privateFetch(path, {
      method,
      headers: {
        "Content-Type": "application/json",
        "X-Cadence-Board": "1",
        ...sessionHeaders(),
      },
      body: body === undefined ? undefined : JSON.stringify(body),
    }, op);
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
}

export function unwrapPostJson<T>(status: number, fallbackMessage: string, parsed: unknown): T {
  if (status < 200 || status >= 300) {
    const record =
      parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)
        ? (parsed as Record<string, unknown>)
        : null;
    const nested =
      record && typeof record.error === "object" && record.error !== null && !Array.isArray(record.error)
        ? (record.error as Record<string, unknown>)
        : null;
    const nestedCode =
      typeof record?.code === "string" && record.code.length > 0
        ? record.code
        : typeof nested?.code === "string" && nested.code.length > 0
          ? nested.code
          : undefined;
    throw new ApiError(
      errorMessage(parsed, fallbackMessage),
      status,
      record ? { ...record, ...(nestedCode === undefined ? {} : { code: nestedCode }) } : undefined,
    );
  }
  return parsed as T;
}

async function jsonWrite<T>(
  method: "POST" | "PUT" | "PATCH",
  path: string,
  body: object,
  operation?: PrivateOperation,
): Promise<T> {
  return usingPrivateOperation(operation, async (op) => {
    const resp = await privateFetch(path, {
      method,
      headers: {
        "Content-Type": "application/json",
        "X-Cadence-Board": "1",
        ...sessionHeaders(),
      },
      body: JSON.stringify(body),
    }, op);
    const parsed = await resp.json().catch(() => null);
    op.assertCurrent();
    return unwrapPostJson<T>(resp.status, `${resp.status} ${resp.statusText}`, parsed);
  });
}

/** A board write that answers its own JSON (not an issue `WriteResp`). */
export function post<T>(path: string, body: object, operation?: PrivateOperation): Promise<T> {
  return jsonWrite<T>("POST", path, body, operation);
}

/** A board write whose verb is PUT and which answers its own JSON. */
export function put<T>(path: string, body: object, operation?: PrivateOperation): Promise<T> {
  return jsonWrite<T>("PUT", path, body, operation);
}

/** A board write whose verb is PATCH and which answers its own JSON. */
export function patch<T>(path: string, body: object, operation?: PrivateOperation): Promise<T> {
  return jsonWrite<T>("PATCH", path, body, operation);
}

/** A board delete whose response is its own JSON. */
export async function del<T>(path: string, operation?: PrivateOperation): Promise<T> {
  return usingPrivateOperation(operation, async (op) => {
    const resp = await privateFetch(path, {
      method: "DELETE",
      headers: {
        "X-Cadence-Board": "1",
        ...sessionHeaders(),
      },
    }, op);
    const parsed = await resp.json().catch(() => null);
    op.assertCurrent();
    return unwrapPostJson<T>(resp.status, `${resp.status} ${resp.statusText}`, parsed);
  });
}

function textField(record: object, key: string): string | undefined {
  if (!Object.prototype.hasOwnProperty.call(record, key)) return undefined;
  const value: unknown = Reflect.get(record, key);
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

/** Local `{error, code}` and hosted `{error:{code,message}}` upload refusals. */
export function refusedUpload(body: unknown, status: number, statusText: string): { message: string; code?: string } {
  const fallback = `${status} ${statusText}`.trim();
  if (body === null || typeof body !== "object" || Array.isArray(body)) return { message: fallback };
  const topCode = textField(body, "code");
  const error: unknown = Reflect.get(body, "error");
  if (typeof error === "string" && error.length > 0) return { message: error, code: topCode };
  if (error !== null && typeof error === "object" && !Array.isArray(error)) {
    return {
      message: textField(error, "message") ?? fallback,
      code: topCode ?? textField(error, "code"),
    };
  }
  return { message: fallback, code: topCode };
}
