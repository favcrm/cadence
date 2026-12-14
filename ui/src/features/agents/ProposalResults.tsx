import { useEffect } from "react";
import { useTranslate } from "../../lib/locale";
import { privateReadsAllowed } from "../../lib/privateSession";
import { resources } from "../../lib/resources";
import { useQuery } from "../../lib/useResource";
import { parseLegacyAgentResult } from "../issues/DeliverableCard";
import { Evidence } from "../issues/Evidence";
import "./ProposalResults.css";

const TERMINAL: Record<string, true> = {
  finished: true, no_report: true, failed: true, refused: true, stopped: true, parked: true,
};
const REFRESH_INTERVAL = 10_000;
const MAX_REFRESHES = 24;

/** Read files and the specialist's report from the participant-scoped ticket. */
export default function ProposalResults({ ticket }: { ticket: string }) {
  const t = useTranslate();
  const resource = resources.issue(ticket);
  const state = useQuery(resource);
  const detail = state.data?.id === ticket ? state.data : null;
  const run = detail?.agent_run;
  const review = detail?.status === "review";
  const ended = TERMINAL[run?.state ?? ""] === true;
  const failed = state.status === "failed" || state.status === "stale";
  const waiting = !failed && !ended && !review;

  useEffect(() => {
    if (!waiting) return;
    let cancelled = false;
    let timer: number;
    let remaining = MAX_REFRESHES;
    const poll = async () => {
      if (cancelled || !privateReadsAllowed()) return;
      if (document.visibilityState !== "hidden") {
        remaining -= 1;
        await resource.refresh();
      }
      if (!cancelled && remaining > 0) timer = window.setTimeout(poll, REFRESH_INTERVAL);
    };
    timer = window.setTimeout(poll, REFRESH_INTERVAL);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [resource, waiting]);

  let summary: string | undefined;
  if (detail && run?.agent) {
    for (let i = detail.comments.length - 1; i >= 0; i -= 1) {
      const comment = detail.comments[i];
      if (comment?.author !== run.agent) continue;
      summary = parseLegacyAgentResult(comment.body)?.summary;
      if (summary) break;
    }
  }
  const files = detail?.artifacts ?? [];
  return (
    <div className="proposal-results min-w-0">
      <div className="flex items-center justify-between gap-2 text-label">
        <strong role="status">
          {failed ? t("Could not load") : review ? t("Ready for review") : waiting ? t("Working…") : t("Results")}
        </strong>
        <button type="button" className="lnk text-micro" disabled={state.inFlight} onClick={() => void resource.refresh()}>
          {t("Refresh")}
        </button>
      </div>
      {summary && <p className="text-secondary break-words">{summary}</p>}
      {files.length > 0 ? (
        <Evidence id={ticket} images={[]} files={files} readOnly inline />
      ) : !waiting && !failed && !summary ? (
        <p className="text-micro text-ink-400">{t("No files or links yet")}</p>
      ) : null}
    </div>
  );
}
