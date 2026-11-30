import { useEffect, useId, useMemo, useRef, useState } from "react";
import { fmtBytes, fmtTime } from "../../lib/fmt";
import { useLocale } from "../../lib/locale";
import { resources } from "../../lib/resources";
import { useQuery } from "../../lib/useResource";
import { IconClose } from "../../ui/icons";
import Link from "../../ui/Link";
import Md from "../../ui/Md";
import {
  composerDraftState,
  prepareComposerIssueFollowup,
  requestComposerFocus,
  setComposerRefs,
  type ComposerDraft,
} from "../app-shell/chat/composerStore";
import type { IssueRefTab } from "../home/chatCards";
import { PRIORITY_CHIP, STATUS_CHIP } from "../issues/chips";
import { Evidence } from "../issues/Evidence";
import { acceptanceItems, issuePath, prRef, timelineRows } from "../issues/model";
import { KIND_LABEL } from "./ArtifactCard";
import {
  detectTrayArtifactKind,
  extractIssueArtifactLinks,
  isIssueBlocked,
  normalizeIssueCanvasTab,
  resolveIssueAccess,
  resolveTrayArtifactLabel,
  type IssueArtifactLink,
  type IssueCanvasTab,
  type IssueViewRef,
} from "./boardView";
import {
  ensureArtifactTab,
  openArtifact,
  openProjectView,
  setIssueViewTab,
} from "./canvasStore";

const IMG_EXT = /\.(png|jpe?g|gif|webp)$/i;

export interface EmbeddedProjectContext {
  projectTitle: string;
  onBack: () => void;
  onSelectIssue?: (issueId: string) => void;
  queue?: {
    index: number;
    total: number;
    prevId: string | null;
    nextId: string | null;
  };
}

