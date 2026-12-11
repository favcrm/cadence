import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import Link from "../../ui/Link";
import Button from "../../ui/Button";
import { useLocale, useTranslate } from "../../lib/locale";
import { api, ApiError } from "../../lib/api";
import { resources } from "../../lib/resources";
import { nextAlias } from "../agents/agentRoles";
import { localizedAppTitle } from "../workspace-apps/appLocale";
import {
  onPrivateReadsPaused,
  onPrivateSessionReset,
  privateReadsAllowed,
  privateSessionGeneration,
  withPrivateOperation,
} from "../../lib/privateSession";
import {
  appExplorer,
  compareSemverVersions,
  notifyAppsChanged,
  workspaceApps,
  type AccessDiff,
  type CatalogueLocator,
  type CommittedInstallation,
  type InstallCheck,
  type Installation,
  type UpgradeProposal,
} from "../workspace-apps/workspaceApps";
import { appErrorCopy } from "./appErrors";
import type {
  InstallRef,
  PublicApp,
  PublicRelease,
  PublicVersions,
} from "./publicDirectory";
import "./publicDirectory.css";

/**
 * The workspace panel on a published app's detail (CAD-1565): which
 * release is selected, what this workspace has installed, and the
 * check → review → confirm → apply flow for fresh installs and
 * catalogue updates. A Check is read-only (`upload/check` or
 * `upgrade/check`); only an explicit confirmation sends the same
 * catalogue locator with the checked digest and CAS pins. The board
 * fetches the named release itself (CAD-1942); no package bytes pass
 * through the browser.
 * An uncertain apply locks the panel until the installation list is
 * read back — it is never guessed or retried.
 */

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

type Flow = { kind: "none" } | { kind: "checked"; receipt: Receipt };

/** Host-scoped unresolved writes outlive routes. Session storage keeps an
 * interrupted document uncertain; it contains identifiers, never package data
 * or credentials. Only operators see this state. */
type OutcomeLock = {
  installId: string | null;
  phase: "applying" | "uncertain";
  target: { version: string; digest: string };
};
const OUTCOME_STORAGE = "cadence:catalogue-unconfirmed";
const outcomeLocks = new Map<string, OutcomeLock>();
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

function subscribeOutcomes(listener: () => void): () => void {
  outcomeListeners.add(listener);
  return () => {
    outcomeListeners.delete(listener);
  };
}

