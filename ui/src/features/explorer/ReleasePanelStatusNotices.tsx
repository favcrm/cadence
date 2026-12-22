import type { RefObject } from "react";
import Link from "../../ui/Link";
import Button from "../../ui/Button";
import type {
  InstallRef,
  PublicApp,
  PublicRelease,
  PublicVersions,
} from "./publicDirectory";
import { compareVersions, type PanelNote } from "./releasePanelModel";

export type ReleaseMode =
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
  | "install";

export interface ReleasePanelStatusNoticesProps {
  appId: string;
  displayTitle: string;
  release: PublicRelease | null;
  selected: string | null;
  versions: PublicVersions | null;
  versionsError: string | null;
  onRetryVersions: () => void;
  install: InstallRef | null;
  installsReady: boolean;
  installsError: string | null;
  onRetryInstalls: () => void;
  chooser: InstallRef[] | null;
  installParamMissing: boolean;
  removed: boolean;
  mode: ReleaseMode;
  operator: boolean;
  signedIn: boolean;
  isLocked: boolean;
  applying: boolean;
  note: PanelNote | null;
  showReviewDialog: boolean;
  outcomeNoteRef: RefObject<HTMLParagraphElement | null>;
  t: (s: string) => string;
}

export function ReleasePanelStatusNotices({
  appId,
  displayTitle,
  release,
  selected,
  versions,
  versionsError,
  onRetryVersions,
  install,
  installsReady,
  installsError,
  onRetryInstalls,
  chooser,
  installParamMissing,
  removed,
  mode,
  operator,
  signedIn,
  isLocked,
  applying,
  note,
  showReviewDialog,
  outcomeNoteRef,
  t,
}: ReleasePanelStatusNoticesProps) {
  return (
    <>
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
                  href={`/apps/catalog/${encodeURIComponent(appId)}?${new URLSearchParams({ installation: row.install_id, ...(selected ? { version: selected } : {}) })}`}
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
          ref={outcomeNoteRef}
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
    </>
  );
}

export interface ReleaseVersionPickerProps {
  app: PublicApp;
  versions: PublicVersions;
  recommended: string | null;
  install: InstallRef | null;
  removed: boolean;
  selected: string | null;
  disabled: boolean;
  onSelectVersion: (version: string) => void;
  t: (s: string) => string;
}

export function ReleaseVersionPicker({
  app,
  versions,
  recommended,
  install,
  removed,
  selected,
  disabled,
  onSelectVersion,
  t,
}: ReleaseVersionPickerProps) {
  return (
    <details className="pub-versions">
      <summary>{t("Other versions")}</summary>
      <fieldset className="pub-version-list" disabled={disabled}>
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
  );
}