export default function IssueViewBody({
  tabId,
  view,
  composerKey,
  sheet,
  expanded,
  canExpand,
  onExpand,
  onClose,
  onPaneClose,
  embedded,
}: {
  tabId?: string;
  view: IssueViewRef;
  composerKey: string | null;
  sheet: boolean;
  expanded: boolean;
  canExpand: boolean;
  onExpand: () => void;
  onClose: () => void;
  onPaneClose?: () => void;
  embedded?: EmbeddedProjectContext;
}) {
  const { t, formatRelativeTime } = useLocale();
  const issueResource = resources.issue(view.issue);
  const issueState = useQuery(issueResource);
  const { detail, access, restricted } = resolveIssueAccess(view.issue, issueState);

  const [sourceChoice, setSourceChoice] = useState<{ issue: string; key: string; draft: ComposerDraft } | null>(null);
  const [sourceChoiceExpired, setSourceChoiceExpired] = useState(false);
  const choice = sourceChoice?.issue === view.issue && sourceChoice.key === composerKey ? sourceChoice : null;
  const choiceLabel = useId();
  const keepDraft = useRef<HTMLButtonElement>(null);
  const askButton = useRef<HTMLButtonElement>(null);
  const canCiteIssue = (state: typeof issueState) =>
    state.status === "ok" && !state.inFlight && !state.discarded && state.data?.id === view.issue;
  const canCite = canCiteIssue(issueState);
  useEffect(() => {
    if (choice) keepDraft.current?.focus();
  }, [choice]);
  // Embedded mode keeps tab state local so it does not mutate standalone issue tabs.
  const [localTab, setLocalTab] = useState<IssueRefTab>(view.tab);

  const rawTab = embedded ? localTab : view.tab;
  const activeTab: IssueCanvasTab = normalizeIssueCanvasTab(rawTab);

  const setCanvasTab = (next: IssueCanvasTab) => {
    const wireTab: IssueRefTab = next === "activity" ? "activity" : "overview";
    if (embedded) setLocalTab(wireTab);
    else if (tabId) setIssueViewTab(tabId, wireTab);
  };

  const title = detail?.title?.trim() || view.title;
  const projectKey = detail?.project || view.project;
  const blocked = detail ? isIssueBlocked(detail) : false;
  const pr = detail ? prRef(detail.refs ?? []) : null;
  const items = useMemo(() => acceptanceItems(detail?.body ?? ""), [detail?.body]);
  const linkedArtifacts = useMemo(
    () => extractIssueArtifactLinks(detail, view.trayArtifactId),
    [detail, view.trayArtifactId],
  );
  const linkedRawNames = useMemo(
    () => new Set(linkedArtifacts.map((item) => item.rawName).filter((n): n is string => Boolean(n))),
    [linkedArtifacts],
  );

  const ensuredRef = useRef<Set<string>>(new Set());
  useEffect(() => {
    if (embedded || !view.trayArtifactId || restricted || access === "checking") return;
    const artId = view.trayArtifactId;
    const key = `${view.issue}::${artId}`;
    if (ensuredRef.current.has(key)) return;
    ensuredRef.current.add(key);
    const label = resolveTrayArtifactLabel(detail, artId);
    ensureArtifactTab({
      id: artId,
      version: 1,
      kind: detectTrayArtifactKind("", label),
      title: label,
      sourceIssue: { issue: view.issue, project: projectKey, title },
    });
  }, [access, detail, embedded, projectKey, restricted, title, view.issue, view.trayArtifactId]);

  const openLinkedArtifact = (item: IssueArtifactLink) => {
    openArtifact({
      id: item.id,
      version: 1,
      kind: item.kind,
      title: item.label,
      ...(item.size !== undefined ? { bytes: item.size } : {}),
      sourceIssue: { issue: view.issue, project: projectKey, title },
    });
  };

  const returnToComposer = (key: string) => {
    if (sheet) onClose();
    requestComposerFocus(key);
  };

  const askAboutIssue = () => {
    if (!composerKey || !canCiteIssue(issueResource.get())) return;
    setSourceChoiceExpired(false);
    const question = t("What needs to happen next on {issue}?").replace("{issue}", view.issue);
    const draft = prepareComposerIssueFollowup(composerKey, view.issue, question);
    if (draft) setSourceChoice({ issue: view.issue, key: composerKey, draft });
    else returnToComposer(composerKey);
  };

  const finishSourceChoice = (accept: boolean) => {
    if (!choice) return;
    setSourceChoice(null);
    if (accept) {
      if (!canCiteIssue(issueResource.get()) || composerDraftState(choice.key) !== choice.draft) {
        setSourceChoiceExpired(true);
        askButton.current?.focus();
        return;
      }
      const refs = choice.draft.refs.filter((ref) => ref.kind !== "issue");
      setComposerRefs(choice.key, [...refs, { kind: "issue", id: choice.issue }]);
    }
    returnToComposer(choice.key);
  };

  const drillSheetBar = embedded ? (
    <div className="cv-sheet-crumb-bar" data-issue-drill-bar>
      <button
        type="button"
        className="btn btn-ghost cv-sheet-back"
        onClick={embedded.onBack}
        data-sheet-back
      >
        ← {embedded.projectTitle}
      </button>
      <div className="cv-doc-actions">
        {embedded.queue && embedded.queue.total > 0 ? (
          <div className="cv-queue-stepper" data-queue-stepper role="group" aria-label={t("Issue queue")}>
            <button
              type="button"
              className="cv-iconbtn"
              disabled={!embedded.queue.prevId}
              aria-label={t("Previous issue")}
              onClick={() => embedded.queue?.prevId && embedded.onSelectIssue?.(embedded.queue.prevId)}
              data-queue-prev
            >
              ‹
            </button>
            <span className="num text-micro text-ink-300" data-queue-pos>
              {embedded.queue.index} / {embedded.queue.total}
            </span>
            <button
              type="button"
              className="cv-iconbtn"
              disabled={!embedded.queue.nextId}
              aria-label={t("Next issue")}
              onClick={() => embedded.queue?.nextId && embedded.onSelectIssue?.(embedded.queue.nextId)}
              data-queue-next
            >
              ›
            </button>
          </div>
        ) : null}
        <button
          type="button"
          className="cv-iconbtn"
          onClick={embedded.onBack}
          aria-label={t("Back to project")}
        >
          <IconClose size={12} />
        </button>
      </div>
    </div>
  ) : null;

  const docControls = (
    <div className="cv-doc-actions">
      {!restricted ? (
        <button
          type="button"
          className="btn btn-ghost"
          ref={askButton}
          disabled={!composerKey || !canCite}
          onClick={askAboutIssue}
          data-issue-ask
        >
          {t("Ask about this")}
        </button>
      ) : null}
      {!restricted && projectKey ? (
        <Link className="btn btn-ghost" href={issuePath(projectKey, view.issue)}>
          {t("Open issue")} ↗
        </Link>
      ) : null}
      {!embedded && !sheet ? (
        <button
          type="button"
          className="cv-iconbtn"
          onClick={onExpand}
          disabled={!canExpand}
          aria-pressed={expanded}
          aria-label={t(expanded ? "Collapse canvas" : "Expand canvas")}
        >
          <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
            {expanded ? <path d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5" /> : <path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5" />}
          </svg>
        </button>
      ) : null}
      {!embedded ? (
        <button
          type="button"
          className="cv-iconbtn cv-board-close"
          onClick={onPaneClose ?? onClose}
          aria-label={t(onPaneClose ? "Close pane" : "Close canvas")}
        >
          <IconClose size={12} />
        </button>
      ) : null}
    </div>
  );

  if (restricted) {
    return (
      <div className="cv-board-wrap" data-issue-view={view.issue} data-access-state={restricted}>
        {drillSheetBar}
        <div className="cv-board-scroll cv-doc-scroll">
          <div className="cv-doc-crumb-row" data-issue-canvas-head>
            <div className="cv-doc-crumb">
              {!embedded && sheet ? (
                <button
                  type="button"
                  className="cv-iconbtn cv-back"
                  onClick={onClose}
                  aria-label={t("Back to chat")}
                >
                  <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
                    <path d="m15 18-6-6 6-6" />
                  </svg>
                </button>
              ) : null}
              <span className="num">{view.issue}</span>
            </div>
            {docControls}
          </div>
          <div className="cv-board-empty" role="status">
            <strong>{restricted === "denied" ? t("No access") : t("Not found")}</strong>
            <p className="text-label text-ink-400 m-0">
              {restricted === "denied"
                ? t("You do not have permission to view this issue.")
                : t("This issue could not be found.")}
            </p>
          </div>
        </div>
      </div>
    );
  }

  const artifacts = detail?.artifacts ?? [];
  const approvalHeads = detail?.approvals?.heads ?? [];
  const activityRows = detail ? timelineRows(detail, []) : [];

  const issuePrimaryContent = (
    <div className="cv-board-scroll cv-doc-scroll">
      <div className="cv-doc-crumb-row" data-issue-canvas-head>
        <div className="cv-doc-crumb">
          {!embedded && sheet ? (
            <button
              type="button"
              className="cv-iconbtn cv-back"
              onClick={onClose}
              aria-label={t("Back to chat")}
            >
              <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
                <path d="m15 18-6-6 6-6" />
              </svg>
            </button>
          ) : null}
          <span className="cv-doc-id num">{view.issue}</span>
          {projectKey ? (
            <>
              <span>·</span>
              {!embedded ? (
                <button
                  type="button"
                  className="lnk num text-micro"
                  onClick={() =>
                    openProjectView({ project: projectKey, section: "issues", issueId: view.issue })
                  }
                  data-issue-inspect-project
                  title={t("Inspect in project")}
                >
                  {projectKey}
                </button>
              ) : (
                <span className="num">{projectKey}</span>
              )}
            </>
          ) : null}
        </div>
        {docControls}
      </div>
      {choice ? (
        <section className="cv-issue-source-choice" aria-labelledby={choiceLabel}>
          <p className="m-0 text-label text-ink-300" id={choiceLabel}>
            {t("Use {issue} as the source for your draft?").replace("{issue}", view.issue)}
          </p>
          <div className="flex flex-wrap justify-end gap-1">
            <button type="button" className="btn btn-ghost" ref={keepDraft} onClick={() => finishSourceChoice(false)}>
              {t("Keep draft as is")}
            </button>
            <button type="button" className="btn btn-ghost" disabled={!canCite} onClick={() => finishSourceChoice(true)}>
              {t(choice.draft.refs.some((ref) => ref.kind === "issue") ? "Replace issue source" : "Add issue source")}
            </button>
          </div>
        </section>
      ) : null}
      {sourceChoiceExpired ? (
        <p className="m-0 text-label text-ink-400" role="status">
          {t("The source or draft changed. Choose Ask about this to try again.")}
        </p>
      ) : null}

      <h1 className="cv-doc-title" title={title}>
        {title}
      </h1>

      <div className="cv-doc-meta">
        {detail ? (
          <>
            <span className={`chip num ${PRIORITY_CHIP[detail.priority] ?? "bg-ink-800 text-ink-300"}`}>
              {detail.priority}
            </span>
            <span className={`chip ${STATUS_CHIP[detail.status] ?? "bg-ink-800 text-ink-300"}`}>
              {t(detail.status)}
            </span>
            {blocked ? <span className="chip bg-fail/15 text-fail">{t("Blocked")}</span> : null}
            {detail.owner ? <span className="text-micro text-ink-400">{detail.owner}</span> : null}
            {pr ? <span className="num text-micro text-ink-300">· {pr.label}</span> : null}
          </>
        ) : (
          <span className="text-micro text-ink-400" role="status">
            {t("Loading issue…")}
          </span>
        )}
      </div>

      <div className="cv-subtabs" role="tablist" aria-label={t("Issue sections")}>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === "details"}
          className="cv-subtab"
          data-issue-tab="details"
          onClick={() => setCanvasTab("details")}
        >
          {t("Details")}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === "activity"}
          className="cv-subtab"
          data-issue-tab="activity"
          onClick={() => setCanvasTab("activity")}
        >
          {t("Activity")}
          {detail && activityRows.length > 0 ? ` (${activityRows.length})` : ""}
        </button>
      </div>

      {activeTab === "details" ? (
        <div className="cv-board-panel" data-issue-panel="details">
          {blocked && detail?.blocked_reason ? (
            <div className="cv-board-warn">
              <strong>{t("Blocked")}:</strong> {detail.blocked_reason}
            </div>
          ) : null}
          {detail?.body ? (
            <section className="cv-board-section">
              <Md
                text={detail.body}
                onOpen={(id) =>
                  embedded?.onSelectIssue ? embedded.onSelectIssue(id) : undefined
                }
              />
            </section>
          ) : null}
          {items.length > 0 ? (
            <section className="cv-board-section">
              <h4 className="cv-board-h">{t("Acceptance")}</h4>
              <ul className="cv-accept-list">
                {items.map((item, idx) => (
                  <li key={idx} data-checked={item.checked || undefined}>
                    <span className="num">{item.checked ? "✓" : "○"}</span>
                    <span>{item.text}</span>
                  </li>
                ))}
              </ul>
            </section>
          ) : null}
          {(() => {
            const imageArtifacts = artifacts.filter((f) => IMG_EXT.test(f.name));
            const extraFiles = artifacts.filter(
              (f) => !IMG_EXT.test(f.name) && !linkedRawNames.has(f.name),
            );
            const hasEvidence = detail !== null && (imageArtifacts.length > 0 || extraFiles.length > 0);
            if (linkedArtifacts.length === 0 && !hasEvidence) return null;
            return (
              <section className="cv-board-section">
                <h4 className="cv-board-h">{t("Artifacts & reference docs")}</h4>
                {linkedArtifacts.length > 0 ? (
                  <div className="cv-art-list" data-issue-artifact-list>
                    {linkedArtifacts.map((item) => (
                      <button
                        key={item.id}
                        type="button"
                        className="cv-art-row"
                        data-open-artifact-tab={item.id}
                        onClick={() => openLinkedArtifact(item)}
                      >
                        <span className="cv-art-kind num">
                          {KIND_LABEL[item.kind] ?? t("Spec")}
                        </span>
                        <span className="cv-art-name">{item.label}</span>
                        {item.size !== undefined ? (
                          <span className="cv-art-size num">{fmtBytes(item.size)}</span>
                        ) : null}
                        <span className="cv-art-cta">{t("Read in tab")} →</span>
                      </button>
                    ))}
                  </div>
                ) : null}
                {hasEvidence ? (
                  <Evidence
                    id={detail.id}
                    images={imageArtifacts}
                    files={extraFiles}
                    readOnly
                  />
                ) : null}
              </section>
            );
          })()}
          {approvalHeads.length > 0 ? (
            <section className="cv-board-section" data-issue-approvals>
              <h4 className="cv-board-h">{t("Approvals")}</h4>
              <ul className="cv-simple-list">
                {approvalHeads.map((headRow) => (
                  <li key={`${headRow.repo}#${headRow.pr}@${headRow.head_sha}`}>
                    <span className="num text-ink-100">
                      {headRow.repo} #{headRow.pr}
                    </span>{" "}
                    <span className="num text-ink-400">{headRow.head_sha.slice(0, 12)}</span> ·{" "}
                    <span>{t(headRow.state)}</span>
                    {headRow.recorded_at ? (
                      <span className="text-ink-500"> · {fmtTime(headRow.recorded_at)}</span>
                    ) : null}
                  </li>
                ))}
              </ul>
            </section>
          ) : null}
        </div>
      ) : null}

      {activeTab === "activity" ? (
        <div className="cv-board-panel" data-issue-panel="activity">
          {detail ? (
            activityRows.length === 0 ? (
              <p className="text-label text-ink-400 m-0">
                {t("No activity is recorded on this issue.")}
              </p>
            ) : (
              <ul className="cv-simple-list">
                {activityRows.slice(0, 30).map((row, idx) => (
                  <li key={idx}>
                    <span className="text-ink-200">{row.title}</span>
                    {row.at ? (
                      <span className="text-ink-500"> · {formatRelativeTime(row.at)}</span>
                    ) : null}
                    {row.detail ? <div className="text-ink-400">{row.detail}</div> : null}
                  </li>
                ))}
              </ul>
            )
          ) : (
            <p className="text-label text-ink-400 m-0">{t("Activity is listed once the item loads.")}</p>
          )}
        </div>
      ) : null}
    </div>
  );

  return (
    <div className="cv-board-wrap" data-issue-view={view.issue}>
      {drillSheetBar}
      {issuePrimaryContent}
    </div>
  );
}
