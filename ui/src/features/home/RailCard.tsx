import { useId, type MouseEvent, type ReactNode } from "react";
import type { RailTone } from "./railModel";

export interface RailCardProps {
  /** Tone of the leading status dot. */
  tone: RailTone;
  live?: boolean;
  statusLabel: string;
  source: ReactNode;
  age?: string;
  title: ReactNode;
  subject?: ReactNode;
  summary?: ReactNode;
  details?: ReactNode;
  meta?: ReactNode;
  external?: boolean;
  onOpen: (event: MouseEvent<HTMLButtonElement>) => void;
  disabled?: boolean;
  done?: boolean;
  className?: string;
  titleClassName?: string;
}

/**
 * Activity card. The heading button is the only hit target.
 */
export function RailCard({
  tone,
  live = false,
  statusLabel,
  source,
  age,
  title,
  subject,
  summary,
  details,
  meta,
  external = false,
  onOpen,
  disabled = false,
  done = false,
  className,
  titleClassName,
}: RailCardProps) {
  const contextId = useId();
  const ageId = `${contextId}-age`;
  return (
    <div
      className={`rail-card${className ? ` ${className}` : ""}`}
      data-done={done ? "true" : undefined}
    >
      <span className={`sdot ${live ? "live" : tone}`} aria-hidden="true" />
      <div className="rc-body">
        <h4 className="rc-heading">
          <button
            type="button"
            className={`rc-title${titleClassName ? ` ${titleClassName}` : ""}`}
            aria-describedby={age ? `${contextId} ${ageId}` : contextId}
            disabled={disabled}
            onClick={onOpen}
          >
            {title}
          </button>
        </h4>
        <div id={contextId}>
          {subject != null && <div className="rc-subject">{subject}</div>}
          <div className="rc-context">
            <span className={`status-txt ${tone}`}>{statusLabel}</span>
            {source != null && <> · <span className="rc-source">{source}</span></>}
            {meta != null && <> · <span className={`rc-meta${external ? " ext" : ""}`}>{meta}</span></>}
            {summary != null && <> · <span className="rc-summary">{summary}</span></>}
          </div>
        </div>
        {details}
      </div>
      <div className="rc-tail">
        {age && <span className="rc-age num" id={ageId}>{age}</span>}
        {!disabled && <span className="rc-chev" aria-hidden="true">›</span>}
      </div>
    </div>
  );
}
