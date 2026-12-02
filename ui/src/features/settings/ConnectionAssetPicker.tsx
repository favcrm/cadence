import { useEffect, useId, useState } from "react";
import { api, ApiError } from "../../lib/api";
import { useTranslate } from "../../lib/locale";
import type { Connection, ConnectionAsset } from "../../lib/types";
import Button from "../../ui/Button";
import { IconCheck, IconLock, IconPin, IconRefresh } from "../../ui/icons";

export type AssetPinningProvider = "metaads" | "googleads";

export function isAssetPinningProvider(provider: string): provider is AssetPinningProvider {
  return provider === "metaads" || provider === "googleads";
}

interface ProviderCopy {
  heading: string;
  subtitle: string;
  pinnedFooter: string;
  unpinnedFooter: string;
  unpinnedLabel: string;
  emptyHeading: string;
  emptyDetail: string;
  restrictedNote: string;
  radioLabel: string;
  loadingLabel: string;
  pinButton: string;
  selectPrompt: string;
  changedHint: string;
  unchangedHint: string;
  footerLock: string;
  loadError: string;
  saveError: string;
  successPrefix: string;
}

const PROVIDER_COPY: Record<AssetPinningProvider, ProviderCopy> = {
  metaads: {
    heading: "Meta ad account",
    subtitle: "Ad tools and spend mutations target one pinned Meta ad account for this connection.",
    pinnedFooter: "Used by Meta Ads tools",
    unpinnedFooter: "Ad spend mutations stay blocked until an ad account is pinned",
    unpinnedLabel: "No ad account pinned",
    emptyHeading: "No Meta ad accounts found",
    emptyDetail:
      "This Meta account has no accessible ad accounts yet. Grant ad account access in Meta Business Manager, then refresh.",
    restrictedNote:
      "No ad account can be pinned. Every returned ad account is marked inactive or unselectable.",
    radioLabel: "Meta ad accounts",
    loadingLabel: "Loading ad accounts",
    pinButton: "Pin ad account",
    selectPrompt: "Select an ad account above to pin.",
    changedHint:
      "Pin applies to Meta Ads tools and spend effects for this connection; it does not change Meta Ads.",
    unchangedHint: "This ad account is already pinned.",
    footerLock:
      "Only active selectable ad accounts can be pinned. Refreshing reads the provider and makes no change.",
    loadError: "The Meta ad account list is unavailable.",
    saveError: "The Meta ad account could not be pinned.",
    successPrefix: "Pinned. Meta Ads tools for this connection now use",
  },
  googleads: {
    heading: "Google Ads customer",
    subtitle: "Ad tools and spend mutations target one pinned Google Ads customer ID for this connection.",
    pinnedFooter: "Used by Google Ads tools",
    unpinnedFooter: "Ad spend mutations stay blocked until a customer ID is pinned",
    unpinnedLabel: "No customer pinned",
    emptyHeading: "No Google Ads customers found",
    emptyDetail:
      "This Google Ads connection returned no accessible customer accounts. Check Google Ads access, then refresh.",
    restrictedNote:
      "No customer ID can be pinned. Every returned customer is marked unselectable.",
    radioLabel: "Google Ads customers",
    loadingLabel: "Loading customers",
    pinButton: "Pin customer",
    selectPrompt: "Select a customer ID above to pin.",
    changedHint:
      "Pin applies to Google Ads tools and spend effects for this connection; it does not change Google Ads.",
    unchangedHint: "This customer ID is already pinned.",
    footerLock:
      "Only accessible selectable customer IDs can be pinned. Refreshing reads the provider and makes no change.",
    loadError: "The Google Ads customer list is unavailable.",
    saveError: "The Google Ads customer could not be pinned.",
    successPrefix: "Pinned. Google Ads tools for this connection now use",
  },
};

function normalizeAssetComparison(provider: AssetPinningProvider, value: string): string {
  return provider === "googleads" ? value.trim().replaceAll("-", "") : value.trim();
}

function sameAssetValue(provider: AssetPinningProvider, a: string | null, b: string | null): boolean {
  if (a === null || b === null) return false;
  return normalizeAssetComparison(provider, a) === normalizeAssetComparison(provider, b);
}

function formatPermission(permission: string): string {
  const cleaned = permission.trim().replace(/[_-]+/g, " ");
  if (!cleaned) return "Unknown";
  return cleaned.charAt(0).toUpperCase() + cleaned.slice(1);
}

function formatPinnedAsset(label: string | null, value: string): string {
  return label && label !== value ? `${label} (${value})` : value;
}

