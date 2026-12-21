import type { ReactNode } from "react";
import Button from "../../ui/Button";
import { ago, fact, KINDS, SCOPES, slug } from "./modelDefaultsModel";
import { HelpHint, ModelIdCombo } from "./ModelIdCombo";
import type {
  AgentCatalog,
  AgentHarness,
  AgentModel,
  AgentProvider,
  AgentProviderKind,
  AgentScope,
  AgentSettingsConfig,
  AgentSettingsObservations,
} from "../../lib/types";

export type CatalogDrawer =
  | { kind: "harness"; id: string | null }
  | { kind: "provider"; id: string | null }
  | { kind: "model"; id: string | null; providerId: string; idDraft?: string };

export function field(label: string, node: ReactNode, hint?: string) {
  return <div className="fld"><label className="field-control"><span className="slabel">{label}</span>{node}</label>{hint && <HelpHint text={hint} label={`About ${label}`} />}</div>;
}

interface CatalogDrawerContentProps {
  drawer: CatalogDrawer;
  draft: AgentSettingsConfig;
  observations: AgentSettingsObservations;
  catalogs: Record<string, AgentCatalog>;
  catalogBusy: string | null;
  frozen: boolean;
  pendingHarness: AgentHarness | null;
  pendingProvider: AgentProvider | null;
  pendingModel: AgentModel | null;
  setPendingHarness: (value: AgentHarness | null) => void;
  setPendingProvider: (value: AgentProvider | null) => void;
  setPendingModel: (value: AgentModel | null) => void;
  setDrawer: (drawer: CatalogDrawer) => void;
  edit: (change: (config: AgentSettingsConfig) => AgentSettingsConfig) => void;
  setNote: (message: string) => void;
  closeDrawer: () => void;
  refreshCatalog: (provider: string) => Promise<void>;
  removeHarness: (id: string) => void;
  removeProvider: (id: string) => void;
  removeModel: (id: string) => void;
}

