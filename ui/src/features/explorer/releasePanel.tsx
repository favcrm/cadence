import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import Link from "../../ui/Link";
import Button from "../../ui/Button";
import { useLocale, useTranslate } from "../../lib/locale";
import { ApiError } from "../../lib/apiError";
import { localizedAppTitle } from "../workspace-apps/appLocale";
import {
  onPrivateReadsPaused,
  onPrivateSessionReset,
  privateReadsAllowed,
  privateSessionGeneration,
} from "../../lib/privateSession";
import {
  appExplorer,
  notifyAppsChanged,
  workspaceApps,
  type CatalogueLocator,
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
import {
  applyCheckedRelease,
  CheckedMismatch,
  compareVersions,
  completeReview,
  locatorEq,
  outcomeLocks,
  publishOutcome,
  settleOutcome,
  STALE,
  subscribeOutcomes,
  WITHDRAWN,
  type Flow,
  type OutcomeLock,
  type PanelNote,
  type Receipt,
} from "./releasePanelModel";
import {
  ReleaseInstallReviewDialog,
  type AppliedSuccess,
  type ReviewAction,
} from "./ReleaseInstallReviewDialog";
import {
  ReleasePanelStatusNotices,
  ReleaseVersionPicker,
  type ReleaseMode,
} from "./ReleasePanelStatusNotices";
import "./publicDirectory.css";

export type { PanelNote, Receipt } from "./releasePanelModel";
export { applyCheckedRelease } from "./releasePanelModel";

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
  const [checking, setChecking] = useState(false);
  const [reconciling, setReconciling] = useState(false);
  const [reviewOpen, setReviewOpen] = useState(false);
  const [reviewAction, setReviewAction] = useState<ReviewAction>("install");
  const [appliedSuccess, setAppliedSuccess] = useState<AppliedSuccess | null>(
    null,
  );
  const justAppliedId = useRef<string | null>(null);
  const [flow, setFlow] = useState<Flow>({ kind: "none" });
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

  const relation = (): ReleaseMode => {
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
    if (applying) return;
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
    void (async () => {
      const row = await applyCheckedRelease(app, release, receipt);
      settleOutcome(app.id, pending, false);
      // The destination/sidebar must refresh even if this route unmounted.
      // Never publish old-session installation data into a new private session.
      if (currentSession()) notifyAppsChanged();
      if (!live()) return;

      justAppliedId.current = row.install_id;
      setFlow({ kind: "none" });
      setAppliedSuccess({
        installId: row.install_id,
        version: row.version,
        action: appliedAction,
      });
      setReviewOpen(true);
      setNote({
        tone: "status",
        observed: {
          installId: row.install_id,
          version: row.version,
          selectionVersion: release.version,
        },
        text: t(
          appliedAction === "replace_private"
            ? "Switched to store release {version}. Retained workspace data stays intact; connection grants must be approved again."
            : appliedAction === "reinstall"
              ? "Reinstalled package {version}. Connections and execution keep their own approval checks."
              : receipt.kind === "install"
                ? "Installed package {version}. Connections and execution keep their own approval checks."
                : "Updated package to {version}. Connections and execution keep their own approval checks.",
        ).replace("{version}", row.version),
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
      <ReleasePanelStatusNotices
        appId={app.id}
        displayTitle={displayTitle}
        release={release}
        selected={selected}
        versions={versions}
        versionsError={versionsError}
        onRetryVersions={onRetryVersions}
        install={install}
        installsReady={installsReady}
        installsError={installsError}
        onRetryInstalls={onRetryInstalls}
        chooser={chooser}
        installParamMissing={installParamMissing}
        removed={removed}
        mode={mode}
        operator={operator}
        signedIn={signedIn}
        isLocked={isLocked}
        applying={applying}
        note={note}
        showReviewDialog={showReviewDialog}
        outcomeNoteRef={outcomeNote}
        t={t}
      />

      {showReviewDialog && (
        <ReleaseInstallReviewDialog
          dialogRef={installDialog}
          headingRef={reviewHeading}
          outcomeNoteRef={outcomeNote}
          app={app}
          displayTitle={displayTitle}
          release={release}
          install={install}
          openHref={openHref}
          operator={operator}
          reviewAction={reviewAction}
          appliedSuccess={appliedSuccess}
          checking={checking}
          applying={applying}
          checkable={checkable}
          offered={offered}
          proposalMatches={proposalMatches}
          flow={flow}
          note={note}
          onCancel={cancelInstallReview}
          onRetryCheck={startCheck}
          onApply={startApply}
          onPaired={(alias, version) => {
            setAppliedSuccess((prev) =>
              prev ? { ...prev, pairedAlias: alias } : prev,
            );
            setNote((prev) =>
              prev
                ? {
                    ...prev,
                    text: t(
                      "Installed package {version} and bound @{alias} as default AI.",
                    )
                      .replace("{version}", () => version)
                      .replace("{alias}", () => alias),
                  }
                : prev,
            );
          }}
          t={t}
        />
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
        <ReleaseVersionPicker
          app={app}
          versions={versions}
          recommended={recommended}
          install={install}
          removed={removed}
          selected={selected}
          disabled={applying || reconciling}
          onSelectVersion={onSelectVersion}
          t={t}
        />
      )}
    </aside>
  );
}
