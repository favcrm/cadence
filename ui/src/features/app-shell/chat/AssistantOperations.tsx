import { useEffect, useRef, useState } from "react";
import { api, ApiError } from "../../../lib/api";
import { subscribeMasterChanged } from "../../../lib/masterChanged";
import { useTranslate } from "../../../lib/locale";
import Button from "../../../ui/Button";
import { AssistantOperationCard } from "./AssistantOperationCard";
import {
  availabilityLabel,
  isActiveOperation,
  MEDIA_INSTRUCTION_LIMIT,
  parseAction,
  parseOperation,
  parsePermission,
  record,
  type Action,
  type Operation,
  type Permission,
  type PrepareCapability,
} from "./assistantOperationsModel";

export { matchesPrepareReceipt } from "./assistantOperationsModel";
export type { PrepareCapability } from "./assistantOperationsModel";

interface AssistantData {
  scopeKey: string;
  connectionRevision: number | null;
  actions: Action[];
  operations: Operation[];
  permissions: Permission[];
  prepare: PrepareCapability | null;
  error: string | null;
  /** The app's assistant descriptor is not consented yet: a calm, permanent-until-approved state. */
  consent: boolean;
}
function emptyData(scopeKey: string): AssistantData {
  return { scopeKey, connectionRevision: null, actions: [], operations: [], permissions: [], prepare: null, error: null, consent: false };
}

/** How a failed read settles. `none`: the app declares no assistant actions
 *  (a valid, permanent state, so no panel). `consent`: the descriptor awaits
 *  approval (a calm notice). `error`: a real failure, the error with Retry. */
export type ReadOutcome = "none" | "consent" | "error";
export function readFailure(e: unknown): ReadOutcome {
  if (e instanceof ApiError && e.status === 404) return "none";
  if (e instanceof ApiError && e.status === 409 && /not consented/i.test(e.message)) return "consent";
  return "error";
}

/** The one reader of one installation/context, as seen by the component. */
interface Poller {
  alive: () => boolean;
  /** A decision, revoke or block was confirmed: reads begun before it are dropped, and one read follows it. */
  written: () => Promise<void>;
  refresh: () => Promise<void>;
}

// A confirmed write can outlive its originating pane. Notify just the active
// readers of that installation/context, including readers that remounted.
const operationWriteListeners = new Set<(installId: string, contextId: string) => void>();
export function notifyAssistantOperationWrite(installId: string, contextId: string): void {
  for (const listener of operationWriteListeners) listener(installId, contextId);
}

