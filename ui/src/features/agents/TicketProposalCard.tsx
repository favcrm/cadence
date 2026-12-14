import { useState } from "react";
import { api } from "../../lib/api";
import { useTranslate } from "../../lib/locale";
import { privateSessionGeneration } from "../../lib/privateSession";
import { cache, resources } from "../../lib/resources";
import type { Resource } from "../../lib/cache";
import type { ThreadState } from "../home/thread";
import Button from "../../ui/Button";
import { TurnCard, type CardDensity, type CardStatus } from "../../ui/TurnCard";
import type { ThreadEntry } from "../home/thread";
import ProposalResults, { useProposalResults } from "./ProposalResults";
import {
  createAndAssign,
  parseTicketProposal,
  proposalCapabilities,
  proposalRunStatus,
  rememberAssignment,
  ProposalOutcomeUnconfirmed,
  type CreateAndAssignOutcome,
} from "./ticketProposal";

/** Master's start card (AOS-517 / CAD-2838): the whole ticket and destination,
 *  the agent that would run it, the tools that agent gets, and who can read
 *  the result. One click creates and assigns; a second click starts nothing. */
export default function TicketProposalCard({
  entry,
  onOpenIssue,
  readOnly = false,
  density = "full",
}: {
  entry: ThreadEntry;
  onOpenIssue?: (id: string) => void;
  /** A read-only board refuses both writes; do not offer the action. */
  readOnly?: boolean;
  density?: CardDensity;
}) {
  const t = useTranslate();
  const proposal = parseTicketProposal(entry.payload);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<{ message: string; unconfirmed: boolean } | null>(null);
  const [created, setCreated] = useState<CreateAndAssignOutcome | null>(null);
  const [copied, setCopied] = useState(false);
  const ticketKey = proposal?.ticket ?? created?.ticket;
  const privateFiles = proposal?.visibility === "private";
  const result = useProposalResults(
    privateFiles && (proposal?.ticket || created?.state === "assigned") ? ticketKey : undefined,
    proposal?.run?.state,
  );

  if (!proposal) {
    return (
      <p className="text-micro text-ink-500" data-kind="ticket-proposal">
        · {entry.text || t("This ticket proposal is unavailable. Ask the assistant to try again.")}
      </p>
    );
  }

  const outcome = result ? result.display.outcome : proposalRunStatus(proposal.run?.state);
  const agentName = proposal.run?.agent;
  const canResume = created !== null && "retry" in created && created.retry === true;
  const resume = canResume || error?.unconfirmed === true;
  const receiptState = busy || error?.unconfirmed ? null : created?.state;
  const run = () => {
    setBusy(true);
    setError(null);
    const generation = privateSessionGeneration();
    createAndAssign(api, proposal, resume)
      .then((receipt) => {
        if (generation !== privateSessionGeneration()) return;
        setCreated(receipt);
        if (receipt.state === "assigned") {
          // The two Home views have different cursors. Update only the store
          // holding this exact entry, never another scope with the same seq.
          const remember = (store: Resource<ThreadState>) => {
            const current = store.get().data;
            if (!current) return;
            const next = rememberAssignment(current, entry, receipt.ticket);
            if (next !== current) store.mutate(() => next);
          };
          if ("memberId" in entry) cache.forEachResource<ThreadState>("memberThread", remember);
          else remember(resources.masterThread);
        }
        cache.invalidate("issues");
        void resources.issue(receipt.ticket).invalidate();
      })
      .catch((e: unknown) => setError({
        message: e instanceof Error ? t(e.message) : String(e),
        unconfirmed: e instanceof ProposalOutcomeUnconfirmed,
      }))
      .finally(() => setBusy(false));
  };

  const copyId = () => {
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      void navigator.clipboard.writeText(proposal.id).catch(() => {});
    }
    setCopied(true);
    setTimeout(() => setCopied(false), 1400);
  };

  const requestLabel = privateFiles ? t("Agent request") : t("Ticket proposal");
  const status: CardStatus = outcome
    ? { text: t(outcome.label), tone: outcome.tone }
    : result || proposal.ticket
      ? { text: t(result?.display.label ?? "Assigned"), tone: "info" }
    : busy
      ? { text: t("Starting…"), tone: "info" }
      : error?.unconfirmed
        ? { text: t("Unconfirmed"), tone: "warn" }
        : created
          ? created.state === "assigned"
            ? { text: t("Assigned"), tone: "info" }
            : created.state === "unconfirmed"
              ? { text: t("Unconfirmed"), tone: "warn" }
              : created.state === "refused"
                ? { text: t("Failed"), tone: "fail" }
                : { text: t("Already created"), tone: "muted" }
          : error
            ? { text: t("Failed"), tone: "fail" }
            : readOnly
              ? { text: t("Read-only"), tone: "muted" }
              : { text: t("Draft"), tone: "warn" };

  const capabilities = proposalCapabilities(proposal.tools);

  const footer = ticketKey && (proposal.ticket || outcome) ? (
    <>
      <span className="turncard-ticket-note" role="status">
        {t("Created {id}.").replace("{id}", () => ticketKey)}{" "}
        {!result && outcome && <span>{agentName ? `${agentName} ${t(outcome.label)}` : t(outcome.label)}</span>}
      </span>
      {onOpenIssue && (
        <Button variant="ghost" size="sm" onClick={() => onOpenIssue(ticketKey)}>
          {t("Open ticket")}
        </Button>
      )}
    </>
  ) : created ? (
    <>
      <span
        className={`turncard-ticket-note ${receiptState === "refused" ? "text-fail" : receiptState === "unconfirmed" || receiptState === null ? "text-warn" : "text-ok"}`}
        role="status"
      >
        {receiptState === null && t("Created {id}.").replace("{id}", () => created.ticket)}
        {receiptState === "assigned" &&
          t("Assigned {id}.").replace("{id}", () => created.ticket)}
        {receiptState === "replayed" &&
          t("The card already created {id}; nothing was reassigned.").replace(
            "{id}",
            () => created.ticket,
          )}
        {receiptState === "owned" &&
          t("{id} already has an owner; nothing was reassigned.").replace(
            "{id}",
            () => created.ticket,
          )}
        {receiptState === "refused" &&
          t("Ticket {id} exists, but the board refused assignment.").replace("{id}", () => created.ticket)}
        {receiptState === "unconfirmed" &&
          t("Ticket {id} was created. Whether the agent was assigned is not confirmed: {error}")
            .replace("{id}", () => created.ticket)
            .replace("{error}", () => ("error" in created ? created.error : undefined) ?? t("no answer from the board"))}
      </span>
      {canResume && !readOnly && (
        <Button variant="primary" size="sm" loading={busy} disabled={busy} onClick={run}>
          {t("Retry assignment")}
        </Button>
      )}
      {onOpenIssue && (
        <Button variant="ghost" size="sm" onClick={() => onOpenIssue(created.ticket)}>
          {t("Open ticket")}
        </Button>
      )}
    </>
  ) : (
    <>
      <span className="turncard-ticket-note">
        {readOnly
          ? t("Read-only board: cannot start runs")
          : privateFiles ? t("Share these files and start one run") : t("Starts one run when approved")}
      </span>
      <Button
        variant="primary"
        size="sm"
        loading={busy}
        disabled={busy || readOnly}
        onClick={run}
        title={
          readOnly
            ? t("This board is read-only")
            : t("Creates the ticket and starts the agent once")
        }
      >
        {t(resume ? "Retry assignment" : privateFiles ? "Confirm and start" : "Create and assign")}
      </Button>
    </>
  );

  return (
    <TurnCard
      kind="ticket-proposal"
      density={density}
      className="card turncard-ticket"
      data-kind="ticket-proposal"
      data-proposal={proposal.id}
      label={`${requestLabel}: ${proposal.title}`}
      icon={
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
          <path d="M2.5 4.5a1 1 0 0 1 1-1h9a1 1 0 0 1 1 1v2a1.25 1.25 0 0 0 0 2.5v2a1 1 0 0 1-1 1h-9a1 1 0 0 1-1-1v-2a1.25 1.25 0 0 0 0-2.5v-2z" />
        </svg>
      }
      kindLabel={
        <>
          <span>{requestLabel}</span>
          {ticketKey ? (
            <span className="num text-ink-400">{ticketKey}</span>
          ) : (
            <button
              type="button"
              className="turncard-id-btn"
              title={`${t("Proposal ID")}: ${proposal.id}`}
              aria-label={copied ? t("Copied") : `${t("Copy ID")}: ${proposal.id}`}
              onClick={copyId}
            >
              {copied ? t("Copied") : `#${privateFiles ? proposal.id.slice(-8) : proposal.id.slice(0, 8)}`}
            </button>
          )}
        </>
      }
      status={status}
      footer={footer}
    >
      <p className="turncard-title">{proposal.title}</p>
      {privateFiles && ticketKey ? (
        <details className="text-secondary text-ink-300">
          <summary className="cursor-pointer">{t("Request and shared files")}</summary>
          <p className="break-words whitespace-pre-wrap">{proposal.brief}</p>
        </details>
      ) : (
        <p className="text-secondary text-ink-300 break-words whitespace-pre-wrap">{proposal.brief}</p>
      )}
      <dl className="turncard-fields" aria-label={t("What this assigns")}>
        <div className="turncard-field">
          <dt>{privateFiles ? t(ticketKey ? "Initial access" : "Access") : t("Project")}</dt>
          <dd>
            {privateFiles ? t("Private · Workspace owners and this agent") : (
              <>
                <bdi>{proposal.project}</bdi>{" "}
                <span className="text-ink-400">· {t("Everyone in the company")}</span>
              </>
            )}
          </dd>
        </div>
        <div className="turncard-field">
          <dt>{t(privateFiles && ticketKey ? "Requested agent" : "Assignee")}</dt>
          <dd className="turncard-assignee-row">
            <span className="font-medium text-ink-100">
              <bdi>{proposal.agent.name}</bdi>
            </span>
            {!(privateFiles && ticketKey) && <span className="turncard-perm-note">{t("uses your permissions")}</span>}
          </dd>
        </div>
        {result && result.agent && (
          <div className="turncard-field">
            <dt>{t("Run by")}</dt>
            <dd className="break-words"><bdi>{result.agent}</bdi></dd>
          </div>
        )}
        {proposal.artifacts.length > 0 && (
          <div className="turncard-field">
            <dt>{t("Input artifacts")}</dt>
            <dd className="break-words">
              <ul>
                {proposal.artifacts.map(({ artifact_id, version }) => (
                  <li key={artifact_id}>
                    <bdi>{artifact_id}</bdi> · {t("Version {n}").replace("{n}", String(version))}
                  </li>
                ))}
              </ul>
            </dd>
          </div>
        )}
        {!proposal.ticket && !created && (
          <div className="turncard-field">
            <dt>{t("Capabilities")}</dt>
            <dd>
              {proposal.tools.length === 0 ? (
                t("None")
              ) : (
                <>
                  <div className="turncard-cap-chips">
                    {capabilities.map((group) => (
                      <span
                        key={group.id}
                        className="turncard-cap-chip"
                        data-optin={group.optIn || undefined}
                      >
                        {t(group.label)}
                      </span>
                    ))}
                  </div>
                  <details className="turncard-receipt">
                    <summary>
                      <span className="turncard-receipt-toggle">
                        <span className="turncard-receipt-caret" aria-hidden="true">▸</span>
                        <span className="turncard-receipt-show">
                          {t("Show {n} tools").replace("{n}", () => String(proposal.tools.length))}
                        </span>
                        <span className="turncard-receipt-hide">
                          {t("Hide {n} tools").replace("{n}", () => String(proposal.tools.length))}
                        </span>
                      </span>
                    </summary>
                    <div className="turncard-receipt-details">
                      <dl className="turncard-fields">
                        {capabilities.map((group) => (
                          <div key={group.id} className="turncard-field">
                            <dt>{t(group.label)}</dt>
                            <dd className="font-mono text-micro text-ink-300">{group.tools.join(", ")}</dd>
                          </div>
                        ))}
                      </dl>
                    </div>
                  </details>
                </>
              )}
            </dd>
          </div>
        )}
      </dl>
      {result && <ProposalResults result={result} />}
      {error && (
        <p className={`text-micro ${error.unconfirmed ? "text-warn" : "text-fail"}`} role="alert">
          {error.unconfirmed && error.message !== t("The board did not confirm the proposal outcome.") &&
            `${t("The board did not confirm the proposal outcome.")} `}
          {error.message}
        </p>
      )}
    </TurnCard>
  );
}
