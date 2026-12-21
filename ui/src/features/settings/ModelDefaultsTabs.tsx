import type { KeyboardEvent } from "react";
import Button from "../../ui/Button";
import { useTranslate } from "../../lib/locale";
import { ago, fileBadge, SCOPES, servesOf } from "./modelDefaultsModel";
import type {
  AgentCatalog,
  AgentProvider,
  AgentScope,
  AgentSettingsConfig,
  AgentSettingsObservations,
  AgentSettingsSnapshot,
} from "../../lib/types";

function activate(event: KeyboardEvent, run: () => void) {
  if (event.key === "Enter" || event.key === " ") {
    event.preventDefault();
    run();
  }
}

interface HarnessesTabProps {
  draft: AgentSettingsConfig;
  observations: AgentSettingsObservations;
  frozen: boolean;
  onAdd: () => void;
  onSelect: (id: string) => void;
}

export function HarnessesTab({ draft, observations, frozen, onAdd, onSelect }: HarnessesTabProps) {
  const t = useTranslate();
  return (
    <div>
      <div className="card">
        {draft.harnesses.map((harness) => {
          const observed = observations.harnesses[harness.id];
          const version = observed?.version ? `${harness.cli} ${observed.version}` : harness.cli;
          const installed = observed?.installed === true ? `${observed.live} live` : observed?.installed === false ? "not installed" : "unknown";
          return (
            <div key={harness.id} className="hrow" role="button" tabIndex={0} aria-label={`Edit harness ${harness.label || harness.id}`} onClick={() => onSelect(harness.id)} onKeyDown={(event) => activate(event, () => onSelect(harness.id))}>
              <div className="hname"><b>{harness.label || harness.id}</b><span>{version}</span></div>
              <div className="hnote">{harness.note}</div>
              <div className="hmodels">{servesOf(draft, harness)}</div>
              <div className="hlive">{installed}</div>
            </div>
          );
        })}
        {draft.harnesses.length === 0 && (
          <div className="emptyrow"><span>{t("No harnesses yet.")}</span><Button size="sm" disabled={frozen} onClick={onAdd}>{t("Add harness")}</Button></div>
        )}
      </div>
    </div>
  );
}

interface ProfilesTabProps {
  draft: AgentSettingsConfig;
  observations: AgentSettingsObservations;
  saved: AgentSettingsSnapshot | null;
  frozen: boolean;
  dirty: boolean;
  syncBusy: boolean;
  onAdd: () => void;
  onEdit: (id: string) => void;
  onSync: (profileId: string) => void;
  onPreview: (profileId: string, harnessId: string) => void;
}

export function ProfilesTab({
  draft,
  observations,
  saved,
  frozen,
  dirty,
  syncBusy,
  onAdd,
  onEdit,
  onSync,
  onPreview,
}: ProfilesTabProps) {
  const t = useTranslate();
  return (
    <div>
      <div className="card">
        {draft.profiles.map((profile) => {
          const observed = observations.profiles[profile.id];
          const badge = fileBadge(observed?.files);
          return (
            <div key={profile.id} className="prow" role="button" tabIndex={0} aria-label={`Edit profile ${profile.id}`} onClick={() => onEdit(profile.id)} onKeyDown={(event) => activate(event, () => onEdit(profile.id))}>
              <div className="pname">
                <b>{profile.id} {observed?.version ? <span className="vtag">v{observed.version}</span> : <span className="vtag">unsaved</span>}</b>
                <span>{profile.job}</span>
              </div>
              <div className="pmodel">{profile.model === "inherit" ? "inherit → role default" : profile.model}</div>
              <div className="pfiles"><span className={`badge ${badge.cls}`}>{badge.text}</span></div>
              <div className="pact">
                <Button size="sm" disabled={frozen || dirty || syncBusy} title={dirty ? "Save before sync" : undefined} onClick={(event) => { event.stopPropagation(); onSync(profile.id); }}>Sync</Button>
                <Button size="sm" disabled={!saved?.config.profiles.length || dirty} title={dirty ? "Save before preview" : undefined} onClick={(event) => { event.stopPropagation(); onPreview(profile.id, saved?.config.harnesses[0]?.id || ""); }}>Launch</Button>
              </div>
            </div>
          );
        })}
        {draft.profiles.length === 0 && (
          <div className="emptyrow"><span>{t("No profiles yet.")}</span><Button size="sm" disabled={frozen} onClick={onAdd}>{t("Add profile")}</Button></div>
        )}
      </div>
    </div>
  );
}

interface ModelsTabProps {
  draft: AgentSettingsConfig;
  observations: AgentSettingsObservations;
  catalogs: Record<string, AgentCatalog>;
  catalogBusy: string | null;
  frozen: boolean;
  onAddProvider: () => void;
  onEditProvider: (id: string) => void;
  onEditModel: (id: string, providerId: string) => void;
  onAddModel: (providerId: string) => void;
  onImportCatalog: (provider: AgentProvider) => void;
  onRefreshCatalog: (providerId: string) => void;
  onEdit: (change: (config: AgentSettingsConfig) => AgentSettingsConfig) => void;
}

