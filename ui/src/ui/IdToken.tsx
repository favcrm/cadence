import { useContext, useState } from "react";
import { useTranslate } from "../lib/localeText";
import { shortId } from "../features/home/turnText";
import { AppActivityTranscriptContext } from "./StagedChip";

/**
 * CAD-2363: a long identifier in an answer, middle-truncated (`7d2e…a873`).
 * The full value is its title and accessible name; a click copies it.
 */
export default function IdToken({ id, showCopyLabel = false }: { id: string; showCopyLabel?: boolean }) {
  const t = useTranslate();
  const [copied, setCopied] = useState(false);
  const appTranscript = useContext(AppActivityTranscriptContext);
  const [open, setOpen] = useState(false);
  const copy = () => {
    void navigator.clipboard
      ?.writeText(id)
      .then(() => {
        setCopied(true);
        window.setTimeout(() => setCopied(false), 1600);
      })
      .catch(() => undefined);
  };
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
          <button
            type="button"
            className="btn btn-sm"
            aria-label={`${t("Copy ID")} ${id}`}
            onClick={copy}
          >
            {copied ? t("Copied") : t("Copy ID")}
          </button>
        )}
      </span>
    );
  }
  return (
    <button
      type="button"
      className="idtok num"
      title={id}
      aria-label={`${t("Copy ID")} ${id}`}
      data-id-token
      onClick={copy}
    >
      {copied ? t("Copied") : showCopyLabel ? t("Copy ID") : shortId(id)}
    </button>
  );
}
