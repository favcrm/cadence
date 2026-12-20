import { withPrivateOperation } from "../../lib/privateSession";
import {
  appExplorer,
  compareSemverVersions,
  workspaceApps,
  type AccessDiff,
  type CatalogueLocator,
  type CommittedInstallation,
  type InstallCheck,
  type Installation,
  type UpgradeProposal,
} from "../workspace-apps/workspaceApps";
import type {
  InstallRef,
  PublicApp,
  PublicRelease,
} from "./publicDirectory";

export type PanelNote = {
  text: string;
  tone: "status" | "alert";
  /** Mutation notices follow their selected release; readback notices follow the record. */
  observed?: { installId: string; version: string; selectionVersion?: string };
};

export type Receipt = {
  kind: "install" | "update";
  /** A review cannot be carried into a different signed-in session. */
  sessionGeneration: number;
  release: PublicRelease;
  /** The install this check ran against (null = fresh install). */
  install: InstallRef | null;
  expectedDigest: string | null;
  expectedGeneration: string | null;
  replaceRemovedPrivate?: boolean;
  proposal: InstallCheck | UpgradeProposal;
  compatible: boolean;
  secrets: { severity?: string }[];
};

export type Flow = { kind: "none" } | { kind: "checked"; receipt: Receipt };

/** Host-scoped unresolved writes outlive routes. Session storage keeps an
 * interrupted document uncertain; it contains identifiers, never package data
 * or credentials. Only operators see this state. */
export type OutcomeLock = {
  installId: string | null;
  phase: "applying" | "uncertain";
  target: { version: string; digest: string };
};
const OUTCOME_STORAGE = "cadence:catalogue-unconfirmed";
export const outcomeLocks = new Map<string, OutcomeLock>();
const outcomeListeners = new Set<() => void>();
try {
  const saved: unknown = JSON.parse(
    sessionStorage.getItem(OUTCOME_STORAGE) ?? "[]",
  );
  if (Array.isArray(saved)) {
    for (const entry of saved) {
      if (!Array.isArray(entry) || entry.length !== 2) continue;
      const [id, lock] = entry;
      if (
        typeof id !== "string" ||
        !lock ||
        !(lock.installId === null || typeof lock.installId === "string") ||
        typeof lock.target?.version !== "string" ||
        typeof lock.target?.digest !== "string"
      )
        continue;
      outcomeLocks.set(id, {
        installId: lock.installId,
        target: lock.target,
        phase: "uncertain",
      });
    }
  }
} catch {
  /* Storage may be unavailable; in-memory navigation guards still hold. */
}

export function subscribeOutcomes(listener: () => void): () => void {
  outcomeListeners.add(listener);
  return () => {
    outcomeListeners.delete(listener);
  };
}

export function publishOutcome(id: string, value: OutcomeLock | null): void {
  if (value) outcomeLocks.set(id, value);
  else outcomeLocks.delete(id);
  try {
    if (outcomeLocks.size)
      sessionStorage.setItem(
        OUTCOME_STORAGE,
        JSON.stringify([...outcomeLocks]),
      );
    else sessionStorage.removeItem(OUTCOME_STORAGE);
  } catch {
    /* See the in-memory fallback above. */
  }
  for (const listener of outcomeListeners) listener();
}

export function settleOutcome(
  id: string,
  pending: OutcomeLock,
  uncertain: boolean,
): void {
  if (outcomeLocks.get(id) !== pending) return;
  publishOutcome(id, uncertain ? { ...pending, phase: "uncertain" } : null);
}

export const compareVersions = compareSemverVersions;

export function locatorEq(
  a: CatalogueLocator | null | undefined,
  b: CatalogueLocator,
): boolean {
  return (
    !!a && a.id === b.id && a.version === b.version && a.digest === b.digest
  );
}

