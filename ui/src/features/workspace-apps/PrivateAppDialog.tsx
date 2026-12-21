import { useEffect, useId, useRef, useState } from "react";
import { ApiError } from "../../lib/apiError";
import { onPrivateReadsPaused, onPrivateSessionReset, privateReadsAllowed, privateSessionGeneration } from "../../lib/privateSession";
import { useLocale } from "../../lib/locale";
import { normalizeUrlInput } from "../../lib/urlInput";
import Button from "../../ui/Button";
import { AppGlyph } from "../explorer/shared";
import { installedAppHref } from "../apps/appViewModel";
import { localizedAppTitle, parseAppDisplayI18n } from "./appLocale";
import { notifyAppsChanged, type HomeInstallation, type Installation } from "./workspaceApps";
import { WorkspaceDialog } from "./WorkspaceDialog";
import { PrivateAppReviewPanel, packageCheckError } from "./PrivateAppReviewPanel";
import {
  applyPrivateApp,
  authorizeHostedPrivateReview,
  checkPrivateApp,
  decideHostedPrivateReview,
  fetchGithubPrivateApp,
  getHostedPrivateReview,
  githubPrivateAppAvailable,
  grantPrivateAppUpdatePolicy,
  type HostedPrivateReview,
  type PrivateReview,
  type PrivateTarget,
} from "./privateAppUpload";

const ZIP_LIMIT = 8 * 1024 * 1024;
const THIRTY_DAYS_MS = 30 * 24 * 60 * 60 * 1000;
const STALE_REVIEW = "Workspace apps changed after this review was created. Ask the requester for a new review.";

