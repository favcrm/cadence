import { createContext, useContext, useLayoutEffect, useMemo } from "react";
import { onPrivateSessionReset, privateReadsAllowed, privateSessionGeneration } from "../../lib/privateSession";
import { resolve } from "./formModel";
import {
  readCompareOptions,
  readKpis,
  readMetricWindows,
  readSeries,
  readTableColumns,
  readTableRows,
  type ChatV2Surface,
} from "./surfaceModel";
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

function completeList(raw: unknown, read: (value: unknown, complete: boolean) => unknown[], min = 1): boolean {
  return Array.isArray(raw) && raw.length >= min && read(raw, true).length === raw.length;
}

/** The inline readers tolerate partial history. Open only content they can render in full. */
function completeSnapshot(surface: ChatV2Surface, kind: ReadOnlySurfaceKind): boolean {
  if (!surface.hasUniqueComponentIds || surface.order.length !== surface.comps.size) return false;
  let primary = false;
  let chart = false;
  let edges = 0;
  for (const c of surface.order) {
    switch (c.component) {
      case "Card":
        if (typeof c.child !== "string" || !surface.comps.has(c.child)) return false;
        edges++;
        break;
      case "Column":
      case "Row":
        if (!Array.isArray(c.children) || !c.children.length ||
          !c.children.every((id) => typeof id === "string" && surface.comps.has(id))) return false;
        edges += c.children.length;
        break;
      case "Text":
      case "Divider":
        break;
      case "MetricStrip":
        if (kind !== "metrics" || primary || !completeList(resolve(c.items, surface.data), readKpis)) return false;
        if (c.windows !== undefined && !completeList(resolve(c.windows, surface.data), readMetricWindows)) return false;
        primary = true;
        break;
      case "MiniChart":
        if (kind !== "metrics" || chart || !completeList(resolve(c.data, surface.data), readSeries)) return false;
        chart = true;
        break;
      case "DataTable":
        if (kind !== "table" || primary || !completeList(c.columns, readTableColumns) ||
          !completeList(resolve(c.rows, surface.data), readTableRows, 0)) return false;
        primary = true;
        break;
      case "OptionCompare":
        if (kind !== "compare" || primary || !completeList(resolve(c.options, surface.data), readCompareOptions, 2)) return false;
        primary = true;
        break;
      default:
        return false;
    }
  }
  return (primary || chart) && edges === surface.order.length - 1;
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
    if (!scope || entry.kind !== "surface" || entry.role !== "agent") return null;
    const form = entry.payload?.form;
    const ref = scope.hosted
      ? typeof form === "string" && FORM_UUID.test(form) ? form.toLowerCase() : null
      : Number.isSafeInteger(entry.seq) && entry.seq > 0 ? entry.seq : null;
    if (ref === null || !completeSnapshot(surface, kind)) return null;
    const key = `agent-surface:${JSON.stringify([scope.generation, scope.conversation, ref])}`;
    let controls = scope.controls.get(key);
    if (!controls) {
      controls = createSurfaceControls(() => activeScope === scope && privateReadsAllowed());
      scope.controls.set(key, controls);
    }
    return { key, conversation: scope.conversation, generation: scope.generation, kind, surface, controls, scope };
  }, [scope, entry, surface, kind]);
}
