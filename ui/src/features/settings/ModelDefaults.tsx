import { useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { READ_ONLY_REASON } from "../auth/gate";
import { WriteGate } from "../auth/WriteGate";
import { api, ApiError } from "../../lib/api";
import Button from "../../ui/Button";
import DrawerShell from "../app-shell/shared/DrawerShell";
import { useTranslate } from "../../lib/locale";
import { canonicalJson } from "./modelDefaultsCompare";
import {
  allowed,
  emptyConfig,
  emptyObs,
  normalize,
  problemsOf,
  providerOf,
  ROLES,
  UI_CONFLICT,
  UI_LOAD,
  UI_SAVE,
} from "./modelDefaultsModel";
import { HelpHint } from "./ModelIdCombo";
import { field, renderCatalogDrawerContent, type CatalogDrawer } from "./ModelDefaultsCatalogDrawers";
import { HarnessesTab, ModelsTab, ProfilesTab } from "./ModelDefaultsTabs";
import "./agentsSettings.css";
import type {
  AgentCatalog,
  AgentHarness,
  AgentModel,
  AgentPreviewResult,
  AgentProvider,
  AgentSettingsConfig,
  AgentSettingsObservations,
  AgentSettingsSnapshot,
} from "../../lib/types";

export { ROLES } from "./modelDefaultsModel";

type Tab = "harnesses" | "profiles" | "models";
type Drawer =
  | CatalogDrawer
  | { kind: "profile"; id: string; originId: string; idDraft?: string }
  | { kind: "preview"; profileId: string; harnessId: string };

export default function ModelDefaults() {
  const t = useTranslate();
  const gate = useContext(WriteGate);
  const [tab, setTab] = useState<Tab>("harnesses");
  const [saved, setSaved] = useState<AgentSettingsSnapshot | null>(null);
  const [draft, setDraft] = useState<AgentSettingsConfig>(emptyConfig());
  const [observations, setObservations] = useState<AgentSettingsObservations>(emptyObs());
  const [catalogs, setCatalogs] = useState<Record<string, AgentCatalog>>({});
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [conflict, setConflict] = useState(false);
  const [note, setNote] = useState("");
  const [drawer, setDrawer] = useState<Drawer | null>(null);
  const [pendingHarness, setPendingHarness] = useState<AgentHarness | null>(null);
  const [pendingProvider, setPendingProvider] = useState<AgentProvider | null>(null);
  const [pendingModel, setPendingModel] = useState<AgentModel | null>(null);
  const [catalogBusy, setCatalogBusy] = useState<string | null>(null);
  const [syncBusy, setSyncBusy] = useState(false);
  const [preview, setPreview] = useState<AgentPreviewResult | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);

  function applySnapshot(next: AgentSettingsSnapshot) {
    setSaved(next);
    setDraft(normalize(next.config));
    setObservations(next.observations ?? emptyObs());
    setCatalogs(next.catalogs ?? {});
    setConflict(false);
    setSaveError(null);
    setLoadError(null);
  }

  useEffect(() => {
    let cancel = false;
    setLoading(true);
    api.agentSettings()
      .then((next) => {
        if (!cancel) applySnapshot(next);
      })
      .catch((err) => {
        if (cancel) return;
        setLoadError(err instanceof ApiError ? err.message : UI_LOAD);
      })
      .finally(() => {
        if (!cancel) setLoading(false);
      });
    return () => {
      cancel = true;
    };
  }, []);

  const invalidId = drawer?.kind === "model" || drawer?.kind === "profile" ? drawer.idDraft : undefined;
  const dirty = (saved ? canonicalJson(draft) !== canonicalJson(normalize(saved.config)) : false) || invalidId !== undefined;
  const readOnly = Boolean(saved?.read_only) || gate !== null;
  const issues = useMemo(() => {
    const found = problemsOf(draft);
    if (invalidId !== undefined) {
      const kind = drawer?.kind === "model" ? "Model" : "Profile";
      found.push(invalidId.trim() ? `${kind} '${invalidId}' already exists.` : `${kind} needs an id.`);
    }
    return found;
  }, [draft, invalidId, drawer?.kind]);
  const frozen = !saved || readOnly || saving || loading || syncBusy;

  /** Sections that differ from the saved revision — the dirty chip's count. */
  const changeCount = saved
    ? (["harnesses", "providers", "models", "profiles", "scope", "roleDefaults", "pins"] as const).filter(
        (key) => canonicalJson(draft[key]) !== canonicalJson(normalize(saved.config)[key]),
      ).length + (invalidId !== undefined ? 1 : 0)
    : 0;

  function edit(change: (config: AgentSettingsConfig) => AgentSettingsConfig) {
    setDraft((current) => change(current));
    setSaveError(null);
  }

  function closeDrawer() {
    setDrawer(null);
    setPendingHarness(null);
    setPendingProvider(null);
    setPendingModel(null);
    setPreview(null);
    setPreviewError(null);
  }

  function openNew(kind: Tab) {
    if (frozen) return;
    if (kind === "harnesses") {
      setPendingHarness({ id: "", label: "", cli: "", note: "" });
      setDrawer({ kind: "harness", id: null });
    } else if (kind === "models") {
      setPendingProvider({ id: "", label: "", kind: "Pi extension", pin: "", gate: true, paid: false, note: "" });
      setDrawer({ kind: "provider", id: null });
    } else {
      let taken = 1;
      while (draft.profiles.some((item) => item.id === `new-profile-${taken}`)) taken += 1;
      const id = `new-profile-${taken}`;
      edit((config) => ({
        ...config,
        profiles: [...config.profiles, { id, role: "worker", model: "inherit", job: "" }],
      }));
      setNote(`${id} created · Save writes it to the registry`);
      setDrawer({ kind: "profile", id, originId: id });
    }
  }

  async function reload() {
    setLoading(true);
    try {
      applySnapshot(await api.agentSettings());
    } catch (err) {
      setLoadError(err instanceof ApiError ? err.message : UI_LOAD);
    } finally {
      setLoading(false);
    }
  }

  async function save() {
    if (!saved || frozen || !dirty || issues.length || conflict) return;
    setSaving(true);
    setSaveError(null);
    try {
      const next = await api.saveAgentSettings({ expected_revision: saved.revision, config: draft });
      applySnapshot(next);
      setNote(`saved · revision ${next.revision} · recorded by operator connection`);
    } catch (err) {
      const apiErr = err instanceof ApiError ? err : null;
      if (apiErr?.status === 409) {
        setConflict(true);
        setSaveError(apiErr.message || UI_CONFLICT);
      } else {
        setSaveError(apiErr?.message || UI_SAVE);
      }
    } finally {
      setSaving(false);
    }
  }

  async function refreshCatalog(provider: string) {
    setCatalogBusy(provider);
    try {
      const next = await api.refreshAgentCatalog(provider);
      setCatalogs((current) => ({ ...current, [provider]: next }));
      if (next.error) setNote(next.error);
      else setNote(`Catalog read from ${next.source || provider}.`);
    } catch (err) {
      const message = err instanceof ApiError ? err.message : "Catalog refresh failed.";
      setCatalogs((current) => ({
        ...current,
        [provider]: { source: current[provider]?.source ?? "", fetchedAt: current[provider]?.fetchedAt ?? "", models: current[provider]?.models ?? [], error: message },
      }));
      setNote(message);
    } finally {
      setCatalogBusy(null);
    }
  }

  function importCatalog(provider: AgentProvider) {
    const catalog = catalogs[provider.id];
    if (!catalog || catalog.error) return;
    const fresh = catalog.models.filter((item) => !draft.models.some((model) => model.id === item.id));
    if (!fresh.length) return;
    edit((config) => {
      const models = [...config.models];
      const scope = { ...config.scope };
      for (const item of fresh) {
        models.push({
          id: item.id,
          provider: provider.id,
          ctx: item.ctx,
          out: item.out,
          thinking: item.thinking,
          images: item.images,
        });
        if (provider.gate && !scope[item.id]) scope[item.id] = "off";
      }
      return { ...config, models, scope };
    });
    setNote(`Imported ${fresh.length} into ${provider.label} as not allowed. Enable the ones you want.`);
  }

  async function sync(profile: string | null) {
    if (!saved || dirty || readOnly || syncBusy) return;
    setSyncBusy(true);
    try {
      const result = await api.syncAgentProfiles({ expected_revision: saved.revision, profile });
      applySnapshot(result.snapshot);
      const summary = (result.files ?? []).map((file) => `${file.profile} ${file.path}: ${file.status}`).join(" · ");
      setNote(summary || "Sync finished with no file results.");
    } catch (err) {
      setNote(err instanceof ApiError ? err.message : "Sync failed. Saved files were not changed by the board.");
    } finally {
      setSyncBusy(false);
    }
  }

  useEffect(() => {
    if (drawer?.kind !== "preview" || !saved || dirty) return;
    let cancel = false;
    setPreviewLoading(true);
    setPreview(null);
    setPreviewError(null);
    api.previewAgentLaunch({
      expected_revision: saved.revision,
      profile: drawer.profileId,
      harness: drawer.harnessId,
    })
      .then((result) => {
        if (!cancel) setPreview(result);
      })
      .catch((err) => {
        if (!cancel) setPreviewError(err instanceof ApiError ? err.message : "Preview failed.");
      })
      .finally(() => {
        if (!cancel) setPreviewLoading(false);
      });
    return () => {
      cancel = true;
    };
  }, [drawer, saved, dirty]);

  function refuse(message: string) {
    setNote(message);
  }

  function removeHarness(id: string) {
    const live = observations.harnesses[id]?.live ?? 0;
    if (live > 0) {
      refuse(`“${id}” has ${live} live agent${live === 1 ? "" : "s"}. Removal stays in the draft only after they stop.`);
      return;
    }
    edit((config) => ({ ...config, harnesses: config.harnesses.filter((item) => item.id !== id) }));
    setNote(`${id} removed from the draft.`);
    closeDrawer();
  }

  function removeProvider(id: string) {
    const models = draft.models.filter((item) => item.provider === id);
    const live = models.filter((item) => (observations.models[item.id]?.live ?? 0) > 0);
    const referenced = draft.profiles.filter((profile) => models.some((model) => model.id === profile.model));
    if (live.length || referenced.length) {
      refuse(
        referenced.length
          ? `${id} is still referenced by ${referenced.map((item) => item.id).join(", ")}. Change those profiles first.`
          : `${id} still has live agents. Removal is refused.`,
      );
      return;
    }
    const removed = new Set(models.map((item) => item.id));
    edit((config) => ({
      ...config,
      providers: config.providers.filter((item) => item.id !== id),
      models: config.models.filter((item) => item.provider !== id),
      scope: Object.fromEntries(Object.entries(config.scope).filter(([modelId]) => !removed.has(modelId))) as AgentSettingsConfig["scope"],
    }));
    setNote(`${id} and its models were removed from the draft.`);
    closeDrawer();
  }

  function removeModel(id: string) {
    const users = draft.profiles.filter((profile) => profile.model === id);
    const live = observations.models[id]?.live ?? 0;
    if (users.length || live > 0) {
      refuse(users.length ? `${id} is used by ${users.map((item) => item.id).join(", ")}.` : `${id} has ${live} live agent${live === 1 ? "" : "s"}.`);
      return;
    }
    edit((config) => {
      const scope = { ...config.scope };
      delete scope[id];
      return { ...config, models: config.models.filter((item) => item.id !== id), scope };
    });
    setNote(`${id} removed from the draft.`);
    closeDrawer();
  }

  function removeProfile(id: string, originId = id) {
    const used = observations.profiles[originId]?.usedBy ?? [];
    if (used.length) {
      refuse(`${id} is in use by ${used.join(", ")}. Delete is refused while those references remain.`);
      return;
    }
    edit((config) => ({ ...config, profiles: config.profiles.filter((item) => item.id !== id) }));
    setNote(`${id} removed from the draft. Saved history stays on the server until a successful save.`);
    closeDrawer();
  }

  const help = {
    harnesses: "Harnesses start agents through registered adapters. Installation and versions are read from the host; declaring a harness does not install it.",
    profiles: "Profiles define jobs and models. Save before syncing files or previewing a launch. Managed launches read the registry; generated files are for launches started by hand.",
    models: "Manage providers and their models here. Pi models need allow-list permission; native CLIs do not. Catalog entries are observations, not permission to launch. Package pins do not install packages.",
  }[tab];

  function renderDrawer() {
    if (!drawer) return null;
    let title = "";
    let kicker = "";
    let body: ReactNode = null;
    if (drawer.kind === "harness" || drawer.kind === "provider" || drawer.kind === "model") {
      ({ kicker, title, body } = renderCatalogDrawerContent({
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
      }));
    } else if (drawer.kind === "profile") {
      const profile = draft.profiles.find((item) => item.id === drawer.id);
      if (!profile) {
        body = <p className="hint">This profile is not in the draft.</p>;
      } else {
        const observed = observations.profiles[drawer.originId];
        const resolved = profile.model === "inherit" ? draft.roleDefaults[profile.role] || "" : profile.model;
        const blocked = profile.model !== "inherit" && !allowed(draft, profile.model);
        kicker = observed?.version ? `profile · v${observed.version}` : "profile · unsaved";
        title = profile.id;
        body = (
          <>
            <section className="dsec"><div className="dtitle">Job</div><div className="dinn">
              <div className="grid2">
                {field("name", <input disabled={frozen} value={drawer.idDraft ?? profile.id} onChange={(event) => {
                  const id = event.target.value.toLowerCase().replace(/[^a-z0-9-]/g, "-");
                  if (!id || draft.profiles.some((item) => item.id === id && item !== profile)) {
                    setDrawer({ ...drawer, idDraft: id });
                    return;
                  }
                  edit((config) => ({ ...config, profiles: config.profiles.map((item) => item.id === profile.id ? { ...item, id } : item) }));
                  setDrawer({ ...drawer, id, idDraft: undefined });
                }} />)}
                {field("role", <select disabled={frozen} value={profile.role} onChange={(event) => edit((config) => ({ ...config, profiles: config.profiles.map((item) => item.id === profile.id ? { ...item, role: event.target.value } : item) }))}>{ROLES.map(([value, label]) => <option key={value} value={value}>{label}</option>)}</select>, "The role names the job. It does not grant runtime authority.")}
              </div>
              {field("job description", <textarea disabled={frozen} value={profile.job} onChange={(event) => edit((config) => ({ ...config, profiles: config.profiles.map((item) => item.id === profile.id ? { ...item, job: event.target.value } : item) }))} />, "The agent's instruction at launch, and the body of the generated files.")}
            </div></section>
            <section className="dsec"><div className="dtitle">Model</div><div className="dinn">
              {field("model", <select disabled={frozen} value={profile.model} onChange={(event) => edit((config) => ({ ...config, profiles: config.profiles.map((item) => item.id === profile.id ? { ...item, model: event.target.value } : item) }))}>
                <option value="inherit">inherit → role default ({draft.roleDefaults[profile.role] || "unset"})</option>
                {draft.providers.map((provider) => {
                  const rows = draft.models.filter((model) => model.provider === provider.id);
                  if (!rows.length) return null;
                  return <optgroup key={provider.id} label={provider.label}>{rows.map((model) => <option key={model.id} value={model.id}>{model.id}{model.ctx ? ` · ${model.ctx}` : ""}{allowed(draft, model.id) ? "" : "  — not enabled"}</option>)}</optgroup>;
                })}
              </select>)}
              <div className={`verdict${blocked ? " bad" : ""}`}>
                <div className="vmodel">{resolved || "unresolved"}</div>
                <div className="vrow"><span>model from</span><b>{profile.model === "inherit" ? "role default" : "this profile"}</b></div>
                <div className="vrow"><span>provider</span><b>{providerOf(draft, resolved)?.label || "—"}</b></div>
                <div className="vrow"><span>allow list</span><b>{providerOf(draft, resolved)?.gate ? (allowed(draft, resolved) ? `yes · ${draft.scope[resolved] ?? "off"}` : "not enabled") : "n/a"}</b></div>
                {blocked && <p className="verr">“{profile.model}” is not enabled for worker roles — enable it in Providers &amp; models</p>}
              </div>
            </div></section>
            <section className="dsec"><div className="dtitle">Files</div><div className="dinn">
              {(observed?.files ?? []).map((file) => (
                <div className="target" key={file.path}><span className="tpath">{file.path}</span><span className={`badge ${file.status === "in sync" ? "b-ok" : file.status === "needs sync" || file.status === "unmanaged" ? "b-warn" : "plain"}`}>{file.status}</span></div>
              ))}
              {!observed?.files?.length && <p className="hint">No generated files.</p>}
            </div></section>
            <section className="dsec"><div className="dtitle">History{observed?.version ? ` · v${observed.version}` : ""}</div><div className="dinn">
              <div className="hist">
                {(observed?.history ?? []).map((item, index) => (
                  <div className="hrow2" key={`${item.at}-${index}`}><span className="hv">{item.at}</span><span className="hw">{item.what}</span></div>
                ))}
              </div>
              {!observed?.history?.length && <p className="hint">No history recorded for this profile.</p>}
              {!!observed?.usedBy?.length && <p className="hint">In use by {observed.usedBy.join(", ")}.</p>}
            </div></section>
            <div className="dact">
              <Button size="sm" disabled={frozen || dirty || syncBusy} title={dirty ? "Save before sync" : undefined} onClick={() => void sync(profile.id)}>Sync files</Button>
              <Button size="sm" variant="primary" disabled={!saved?.config.profiles.length || dirty} title={dirty ? "Save before preview" : undefined} onClick={() => setDrawer({ kind: "preview", profileId: profile.id, harnessId: saved?.config.harnesses[0]?.id || "" })}>Preview launch</Button>
              <Button size="sm" variant="danger" disabled={frozen} onClick={() => removeProfile(profile.id, drawer.originId)}>Delete profile</Button>
            </div>
          </>
        );
      }
    } else {
      const savedConfig = normalize(saved?.config);
      kicker = "preview";
      title = "What this launch does";
      body = (
        <>
          {dirty && <p className="notice">Preview uses the saved revision. Save or discard the draft first.</p>}
          <div className="grid2">
            {field("run on harness", <select disabled={!saved || dirty} value={drawer.harnessId} onChange={(event) => setDrawer({ ...drawer, harnessId: event.target.value })}>{(dirty ? draft : savedConfig).harnesses.map((item) => { const installed = observations.harnesses[item.id]?.installed; return <option key={item.id} value={item.id}>{item.label || item.id}{installed === true ? " · installed" : installed === false ? " · not installed" : ""}</option>; })}</select>)}
            {field("profile", <select disabled={!saved || dirty} value={drawer.profileId} onChange={(event) => setDrawer({ ...drawer, profileId: event.target.value })}>{(dirty ? draft : savedConfig).profiles.map((item) => <option key={item.id} value={item.id}>{item.id}{observations.profiles[item.id]?.version ? ` · ${observations.profiles[item.id].version}` : ""}</option>)}</select>)}
          </div>
          {previewLoading && <p className="hint">Resolving the saved profile…</p>}
          {previewError && <p className="notice bad" role="alert">{previewError}</p>}
          {preview && (
            <>
              <pre className="launchline">{preview.command || "No command. This combination is not launched."}</pre>
              <div className={`verdict${preview.allowed ? "" : " bad"}`}>
                <div className="vmodel">{preview.model || "unresolved"}</div>
                <div className="vrow"><span>model from</span><b>{preview.source || "—"}</b></div>
                <div className="vrow"><span>provider</span><b>{providerOf(savedConfig, preview.model || "")?.label || "—"}</b></div>
                <div className="vrow"><span>profile</span><b>{preview.profile_revision ? `v${preview.profile_revision}` : "—"}</b></div>
                {preview.allowed ? <span className="badge b-ok">would launch</span> : <p className="verr">{(preview.reasons ?? []).join("\n") || "not allowed"}</p>}
              </div>
            </>
          )}
        </>
      );
    }

    return (
      <DrawerShell
        kind={`agent-settings-${drawer.kind}`}
        scrim="board"
        modal
        trapFocus
        size="md"
        label={title || "editor"}
        kicker={kicker}
        title={title}
        onClose={closeDrawer}
        foot={
          <div className="s-drawer-actions crm-drawer-actions">
            <Button size="sm" variant="ghost" onClick={closeDrawer}>
              {t("Close")}
            </Button>
          </div>
        }
      >
        <div className="agents-settings agents-settings-drawer">
          <div className="dbody">{body}</div>
        </div>
      </DrawerShell>
    );
  }

  return (
    <section className="agents-settings" aria-busy={loading || saving}>
      <div className="page-head">
        <div className="title-line">
          <h1>{t("Agents")}</h1>
          <HelpHint text={t(help)} />
        </div>
        <div className="head-actions">
          <Button disabled={frozen} onClick={() => openNew(tab)}>{tab === "harnesses" ? t("Add harness") : tab === "profiles" ? t("Add profile") : t("Add provider")}</Button>
          {tab === "profiles" && <Button disabled={frozen || dirty || syncBusy} title={dirty ? "Save before sync" : undefined} onClick={() => void sync(null)}>Sync all files</Button>}
          <Button disabled={!saved?.config.profiles.length || dirty} title={dirty ? "Save before preview" : undefined} onClick={() => { if (!saved?.config.profiles.length) return; setDrawer({ kind: "preview", profileId: saved.config.profiles[0]?.id || "", harnessId: saved.config.harnesses[0]?.id || "" }); }}>Preview a launch…</Button>
        </div>
      </div>
      {readOnly && <p className="notice" role="status">{saved?.read_only || gate === READ_ONLY_REASON ? t("This board is read-only. You can inspect agent settings here.") : t("Sign in using the top bar to edit agent settings.")}</p>}
      {loading && !saved && <p role="status">{t("Loading agent settings…")}</p>}
      {loadError && (
        <div className="notice bad" role="alert">
          <p>{loadError === UI_LOAD ? t(loadError) : loadError}</p>
          <Button onClick={() => void reload()}>{t("Retry")}</Button>
        </div>
      )}
      {saved && (
        <>
          <nav className="tabs" role="tablist" aria-label="agents settings">
            {(["harnesses", "profiles", "models"] as Tab[]).map((id) => (
              <button key={id} className={`tab${tab === id ? " on" : ""}`} type="button" role="tab" aria-selected={tab === id} onClick={() => setTab(id)}>
                {id === "harnesses" ? "Harnesses" : id === "profiles" ? "Profiles" : "Providers & models"}
                <span className="tabn">{id === "harnesses" ? draft.harnesses.length : id === "profiles" ? draft.profiles.length : draft.providers.length}</span>
              </button>
            ))}
          </nav>
          <div className="pane" role="tabpanel">
            {tab === "harnesses" && (
              <HarnessesTab
                draft={draft}
                observations={observations}
                frozen={frozen}
                onAdd={() => openNew("harnesses")}
                onSelect={(id) => setDrawer({ kind: "harness", id })}
              />
            )}
            {tab === "profiles" && (
              <ProfilesTab
                draft={draft}
                observations={observations}
                saved={saved}
                frozen={frozen}
                dirty={dirty}
                syncBusy={syncBusy}
                onAdd={() => openNew("profiles")}
                onEdit={(id) => setDrawer({ kind: "profile", id, originId: id })}
                onSync={(profileId) => void sync(profileId)}
                onPreview={(profileId, harnessId) => setDrawer({ kind: "preview", profileId, harnessId })}
              />
            )}
            {tab === "models" && (
              <ModelsTab
                draft={draft}
                observations={observations}
                catalogs={catalogs}
                catalogBusy={catalogBusy}
                frozen={frozen}
                onAddProvider={() => openNew("models")}
                onEditProvider={(id) => setDrawer({ kind: "provider", id })}
                onEditModel={(id, providerId) => setDrawer({ kind: "model", id, providerId })}
                onAddModel={(providerId) => {
                  setPendingModel({ id: "", provider: providerId, ctx: "", out: "", thinking: null, images: null });
                  setDrawer({ kind: "model", id: null, providerId });
                }}
                onImportCatalog={importCatalog}
                onRefreshCatalog={(providerId) => void refreshCatalog(providerId)}
                onEdit={edit}
              />
            )}
          </div>
          {!!issues.length && <div className="notice bad" role="alert">{issues.map((item) => <p key={item}>{item}</p>)}</div>}
          {conflict && (
            <div className="notice" role="alert">
              <p>{saveError || t(UI_CONFLICT)}</p>
              <Button disabled={saving} onClick={() => void reload()}>{t("Reload server copy")}</Button>
            </div>
          )}
          {saveError && !conflict && <p className="notice bad" role="alert">{saveError}</p>}
          <div className="savebar">
            <span className={`badge ${issues.length ? "b-fail" : dirty ? "b-warn" : "plain"}`}>{issues.length ? `${issues.length} problem${issues.length > 1 ? "s" : ""}` : changeCount ? `${changeCount} change${changeCount > 1 ? "s" : ""}` : "no changes"}</span>
            <span className="ref">{readOnly ? "read-only: saving needs an operator session" : `revision ${saved.revision}`}</span>
            <span className="ref save-note">{note}</span>
            <div className="save-actions">
              <Button size="sm" disabled={!dirty || saving} onClick={() => { if (saved) { setDraft(normalize(saved.config)); setSaveError(null); setConflict(false); setNote("Draft reset to the last saved revision."); closeDrawer(); } }}>Discard</Button>
              <Button size="sm" variant="primary" disabled={!dirty || !!issues.length || frozen || conflict} loading={saving} onClick={() => void save()}>Save</Button>
            </div>
          </div>
        </>
      )}
      {renderDrawer()}
    </section>
  );
}
