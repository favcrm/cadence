import type { Installation } from "../workspace-apps/workspaceApps";

/** The approved, executable Works installation used to open Office artifacts. */
export function findWorksApp(rows: Installation[] | null): Installation | null {
  return rows?.find((row) => row.name === "works" && row.approved === true && row.executable === true && (row.state === undefined || row.state === "active")) ?? null;
}
