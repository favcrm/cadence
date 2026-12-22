import type { Route } from "../../lib/router";
import { fmtBytes } from "../../lib/fmt";
import { useLocale, useTranslate } from "../../lib/locale";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import PageState from "../../ui/PageState";
import { IconLock } from "../../ui/icons";
import type { TrashLanding } from "./api";
import {
  describeTrashPath,
  isSupersededKnowledgePath,
  restoreBlock,
  retentionWindow,
  TRASH_RETENTION_DAYS,
  type TrashScopeFilter,
} from "./trash";
import { KindIcon } from "./shared";

export function TrashDenied({ navHref }: { navHref: (route: Route) => string }) {
  const t = useTranslate();
  return (
    <>
      <TrashBar navHref={navHref} leaf={t("Trash")} />
      <PageState
        title={t("Trash is operator-only")}
        icon={<IconLock size={32} />}
        actions={<Button href={navHref({ screen: "wiki", mode: "browse", path: null, query: null })}>{t("Back to Wiki")}</Button>}
      >
        {t("Restoring from .trash/ is the workspace owner’s. Ask an operator to inspect a deletion and restore it when its stored files are available.")}
      </PageState>
    </>
  );
}

export function TrashBar({ navHref, leaf }: {
  navHref: (route: Route) => string;
  leaf: string;
}) {
  const t = useTranslate();
  return (
    <div className="wk-bar">
      <div className="wk-crumbs">
        <Link href={navHref({ screen: "wiki", mode: "browse", path: null, query: null })}>{t("Wiki")}</Link>
        <span className="wk-crumb">
          <span className="wk-sep">/</span>
          <b>{leaf}</b>
        </span>
      </div>
      <div className="wk-tools">
        <Button href={navHref({ screen: "wiki", mode: "browse", path: null, query: null })}>{t("Back to Wiki")}</Button>
      </div>
    </div>
  );
}

export function TrashToolbar({
  counts,
  filter,
  query,
  onFilterChange,
  onQueryChange,
  onClear,
}: {
  counts: { all: number; knowledge: number; other: number };
  filter: TrashScopeFilter;
  query: string;
  onFilterChange: (next: TrashScopeFilter) => void;
  onQueryChange: (next: string) => void;
  onClear: () => void;
}) {
  const t = useTranslate();
  const filters: { id: TrashScopeFilter; label: string; count: number }[] = [
    { id: "all", label: t("All"), count: counts.all },
    { id: "knowledge", label: t("Knowledge snapshots"), count: counts.knowledge },
    { id: "other", label: t("Other files"), count: counts.other },
  ];
  return (
    <div className="wk-trash-toolbar">
      <div className="wk-trash-filters" role="group" aria-label={t("Filter deleted landings")}>
        {filters.map((item) => (
          <button
            key={item.id}
            type="button"
            className={`wk-trash-filter${filter === item.id ? " on" : ""}`}
            data-trash-filter={item.id}
            aria-pressed={filter === item.id}
            onClick={() => onFilterChange(item.id)}
          >
            <span>{item.label}</span>
            <span className="wk-trash-filter-count num">{item.count}</span>
          </button>
        ))}
      </div>
      <div className="wk-trash-searchwrap">
        <input
          type="search"
          className="field wk-trash-search"
          aria-label={t("Filter by name, path, or actor…")}
          placeholder={t("Filter by name, path, or actor…")}
          value={query}
          onChange={(event) => onQueryChange(event.target.value)}
        />
        {(filter !== "all" || query.trim() !== "") && (
          <button type="button" className="wk-trash-clear" onClick={onClear}>
            {t("Clear")}
          </button>
        )}
      </div>
    </div>
  );
}

