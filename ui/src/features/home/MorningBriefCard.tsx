import { useContext, useId, useMemo, useState } from "react";
import { useLocale } from "../../lib/locale";
import { TurnCard, type CardDensity } from "../../ui/TurnCard";
import type { ThreadEntry } from "./thread";
import { HomeViewerName } from "./homeViewer";
import { ISSUE_REF_ID } from "./chatCards";

type TicketState = "ready" | "blocked" | "due" | "updated";
type Ticket = { id: string; title: string; detail: string; state: TicketState };
type Brief = { summary: string; pending_approvals: number; alerts: string[]; tickets: Ticket[] };

function briefPayload(value: unknown): Brief | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const brief = value as Record<string, unknown>;
  if (brief.version !== 1 || typeof brief.summary !== "string" ||
      typeof brief.pending_approvals !== "number" || !Number.isInteger(brief.pending_approvals) || brief.pending_approvals < 0 ||
      !Array.isArray(brief.alerts) || !brief.alerts.every((alert) => typeof alert === "string") || !Array.isArray(brief.tickets)) return null;
  const seen = new Set<string>();
  for (const ticket of brief.tickets) {
    if (!ticket || typeof ticket.id !== "string" || !ISSUE_REF_ID.test(ticket.id) ||
        seen.has(ticket.id) || typeof ticket.title !== "string" || !ticket.title.trim() ||
        typeof ticket.detail !== "string" || typeof ticket.state !== "string" ||
        !Object.hasOwn(stateLabels, ticket.state)) return null;
    seen.add(ticket.id);
  }
  return value as Brief;
}

const stateLabels: Record<TicketState, string> = { ready: "Ready to start", blocked: "Blocked", due: "Due", updated: "Recently updated" };

function StateIcon({ state }: { state: TicketState }) {
  return (
    <svg aria-hidden="true" viewBox="0 0 20 20" className="morningbrief-state" data-state={state}>
      <circle cx="10" cy="10" r="8" />
      {state === "blocked" ? <path d="M6.5 10h7" /> :
        state === "due" ? <path d="M10 5.5V10l3 2" /> :
          <path d="M6.5 10h7m-3-3 3 3-3 3" />}
    </svg>
  );
}

/** Tidy the known old generator's chrome without interpreting ticket prose. */
function legacyContent(text: string) {
  const lines = text.split(/\r?\n/);
  const date = lines[0]?.trim().match(/^\*\*Morning Brief \((\d{4}-\d{2}-\d{2})\)\*\*$/)?.[1];
  if (!date) return { text: text.trim(), date: null };

  const result: string[] = [];
  for (let i = 1; i < lines.length; i++) {
    const line = lines[i]!;
    if (/^_Daily brief runs .+ Tell me anytime to change the time, switch weekdays\/daily, or turn it off\._$/.test(line.trim())) continue;
    if (/^\*\*Routine alerts \(\d+\)\*\*$/.test(line.trim())) {
      const alerts: string[] = [];
      let removed = false;
      while (i + 1 < lines.length && /^\s*-\s/.test(lines[i + 1]!)) {
        const alert = lines[++i]!;
        if (/^\s*-\s+.+\s+\([^)]+\):\s*paused\s*\(reminder_cancelled\)\s*$/i.test(alert)) {
          removed = true;
          continue;
        }
        // The old formatter capped this section. Omitted routines may still need attention.
        const omitted = alert.match(/^\s*-\s+(?:…|\.\.\.)\s+and\s+(\d+)\s+more\s*$/i);
        if (omitted) alerts.push(`${omitted[1]} more not shown in the original brief.`);
        else alerts.push(alert.replace(/^\s*-\s+/, "• ").replace(/ \([^)]+\): (?=paused \(|last run )/, ": "));
      }
      if (alerts.length > 0) {
        result.push(removed ? "Routine alerts" : line.trim().slice(2, -2));
        result.push(...alerts);
      }
      continue;
    }
    const heading = line.match(/^\s*\*\*((?:Blocked tickets|Pending approvals|Due today or overdue|Updated in the last 24h) \(\d+\))\*\*\s*$/);
    result.push(heading ? heading[1]! : line.replace(/^(\s*)-\s+/, "$1• "));
  }
  return { text: result.join("\n").trim(), date };
}