export default function AssistantOperations({ installId, contextId, canDecide, appPath, screenTag, appLabel, connectionRevision, onPendingChange, onPrepareChange }: {
  installId: string;
  contextId: string;
  canDecide: boolean;
  /** The verified canonical `/apps/<key>` path; resource links emit it. Null means no links. */
  appPath: string | null;
  /** The installed screen's tag, for Open in canvas. Null means no such action. */
  screenTag: string | null;
  appLabel: string | null;
  /** The transcript snapshot this scope must reconcile before actions become live. */
  connectionRevision: number;
  onPendingChange: (pending: boolean, reconciledRevision: number | null) => void;
  onPrepareChange: (capability: PrepareCapability | null, reconciledRevision: number | null) => void;
}) {
  const t = useTranslate();
  const scopeKey = JSON.stringify([installId, contextId]);
  const contextReady = installId !== "" && contextId !== "";
  const poller = useRef<Poller | null>(null);
  const connection = useRef(connectionRevision);
  connection.current = connectionRevision;
  const [data, setData] = useState<AssistantData>(() => emptyData(scopeKey));
  const [busyState, setBusyState] = useState<{ scopeKey: string; id: string | null }>({ scopeKey, id: null });
  const [expanded, setExpanded] = useState(false);
  const visible = data.scopeKey === scopeKey ? data : emptyData(scopeKey);
  const busy = busyState.scopeKey === scopeKey ? busyState.id : null;
  // Current activity stays inline; completed succeeded/denied receipts sit
  // behind an explicit count-labelled history disclosure, all reachable.
  const activeOperations = visible.operations.filter(isActiveOperation);
  const completedOperations = visible.operations.filter((operation) => !isActiveOperation(operation));
  const pendingDecision = activeOperations.some((operation) => operation.status === "pending_permission");
  const reconciledRevision = contextReady ? visible.connectionRevision : connectionRevision;
  useEffect(() => {
    onPendingChange(pendingDecision, reconciledRevision);
  }, [pendingDecision, reconciledRevision, onPendingChange]);
  useEffect(() => {
    onPrepareChange(visible.error ? null : visible.prepare, reconciledRevision);
  }, [visible.prepare, visible.error, reconciledRevision, onPrepareChange]);

  useEffect(() => {
    // An unresolved context owns no poller and sends no assistant requests.
    if (!contextReady) {
      setData(emptyData(scopeKey));
      return;
    }
    // One effect run owns one scope. A scope change or unmount ends it, so
    // its in-flight read can never render into the new scope.
    let alive = true;
    let inFlight: Promise<void> | null = null;
    // Set when the in-flight read may predate a write, or was dropped by one.
    let requeue = false;
    // Bumped by every confirmed write; a read that began earlier is stale.
    let epoch = 0;

    const readOnce = async (): Promise<void> => {
      const startedAt = epoch;
      const startedConnection = connection.current;
      try {
        // Wait for every sibling to settle: a failed read must not release the batch while others are in flight.
        const [actions, operations, permissions] = await Promise.allSettled([
          api.assistantActions(installId, contextId),
          api.assistantOperations(installId, contextId),
          api.assistantPermissions(installId, contextId),
        ]);
        if (!alive) return;
        if (epoch !== startedAt) { requeue = true; return; }
        if (actions.status === "rejected") throw actions.reason;
        if (operations.status === "rejected") throw operations.reason;
        if (permissions.status === "rejected") throw permissions.reason;
        const actionResponse = actions.value;
        const operationResponse = operations.value;
        const permissionResponse = permissions.value;
        const prepare = record(actionResponse.prepare);
        const maxBytes = prepare?.max_instruction_bytes;
        const mediaTypes = prepare?.source_media_types;
        const capability: PrepareCapability | null =
          prepare?.action_id === "media.refine.prepare" &&
          typeof maxBytes === "number" && Number.isSafeInteger(maxBytes) && maxBytes > 0 &&
          Array.isArray(mediaTypes) && mediaTypes.length > 0 &&
          mediaTypes.every((value) => typeof value === "string" && /^image\/[a-z0-9][a-z0-9!#$&^_.+-]*$/.test(value))
            ? { maxBytes: Math.min(maxBytes, MEDIA_INSTRUCTION_LIMIT), sourceMediaTypes: mediaTypes } : null;
        if (!Array.isArray(actionResponse.actions) || !Array.isArray(operationResponse.operations) || !Array.isArray(permissionResponse.permissions)) {
          throw new Error("The assistant service returned an invalid response.");
        }
        setData({
          scopeKey,
          connectionRevision: startedConnection,
          actions: actionResponse.actions.map(parseAction).filter((v): v is Action => v !== null),
          operations: operationResponse.operations.map((row) => parseOperation(record(row)?.operation ?? row)).filter((v): v is Operation => v !== null),
          permissions: permissionResponse.permissions.map((row) => parsePermission(record(row)?.permission ?? row)).filter((v): v is Permission => v !== null),
          prepare: capability,
          error: null,
          consent: false,
        });
      } catch (e) {
        if (!alive) return;
        if (epoch !== startedAt) { requeue = true; return; }
        const outcome = readFailure(e);
        if (outcome === "none") {
          setData({ ...emptyData(scopeKey), connectionRevision: startedConnection });
        } else if (outcome === "consent") {
          setData({ ...emptyData(scopeKey), connectionRevision: startedConnection, consent: true });
        } else {
          setData((previous) => ({
            ...(previous.scopeKey === scopeKey ? previous : emptyData(scopeKey)),
            error: "Assistant activity could not be loaded. Please retry.",
          }));
        }
      }
    };

    const run = async (): Promise<void> => {
      do {
        requeue = false;
        await readOnce();
      } while (requeue && alive);
      // Synchronous from here on: a request made after this starts a new read.
      inFlight = null;
    };
    const start = (): Promise<void> => {
      const pending = run();
      inFlight = pending;
      return pending;
    };
    // Routine reads join the one in flight: at most one batch per scope.
    const poll = (): Promise<void> => inFlight ?? start();
    const written = (): Promise<void> => {
      epoch += 1;
      if (inFlight) {
        requeue = true;
        return inFlight;
      }
      return start();
    };
    // Visibility resumes and `master` frames re-read; a hidden tab reads when shown.
    // A frame invalidates reads begun before it (epoch + requeue), so a
    // pre-change batch can never swallow the notification.
    const resumeRead = () => {
      if (alive && !document.hidden) void written();
    };
    const onOperationWrite = (writtenInstall: string, writtenContext: string) => {
      if (writtenInstall === installId && writtenContext === contextId) void written();
    };

    const handle: Poller = { alive: () => alive, written, refresh: poll };
    // No context yet: nothing to ask for (an empty context ID is a 400).
    if (contextId === "") return;
    poller.current = handle;
    document.addEventListener("visibilitychange", resumeRead);
    const unsubscribeMaster = subscribeMasterChanged(resumeRead);
    operationWriteListeners.add(onOperationWrite);
    return () => {
      alive = false;
      document.removeEventListener("visibilitychange", resumeRead);
      operationWriteListeners.delete(onOperationWrite);
      unsubscribeMaster();
      if (poller.current === handle) poller.current = null;
    };
  }, [installId, contextId, scopeKey, contextReady]);
  useEffect(() => {
    // Reconcile a new transcript snapshot through the existing write fence.
    // Keep the scope's handle alive so in-flight decisions still settle.
    void poller.current?.written();
  }, [scopeKey, connectionRevision]);

  const hasRunningOperation = visible.operations.some((operation) => operation.status === "running");
  useEffect(() => {
    if (!contextReady || !hasRunningOperation) return;
    const BACKOFF_MS = [5_000, 8_000, 10_000] as const;
    let cancelled = false;
    let attempt = 0;
    let timer: number | undefined;
    const schedule = () => {
      if (cancelled || document.hidden) return;
      const delay = BACKOFF_MS[Math.min(attempt, BACKOFF_MS.length - 1)];
      timer = window.setTimeout(() => {
        timer = undefined;
        if (cancelled || document.hidden) return;
        attempt = Math.min(attempt + 1, BACKOFF_MS.length - 1);
        const handle = poller.current;
        if (!handle || !handle.alive()) return;
        void handle.refresh().finally(() => {
          if (!cancelled) schedule();
        });
      }, delay);
    };
    const onVisibility = () => {
      if (document.hidden) {
        if (timer !== undefined) {
          window.clearTimeout(timer);
          timer = undefined;
        }
      } else if (timer === undefined) {
        attempt = 0;
        schedule();
      }
    };
    document.addEventListener("visibilitychange", onVisibility);
    schedule();
    return () => {
      cancelled = true;
      document.removeEventListener("visibilitychange", onVisibility);
      if (timer !== undefined) window.clearTimeout(timer);
    };
  }, [contextReady, hasRunningOperation, scopeKey]);

  const runWrite = async (busyId: string, write: () => Promise<unknown>, failure: string) => {
    const handle = poller.current;
    if (!handle) return;
    const expectedScope = scopeKey;
    setBusyState({ scopeKey: expectedScope, id: busyId });
    try {
      await write();
      // The write is confirmed: the list must be read again after it, not from an older read.
      if (handle.alive()) await handle.written();
    } catch {
      if (handle.alive()) setData((previous) => ({ ...(previous.scopeKey === expectedScope ? previous : emptyData(expectedScope)), error: failure }));
    } finally {
      if (handle.alive()) setBusyState({ scopeKey: expectedScope, id: null });
    }
  };
  const decide = (operation: Operation, decision: "allow_once" | "allow_always" | "deny") =>
    runWrite(operation.id, () => api.assistantDecision(installId, operation.id, { decision, expected_revision: operation.revision }),
      "The permission decision could not be saved. Reload and try again.");
  const revoke = (permission: Permission) =>
    runWrite(permission.id, () => api.assistantRevoke(installId, permission.id, { expected_revision: permission.revision }),
      "The permission could not be revoked. Reload and try again.");
  const block = (permission: Permission) =>
    runWrite(`block:${permission.id}`, () => api.assistantBlock(installId, contextId, { action_id: permission.action_id, resource_id: permission.resource_id }),
      "The action could not be blocked. Reload and try again.");

  if (!visible.actions.length && !visible.operations.length && !visible.permissions.length && !visible.error && !visible.consent) return null;
  return (
    <section className="app-assistant-activity" aria-label={t("Assistant activity")}>
      <div className="app-assistant-section-head">
        <h2 className="text-label text-ink-100">{t("Assistant activity")}</h2>
        <button type="button" className="lnk text-micro" aria-expanded={expanded} onClick={() => setExpanded((v) => !v)}>
          {expanded ? t("Hide permissions and actions") : t("Actions & permissions")}
        </button>
      </div>
      {visible.consent && <p className="text-micro text-ink-400" role="status">{t("Approve the app to enable assistant actions.")}</p>}
      {visible.error && <p className="text-micro text-fail" role="alert">{visible.error} <button className="lnk" type="button" onClick={() => void poller.current?.refresh()}>{t("Retry")}</button></p>}
      {activeOperations.map((operation) => <AssistantOperationCard key={operation.id} operation={operation} installId={installId} contextId={contextId} appPath={appPath} screenTag={screenTag} appLabel={appLabel} busy={busy === operation.id || !canDecide} decide={decide} />)}
      {completedOperations.length > 0 && (
        <details className="app-assistant-history">
          <summary className="text-micro">{t("Completed activity")} ({completedOperations.length})</summary>
          <div className="app-assistant-history-list">
            {completedOperations.map((operation) => <AssistantOperationCard key={operation.id} operation={operation} installId={installId} contextId={contextId} appPath={appPath} screenTag={screenTag} appLabel={appLabel} busy={busy === operation.id || !canDecide} decide={decide} />)}
          </div>
        </details>
      )}
      {expanded && (
        <div className="app-assistant-settings">
          <h3 className="text-micro text-ink-300">{t("Action discovery")}</h3>
          {visible.actions.length ? <ul>{visible.actions.map((action) => {
            const availability = availabilityLabel(action.availability);
            return <li key={action.id} data-availability={availability.available ? "available" : "unavailable"}>
              <strong>{t(availability.label)}: {action.id}</strong>
              {availability.available ? <><span>{action.description}</span><small>{action.effect} · {action.confirmation}</small></> : availability.detail && <small>{availability.detail}</small>}
            </li>;
          })}</ul> : <p className="text-micro text-ink-500">{t("No actions are available in this context.")}</p>}
          <h3 className="text-micro text-ink-300">{t("Permission settings")}</h3>
          {visible.permissions.length ? <ul>{visible.permissions.map((permission) => (
            <li key={permission.id} data-permission-state={permission.state}>
              <span><strong>{permission.effect === "deny" ? t("Blocked") : t("Allowed")}: {permission.action_id}</strong><small>{permission.scope_label} · {t("customer/resource")} {permission.resource_id}</small></span>
              {canDecide && permission.state === "active" && <div className="app-assistant-controls">
                {permission.effect === "allow" && <Button size="sm" variant="danger" disabled={busy !== null} onClick={() => void block(permission)}>{t("Block this action")}</Button>}
                <Button size="sm" disabled={busy !== null} onClick={() => void revoke(permission)}>{permission.effect === "deny" ? t("Unblock") : t("Revoke")}</Button>
              </div>}
            </li>
          ))}</ul> : <p className="text-micro text-ink-500">{t("No standing permissions.")}</p>}
          {!canDecide && <p className="text-micro text-ink-500">{t("Permission decisions are available to the signed-in operator.")}</p>}
        </div>
      )}
    </section>
  );
}
