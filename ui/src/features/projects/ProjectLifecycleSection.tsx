import { useId } from "react";
import { api } from "../../lib/api";
import type { ResourceState } from "../../lib/cacheCore";
import { useLocale } from "../../lib/locale";
import type { IssueCard, ProjectLifecycle } from "../../lib/types";
import { ResourceGate, StaleChip } from "../../ui/ResourceStatus";

export type LifecycleState =
  | { kind: "loading" }
  | { kind: "unsupported" }
  | { kind: "error"; message: string }
  | { kind: "ready"; data: ProjectLifecycle };

export function ProjectLifecycleSection({
  project,
  lifecycle,
  lifecycleLocked,
  lifecycleReadOnlyReason,
  openIssuesCount,
  work,
  workUnavailable,
  onRetryWork,
  confirmOpen,
  confirmInput,
  lifecycleBusy,
  lifecycleError,
  onRetry,
  onConfirmOpenChange,
  onConfirmInputChange,
  onLifecycleBusyChange,
  onLifecycleErrorChange,
  onLifecycleReady,
  onLifecycleChange,
  onToast,
}: {
  project: string;
  lifecycle: LifecycleState;
  lifecycleLocked: boolean;
  lifecycleReadOnlyReason: string | null;
  openIssuesCount?: number;
  work: ResourceState<IssueCard[]> | null;
  workUnavailable: boolean;
  onRetryWork: () => void;
  confirmOpen: boolean;
  confirmInput: string;
  lifecycleBusy: boolean;
  lifecycleError: string | null;
  onRetry: () => void;
  onConfirmOpenChange: (open: boolean) => void;
  onConfirmInputChange: (value: string) => void;
  onLifecycleBusyChange: (busy: boolean) => void;
  onLifecycleErrorChange: (message: string | null) => void;
  onLifecycleReady: (next: ProjectLifecycle) => void;
  onLifecycleChange?: (lifecycle: ProjectLifecycle) => void;
  onToast: (text: string) => void;
}) {
  const { t, formatNumber } = useLocale();
  const confirmId = useId();

  if (lifecycle.kind === "error") {
    return (
      <section className="project-summary-card mt-4 max-w-2xl" aria-label={t("Project lifecycle")}>
        <div className="slabel">{t("Project lifecycle")}</div>
        <p className="mt-2 text-label text-fail" role="alert">{lifecycle.message}</p>
        <button
          type="button"
          className="btn btn-sm mt-3"
          onClick={onRetry}
        >
          {t("Retry")}
        </button>
      </section>
    );
  }

  if (lifecycle.kind !== "ready") {
    return null;
  }

  return (
    <section className="project-summary-card mt-4 max-w-2xl" aria-label={t("Project lifecycle")}>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="slabel">{t("Project lifecycle")}</div>
        <span className="num text-micro text-ink-500">
          {lifecycle.data.archived ? t("Archived") : t("Active")}
        </span>
      </div>

      {lifecycle.data.archived ? (
        <>
          <p className="mt-2 text-secondary text-ink-300">
            {t(
              "This project is archived and hidden from active boards, sidebars, and search. Its issues remain readable via direct link.",
            )}
          </p>
          {lifecycle.data.archived_at && (
            <p className="mt-2 text-label text-ink-400">
              {t("Archived at")} {lifecycle.data.archived_at}
              {lifecycle.data.archived_by ? ` · ${lifecycle.data.archived_by}` : ""}
            </p>
          )}
          <p className="mt-2 text-label text-ink-500">
            {t(
              "Restoring returns the project to active listings and re-enables writes. Prior runs are not restarted.",
            )}
          </p>
          {lifecycleReadOnlyReason && (
            <p className="mt-3 text-label text-ink-400">{lifecycleReadOnlyReason}</p>
          )}
          {lifecycleError && (
            <div className="mt-3 rounded border border-fail/30 bg-fail/5 p-3 text-secondary text-fail" role="alert">
              <div>
                {t("This project could not be archived right now. Finish any active work or check your permissions, then try again.")}
              </div>
              <details className="mt-1.5 text-micro text-ink-400">
                <summary className="cursor-pointer select-none">{t("Technical details")}</summary>
                <pre className="mt-1 whitespace-pre-wrap break-all font-mono">{lifecycleError}</pre>
              </details>
            </div>
          )}
          {!lifecycleLocked && (
            <div className="mt-4">
              <button
                type="button"
                className="btn btn-primary"
                disabled={lifecycleBusy}
                onClick={() => {
                  onLifecycleBusyChange(true);
                  onLifecycleErrorChange(null);
                  api
                    .restoreProject(project, {
                      confirmation: project,
                      expected_revision: lifecycle.data.revision,
                    })
                    .then((next) => {
                      onLifecycleReady(next);
                      onLifecycleChange?.(next);
                      onToast(`${project} ${t("restored")}`);
                    })
                    .catch((e: unknown) => {
                      onLifecycleErrorChange(
                        e instanceof Error ? e.message : "Could not restore project",
                      );
                    })
                    .finally(() => onLifecycleBusyChange(false));
                }}
              >
                {lifecycleBusy ? t("Restoring…") : t("Restore project")}
              </button>
            </div>
          )}
        </>
      ) : (
        <>
          <p className="mt-2 text-secondary text-ink-300">
            {t(
              "Archive this project to hide it from active views and freeze writes while keeping existing issues readable.",
            )}
          </p>
          {work && (
            <ResourceGate state={work} loading="Reading project work…" failed="Project work could not be loaded" onRetry={onRetryWork} />
          )}
          {work?.status === "stale" && (
            <div role="status">
              <StaleChip state={work} />
              <button type="button" className="lnk ml-2" onClick={onRetryWork}>{t("retry")}</button>
            </div>
          )}
          {openIssuesCount !== undefined && openIssuesCount > 0 && (
            <p className="mt-3 text-label text-warn" role="status">
              {formatNumber(openIssuesCount)} {t("open issues remain in this project. Idle open issues will stay read-only while archived.")}
            </p>
          )}
          {lifecycle.data.blockers.length > 0 && (
            <div className="mt-3 rounded border border-amber-500/30 bg-amber-500/5 p-3 text-label text-warn">
              <div className="font-medium">{t("Active work must settle before archiving:")}</div>
              <ul className="mt-1 list-disc pl-5">
                {lifecycle.data.blockers.map((item) => (
                  <li key={item} className="num break-all">{item}</li>
                ))}
              </ul>
            </div>
          )}
          {lifecycleReadOnlyReason && (
            <p className="mt-3 text-label text-ink-400">{lifecycleReadOnlyReason}</p>
          )}
          {lifecycleError && (
            <div className="mt-3 rounded border border-fail/30 bg-fail/5 p-3 text-secondary text-fail" role="alert">
              <div>
                {t("This project could not be archived right now. Finish any active work or check your permissions, then try again.")}
              </div>
              <details className="mt-1.5 text-micro text-ink-400">
                <summary className="cursor-pointer select-none">{t("Technical details")}</summary>
                <pre className="mt-1 whitespace-pre-wrap break-all font-mono">{lifecycleError}</pre>
              </details>
            </div>
          )}
          {!lifecycleLocked && !confirmOpen && (
            <div className="mt-4">
              <button
                type="button"
                className="btn"
                disabled={lifecycleBusy || workUnavailable || lifecycle.data.blockers.length > 0}
                onClick={() => {
                  onConfirmOpenChange(true);
                  onConfirmInputChange("");
                  onLifecycleErrorChange(null);
                }}
              >
                {t("Archive project")}
              </button>
            </div>
          )}
          {!lifecycleLocked && confirmOpen && (
            <div className="mt-4 rounded border border-ink-700 bg-ink-900 p-3">
              <label htmlFor={confirmId} className="block text-label text-ink-200">
                {t("Type the exact project key to confirm")}:{" "}
                <code className="num text-ink-100">{project}</code>
              </label>
              <input
                id={confirmId}
                type="text"
                className="input mt-2 w-full max-w-xs"
                value={confirmInput}
                onChange={(e) => onConfirmInputChange(e.target.value)}
                placeholder={project}
                autoComplete="off"
                disabled={lifecycleBusy}
              />
              <div className="mt-3 flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={
                    lifecycleBusy ||
                    workUnavailable ||
                    confirmInput.trim() !== project ||
                    lifecycle.data.blockers.length > 0
                  }
                  onClick={() => {
                    onLifecycleBusyChange(true);
                    onLifecycleErrorChange(null);
                    api
                      .archiveProject(project, {
                        confirmation: confirmInput.trim(),
                        expected_revision: lifecycle.data.revision,
                      })
                      .then((next) => {
                        onLifecycleReady(next);
                        onConfirmOpenChange(false);
                        onConfirmInputChange("");
                        onLifecycleChange?.(next);
                        onToast(`${project} ${t("archived")}`);
                      })
                      .catch((e: unknown) => {
                        onLifecycleErrorChange(
                          e instanceof Error ? e.message : "Could not archive project",
                        );
                      })
                      .finally(() => onLifecycleBusyChange(false));
                  }}
                >
                  {lifecycleBusy ? t("Archiving…") : t("Confirm archive")}
                </button>
                <button
                  type="button"
                  className="btn btn-ghost"
                  disabled={lifecycleBusy}
                  onClick={() => {
                    onConfirmOpenChange(false);
                    onConfirmInputChange("");
                    onLifecycleErrorChange(null);
                  }}
                >
                  {t("Cancel")}
                </button>
              </div>
            </div>
          )}
        </>
      )}
    </section>
  );
}