export function RetentionBadge({
  deletedAt,
  long = false,
}: {
  deletedAt: number | null;
  long?: boolean;
}) {
  const t = useTranslate();
  if (deletedAt === null) return <span className="wk-trash-quiet">{t("unknown")}</span>;
  const retention = retentionWindow(deletedAt);
  if (!retention) return <span className="wk-trash-quiet">{t("unknown")}</span>;
  const fullLabel = retention.expired
    ? t("30-day window elapsed")
    : t("{n}d left in 30-day archive").replace("{n}", String(retention.daysRemaining));
  const compactLabel = retention.expired
    ? t("Expired")
    : t("{n}d left").replace("{n}", String(retention.daysRemaining));
  const pct = Math.max(0, Math.min(100, Math.round((retention.daysRemaining / TRASH_RETENTION_DAYS) * 100)));
  const toneClass = retention.expired || retention.daysRemaining <= 5 ? " wk-badge-warn" : "";
  return (
    <div className="wk-trash-retention" data-trash-retention title={fullLabel}>
      <span className={`wk-badge num${toneClass}`}>{long ? fullLabel : compactLabel}</span>
      {!long && (
        <span className="wk-trash-meter" aria-hidden="true">
          <span
            className={`wk-trash-meter-fill${toneClass ? " warn" : ""}`}
            style={{ width: `${pct}%` }}
          />
        </span>
      )}
    </div>
  );
}

export function TrashTable({ landings, onOpen }: {
  landings: TrashLanding[];
  onOpen: (landing: TrashLanding) => void;
}) {
  const t = useTranslate();
  const { formatRelativeTime } = useLocale();
  return (
    <div
      className="wk-trash-tablewrap"
      role="region"
      aria-label={t("Deleted landings")}
      tabIndex={0}
    >
      <table className="wk-trash-table">
        <caption className="sr-only">{t("Deleted landings")}</caption>
        <thead>
          <tr>
            <th scope="col">{t("Item")}</th>
            <th scope="col">{t("Deleted")}</th>
            <th scope="col">{t("Retention")}</th>
            <th scope="col">{t("By")}</th>
            <th scope="col" className="wk-num">{t("Stored")}</th>
            <th scope="col">{t("State")}</th>
          </tr>
        </thead>
        <tbody>
          {landings.map((landing) => {
            const blocked = restoreBlock(landing);
            const unknownOrigin = landing.from === null;
            const display = describeTrashPath(landing.path);
            const knowledgeSnapshot = isSupersededKnowledgePath(landing.path);
            return (
              <tr key={landing.landing_id}>
                <td>
                  <div className="wk-trash-item-head">
                    {landing.kind && <span className="wk-tkind"><KindIcon kind={landing.kind} /></span>}
                    <button
                      type="button"
                      className="wk-trash-open"
                      data-landing={landing.landing_id}
                      title={landing.path ?? landing.landing_id}
                      onClick={() => onOpen(landing)}
                    >
                      {display.title || t("Original path unknown")}
                    </button>
                    {knowledgeSnapshot && (
                      <span className="wk-badge wk-badge-accent" data-knowledge-snapshot>
                        {t("Knowledge snapshot")}
                      </span>
                    )}
                    {landing.item_count !== null && landing.item_count > 1 && (
                      <span className="wk-badge num">
                        {t("{n} items").replace("{n}", String(landing.item_count))}
                      </span>
                    )}
                  </div>
                  <div
                    className="wk-trash-parent num"
                    title={landing.path ?? landing.landing_id}
                  >
                    {display.parent ?? landing.landing_id}
                  </div>
                </td>
                <td data-label={t("Deleted")} className="wk-trash-date">
                  {landing.deleted_at === null ? (
                    <span className="wk-trash-quiet">{t("unknown")}</span>
                  ) : (
                    <time dateTime={new Date(landing.deleted_at).toISOString()} title={new Date(landing.deleted_at).toLocaleString()}>
                      {formatRelativeTime(new Date(landing.deleted_at))}
                    </time>
                  )}
                </td>
                <td data-label={t("Retention")}>
                  <RetentionBadge deletedAt={landing.deleted_at} />
                </td>
                <td data-label={t("By")} className="wk-trash-actor">
                  {landing.actor ?? <span className="wk-trash-quiet">{t("unknown")}</span>}
                </td>
                <td data-label={t("Stored")} className="wk-num">
                  {landing.size === null ? <span className="wk-trash-quiet">{t("unknown")}</span> : fmtBytes(landing.size)}
                </td>
                <td data-label={t("State")}>
                  {unknownOrigin ? (
                    <span className="wk-badge wk-badge-warn" title={blocked?.code ?? undefined}>{t("origin unknown")}</span>
                  ) : landing.restorable ? (
                    <span className="wk-badge wk-badge-ok">{t("restorable")}</span>
                  ) : (
                    <span className="wk-badge wk-badge-warn" title={blocked?.code ?? undefined}>{t("not restorable")}</span>
                  )}
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}