function publishOutcome(id: string, value: OutcomeLock | null): void {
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

function settleOutcome(
  id: string,
  pending: OutcomeLock,
  uncertain: boolean,
): void {
  if (outcomeLocks.get(id) !== pending) return;
  publishOutcome(id, uncertain ? { ...pending, phase: "uncertain" } : null);
}

const compareVersions = compareSemverVersions;

function locatorEq(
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
function completeReview(value: unknown): boolean {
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
class CheckedMismatch extends Error {
  constructor() {
    super("The checked package did not match the selected release.");
  }
}

/** The daemon answers a vanished release as 404; a moved workspace as 409.
 * The message heuristics backstop the same refusal on older daemons. */
const WITHDRAWN =
  /withdrawn|no longer (available|published)|not available|not installable/i;
const STALE = /stale|generation|precondition/i;

/** Access lines the reviewed access_diff reports, in plain words. */
function accessLines(diff: AccessDiff | undefined): {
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
/** Installed access is local: directory availability never gates these links. */
export function InstalledActions({
  install,
  openHref,
  operator,
}: {
  install: InstallRef;
  openHref: string | null;
  operator: boolean;
}) {
  const t = useTranslate();
  return (
    <>
      {openHref ? (
        <Link className="pub-open" href={openHref}>
          {t("Open the installed app")}
          <span aria-hidden="true"> ↗</span>
        </Link>
      ) : (
        <p className="pub-caption">
          {t("This installation cannot be opened from a link here.")}
        </p>
      )}
      {operator && (
        <Link
          className="pub-open"
          href={`/apps/manage/${encodeURIComponent(install.install_id)}`}
        >
          {t("Manage installation")}
        </Link>
      )}
    </>
  );
}

export default function ReleasePanel({
  app,
  release,
  versions,
  versionsError,
  onRetryVersions,
  install,
  installsReady,
  installsError,
  onRetryInstalls,
  refreshInstalls,
  onApplied,
  openHref,
  operator,
  signedIn,
  chooser,
  installParamMissing,
  onSelectVersion,
}: {
  app: PublicApp;
  /** The exact selected published release; absent metadata never invents one. */
  release: PublicRelease | null;
  versions: PublicVersions | null;
  versionsError: string | null;
  onRetryVersions: () => void;
  install: InstallRef | null;
  installsReady: boolean;
  installsError: string | null;
  onRetryInstalls: () => void;
  /** Re-read the installation list; resolves with the fresh rows. */
  refreshInstalls: () => Promise<InstallRef[] | null>;
  onApplied: (row: Installation) => void;
  openHref: string | null;
  operator: boolean;
  signedIn: boolean;
  /** More than one same-app install and no unambiguous choice — never guess. */
  chooser: InstallRef[] | null;
  /** `?installation=` named an id this workspace does not have. */
  installParamMissing: boolean;
  onSelectVersion: (version: string) => void;
}) {
  const t = useTranslate();
  const { locale } = useLocale();
  const displayTitle = localizedAppTitle(
    { title: app.title, i18n: app.i18n, listing: app.listing },
    locale,
    t,
  );
  const serial = useRef(0);
  const reconciliationSerial = useRef(0);
  const mounted = useRef(true);
  type ReviewAction = "install" | "reinstall" | "replace_private" | "update";
  const [checking, setChecking] = useState(false);
  const [reconciling, setReconciling] = useState(false);
  const [reviewOpen, setReviewOpen] = useState(false);
  const [reviewAction, setReviewAction] = useState<ReviewAction>("install");
  const [appliedSuccess, setAppliedSuccess] = useState<{
    installId: string;
    version: string;
    action: ReviewAction;
    pairedAlias?: string | null;
    pairedWarning?: string | null;
    pairedCreatedAlias?: string | null;
  } | null>(null);
  const justAppliedId = useRef<string | null>(null);
  const [flow, setFlow] = useState<Flow>({ kind: "none" });
  const [pairedSpecialist, setPairedSpecialist] = useState<{
    eligible: boolean;
    nextAlias: string;
  } | null>(null);
  const [provisionWhatsappCs, setProvisionWhatsappCs] = useState(true);
  const [provisioning, setProvisioning] = useState(false);
  const retainedLock = useSyncExternalStore(
    subscribeOutcomes,
    () => outcomeLocks.get(app.id) ?? null,
  );
  const lock = operator ? retainedLock : null;
  const applying = lock?.phase === "applying";
  const [note, setNote] = useState<PanelNote | null>(null);
  const installDialog = useRef<HTMLDialogElement>(null);
  const installOpener = useRef<HTMLElement>(null);
  const reviewHeading = useRef<HTMLHeadingElement>(null);
  const outcomeNote = useRef<HTMLParagraphElement>(null);

  const selected = release?.version ?? null;
  const installKey = install?.install_id ?? null;
  const removed = install !== null && (install.state === "removed" ||
    (install.removed != null && install.removed !== 0));
  const isFreshWabaInstall =
    (app.app === "waba" || app.id === "waba") &&
    operator &&
    reviewAction === "install";

  useEffect(() => {
    if (!reviewOpen || appliedSuccess !== null || !isFreshWabaInstall || !privateReadsAllowed()) {
      setPairedSpecialist(null);
      return;
    }
    setProvisionWhatsappCs(true);
    const controller = new AbortController();
    void (async () => {
      try {
        const [rolesPayload, profileSummaries, agentsPayload] = await Promise.all([
          api.agentRoles(),
          workspaceApps.activeAgentProfileSummaries(controller.signal),
          api.agents().catch(() => null),
        ]);
        if (controller.signal.aborted) return;
        const hasRole = rolesPayload.roles.some((role) => role.id === "whatsapp-cs");
        const hasActiveWhatsappCs = profileSummaries.some(
          (profile) => profile.status === "active" && profile.catalogue === "whatsapp-cs",
        );
        if (!hasRole || hasActiveWhatsappCs) {
          setPairedSpecialist({ eligible: false, nextAlias: "whatsapp-cs-1" });
          return;
        }
        const taken = new Set<string>([
          ...profileSummaries.map((profile) => profile.name),
          ...(agentsPayload?.agents ?? []).map((agent) => agent.alias),
          ...(agentsPayload?.profiles ?? []).map((profile) => profile.alias),
        ]);
        setPairedSpecialist({
          eligible: true,
          nextAlias: nextAlias("whatsapp-cs", taken),
        });
      } catch {
        if (!controller.signal.aborted) {
          setPairedSpecialist(null);
        }
      }
    })();
    return () => controller.abort();
  }, [reviewOpen, appliedSuccess, isFreshWabaInstall]);

  // Changing app, selected release, or operator permission dismisses any modal/success state.
  useEffect(() => {
    justAppliedId.current = null;
    setAppliedSuccess(null);
    setReviewOpen(false);
  }, [app.id, selected, release?.digest, release?.installable, operator]);

  // A different selection or a different install clears the check that
  // named the old one; an uncertain lock survives — it is only lifted by
  // an explicit readback.
  useEffect(() => {
    serial.current += 1;
    setChecking(false);
    const keepAppliedSuccess =
      justAppliedId.current !== null && justAppliedId.current === installKey;
    if (!keepAppliedSuccess) {
      justAppliedId.current = null;
      setAppliedSuccess(null);
      setReviewOpen(false);
    }
    setFlow({ kind: "none" });
    setNote((current) =>
      current?.observed?.installId === installKey &&
      current.observed.version === install?.version &&
      (current.observed.selectionVersion === undefined ||
        current.observed.selectionVersion === selected)
        ? current
        : null,
    );
  }, [app.id, selected, release?.digest, release?.installable, installKey, install?.version, install?.state, install?.removed, operator]);

  // Readback follows the app/session, not the selection or the rows it replaces.
  useEffect(() => {
    reconciliationSerial.current += 1;
    setReconciling(false);
  }, [app.id]);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      serial.current += 1;
      reconciliationSerial.current += 1;
    };
  }, []);

  useEffect(() => {
    const invalidate = () => {
      serial.current += 1;
      reconciliationSerial.current += 1;
      justAppliedId.current = null;
      setAppliedSuccess(null);
      setFlow({ kind: "none" });
      setReviewOpen(false);
      setChecking(false);
      setReconciling(false);
      setNote(null);
    };
    const stopReset = onPrivateSessionReset(invalidate);
    const stopPause = onPrivateReadsPaused(invalidate);
    return () => {
      stopReset();
      stopPause();
    };
  }, []);

  const relation = ():
    | "removed"
    | "reinstall"
    | "replace_private"
    | "missing"
    | "unavailable"
    | "downgrade"
    | "same"
    | "update"
    | "unversioned"
    | "unordered"
    | "install" => {
    if (removed) {
      if (!release) return "missing";
      if (!release.installable) return "unavailable";
      return install?.source_kind === "private" ? "replace_private" : "reinstall";
    }
    if (!release) return "missing";
    if (!release.installable) return "unavailable";
    if (install) {
      if (install.version == null || install.version === "")
        return "unversioned";
      const order = compareVersions(release.version, install.version);
      if (order === null) return "unordered";
      if (order < 0) return "downgrade";
      if (order === 0) return "same";
      return "update";
    }
    return "install";
  };
  const mode = relation();

  const recommended =
    versions?.recommended_version &&
    versions.releases.some(
      (r) => r.version === versions.recommended_version && r.installable,
    )
      ? versions.recommended_version
      : null;

  const proposalMatches =
    flow.kind === "checked" &&
    !!release &&
    flow.receipt.sessionGeneration === privateSessionGeneration() &&
    flow.receipt.proposal.catalogue?.id === app.id &&
    flow.receipt.proposal.name === app.app &&
    flow.receipt.release.version === release.version &&
    flow.receipt.release.digest === release.digest &&
    (flow.receipt.install?.install_id ?? null) === installKey &&
    (flow.receipt.kind === "install" ||
      (flow.receipt.expectedDigest === install?.digest &&
        flow.receipt.expectedGeneration === install?.catalog_generation));

  const isLocked = lock !== null;
  const checkable =
    operator &&
    privateReadsAllowed() &&
    installsReady &&
    !installsError &&
    !chooser &&
    !installParamMissing &&
    versions !== null &&
    !versionsError &&
    !isLocked &&
    !checking &&
    !applying &&
    !!release &&
    release.installable &&
    !!release.digest &&
    (mode === "install" ||
      mode === "reinstall" ||
      mode === "replace_private" ||
      mode === "update") &&
    (mode !== "update" || !!(install?.digest && install?.catalog_generation));

  const offered =
    checkable &&
    proposalMatches &&
    flow.kind === "checked" &&
    flow.receipt.compatible &&
    flow.receipt.secrets.length === 0;

  const status = (): { key: string; text: string } => {
    const recOrder =
      recommended && install?.version
        ? compareVersions(recommended, install.version)
        : null;
    if (isLocked)
      return {
        key: "statusLocked",
        text: applying
          ? t(
              reviewAction === "update" || (lock.installId && mode === "update")
                ? "Updating…"
                : reviewAction === "replace_private" || mode === "replace_private"
                  ? "Switching…"
                  : reviewAction === "reinstall" || mode === "reinstall"
                    ? "Reinstalling…"
                    : "Installing…",
            )
          : t("Check the installation"),
      };
    if (!installsReady || installsError)
      return {
        key: "",
        text: t(
          installsError
            ? "Installation unavailable"
            : signedIn
              ? "Checking this board…"
              : "Not checked",
        ),
      };
    if (chooser || installParamMissing)
      return { key: "", text: t("Not checked") };
    if (removed) return { key: "statusBlocked", text: t("Removed") };
    if (!install) return { key: "", text: t("Not installed") };
    if (
      mode === "downgrade" ||
      mode === "unavailable" ||
      mode === "unordered" ||
      mode === "unversioned"
    )
      return { key: "statusBlocked", text: t("Update blocked") };
    if (mode === "same" && recOrder !== 0)
      return { key: "statusRetained", text: t("Installed version kept") };
    if (recOrder !== null && recOrder > 0) {
      return { key: "statusReady", text: t("Update ready") };
    }
    if (recOrder === 0) {
      return { key: "statusInstalled", text: t("Up to date") };
    }
    return { key: "statusRetained", text: t("Installed version kept") };
  };
  const statusView = status();
  const showReviewDialog =
    reviewOpen &&
    (appliedSuccess !== null ||
      (!!release &&
        (mode === "install" ||
          mode === "reinstall" ||
          mode === "replace_private" ||
          mode === "update")));
  const cancelInstallReview = () => {
    if (applying || provisioning) return;
    installDialog.current?.close();
    installOpener.current?.focus();
    serial.current += 1;
    justAppliedId.current = null;
    setChecking(false);
    setReviewOpen(false);
    setAppliedSuccess(null);
    setFlow({ kind: "none" });
    setNote(null);
  };
  useEffect(() => {
    const dialog = installDialog.current;
    if (!showReviewDialog || !dialog) return;
    dialog.showModal();
    return () => dialog.close();
  }, [showReviewDialog]);
  useEffect(() => {
    if (reviewOpen || (proposalMatches && !checking)) reviewHeading.current?.focus();
  }, [reviewOpen, proposalMatches, checking, appliedSuccess]);
  useEffect(() => {
    if (note) outcomeNote.current?.focus();
  }, [note]);

  const startCheck = () => {
    if (
      !checkable ||
      !release ||
      !privateReadsAllowed() ||
      outcomeLocks.has(app.id)
    )
      return;
    const ticket = ++serial.current;
    const epoch = privateSessionGeneration();
    const live = () =>
      mounted.current &&
      serial.current === ticket &&
      privateReadsAllowed() &&
      privateSessionGeneration() === epoch;
    const controller = new AbortController();
    const locator: CatalogueLocator = {
      id: app.id,
      version: release.version,
      digest: release.digest,
    };
    const checkedInstall = install;
    const targetAction: ReviewAction =
      mode === "update"
        ? "update"
        : mode === "replace_private"
          ? "replace_private"
          : mode === "reinstall"
            ? "reinstall"
            : "install";
    const kind: Receipt["kind"] = mode === "update" ? "update" : "install";
    const replaceRemovedPrivate = targetAction === "replace_private";
    justAppliedId.current = null;
    setAppliedSuccess(null);
    setChecking(true);
    setFlow({ kind: "none" });
    setReviewAction(targetAction);
    setReviewOpen(true);
    setNote(null);
    void (async () => {
      let proposal: InstallCheck | UpgradeProposal;
      if (kind === "install") {
        proposal = await appExplorer.uploadCheck(
          { expected_digest: release.digest, catalogue: locator },
          controller.signal,
        );
      } else {
        proposal = await workspaceApps.upgradeCheck(
          (checkedInstall as InstallRef).install_id,
          {
            expected_digest: checkedInstall?.digest as string,
            expected_generation: checkedInstall?.catalog_generation as string,
            catalogue: locator,
          },
          controller.signal,
        );
      }
      // The receipt must name the exact selected release and the claimed
      // catalogue provenance — a mismatch is malformed, never actionable.
      if (
        proposal.name !== app.app ||
        proposal.version !== release.version ||
        proposal.digest !== release.digest ||
        !locatorEq(proposal.catalogue, locator) ||
        !completeReview(proposal) ||
        (kind === "update" &&
          ((proposal as UpgradeProposal).install_id !==
            checkedInstall?.install_id ||
            (proposal as UpgradeProposal).expected_digest !==
              checkedInstall?.digest ||
            (proposal as UpgradeProposal).expected_generation !==
              checkedInstall?.catalog_generation))
      ) {
        throw new CheckedMismatch();
      }
      const compatible =
        proposal.compatibility?.ok === true &&
        proposal.compatibility.compatible === true;
      const secrets = proposal.secret_warnings as { severity?: string }[];
      if (!live()) return;
      setFlow({
        kind: "checked",
        receipt: {
          kind,
          sessionGeneration: epoch,
          release,
          install: checkedInstall,
          expectedDigest: kind === "update" ? (checkedInstall?.digest ?? null) : null,
          expectedGeneration:
            kind === "update" ? (checkedInstall?.catalog_generation ?? null) : null,
          ...(replaceRemovedPrivate ? { replaceRemovedPrivate: true } : {}),
          proposal,
          compatible,
          secrets,
        },
      });
      setNote(null);
    })()
      .catch((cause: unknown) => {
        if (!live() || controller.signal.aborted) return;
        if (cause instanceof CheckedMismatch) {
          setNote({
            tone: "alert",
            text: t(
              "The workspace returned an incomplete or mismatched check. Nothing was changed.",
            ),
          });
        } else if (
          cause instanceof ApiError &&
          cause.code === "resource_busy"
        ) {
          setNote({
            tone: "alert",
            text: t(
              "The workspace is busy. The check did not finish; nothing was changed.",
            ),
          });
        } else if (
          cause instanceof ApiError &&
          (cause.status === 401 || cause.status === 403)
        ) {
          setNote({
            tone: "alert",
            text: t("Checking needs the host operator. Nothing was changed."),
          });
        } else if (
          cause instanceof ApiError &&
          ((WITHDRAWN.test(cause.message) && cause.status < 500) ||
            cause.status === 404)
        ) {
          onRetryVersions();
          setNote({
            tone: "alert",
            text: t(
              "{version} is not available to install or update. The installation was not changed.",
            ).replace("{version}", release.version),
          });
        } else if (
          cause instanceof ApiError &&
          (cause.status === 409 ||
            (STALE.test(cause.message) && cause.status < 500))
        ) {
          void refreshInstalls();
          setNote({
            tone: "alert",
            text: t(
              "This check no longer matches the installation. Nothing was changed. Check the selected release again.",
            ),
          });
        } else {
          setNote({
            tone: "alert",
            text: t(
              appErrorCopy(
                cause,
                "The check did not finish. The installation was not changed.",
              ),
            ),
          });
        }
      })
      .finally(() => {
        if (live()) setChecking(false);
      });
  };

  const startApply = () => {
    if (
      !offered ||
      flow.kind !== "checked" ||
      !release ||
      !privateReadsAllowed() ||
      outcomeLocks.has(app.id) ||
      flow.receipt.sessionGeneration !== privateSessionGeneration()
    )
      return;
    const receipt = flow.receipt;
    const ticket = ++serial.current;
    const epoch = privateSessionGeneration();
    const currentSession = () =>
      privateReadsAllowed() && privateSessionGeneration() === epoch;
    const live = () =>
      mounted.current && serial.current === ticket && currentSession();
    const pending: OutcomeLock = {
      installId: receipt.install?.install_id ?? null,
      phase: "applying",
      target: { version: release.version, digest: release.digest },
    };
    publishOutcome(app.id, pending);
    setNote(null);
    const fail = (text: string) => {
      setFlow({ kind: "none" });
      setNote({ tone: "alert", text });
    };
    const appliedAction: ReviewAction =
      receipt.kind === "update"
        ? "update"
        : receipt.replaceRemovedPrivate
          ? "replace_private"
          : receipt.install
            ? "reinstall"
            : "install";
    const shouldProvisionSpecialist =
      receipt.kind === "install" &&
      (app.app === "waba" || app.id === "waba") &&
      pairedSpecialist?.eligible === true &&
      provisionWhatsappCs;
    const specialistAliasToCreate = pairedSpecialist?.nextAlias ?? "whatsapp-cs-1";
    void (async () => {
      const row = await applyCheckedRelease(app, release, receipt);
      settleOutcome(app.id, pending, false);
      // The destination/sidebar must refresh even if this route unmounted.
      // Never publish old-session installation data into a new private session.
      if (currentSession()) notifyAppsChanged();
      if (!live()) return;

      let pairedAlias: string | null = null;
      let pairedWarning: string | null = null;
      let pairedCreatedAlias: string | null = null;
      if (shouldProvisionSpecialist) {
        setProvisioning(true);
        try {
          const { profile } = await api.createAgentProfile({
            alias: specialistAliasToCreate,
            catalogue: "whatsapp-cs",
          });
          pairedCreatedAlias = profile.alias;
          void resources.agents.refresh();
          const current = await workspaceApps.appAgent(row.install_id);
          if (!current.agent || current.stale) {
            await workspaceApps.setAppAgent(row.install_id, current, profile.id);
          }
          pairedAlias = profile.alias;
        } catch (provisionError) {
          const reason =
            provisionError instanceof ApiError || provisionError instanceof Error
              ? provisionError.message
              : String(provisionError);
          pairedWarning = pairedCreatedAlias
            ? t(
                "Installed {version} and added @{alias}, but could not bind it as default inbox AI: {reason}. You can bind it in Manage.",
              )
                .replace("{version}", () => row.version)
                .replace("{alias}", () => pairedCreatedAlias!)
                .replace("{reason}", () => reason)
            : t(
                "Installed {version}, but could not add @whatsapp-cs automatically: {reason}. You can add it from Agents.",
              )
                .replace("{version}", () => row.version)
                .replace("{reason}", () => reason);
        } finally {
          if (mounted.current) setProvisioning(false);
        }
        if (!live()) return;
      }

      justAppliedId.current = row.install_id;
      setFlow({ kind: "none" });
      setAppliedSuccess({
        installId: row.install_id,
        version: row.version,
        action: appliedAction,
        pairedAlias,
        pairedWarning,
        pairedCreatedAlias,
      });
      setReviewOpen(true);
      setNote({
        tone: "status",
        observed: {
          installId: row.install_id,
          version: row.version,
          selectionVersion: release.version,
        },
        text:
          pairedWarning ??
          (pairedAlias
            ? t("Installed package {version} and added @{alias} as default inbox AI.")
                .replace("{version}", () => row.version)
                .replace("{alias}", () => pairedAlias!)
            : t(
                appliedAction === "replace_private"
                  ? "Switched to store release {version}. Retained workspace data stays intact; connection grants must be approved again."
                  : appliedAction === "reinstall"
                    ? "Reinstalled package {version}. Connections and execution keep their own approval checks."
                    : receipt.kind === "install"
                      ? "Installed package {version}. Connections and execution keep their own approval checks."
                      : "Updated package to {version}. Connections and execution keep their own approval checks.",
              ).replace("{version}", row.version)),
      });
      onApplied(row);
    })()
      .catch((cause: unknown) => {
        const busy =
          cause instanceof ApiError && cause.code === "resource_busy";
        const withdrawn =
          cause instanceof ApiError &&
          ((WITHDRAWN.test(cause.message) && cause.status < 500) ||
            cause.status === 404);
        const stale =
          cause instanceof ApiError &&
          (cause.status === 409 ||
            (STALE.test(cause.message) && cause.status < 500));
        settleOutcome(app.id, pending, !(busy || withdrawn || stale));
        if (!live()) return;
        if (!busy) setReviewOpen(false);
        if (busy) {
          // Admission refused before staging; the checked proposal stays.
          setNote({
            tone: "alert",
            text: t(
              "The workspace is busy. This apply did not start. Try again when it is ready.",
            ),
          });
        } else if (
          cause instanceof ApiError &&
          (cause.status === 401 || cause.status === 403)
        ) {
          fail(
            t(
              "Only a host operator can apply this package. Check the installation before trying again.",
            ),
          );
        } else if (withdrawn) {
          onRetryVersions();
          fail(
            t(
              "This release is no longer available. It was not applied. Review another release.",
            ),
          );
        } else if (stale) {
          void refreshInstalls();
          fail(
            t(
              "This check no longer matches the installation. Review the selected release again.",
            ),
          );
        } else if (
          cause instanceof ApiError &&
          cause.status < 500 &&
          cause.code !== "daemon_unavailable"
        ) {
          fail(
            t(
              "The workspace refused this apply. Check the installation before trying again.",
            ),
          );
        } else {
          fail(
            t(
              "The workspace did not confirm the result. Check the installation before trying again; this page will not retry.",
            ),
          );
        }
      })
      .finally(() => {
        // A lost continuation must not silently release a pending write.
        settleOutcome(app.id, pending, true);
      });
  };

  const reconcile = () => {
    if (!lock || applying || reconciling || !operator || !privateReadsAllowed())
      return;
    const ticket = ++reconciliationSerial.current;
    const epoch = privateSessionGeneration();
    const live = () =>
      mounted.current &&
      reconciliationSerial.current === ticket &&
      privateReadsAllowed() &&
      privateSessionGeneration() === epoch;
    setReconciling(true);
    setNote(null);
    void (async () => {
      const rows = await refreshInstalls();
      if (rows === null) throw new CheckedMismatch();
      if (!live() || outcomeLocks.get(app.id) !== lock) return;
      const locator = { id: app.id, ...lock.target };
      const matches = lock.installId
        ? rows.filter((row) => row.install_id === lock.installId)
        : rows.filter(
            (row) => row.name === app.app && locatorEq(row.catalogue, locator),
          );
      if (matches.length > 1) throw new CheckedMismatch();
      const found = matches[0];
      if (found && (found.name !== app.app || !found.version))
        throw new CheckedMismatch();
      publishOutcome(app.id, null);
      setFlow({ kind: "none" });
      setNote({
        tone: "status",
        ...(found?.version
          ? {
              observed: { installId: found.install_id, version: found.version },
            }
          : {}),
        text: found?.version
          ? t(
              "The installation record shows {version}. You can review another release when ready.",
            ).replace("{version}", found.version)
          : t(
              "No matching installation was found. Review the workspace before trying again.",
            ),
      });
    })()
      .catch(() => {
        if (!live()) return;
        setNote({
          tone: "alert",
          text: t(
            "The installation could not be checked. Updates stay paused.",
          ),
        });
      })
      .finally(() => {
        if (live()) setReconciling(false);
      });
  };

  const factsAvailable =
    versions === null || versionsError ? "—" : (recommended ?? t("None"));

  return (
    <aside
      className="pub-install-panel"
      aria-label={t("Your workspace")}
      aria-busy={checking || applying || reconciling}
    >
      <h2 className="pub-panel-title">{t("Your workspace")}</h2>
      <span
        className="pub-status"
        {...(statusView.key ? { "data-state": statusView.key } : {})}
      >
        {statusView.text}
      </span>
      <dl className="pub-facts">
        <div>
          <dt>{t("Installed")}</dt>
          <dd>
            {isLocked
              ? t("Not confirmed")
              : install
                ? (install.version ?? "—")
                : installsReady &&
                    !installsError &&
                    !chooser &&
                    !installParamMissing
                  ? t("Not installed")
                  : "—"}
          </dd>
        </div>
        <div>
          <dt>{t("Available")}</dt>
          <dd>{factsAvailable}</dd>
        </div>
        {selected && selected !== factsAvailable && (
          <div>
            <dt>{t("Selected version")}</dt>
            <dd>{selected}</dd>
          </div>
        )}
      </dl>
      {removed && (
        <p className="pub-note" role="status">
          {mode === "replace_private"
            ? operator
              ? t(
                  "Previously installed as a private app ({version}). Restore it from Add private app on Apps, or switch to the public store release below.",
                ).replace("{version}", install?.version ?? "—")
              : t("This installation was removed. Ask a workspace owner to reinstall it.")
            : mode === "reinstall"
              ? operator
                ? t(
                    "Previously removed ({version}). Reinstalling keeps retained workspace data; connection grants must be set up again.",
                  ).replace("{version}", install?.version ?? "—")
                : t("This installation was removed. Ask a workspace owner to reinstall it.")
              : t("This installation was removed and cannot be opened or changed here.")}
        </p>
      )}

      {installParamMissing && (
        <p className="pub-note" role="status">
          {t("The linked installation is not in this workspace.")}
        </p>
      )}
      {chooser && (
        <div className="pub-note" role="status">
          <p>
            {t(
              "This app has more than one installation. Choose which one to review — none is picked for you.",
            )}
          </p>
          <ul className="pub-chooser">
            {chooser.map((row) => (
              <li key={row.install_id}>
                <Link
                  replace
                  href={`/apps/catalog/${encodeURIComponent(app.id)}?${new URLSearchParams({ installation: row.install_id, ...(selected ? { version: selected } : {}) })}`}
                >
                  {row.title} · {row.version ?? "—"}
                  {row.project ? ` · ${row.project}` : ""}
                </Link>
              </li>
            ))}
          </ul>
        </div>
      )}
      {installsError && !installParamMissing && (
        <p className="pub-note" role="alert">
          {t("Installed apps could not be checked. Retry before installing.")}{" "}
          <Button size="sm" onClick={onRetryInstalls}>
            {t("Retry")}
          </Button>
        </p>
      )}
      {signedIn && !installsReady && !installsError && (
        <p className="pub-note" role="status">
          {t("Checking this board…")}
        </p>
      )}
      {versionsError && (
        <p className="pub-note" role="alert">
          {t(versionsError)}{" "}
          <Button size="sm" onClick={onRetryVersions}>
            {t("Retry")}
          </Button>
        </p>
      )}
      {versions === null && !versionsError && (
        <p className="pub-note" role="status">
          {t("Loading published versions…")}
        </p>
      )}
      {note && !showReviewDialog && (
        <p
          ref={outcomeNote}
          tabIndex={-1}
          className="pub-note"
          data-tone={note.tone}
          role={note.tone === "alert" ? "alert" : "status"}
        >
          {note.text}
        </p>
      )}

      {mode === "downgrade" && install?.version && (
        <p className="pub-note">
          {t(
            "{title} {installed} is already installed. An older release cannot replace it. There is no rollback, and this workspace does not update automatically.",
          )
            .replace("{title}", displayTitle)
            .replace("{installed}", install.version)}
        </p>
      )}
      {mode === "unordered" && install?.version && (
        <p className="pub-note">
          {t(
            "The installed version and this release cannot be ordered. The update is refused rather than guessed.",
          )}
        </p>
      )}
      {mode === "unversioned" && (
        <p className="pub-note">
          {t(
            "The installed version is not readable here, so no catalogue update can be checked.",
          )}
        </p>
      )}
      {mode === "unavailable" && release && (
        <p className="pub-note">
          {release.unavailableReason === "host_incompatible"
            ? t(
                "This release did not pass its target Cadence host's compatibility check. {version} was not installed.",
              ).replace("{version}", release.version)
            : t(
                "{version} is not available to install or update. The installation was not changed.",
              ).replace("{version}", release.version)}
        </p>
      )}
      {isLocked && !note && (
        <p className="pub-note" data-tone="alert">
          {t(
            applying
              ? "The package is being applied. Another apply stays blocked even if you leave this page."
              : "The result has not been confirmed. Check the installation before trying again; this page will not guess or retry.",
          )}
        </p>
      )}
      {!operator && signedIn && !chooser && !removed && (
        <p className="pub-note">
          {t(
            install
              ? "An operator has to check and apply catalogue updates. You can still open the installed app."
              : "An operator has to install apps. You can browse releases.",
          )}
        </p>
      )}
      {!signedIn && (
        <p className="pub-note">
          <a
            className="btn btn-primary"
            href={`/__platform/login?to=${encodeURIComponent(window.location.href)}`}
          >
            {t("Sign in to install")}
          </a>
        </p>
      )}

      {showReviewDialog && (
        <dialog
          ref={installDialog}
          className="pub-review pub-install-review-dialog"
          aria-labelledby="pub-install-review-title"
          aria-live="polite"
          onCancel={(event) => {
            event.preventDefault();
            cancelInstallReview();
          }}
          data-version={appliedSuccess?.version ?? release?.version}
          data-digest={release?.digest}
        >
          {appliedSuccess ? (
            <div className="pub-dialog-success">
              <div className="pub-dialog-head">
                <span className="pub-dialog-badge pub-dialog-badge-ok">{t("Ready")}</span>
                <h2 id="pub-install-review-title" ref={reviewHeading} tabIndex={-1}>
                  {t(
                    appliedSuccess.action === "update"
                      ? "{title} updated to {version}"
                      : appliedSuccess.action === "replace_private"
                        ? "{title} switched to {version}"
                        : appliedSuccess.action === "reinstall"
                          ? "{title} {version} reinstalled"
                          : "{title} {version} installed",
                  )
                    .replace("{title}", () => displayTitle)
                    .replace("{version}", () => appliedSuccess.version)}
                </h2>
              </div>
              <p className="pub-dialog-summary">
                {appliedSuccess.pairedAlias
                  ? t("Added @{alias} as default inbox AI. Connections and execution keep their own approval checks.")
                      .replace("{alias}", () => appliedSuccess.pairedAlias!)
                  : t("Connections and execution keep their own approval checks.")}
              </p>
              {appliedSuccess.pairedWarning && (
                <p className="pub-note" data-tone="alert" role="status">
                  {appliedSuccess.pairedWarning}
                </p>
              )}
              <div className="pub-actions">
                <Button onClick={cancelInstallReview}>{t("Close")}</Button>
                {appliedSuccess.pairedWarning && !appliedSuccess.pairedCreatedAlias && (
                  <Link
                    className="btn"
                    href="/agents?recruit=1&role=whatsapp-cs"
                    onClick={cancelInstallReview}
                  >
                    {t("Add @whatsapp-cs")}
                  </Link>
                )}
                <Link
                  className="btn"
                  href={`/apps/manage/${encodeURIComponent(appliedSuccess.installId)}`}
                >
                  {t("Manage")}
                </Link>
                {openHref && (
                  <Link className="btn btn-primary" href={openHref}>
                    {t("Open {title}").replace("{title}", () => displayTitle)}
                  </Link>
                )}
              </div>
            </div>
          ) : (
            release && (
              <>
                <div className="pub-dialog-head">
                  <h2 id="pub-install-review-title" ref={reviewHeading} tabIndex={-1}>
                    {t(
                      reviewAction === "update"
                        ? "Update {title} to {version}?"
                        : reviewAction === "replace_private"
                          ? "Switch {title} to store release {version}?"
                          : reviewAction === "reinstall"
                            ? "Reinstall {title} {version}?"
                            : "Install {title} {version}?",
                    )
                      .replace("{title}", () => displayTitle)
                      .replace("{version}", () => release.version)}
                  </h2>
                  <p className="pub-dialog-summary">
                    {reviewAction === "update"
                      ? t(
                          "Update the package from {from} to {version}. Connections and execution keep their own approval checks. Later releases will not install automatically.",
                        )
                          .replace("{from}", () => install?.version ?? "—")
                          .replace("{version}", () => release.version)
                      : reviewAction === "replace_private"
                        ? t(
                            "Replace the removed private app ({from}) with verified store release {version}. Retained workspace data stays intact; private update policies are cleared and connection grants must be approved again.",
                          )
                            .replace("{from}", () => install?.version ?? "—")
                            .replace("{version}", () => release.version)
                        : reviewAction === "reinstall"
                          ? t(
                              "Reinstall package {version}. Retained workspace data stays intact, and connection grants must be approved again.",
                            ).replace("{version}", () => release.version)
                          : t(
                              "Install exactly package {version}. Connections and execution need their own approval checks. Later releases will not install automatically.",
                            ).replace("{version}", () => release.version)}
                  </p>
                </div>
                {checking && <p role="status">{t("Checking…")}</p>}
                {note && (
                  <p
                    ref={outcomeNote}
                    tabIndex={-1}
                    className="pub-note"
                    data-tone={note.tone}
                    role={note.tone === "alert" ? "alert" : "status"}
                  >
                    {note.text}
                  </p>
                )}
                {proposalMatches && flow.kind === "checked" && (
                  <>
                    {release.release_notes && (
                      <div>
                        <h3>{t("Release notes")}</h3>
                        <p>{release.release_notes}</p>
                      </div>
                    )}
                    <AccessReview
                      diff={flow.receipt.proposal.access_diff}
                      fresh={reviewAction !== "update"}
                      t={t}
                    />
                    <div>
                      <h3>{t("Compatibility")}</h3>
                      {!flow.receipt.compatible && (
                        <p className="pub-note" data-tone="alert">
                          {t(
                            "Not compatible with this workspace. This release cannot be applied.",
                          )}
                        </p>
                      )}
                      <CompatibilityLines
                        proposal={flow.receipt.proposal}
                        compatible={flow.receipt.compatible}
                        t={t}
                      />
                    </div>
                    {!!flow.receipt.proposal.notes?.length && (
                      <div>
                        <h3>{t("Notes")}</h3>
                        <ul>
                          {flow.receipt.proposal.notes.map((item, i) => (
                            <li key={i}>{item}</li>
                          ))}
                        </ul>
                      </div>
                    )}
                    {flow.receipt.secrets.length > 0 && (
                      <p className="pub-note" data-tone="alert">
                        {t(
                          "Package validation reported secret warnings; this release cannot be applied from here.",
                        )}
                      </p>
                    )}
                    {flow.receipt.kind === "update" && (
                      <div>
                        <h3>{t("Package changes")}</h3>
                        <ul>
                          {(["added", "changed", "removed"] as const).map((kind) => (
                            <li key={kind}>
                              {t(
                                kind === "added"
                                  ? "Added"
                                  : kind === "removed"
                                    ? "Removed"
                                    : "Changed",
                              )}
                              :{" "}
                              {(flow.receipt.proposal as UpgradeProposal).structural_diff[
                                kind
                              ].join(", ") || t("none")}
                            </li>
                          ))}
                        </ul>
                      </div>
                    )}
                    <details className="pub-package">
                      <summary>{t("Package details")}</summary>
                      <p className="pub-digest">
                        {t("Digest")}: {release.digest}
                      </p>
                      <p className="pub-digest">
                        {t("Catalogue")}: {app.id}
                      </p>
                    </details>
                    {isFreshWabaInstall && pairedSpecialist?.eligible && (
                      <label className="pub-paired-specialist" data-paired-specialist="whatsapp-cs">
                        <input
                          type="checkbox"
                          checked={provisionWhatsappCs}
                          disabled={applying || provisioning}
                          onChange={(event) => setProvisionWhatsappCs(event.target.checked)}
                        />
                        <span className="pub-paired-specialist-copy">
                          <span className="pub-paired-specialist-title">
                            {t("Also add `WhatsApp AI 客服專員` (`@whatsapp-cs`) as default inbox AI")}
                          </span>
                          <span className="pub-paired-specialist-hint">
                            {t("Unchecking keeps WABA in Human-only + Lightning auto-suggest mode.")}
                          </span>
                        </span>
                      </label>
                    )}
                  </>
                )}
                <div className="pub-actions">
                  <Button onClick={cancelInstallReview} disabled={applying || provisioning}>
                    {t("Cancel")}
                  </Button>
                  {!checking && !proposalMatches && (
                    <Button onClick={startCheck} disabled={!checkable}>
                      {t("Retry")}
                    </Button>
                  )}
                  {offered && (
                    <Button
                      variant="primary"
                      disabled={applying || provisioning}
                      onClick={startApply}
                    >
                      {provisioning
                        ? t("Adding @whatsapp-cs…")
                        : applying
                        ? t(
                            reviewAction === "update"
                              ? "Updating…"
                              : reviewAction === "replace_private"
                                ? "Switching…"
                                : reviewAction === "reinstall"
                                  ? "Reinstalling…"
                                  : "Installing…",
                          )
                        : t(
                            reviewAction === "update"
                              ? "Update to {version}"
                              : reviewAction === "replace_private"
                                ? "Switch to {version}"
                                : reviewAction === "reinstall"
                                  ? "Reinstall {version}"
                                  : "Install {version}",
                          ).replace("{version}", () => release.version)}
                    </Button>
                  )}
                </div>
              </>
            )
          )}
        </dialog>
      )}

      {!chooser && (
        <div className="pub-actions">
          {operator &&
            !isLocked &&
            release &&
            (mode === "install" ||
              mode === "reinstall" ||
              mode === "replace_private" ||
              mode === "update") && (
              <Button
                variant="primary"
                disabled={!showReviewDialog && !checkable}
                onClick={(event) => {
                  installOpener.current = event.currentTarget;
                  startCheck();
                }}
              >
                {checking
                  ? t("Checking…")
                  : mode === "install"
                    ? t("Review & install")
                    : mode === "replace_private"
                      ? t("Install store release {version}").replace(
                          "{version}",
                          () => release.version,
                        )
                      : mode === "reinstall"
                        ? t("Reinstall {version}").replace("{version}", () => release.version)
                        : t("Review update")}
              </Button>
            )}
          {isLocked && operator && (
            <Button onClick={reconcile} disabled={reconciling || applying}>
              {reconciling
                ? t("Checking the installation…")
                : t("Check installation")}
            </Button>
          )}
          {install && !removed && (
            <InstalledActions
              install={install}
              openHref={openHref}
              operator={operator}
            />
          )}
        </div>
      )}

      <p className="pub-caption">
        {t(
          "Checks published releases. Your installed app only changes after you confirm an update. Git and local sources stay on the app's manage page.",
        )}
      </p>

      {versions && versions.releases.length > 0 && (
        <details className="pub-versions">
          <summary>{t("Other versions")}</summary>
          <fieldset
            className="pub-version-list"
            disabled={applying || reconciling}
          >
            <legend className="sr-only">{t("Other versions")}</legend>
            {versions.releases.map((item) => {
              const marks: string[] = [];
              if (recommended === item.version) marks.push(t("Recommended"));
              if (install?.version === item.version) marks.push(t("Installed"));
              if (
                !removed &&
                install?.version &&
                item.installable &&
                compareVersions(item.version, install.version) === -1
              )
                marks.push(t("Older eligible release"));
              if (!item.installable) marks.push(t("Unavailable"));
              const checked = item.version === selected;
              return (
                <label className="pub-version" key={item.version}>
                  <input
                    type="radio"
                    name={`release-${app.id}`}
                    value={item.version}
                    checked={checked}
                    onChange={() => onSelectVersion(item.version)}
                  />
                  <span>
                    <b>{item.version}</b>
                    <small>{marks.join(" · ")}</small>
                  </span>
                </label>
              );
            })}
          </fieldset>
        </details>
      )}
    </aside>
  );
}

/** The reviewed access as added/removed/changed slots, never invented. */
function AccessReview({
  diff,
  fresh,
  t,
}: {
  diff: AccessDiff | undefined;
  fresh: boolean;
  t: (s: string) => string;
}) {
  const rows = accessLines(diff);
  const empty =
    rows.added.length === 0 &&
    rows.removed.length === 0 &&
    rows.changed.length === 0;
  return (
    <div>
      <h3>{t("Access")}</h3>
      {empty ? (
        <p>
          {fresh
            ? t("This release declares no access changes to review.")
            : t("No access changes from the installed release.")}
        </p>
      ) : (
        <ul>
          {rows.added.map((slot) => (
            <li key={`a-${slot}`}>
              {t("Added")}: {slot}
            </li>
          ))}
          {rows.changed.map((slot) => (
            <li key={`c-${slot}`}>
              {t("Changed")}: {slot}
            </li>
          ))}
          {rows.removed.map((slot) => (
            <li key={`r-${slot}`}>
              {t("Removed")}: {slot}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** The daemon's compatibility receipt as readable lines; an undetermined
 * answer is shown as such and blocks Apply upstream via `compatible`. */
function CompatibilityLines({
  proposal,
  compatible,
  t,
}: {
  proposal: InstallCheck | UpgradeProposal;
  compatible: boolean;
  t: (s: string) => string;
}) {
  const receipt = proposal.compatibility;
  if (!receipt) return <p>{t("No host requirements declared.")}</p>;
  if (!receipt.declared) return <p>{t("No host requirements declared.")}</p>;
  if (receipt.status === "unknown")
    return <p>{t("Compatibility could not be determined.")}</p>;
  if (receipt.checks.length === 0) {
    return (
      <p>
        {compatible
          ? t("Compatible with this workspace.")
          : t("Compatibility requirements could not be read.")}
      </p>
    );
  }
  return (
    <ul>
      {receipt.checks.map((check, index) => {
        if (check.kind === "core") {
          const required =
            typeof check.required === "string"
              ? check.required
              : check.required.join(", ");
          return (
            <li key={`core-${index}`}>
              {t("Needs Cadence {required} — this host {host}")
                .replace("{required}", required)
                .replace("{host}", check.host ?? "unknown")}{" "}
              {check.ok ? "✓" : "✗"}
            </li>
          );
        }
        const required = Array.isArray(check.required)
          ? check.required
          : [check.required];
        const supported = check.supported ?? [];
        return (
          <li key={`contract-${check.contract ?? index}`}>
            {check.ok
              ? t("Needs {contract} {required} — supported")
                  .replace("{contract}", check.contract ?? "host contract")
                  .replace(
                    "{required}",
                    required.map((major) => `v${major}`).join(", "),
                  )
              : t(
                  "Needs {contract} {required} — not supported (host supports {supported})",
                )
                  .replace("{contract}", check.contract ?? "host contract")
                  .replace(
                    "{required}",
                    required.map((major) => `v${major}`).join(", "),
                  )
                  .replace(
                    "{supported}",
                    supported.length
                      ? supported.map((major) => `v${major}`).join(", ")
                      : "none",
                  )}{" "}
            {check.ok ? "✓" : "✗"}
          </li>
        );
      })}
    </ul>
  );
}