export function ModelsTab({
  draft,
  observations,
  catalogs,
  catalogBusy,
  frozen,
  onAddProvider,
  onEditProvider,
  onEditModel,
  onAddModel,
  onImportCatalog,
  onRefreshCatalog,
  onEdit,
}: ModelsTabProps) {
  const t = useTranslate();
  return (
    <div>
      {draft.providers.map((provider) => {
        const models = draft.models.filter((model) => model.provider === provider.id);
        const on = models.filter((model) => !provider.gate || (draft.scope[model.id] ?? "off") !== "off").length;
        const catalog = catalogs[provider.id];
        const fresh = catalog && !catalog.error ? catalog.models.filter((item) => !draft.models.some((model) => model.id === item.id)) : [];
        return (
          <div className="pcard" key={provider.id}>
            <div className="phead" role="button" tabIndex={0} aria-label={`Edit provider ${provider.label}`} onClick={() => onEditProvider(provider.id)} onKeyDown={(event) => activate(event, () => onEditProvider(provider.id))}>
              <b>{provider.label}</b>
              <span className="kind">{provider.kind} · {provider.pin || "no pin"}</span>
              {provider.paid && <span className="badge b-warn">paid</span>}
              <span className="count">{provider.gate ? `${on} of ${models.length} in use` : `${models.length} models`}</span>
              <div className="note">{provider.note}</div>
            </div>
            <div className="catline">
              <span className="src">
                {catalogBusy === provider.id
                  ? "Refreshing catalog…"
                  : catalog?.error
                    ? `catalog failed — ${catalog.error}`
                    : catalog
                      ? `catalog · ${catalog.models.length} models · ${ago(catalog.fetchedAt)} — from ${catalog.source}`
                      : "No catalog yet"}
              </span>
              {fresh.length > 0 && <Button size="sm" disabled={frozen} onClick={() => onImportCatalog(provider)}>Import {fresh.length} new</Button>}
              <Button size="sm" disabled={catalogBusy === provider.id} loading={catalogBusy === provider.id} onClick={() => onRefreshCatalog(provider.id)}>Refresh</Button>
            </div>
            {models.map((model) => {
              const scope = draft.scope[model.id] ?? "off";
              const users = draft.profiles.filter((profile) => profile.model === model.id).map((profile) => profile.id);
              const live = observations.models[model.id]?.live ?? 0;
              return (
                <div key={model.id} className={`mrow${provider.gate && scope === "off" ? " off" : ""}`} role="button" tabIndex={0} aria-label={`Edit model ${model.id}`} onClick={() => onEditModel(model.id, provider.id)} onKeyDown={(event) => activate(event, () => onEditModel(model.id, provider.id))}>
                  <div className="mid">{model.id}</div>
                  <div className="meta">{model.ctx || "ctx unknown"} · out {model.out || "unknown"}{live ? ` · ${live} live` : ""}</div>
                  {provider.gate ? (
                    <select
                      data-scope={scope}
                      aria-label={`Allow list for ${model.id}`}
                      disabled={frozen}
                      value={scope}
                      onClick={(event) => event.stopPropagation()}
                      onKeyDown={(event) => event.stopPropagation()}
                      onChange={(event) => onEdit((config) => ({ ...config, scope: { ...config.scope, [model.id]: event.target.value as AgentScope } }))}
                    >
                      {SCOPES.map(([value, label]) => <option key={value} value={value}>{label}</option>)}
                    </select>
                  ) : <div className="always">always available</div>}
                  <div className="use">{users.length ? `used by ${users.join(", ")}` : "—"}</div>
                </div>
              );
            })}
            <div className="addrow">
              <Button size="sm" disabled={frozen} onClick={() => onAddModel(provider.id)}>+ Add model</Button>
            </div>
          </div>
        );
      })}
      {draft.providers.length === 0 && (
        <div className="emptyrow"><span>{t("No providers yet.")}</span><Button size="sm" disabled={frozen} onClick={onAddProvider}>{t("Add provider")}</Button></div>
      )}
      <details className="card pins">
        <summary>{t("Pinned Pi extensions")} — {draft.pins.length} {t("pinned")}</summary>
        {draft.pins.map((pin, index) => (
          <div className="pinrow" key={`${pin.pkg}-${index}`}>
            <input className="pkg" aria-label="Package" disabled={frozen} value={pin.pkg} onChange={(event) => onEdit((config) => ({ ...config, pins: config.pins.map((item, itemIndex) => itemIndex === index ? { ...item, pkg: event.target.value } : item) }))} />
            <input className="ver" aria-label="Pinned version" disabled={frozen} value={pin.pinned} onChange={(event) => onEdit((config) => ({ ...config, pins: config.pins.map((item, itemIndex) => itemIndex === index ? { ...item, pinned: event.target.value } : item) }))} />
            <span className="path">Install path not reported</span>
            <Button size="sm" variant="danger" disabled={frozen} onClick={() => onEdit((config) => ({ ...config, pins: config.pins.filter((_, itemIndex) => itemIndex !== index) }))}>Remove</Button>
          </div>
        ))}
        {draft.pins.length === 0 && <p className="hint">No package pins.</p>}
        <div className="addrow"><Button size="sm" disabled={frozen} onClick={() => onEdit((config) => ({ ...config, pins: [...config.pins, { pkg: "", pinned: "" }] }))}>Add pin</Button></div>
      </details>
    </div>
  );
}