function object(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function strings(value: unknown): value is string[] {
  return (
    Array.isArray(value) && value.every((item) => typeof item === "string")
  );
}

function slot(value: unknown): boolean {
  return (
    object(value) &&
    value.schema === 1 &&
    typeof value.capability === "string" &&
    value.capability.length > 0 &&
    typeof value.version === "number" &&
    Number.isInteger(value.version) &&
    value.version > 0 &&
    typeof value.action === "string" &&
    typeof value.resource_kind === "string" &&
    typeof value.effect === "string"
  );
}

/** Missing review fields are unavailable, never empty access or implicit compatibility. */
export function completeReview(value: unknown): boolean {
  if (
    !object(value) ||
    value.schema !== 1 ||
    value.committed !== false ||
    !strings(value.notes) ||
    !Array.isArray(value.secret_warnings) ||
    !value.secret_warnings.every(object)
  )
    return false;
  const access = value.access_diff;
  if (
    !object(access) ||
    !object(access.connections) ||
    !strings(access.connections.added) ||
    !strings(access.connections.removed) ||
    !object(access.capabilities) ||
    !Object.values(access.capabilities).every(
      (change) =>
        object(change) &&
        (change.before === null || slot(change.before)) &&
        (change.after === null || slot(change.after)),
    )
  )
    return false;
  const compatibility = value.compatibility;
  if (
    !object(compatibility) ||
    compatibility.schema !== 1 ||
    typeof compatibility.declared !== "boolean" ||
    !(typeof compatibility.ok === "boolean" || compatibility.ok === null) ||
    !(
      typeof compatibility.compatible === "boolean" ||
      compatibility.compatible === null
    ) ||
    !Array.isArray(compatibility.checks) ||
    !compatibility.checks.every(
      (check) =>
        object(check) &&
        typeof check.ok === "boolean" &&
        (check.kind === "core"
          ? typeof check.required === "string" && typeof check.host === "string"
          : check.kind === "contract" &&
            typeof check.contract === "string" &&
            Array.isArray(check.required) &&
            check.required.every((major) => Number.isInteger(major)) &&
            Array.isArray(check.supported) &&
            check.supported.every((major) => Number.isInteger(major))),
    )
  )
    return false;
  if ("install_id" in value) {
    const diff = value.structural_diff;
    return (
      object(diff) &&
      strings(diff.added) &&
      strings(diff.changed) &&
      strings(diff.removed)
    );
  }
  return strings(value.files);
}

/** One checked apply: upload or upgrade with the exact pins, then refuse
 * unless the committed row and an explicit readback both name the selected
 * release and its catalogue provenance. Throws `CheckedMismatch` when the
 * daemon's records do not match; throws the transport error otherwise. */
export function applyCheckedRelease(
  app: PublicApp,
  release: PublicRelease,
  receipt: Receipt,
): Promise<Installation> {
  return withPrivateOperation(async (operation) => {
    if (receipt.sessionGeneration !== operation.generation)
      throw new CheckedMismatch();
    const locator: CatalogueLocator = {
      id: app.id,
      version: release.version,
      digest: release.digest,
    };
    let row: CommittedInstallation;
    if (receipt.kind === "install") {
      row = await appExplorer.upload(
        {
          expected_digest: release.digest,
          catalogue: locator,
          ...(receipt.replaceRemovedPrivate ? { replace_removed_private: true } : {}),
        },
        operation.signal,
      );
    } else {
      row = await workspaceApps.upgrade(
        receipt.install?.install_id as string,
        {
          expected_digest: receipt.expectedDigest as string,
          expected_generation: receipt.expectedGeneration as string,
          expected_new_digest: release.digest,
          request_id: `catalogue-${crypto.randomUUID()}`,
          catalogue: locator,
        },
        operation.signal,
      );
    }
    const matches = (record: Installation) =>
      !!record &&
      typeof record.install_id === "string" &&
      record.install_id.length > 0 &&
      typeof record.catalog_generation === "string" &&
      record.catalog_generation.length > 0 &&
      record.storage_kind === "workspace" &&
      !!record.approval &&
      typeof record.approval.state === "string" &&
      record.approval.state.length > 0 &&
      typeof record.approved === "boolean" &&
      typeof record.executable === "boolean" &&
      record.state !== "removed" &&
      record.source_kind !== "private" &&
      record.install_id === row.install_id &&
      record.name === app.app &&
      record.version === release.version &&
      record.digest === release.digest &&
      locatorEq(record.catalogue, locator) &&
      (receipt.kind === "install" ||
        record.install_id === receipt.install?.install_id);
    if (row?.committed !== true || !matches(row)) throw new CheckedMismatch();
    let back: Installation;
    try {
      back = await workspaceApps.detail(row.install_id, operation.signal);
    } catch {
      throw new CheckedMismatch();
    }
    if (!matches(back)) throw new CheckedMismatch();
    return back;
  });
}

/** A receipt that does not name the selected release: refuse, never install. */
export class CheckedMismatch extends Error {
  constructor() {
    super("The checked package did not match the selected release.");
  }
}

/** The daemon answers a vanished release as 404; a moved workspace as 409.
 * The message heuristics backstop the same refusal on older daemons. */
export const WITHDRAWN =
  /withdrawn|no longer (available|published)|not available|not installable/i;
export const STALE = /stale|generation|precondition/i;

/** Access lines the reviewed access_diff reports, in plain words. */
export function accessLines(diff: AccessDiff | undefined): {
  added: string[];
  removed: string[];
  changed: string[];
} {
  const added = [...(diff?.connections.added ?? [])];
  const removed = [...(diff?.connections.removed ?? [])];
  const changed: string[] = [];
  for (const [slot, row] of Object.entries(diff?.capabilities ?? {})) {
    if (row.before == null && row.after != null) added.push(slot);
    else if (row.before != null && row.after == null) removed.push(slot);
    else changed.push(slot);
  }
  return { added, removed, changed };
}
