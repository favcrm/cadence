import type { ReactNode } from "react";
import { api, type WriteResp } from "../../lib/api";
import { useTranslate } from "../../lib/localeText";
import type { IssueDetail, Ref } from "../../lib/types";
import Md from "../../ui/Md";
import SafeLink from "../../ui/SafeLink";
import DeliverableCard from "./DeliverableCard";
import { ApprovalWorkbenchSkeleton } from "./IssueSkeleton";
import { formatTicketOwner } from "./ownerFormat";
import { IMAGE_ARTIFACT_RE, formatDeliverableStatus } from "./issueApprovalWorkbenchModel";

export function DeliverableApprovalWorkbench({
  detail,
  loading,
  requestError,
  reqCode,
  delivRefs,
  criteria,
  readOnly,
  onUpdated,
  quietContextDisclosure,
}: {
  detail: IssueDetail;
  loading: boolean;
  requestError: string | null;
  reqCode: string | null;
  delivRefs: Ref[];
  criteria: readonly { text: string; checked: boolean }[];
  readOnly: boolean;
  onUpdated: (resp: WriteResp, verb: string) => void;
  quietContextDisclosure: ReactNode;
}) {
  const t = useTranslate();

  // Non-code deliverable mode (proposal, quotation, marketing campaign, project milestone, design)
  const deliv = detail.deliverable ?? null;
  if (!deliv && loading && !requestError) {
    return (
      <section className="iaw-workbench" aria-label={t("Review & approval workbench")}>
        <ApprovalWorkbenchSkeleton />
      </section>
    );
  }
  const primaryArtifact = deliv?.artifact ?? null;
  const isImageArtifact = Boolean(primaryArtifact && IMAGE_ARTIFACT_RE.test(primaryArtifact));
  const otherArtifacts = (detail.artifacts ?? []).filter((a) => a.name !== primaryArtifact);
  const artifactCount = (primaryArtifact ? 1 : 0) + otherArtifacts.length;
  const criteriaDone = criteria.filter((c) => c.checked).length;

  const delivStage = deliv
    ? deliv.status === "approved"
      ? 2
      : deliv.status === "changes_requested"
        ? 0
        : 1
    : 1;
  const delivSteps = [t("Drafted"), t("Approve"), t("Approved"), t("Done")];

  return (
    <section className="iaw-workbench" aria-label={t("Review & approval workbench")}>
      {requestError && (
        <div className="iaw-notice iaw-notice-warn mb-3" role="status">
          {requestError}
        </div>
      )}
      {deliv ? (
        <div className="iaw-layout">
          <div className="iaw-evidence">
            <section className="iaw-card" aria-label={t("Outcome and impact")}>
              <div className="iaw-card-head">
                <span className="slabel">
                  {t("Deliverable")} · v{deliv.version}
                </span>
                {primaryArtifact && (
                  <SafeLink href={api.artifactUrl(detail.id, primaryArtifact)} className="lnk num text-label shrink-0">
                    {t("Open artifact")} ↗
                  </SafeLink>
                )}
              </div>

              <div className="iaw-impact-strip">
                <div className="iaw-impact-cell">
                  <div className="iaw-impact-k">{t("Version")}</div>
                  <div className="iaw-impact-v num">v{deliv.version}</div>
                </div>
                <div className="iaw-impact-cell">
                  <div className="iaw-impact-k">{t("Status")}</div>
                  <div className="iaw-impact-v">{formatDeliverableStatus(deliv.status, t)}</div>
                </div>
                <div className="iaw-impact-cell">
                  <div className="iaw-impact-k">{t("Submitted by")}</div>
                  <div className="iaw-impact-v">
                    {formatTicketOwner(deliv.submitted_by) ?? deliv.submitted_by}
                  </div>
                </div>
                <div className="iaw-impact-cell">
                  <div className="iaw-impact-k">{t("Attachments")}</div>
                  <div className="iaw-impact-v num">
                    {artifactCount} {t(artifactCount === 1 ? "file" : "files")} · {delivRefs.length} {t(delivRefs.length === 1 ? "link" : "links")}
                  </div>
                </div>
              </div>
            </section>

            <section className="iaw-card" aria-label={t("Deliverable preview")}>
              <div className="iaw-sections">
                <div className="iaw-block">
                  <div className="iaw-block-label">{t("Deliverable summary")}</div>
                  <div className="iaw-md">
                    <Md text={deliv.summary} />
                  </div>
                </div>

                {primaryArtifact && isImageArtifact && (
                  <div className="iaw-block">
                    <div className="iaw-block-label">{t("Preview")}</div>
                    <img
                      src={api.artifactUrl(detail.id, primaryArtifact)}
                      alt={primaryArtifact}
                      className="iaw-artifact-img"
                    />
                  </div>
                )}

                {(primaryArtifact || otherArtifacts.length > 0) && (
                  <div className="iaw-block">
                    <div className="iaw-block-label">{t("Attached artifacts")}</div>
                    <ul className="iaw-file-list m-0 p-0">
                      {primaryArtifact && (
                        <li className="iaw-file-row">
                          <span className="iaw-file-status num">v{deliv.version}</span>
                          <SafeLink href={api.artifactUrl(detail.id, primaryArtifact)} className="lnk num iaw-file-path">
                            {primaryArtifact}
                          </SafeLink>
                        </li>
                      )}
                      {otherArtifacts.map((a) => (
                        <li key={a.name} className="iaw-file-row">
                          <span className="iaw-file-status num">{Math.max(1, Math.round(a.size / 1024))}k</span>
                          <SafeLink href={api.artifactUrl(detail.id, a.name)} className="lnk num iaw-file-path">
                            {a.name}
                          </SafeLink>
                        </li>
                      ))}
                    </ul>
                  </div>
                )}

                {delivRefs.length > 0 && (
                  <div className="iaw-block">
                    <div className="iaw-block-label">{t("Linked previews & notes")}</div>
                    <ul className="iaw-file-list m-0 p-0">
                      {delivRefs.map((ref, idx) => (
                        <li key={`deliv-ref-${idx}`} className="iaw-file-row">
                          <span className="iaw-file-status num">{ref.kind}</span>
                          {ref.url ? (
                            <SafeLink href={ref.url} className="lnk iaw-file-path">
                              {ref.label ?? ref.url} ↗
                            </SafeLink>
                          ) : (
                            <span className="iaw-file-path num">{ref.label ?? ref.path}</span>
                          )}
                        </li>
                      ))}
                    </ul>
                  </div>
                )}
              </div>
            </section>

            {criteria.length > 0 && (
              <section className="iaw-card" aria-label={t("Acceptance criteria")}>
                <div className="iaw-card-head">
                  <h2 className="text-cardtitle font-semibold text-ink-100 m-0">
                    {t("Acceptance criteria")}
                  </h2>
                  <span className="iaw-pill iaw-pill-ok num">
                    {criteriaDone} / {criteria.length}
                  </span>
                </div>
                <ul className="iaw-file-list m-0 p-0">
                  {criteria.map((item, idx) => (
                    <li key={`crit-${idx}`} className="iaw-file-row">
                      <span className={`iaw-file-status num ${item.checked ? "text-ok" : "text-ink-400"}`}>
                        {item.checked ? "✓" : "○"}
                      </span>
                      <span className="iaw-file-path">{item.text}</span>
                    </li>
                  ))}
                </ul>
              </section>
            )}
          </div>

          <div className="iaw-rail">
            <section className="iaw-decision" aria-label={t("Owner decision")}>
              <div className="iaw-pane-head">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="slabel">{t("Owner decision")}</span>
                  <span
                    className={`iaw-pill ${deliv.status === "approved" ? "iaw-pill-ok" : deliv.status === "changes_requested" ? "iaw-pill-warn" : "iaw-pill-accent"}`}
                  >
                    {formatDeliverableStatus(deliv.status, t)}
                  </span>
                </div>
                {reqCode && <span className="pill bg-ink-800 text-accent num">{reqCode}</span>}
              </div>

              <ol className="rv-gate-stepper mb-3" aria-label={t("Deliverable progress")}>
                {delivSteps.map((label, idx) => {
                  const done = idx < delivStage;
                  const current = idx === delivStage;
                  const stepState = done ? "done" : current ? "current" : "pending";
                  return (
                    <li
                      key={label}
                      className="rv-gate-step"
                      data-stage-state={stepState}
                      aria-current={current ? "step" : undefined}
                    >
                      <span className="rv-gate-step-dot" aria-hidden="true">
                        {done ? "✓" : idx + 1}
                      </span>
                      <span className="rv-gate-step-label">{label}</span>
                    </li>
                  );
                })}
              </ol>

              <DeliverableCard
                issue={detail}
                readOnly={readOnly}
                embedded
                onUpdated={(resp) => onUpdated(resp, `${detail.id} deliverable`)}
              />
            </section>

            {quietContextDisclosure}
          </div>
        </div>
      ) : quietContextDisclosure ? (
        quietContextDisclosure
      ) : null}
    </section>
  );
}
