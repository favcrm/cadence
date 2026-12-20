import { useTranslate } from "../../../lib/locale";
import type { Connection } from "../../../lib/types";
import {
  connectionNeedsAttention,
  hostedAccount,
  isSmtpSender,
  rowVisibility,
  visibilityBadge,
} from "../connectionsView";

export function ConnectionsGroupedList({
  rows,
  groups,
  highlightId = null,
  onOpen,
}: {
  rows: Connection[];
  groups: { provider: string; label: string }[];
  /** The account a hosted connect just returned with. */
  highlightId?: string | null;
  onOpen: (id: string) => void;
}) {
  const t = useTranslate();
  const personal = rows.filter((r) => rowVisibility(r) === "personal");
  const shared = rows.filter((r) => rowVisibility(r) !== "personal");

  const renderItem = (row: Connection) => {
    const flagged = connectionNeedsAttention(row);
    const hosted = hostedAccount(row);
    const service = hosted?.label ?? groups.find((group) => group.provider === row.provider)?.label ?? row.provider;
    return (
      <li key={row.id}>
        <button
          type="button"
          className="settings-row"
          data-record-id={row.id}
          data-new={row.id === highlightId ? "true" : undefined}
          onClick={() => onOpen(row.id)}
        >
          <span className="settings-row-text">
            <b>{service.charAt(0).toUpperCase() + service.slice(1)}</b>
            <small>{isSmtpSender(row) && row.smtp?.sender ? row.smtp.sender : row.account}</small>
          </span>
          <span className="conn-row-chips">
            {hosted?.defaultTarget && (
              <span
                className="chip bg-ink-800 text-ink-300 font-mono truncate max-w-[14rem]"
                data-default-target={hosted.defaultTarget}
                title={hosted.defaultTarget}
              >
                {hosted.defaultTarget}
              </span>
            )}
            {hosted && (
              <span className="chip bg-ink-800 text-ink-300" data-hosted-visibility={hosted.visibility}>
                {t(visibilityBadge(hosted))}
              </span>
            )}
            {row.policy?.visibility === "personal" && row.policy?.is_default && (
              <span className="chip bg-ink-800 text-ink-300">{t("Default")}</span>
            )}
            {row.policy?.write_mode === "read_only" && (
              <span className="chip bg-ink-800 text-ink-300">{t("Read only")}</span>
            )}
            {flagged && <span className="chip bg-warn/10 text-warn">{t("Needs attention")}</span>}
          </span>
        </button>
      </li>
    );
  };

  return (
    <div className="space-y-4 min-w-0">
      {personal.length > 0 && (
        <div className="space-y-1.5 min-w-0" data-connections-group="personal">
          <h2 className="slabel">{t("Your accounts")}</h2>
          <ul className="settings-rows" aria-label={t("Your accounts")}>
            {personal.map(renderItem)}
          </ul>
        </div>
      )}
      {shared.length > 0 && (
        <div className="space-y-1.5 min-w-0" data-connections-group="shared">
          <h2 className="slabel">{t("Shared workspace accounts")}</h2>
          <ul className="settings-rows" aria-label={t("connections")}>
            {shared.map(renderItem)}
          </ul>
        </div>
      )}
    </div>
  );
}
