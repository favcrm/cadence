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
import { classifyProjectError } from "../home/ProjectCard";
import { PRIORITY_CHIP, STATUS_CHIP } from "../issues/chips";
import { Evidence } from "../issues/Evidence";
import { acceptanceItems, issuePath, prRef, timelineRows } from "../issues/model";
import { KIND_LABEL } from "./ArtifactCard";
import ArtifactView, { useArtifactBytes } from "./ArtifactView";
import { makeAskRef } from "./askRefs";
import { isIssueBlocked, type IssueViewRef, type TraySnap } from "./boardView";
import {
  openProjectView,
  setIssueTrayArtifact,
  setIssueTraySnap,
  setIssueViewTab,
  swapIssueTray,
} from "./canvasStore";

const IMG_EXT = /\.(png|jpe?g|gif|webp)$/i;
const ISSUE_TABS: readonly IssueRefTab[] = ["overview", "evidence", "approvals", "activity"];

export interface EmbeddedProjectContext {
  projectKey: string;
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
  composerKey,
  sheet,
  onCloseCanvas,
}: {
  conversation: string | null;
  artifactId: string;
  title: string;
  composerKey: string | null;
  sheet: boolean;
  onCloseCanvas: () => void;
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
  const kind = state.data.mime.includes("pdf")
    ? "pdf"
    : state.data.mime.includes("html")
      ? "html"
      : state.data.mime.includes("csv")
        ? "csv"
        : state.data.mime.startsWith("image/")
          ? "image"
          : "md";

  const askArtifact = () => {
    if (!composerKey) return;
    setComposerRefs(composerKey, [
      makeAskRef({ artifact: artifactId, version: 1, title, passage: "" }),
    ]);
    requestComposerFocus(composerKey);
    if (sheet) onCloseCanvas();
  };

  return (
    <div className="cv-tray-artifact">
      <div className="cv-tray-artifact-bar">
        <span className="arttype num">{KIND_LABEL[kind]}</span>
        <span className="text-micro text-ink-400 num">{artifactId}</span>
        <button
          type="button"
          className="btn btn-ghost ml-auto"
          disabled={!composerKey}
          onClick={askArtifact}
          data-tray-ask-artifact
        >
          {t("Ask to change")}
        </button>
      </div>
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
  const detail = issueState.data?.id === view.issue ? issueState.data : null;

  // Embedded mode keeps tab/tray state local so it does not mutate standalone issue tabs.
  const [localTab, setLocalTab] = useState<IssueRefTab>(view.tab);
  const [localTrayArtifact, setLocalTrayArtifact] = useState<string | null>(view.trayArtifactId);
  const [localTraySnap, setLocalTraySnap] = useState<TraySnap>(view.traySnap);
  const [localSwapped, setLocalSwapped] = useState<boolean>(view.swapped);

  const activeTab = embedded ? localTab : view.tab;
  const trayArtifactId = embedded ? localTrayArtifact : view.trayArtifactId;
  const traySnap = embedded ? localTraySnap : view.traySnap;
  const swapped = embedded ? localSwapped : view.swapped;

  const setTab = (next: IssueRefTab) => {
    if (embedded) setLocalTab(next);
    else if (tabId) setIssueViewTab(tabId, next);
  };
  const setTrayArtifact = (artId: string | null, snap: TraySnap = "peek") => {
    if (embedded) {
      setLocalTrayArtifact(artId);
      setLocalTraySnap(snap);
      if (artId === null) setLocalSwapped(false);
    } else if (tabId) {
      setIssueTrayArtifact(tabId, artId, snap);
    }
  };
  const setTraySnap = (snap: TraySnap) => {
    if (embedded) setLocalTraySnap(snap);
    else if (tabId) setIssueTraySnap(tabId, snap);
  };
  const toggleSwap = () => {
    if (embedded) {
      if (localTrayArtifact !== null) setLocalSwapped((v) => !v);
    } else if (tabId) {
      swapIssueTray(tabId);
    }
  };

  const errKind = classifyProjectError(issueState.error, issueState.discarded);
  const restricted =
    errKind === "denied"
      ? "denied"
      : errKind === "missing" || (!detail && issueState.status === "failed")
        ? "missing"
        : null;

  const title = detail?.title?.trim() || view.title;
  const projectKey = detail?.project || view.project;
  const blocked = detail ? isIssueBlocked(detail) : false;
  const pr = detail ? prRef(detail.refs ?? []) : null;
  const items = useMemo(() => acceptanceItems(detail?.body ?? ""), [detail?.body]);
  const deliverableArts = useMemo(() => issueDeliverableRefs(detail), [detail]);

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

  const tabLabels: Record<IssueRefTab, string> = {
    overview: t("Overview"),
    evidence: t("Evidence"),
    approvals: t("Approvals"),
    activity: t("Activity"),
  };

  const head = (
    <header className="cv-head cv-board-head" data-issue-canvas-head>
      {embedded ? (
        <button
          type="button"
          className="btn btn-ghost cv-sheet-back"
          onClick={embedded.onBack}
          data-sheet-back
        >
          ← {embedded.projectTitle}
        </button>
      ) : sheet ? (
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
      <div className="cv-title-group">
        <span className="arttype num cv-issue-badge">{view.issue}</span>
        <span className="cv-title">
          <b title={title}>{restricted ? view.issue : title}</b>
          {!restricted && projectKey ? (
            <span className="cv-appview-sub num">{projectKey}</span>
          ) : null}
        </span>
      </div>
      {embedded?.queue && embedded.queue.total > 0 ? (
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
      <div className="cv-board-actions">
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
        {!embedded && !restricted && projectKey ? (
          <button
            type="button"
            className="btn btn-ghost"
            onClick={() =>
              openProjectView({ project: projectKey, section: "issues", issueId: view.issue })
            }
            data-issue-inspect-project
          >
            {t("Inspect in project")}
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
      </div>
      <button
        type="button"
        className="cv-iconbtn cv-board-close"
        onClick={embedded ? embedded.onBack : (onPaneClose ?? onClose)}
        aria-label={t(embedded ? "Back to project" : onPaneClose ? "Close pane" : "Close canvas")}
      >
        <IconClose size={12} />
      </button>
    </header>
  );

  if (restricted) {
    return (
      <div className="cv-board-wrap" data-issue-view={view.issue} data-access-state={restricted}>
        {head}
        <div className="cv-body cv-board-body">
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

  const issuePrimaryContent = (
    <div className="cv-board-scroll">
      <div className="cv-board-subbar">
        {detail ? (
          <div className="flex flex-wrap items-center gap-1.5">
            <span className={`chip num ${PRIORITY_CHIP[detail.priority] ?? "bg-ink-800 text-ink-300"}`}>
              {detail.priority}
            </span>
            <span className={`chip ${STATUS_CHIP[detail.status] ?? "bg-ink-800 text-ink-300"}`}>
              {t(detail.status)}
            </span>
            {blocked ? <span className="chip bg-fail/15 text-fail">{t("Blocked")}</span> : null}
            {detail.owner ? <span className="text-micro text-ink-400">{detail.owner}</span> : null}
            {pr ? <span className="num text-micro text-ink-300">· {pr.label}</span> : null}
          </div>
        ) : (
          <span className="text-micro text-ink-400">{t("Loading issue…")}</span>
        )}
        <div className="cv-seg-tabs" role="tablist" aria-label={t("Issue sections")}>
          {ISSUE_TABS.map((id) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={activeTab === id}
              className="cv-seg-tab"
              data-issue-tab={id}
              onClick={() => setTab(id)}
            >
              {tabLabels[id]}
            </button>
          ))}
        </div>
      </div>

      {activeTab === "overview" ? (
        <div className="cv-board-panel" data-issue-panel="overview">
          {blocked && detail?.blocked_reason ? (
            <div className="cv-board-warn">
              <strong>{t("Blocked")}:</strong> {detail.blocked_reason}
            </div>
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
          {detail?.body ? (
            <section className="cv-board-section">
              <Md
                text={detail.body}
                onOpen={(id) =>
                  embedded?.onSelectIssue ? embedded.onSelectIssue(id) : undefined
                }
              />
            </section>
          ) : detail === null ? (
            <p className="text-label text-ink-400 m-0">{t("Loading issue…")}</p>
          ) : null}
          {deliverableArts.length > 0 ? (
            <section className="cv-board-section">
              <h4 className="cv-board-h">{t("Reference specs")}</h4>
              <div className="flex flex-wrap gap-2">
                {deliverableArts.map((artId) => (
                  <button
                    key={artId}
                    type="button"
                    className="btn btn-ghost num"
                    data-dock-artifact={artId}
                    onClick={() => setTrayArtifact(artId, "peek")}
                  >
                    {artId}
                  </button>
                ))}
              </div>
            </section>
          ) : null}
        </div>
      ) : null}

      {activeTab === "evidence" ? (
        <div className="cv-board-panel" data-issue-panel="evidence">
          {detail ? (
            <>
              <Evidence
                id={detail.id}
                images={(detail.artifacts ?? []).filter((f) => IMG_EXT.test(f.name))}
                files={(detail.artifacts ?? []).filter((f) => !IMG_EXT.test(f.name))}
                readOnly
              />
              {deliverableArts.length > 0 ? (
                <div className="mt-3 flex flex-wrap gap-2">
                  {deliverableArts.map((artId) => (
                    <button
                      key={artId}
                      type="button"
                      className="btn btn-ghost num"
                      onClick={() => setTrayArtifact(artId, "peek")}
                    >
                      {t("Preview in tray")}: {artId}
                    </button>
                  ))}
                </div>
              ) : null}
            </>
          ) : (
            <p className="text-label text-ink-400 m-0">{t("Evidence is listed once the item loads.")}</p>
          )}
        </div>
      ) : null}

      {activeTab === "approvals" ? (
        <div className="cv-board-panel" data-issue-panel="approvals">
          {detail ? (
            (detail.approvals?.heads ?? []).length === 0 ? (
              <p className="text-label text-ink-400 m-0">
                {t("No approval heads are recorded on this item.")}
              </p>
            ) : (
              <ul className="cv-simple-list">
                {(detail.approvals?.heads ?? []).map((headRow) => (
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
            )
          ) : (
            <p className="text-label text-ink-400 m-0">{t("Approvals are listed once the item loads.")}</p>
          )}
        </div>
      ) : null}

      {activeTab === "activity" ? (
        <div className="cv-board-panel" data-issue-panel="activity">
          {detail ? (
            timelineRows(detail, []).length === 0 ? (
              <p className="text-label text-ink-400 m-0">
                {t("No activity is recorded on this issue.")}
              </p>
            ) : (
              <ul className="cv-simple-list">
                {timelineRows(detail, []).slice(0, 30).map((row, idx) => (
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

  const trayArtifactContent = trayArtifactId ? (
    <TrayArtifactContent
      conversation={conversation}
      artifactId={trayArtifactId}
      title={trayArtifactId}
      composerKey={composerKey}
      sheet={sheet}
      onCloseCanvas={onClose}
    />
  ) : null;

  return (
    <div
      className="cv-board-wrap"
      data-issue-view={view.issue}
      data-swapped={swapped || undefined}
    >
      {head}
      <div className="cv-board-split-host">
        <div className="cv-board-primary" data-primary-pane={swapped ? "artifact" : "issue"}>
          {swapped && trayArtifactContent ? trayArtifactContent : issuePrimaryContent}
        </div>
        {trayArtifactId ? (
          <section
            className="cv-tray"
            data-reference-tray
            data-snap={traySnap}
            data-tray-pane={swapped ? "issue" : "artifact"}
            aria-label={t("Reference tray")}
          >
            <header className="cv-tray-head">
              <span className="cv-tray-title">
                {swapped ? (
                  <>
                    <span className="arttype num">{view.issue}</span>
                    <span>{title}</span>
                  </>
                ) : (
                  <>
                    <span className="arttype">{t("Spec")}</span>
                    <span className="num">{trayArtifactId}</span>
                  </>
                )}
              </span>
              <div className="cv-tray-controls">
                {(["min", "peek", "full"] as const).map((snap) => (
                  <button
                    key={snap}
                    type="button"
                    className="cv-tray-btn"
                    aria-pressed={traySnap === snap}
                    data-tray-snap={snap}
                    onClick={() => setTraySnap(snap)}
                  >
                    {snap === "min" ? t("Min") : snap === "peek" ? t("Peek") : t("Full")}
                  </button>
                ))}
                <button
                  type="button"
                  className="cv-tray-btn"
                  data-tray-swap
                  aria-pressed={swapped}
                  onClick={toggleSwap}
                >
                  {t("Swap")} ⇅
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
                {swapped ? issuePrimaryContent : trayArtifactContent}
              </div>
            ) : null}
          </section>
        ) : null}
      </div>
    </div>
  );
}
