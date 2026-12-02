import { useSidebarPrefs, updateSidebarPrefs } from "../app-shell/sidebarPrefs";
import { useLocale } from "../../lib/locale";
import RowMenu from "../../ui/RowMenu";

export function ProjectPinMenu({ projectKey, name }: { projectKey: string; name: string }) {
  const { t } = useLocale();
  const { pinned } = useSidebarPrefs();
  return <RowMenu label={`${t("Actions for")} ${name}`} items={[{
    key: "pin",
    // RowMenu translates item labels in the active UI locale.
    label: pinned.includes(projectKey) ? "Unpin from sidebar" : "Pin to sidebar",
    onSelect: () => updateSidebarPrefs((prefs) => ({
      ...prefs,
      pinned: prefs.pinned.includes(projectKey)
        ? prefs.pinned.filter((key) => key !== projectKey)
        : [...prefs.pinned, projectKey],
    })),
  }]} />;
}

export function ProjectPinMark() {
  return <svg className="project-pin-mark" width="15" height="15" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
    <path transform="rotate(38 12 12)" d="M8 3h8a1 1 0 0 1 .17 1.99l-1.42.24.8 4.95 2.44 2.71a1.25 1.25 0 0 1-.93 2.09H13v4.68L12 22l-1-2.34v-4.68H6.94a1.25 1.25 0 0 1-.93-2.09l2.44-2.71.8-4.95-1.42-.24A1 1 0 0 1 8 3Z" />
  </svg>;
}
