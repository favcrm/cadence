import type { ReactNode } from "react";

/** Preferences uses open rows; General nests the compact rows in a card. */
export default function SettingsFieldRow({ headingId, title, hint, compact = false, children }: {
  headingId: string;
  title: string;
  hint: string;
  compact?: boolean;
  children: ReactNode;
}) {
  return (
    <div className={`grid gap-3 sm:grid-cols-[minmax(0,1fr)_minmax(12rem,16rem)] ${compact ? "px-3 py-3 sm:items-center" : "py-5 sm:items-start sm:gap-8"}`}>
      <div>
        <h2 id={headingId} className={`${compact ? "text-secondary" : "text-cardtitle"} font-medium text-ink-100`}>{title}</h2>
        <p className={compact ? "mt-0.5 text-label text-ink-500" : "mt-1 text-label leading-relaxed text-ink-400"}>{hint}</p>
      </div>
      <div className="min-w-0">{children}</div>
    </div>
  );
}
