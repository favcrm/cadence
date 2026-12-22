import { useCallback, useEffect, useRef, useState } from "react";
import Link from "../../ui/Link";
import Button from "../../ui/Button";
import Switch from "../../ui/Switch";
import {
  appExplorer,
  catalogUpdateHref,
  isSafeCatalogId,
  pendingCatalogUpdates,
  readAppCatalogCached,
  readAppCatalogSnapshot,
  workspaceApps,
  type AppBinding,
  type CatalogCard,
  type HomeInstallation,
  type Installation,
  type RemovePreview,
  notifyAppsChanged,
} from "../workspace-apps/workspaceApps";
import { hostedRestoreAvailable, pendingHostedLifecycle, runHostedLifecycle, type HostedLifecycleAction, type HostedLifecycleOutcome } from "../workspace-apps/hostedPrivateLifecycle";
import { privateSessionGeneration } from "../../lib/privateSession";
import { onPrivateReadsPaused, onPrivateSessionReset } from "../../lib/privateSession";
import type { Viewer } from "../projects/work";
import { useInstallations } from "../workspace-apps/useInstallations";
import { PrivateAppDialog } from "../workspace-apps/PrivateAppDialog";
import { AppAgentSettings } from "../workspace-apps/AppAgentSettings";
import { AppAutonomySettings } from "../workspace-apps/AppAutonomySettings";
import { StandingApprovalsCard } from "../workspace-apps/StandingApprovalsCard";
import { PrivateAppUpdaterSettings } from "../workspace-apps/PrivateAppUpdaterSettings";
import { CatalogBindings } from "../workspace-apps/CatalogBindings";
import { declaredSlots, isCatalogSlot } from "../workspace-apps/bindingChoices";
import {
  readWhatsAppSettings,
  whatsappSettingsSummary,
} from "../workspace-apps/whatsappSettings";
import "../workspace-apps/workspace-apps.css";
import "../workspace-apps/whatsappSettings.css";
import { AppGlyph } from "./shared";
import MemberAccessPanel from "./MemberAccessPanel";
import { appErrorCopy, appLoadErrorCopy, isUnchangedUpgradeError } from "./appErrors";
import { automaticUpgradeClaim, installConsentAllowsAutomatic, mayApplyAutomatically, recordedPackageSource } from "./automaticUpdates";
import {
  HostedRemoveDialog,
  ManageAppRemoveCard,
  RemoveDialog,
} from "./ManageAppDialogs";
import {
  ManageAppConnectionsCard,
  ManageAppPackageCard,
  type UpgradeProposalState,
  type WabaSummaryState,
} from "./ManageAppPackageCard";
import { Loading, Notice } from "../app-shell/shared/States";
import { useTranslate } from "../../lib/locale";
import "./explorer.css";

/**
 * The operator's Manage tab for one install (CAD-1129,
 * `/apps/manage/<install_id>`): update check, connections/setup,
 * access on/off and remove. Operator-only — the page itself refuses
 * non-operators and the daemon's `operator_connection` gate is the
 * second layer.
 */
