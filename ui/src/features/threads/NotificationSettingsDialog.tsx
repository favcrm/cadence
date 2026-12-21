import type { RefObject } from "react";
import Button from "../../ui/Button";
import Select from "../../ui/Select";
import { IconClose } from "../../ui/icons";
import { useTranslate } from "../../lib/locale";
import type { NotificationPreferences } from "./humanThreadsClient";
import { browserZone, desktopAlertsSupported } from "./notificationAlerts";

export function NotificationSettingsDialog({
  dialogRef,
  settingsOpen,
  onClose,
  browserAlertsAvailable,
  deviceId,
  desktopEnabled,
  browserAlertNotice,
  preferenceNotice,
  preferences,
  onEnable,
  onDisable,
  onEnableDesktop,
  onDisableDesktop,
  onSavePrefs,
}: {
  dialogRef: RefObject<HTMLDialogElement | null>;
  settingsOpen: boolean;
  onClose: () => void;
  browserAlertsAvailable: boolean;
  deviceId: string | null;
  desktopEnabled: boolean;
  browserAlertNotice: string | null;
  preferenceNotice: string | null;
  preferences: NotificationPreferences;
  onEnable: () => void;
  onDisable: (id: string) => void;
  onEnableDesktop: () => void;
  onDisableDesktop: () => void;
  onSavePrefs: (next: NotificationPreferences) => void;
}) {
  const t = useTranslate();
  return (
    <dialog
      ref={dialogRef}
      className="notification-popover notification-settings"
      aria-labelledby="notification-settings-title"
      onCancel={(e) => { e.preventDefault(); onClose(); }}
      onClose={onClose}
    >
      <div className="notification-heading">
        <h2 id="notification-settings-title">{t("Notification settings")}</h2>
        <Button variant="ghost" size="sm" aria-label={t("Close notification settings")} icon={<IconClose />} onClick={onClose} />
      </div>
      <div className="notification-setting notification-browser-alerts">
        <span>
          <strong>{t("Browser alerts")}</strong>
          {!browserAlertsAvailable && desktopAlertsSupported() ? (
            <small>
              {window.Notification.permission === "denied"
                ? t("Blocked in your browser settings. In-app unread still works.")
                : desktopEnabled
                  ? t("On for open tabs in the background.")
                  : t("Alert me while this tab is in the background.")}
            </small>
          ) : !browserAlertsAvailable ? (
            <small>{t("Browser alerts unavailable")}</small>
          ) : null}
        </span>
        {deviceId !== null ? (
          <button type="button" className="lnk" onClick={() => onDisable(deviceId)}>{t("Turn off browser alerts")}</button>
        ) : browserAlertsAvailable ? (
          <button type="button" className="lnk" onClick={onEnable}>{t("Enable browser alerts")}</button>
        ) : desktopAlertsSupported() && window.Notification.permission !== "denied" ? (
          desktopEnabled ? (
            <button type="button" className="lnk" onClick={onDisableDesktop}>{t("Turn off browser alerts")}</button>
          ) : (
            <button type="button" className="lnk" onClick={onEnableDesktop}>{t("Enable browser alerts")}</button>
          )
        ) : null}
      </div>
      {browserAlertNotice !== null && <p className="settings-note" role="status">{t(browserAlertNotice)}</p>}
      {settingsOpen && <PreferenceList prefs={preferences} onChange={onSavePrefs} />}
      {preferenceNotice !== null && <p className="settings-note" role="status">{t(preferenceNotice)}</p>}
    </dialog>
  );
}

/** Approved A preference rows: real labelled controls only. Nothing is shown that does nothing. */
function PreferenceList({ prefs, onChange }: { prefs: NotificationPreferences; onChange: (next: NotificationPreferences) => void }) {
  const t = useTranslate();
  const rows: Array<{ key: "dm" | "mention" | "sound" | "preview"; title: string; hint: string }> = [
    { key: "dm", title: "Direct messages", hint: "Alert me for new direct messages." },
    { key: "mention", title: "Mentions and replies", hint: "Alert me when someone names me." },
    { key: "sound", title: "Sound", hint: "Play the system notification sound." },
    { key: "preview", title: "Message text in alerts", hint: "Off keeps alerts generic." },
  ];
  return (
    <div>
      {rows.map((r) => (
        <label key={r.key} className="notification-setting">
          <span>
            <strong>{t(r.title)}</strong>
            <small>{t(r.hint)}</small>
          </span>
          <input type="checkbox" checked={Boolean(prefs[r.key])} onChange={(e) => onChange({ ...prefs, [r.key]: e.target.checked })} />
        </label>
      ))}
      <div className="notification-setting">
        <span>
          <strong>{t("Quiet hours")}</strong>
          <small>{t("22:00 to 08:00 in your time zone. Unread counts still update.")}</small>
        </span>
        <Select
          size="sm"
          value={prefs.quiet}
          aria-label={t("Quiet hours")}
          onChange={(val) => onChange({ ...prefs, quiet: val === "22-08" ? "22-08" : "off", zone: browserZone() })}
          options={[
            { value: "off", label: t("Off") },
            { value: "22-08", label: t("22:00 to 08:00") },
          ]}
        />
      </div>
    </div>
  );
}
