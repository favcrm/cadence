import { useContext, useEffect, useState } from "react";
import { useTranslate } from "../lib/localeText";
import { shortId } from "../features/home/turnText";
import { AppActivityTranscriptContext } from "./StagedChip";

/**
 * CAD-2363: a long identifier in an answer, middle-truncated (`7d2e…a873`).
 * The full value is its title and accessible name; a click copies it.
 */
export default function IdToken({ id, showCopyLabel = false }: { id: string; showCopyLabel?: boolean }) {
  const t = useTranslate();
  const [result, setResult] = useState<{ copied: boolean }>();
  const appTranscript = useContext(AppActivityTranscriptContext);
  const [open, setOpen] = useState(false);
  const copied = result?.copied === true;
  const failed = result?.copied === false;
  useEffect(() => {
    if (!result?.copied) return;
    const timeout = window.setTimeout(() => setResult(undefined), 2000);
    return () => window.clearTimeout(timeout);
  }, [result]);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(id);
      setResult({ copied: true });
    } catch {
      setResult({ copied: false });
    }
  };
  const feedback = (
    <span className={failed ? "idtok-manual" : "sr-only"}>
      <span role="status">{copied ? t("Copied") : failed ? t("Copy unavailable. Select and copy manually.") : null}</span>
      {failed && <input type="text" className="field num" aria-label={t("ID")} readOnly value={id} onFocus={(event) => event.currentTarget.select()} />}
    </span>
  );
  if (appTranscript && !showCopyLabel) {
    return (
      <span className="app-id-disclosure">
        <button
          type="button"
          className="idtok num"
          title={id}
          aria-label={`${t(open ? "Hide ID actions" : "Show ID actions")} ${id}`}
          aria-expanded={open}
          data-id-token
          onClick={() => setOpen((value) => !value)}
        >
          {shortId(id)}
        </button>
        {open && (
          <>
            <button type="button" className="btn btn-sm" aria-label={`${t("Copy ID")} ${id}`} onClick={copy}>
              {copied ? t("Copied") : t("Copy ID")}
            </button>
            {feedback}
          </>
        )}
      </span>
    );
  }
  const control = (
    <>
      <button type="button" className={showCopyLabel ? "btn btn-sm" : "idtok num"} title={id}
        aria-label={`${t("Copy ID")} ${id}`} data-id-token onClick={copy}>
        {copied ? t("Copied") : showCopyLabel ? t("Copy ID") : shortId(id)}
      </button>
      {feedback}
    </>
  );
  return showCopyLabel ? control : <span className="idtok-copy">{control}</span>;
}
