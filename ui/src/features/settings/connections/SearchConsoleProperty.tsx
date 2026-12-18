import { useEffect, useId, useState } from "react";
import { api, ApiError } from "../../../lib/api";
import { useTranslate } from "../../../lib/locale";
import type { Connection, ConnectionSite } from "../../../lib/types";
import Button from "../../../ui/Button";
import { IconCheck, IconLock, IconPin, IconRefresh } from "../../../ui/icons";

/** A property permission that may be set as default. Static strings, exact match. */
export const SITE_SELECTABLE: Record<string, true> = {
  siteOwner: true,
  siteFullUser: true,
  siteRestrictedUser: true,
};

export function sitePermissionLabel(permission: string): string {
  if (permission === "siteOwner") return "Owner";
  if (permission === "siteFullUser") return "Full access";
  if (permission === "siteRestrictedUser") return "Restricted (read-only)";
  if (permission === "siteUnverifiedUser") return "Unverified";
  return "Unknown";
}

export function siteKind(siteUrl: string): string {
  return siteUrl.startsWith("sc-domain:") ? "Domain property" : "URL-prefix property";
}

/**
 * The Search Console default property. A hosted Search Console account can
 * expose several exact properties; one can be set as the default when reports
 * omit `site_url`, while other accessible properties remain queryable by name.
 */
