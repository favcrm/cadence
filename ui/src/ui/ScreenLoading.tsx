import { useId, type ReactNode } from "react";

export type ScreenLoadingVariant = "route" | "card";

/**
 * Animated Cadence `>_` Brand Pulse mark for screen first loads and
 * full-view initial data gates. Uses the same chevron + cursor geometry
 * as `Logo` with CSS-only motion and `prefers-reduced-motion` fallback.
 */
export function BrandPulseMark({ size = 44, className }: { size?: number; className?: string }) {
  const gradientId = useId();
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 1024 1024"
      fill="none"
      className={["brand-pulse-svg", className ?? ""].filter(Boolean).join(" ")}
      aria-hidden="true"
      focusable="false"
    >
      <defs>
        <linearGradient id={gradientId} x1="0" y1="0" x2="0.65" y2="0.85">
          <stop offset="0%" stopColor="var(--cadence-logo-start, #2DD4BF)" />
          <stop offset="100%" stopColor="var(--cadence-logo-end, #22D3EE)" />
        </linearGradient>
      </defs>
      <circle className="brand-pulse-ring" cx="512" cy="512" r="440" strokeWidth="56" />
      <circle
        className="brand-pulse-arc"
        cx="512"
        cy="512"
        r="440"
        stroke={`url(#${gradientId})`}
        strokeWidth="56"
      />
      <path
        className="brand-pulse-chevron"
        d="M 296 346 L 516 512 L 296 678"
        stroke={`url(#${gradientId})`}
        strokeWidth="132"
      />
      <rect
        className="brand-pulse-cursor"
        x="592"
        y="628"
        width="176"
        height="82"
        rx="41"
        fill={`url(#${gradientId})`}
      />
    </svg>
  );
}

/**
 * Scoped screen-level and full-view empty-gate loading surface.
 * Reveals gently after 120ms so fast responses stay invisible while
 * keeping `role="status"` mounted for assistive technologies.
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
    variant === "card" ? "card" : "",
    "screen-loading",
    `screen-loading--${variant}`,
    className ?? "",
  ]
    .filter(Boolean)
    .join(" ");

  return (
    <div className={classes} role="status" aria-live="polite">
      <BrandPulseMark size={variant === "route" ? 44 : 26} />
      <span className="screen-loading-label">{label}</span>
    </div>
  );
}

export default ScreenLoading;
