import { createContext, useContext } from "react";

/** Whether the active board advertises milestones (`false` before `/api/meta` resolves or on hosted boards without milestones). */
export const MilestonesEnabled = createContext<boolean>(true);

export function useMilestonesEnabled(): boolean {
  return useContext(MilestonesEnabled);
}