export function SearchConsoleProperty({
  row,
  canWrite,
  onChanged,
  onSelectedChange,
}: {
  row: Connection;
  canWrite: boolean;
  onChanged?: () => void;
  onSelectedChange?: (siteUrl: string | null) => void;
}) {
  const t = useTranslate();
  const headingId = useId();
  const filterId = useId();
  const [sites, setSites] = useState<ConnectionSite[] | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [draft, setDraft] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [reload, setReload] = useState(0);

  useEffect(() => {
    let alive = true;
    setLoading(true);
    setError(null);
    setActionError(null);
    setNote(null);
    setFilter("");
    setSites(null);
    setSelected(null);
    setDraft(null);
    api
      .connectionSites(row.id)
      .then((reply) => {
        if (!alive) return;
        setSites(reply.sites);
        setSelected(reply.selected);
        setDraft(reply.selected);
        onSelectedChange?.(reply.selected ?? null);
      })
      .catch((e: unknown) => {
        if (!alive) return;
        setError(e instanceof ApiError && e.message ? e.message : "The property list is unavailable.");
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [row.id, reload]);

  const selectableSites = (sites ?? []).filter(
    (site) => SITE_SELECTABLE[site.permission_level] === true,
  );
  const normalizedFilter = filter.trim().toLowerCase();
  const visibleSites = (sites ?? []).filter(
    (site) => !normalizedFilter || site.site_url.toLowerCase().includes(normalizedFilter),
  );
  const restrictedOnly = sites !== null && sites.length > 0 && selectableSites.length === 0;
  const changed = draft !== null && draft !== selected;

  const save = () => {
    if (!draft || !changed || saving) return;
    setSaving(true);
    setActionError(null);
    setNote(null);
    api
      .connectionSelectSite(row.id, { site_url: draft })
      .then((reply) => {
        setSelected(reply.site.site_url);
        setDraft(reply.site.site_url);
        onSelectedChange?.(reply.site.site_url);
        setNote(
          t("Default updated. Search Console reports without site_url now use {siteUrl}.").replace(
            "{siteUrl}",
            () => reply.site.site_url,
          ),
        );
        onChanged?.();
      })
      .catch((e: unknown) => {
        setActionError(
          e instanceof ApiError && e.message ? e.message : "The default property could not be updated.",
        );
      })
      .finally(() => setSaving(false));
  };

  const clearDefault = () => {
    if (selected === null || saving) return;
    setSaving(true);
    setActionError(null);
    setNote(null);
    api
      .connectionClearSite(row.id)
      .then(() => {
        setSelected(null);
        setDraft(null);
        onSelectedChange?.(null);
        setNote(t("Default cleared. Search Console reports now require site_url until a default is set."));
        onChanged?.();
      })
      .catch((e: unknown) => {
        setActionError(
          e instanceof ApiError && e.message ? e.message : "The default property could not be cleared.",
        );
      })
      .finally(() => setSaving(false));
  };

  return (
    <section className="conn-section" aria-labelledby={headingId}>
      <div className="slabel">{t("Default property")}</div>
      <div className="conn-group">
        <div className="conn-target-head">
          <div className="min-w-0 flex-1">
            <h3 id={headingId} className="text-cardtitle font-medium text-ink-100">
              {t("Search Console property")}
            </h3>
            <p className="text-label text-ink-400 mt-0.5 max-w-[36rem] break-words">
              {t(
                "Used automatically when a report omits site_url. Other accessible properties on this account can still be queried by name.",
              )}
            </p>
          </div>
          <div className="conn-target-actions">
            {!loading && !error && canWrite && selected !== null && (
              <Button variant="ghost" size="sm" onClick={clearDefault} disabled={saving}>
                {t("Clear default")}
              </Button>
            )}
            <Button
              variant="ghost"
              size="sm"
              onClick={() => setReload((value) => value + 1)}
              loading={loading}
              disabled={saving}
              icon={<IconRefresh />}
            >
              {t("Refresh")}
            </Button>
          </div>
        </div>

        <div className="conn-inline-status">
          <span className="flex flex-wrap items-center gap-1.5 min-w-0">
            <span className={`chip ${selected ? "conn-chip-accent" : "conn-chip-muted"}`}>
              {selected ? <IconCheck size={11} /> : <IconPin size={11} />}
              {selected ? t("Default") : t("No default")}
            </span>
            {selected ? (
              <code className="num text-ink-200 break-all min-w-0">{selected}</code>
            ) : (
              <span className="text-ink-400">{t("No default property")}</span>
            )}
          </span>
          <span className="break-words">
            {selected
              ? t("Used when site_url is omitted")
              : t("Optional — reports can name any accessible property")}
          </span>
        </div>

        {loading && (
          <div className="grid gap-1.5" aria-label={t("Loading properties")} aria-busy="true">
            {[0, 1, 2].map((index) => (
              <div key={index} className="conn-skeleton animate-pulse" />
            ))}
          </div>
        )}

        {!loading && error && (
          <div className="conn-alert" role="alert">
            <p className="text-label text-ink-200 break-words">{t(error)}</p>
            <Button
              variant="secondary"
              size="sm"
              className="mt-2"
              onClick={() => setReload((value) => value + 1)}
              icon={<IconRefresh />}
            >
              {t("Try again")}
            </Button>
          </div>
        )}

        {!loading && !error && sites !== null && sites.length === 0 && (
          <div className="conn-empty-card">
            <p className="text-label text-ink-200 font-medium">{t("No properties found")}</p>
            <p className="text-label text-ink-400 mt-1 break-words">
              {t(
                "This account has no Search Console property it can read. Add the account to a property in Google Search Console, then refresh.",
              )}
            </p>
            <Button
              variant="secondary"
              size="sm"
              className="mt-2"
              onClick={() => setReload((value) => value + 1)}
              icon={<IconRefresh />}
            >
              {t("Refresh")}
            </Button>
          </div>
        )}

        {!loading && !error && sites !== null && sites.length > 4 && (
          <div className="conn-filter-row">
            <label htmlFor={filterId} className="sr-only">
              {t("Filter properties")}
            </label>
            <input
              id={filterId}
              type="search"
              value={filter}
              onChange={(event) => setFilter(event.target.value)}
              placeholder={t("Filter properties…")}
              className="conn-filter-input"
            />
            {normalizedFilter && (
              <span className="text-micro text-ink-500 shrink-0">
                {t("Showing {shown} of {total}")
                  .replace("{shown}", String(visibleSites.length))
                  .replace("{total}", String(sites.length))}
              </span>
            )}
          </div>
        )}

        {!loading && !error && sites !== null && sites.length > 0 && visibleSites.length === 0 && (
          <p className="text-label text-ink-400">{t("No matching properties.")}</p>
        )}

        {!loading && !error && sites !== null && visibleSites.length > 0 && (
          <div
            className="conn-asset-list"
            role="radiogroup"
            aria-labelledby={headingId}
            aria-label={t("Search Console properties")}
          >
            {visibleSites.map((site, index) => {
              const usable = SITE_SELECTABLE[site.permission_level] === true;
              const checked = draft === site.site_url;
              const isDefault = selected === site.site_url;
              const isRestricted = site.permission_level === "siteRestrictedUser";
              const inputId = `${headingId}-site-${index}`;
              return (
                <label
                  key={site.site_url}
                  htmlFor={inputId}
                  className="conn-asset-row"
                  data-selected={checked ? "true" : "false"}
                  data-disabled={!usable || !canWrite || saving ? "true" : "false"}
                >
                  <input
                    id={inputId}
                    type="radio"
                    name={`${headingId}-property`}
                    value={site.site_url}
                    checked={checked}
                    disabled={!usable || !canWrite || saving}
                    onChange={() => {
                      setDraft(site.site_url);
                      setActionError(null);
                      setNote(null);
                    }}
                  />
                  <span className="conn-asset-main">
                    <span className="conn-asset-name" title={site.site_url}>
                      {site.site_url}
                    </span>
                    <span className="conn-asset-meta">
                      {t(siteKind(site.site_url))}
                      {!usable ? ` · ${t("Verified access required")}` : ""}
                    </span>
                  </span>
                  {isDefault && (
                    <span className="chip conn-chip-accent shrink-0">{t("Default")}</span>
                  )}
                  {isRestricted && (
                    <span className="chip conn-chip-muted shrink-0">
                      {t(sitePermissionLabel(site.permission_level))}
                    </span>
                  )}
                  {!usable && (
                    <span className="chip conn-chip-warn shrink-0" title={t("Verified access required")}>
                      <IconLock size={11} />
                      {t(sitePermissionLabel(site.permission_level))}
                    </span>
                  )}
                </label>
              );
            })}
          </div>
        )}

        {!loading && !error && restrictedOnly && (
          <p className="flex items-start gap-1.5 text-label text-warn break-words" role="status">
            <IconLock className="mt-0.5 shrink-0" />
            <span>
              {t(
                "No property can be set as default. Every property on this account is unverified; verify ownership or access in Google Search Console, then refresh.",
              )}
            </span>
          </p>
        )}

        {!loading && !error && canWrite && changed && (
          <div className="conn-save-bar">
            <span className="conn-save-copy">
              <strong>{t("Unsaved default")}:</strong>{" "}
              <code className="num">{draft}</code>
            </span>
            <div className="conn-save-btns">
              <Button
                variant="ghost"
                size="sm"
                onClick={() => {
                  setDraft(selected);
                  setActionError(null);
                  setNote(null);
                }}
                disabled={saving}
              >
                {t("Cancel")}
              </Button>
              <Button variant="primary" size="sm" onClick={save} loading={saving}>
                {t("Set default")}
              </Button>
            </div>
          </div>
        )}

        {!loading && !error && canWrite && !changed && selectableSites.length > 0 && selected === null && (
          <p className="text-micro text-ink-500 break-words">
            {t("Select a property above to set a default.")}
          </p>
        )}

        {!loading && !error && !canWrite && selectableSites.length > 0 && (
          <p className="text-micro text-ink-500">
            {t("Only the workspace owner can change the default property.")}
          </p>
        )}

        {actionError && (
          <p className="conn-alert text-label text-ink-200 break-words" role="alert">
            {t(actionError)}
          </p>
        )}

        {note && (
          <p className="flex items-start gap-1.5 text-label text-accent break-words" role="status">
            <IconCheck className="mt-0.5 shrink-0" />
            <span>{note}</span>
          </p>
        )}

        <p className="flex items-start gap-1.5 text-micro text-ink-500 break-words">
          <IconLock className="mt-0.5 shrink-0" />
          <span>
            {t(
              "Verified properties (Owner, Full access, Restricted) can be set as default. Refreshing reads the provider; it sends no report and makes no change.",
            )}
          </span>
        </p>
      </div>
    </section>
  );
}
