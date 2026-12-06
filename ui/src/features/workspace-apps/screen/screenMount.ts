import { ApiError } from "../../../lib/apiError";
import { notifyPrivateSessionRequired, privateReadsAllowed, privateSessionGeneration, withPrivateOperation, type PrivateOperation } from "../../../lib/privateSession";
import { sessionHeaders } from "../../../lib/sessionKey";
import type { AppContext, Installation } from "../workspaceApps";
import { revokeTool } from "./screenActions";
import type { ScreenFailure } from "./screenFailure";
import { parseMount, type MountReceipt } from "./screenLifecycle";
import { screenTag } from "./screenProjection";
import type { ScreenPush } from "./screenProtocol";

interface MountRequest {
  installId: string;
  tag: string;
  appName: string;
  contextId?: string | null;
  parentActionToken?: string;
  includeScope?: true;
}

export function requestScreenMount(input: MountRequest, operation: PrivateOperation): Promise<Response> {
  return operation.fetch(`/api/app-installations/${encodeURIComponent(input.installId)}/screens/${encodeURIComponent(input.tag)}/mount`, {
    method: "POST",
    credentials: "same-origin",
    cache: "no-store",
    headers: {
      "Content-Type": "application/json",
      "X-Cadence-Board": "1",
      ...sessionHeaders(),
      // Older shells cannot parse this hosted verb. Negotiate it on either request shape.
      ...(input.appName === "meeting-minutes" ? { "X-Cadence-Minutes-Review": "1" } : {}),
      ...(input.includeScope ? { "X-Cadence-Screen-Launch": "scope-v1" } : {}),
    },
    // Older/native mounts have a closed body. Only the trusted host owns the drawer's parent token.
    body: JSON.stringify({
      ...(input.contextId ? { context_id: input.contextId } : {}),
      ...(input.parentActionToken ? { parent_action_token: input.parentActionToken } : {}),
    }),
  });
}

function isObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

export function mountRefusalCode(body: unknown): string | null {
  if (!isObject(body)) return null;
  return typeof body.code === "string" ? body.code
    : isObject(body.error) && typeof body.error.code === "string" ? body.error.code : null;
}

/** The shell owns this receipt until one outlet of the exact scope consumes it. */
export interface PreparedScreenMount {
  take(projection: ScreenPush, operation: PrivateOperation): MountReceipt | null;
  discard(): void;
}

interface ScreenLaunch {
  scope: [Installation, AppContext[]];
  mount: PreparedScreenMount;
}

export class ScreenLaunchError extends ApiError {
  constructor(readonly failure: ScreenFailure) {
    super("Could not load this app", failure.kind === "refused" ? failure.status : 502);
  }
}

export async function readScreenLaunch(
  input: Pick<MountRequest, "installId" | "tag" | "appName">,
  signal: AbortSignal,
): Promise<ScreenLaunch | null> {
  // The hosted document cap lasts one minute. Do not hand a resumed render a stale one.
  const usableUntil = performance.now() + 45_000;
  return withPrivateOperation(async (operation) => {
    const response = await requestScreenMount({ ...input, includeScope: true }, operation);
    const body: unknown = await response.json().catch(() => null);
    operation.assertCurrent();
    if (response.status !== 201) {
      const code = mountRefusalCode(body);
      if (response.status === 409 && code === "screen_launch_scope_unavailable") return null;
      notifyPrivateSessionRequired(response.status, body, operation);
      throw new ScreenLaunchError({ kind: "refused", status: response.status, code });
    }
    const generation = operation.generation;
    let receipt = isObject(body) ? parseMount(body.receipt, input.tag) : null;
    const discard = () => {
      const token = receipt?.action_token;
      receipt = null;
      if (token && generation === privateSessionGeneration() && privateReadsAllowed()) void revokeTool(token);
    };
    const scope = isObject(body) ? body.scope : null;
    // These are the existing detail/context DTOs. Prove the fields that bind them to this mount.
    const { installation, contexts } = isObject(scope)
      ? scope as Partial<{ installation: Installation; contexts: AppContext[] }>
      : {};
    const context = Array.isArray(contexts) && contexts.length === 1 ? contexts[0] : null;
    if (
      !receipt || !installation || installation.install_id !== input.installId || installation.name !== input.appName ||
      typeof installation.digest !== "string" || !/^sha256:[a-f0-9]{64}$/.test(installation.digest) ||
      installation.removed != null || (installation.state ?? "active") !== "active" ||
      installation.approval?.state !== "approved" || !Array.isArray(installation.files) ||
      installation.files.some((file) => typeof file !== "string") || screenTag(installation) !== input.tag ||
      !contexts || !context || context.install_id !== input.installId || context.state !== "active" ||
      context.digest !== installation.digest || typeof context.id !== "string" || !context.id ||
      typeof context.config?.label !== "string" ||
      (receipt.host_contract === "screen-records.v1" &&
        (receipt.install_id !== installation.install_id || receipt.context_id !== context.id || receipt.digest !== context.digest))
    ) {
      discard();
      throw new ScreenLaunchError({ kind: "invalid_receipt" });
    }
    return {
      scope: [installation, contexts],
      mount: {
        take(projection, current) {
          current.assertCurrent();
          if (current.generation !== generation || performance.now() >= usableUntil ||
            projection.install_id !== input.installId || projection.tag !== input.tag ||
            projection.digest !== context.digest || projection.context_id !== context.id) {
            discard();
            return null;
          }
          const mounted = receipt;
          receipt = null;
          return mounted;
        },
        discard,
      },
    };
  }, signal);
}
