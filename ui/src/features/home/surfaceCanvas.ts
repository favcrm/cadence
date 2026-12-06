import { createContext, useContext, useLayoutEffect, useMemo } from "react";
import { onPrivateSessionReset, privateReadsAllowed, privateSessionGeneration } from "../../lib/privateSession";
import { surfaceHasSubmit, type ChatV2Surface } from "./surfaceModel";
import type { ThreadEntry } from "./thread";

export type ReadOnlySurfaceKind = "metrics" | "table" | "compare";

export function readOnlySurfaceKind(surface: ChatV2Surface): ReadOnlySurfaceKind | null {
  let kind: ReadOnlySurfaceKind | null = null;
  for (const { component } of surface.order) {
    if (component === "MetricStrip" || component === "MiniChart") return "metrics";
    if (component === "DataTable") kind = "table";
    if (component === "OptionCompare" && kind === null) kind = "compare";
  }
  return kind;
}

export interface SurfaceControlState {
  window?: string;
  filter?: string;
  sort?: { key: string; asc: boolean };
  option?: string;
}

export interface SurfaceControls {
  getSnapshot(): SurfaceControlState;
  subscribe(listener: () => void): () => void;
  update(patch: Partial<SurfaceControlState>): void;
}

const EMPTY: SurfaceControlState = {};

export function createSurfaceControls(current: () => boolean = () => true): SurfaceControls {
  let state = EMPTY;
  const listeners = new Set<() => void>();
  return {
    getSnapshot: () => state,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    update: (patch) => {
      if (!current()) return;
      state = { ...state, ...patch };
      for (const listener of listeners) listener();
    },
  };
}

interface AgentSurfaceScope {
  conversation: string;
  generation: number;
  hosted: boolean;
  controls: Map<string, SurfaceControls>;
}

export interface AgentSurfaceView {
  readonly key: string;
  readonly conversation: string;
  readonly generation: number;
  readonly kind: ReadOnlySurfaceKind;
  readonly surface: ChatV2Surface;
  readonly controls: SurfaceControls;
  readonly scope: AgentSurfaceScope;
}

export const AgentSurfaceScopeContext = createContext<AgentSurfaceScope | null>(null);
let activeScope: AgentSurfaceScope | null = null;
const scopeListeners = new Set<() => void>();

function setScope(next: AgentSurfaceScope | null): void {
  if (activeScope === next) return;
  activeScope = next;
  for (const listener of scopeListeners) listener();
}

onPrivateSessionReset(() => setScope(null));

export function onAgentSurfaceScopeChange(listener: () => void): void {
  scopeListeners.add(listener);
}

/** Only the Home host that has bound its visible history may claim the scope. */
export function useAgentSurfaceScope(conversation: string | null, hosted: boolean): AgentSurfaceScope | null {
  const generation = privateSessionGeneration();
  const scope = useMemo(() => conversation === null ? null : {
    conversation, generation, hosted, controls: new Map<string, SurfaceControls>(),
  }, [conversation, generation, hosted]);
  useLayoutEffect(() => {
    if (!scope || scope.generation !== privateSessionGeneration()) return;
    setScope(scope);
    return () => { if (activeScope === scope) setScope(null); };
  }, [scope]);
  return scope;
}

export function isCurrentAgentSurface(view: AgentSurfaceView, conversation: string | null): boolean {
  return view.scope === activeScope && view.conversation === conversation &&
    view.generation === privateSessionGeneration() && privateReadsAllowed();
}

const FORM_UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export function useAgentSurfaceView(entry: ThreadEntry, surface: ChatV2Surface, kind: ReadOnlySurfaceKind): AgentSurfaceView | null {
  const scope = useContext(AgentSurfaceScopeContext);
  return useMemo(() => {
    if (!scope || entry.kind !== "surface" || entry.role !== "agent" || surfaceHasSubmit(surface)) return null;
    const form = entry.payload?.form;
    const ref = scope.hosted
      ? typeof form === "string" && FORM_UUID.test(form) ? form.toLowerCase() : null
      : Number.isSafeInteger(entry.seq) && entry.seq > 0 ? entry.seq : null;
    if (ref === null) return null;
    const key = `agent-surface:${JSON.stringify([scope.generation, scope.conversation, ref])}`;
    let controls = scope.controls.get(key);
    if (!controls) {
      controls = createSurfaceControls(() => activeScope === scope && privateReadsAllowed());
      scope.controls.set(key, controls);
    }
    return { key, conversation: scope.conversation, generation: scope.generation, kind, surface, controls, scope };
  }, [scope, entry, surface, kind]);
}
