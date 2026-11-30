import { useTranslate } from "../../lib/locale";
import { resources } from "../../lib/resources";
import { useQuery } from "../../lib/useResource";
import { TurnCard, type CardDensity, type CardStatus } from "../../ui/TurnCard";
import {
  cardAccessState,
  issueViewId,
  isIssueBlocked,
  resolveIssueAccess,
  type CardAccessPlace,
  type CardAccessState,
} from "../canvas/boardView";
import { openIssueView, openProjectView, useCanvas } from "../canvas/canvasStore";
import { PRIORITY_CHIP, STATUS_CHIP } from "../issues/chips";
import { prRef } from "../issues/model";
import { formatTicketOwner } from "../issues/ownerFormat";
import { parseIssueRef, plainText, type IssueCardModel } from "./chatCards";
import type { ThreadEntry } from "./thread";

export type IssuePlace = CardAccessPlace;
export type IssueCardState = CardAccessState;
export const issueCardState = cardAccessState;

/**
 * CAD-2913: Host `issue_ref` card in chat. Reference-only & navigation-only:
 * reads live `resources.issue(id)` under the viewer's own session and opens the
 * Issue inside the Cadence Canvas (or inspects it inside its Project Canvas).
 */
export function IssueCard({
  entry,
  density = "full",
}: {
  entry: ThreadEntry;
  density?: CardDensity;
}) {
  const model = parseIssueRef(entry);
  if (!model) {
    return (
      <p className="text-micro text-ink-500 break-words chatcard-line" data-kind="issue_ref">
        · {plainText(entry.text, 500)}
      </p>
    );
  }
  return <IssueCardLoaded model={model} density={density} />;
}

function IssueCardLoaded({
  model,
  density,
}: {
  model: IssueCardModel;
  density: CardDensity;
}) {
  const t = useTranslate();
  const canvas = useCanvas();

  const issueState = useQuery(resources.issue(model.issue));

  const { detail, access } = resolveIssueAccess(model.issue, issueState);

  const tabId = issueViewId(model.issue);
  const place: IssuePlace = canvas.open && canvas.active === tabId ? "showing" : "closed";
  const state = issueCardState(access, place);

  const resolvedTitle = detail?.title?.trim() || model.title;
  const resolvedProject = detail?.project || model.project;

  const status: CardStatus | undefined =
    state === "showing"
      ? { text: t("In canvas"), tone: "ok" }
      : state === "denied"
        ? { text: t("No access"), tone: "warn" }
        : state === "missing"
          ? { text: t("Not found"), tone: "muted" }
          : undefined;

  const restricted = state === "denied" || state === "missing";
  const blocked = detail ? isIssueBlocked(detail) : false;
  const pr = detail ? prRef(detail.refs ?? []) : null;
  const ci = detail?.checks && detail.checks.total > 0 ? detail.checks : null;

  return (
    <TurnCard
      kind="issue"
      className="card chatcard issuecard"
      bodyClassName="chatcard-body"
      density={density}
      data-kind="issue_ref"
      data-issue={model.issue}
      data-card-state={state}
      label={t("Issue card")}
      icon={
        <span className="issuecard-badge num" aria-hidden>
          #
        </span>
      }
      kindLabel={
        <span className="num">
          {t("Issue")} · {model.issue}
        </span>
      }
      subject={
        <span className="issuecard-title" title={resolvedTitle}>
          {resolvedTitle}
        </span>
      }
      status={status}
      footer={
        restricted || state === "showing" ? null : (
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              className="btn btn-ghost"
              data-issue-inspect-project
              onClick={() =>
                openProjectView({
                  project: resolvedProject,
                  section: "issues",
                  issueId: model.issue,
                })
              }
            >
              {t("Inspect in project")}
            </button>
            <button
              type="button"
              className="btn btn-primary"
              data-issue-open
              onClick={() =>
                openIssueView({
                  issue: model.issue,
                  project: resolvedProject,
                  title: resolvedTitle,
                  ...(model.tab ? { tab: model.tab } : {}),
                  ...(model.trayArtifactId ? { trayArtifactId: model.trayArtifactId } : {}),
                })
              }
            >
              {t("Open in canvas")}
            </button>
          </div>
        )
      }
    >
      {restricted ? (
        <p className="text-label text-ink-400 m-0" data-issue-restricted>
          {state === "denied"
            ? t("You do not have permission to view this issue.")
            : t("This issue could not be found.")}
        </p>
      ) : (
        <div className="issuecard-meta">
          {detail ? (
            <div className="flex flex-wrap items-center gap-1.5">
              <span className={`chip num ${PRIORITY_CHIP[detail.priority] ?? "bg-ink-800 text-ink-300"}`}>
                {detail.priority}
              </span>
              <span className={`chip ${STATUS_CHIP[detail.status] ?? "bg-ink-800 text-ink-300"}`}>
                {t(detail.status)}
              </span>
              {blocked ? (
                <span className="chip bg-fail/15 text-fail">{t("Blocked")}</span>
              ) : null}
              <span className="num text-micro text-ink-400">{resolvedProject}</span>
              {detail.owner ? (
                <span className="text-micro text-ink-400">· {formatTicketOwner(detail.owner) ?? detail.owner}</span>
              ) : null}
              {detail.due_date ? (
                <span className="num text-micro text-ink-300">· {t("Due")} {detail.due_date}</span>
              ) : null}
              {detail.deliverable ? (
                <span className="text-micro text-accent font-medium">
                  · {detail.deliverable.status === "approved" ? `${t("Approved")} v${detail.deliverable.version}` : `${t("Deliverable")} v${detail.deliverable.version}`}
                </span>
              ) : null}
              {detail.custom_fields &&
                Object.entries(detail.custom_fields)
                  .slice(0, 3)
                  .map(([key, value]) => (
                    <span key={key} className="text-micro text-ink-400" data-custom-field={key}>
                      · {key}: {value}
                    </span>
                  ))}
              {pr ? <span className="num text-micro text-ink-300">· {pr.label}</span> : null}
              {ci ? (
                <span className="num text-micro text-ink-300">
                  · {pr ? "CI" : t("Checks")} {ci.done}/{ci.total}
                </span>
              ) : null}
            </div>
          ) : (
            <p className="text-micro text-ink-400 m-0 num">{resolvedProject}</p>
          )}
        </div>
      )}
    </TurnCard>
  );
}
