import { useId, useState } from "react";
import { useLocale } from "../../lib/locale";
import { setThemePref, type ThemePref } from "../../lib/theme";
import { setTextAssistPreference, useTextAssistPreference } from "../../lib/textAssist";
import Select from "../../ui/Select";
import { setDisplayTimeZone, useTimeZones } from "../../lib/timeZone";
import SettingsFieldRow from "./SettingsFieldRow";
import TimeZoneRow from "./TimeZoneRow";

export default function Preferences({ organizationDefault = true }: { organizationDefault?: boolean }) {
  const id = useId();
  const { userLocale, organizationLocale, isHostedUser, canSetOrganizationLocale, locale, t, setPreference } = useLocale();
  const [theme, setTheme] = useState<ThemePref>(() => {
    const applied = document.documentElement.getAttribute("data-theme");
    return applied === "light" || applied === "dark" ? applied : "system";
  });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const [saved, setSaved] = useState(false);
  const zones = useTimeZones();
  const suggestions = useTextAssistPreference();
  const zh = locale === "zh-TW";

  const saveLocale = async (scope: "user" | "organization", value: "en" | "zh-TW" | null) => {
    setBusy(true);
    setError(false);
    setSaved(false);
    try {
      await setPreference(scope, value);
      setSaved(true);
    } catch {
      setError(true);
    } finally {
      setBusy(false);
    }
  };

  return (
    <main className="px-4 lg:px-8 py-5 min-w-0 max-w-3xl">
      <header>
        <h1 className="text-section font-semibold text-ink-100">{t("Preferences")}</h1>
        <p className="mt-1 text-secondary text-ink-400">{t("Choose how Cadence looks and the language you use.")}</p>
      </header>
      <section className="mt-7 border-t border-ink-700" aria-labelledby={`${id}-appearance`}>
        <SettingsFieldRow headingId={`${id}-appearance`} title={t("Theme")} hint={t("Use your system setting or choose a theme for this browser.")}>
          <Select id={`${id}-theme`} aria-label={t("Theme")} full value={theme}
            options={[{ value: "system", label: t("System") }, { value: "light", label: t("Light") }, { value: "dark", label: t("Dark") }]}
            onChange={(value) => { const pref = value as ThemePref; setThemePref(pref); setTheme(pref); }} />
        </SettingsFieldRow>
      </section>
      <section className="border-t border-ink-700" aria-labelledby={`${id}-language-heading`}>
        <SettingsFieldRow headingId={`${id}-language-heading`} title={t("Language")} hint={t(isHostedUser ? "Choose your language or follow the organization default." : "Choose your language or follow your browser setting.")}>
            <Select id={`${id}-locale`} aria-label={t("Language")} full value={userLocale ?? "follow"} disabled={busy}
              onChange={(value) => void saveLocale("user", value === "follow" ? null : value as "en" | "zh-TW")}
              options={[
                { value: "follow", label: isHostedUser ? `${t("Follow organization")}${organizationLocale ? ` (${organizationLocale === "zh-TW" ? "繁體中文" : "English"})` : ""}` : t("Browser default") },
                { value: "en", label: t("English") },
                { value: "zh-TW", label: "繁體中文" },
              ]} />
            {busy && <p role="status" className="mt-2 text-label text-ink-400">{t("Saving…")}</p>}
            {saved && <p role="status" className="mt-2 text-label text-ink-400">{t(isHostedUser ? "Language preference saved." : "Language saved in this browser.")}</p>}
            {error && <p role="alert" className="mt-2 text-label text-fail">{t("Could not save language preference.")}</p>}
        </SettingsFieldRow>
      </section>
      {zones.company && <section className="border-t border-ink-700">
        <TimeZoneRow
          title={t("Display time zone")}
          hint={t("Times are shown in this zone, with its name. Schedules still run in the company zone.")}
          value={zones.display}
          current={zones.company}
          compact={false}
          followLabel={t("Company default")}
          onSave={setDisplayTimeZone}
        />
      </section>}
      {isHostedUser && <section className="border-t border-ink-700" aria-labelledby={`${id}-suggestions-heading`}>
        <SettingsFieldRow headingId={`${id}-suggestions-heading`}
          title={zh ? "文字建議" : "Text suggestions"}
          hint={zh ? "今次登入預設開啟。暫停輸入時，會將草稿和已獲授權的相關內容交給模型。按 Tab 採用建議，按 Esc 關閉；關閉後不再發出請求。"
            : "On by default for this session. When you pause, the model receives your draft and any authorized context. Tab accepts a suggestion; Escape dismisses it. Turn off to stop requests."}>
          <Select id={`${id}-suggestions`} aria-label={zh ? "文字建議" : "Text suggestions"}
            full value={suggestions ? "on" : "off"} onChange={value => setTextAssistPreference(value === "on")}
            options={[{ value: "off", label: zh ? "關閉" : "Off" }, { value: "on", label: zh ? "啟用" : "On" }]} />
        </SettingsFieldRow>
      </section>}
      {organizationDefault && canSetOrganizationLocale && <section className="border-t border-ink-700" aria-labelledby={`${id}-org-heading`}>
        <SettingsFieldRow headingId={`${id}-org-heading`} title={t("Organization default")} hint={t("The default language for members who follow the organization.")}>
          <Select id={`${id}-org-locale`} aria-label={t("Organization default")} full value={organizationLocale ?? ""} disabled={busy}
            placeholder={t("Not set")}
            onChange={(value) => void saveLocale("organization", value as "en" | "zh-TW")}
            options={[{ value: "en", label: t("English") }, { value: "zh-TW", label: "繁體中文" }]} />
        </SettingsFieldRow>
      </section>}
    </main>
  );
}
