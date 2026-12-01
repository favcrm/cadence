/** Legacy view-ref placement hints remain valid on the wire. */
export type Placement = "tab" | "beside" | "below";
export type LayoutMode = "tabs" | "split" | "stack" | "grid";
export interface PaneLayout {
  mode: LayoutMode;
  panes: string[];
  cols: number;
  rows: number;
}

export const TABS_LAYOUT: PaneLayout = { mode: "tabs", panes: [], cols: 0.5, rows: 0.5 };
const PLACEMENTS: readonly Placement[] = ["tab", "beside", "below"];
export function placementOf(value: unknown): Placement | undefined {
  return PLACEMENTS.find((placement) => placement === value);
}

/** Clear layouts left by older clients on a confirmed identity change. */
export function clearSavedLayouts(): void {
  try {
    const storage = globalThis.localStorage;
    if (!storage) return;
    const keys: string[] = [];
    for (let i = 0; i < storage.length; i++) {
      const key = storage.key(i);
      if (key?.startsWith("cadence.canvas.layout.")) keys.push(key);
    }
    for (const key of keys) storage.removeItem(key);
  } catch {
    // Nothing to clear.
  }
}
