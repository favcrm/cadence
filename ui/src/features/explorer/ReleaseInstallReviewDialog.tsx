import type { RefObject } from "react";
import Link from "../../ui/Link";
import Button from "../../ui/Button";
import type { UpgradeProposal } from "../workspace-apps/workspaceApps";
import type { InstallRef, PublicApp, PublicRelease } from "./publicDirectory";
import type { Flow, PanelNote } from "./releasePanelModel";
import { AccessReview, CompatibilityLines } from "./ReleasePanelReview";
import PostInstallSpecialistCard from "./PostInstallSpecialistCard";

export type ReviewAction = "install" | "reinstall" | "replace_private" | "update";

export interface AppliedSuccess {
  installId: string;
  version: string;
  action: ReviewAction;
  pairedAlias?: string | null;
}

export interface ReleaseInstallReviewDialogProps {
  dialogRef: RefObject<HTMLDialogElement | null>;
  headingRef: RefObject<HTMLHeadingElement | null>;
  outcomeNoteRef: RefObject<HTMLParagraphElement | null>;
  app: PublicApp;
  displayTitle: string;
  release: PublicRelease | null;
  install: InstallRef | null;
  openHref: string | null;
  operator: boolean;
  reviewAction: ReviewAction;
  appliedSuccess: AppliedSuccess | null;
  checking: boolean;
  applying: boolean;
  checkable: boolean;
  offered: boolean;
  proposalMatches: boolean;
  flow: Flow;
  note: PanelNote | null;
  onCancel: () => void;
  onRetryCheck: () => void;
  onApply: () => void;
  onPaired: (alias: string, version: string) => void;
  t: (s: string) => string;
}

export function ReleaseInstallReviewDialog({
  dialogRef,
  headingRef,
  outcomeNoteRef,
  app,
  displayTitle,
  release,
  install,
  openHref,
  operator,
  reviewAction,
  appliedSuccess,
  checking,
  applying,
  checkable,
  offered,
  proposalMatches,
  flow,
  note,
  onCancel,
  onRetryCheck,
  onApply,
  onPaired,
  t,
}: ReleaseInstallReviewDialogProps) {
  return (
    <dialog
      ref={dialogRef}
      className="pub-review pub-install-review-dialog"
      aria-labelledby="pub-install-review-title"
      aria-live="polite"
      onCancel={(event) => {
        event.preventDefault();
        onCancel();
      }}
      data-version={appliedSuccess?.version ?? release?.version}
      data-digest={release?.digest}
    >
      {appliedSuccess ? (
        <div className="pub-dialog-success">
          <div className="pub-dialog-head">
            <span className="pub-dialog-badge pub-dialog-badge-ok">{t("Ready")}</span>
            <h2 id="pub-install-review-title" ref={headingRef} tabIndex={-1}>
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
              ? t(
                  "Default AI set to @{alias}. Connections and execution keep their own approval checks.",
                ).replace("{alias}", () => appliedSuccess.pairedAlias!)
              : t("Connections and execution keep their own approval checks.")}
          </p>
          {appliedSuccess.action === "install" && (
            <PostInstallSpecialistCard
              installId={appliedSuccess.installId}
              appKeys={[app.app, app.id]}
              appTitle={displayTitle}
              operator={operator}
              onPaired={(alias) => onPaired(alias, appliedSuccess.version)}
            />
          )}
          <div className="pub-actions">
            <Button onClick={onCancel}>{t("Close")}</Button>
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
              <h2 id="pub-install-review-title" ref={headingRef} tabIndex={-1}>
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
                ref={outcomeNoteRef}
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
              </>
            )}
            <div className="pub-actions">
              <Button onClick={onCancel} disabled={applying}>
                {t("Cancel")}
              </Button>
              {!checking && !proposalMatches && (
                <Button onClick={onRetryCheck} disabled={!checkable}>
                  {t("Retry")}
                </Button>
              )}
              {offered && (
                <Button
                  variant="primary"
                  disabled={applying}
                  onClick={onApply}
                >
                  {applying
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
  );
}
