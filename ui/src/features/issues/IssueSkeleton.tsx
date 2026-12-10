import { useLocale } from "../../lib/locale";
import type { IssueCard } from "../../lib/types";
import { PRIORITY_CHIP, STATUS_CHIP } from "./chips";
import "./issues.css";
import type { IssueTab } from "./model";

const SKELETON_TABS: { id: IssueTab; width: string; badgeWidth?: string }[] = [
  { id: "overview", width: "4.25rem" },
  { id: "approve", width: "6.5rem", badgeWidth: "2.75rem" },
  { id: "activity", width: "3.75rem", badgeWidth: "1.5rem" },
  { id: "pr", width: "5.25rem" },
  { id: "evidence", width: "5.5rem", badgeWidth: "1.5rem" },
];

function SkelBar({ width, height, className = "" }: { width: string; height: string; className?: string }) {
  return (
    <span
      className={`issue-skel-bar issue-skel-pulse ${className}`.trim()}
      style={{ width, height }}
    />
  );
}

/**
 * Step 1 -> Step 2 skeleton for the dedicated Review & Approve workbench.
 * Pass `embedded` when rendered inside Step 1 while live PR gate data loads.
 */
export function ApprovalWorkbenchSkeleton({ embedded = false }: { embedded?: boolean }) {
  const { t } = useLocale();
  if (embedded) {
    return (
      <div className="iaw-sections issue-skeleton-surface" role="status">
        <span className="sr-only">{t("Loading live PR inspection…")}</span>
        <div className="iaw-block grid gap-2" aria-hidden="true">
          <SkelBar width="5.5rem" height="0.7rem" />
          <SkelBar width="92%" height="0.85rem" />
          <SkelBar width="74%" height="0.85rem" />
        </div>
        <div className="iaw-block grid gap-2" aria-hidden="true">
          <SkelBar width="7rem" height="0.7rem" />
          {[0, 1, 2].map((i) => (
            <div key={i} className="flex items-center gap-2">
              <SkelBar width="1.25rem" height="1rem" />
              <SkelBar width={i === 1 ? "64%" : "78%"} height="0.85rem" />
            </div>
          ))}
        </div>
        <div className="iaw-block grid gap-2" aria-hidden="true">
          <SkelBar width="4.5rem" height="0.7rem" />
          <div className="flex flex-wrap gap-1.5">
            <span className="issue-skel-chip issue-skel-pulse" style={{ width: "6.5rem" }} />
            <span className="issue-skel-chip issue-skel-pulse" style={{ width: "5.25rem" }} />
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="iaw-workbench">
      <div className="iaw-layout">
        <div className="iaw-evidence">
          <div className="iaw-card">
            <div className="iaw-card-head">
              <SkelBar width="7rem" height="0.8rem" />
              <SkelBar width="4.5rem" height="0.85rem" />
            </div>
            <div className="iaw-impact-strip p-2 gap-2" style={{ display: "grid" }}>
              {[0, 1, 2, 3].map((i) => (
                <div key={i} className="iaw-impact-cell grid gap-1.5">
                  <SkelBar width="3.5rem" height="0.65rem" />
                  <SkelBar width="5.5rem" height="0.85rem" />
                </div>
              ))}
            </div>
          </div>
          <div className="iaw-card">
            <ApprovalWorkbenchSkeleton embedded />
          </div>
        </div>

        <div className="iaw-rail" aria-hidden="true">
          <section className="iaw-decision">
            <div className="iaw-pane-head">
              <SkelBar width="7.5rem" height="0.85rem" />
              <span className="issue-skel-chip issue-skel-pulse" style={{ width: "5.25rem" }} />
            </div>
            <div className="grid gap-3">
              <div className="iaw-req-summary grid gap-1.5">
                <SkelBar width="5rem" height="0.7rem" />
                <SkelBar width="80%" height="0.85rem" />
              </div>
              <div className="grid gap-2">
                <SkelBar width="72%" height="0.85rem" />
                <SkelBar width="58%" height="0.85rem" />
              </div>
              <SkelBar width="100%" height="2.25rem" />
            </div>
          </section>
        </div>
      </div>
    </div>
  );
}

function OverviewSkeletonBody() {
  return (
    <div className="issue-overview grid grid-cols-[minmax(0,1fr)] gap-4">
      <section className="issue-card issue-next-action-card grid gap-2.5">
        <SkelBar width="5rem" height="0.7rem" />
        <SkelBar width="min(26rem, 80%)" height="1.05rem" />
        <div className="flex flex-wrap items-center gap-2 pt-0.5">
          <SkelBar width="7.5rem" height="1.85rem" />
          <SkelBar width="6.5rem" height="0.85rem" />
        </div>
      </section>

      <section className="issue-card grid grid-cols-[minmax(0,1fr)] gap-3">
        <div className="flex items-center justify-between gap-2 pb-2 border-b border-ink-850">
          <SkelBar width="6.5rem" height="1rem" />
          <SkelBar width="2.75rem" height="1.5rem" />
        </div>
        <div className="grid gap-2 max-w-[82ch]">
          <SkelBar width="92%" height="0.9rem" />
          <SkelBar width="86%" height="0.9rem" />
          <SkelBar width="64%" height="0.9rem" />
        </div>
      </section>

      <section className="issue-card grid gap-3">
        <div className="flex items-center justify-between gap-2">
          <SkelBar width="8.5rem" height="1rem" />
          <div className="flex items-center gap-2">
            <SkelBar width="2.5rem" height="0.8rem" />
            <SkelBar width="3.5rem" height="0.35rem" />
          </div>
        </div>
        <div className="grid gap-2">
          {[0, 1, 2].map((i) => (
            <div key={i} className="issue-check-row">
              <SkelBar width="1rem" height="1rem" />
              <SkelBar width={i === 1 ? "62%" : "78%"} height="0.85rem" />
            </div>
          ))}
        </div>
      </section>
    </div>
  );
}

function FilesLinksSkeletonBody() {
  return (
    <section className="grid min-w-0 gap-4">
      <div className="flex items-center justify-between gap-2 pb-2 border-b border-ink-850">
        <div className="grid gap-1">
          <SkelBar width="6.5rem" height="1.05rem" />
          <SkelBar width="min(22rem, 70vw)" height="0.75rem" />
        </div>
        <SkelBar width="4.75rem" height="1.75rem" />
      </div>
      <div className="grid gap-2">
        {[0, 1, 2].map((i) => (
          <div key={i} className="card px-3.5 py-2.5 flex items-center justify-between gap-2">
            <div className="flex items-center gap-2 min-w-0 flex-1">
              <span className="issue-skel-chip issue-skel-pulse" style={{ width: "2.75rem" }} />
              <SkelBar width={i === 1 ? "48%" : "64%"} height="0.85rem" />
            </div>
            <SkelBar width="3.5rem" height="0.8rem" />
          </div>
        ))}
      </div>
    </section>
  );
}

export function IssuePageSkeleton({
  id,
  project,
  card,
  hosted,
  tab,
}: {
  id: string;
  project: string;
  card: IssueCard | null;
  hosted: boolean;
  tab: IssueTab;
}) {
  const { t } = useLocale();
  const visibleSkeletonTabs = SKELETON_TABS.filter((item) => {
    if (item.id === "approve") return tab === "approve" || Boolean(card?.pending_approval);
    return true;
  });

  return (
    <div className="issue-workspace flex flex-col min-w-0" data-issue-page={id}>
      <div role="status" data-read-state="issue" className="sr-only">
        {t("Loading issue…")}
      </div>

      <header className="px-4 lg:px-8 pt-5 pb-3 grid gap-1.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2 min-w-0">
            <div className="kicker">
              <span className="num normal-case">{id}</span>
              {" · "}
              {project}
            </div>
            {card ? (
              <>
                <span
                  className={`chip ${STATUS_CHIP[card.status] ?? "bg-ink-800 text-ink-300"}`}
                >
                  {t(card.status)}
                </span>
                <span
                  className={`chip ${PRIORITY_CHIP[card.priority] ?? "bg-ink-800 text-ink-400"}`}
                >
                  {t(card.priority)}
                </span>
                {(card.parent || card.component) && (
                  <span className="chip bg-ink-800 text-ink-400">
                    {card.parent ?? card.component}
                  </span>
                )}
                {(card.tags ?? []).map((tag) => (
                  <span key={tag} className="chip bg-ink-850 text-ink-300 border border-ink-800">
                    #{tag}
                  </span>
                ))}
              </>
            ) : (
              <div className="issue-skeleton-surface flex flex-wrap items-center gap-2" aria-hidden="true">
                <span className="issue-skel-chip issue-skel-pulse" style={{ width: "4.5rem" }} />
                <span className="issue-skel-chip issue-skel-pulse" style={{ width: "2.75rem" }} />
                <span className="issue-skel-chip issue-skel-pulse" style={{ width: "4.75rem" }} />
              </div>
            )}
          </div>
          <div className="issue-skeleton-surface flex items-center gap-2 ml-auto" aria-hidden="true">
            <SkelBar width="5.25rem" height="2rem" />
          </div>
        </div>
        {card ? (
          <h1 className="issue-title font-semibold text-ink-100 tracking-tight m-0">
            {card.title}
          </h1>
        ) : (
          <div className="issue-skeleton-surface mt-0.5" aria-hidden="true">
            <SkelBar width="min(28rem, 72vw)" height="1.625rem" />
          </div>
        )}
      </header>

      <div
        className="issue-skeleton-surface section-nav px-4 lg:px-8 mt-3"
        aria-hidden="true"
      >
        {visibleSkeletonTabs.map((item) => (
          <div
            key={item.id}
            className="section-nav-link gap-1.5"
            style={tab === item.id ? { borderBottomColor: "var(--color-accent)" } : undefined}
          >
            <SkelBar width={item.width} height="0.85rem" />
            {item.badgeWidth && (
              <span className="issue-skel-chip issue-skel-pulse" style={{ width: item.badgeWidth, height: "1.125rem" }} />
            )}
          </div>
        ))}
      </div>

      <div
        className={`issue-skeleton-surface grid grid-cols-[minmax(0,1fr)] ${tab === "approve" ? "" : "xl:grid-cols-[minmax(0,1fr)_320px]"} items-start`.trim()}
        aria-hidden="true"
      >
        <main className="min-w-0 px-4 lg:px-8 py-5 grid grid-cols-[minmax(0,1fr)] gap-5">
          {tab === "approve" ? (
            <ApprovalWorkbenchSkeleton />
          ) : tab === "activity" ? (
            <ActivitySkeletonList includeHeader />
          ) : tab === "evidence" ? (
            <FilesLinksSkeletonBody />
          ) : tab === "overview" ? (
            <OverviewSkeletonBody />
          ) : (
            <div className="grid gap-4">
              <div className="card p-4 grid gap-3">
                <SkelBar width="9rem" height="1.1rem" />
                <SkelBar width="78%" height="0.9rem" />
                <SkelBar width="54%" height="0.9rem" />
              </div>
              <div className="card p-4 grid gap-3">
                <SkelBar width="7rem" height="1rem" />
                <SkelBar width="90%" height="3.5rem" />
              </div>
            </div>
          )}
        </main>

        {tab !== "approve" && (
          <aside className="issue-context grid grid-cols-[minmax(0,1fr)] gap-4 px-4 lg:px-8 xl:px-6 xl:pr-8 py-5 min-w-0">
            {!hosted && <LaneCardSkeletonBody />}
            <section className="issue-rail-card issue-fields grid grid-cols-[minmax(0,1fr)] gap-3">
              <div className="flex items-center justify-between gap-2">
                <SkelBar width="4.5rem" height="0.95rem" />
                <SkelBar width="3.5rem" height="0.75rem" />
              </div>
              {[0, 1, 2, 3].map((i) => (
                <div key={i} className="issue-field">
                  <SkelBar width="3.25rem" height="0.8rem" />
                  <SkelBar width="100%" height="1.75rem" />
                </div>
              ))}
            </section>
            <section className="issue-rail-card grid gap-2.5">
              <div className="flex items-center justify-between gap-2">
                <SkelBar width="4.5rem" height="0.95rem" />
                <SkelBar width="2.25rem" height="0.8rem" />
              </div>
              <SkelBar width="100%" height="0.3rem" />
              {[0, 1, 2].map((i) => (
                <div key={i} className="flex items-center justify-between gap-2">
                  <SkelBar width="4.5rem" height="0.8rem" />
                  <SkelBar width="5rem" height="0.8rem" />
                </div>
              ))}
            </section>
            <section className="issue-rail-card grid gap-2.5">
              <SkelBar width="4.5rem" height="0.95rem" />
              <SkelBar width="100%" height="3.25rem" />
            </section>
          </aside>
        )}
      </div>
    </div>
  );
}

function LaneCardSkeletonBody() {
  return (
    <section className="card p-4 grid gap-3">
      <div className="flex items-center gap-2">
        <SkelBar width="3.5rem" height="1rem" />
        <span className="issue-skel-chip issue-skel-pulse" style={{ width: "3.5rem" }} />
      </div>
      <div className="grid gap-2">
        <SkelBar width="70%" height="0.85rem" />
        <SkelBar width="55%" height="0.85rem" />
        <SkelBar width="82%" height="0.85rem" />
        <SkelBar width="60%" height="0.85rem" />
      </div>
    </section>
  );
}

export function LaneCardSkeleton() {
  const { t } = useLocale();
  return (
    <div className="issue-skeleton-surface" role="status" data-read-state="lane">
      <span className="sr-only">{t("Loading lane…")}</span>
      <div aria-hidden="true">
        <LaneCardSkeletonBody />
      </div>
    </div>
  );
}

function ActivitySkeletonList({ includeHeader = false }: { includeHeader?: boolean }) {
  return (
    <div className="grid gap-4">
      {includeHeader && (
        <>
          <div className="issue-activity-pinned grid gap-2">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <span className="issue-skel-chip issue-skel-pulse" style={{ width: "5.25rem" }} />
                <SkelBar width="6rem" height="0.85rem" />
              </div>
              <SkelBar width="2.75rem" height="0.8rem" />
            </div>
            <SkelBar width="78%" height="0.85rem" />
          </div>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <SkelBar width="8.5rem" height="1.05rem" />
            <div className="flex items-center gap-2">
              <SkelBar width="9.5rem" height="1.85rem" />
              <SkelBar width="6.5rem" height="1.75rem" />
            </div>
          </div>
        </>
      )}
      {[0, 1, 2].map((index) => (
        <div key={index} className="relative pl-5 pb-3 grid gap-1.5">
          <span
            className="issue-skel-bar issue-skel-pulse absolute left-0 top-1.5"
            style={{ width: "0.5rem", height: "0.5rem", borderRadius: "999px" }}
          />
          <div className="flex items-center justify-between gap-3">
            <SkelBar width="7rem" height="0.9rem" />
            <SkelBar width="5.5rem" height="0.75rem" />
          </div>
          <SkelBar width={index === 1 ? "64%" : "82%"} height="0.85rem" />
        </div>
      ))}
    </div>
  );
}

export function ActivitySkeleton() {
  const { t } = useLocale();
  return (
    <div className="issue-skeleton-surface" role="status" data-read-state="history">
      <span className="sr-only">{t("Loading history…")}</span>
      <div aria-hidden="true">
        <ActivitySkeletonList />
      </div>
    </div>
  );
}

export function ConversationSkeleton() {
  const { t } = useLocale();
  return (
    <div className="issue-skeleton-surface grid gap-3" role="status" data-read-state="conversation">
      <span className="sr-only">{t("Loading conversation…")}</span>
      <div className="grid gap-3" aria-hidden="true">
        {[0, 1, 2].map((index) => (
          <div key={index} className="grid gap-1.5">
            <span className="issue-skel-chip issue-skel-pulse" style={{ width: "4rem" }} />
            <SkelBar width={index === 1 ? "72%" : "88%"} height="0.9rem" />
            <SkelBar width="52%" height="0.9rem" />
          </div>
        ))}
      </div>
    </div>
  );
}