/** The owner reviews a host-checked package before explicitly committing the same File. */
export function PrivateAppDialog({ installation, reviewId, removedPrivateApps, restoringId, restoreDisabled, onRestorePrivate, onClose, onInstalled }: {
  installation?: Installation;
  reviewId?: string;
  removedPrivateApps?: HomeInstallation[];
  restoringId?: string | null;
  restoreDisabled?: boolean;
  onRestorePrivate?: (installId: string) => void;
  onClose: () => void;
  onInstalled: () => void;
}) {
  const { locale, t } = useLocale();
  const githubInputId = useId();
  const fileInputId = useId();
  const [file, setFile] = useState<File | null>(null);
  const [dragging, setDragging] = useState(false);
  const [source, setSource] = useState<"upload" | "github">("upload");
  const [githubAvailable, setGithubAvailable] = useState(false);
  const [githubUrl, setGithubUrl] = useState("");
  const [checkedFile, setCheckedFile] = useState<File | null>(null);
  const [provenance, setProvenance] = useState<{ url: string; digest: string } | null>(null);
  const [review, setReview] = useState<PrivateReview | null>(null);
  const [consent, setConsent] = useState(false);
  const [hostedReview, setHostedReview] = useState<HostedPrivateReview | null>(null);
  const [hostedLoading, setHostedLoading] = useState(Boolean(reviewId !== undefined));
  const [busy, setBusy] = useState<"check" | "apply" | "authorize" | "reject" | "policy" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [errorRequestId, setErrorRequestId] = useState<string | null>(null);
  const [policyStatus, setPolicyStatus] = useState<"idle" | "granted" | "error">("idle");
  const [policyMessage, setPolicyMessage] = useState<string | null>(null);
  const [policyRequestId, setPolicyRequestId] = useState<string | null>(null);
  const [uncertain, setUncertain] = useState(false);
  const [installed, setInstalled] = useState<Installation | null>(null);
  const reviewHeading = useRef<HTMLHeadingElement>(null);
  const inFlight = useRef(false);
  const epoch = useRef(0);
  useEffect(() => {
    const controller = new AbortController();
    const current = epoch.current;
    if (reviewId === undefined) void githubPrivateAppAvailable(controller.signal).then((available) => {
      if (!controller.signal.aborted && epoch.current === current && privateReadsAllowed()) setGithubAvailable(available);
    });
    else {
      setHostedLoading(true);
      setError(null); setErrorRequestId(null);
      setPolicyStatus("idle"); setPolicyMessage(null); setPolicyRequestId(null);
      void getHostedPrivateReview(reviewId, controller.signal).then((request) => {
        if (controller.signal.aborted || epoch.current !== current || !privateReadsAllowed()) return;
        setHostedReview(request);
        const stale = request.state === "pending" && request.catalogStale;
        setError(stale ? STALE_REVIEW : null);
        setReview(request.state === "pending" && !stale ? request.review : null);
        setUncertain(false);
      }).catch((cause) => {
        if (!controller.signal.aborted && epoch.current === current) {
          setError("This review is missing or unavailable.");
          setErrorRequestId(cause instanceof ApiError ? (cause.requestId ?? null) : null);
        }
      }).finally(() => { if (!controller.signal.aborted && epoch.current === current) setHostedLoading(false); });
    }
    const invalidate = () => {
      epoch.current++;
      setGithubAvailable(false); setSource("upload"); setReview(null); setCheckedFile(null);
      setProvenance(null); setConsent(false); setGithubUrl(""); setFile(null); setError(null); setErrorRequestId(null);
      setHostedReview(null); setHostedLoading(false);
      setPolicyStatus("idle"); setPolicyMessage(null); setPolicyRequestId(null);
      if (reviewId !== undefined) setError("This review is missing or unavailable.");
    };
    const stopPause = onPrivateReadsPaused(invalidate);
    const stopReset = onPrivateSessionReset(invalidate);
    return () => { epoch.current++; controller.abort(); stopPause(); stopReset(); };
  }, [reviewId]);
  useEffect(() => { if (review) reviewHeading.current?.focus(); }, [review]);
  const target: PrivateTarget | null = installation ? {
    installId: installation.install_id,
    name: installation.name,
    digest: installation.digest,
    generation: installation.catalog_generation,
  } : null;
  const title = reviewId !== undefined ? t("Review private app request") : installation ? t("Update private app") : t("Add a private app");
  const subtitle = reviewId !== undefined
    ? t("Inspect the requested package and its workspace access before approving.")
    : t("Private apps stay in this workspace and never appear in the public directory.");
  const close = () => { if (!inFlight.current) onClose(); };
  const selectFile = (selected: File | null) => {
    if (inFlight.current) return;
    setReview(null); setCheckedFile(null); setProvenance(null); setConsent(false); setError(null); setErrorRequestId(null);
    if (selected && (selected.size === 0 || selected.size > ZIP_LIMIT)) {
      setFile(null);
      setError(t("Choose a non-empty ZIP no larger than 8 MiB."));
      return;
    }
    setFile(selected);
  };
  const check = async () => {
    if ((source === "upload" ? !file : !githubUrl.trim()) || inFlight.current) return;
    const normalizedGithubUrl = source === "github" ? normalizeUrlInput(githubUrl) : "";
    if (source === "github" && normalizedGithubUrl !== githubUrl) {
      setGithubUrl(normalizedGithubUrl);
    }
    const current = epoch.current;
    const generation = privateSessionGeneration();
    inFlight.current = true;
    setBusy("check"); setError(null); setErrorRequestId(null); setReview(null); setCheckedFile(null); setProvenance(null); setConsent(false);
    try {
      const fetched = source === "github" ? await fetchGithubPrivateApp(normalizedGithubUrl) : null;
      if (epoch.current !== current || !privateReadsAllowed() || privateSessionGeneration() !== generation ||
          (fetched && fetched.sessionGeneration !== generation)) return;
      const selected = fetched?.file ?? file;
      if (!selected) return;
      const checked = await checkPrivateApp(selected, target);
      if (epoch.current !== current || !privateReadsAllowed() || privateSessionGeneration() !== generation) return;
      setCheckedFile(selected);
      setProvenance(fetched ? { url: normalizedGithubUrl, digest: fetched.digest } : null);
      setReview(checked);
    } catch (cause) {
      if (epoch.current !== current || !privateReadsAllowed() || privateSessionGeneration() !== generation) return;
      setError(t(packageCheckError(cause, source)));
      setErrorRequestId(cause instanceof ApiError ? (cause.requestId ?? null) : null);
    } finally { inFlight.current = false; setBusy(null); }
  };
  const apply = async () => {
    if (!checkedFile || !review || !consent || inFlight.current || !review.compatible || review.warnings) return;
    const current = epoch.current;
    inFlight.current = true;
    setBusy("apply"); setError(null); setErrorRequestId(null);
    try {
      const result = await applyPrivateApp(checkedFile, review);
      if (epoch.current !== current || !privateReadsAllowed()) { setUncertain(true); notifyAppsChanged(); return; }
      setInstalled(result);
      notifyAppsChanged();
      onInstalled();
    } catch {
      // An intermediary can reject the response after the install was forwarded.
      // Refresh the workspace before attempting another install or update.
      setReview(null); setUncertain(true); notifyAppsChanged();
    } finally { inFlight.current = false; setBusy(null); }
  };
  const authorize = async () => {
    if (!hostedReview || hostedReview.state !== "pending" || hostedReview.catalogStale || !consent || !hostedReview.review.compatible || hostedReview.review.warnings || inFlight.current) return;
    const current = epoch.current;
    inFlight.current = true;
    setBusy("authorize"); setError(null); setErrorRequestId(null);
    try {
      const result = await authorizeHostedPrivateReview(hostedReview);
      if (epoch.current !== current || !privateReadsAllowed()) return;
      setHostedReview(result);
      if (result.state !== "pending" || result.catalogStale) setReview(null);
    } catch (cause) {
      if (epoch.current !== current || !privateReadsAllowed()) return;
      if (cause instanceof ApiError && cause.status === 409 && (cause.code === "installation_stale" || cause.code === "app_exists" || cause.code === "package_changed")) {
        setReview(null);
        setError(STALE_REVIEW);
        setErrorRequestId(cause.requestId ?? null);
      } else if (cause instanceof ApiError && cause.status === 403) {
        setError("Only a current workspace owner can review this request.");
        setErrorRequestId(cause.requestId ?? null);
      } else {
        setError(cause instanceof ApiError && cause.message ? cause.message : "The authorization did not finish.");
        setErrorRequestId(cause instanceof ApiError ? (cause.requestId ?? null) : null);
      }
    } finally { inFlight.current = false; setBusy(null); }
  };
  const decide = async (decision: "install" | "reject") => {
    if (!hostedReview || hostedReview.state !== "pending" || inFlight.current ||
        (decision === "install" && (hostedReview.catalogStale || !consent || !hostedReview.review.compatible || hostedReview.review.warnings))) return;
    const current = epoch.current;
    inFlight.current = true;
    setBusy(decision === "install" ? "apply" : "reject"); setError(null); setErrorRequestId(null);
    try {
      const result = await decideHostedPrivateReview(hostedReview, decision);
      if (epoch.current !== current || !privateReadsAllowed()) return;
      setHostedReview(result); setReview(null);
      if (result.state === "installed") { notifyAppsChanged(); onInstalled(); }
    } catch (cause) {
      if (epoch.current !== current || !privateReadsAllowed()) return;
      setReview(null);
      if (cause instanceof ApiError && cause.status === 409 && (cause.code === "installation_stale" || cause.code === "app_exists" || cause.code === "package_changed")) {
        setError(STALE_REVIEW);
        setErrorRequestId(cause.requestId ?? null);
      } else if (cause instanceof ApiError && cause.status === 403) {
        setError("Only a current workspace owner can review this request.");
        setErrorRequestId(cause.requestId ?? null);
      } else {
        setUncertain(true);
        setErrorRequestId(cause instanceof ApiError ? (cause.requestId ?? null) : null);
        if (decision === "install") notifyAppsChanged();
      }
    } finally { inFlight.current = false; setBusy(null); }
  };
  const grantRoutinePolicy = async () => {
    const installTargetId = hostedReview?.installedInstallId ?? hostedReview?.review.target?.installId ?? installation?.install_id;
    const agent = hostedReview?.requestingAgent;
    if (!hostedReview || hostedReview.state !== "installed" || !installTargetId || !agent?.startsWith("agents/") || inFlight.current) return;
    const current = epoch.current;
    inFlight.current = true;
    setBusy("policy"); setPolicyStatus("idle"); setPolicyMessage(null); setPolicyRequestId(null);
    try {
      await grantPrivateAppUpdatePolicy({
        installId: installTargetId,
        expectedDigest: hostedReview.review.digest,
        agent,
        source: "staged_zip",
        expiresAt: Date.now() + THIRTY_DAYS_MS,
      });
      if (epoch.current !== current || !privateReadsAllowed()) return;
      setPolicyStatus("granted");
      setPolicyMessage(t("Routine patch permission saved for 30 days."));
    } catch (cause) {
      if (epoch.current !== current || !privateReadsAllowed()) return;
      setPolicyStatus("error");
      setPolicyMessage(cause instanceof ApiError && cause.message ? cause.message : t("Routine update permission could not be saved."));
      setPolicyRequestId(cause instanceof ApiError ? (cause.requestId ?? null) : null);
    } finally { inFlight.current = false; setBusy(null); }
  };

  const installedHref = installed ? installedAppHref(installed.name) : null;

  const footer = hostedLoading ? null : reviewId !== undefined && !review && !uncertain ? (
    <div className="pa-foot-row">
      <span />
      <Button onClick={close}>{t("Back to apps")}</Button>
    </div>
  ) : installed ? (
    <div className="pa-foot-row">
      <Button className="btn-ghost" onClick={close}>{t("Back to apps")}</Button>
      <div className="flex flex-wrap gap-2">
        <Button href={`/apps/manage/${encodeURIComponent(installed.install_id)}`}>{t("Manage app")}</Button>
        {installedHref && <Button className="btn-primary" href={installedHref}>{t("Open app")}</Button>}
      </div>
    </div>
  ) : uncertain ? (
    <div className="pa-foot-row">
      <span />
      <Button onClick={close}>{t("Back to apps")}</Button>
    </div>
  ) : !review ? (
    <div className="pa-foot-row">
      <Button className="btn-ghost" disabled={busy !== null} onClick={close}>{t("Cancel")}</Button>
      <Button
        className="btn-primary"
        disabled={(source === "upload" ? !file : !githubUrl.trim()) || busy !== null}
        onClick={() => void check()}
      >
        {busy === "check" ? t("Checking…") : t("Check package")}
      </Button>
    </div>
  ) : (
    <>
      <label className="pa-consent-row">
        <input type="checkbox" checked={consent} onChange={(event) => setConsent(event.currentTarget.checked)} disabled={busy !== null} />
        <span>{t("I reviewed this version and its requested access.")}</span>
      </label>
      <div className="pa-foot-row">
        {hostedReview ? (
          <>
            <Button disabled={busy !== null} onClick={() => void decide("reject")}>
              {busy === "reject" ? t("Rejecting…") : t("Reject request")}
            </Button>
            {hostedReview.requestingAgent && !hostedReview.authorizedBy && (
              <Button
                disabled={!consent || !review.compatible || review.warnings || busy !== null}
                onClick={() => void authorize()}
              >
                {busy === "authorize" ? t("Authorizing…") : t("Authorize agent to apply")}
              </Button>
            )}
            <Button
              className="btn-primary"
              disabled={!consent || !review.compatible || review.warnings || busy !== null}
              onClick={() => void decide("install")}
            >
              {busy === "apply" ? t("Installing…") : t("Approve and install")}
            </Button>
          </>
        ) : (
          <>
            <Button disabled={busy !== null} onClick={() => { setReview(null); setCheckedFile(null); setProvenance(null); setConsent(false); }}>
              {t("Back")}
            </Button>
            <Button
              className="btn-primary"
              disabled={!consent || !review.compatible || review.warnings || busy !== null}
              onClick={() => void apply()}
            >
              {busy === "apply" ? t("Installing…") : installation ? t("Install update") : t("Install private app")}
            </Button>
          </>
        )}
      </div>
    </>
  );

  return (
    <WorkspaceDialog
      title={title}
      subtitle={subtitle}
      badge={t("This workspace only")}
      footer={footer}
      className="wa-private-dialog"
      onClose={close}
    >
      {hostedLoading ? (
        <p className="text-label text-ink-400" role="status">{t("Loading review…")}</p>
      ) : reviewId !== undefined && !review && !uncertain ? (
        <div className="space-y-3" role={error ? "alert" : "status"}>
          <p className="text-secondary text-ink-200">{error ? t(error) : hostedReview?.state === "installed" ? t("This request has been installed.") : hostedReview?.state === "rejected" ? t("This request was rejected.") : hostedReview?.state === "expired" ? t("This request has expired.") : t("This review is missing or unavailable.")}</p>
          {errorRequestId && <p className="text-micro text-ink-400 num">Ref: {errorRequestId}</p>}
          {!error && hostedReview?.state === "installed" && hostedReview.requestingAgent?.startsWith("agents/") &&
            (hostedReview.installedInstallId ?? hostedReview.review.target?.installId ?? installation?.install_id) && (
            <div className="space-y-2 border-t border-ink-800 pt-3">
              <p className="text-label text-ink-400">
                {t("Optionally allow {agent} to apply routine patch updates (no new permissions) for 30 days.")
                  .replace("{agent}", () => hostedReview.requestingAgent ?? "")}
              </p>
              {policyStatus !== "granted" && (
                <Button className="btn-sm" disabled={busy !== null} onClick={() => void grantRoutinePolicy()}>
                  {busy === "policy" ? t("Saving…") : t("Allow routine patch updates (30 days)")}
                </Button>
              )}
              {policyMessage && (
                <p className={`text-label ${policyStatus === "error" ? "text-fail" : "text-ink-200"}`} role={policyStatus === "error" ? "alert" : "status"}>
                  {policyMessage}
                  {policyRequestId && <span className="ml-2 text-micro text-ink-400 num">Ref: {policyRequestId}</span>}
                </p>
              )}
            </div>
          )}
        </div>
      ) : installed ? (
        <div className="pa-installed" role="status">
          <div className="pa-installed-badge" aria-hidden>✓</div>
          <h3 className="text-cardtitle font-semibold text-ink-100">{installation ? t("Private app updated") : t("Private app installed")}</h3>
          <p className="text-label text-ink-400">{t("The checked version is installed in this workspace.")}</p>
          <div className="pa-installed-pkg">
            <AppGlyph name={installed.name} title={installed.title} size="sm" />
            <div className="text-left min-w-0">
              <div className="text-secondary font-semibold text-ink-100 truncate">{installed.title}</div>
              <div className="text-micro text-ink-400 num">v{installed.version}</div>
            </div>
          </div>
        </div>
      ) : uncertain ? (
        <div className="space-y-2" role="alert">
          <h3 className="text-cardtitle font-semibold text-ink-100">{t(reviewId !== undefined ? "Decision outcome unknown" : "Installation outcome unknown")}</h3>
          <p className="text-label text-ink-400">{t(reviewId !== undefined ? "The workspace did not confirm the decision. Open the review link again to see its current status." : "The workspace did not confirm the result. Refresh your apps before trying again.")}</p>
        </div>
      ) : (
        <div className="pa-body-stack">
          {reviewId === undefined && (
            <ol className="pa-stepper" aria-label={t("Installation progress")}>
              <li className="pa-step" aria-current={!review ? "step" : undefined} data-done={review ? "true" : undefined}>
                <span className="pa-step-num" aria-hidden>{review ? "✓" : "1"}</span>
                <span>{t("Choose package")}</span>
              </li>
              <li className="pa-step-sep" aria-hidden />
              <li className="pa-step" aria-current={review ? "step" : undefined}>
                <span className="pa-step-num" aria-hidden>2</span>
                <span>{t("Review access")}</span>
              </li>
            </ol>
          )}
          {!review ? (
            <>
              {githubAvailable && (
                <fieldset disabled={busy !== null} className="pa-source-fieldset">
                  <legend className="pa-legend">{t("Package source")}</legend>
                  <div className="pa-source-grid">
                    <label className={`pa-source-card ${source === "upload" ? "is-selected" : ""}`}>
                      <input
                        className="sr-only"
                        type="radio"
                        name="private-app-source"
                        checked={source === "upload"}
                        onChange={() => { setSource("upload"); setError(null); }}
                      />
                      <span className="pa-source-ic" aria-hidden>
                        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
                          <path d="M12 16V4m0 0-4 4m4-4 4 4M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2" />
                        </svg>
                      </span>
                      <span className="min-w-0">
                        <span className="pa-source-title">{t("Upload a ZIP")}</span>
                        <span className="pa-source-desc">{t("Local Cadence app kit bundle, up to 8 MiB.")}</span>
                      </span>
                    </label>
                    <label className={`pa-source-card ${source === "github" ? "is-selected" : ""}`}>
                      <input
                        className="sr-only"
                        type="radio"
                        name="private-app-source"
                        checked={source === "github"}
                        onChange={() => { setSource("github"); setError(null); }}
                      />
                      <span className="pa-source-ic" aria-hidden>
                        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
                          <path d="M9 19c-4.5 1.4-4.5-2.5-6-3m12 6v-3.8c0-1 .1-1.5-.5-2.1 2.4-.3 5-1.2 5-5.4 0-1.2-.4-2.2-1.1-3 .1-.3.5-1.4-.1-2.9 0 0-.9-.3-3 1.1a10.4 10.4 0 0 0-5.4 0C6.8 4.4 5.9 4.7 5.9 4.7c-.6 1.5-.2 2.6-.1 2.9-.7.8-1.1 1.8-1.1 3 0 4.2 2.6 5.1 5 5.4-.4.4-.6 1-.6 2V22" />
                        </svg>
                      </span>
                      <span className="min-w-0">
                        <span className="pa-source-title">{t("From GitHub")}</span>
                        <span className="pa-source-desc">{t("Tagged public release .zip with SHA-256 checksum.")}</span>
                      </span>
                    </label>
                  </div>
                </fieldset>
              )}
              {source === "upload" ? (
                <div className="space-y-2">
                  <input
                    id={fileInputId}
                    key={epoch.current}
                    className="sr-only"
                    type="file"
                    accept=".zip,application/zip"
                    disabled={busy !== null}
                    onChange={(event) => selectFile(event.currentTarget.files?.[0] ?? null)}
                  />
                  {file ? (
                    <div className="pa-file-pill">
                      <AppGlyph name={file.name} title={file.name} size="sm" />
                      <div className="min-w-0 flex-1">
                        <div className="text-secondary font-medium text-ink-100 truncate">{file.name}</div>
                        <div className="text-micro text-ink-400 num">{Math.max(1, Math.round(file.size / 1024))} KiB · .zip</div>
                      </div>
                      <Button className="btn-sm btn-ghost" disabled={busy !== null} onClick={() => selectFile(null)}>
                        {t("Remove")}
                      </Button>
                    </div>
                  ) : (
                    <label
                      htmlFor={fileInputId}
                      className={`pa-dropzone ${dragging ? "is-drag" : ""}`}
                      onDragOver={(event) => { event.preventDefault(); if (busy === null) setDragging(true); }}
                      onDragLeave={() => setDragging(false)}
                      onDrop={(event) => {
                        event.preventDefault();
                        setDragging(false);
                        if (busy !== null) return;
                        selectFile(event.dataTransfer.files?.[0] ?? null);
                      }}
                    >
                      <span className="pa-drop-ic" aria-hidden>
                        <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
                          <path d="M12 15V3m0 0-4 4m4-4 4 4M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2" />
                        </svg>
                      </span>
                      <span className="pa-drop-title">{t("Drop your .zip package here, or click to browse")}</span>
                      <span className="pa-drop-sub">{t("App package (.zip)")} · {t("Max 8 MiB")}</span>
                    </label>
                  )}
                </div>
              ) : (
                <div className="text-label text-ink-200 space-y-2">
                  <label className="block font-medium" htmlFor={githubInputId}>{t("Public GitHub release ZIP URL")}</label>
                  <input
                    id={githubInputId}
                    aria-describedby={`${githubInputId}-help`}
                    className="field w-full num"
                    type="url"
                    maxLength={512}
                    value={githubUrl}
                    disabled={busy !== null}
                    onChange={(event) => { setGithubUrl(event.currentTarget.value); setError(null); setErrorRequestId(null); }}
                    placeholder="https://github.com/owner/repo/releases/download/tag/app.zip"
                  />
                  <p id={`${githubInputId}-help`} className="text-micro text-ink-400 leading-relaxed">
                    {t("Copy the app ZIP link under Releases. GitHub’s source code ZIP is not an app package.")}
                  </p>
                </div>
              )}
              {error && (
                <div className="space-y-1">
                  <p className="alert fail" role="alert">{error}</p>
                  {errorRequestId && <p className="text-micro text-ink-400 num">Ref: {errorRequestId}</p>}
                </div>
              )}
              {reviewId === undefined && !installation && removedPrivateApps && removedPrivateApps.length > 0 && onRestorePrivate && (
                <details className="pa-tech-details">
                  <summary>{t("Removed private apps ({count})").replace("{count}", () => String(removedPrivateApps.length))}</summary>
                  <div className="mt-3 space-y-2">
                    <p className="text-micro text-ink-400">{t("Removed private apps retain their data for 30 days. Connection grants are not restored.")}</p>
                    <div className="divide-y divide-ink-800 rounded border border-ink-700">
                      {removedPrivateApps.map((app) => {
                        const appTitle = localizedAppTitle(
                          { title: app.title, i18n: parseAppDisplayI18n(app.i18n, { wire: true }), listing: app.listing },
                          locale,
                          t,
                        );
                        return (
                          <div key={app.install_id} className="flex items-center gap-3 p-2.5">
                            <AppGlyph name={app.name} icon={app.icon} title={appTitle} size="sm" />
                            <div className="min-w-0 flex-1">
                              <div className="text-label font-medium text-ink-100 truncate">{appTitle}</div>
                              <div className="text-micro text-ink-500 num">v{app.version}</div>
                            </div>
                            <Button
                              className="btn-sm"
                              disabled={restoreDisabled || busy !== null}
                              onClick={() => onRestorePrivate(app.install_id)}
                            >
                              {t(restoringId === app.install_id ? "Restoring…" : "Restore")}
                            </Button>
                          </div>
                        );
                      })}
                    </div>
                  </div>
                </details>
              )}
            </>
          ) : (
            <>
              <h3 ref={reviewHeading} tabIndex={-1} className="sr-only">{t("Review your private app")}</h3>
              <div className="pa-pkg-head">
                <AppGlyph name={review.name} title={review.title} size="sm" />
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <p className="text-cardtitle font-semibold text-ink-100 break-words">{review.title}</p>
                    <span className="chip num">
                      {installation ? `${installation.version} → ${review.version}` : `v${review.version}`}
                    </span>
                    <span className={`chip ${review.compatible ? "ok" : "fail"}`} role="status">
                      {review.compatible ? t("Compatible") : t("Incompatible")}
                    </span>
                  </div>
                  {review.summary && <p className="text-label text-ink-400 mt-0.5 wrap-anywhere">{review.summary}</p>}
                  {hostedReview && (
                    <div className="mt-1 space-y-0.5 text-micro text-ink-500">
                      <p>{t("Expires")}: {new Date(hostedReview.expiresAt).toLocaleString()}</p>
                      {hostedReview.requestingAgent && (
                        <p>{t("Requested by")}: <code>{hostedReview.requestingAgent}</code></p>
                      )}
                      {hostedReview.authorizedBy && (
                        <p className="text-ink-200">{t("Authorized for agent apply")}</p>
                      )}
                    </div>
                  )}
                </div>
              </div>

              {!review.compatible && (
                <div className="alert fail" role="alert">{t("This package is not compatible with this workspace.")}</div>
              )}

              <PrivateAppReviewPanel
                review={review}
                installation={installation}
                hostedReview={hostedReview}
                provenance={provenance}
                error={error}
                errorRequestId={errorRequestId}
              />
            </>
          )}
        </div>
      )}
    </WorkspaceDialog>
  );
}
