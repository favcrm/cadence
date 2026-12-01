import type { ReactNode } from "react";
import type { CanvasTab } from "./canvasStore";

/** Keep the active view mounted while Browser is in front. */
export default function PaneStage({ tabs, active, hidden, renderBody }: {
  tabs: CanvasTab[];
  active: string | null;
  hidden: boolean;
  renderBody: (tab: CanvasTab) => ReactNode;
}) {
  const tab = tabs.find((item) => item.id === active);
  return (
    <div className="cv-panes" data-layout="tabs" hidden={hidden}>
      {tab ? <div className="cv-pane" data-pane={tab.id} hidden={hidden}>{renderBody(tab)}</div> : null}
    </div>
  );
}
