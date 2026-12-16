import { useId, useMemo, useState } from "react";
import { useTranslate } from "../../lib/locale";
import { zoneOptions } from "../../lib/timeZone";
import Select from "../../ui/Select";
import SettingsFieldRow from "./SettingsFieldRow";

/**
 * One time-zone setting row. `followLabel` adds the "follow the company zone"
 * choice a person's own preference needs; the company setting has none.
 */
export default function TimeZoneRow({
  title,
  hint,
  value,
  current,
  followLabel,
  disabled,
  compact = true,
  onSave,
}: {
  title: string;
  hint: string;
  /** The stored choice, or null for none. */
  value: string | null;
  /** The zone in force, shown on the follow option. */
  current: string | null;
  followLabel?: string;
  disabled?: boolean;
  compact?: boolean;
  onSave: (zone: string | null) => Promise<void>;
}) {
  const t = useTranslate();
  const id = useId();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const options = useMemo(() => {
    const zones = zoneOptions(value ?? current);
    return followLabel
      ? [{ value: "follow", label: `${followLabel}${current ? ` (${current})` : ""}` }, ...zones]
      : zones;
  }, [value, current, followLabel]);

  const save = async (next: string) => {
    setBusy(true);
    setError(null);
    try {
      await onSave(next === "follow" ? null : next);
    } catch (e) {
      setError(e instanceof Error && e.message ? e.message : t("Could not save the time zone."));
    } finally {
      setBusy(false);
    }
  };

  return (
    <SettingsFieldRow headingId={`${id}-title`} title={title} hint={hint} compact={compact}>
      <Select
        id={`${id}-zone`}
        aria-label={title}
        full
        searchable
        value={value ?? (followLabel ? "follow" : current ?? "")}
        disabled={busy || disabled}
        placeholder={t("Not set")}
        onChange={(zone) => void save(zone)}
        options={options}
      />
      {error && <p role="alert" className="mt-2 text-label text-fail">{error}</p>}
    </SettingsFieldRow>
  );
}
