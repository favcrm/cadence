import type { CSSProperties, ReactNode } from "react";

export type ScreenLoadingVariant = "route" | "card";

/**
 * Monochrome Cadence `>_` Rifled Roll + Wake mark for screen first loads
 * and full-view initial data gates. Uses compositor-only CSS transforms
 * with opt-in `prefers-reduced-motion` animation.
 */
export function BrandPulseMark({ size = 38, className }: { size?: number; className?: string }) {
  return (
    <span
      className={["brand-pulse-mark", className ?? ""].filter(Boolean).join(" ")}
      style={{ "--brand-mark-size": `${size}px` } as CSSProperties}
      aria-hidden="true"
    >
      <span className="brand-pulse-stage">
        <svg className="brand-pulse-wake" viewBox="0 0 17 24" aria-hidden="true" focusable="false">
          <path className="brand-pulse-wake-path" d="M 4 5.5 L 13 12 L 4 18.5" />
        </svg>
        <svg className="brand-pulse-chev" viewBox="0 0 17 24" aria-hidden="true" focusable="false">
          <path className="brand-pulse-chev-path" d="M 4 5.5 L 13 12 L 4 18.5" />
        </svg>
      </span>
      <svg className="brand-pulse-cur" viewBox="0 0 11 24" aria-hidden="true" focusable="false">
        <rect className="brand-pulse-cur-rect" x="0.6" y="17.2" width="7.6" height="2.9" rx="1.45" />
      </svg>
    </span>
  );
}

/**
 * Frameless optical center-middle loading surface for route and full-view
 * initial data gates. Reveals after 120ms so fast responses stay invisible
 * while keeping `role="status"` mounted for assistive technologies.
 */
export function ScreenLoading({
  label,
  variant = "route",
  className,
}: {
  label: ReactNode;
  variant?: ScreenLoadingVariant;
  className?: string;
}) {
  const classes = [
    "screen-loading",
    `screen-loading--${variant}`,
    className ?? "",
  ]
    .filter(Boolean)
    .join(" ");

  return (
    <div className={classes} role="status" aria-live="polite">
      <BrandPulseMark size={38} />
      <span className="screen-loading-label">{label}</span>
    </div>
  );
}
