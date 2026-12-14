import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import { useTranslate } from "../../lib/locale";

/** Refresh the request or its receipt. This control never submits a decision. */
export default function CheckActionStatus({ onCheck, returnFocusTo, purpose = "receipt" }: {
  onCheck: () => Promise<unknown>;
  purpose?: "receipt" | "request";
  returnFocusTo?: RefObject<HTMLElement | null> | (() => HTMLElement | null);
}) {
  const t = useTranslate();
  const [checking, setChecking] = useState(false);
  const inFlight = useRef(false);
  const button = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    const control = button.current;
    if (!control || !returnFocusTo) return;
    const doc = control.ownerDocument;
    return () => {
      if (doc.activeElement !== control) return;
      // A newer read can remove the control before its own check returns.
      doc.defaultView?.requestAnimationFrame(() => {
        if (control.isConnected || doc.activeElement !== doc.body) return;
        const target = typeof returnFocusTo === "function" ? returnFocusTo() : returnFocusTo.current;
        if (target?.isConnected && !target.closest("[data-closing]")) target.focus({ preventScroll: true });
      });
    };
  }, [returnFocusTo]);
  return (
    <button ref={button} type="button" className="btn btn-sm" aria-disabled={checking || undefined} aria-busy={checking || undefined} onClick={async () => {
      if (inFlight.current) return;
      inFlight.current = true;
      setChecking(true);
      try {
        await onCheck();
      } finally {
        inFlight.current = false;
        setChecking(false);
      }
    }}>
      <span className="btn-label">{t(purpose === "request" ? (checking ? "Refreshing request…" : "Refresh request") : (checking ? "Checking…" : "Check again"))}</span>
    </button>
  );
}
