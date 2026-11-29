import { useMemo, useRef, useState } from "react";
import { fmtTime } from "../../lib/fmt";
import { useLocale } from "../../lib/locale";
import { resources } from "../../lib/resources";
import { useQuery } from "../../lib/useResource";
import type { IssueDetail } from "../../lib/types";
import { IconClose } from "../../ui/icons";
import Link from "../../ui/Link";
import Md from "../../ui/Md";
import { composerDraftState, requestComposerFocus, setComposerDraft, setComposerRefs } from "../app-shell/chat/composerStore";
import { ARTIFACT_REF_ID, type IssueRefTab } from "../home/chatCards";
import { appendComposerDraft } from "../home/composerFill";
import { PRIORITY_CHIP, STATUS_CHIP } from "../issues/chips";
import { Evidence } from "../issues/Evidence";
import { acceptanceItems, issuePath, prRef, timelineRows } from "../issues/model";
import { KIND_LABEL } from "./ArtifactCard";
import ArtifactView, { useArtifactBytes } from "./ArtifactView";
import { makeAskRef } from "./askRefs";
import {
  detectTrayArtifactKind,
  isIssueBlocked,
  normalizeIssueCanvasTab,
  resolveIssueAccess,
  resolveTrayArtifactLabel,
  type IssueCanvasTab,
  type IssueViewRef,
  type TraySnap,
} from "./boardView";
import {
  openArtifact,
  openProjectView,
  setIssueTrayArtifact,
  setIssueTraySnap,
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

function TrayArtifactContent({
  conversation,
  artifactId,
  title,
}: {
  conversation: string | null;
  artifactId: string;
  title: string;
}) {
  const { t } = useLocale();
  const contentRef = useRef<HTMLDivElement | null>(null);
  const state = useArtifactBytes(conversation ?? "", artifactId, 1);

  if (!conversation) {
    return (
      <p className="text-label text-ink-400 m-0 p-3">
        {t("Reference artifact")} <span className="num">{artifactId}</span>
      </p>
    );
  }
  if (state.status === "loading") {
    return (
      <p className="text-label text-ink-400 m-0 p-3" role="status">
        {t("Loading reference…")}
      </p>
    );
  }
  if (state.status === "failed") {
    return (
      <p className="text-label text-fail m-0 p-3" role="alert">
        {state.error}
      </p>
    );
  }
  const kind = detectTrayArtifactKind(state.data.mime, title);

  return (
    <div className="cv-tray-artifact">
      <ArtifactView kind={kind} title={title} data={state.data} contentRef={contentRef} />
    </div>
  );
}

function issueDeliverableRefs(detail: IssueDetail | null): string[] {
  if (!detail) return [];
  const found = new Set<string>();
  for (const row of detail.local_assignment?.assignments ?? []) {
    if (row.deliverable?.type === "artifact" && ARTIFACT_REF_ID.test(row.deliverable.ref)) {
      found.add(row.deliverable.ref);
    }
  }
  const matches = (detail.body ?? "").match(/\bart-[A-Za-z0-9]+\b/g) ?? [];
  for (const m of matches) {
    if (ARTIFACT_REF_ID.test(m)) found.add(m);
  }
  return [...found];
}

export default function IssueViewBody({
  tabId,
  view,
  conversation,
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
  conversation: string | null;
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
  const issueState = useQuery(resources.issue(view.issue));
  const { detail, restricted } = resolveIssueAccess(view.issue, issueState);

  // Embedded mode keeps tab/tray state local so it does not mutate standalone issue tabs.
  const [localTab, setLocalTab] = useState<IssueRefTab>(view.tab);
  const [localTrayArtifact, setLocalTrayArtifact] = useState<string | null>(view.trayArtifactId);
  const [localTraySnap, setLocalTraySnap] = useState<TraySnap>(view.traySnap);

  const rawTab = embedded ? localTab : view.tab;
  const activeTab: IssueCanvasTab = normalizeIssueCanvasTab(rawTab);
  const trayArtifactId = embedded ? localTrayArtifact : view.trayArtifactId;
  const traySnap = embedded ? localTraySnap : view.traySnap;

  const setCanvasTab = (next: IssueCanvasTab) => {
    const wireTab: IssueRefTab = next === "activity" ? "activity" : "overview";
    if (embedded) setLocalTab(wireTab);
    else if (tabId) setIssueViewTab(tabId, wireTab);
  };
  const setTrayArtifact = (artId: string | null, snap: TraySnap = "peek") => {
    if (embedded) {
      setLocalTrayArtifact(artId);
      setLocalTraySnap(snap);
    } else if (tabId) {
      setIssueTrayArtifact(tabId, artId, snap);
    }
  };
  const setTraySnap = (snap: TraySnap) => {
    if (embedded) setLocalTraySnap(snap);
    else if (tabId) setIssueTraySnap(tabId, snap);
  };

  const title = detail?.title?.trim() || view.title;
  const projectKey = detail?.project || view.project;
  const blocked = detail ? isIssueBlocked(detail) : false;
  const pr = detail ? prRef(detail.refs ?? []) : null;
  const items = useMemo(() => acceptanceItems(detail?.body ?? ""), [detail?.body]);
  const deliverableArts = useMemo(() => issueDeliverableRefs(detail), [detail]);
  const trayLabel = trayArtifactId ? resolveTrayArtifactLabel(detail, trayArtifactId) : "";
  const trayKind = trayArtifactId ? detectTrayArtifactKind("", trayLabel) : "md";

  const askAboutIssue = () => {
    if (!composerKey || restricted) return;
    setComposerRefs(composerKey, [{ kind: "issue", id: view.issue }]);
    const lead = `Regarding ${view.issue}: `;
    const cur = composerDraftState(composerKey).text;
    if (!cur.includes(view.issue)) {
      setComposerDraft(composerKey, appendComposerDraft(cur, lead));
    }
    requestComposerFocus(composerKey);
    if (sheet) onClose();
  };

  const askTrayArtifact = () => {
    if (!composerKey || !trayArtifactId) return;
    setComposerRefs(composerKey, [
      makeAskRef({ artifact: trayArtifactId, version: 1, title: trayLabel, passage: "" }),
    ]);
    requestComposerFocus(composerKey);
    if (sheet) onClose();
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
          disabled={!composerKey}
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
          {deliverableArts.length > 0 || artifacts.length > 0 ? (
            <section className="cv-board-section">
              <h4 className="cv-board-h">{t("Reference specs")}</h4>
              {deliverableArts.length > 0 ? (
                <div className="flex flex-wrap gap-2">
                  {deliverableArts.map((artId) => (
                    <button
                      key={artId}
                      type="button"
                      className="btn btn-ghost num"
                      data-dock-artifact={artId}
                      onClick={() => setTrayArtifact(artId, "peek")}
                    >
                      {resolveTrayArtifactLabel(detail, artId)}
                    </button>
                  ))}
                </div>
              ) : null}
              {detail && artifacts.length > 0 ? (
                <Evidence
                  id={detail.id}
                  images={artifacts.filter((f) => IMG_EXT.test(f.name))}
                  files={artifacts.filter((f) => !IMG_EXT.test(f.name))}
                  readOnly
                />
              ) : null}
            </section>
          ) : null}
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
      <div className="cv-board-split-host">
        <div className="cv-board-primary" data-primary-pane="issue">
          {issuePrimaryContent}
        </div>
        {trayArtifactId ? (
          <section
            className="cv-tray"
            data-reference-tray
            data-snap={traySnap}
            data-tray-pane="artifact"
            aria-label={t("Reference tray")}
          >
            <header className="cv-tray-head">
              <button
                type="button"
                className="cv-tray-title"
                onClick={() => setTraySnap(traySnap === "min" ? "peek" : "min")}
                aria-expanded={traySnap !== "min"}
                data-tray-toggle-collapse
                title={trayLabel}
              >
                <span className="arttype num">{KIND_LABEL[trayKind] ?? t("Spec")}</span>
                <span className="cv-tray-filename">{trayLabel}</span>
              </button>
              <div className="cv-tray-controls">
                <button
                  type="button"
                  className="cv-tray-btn"
                  data-tray-snap={traySnap === "full" ? "peek" : "full"}
                  aria-pressed={traySnap === "full"}
                  onClick={() => setTraySnap(traySnap === "full" ? "peek" : "full")}
                >
                  {traySnap === "full" ? t("Restore") : t("Maximize")}
                </button>
                <button
                  type="button"
                  className="cv-tray-btn"
                  data-tray-open-tab
                  onClick={() =>
                    openArtifact({
                      id: trayArtifactId,
                      version: 1,
                      kind: trayKind,
                      title: trayLabel,
                    })
                  }
                >
                  {t("Open in tab")} ↗
                </button>
                <button
                  type="button"
                  className="cv-tray-btn"
                  disabled={!composerKey}
                  onClick={askTrayArtifact}
                  data-tray-ask-artifact
                >
                  {t("Ask")}
                </button>
                <button
                  type="button"
                  className="cv-iconbtn"
                  aria-label={t("Close tray")}
                  onClick={() => setTrayArtifact(null)}
                  data-tray-close
                >
                  <IconClose size={10} />
                </button>
              </div>
            </header>
            {traySnap !== "min" ? (
              <div className="cv-tray-body">
                <TrayArtifactContent
                  conversation={conversation}
                  artifactId={trayArtifactId}
                  title={trayLabel}
                />
              </div>
            ) : null}
          </section>
        ) : null}
      </div>
    </div>
  );
}
