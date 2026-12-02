import { useRef, useState, type RefObject } from "react";
import { useTranslate } from "../../lib/locale";

/** Refresh the existing receipt; this control never submits a decision. */
export default function CheckActionStatus({ onCheck, returnFocusTo }: {
  onCheck: () => Promise<unknown>;
  returnFocusTo?: RefObject<HTMLElement | null>;
}) {
  const t = useTranslate();
  const [checking, setChecking] = useState(false);
  const inFlight = useRef(false);
  return (
    <button type="button" className="btn btn-sm" aria-disabled={checking || undefined} aria-busy={checking || undefined} onClick={async (event) => {
      if (inFlight.current) return;
      inFlight.current = true;
      const control = event.currentTarget;
      const doc = control.ownerDocument;
      const wasFocused = doc.activeElement === control;
      setChecking(true);
      try {
        await onCheck();
      } finally {
        inFlight.current = false;
        setChecking(false);
        if (wasFocused && returnFocusTo) {
          doc.defaultView?.requestAnimationFrame(() => {
            // Do not take focus if the reader moved on during the check.
            if (doc.activeElement !== doc.body) return;
            const target = control.isConnected ? control : returnFocusTo.current;
            if (target?.isConnected) target.focus({ preventScroll: true });
          });
        }
      }
    }}>
      <span className="btn-label">{t(checking ? "Checking…" : "Check again")}</span>
    </button>
  );
}