/**
 * Self-serve execution-target picker for hosted Meta Ads and Google Ads connections.
 * Lists live accounts/customers via `GET /api/connections/:id/assets` and pins one at
 * connection level via `POST /api/connections/:id/asset`.
 */
export function ConnectionAssetPicker({
  row,
  provider,
  canWrite,
  onSelectedChange,
}: {
  row: Connection;
  provider: AssetPinningProvider;
  canWrite: boolean;
  onSelectedChange?: (pinnedDisplay: string | null) => void;
}) {
  const t = useTranslate();
  const headingId = useId();
  const filterId = useId();
  const copy = PROVIDER_COPY[provider];

  const [assets, setAssets] = useState<ConnectionAsset[] | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [pinnedLabel, setPinnedLabel] = useState<string | null>(null);
  const [draft, setDraft] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [reload, setReload] = useState(0);

  useEffect(() => {
    let alive = true;
    setLoading(true);
    setError(null);
    setNote(null);
    setAssets(null);
    setSelected(null);
    setPinnedLabel(null);
    setDraft(null);
    setFilter("");
    api
      .connectionAssets(row.id)
      .then((reply) => {
        if (!alive) return;
        setAssets(reply.assets);
        setSelected(reply.selected);
        setDraft(reply.selected);
        const match = reply.selected
          ? reply.assets.find((entry) => sameAssetValue(provider, entry.value, reply.selected))
          : undefined;
        setPinnedLabel(match?.label ?? null);
        onSelectedChange?.(match?.label ?? reply.selected ?? null);
      })
      .catch((e: unknown) => {
        if (!alive) return;
        setError(e instanceof ApiError && e.message ? e.message : copy.loadError);
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [row.id, reload, provider, copy.loadError]);

  const selectableAssets = (assets ?? []).filter((asset) => asset.selectable);
  const restrictedOnly = assets !== null && assets.length > 0 && selectableAssets.length === 0;
  const changed = draft !== null && !sameAssetValue(provider, draft, selected);
  const showFilter = assets !== null && assets.length > 8;
  const query = filter.trim().toLowerCase();
  const visibleAssets =
    assets === null
      ? []
      : query === ""
        ? assets
        : assets.filter(
            (asset) =>
              asset.label.toLowerCase().includes(query) ||
              asset.value.toLowerCase().includes(query) ||
              normalizeAssetComparison(provider, asset.value).toLowerCase().includes(query),
          );

  const save = () => {
    if (!draft || !changed || saving) return;
    setSaving(true);
    setError(null);
    setNote(null);
    api
      .connectionSelectAsset(row.id, { value: draft })
      .then((reply) => {
        setSelected(reply.asset.value);
        setPinnedLabel(reply.asset.label);
        setDraft(reply.asset.value);
        onSelectedChange?.(reply.asset.label || reply.asset.value);
        setNote(`${copy.successPrefix} ${formatPinnedAsset(reply.asset.label, reply.asset.value)}.`);
      })
      .catch((e: unknown) => {
        setError(e instanceof ApiError && e.message ? e.message : copy.saveError);
      })
      .finally(() => setSaving(false));
  };

  const draftAsset = draft
    ? assets?.find((entry) => sameAssetValue(provider, entry.value, draft))
    : undefined;

  return (
    <section className="conn-section" aria-labelledby={headingId}>
      <div className="slabel">{t("Execution target")}</div>
      <div className="conn-group">
        <div className="conn-target-head">
          <div className="min-w-0 flex-1">
            <h3 id={headingId} className="text-cardtitle font-medium text-ink-100">
              {t(copy.heading)}
            </h3>
            <p className="text-label text-ink-400 mt-0.5 max-w-[36rem] break-words">{t(copy.subtitle)}</p>
          </div>
          <div className="conn-target-actions">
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
              {selected ? t("Pinned") : t("Not pinned")}
            </span>
            {selected ? (
              <span className="flex flex-wrap items-center gap-1.5 min-w-0 text-ink-200">
                {pinnedLabel && pinnedLabel !== selected && (
                  <span className="font-medium break-words">{pinnedLabel}</span>
                )}
                <code className="num break-all min-w-0">{selected}</code>
              </span>
            ) : (
              <span className="text-ink-400">{t(copy.unpinnedLabel)}</span>
            )}
          </span>
          <span className="break-words">
            {selected ? t(copy.pinnedFooter) : t(copy.unpinnedFooter)}
          </span>
        </div>

        {loading && (
          <div className="grid gap-1.5" aria-label={t(copy.loadingLabel)} aria-busy="true">
            {[0, 1, 2].map((index) => (
              <div key={index} className="h-11 rounded-md bg-ink-800/50 animate-pulse" />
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

        {!loading && !error && assets !== null && assets.length === 0 && (
          <div className="conn-empty-card">
            <p className="text-label text-ink-200 font-medium">{t(copy.emptyHeading)}</p>
            <p className="text-label text-ink-400 mt-1 break-words">{t(copy.emptyDetail)}</p>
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

        {!loading && !error && showFilter && (
          <div className="conn-filter-row">
            <label htmlFor={filterId} className="sr-only">
              {t("Filter accounts by name or ID")}
            </label>
            <input
              id={filterId}
              type="search"
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
              placeholder={t("Filter accounts by name or ID…")}
              className="conn-filter-input"
            />
            <span className="text-micro text-ink-500 shrink-0">
              {t("Showing {shown} of {total}")
                .replace("{shown}", () => String(visibleAssets.length))
                .replace("{total}", () => String(assets.length))}
            </span>
          </div>
        )}

        {!loading && !error && assets !== null && assets.length > 0 && visibleAssets.length === 0 && (
          <p className="text-label text-ink-400 break-words">
            {t("No matching accounts for this filter.")}
          </p>
        )}

        {!loading && !error && visibleAssets.length > 0 && (
          <div
            className="conn-asset-list"
            role="radiogroup"
            aria-labelledby={headingId}
            aria-label={t(copy.radioLabel)}
          >
            {visibleAssets.map((asset, index) => {
              const usable = asset.selectable;
              const checked = sameAssetValue(provider, draft, asset.value);
              const isPinned = sameAssetValue(provider, selected, asset.value);
              const inputId = `${headingId}-asset-${index}`;
              const metaParts = [
                asset.label !== asset.value ? asset.value : null,
                asset.currency,
                asset.timezone,
                usable ? null : t("Unavailable to pin"),
              ].filter(Boolean);
              return (
                <label
                  key={asset.value}
                  htmlFor={inputId}
                  className="conn-asset-row"
                  data-selected={checked ? "true" : "false"}
                  data-disabled={!usable || !canWrite || saving ? "true" : "false"}
                >
                  <input
                    id={inputId}
                    type="radio"
                    name={`${headingId}-asset`}
                    value={asset.value}
                    checked={checked}
                    disabled={!usable || !canWrite || saving}
                    onChange={() => {
                      setDraft(asset.value);
                      setNote(null);
                    }}
                  />
                  <span className="conn-asset-main">
                    <span className="conn-asset-title">{asset.label}</span>
                    {metaParts.length > 0 && (
                      <span className="conn-asset-meta">{metaParts.join(" · ")}</span>
                    )}
                  </span>
                  {isPinned && (
                    <span className="chip conn-chip-accent shrink-0">{t("Pinned")}</span>
                  )}
                  {!usable && (
                    <span className="chip conn-chip-muted shrink-0">
                      {t(formatPermission(asset.permission))}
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
            <span>{t(copy.restrictedNote)}</span>
          </p>
        )}

        {!loading && !error && canWrite && changed && (
          <div className="conn-save-bar">
            <span className="conn-save-copy">
              <strong>{t("Unsaved selection")}:</strong>{" "}
              <code className="num">{draftAsset ? formatPinnedAsset(draftAsset.label, draftAsset.value) : draft}</code>
            </span>
            <div className="conn-save-btns">
              <Button
                variant="ghost"
                size="sm"
                onClick={() => {
                  setDraft(selected);
                  setNote(null);
                }}
                disabled={saving}
              >
                {t("Cancel")}
              </Button>
              <Button variant="primary" size="sm" onClick={save} loading={saving}>
                {t(copy.pinButton)}
              </Button>
            </div>
          </div>
        )}

        {!loading && !error && canWrite && !changed && selectableAssets.length > 0 && selected === null && (
          <p className="text-micro text-ink-500 break-words">{t(copy.selectPrompt)}</p>
        )}

        {!loading && !error && !canWrite && selectableAssets.length > 0 && (
          <p className="text-micro text-ink-500">
            {t("Only the workspace owner can pin an account.")}
          </p>
        )}

        {note && (
          <p className="flex items-start gap-1.5 text-label text-accent break-words" role="status">
            <IconCheck className="mt-0.5 shrink-0" />
            <span>{t(note)}</span>
          </p>
        )}

        <p className="flex items-start gap-1.5 text-micro text-ink-500 break-words">
          <IconLock className="mt-0.5 shrink-0" />
          <span>{t(copy.footerLock)}</span>
        </p>
      </div>
    </section>
  );
}
