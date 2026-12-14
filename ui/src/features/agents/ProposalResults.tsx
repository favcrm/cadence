import { useEffect } from "react";
import { useTranslate } from "../../lib/locale";
import { privateReadsAllowed } from "../../lib/privateSession";
import { resources } from "../../lib/resources";
import { useMaybeResource } from "../../lib/useResource";
import { reportedAgentResult } from "../issues/DeliverableCard";
import { Evidence } from "../issues/Evidence";
import { proposalRunStatus } from "./ticketProposal";
import "./ProposalResults.css";

const REFRESH_INTERVAL = 10_000;
const MAX_REFRESHES = 24;

/** Share the current ticket read between the card's status and its reported files. */
export function useProposalResults(ticket: string | undefined) {
  const resource = ticket ? resources.issue(ticket) : null;
  const state = useMaybeResource(resource);
  const failed = state?.status === "failed" || state?.status === "stale";
  const detail = !failed && state?.data?.id === ticket ? state?.data : null;
  const run = detail?.agent_run;
  const ended = proposalRunStatus(run?.state);
  const waiting = !failed && !ended;

  useEffect(() => {
    if (resource) void resource.revalidate();
  }, [resource]);

  useEffect(() => {
    if (!resource || !waiting) return;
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

  if (!ticket || !resource || !state) return null;
  return { ticket, resource, state, detail, ended, failed };
}

export default function ProposalResults({ result }: { result: NonNullable<ReturnType<typeof useProposalResults>> }) {
  const t = useTranslate();
  const { ticket, resource, state, detail, ended, failed } = result;
  const report = detail && reportedAgentResult(detail);
  const review = detail?.status === "review" && report;
  const label = failed ? "Could not load"
    : ended && ended.tone !== "ok" ? ended.label
      : review ? "Ready for review" : ended ? "Results" : "Working…";
  return (
    <div className="proposal-results min-w-0">
      <div className="flex items-center justify-between gap-2 text-label">
        <strong role="status">{t(label)}</strong>
        <button type="button" className="lnk text-micro" disabled={state.inFlight} onClick={() => void resource.refresh()}>
          {t("Refresh")}
        </button>
      </div>
      {report && <p className="text-secondary break-words">{report.summary}</p>}
      {report && report.files.length > 0 ? (
        <Evidence key={detail?.agent_run?.result_comment_id} id={ticket} images={[]} files={report.files} readOnly inline />
      ) : ended?.tone === "ok" && !report ? (
        <p className="text-micro text-ink-400">{t("No files or links yet")}</p>
      ) : null}
    </div>
  );
}