export function renderCatalogDrawerContent({
  drawer,
  draft,
  observations,
  catalogs,
  catalogBusy,
  frozen,
  pendingHarness,
  pendingProvider,
  pendingModel,
  setPendingHarness,
  setPendingProvider,
  setPendingModel,
  setDrawer,
  edit,
  setNote,
  closeDrawer,
  refreshCatalog,
  removeHarness,
  removeProvider,
  removeModel,
}: CatalogDrawerContentProps): { kicker: string; title: string; body: ReactNode } {
  if (drawer.kind === "harness") {
    const existing = drawer.id ? draft.harnesses.find((item) => item.id === drawer.id) : null;
    const harness = existing ?? pendingHarness ?? { id: "", label: "", cli: "", note: "" };
    const observed = existing ? observations.harnesses[existing.id] : undefined;
    const kicker = existing ? "harness" : "new harness";
    const title = existing ? existing.label || existing.id : "Add a harness";
    const set = (patch: Partial<AgentHarness>) => {
      if (existing) edit((config) => ({ ...config, harnesses: config.harnesses.map((item) => item.id === existing.id ? { ...item, ...patch } : item) }));
      else setPendingHarness({ ...harness, ...patch });
    };
    return {
      kicker,
      title,
      body: (
        <>
          <section className="dsec"><div className="dtitle">Identity</div><div className="dinn">
            <div className="grid2">
              {field("label", <input disabled={frozen} value={harness.label} onChange={(event) => set({ label: event.target.value })} />)}
              {field("CLI", <input disabled={frozen} value={harness.cli} onChange={(event) => set({ cli: event.target.value })} />)}
            </div>
            {!existing && field("id", <input disabled={frozen} value={harness.id} placeholder="pi" onChange={(event) => set({ id: event.target.value })} />, "Registered adapter ID, independent of the display label.")}
            <div className="vrow"><span>on this host</span><span className={`badge ${observed?.installed ? "b-ok" : "plain"}`}>{observed?.installed === true ? `installed · ${observed.live} live` : observed?.installed === false ? "not installed" : "unknown"}{observed?.version ? ` · ${observed.version}` : ""}</span></div>
          </div></section>
          <section className="dsec"><div className="dinn">
            {field("note", <textarea disabled={frozen} value={harness.note} onChange={(event) => set({ note: event.target.value })} />)}
          </div></section>
          <div className="dact">
            <Button size="sm" variant="primary" disabled={frozen} onClick={() => {
              if (existing) { closeDrawer(); return; }
              const id = slug(harness.id || harness.label);
              if (!id) { setNote("A harness needs an id."); return; }
              edit((config) => ({ ...config, harnesses: [...config.harnesses, { ...harness, id }] }));
              setNote(`${harness.label || id} added to the draft.`);
              closeDrawer();
            }}>{existing ? "Save harness" : "Add harness"}</Button>
            {existing && <Button size="sm" variant="danger" disabled={frozen} onClick={() => removeHarness(existing.id)}>Remove</Button>}
          </div>
        </>
      ),
    };
  }

  if (drawer.kind === "provider") {
    const existing = drawer.id ? draft.providers.find((item) => item.id === drawer.id) : null;
    const provider = existing ?? pendingProvider ?? { id: "", label: "", kind: "Pi extension" as const, pin: "", gate: true, paid: false, note: "" };
    const kicker = existing ? "provider" : "new provider";
    const title = existing ? existing.label || existing.id : "Add a provider";
    const set = (patch: Partial<AgentProvider>) => {
      const next = { ...provider, ...patch };
      if (next.kind === "native CLI") next.gate = false;
      if (existing) edit((config) => ({ ...config, providers: config.providers.map((item) => item.id === existing.id ? next : item) }));
      else setPendingProvider(next);
    };
    return {
      kicker,
      title,
      body: (
        <>
          <section className="dsec"><div className="dtitle">Provider</div><div className="dinn">
            <div className="grid2">
              {field("label", <input disabled={frozen} value={provider.label} onChange={(event) => set({ label: event.target.value })} />)}
              {field("kind", <select disabled={frozen} value={provider.kind} onChange={(event) => set({ kind: event.target.value as AgentProviderKind })}>{KINDS.map((kind) => <option key={kind}>{kind}</option>)}</select>)}
            </div>
            {!existing && field("id", <input disabled={frozen} value={provider.id} onChange={(event) => set({ id: event.target.value })} />, "Provider ID used by model names and the adapter registry.")}
            {field("pin (extension package@version, or CLI version)", <input disabled={frozen} value={provider.pin} placeholder="pi-opencode-go 1.3.0" onChange={(event) => set({ pin: event.target.value })} />)}
            <div className="grid2">
              <label className="check"><input type="checkbox" disabled={frozen || provider.kind !== "Pi extension"} checked={provider.gate} onChange={(event) => set({ gate: event.target.checked })} /><span>gated by the allow list</span></label>
              <label className="check"><input type="checkbox" disabled={frozen} checked={provider.paid} onChange={(event) => set({ paid: event.target.checked })} /><span>paid (excluded for workers by default)</span></label>
            </div>
            {field("note", <textarea disabled={frozen} value={provider.note} onChange={(event) => set({ note: event.target.value })} />)}
          </div></section>
          <div className="dact">
            <Button size="sm" variant="primary" disabled={frozen} onClick={() => {
              if (existing) { closeDrawer(); return; }
              const id = slug(provider.id || provider.label);
              if (!id) { setNote("A provider needs an id."); return; }
              const next = { ...provider, id, gate: provider.kind === "native CLI" ? false : provider.gate };
              edit((config) => ({ ...config, providers: [...config.providers, next] }));
              setNote(`${next.label || id} added · add its models next`);
              closeDrawer();
            }}>{existing ? "Save provider" : "Add provider"}</Button>
            {existing && <Button size="sm" variant="danger" disabled={frozen} onClick={() => removeProvider(existing.id)}>Remove</Button>}
          </div>
        </>
      ),
    };
  }

  const existing = drawer.id ? draft.models.find((item) => item.id === drawer.id) : null;
  const model = existing ?? pendingModel ?? { id: "", provider: drawer.providerId, ctx: "", out: "", thinking: null, images: null };
  const provider = draft.providers.find((item) => item.id === model.provider);
  const catalog = catalogs[model.provider];
  const kicker = existing ? "model" : "new model";
  const title = existing ? existing.id : `Add a model to ${provider?.label || model.provider}`;
  const set = (patch: Partial<AgentModel>) => {
    if (existing) {
      const nextId = patch.id?.trim() ?? existing.id;
      if (patch.id !== undefined && (!nextId || draft.models.some((item) => item.id === nextId && item !== existing))) {
        setDrawer({ ...drawer, idDraft: patch.id });
        return;
      }
      edit((config) => {
        const models = config.models.map((item) => item.id === existing.id ? { ...item, ...patch, id: nextId } : item);
        if (nextId === existing.id) return { ...config, models };
        const scope = { ...config.scope };
        const previousScope = scope[existing.id];
        delete scope[existing.id];
        if (previousScope !== undefined) scope[nextId] = previousScope;
        return {
          ...config,
          models,
          scope,
          profiles: config.profiles.map((profile) => profile.model === existing.id ? { ...profile, model: nextId } : profile),
          roleDefaults: Object.fromEntries(Object.entries(config.roleDefaults).map(([role, id]) => [role, id === existing.id ? nextId : id])),
        };
      });
      if (patch.id !== undefined) setDrawer({ ...drawer, id: nextId, idDraft: undefined });
    } else setPendingModel({ ...model, ...patch });
  };
  const users = draft.profiles.filter((profile) => profile.model === model.id).map((profile) => profile.id);
  return {
    kicker,
    title,
    body: (
      <>
        <section className="dsec"><div className="dtitle">Model</div><div className="dinn">
          <ModelIdCombo
            value={drawer.idDraft ?? model.id}
            disabled={frozen}
            placeholder={`${model.provider}/model-name`}
            catalog={catalog}
            knownIds={draft.models.map((item) => item.id)}
            onValue={(id) => set({ id })}
            onPick={(hit) => set({ id: hit.id, ctx: hit.ctx, out: hit.out, thinking: hit.thinking, images: hit.images })}
          />
          <div className="dact">
            <span className="ref">{catalog ? `${catalog.source} · ${ago(catalog.fetchedAt)}` : "no catalog for this provider"}{catalog?.error ? ` — ${catalog.error}` : ""}</span>
            <Button size="sm" disabled={catalogBusy === model.provider} loading={catalogBusy === model.provider} onClick={() => void refreshCatalog(model.provider)}>Refresh</Button>
          </div>
          <div className="grid2">
            {field("context", <input data-field="ctx" disabled={frozen} value={model.ctx} placeholder="262K" onChange={(event) => set({ ctx: event.target.value })} />)}
            {field("max out", <input data-field="out" disabled={frozen} value={model.out} placeholder="128K" onChange={(event) => set({ out: event.target.value })} />)}
          </div>
          <div className="vrow"><span>live agents on it</span><b>{observations.models[model.id]?.live ?? 0}</b></div>
          <div className="grid2">
            {field("thinking", <div>{fact(model.thinking)}</div>)}
            {field("images", <div>{fact(model.images)}</div>)}
          </div>
          {provider?.gate && <div className="grid2">{field("allow list", <select disabled={frozen} value={draft.scope[model.id] ?? "off"} onChange={(event) => edit((config) => ({ ...config, scope: { ...config.scope, [model.id]: event.target.value as AgentScope } }))}>{SCOPES.map(([value, label]) => <option key={value} value={value}>{label}</option>)}</select>)}</div>}
        </div></section>
        {!!users.length && <p className="hint">Used by {users.join(", ")}.</p>}
        {drawer.idDraft !== undefined && <p className="notice bad" role="alert">{drawer.idDraft.trim() ? `Model '${drawer.idDraft}' already exists.` : "Model needs an id."}</p>}
        <div className="dact">
          <Button size="sm" variant="primary" disabled={frozen || drawer.idDraft !== undefined} onClick={() => {
            const id = model.id.trim();
            if (!id) { setNote("A model needs an id."); return; }
            if (!existing && draft.models.some((item) => item.id === id)) { setNote(`${id} already exists`); return; }
            if (!id.includes("/")) setNote(`note: “${id}” has no provider prefix`);
            if (!existing) {
              edit((config) => ({
                ...config,
                models: [...config.models, { ...model, id }],
                scope: provider?.gate ? { ...config.scope, [id]: config.scope[id] ?? "off" } : config.scope,
              }));
              setNote(`${id} added to the draft${provider?.gate ? " as not allowed" : ""}.`);
            }
            closeDrawer();
          }}>{existing ? "Save model" : "Add model"}</Button>
          {existing && <Button size="sm" variant="danger" disabled={frozen} onClick={() => removeModel(existing.id)}>Remove</Button>}
        </div>
      </>
    ),
  };
}
