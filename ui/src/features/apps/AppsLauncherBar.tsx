import { useLocale } from "../../lib/locale";
import { localizedAppCategory } from "../workspace-apps/appLocale";
import { Select } from "../../ui/Select";
import { IconSearch } from "../../ui/icons";

export type AppsFilterKey = "all" | "pinned" | "updates" | "attention" | `cat:${string}`;
export type AppsSortKey = "recent" | "name" | "attention";
export type AppsLayout = "grid" | "list";

export function AppsLauncherBar({
  q,
  onQueryChange,
  filter,
  onFilterChange,
  sort,
  onSortChange,
  layout,
  onLayoutChange,
  favoritesCount,
  updatesCount,
  attentionCount,
  categories,
}: {
  q: string;
  onQueryChange: (q: string) => void;
  filter: AppsFilterKey;
  onFilterChange: (filter: AppsFilterKey) => void;
  sort: AppsSortKey;
  onSortChange: (sort: AppsSortKey) => void;
  layout: AppsLayout;
  onLayoutChange: (layout: AppsLayout) => void;
  favoritesCount: number;
  updatesCount: number;
  attentionCount: number;
  categories: string[];
}) {
  const { locale, t } = useLocale();
  return (
    <div className="apps-launcher-bar" role="search">
      <div className="apps-search-wrap">
        <span className="apps-search-ic" aria-hidden><IconSearch size={14} /></span>
        <input
          className="field apps-search-input"
          type="search"
          placeholder={t("Search your apps")}
          value={q}
          onChange={(e) => onQueryChange(e.target.value)}
          aria-label={t("Search installed apps")}
        />
      </div>
      <div className="apps-filter-pills" role="group" aria-label={t("Filter apps")}>
        <button
          type="button"
          className="apps-filter-pill"
          aria-pressed={filter === "all"}
          onClick={() => onFilterChange("all")}
        >
          {t("All")}
        </button>
        <button
          type="button"
          className="apps-filter-pill"
          aria-pressed={filter === "pinned"}
          onClick={() => onFilterChange("pinned")}
        >
          <span aria-hidden>★</span> {t("Favorites")}
          {favoritesCount > 0 && <span className="apps-pill-n num">{favoritesCount}</span>}
        </button>
        {updatesCount > 0 && (
          <button
            type="button"
            className="apps-filter-pill"
            data-tone="info"
            aria-pressed={filter === "updates"}
            onClick={() => onFilterChange("updates")}
          >
            {t("Updates")}
            <span className="apps-pill-n num">{updatesCount}</span>
          </button>
        )}
        {attentionCount > 0 && (
          <button
            type="button"
            className="apps-filter-pill"
            aria-pressed={filter === "attention"}
            onClick={() => onFilterChange("attention")}
          >
            {t("Needs attention")}
            <span className="apps-pill-n num">{attentionCount}</span>
          </button>
        )}
        {categories.map((cat) => (
          <button
            key={cat}
            type="button"
            className="apps-filter-pill"
            aria-pressed={filter === `cat:${cat}`}
            onClick={() => onFilterChange(`cat:${cat}`)}
          >
            {localizedAppCategory(cat, locale)}
          </button>
        ))}
      </div>
      <div className="apps-bar-right">
        <Select
          value={sort}
          onChange={(value) => onSortChange(value as AppsSortKey)}
          aria-label={t("Sort")}
          className="apps-sort"
          options={[
            { value: "recent", label: t("Recently used") },
            { value: "name", label: t("Name") },
            { value: "attention", label: t("Needs attention first") },
          ]}
        />
        <div className="apps-view-switch" role="group" aria-label={t("Layout")}>
          <button
            type="button"
            className="apps-view-btn"
            aria-pressed={layout === "grid"}
            aria-label={t("Grid view")}
            title={t("Grid view")}
            onClick={() => onLayoutChange("grid")}
          >
            <svg width="14" height="14" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
              <rect x="1" y="1" width="6" height="6" rx="1.5" />
              <rect x="9" y="1" width="6" height="6" rx="1.5" />
              <rect x="1" y="9" width="6" height="6" rx="1.5" />
              <rect x="9" y="9" width="6" height="6" rx="1.5" />
            </svg>
          </button>
          <button
            type="button"
            className="apps-view-btn"
            aria-pressed={layout === "list"}
            aria-label={t("List view")}
            title={t("List view")}
            onClick={() => onLayoutChange("list")}
          >
            <svg width="14" height="14" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
              <rect x="1" y="2" width="14" height="2.2" rx="1" />
              <rect x="1" y="6.9" width="14" height="2.2" rx="1" />
              <rect x="1" y="11.8" width="14" height="2.2" rx="1" />
            </svg>
          </button>
        </div>
      </div>
    </div>
  );
}