export default function ManageApp({
  installId,
  viewer,
  automaticUpdatesEnabled = true,
  appAgentSession,
  hosted = false,
  hostedRemovalEnabled: hostedRemovalPresentationEnabled = false,
}: {
  installId: string;
  viewer: Viewer;
  automaticUpdatesEnabled?: boolean;
  appAgentSession: string | null;
  hosted?: boolean;
  hostedRemovalEnabled?: boolean;
}) {
  const t = useTranslate();
  const [inst, setInst] = useState<Installation | null>(null);
  const [home, setHome] = useState<HomeInstallation | null>(null);
  const [homeUnavailable, setHomeUnavailable] = useState(false);
  const [preview, setPreview] = useState<RemovePreview | null>(null);
  const [removeOpen, setRemoveOpen] = useState(false);
  const [removing, setRemoving] = useState(false);
  const [privateOpen, setPrivateOpen] = useState(false);
  const [restoring, setRestoring] = useState(false);
  const [hostedPending, setHostedPending] = useState<HostedLifecycleAction | null>(() => pendingHostedLifecycle(installId));
  const hostedLock = useRef(false);
  const lifecycleEpoch = useRef(0);
  const [, setDeadlineTick] = useState(0);
  const [hostedExpired, setHostedExpired] = useState(false);
  const [checking, setChecking] = useState(false);
  const [applying, setApplying] = useState(false);
  const [upgradeSource, setUpgradeSource] = useState("");
  const [automatic, setAutomatic] = useState(false);
  const [automaticReady, setAutomaticReady] = useState(false);
  const [savingAutomatic, setSavingAutomatic] = useState(false);
  const [armed, setArmed] = useState(false);
  const automaticRef = useRef(false);
  const preferenceWrite = useRef(0);
  const autoCheckKey = useRef("");
  const checkRef = useRef<(source: string, mode: "automatic" | "manual") => void>(() => {});
  const [upgradeProposal, setUpgradeProposal] = useState<UpgradeProposalState | null>(null);
  const currentInstallId = useRef(installId);
  currentInstallId.current = installId;
  const checkRequest = useRef(0);
  const applyRequest = useRef(0);
  const [notice, setNotice] = useState<string | null>(null);
  const hostedResult = useRef<HTMLDivElement>(null);
  const focusHostedResult = useRef(false);
  const [grantsRevision, setGrantsRevision] = useState(0);
  useEffect(() => {
    if (!removeOpen && notice && focusHostedResult.current) {
      focusHostedResult.current = false;
      hostedResult.current?.focus();
    }
  }, [notice, removeOpen]);
  const [error, setError] = useState<string | null>(null);
  const [catalogBindings, setCatalogBindings] = useState<AppBinding[] | null>(null);
  const [catalogError, setCatalogError] = useState(false);
  const [catalogBusy, setCatalogBusy] = useState(false);
  const catalogLock = useRef(false);
  const [wabaSummary, setWabaSummary] = useState<WabaSummaryState | null>(null);

  const isOp = viewer.operator === true && !viewer.readOnly;
  const [catalogCards, setCatalogCards] = useState<CatalogCard[] | null>(() => (isOp ? readAppCatalogSnapshot() : null));
  const hasCatalogSlots = inst?.source_kind === "private" && declaredSlots(inst).some(isCatalogSlot);
  const [reread, setReread] = useState(0);
  const refreshCatalog = useCallback(() => setReread(n => n + 1), []);
  // CAD-1438: "Open its page" spells the canonical `/apps/<key>` route,
  // resolved against the verified install list; ambiguous or unsafe
  // keys get no link instead of the retired ID route.
  const installs = useInstallations(viewer.operator === true, reread).list;
  useEffect(() => {
    if (!hosted || typeof inst?.restore_until !== "number") return;
    const delay = inst.restore_until - Date.now() + 1;
    if (delay <= 0) return;
    const timer = window.setTimeout(() => setDeadlineTick((n) => n + 1), Math.min(delay, 2147483647));
    return () => window.clearTimeout(timer);
  });
  useEffect(() => {
    const clearCatalog = () => setCatalogCards(null);
    const clearLifecycle = () => { lifecycleEpoch.current += 1; setHostedPending(pendingHostedLifecycle(installId)); setHostedExpired(false); setInst(null); setHome(null); setRemoveOpen(false); };
    const stopLifecyclePause = onPrivateReadsPaused(clearLifecycle);
    const stopLifecycleReset = onPrivateSessionReset(clearLifecycle);
    const stopPause = onPrivateReadsPaused(clearCatalog);
    const stopReset = onPrivateSessionReset(clearCatalog);
    return () => {
      stopPause();
      stopReset();
      stopLifecyclePause();
      stopLifecycleReset();
    };
  }, [installId]);
  useEffect(() => {
    if (!isOp) {
      setCatalogCards(null);
      return;
    }
    const controller = new AbortController();
    setError(null);
    setHome(null);
    setHomeUnavailable(false);
    const readEpoch = lifecycleEpoch.current;
    void workspaceApps.detail(installId, controller.signal)
      .then((d) => { if (!controller.signal.aborted && readEpoch === lifecycleEpoch.current) setInst(d); })
      .catch((e: unknown) => { if (!controller.signal.aborted) setError(appLoadErrorCopy(e, "Could not load the app. Try again in a moment.")); });
    void appExplorer.home(controller.signal)
      .then((h) => {
        if (controller.signal.aborted || readEpoch !== lifecycleEpoch.current) return;
        const row = Array.isArray(h.installations)
          ? h.installations.find((i) => i.install_id === installId)
          : undefined;
        if (!row || typeof row.attention?.state !== "string") {
          setHomeUnavailable(true);
          return;
        }
        setHome(row);
      })
      .catch(() => { if (!controller.signal.aborted) setHomeUnavailable(true); });
    const cachedCatalog = readAppCatalogSnapshot();
    if (cachedCatalog !== null) {
      setCatalogCards(cachedCatalog);
    } else {
      void readAppCatalogCached(controller.signal)
        .then((cards) => {
          if (!controller.signal.aborted) setCatalogCards(cards);
        })
        .catch(() => {
          // Catalog check stays best-effort; never block Manage on catalog failure.
        });
    }
    return () => controller.abort();
  }, [installId, reread, isOp]);

  useEffect(() => {
    setWabaSummary(null);
    if (!hosted || !isOp || !inst || inst.install_id !== installId || inst.name !== "waba" || inst.state === "removed" || inst.removed != null) {
      return;
    }
    const controller = new AbortController();
    void readWhatsAppSettings(installId, controller.signal)
      .then((snap) => {
        if (!controller.signal.aborted) setWabaSummary(whatsappSettingsSummary(snap));
      })
      .catch(() => {
        // Older boards without host WhatsApp settings routes degrade cleanly.
      });
    return () => controller.abort();
  }, [hosted, installId, inst?.install_id, inst?.name, inst?.state, inst?.removed, isOp, reread, grantsRevision]);

  useEffect(() => {
    if (!isOp || !inst || inst.install_id !== installId || !hasCatalogSlots || inst.state === "removed" || inst.removed != null) return;
    const slots = new Set(declaredSlots(inst).filter(isCatalogSlot).map((slot) => slot.slot));
    const controller = new AbortController();
    setCatalogBindings(null);
    setCatalogError(false);
    void workspaceApps.bindings(installId, undefined, controller.signal)
      .then((bindings) => {
        if (!Array.isArray(bindings) || bindings.some((binding) =>
          !binding || typeof binding !== "object" || Array.isArray(binding) ||
          binding.install_id !== installId || typeof binding.id !== "string" ||
          typeof binding.slot !== "string" ||
          (binding.context_id !== null && typeof binding.context_id !== "string") ||
          typeof binding.state !== "string" || !Number.isSafeInteger(binding.revision) ||
          typeof binding.digest !== "string" || !binding.config ||
          typeof binding.config !== "object" || Array.isArray(binding.config) ||
          (binding.context_id === null && slots.has(binding.slot) &&
            binding.state !== "configured" && binding.state !== "revoked")
        )) throw new Error("Invalid app bindings");
        if (!controller.signal.aborted) setCatalogBindings(bindings);
      })
      .catch(() => { if (!controller.signal.aborted) setCatalogError(true); });
    return () => controller.abort();
  }, [installId, inst?.digest, inst?.state, inst?.removed, hasCatalogSlots, isOp, reread, grantsRevision]);

  useEffect(() => {
    if (!automaticUpdatesEnabled || !isOp) return;
    const controller = new AbortController();
    setAutomatic(false);
    automaticRef.current = false;
    setArmed(false);
    setAutomaticReady(false);
    preferenceWrite.current += 1;
    setSavingAutomatic(false);
    autoCheckKey.current = "";
    void appExplorer.automaticUpdates(installId, controller.signal)
      .then((row) => {
        if (controller.signal.aborted) return;
        setAutomatic(row.automatic);
        automaticRef.current = row.automatic;
        setArmed(row.automatic);
        setAutomaticReady(true);
      })
      .catch(() => { if (!controller.signal.aborted) setAutomaticReady(false); });
    return () => controller.abort();
  }, [automaticUpdatesEnabled, installId, isOp]);

  useEffect(() => {
    // The saved preference is armed only after the server confirms it.
    // Opening the page with it already on checks once per package digest;
    // turning it off clears that mark so the next on checks again.
    if (!isOp || !armed) {
      if (!armed) autoCheckKey.current = "";
      return;
    }
    if (!inst || !installConsentAllowsAutomatic(inst)) return;
    const source = recordedPackageSource(inst.source);
    if (!source) return;
    const key = [installId, source, inst.digest, inst.catalog_generation].join("\0");
    if (autoCheckKey.current === key) return;
    autoCheckKey.current = key;
    checkRef.current(source, "automatic");
  }, [armed, installId, inst, isOp]);

  useEffect(() => {
    if (!inst) return;
    // CAD-1422: a `builtin:` source is retired — there is no embedded
    // upstream to prefill. Git installs keep their recorded URL.
    const source = inst.source?.kind === "git" ? inst.source.url ?? "" : "";
    setUpgradeSource(source);
    setUpgradeProposal(null);
  }, [inst]);

  if (viewer.operator === null) {
    return <main className="apps-detail px-4 lg:px-8 pt-4 pb-9" aria-label={t("manage app")}>
      {viewer.access === "unavailable" ? (
        <Notice state="access-unavailable" onRetry={viewer.onRetryAccess} retryLabel="Retry access check">
          {t("Access could not be confirmed. Retry the access check before acting.")}
        </Notice>
      ) : <Loading>{t("Checking whether this session can act…")}</Loading>}
    </main>;
  }
  if (!isOp) {
    return <main className="apps-detail px-4 lg:px-8 pt-4 pb-9">
      <div className="card px-4 py-5">
        <h2 className="font-medium text-ink-100 mb-1">{t("Manage is the operator's")}</h2>
        <p className="text-label text-ink-400">{t("Ask an admin to change access, updates or remove.")}</p>
      </div>
    </main>;
  }
  if (error) {
    return <main className="apps-detail px-4 lg:px-8 pt-4 pb-9">
      <div className="card px-4 py-5" role="alert">
        <h2 className="font-medium text-ink-100 mb-1">{t("Couldn't load the app")}</h2>
        <p className="text-label text-ink-400 mb-3">{t(error)}</p>
        <Link href="/apps" className="btn">{t("Back to Apps")}</Link>
      </div>
    </main>;
  }
  if (!inst) {
    return <main className="apps-detail px-4 lg:px-8 pt-4 pb-9"><p className="text-label text-ink-400" role="status">{t("Loading…")}</p></main>;
  }

  const removed = hosted ? inst.state === "removed" : inst.removed != null || home?.attention.state === "removed";
  const restorable = hosted ? !hostedExpired && inst.state === "removed" && hostedRestoreAvailable(inst.restore_until) : inst.restore_after == null || Date.now() / 1000 <= inst.restore_after;
  // Presentation only. AOS-776 enforces owner/membership, placement and same-origin on the server.
  const hostedAllowed = hosted && hostedRemovalPresentationEnabled && isOp && inst.install_id === installId && inst.source_kind === "private" && (inst.state === "active" || inst.state === "disabled" || inst.state === "removed");
  const off = !removed && (home?.attention.state === "off" || inst.approved === false);
  const catalogUpdate = !removed ? pendingCatalogUpdates(catalogCards, [inst]).get(installId) ?? null : null;
  const updateReady = home?.attention.state === "update" || catalogUpdate !== null;
  const catalogue = inst.catalogue;
  const catalogueId = catalogue && isSafeCatalogId(catalogue.id)
    && typeof inst.version === "string" && inst.version.length > 0
    && typeof inst.digest === "string" && /^sha256:[0-9a-f]{64}$/.test(inst.digest)
    && catalogue.version === inst.version && catalogue.digest === inst.digest
    ? catalogue.id : null;
  const reviewCatalogId = catalogUpdate?.catalogId ?? catalogueId;
  const catalogueHref = reviewCatalogId === null
    ? "/apps/explore"
    : catalogUpdateHref(reviewCatalogId, inst.install_id);

  const mutateCatalog = async (work: () => Promise<void>) => {
    if (!isOp || catalogLock.current) return;
    catalogLock.current = true;
    setCatalogBusy(true);
    setNotice(null);
    try {
      await work();
    } catch (e: unknown) {
      if (currentInstallId.current === installId)
        setNotice(appErrorCopy(e, "The saved tool grant could not be verified."));
    } finally {
      catalogLock.current = false;
      if (currentInstallId.current === installId) {
        setCatalogBusy(false);
        setReread((n) => n + 1);
      }
    }
  };

  const finishHosted = (outcome: HostedLifecycleOutcome, action: HostedLifecycleAction) => {
    setRemoveOpen(false);
    setHostedPending(outcome.kind === "uncertain" ? action : null);
    setNotice(outcome.message);
    if (outcome.kind === "denied" && outcome.expired) setHostedExpired(true);
    if (outcome.kind !== "confirmed") return;
    lifecycleEpoch.current += 1;
    setCatalogBindings(null);
    setWabaSummary(null);
    setGrantsRevision((n) => n + 1);
    setHostedExpired(false);
    setInst((old) => old ? { ...old, ...outcome.installation } : outcome.installation);
    setHome(null);
  };
  const hostedChange = (action: HostedLifecycleAction, checkOnly = false) => {
    if (!hostedAllowed || hostedLock.current || (!checkOnly && hostedPending !== null)) return;
    if (!checkOnly && action === "restore" && !hostedRestoreAvailable(inst.restore_until)) {
      setNotice("The restore window has closed.");
      return;
    }
    hostedLock.current = true;
    focusHostedResult.current = true;
    const generation = privateSessionGeneration();
    setRemoving(action === "remove"); setRestoring(action === "restore"); setNotice(null);
    void runHostedLifecycle(installId, action, checkOnly)
      .then((outcome) => {
        if (outcome && currentInstallId.current === installId) finishHosted(outcome, action);
      })
      .finally(() => { hostedLock.current = false; if (privateSessionGeneration() === generation) { setRemoving(false); setRestoring(false); } });
  };

  const openRemove = () => {
    if (hosted) { if (hostedAllowed && !hostedPending) setRemoveOpen(true); return; }
    void appExplorer.removePreview(installId)
      .then(setPreview)
      .catch((e: unknown) => setNotice(appErrorCopy(e, "Couldn't work out what removing would take. Try again in a moment.")));
    setRemoveOpen(true);
  };
  const doRemove = () => {
    if (hosted) { hostedChange("remove"); return; }
    if (!preview) return;
    setRemoving(true); setNotice(null);
    void appExplorer.remove(installId, {
      expected_generation: preview.generation,
      expected_digest: preview.digest,
      request_id: `rm-${Date.now()}`,
    })
      .then(() => {
        const now = Math.floor(Date.now() / 1000);
        setRemoveOpen(false);
        setNotice("Removed — it's under Recently removed for 30 days.");
        setInst({ ...inst, approved: false, removed: now, restore_after: now + 30 * 24 * 3600 });
        setHome((h) => h && { ...h, attention: { state: "removed", message: "Removed — restore within 30 days.", action: "restore", count: 0 } });
        notifyAppsChanged();
      })
      .catch((e: unknown) => { setRemoveOpen(false); setNotice(appErrorCopy(e, "Remove didn't finish. Nothing was removed.")); setReread((n) => n + 1); })
      .finally(() => setRemoving(false));
  };
  const restore = () => {
    if (hosted) { hostedChange("restore"); return; }
    setRestoring(true); setNotice(null);
    void appExplorer.restore(installId)
      .then(() => {
        setNotice("Restored — it's live again.");
        setInst({ ...inst, removed: null, restore_after: null });
        setHome((h) => h && { ...h, attention: { state: "ok", message: null, action: null, count: 0 } });
        notifyAppsChanged();
      })
      .catch((e: unknown) => {
        setNotice(appErrorCopy(e, "Restore didn't finish. Try again in a moment."));
        // A refusal means the record is not what the page assumed (the window
        // closed, or it is already live): read it again rather than guess.
        setReread((n) => n + 1);
      })
      .finally(() => setRestoring(false));
  };

  const applyKnown = (proposal: UpgradeProposalState, mode: "automatic" | "manual") => {
    const { source, receipt, expectedDigest, expectedGeneration } = proposal;
    const requestedInstallId = proposal.installId;
    const request = ++applyRequest.current;
    const isCurrentRequest = () => currentInstallId.current === requestedInstallId && applyRequest.current === request;
    setApplying(true); setNotice(null);
    void workspaceApps.upgrade(requestedInstallId, {
      source,
      expected_digest: expectedDigest,
      expected_generation: expectedGeneration,
      expected_new_digest: receipt.digest,
      request_id: `upgrade-${crypto.randomUUID()}`,
      catalogue_resolution: "manual",
      ...(mode === "automatic" ? automaticUpgradeClaim() : {}),
    })
      .then(async () => {
        await appExplorer.updateCheck(requestedInstallId).catch(() => undefined);
        if (!isCurrentRequest()) return;
        setNotice("Update applied."); setUpgradeProposal(null);
        notifyAppsChanged(); setReread((n) => n + 1);
      })
      .catch((e: unknown) => {
        if (!isCurrentRequest()) return;
        setNotice(appErrorCopy(e, "The update wasn't applied. Check the current package and try again."));
        setReread((n) => n + 1);
      })
      .finally(() => { if (isCurrentRequest()) setApplying(false); });
  };
  const checkPackageUpdate = (source: string, mode: "automatic" | "manual") => {
    if (!source) return;
    const requestedInstallId = installId;
    const request = ++checkRequest.current;
    const expectedDigest = inst.digest;
    const expectedGeneration = inst.catalog_generation;
    const recorded = recordedPackageSource(inst.source);
    const isCurrentRequest = () => currentInstallId.current === requestedInstallId && checkRequest.current === request;
    setChecking(true); setNotice(null); setUpgradeProposal(null);
    void workspaceApps.upgradeCheck(requestedInstallId, {
      source, expected_digest: expectedDigest, expected_generation: expectedGeneration,
      catalogue_resolution: "manual",
    })
      .then(async (receipt) => {
        if (!isCurrentRequest()) return;
        const proposal = { installId: requestedInstallId, source, expectedDigest, expectedGeneration, receipt };
        setUpgradeProposal(proposal);
        // Check update, and any source other than the recorded one, wait
        // for Apply. Automatic apply re-reads the saved switch and the
        // install's consent: a stale tab must not turn a revoked app back
        // on or apply after the switch was turned off.
        if (mode !== "automatic" || !mayApplyAutomatically({ checkedSource: source, recordedSource: recorded, receipt })) return;
        const [fresh, preference] = await Promise.all([
          workspaceApps.detail(requestedInstallId),
          appExplorer.automaticUpdates(requestedInstallId),
        ]);
        if (!isCurrentRequest() || !preference.automatic || !installConsentAllowsAutomatic(fresh)) return;
        // The re-read above finishes before the server fetches the package.
        // Carry the approval it saw; the server refuses the commit if that
        // consent or the switch changed during the fetch.
        applyKnown(proposal, "automatic");
      })
      .catch((e: unknown) => {
        if (!isCurrentRequest()) return;
        setNotice(appErrorCopy(e, "The update check didn't finish. Try again in a moment."));
        if (!isUnchangedUpgradeError(e)) setReread((n) => n + 1);
      })
      .finally(() => { if (isCurrentRequest()) setChecking(false); });
  };
  checkRef.current = (source, mode) => { checkPackageUpdate(source, mode); };
  const proposalMatchesCurrent = upgradeProposal != null
    && upgradeProposal.installId === installId
    && upgradeProposal.source === upgradeSource.trim()
    && upgradeProposal.expectedDigest === inst.digest
    && upgradeProposal.expectedGeneration === inst.catalog_generation;
  const toggleAutomatic = () => {
    if (!automaticReady || removed || checking || applying || savingAutomatic) return;
    const next = !automatic;
    const requestedInstallId = installId;
    const confirmed = automaticRef.current;
    const write = ++preferenceWrite.current;
    setSavingAutomatic(true);
    setAutomatic(next);
    // Turning it off stops an in-flight automatic apply immediately. Turning
    // it on does not: the server row is what arms the next check.
    if (!next) {
      automaticRef.current = false;
      setArmed(false);
    }
    void appExplorer.setAutomaticUpdates(requestedInstallId, next)
      .then((row) => {
        if (preferenceWrite.current !== write || currentInstallId.current !== requestedInstallId) return;
        setAutomatic(row.automatic);
        automaticRef.current = row.automatic;
        setArmed(row.automatic);
      })
      .catch((e: unknown) => {
        if (preferenceWrite.current !== write || currentInstallId.current !== requestedInstallId) return;
        setAutomatic(confirmed);
        automaticRef.current = confirmed;
        setArmed(confirmed);
        setNotice(appErrorCopy(e, "Automatic updates were not changed. Try again in a moment."));
      })
      .finally(() => {
        if (preferenceWrite.current === write) setSavingAutomatic(false);
      });
  };

  return (
    <main className="apps-detail px-4 lg:px-8 pt-4 pb-9 min-w-0" aria-label={`Manage ${inst.title}`}>
      <Link href="/apps" className="text-label text-ink-400 hover:text-ink-100">{t("← Apps")}</Link>
      <div className="hero mt-3">
        <AppGlyph name={inst.name} size="lg" />
        <div className="min-w-0">
          <h1>{t("Manage {title}").replace("{title}", () => inst.title)}</h1>
          <p className="tag">{inst.summary}</p>
        </div>
      </div>

      {notice && <div ref={hosted ? hostedResult : undefined} tabIndex={hosted ? -1 : undefined} className="alert info mt-4" role="status">{t(notice)}</div>}
      {removed && !hostedPending && <div className="alert warn mt-4" role="status">{hosted && !hostedAllowed ? t("Removed") : restorable ? t("Removed. Restore brings it back within its 30-day window.") : hosted && !Number.isSafeInteger(inst.restore_until) ? t("The restore deadline could not be verified.") : t("Removed. The 30-day restore window has closed, so it stays removed.")}</div>}
      {hostedAllowed && hostedPending && <div className="mt-3">
        {!notice && <p role="status">{t("The result could not be confirmed. Check again before making another change.")}</p>}
        <Button className="btn-sm" disabled={removing || restoring} onClick={() => hostedChange(hostedPending, true)}>{t("Check again")}</Button>
      </div>}

      {/* CAD-2215: exact-conversation member access, above the rest of
          Manage. It re-reads the daemon's list itself and refuses every
          write it cannot prove from that answer. */}
      <MemberAccessPanel installId={installId} operator={isOp} />
      {privateOpen && <PrivateAppDialog installation={inst} onClose={() => setPrivateOpen(false)} onInstalled={() => setReread((n) => n + 1)} />}

      <div className="mgrid mt-5">
        {appAgentSession && !removed && !off && inst.install_id === installId &&
          (inst.state === undefined || inst.state === "active") &&
          (inst.approved === true || inst.approval?.state === "approved") &&
          <AppAgentSettings key={appAgentSession} installId={installId} appName={inst.name} installedDigest={inst.digest} busy={applying || removing || restoring} />}
        {hosted && isOp && appAgentSession && !removed && !off && inst.install_id === installId &&
          (inst.state === undefined || inst.state === "active") &&
          (inst.approved === true || inst.approval?.state === "approved") &&
          <AppAutonomySettings key={`autonomy-${appAgentSession}:${inst.name}`} appName={inst.name} busy={applying || removing || restoring} />}
        {isOp && appAgentSession && !removed && !off && inst.install_id === installId &&
          (inst.state === undefined || inst.state === "active") &&
          (inst.approved === true || inst.approval?.state === "approved") &&
          <StandingApprovalsCard key={`grants-${appAgentSession}`} app={inst.name} busy={applying || removing || restoring} />}
        {inst.source_kind === "private" && isOp && appAgentSession && !removed && !off && inst.install_id === installId &&
          (inst.state === undefined || inst.state === "active") &&
          (inst.approved === true || inst.approval?.state === "approved") &&
          <PrivateAppUpdaterSettings key={`updater-${appAgentSession}`} installId={installId} installedDigest={inst.digest} busy={applying || removing || restoring} />}
        <ManageAppPackageCard
          inst={inst}
          removed={removed}
          restorable={restorable}
          updateReady={updateReady}
          home={home}
          homeUnavailable={homeUnavailable}
          catalogUpdate={catalogUpdate}
          reviewCatalogId={reviewCatalogId}
          catalogueHref={catalogueHref}
          automatic={automatic}
          automaticReady={automaticReady}
          checking={checking}
          applying={applying}
          savingAutomatic={savingAutomatic}
          upgradeSource={upgradeSource}
          upgradeProposal={upgradeProposal}
          proposalMatchesCurrent={proposalMatchesCurrent}
          onOpenPrivate={() => setPrivateOpen(true)}
          onToggleAutomatic={toggleAutomatic}
          onUpgradeSourceChange={(value) => { setUpgradeSource(value); setUpgradeProposal(null); }}
          onCheckPackageUpdate={checkPackageUpdate}
          onApplyKnown={applyKnown}
        />

        <ManageAppConnectionsCard
          inst={inst}
          installs={installs}
          hasCatalogSlots={hasCatalogSlots}
          wabaSummary={wabaSummary}
          removed={removed}
          hosted={hosted}
        />

        {hasCatalogSlots && !removed && (
          catalogBindings ? (
            <CatalogBindings installation={inst} bindings={catalogBindings} canWrite={isOp}
              busy={catalogBusy || checking || applying || restoring || removing} mutate={mutateCatalog}
              refresh={refreshCatalog} />
          ) : (
            <div className="card mcard">
              {catalogError ? <p role="alert">{t("The saved tool grant could not be verified.")}</p>
                : <p role="status">{t("Loading platform tools…")}</p>}
              {catalogError && <Button onClick={() => setReread((n) => n + 1)}>{t("Retry")}</Button>}
            </div>
          )
        )}

        <div className="card mcard">
          <h3>{t("Access")}</h3>
          <div className="swrow">
            <div>
              <p>{t("Let {title} work").replace("{title}", () => inst.title)}</p>
              <p className="hint">{removed ? t("Off — the app is removed.") : off ? t("Off — it can't run or use its connections. Its data is kept.") : t("On — it can run and use its connections.")}</p>
            </div>
            <Switch
              checked={!off && !removed}
              label={`Let ${inst.title} work`}
              onToggle={() => setNotice(off ? "Turn on through the app's page — consent is recorded there." : "Turn off through the app's page — consent is revoked there.")}
            />
          </div>
        </div>

        <ManageAppRemoveCard
          inst={inst}
          hosted={hosted}
          hostedAllowed={hostedAllowed}
          hostedPending={hostedPending}
          removed={removed}
          restorable={restorable}
          restoring={restoring}
          onRestore={restore}
          onOpenRemove={openRemove}
        />
      </div>

      {!hosted && removeOpen && preview && (
        <RemoveDialog preview={preview} removing={removing} onCancel={() => setRemoveOpen(false)} onConfirm={doRemove} />
      )}
      {hosted && removeOpen && hostedAllowed && (
        <HostedRemoveDialog inst={inst} removing={removing} onCancel={() => setRemoveOpen(false)} onConfirm={doRemove} />
      )}
    </main>
  );
}
