import { useState } from "react";
import { useTranslate } from "../../lib/locale";
import Button from "../../ui/Button";

/** Refresh the existing receipt; this control never submits a decision. */
export default function CheckActionStatus({ onCheck }: { onCheck: () => Promise<unknown> }) {
  const t = useTranslate();
  const [checking, setChecking] = useState(false);
  return (
    <Button size="sm" loading={checking} onClick={async () => {
      setChecking(true);
      try {
        await onCheck();
      } finally {
        setChecking(false);
      }
    }}>
      {t(checking ? "Checking…" : "Check again")}
    </Button>
  );
}