export function MorningBriefCard({ entry, density = "full", onOpenIssue }: {
  entry: ThreadEntry;
  density?: CardDensity;
  onOpenIssue?: (id: string) => void;
}) {
  const { t, formatDate } = useLocale();
  const name = useContext(HomeViewerName);
  const [expanded, setExpanded] = useState(false);
  const listId = useId();
  const payload = entry.payload?.morning_brief;
  const brief = useMemo(() => briefPayload(payload), [payload]);
  const instant = entry.created ? new Date(entry.created) : null;
  const stamp = instant && !Number.isNaN(instant.getTime()) ? instant : null;
  const viewerName = name?.trim();
  const greeting = viewerName ? t("Good morning, {name}.").replace("{name}", () => viewerName) : t("Good morning.");
  const rows = brief ? (expanded ? brief.tickets : brief.tickets.slice(0, 3)) : [];
  const legacy = useMemo(() => brief ? null : legacyContent(entry.text), [brief, entry.text]);
  return (
    <TurnCard
      kind="morning-brief"
      label={t("Morning brief")}
      kindLabel={t("Morning brief")}
      density={density}
      className="card chatcard morningbrief w-full border border-ink-700"
      bodyClassName="chatcard-body"
      data-kind="morning-brief"
      icon={
        <svg aria-hidden="true" viewBox="0 0 24 24">
          <path d="M2 17h20M6 21h12M6 17a6 6 0 0 1 12 0M12 2v4M4 6l2 2M20 6l-2 2M1 11l2 1M23 11l-2 1" />
        </svg>
      }
      headerAction={stamp ? (
        <time className="morningbrief-time" dateTime={entry.created ?? undefined}>
          {formatDate(stamp, { weekday: "short", day: "numeric", month: "short", hour: "numeric", minute: "2-digit" })}
        </time>
      ) : legacy?.date && (
        <time className="morningbrief-time" dateTime={legacy.date}>{legacy.date}</time>
      )}
    >
      <div className="morningbrief-intro">
        <h2 className="turncard-title">{greeting}</h2>
        {brief?.summary && <p>{brief.summary}</p>}
        {legacy && <div className="morningbrief-legacy">{legacy.text || t("No action needed.")}</div>}
      </div>
      {brief && (brief.pending_approvals > 0 || brief.alerts.length > 0) && (
        <div className="morningbrief-notices">
          {brief.pending_approvals > 0 && (
            <span>
              {t(brief.pending_approvals === 1 ? "{count} pending approval" : "{count} pending approvals")
                .replace("{count}", String(brief.pending_approvals))}
            </span>
          )}
          {brief.alerts.map((alert, i) => <span key={i}>{alert}</span>)}
        </div>
      )}
      {rows.length > 0 && (
        <ul id={listId} className="recordcard-list recordcard-rows morningbrief-rows" aria-label={t("Priority tickets")}>
          {rows.map((ticket) => {
            const content = (
              <>
                <StateIcon state={ticket.state} />
                <strong>{ticket.title}</strong>
                <span className="recordcard-time">
                  {ticket.id}
                  {onOpenIssue && <svg aria-hidden="true" viewBox="0 0 20 20"><path d="m8 5 5 5-5 5" /></svg>}
                </span>
                <span className="recordcard-snippet">
                  {t(stateLabels[ticket.state])}{ticket.detail ? ` · ${ticket.detail}` : ""}
                </span>
              </>
            );
            return (
              <li className="recordcard-row" key={ticket.id}>
                {onOpenIssue ? (
                  <button type="button" className="recordcard-rowbtn" onClick={() => onOpenIssue(ticket.id)}>{content}</button>
                ) : (
                  <div className="recordcard-rowbtn morningbrief-static">{content}</div>
                )}
              </li>
            );
          })}
        </ul>
      )}
      {brief && brief.tickets.length > 3 && (
        <button
          type="button"
          className="morningbrief-more"
          aria-expanded={expanded}
          aria-controls={listId}
          onClick={() => setExpanded((open) => !open)}
        >
          {expanded ? t("Show fewer") : t("View all {count} flagged tickets").replace("{count}", String(brief.tickets.length))}
          <svg aria-hidden="true" viewBox="0 0 20 20"><path d="M3 10h14m-6-6 6 6-6 6" /></svg>
        </button>
      )}
    </TurnCard>
  );
}
