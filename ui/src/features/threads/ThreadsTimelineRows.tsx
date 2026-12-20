import { useCallback, useContext, useRef } from "react";
import { fmtTime } from "../../lib/fmt";
import { useTranslate } from "../../lib/locale";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import { issuePath } from "../issues/model";
import type { ThreadEntry } from "../home/thread";
import { IssueRefLink, OpenWorkItem } from "./IssueRefLink";
import { StageLabel, Turn } from "./ThreadChatParts";
import type {
  ConversationRow,
  DeliveryState,
  Participant,
  PostDelivery,
  ThreadMessage,
  TopicPost,
} from "./threadsClient";
import { participantLabel, rendersMarkdown, replyTarget } from "./threadsView";

export const KIND_LABEL: Record<ConversationRow["kind"], string> = {
  pair: "Agents",
  operator: "You ↔ agent",
  group: "Group",
  unknown: "Unknown sender",
};

/** Issue id -> project key, from the board's issue cards (the app's join). */
export type IssueProjects = Map<string, string>;
/** CAD-2387: the opener and known-id test for issue ids inside a Markdown
 *  turn. It is the refs row's path (OpenWorkItem + issueProjects), so an id
 *  the board has no card for stays plain text. Both are stable wrappers that
 *  read the latest values from refs: a new opener or a refreshed issue map
 *  must not change the Markdown component identity, or the turn would
 *  remount and drop focus, selection and scroll. */
export function useIssueLinks(issueProjects: IssueProjects): {
  onOpenIssue: ((id: string) => void) | undefined;
  knownIssue: (id: string) => boolean;
} {
  const open = useContext(OpenWorkItem);
  const latest = useRef({ open, issueProjects });
  latest.current = { open, issueProjects };
  const onOpenIssue = useCallback((id: string) => latest.current.open?.(id), []);
  const knownIssue = useCallback((id: string) => latest.current.open !== null && latest.current.issueProjects.has(id), []);
  return { onOpenIssue: open ? onOpenIssue : undefined, knownIssue };
}
export function issueProjectMap(issues: { id: string; project: string }[]): IssueProjects {
  return new Map(issues.map((i) => [i.id, i.project]));
}

/** Live members of a group: current subscribers, not removed. */
export function liveMembers(row: ConversationRow): Participant[] {
  return row.participants.filter((p) => p.kind === "agent" && !p.removed && p.alias);
}

/** A row's second line from real data only: the last preview; else a group's
 *  post and member counts; else a direct thread's label. */
export function rowDescriptor(row: ConversationRow, t: (english: string) => string = (english) => english): string {
  if (row.last) {
    // A withheld cloud preview is empty on purpose; say so rather than
    // rendering a blank second line.
    return row.last.cloud_withheld
      ? t("Cloud content unavailable")
      : row.last.preview;
  }
  if (row.kind === "group") {
    const members = liveMembers(row).length;
    const parts = [`${members} ${t(members === 1 ? "member" : "members")}`];
    if (row.posts !== undefined) parts.unshift(`${row.posts} ${t(row.posts === 1 ? "post" : "posts")}`);
    return parts.join(" · ");
  }
  if (row.kind === "operator") return t("Direct thread");
  return t("No messages");
}

/** The initial shown in a participant's identity circle. */
export function initialOf(label: string): string {
  return label.trim().charAt(0).toUpperCase() || "?";
}

/** Stages the daemon's `payload.delivery` may carry and the page shows. */
export const STAGES = new Set<string>(["queued", "claimed", "available", "running", "completed", "failed", "unknown", "refused", "interrupted"]);

/** An operator DM entry from the agent's thread. Its stage is the daemon's
 *  `payload.delivery.state`, present only for a message-linked entry; an
 *  unlinked entry or an unknown state shows no stage. `payload.refs` are
 *  the cited subjects the send carried, and a verified `payload.human`
 *  the recorded owner behind an owner write — both shown, never inferred. */
export function EntryRow({ entry, issueProjects }: { entry: ThreadEntry; issueProjects: IssueProjects }) {
  const t = useTranslate();
  const issueLinks = useIssueLinks(issueProjects);
  const delivery = entry.payload?.delivery as { state?: unknown } | undefined;
  const stage = typeof delivery?.state === "string" && STAGES.has(delivery.state) ? delivery.state : null;
  const refs = Array.isArray(entry.payload?.refs)
    ? (entry.payload.refs as { kind?: unknown; id?: unknown }[]).filter(
        (r): r is { kind: string; id: string } => typeof r?.kind === "string" && typeof r?.id === "string",
      )
    : [];
  const human = entry.payload?.human as { display?: unknown } | null | undefined;
  const senderName =
    entry.role === "operator" && typeof human?.display === "string" && human.display.trim() !== ""
      ? human.display
      : null;
  const who = entry.role === "operator"
    ? senderName ?? t("Operator (name unknown)")
    : entry.role === "agent" ? t("Agent") : t("System");
  return (
    <article className="threads-msg" data-role={entry.role}>
      <Turn who={who} at={entry.created ? fmtTime(entry.created) : undefined} me={entry.role === "operator"} showName markdown={rendersMarkdown(entry)} {...issueLinks} state={stage}>
        {entry.text}
      </Turn>
      {refs.length > 0 && (
        <div className="threads-refs">
          {refs.map((r) => {
            const project = issueProjects.get(r.id);
            if (r.kind === "issue") return <IssueRefLink key={`issue:${r.id}`} id={r.id} project={project} />;
            return project ? (
              <Link key={`${r.kind}:${r.id}`} href={issuePath(project, r.id)} className="threads-ref">{r.id}</Link>
            ) : (
              <span key={`${r.kind}:${r.id}`} className="threads-ref">{`${r.kind}:${r.id}`}</span>
            );
          })}
        </div>
      )}
    </article>
  );
}

export function MessageRow({
  message,
  issueProjects,
  writeBlock,
  onReply,
}: {
  message: ThreadMessage;
  issueProjects: IssueProjects;
  writeBlock: string | null;
  /** Set only in a pair timeline: opens the contextual operator reply. */
  onReply?: () => void;
}) {
  const t = useTranslate();
  const issueLinks = useIssueLinks(issueProjects);
  const issueProject = message.issue ? issueProjects.get(message.issue) : undefined;
  const routed = (message.routed ?? []).filter((r) => typeof r.id === "string");
  const recipient =
    message.recipient && message.recipient.kind !== "unknown"
      ? participantLabel(message.recipient, t)
      : null;
  // CAD-1591: a contextual reply is offered only where the recorded sender
  // identity pins a real recipient (agent kind, non-removed, uid + alias).
  const replyTo = onReply ? replyTarget(message) : null;
  return (
    <article className="threads-msg" data-role={message.sender.kind} data-state={message.state}>
      <Turn
        who={participantLabel(message.sender, t)}
        at={fmtTime(message.created)}
        me={message.sender.kind === "operator"}
        markdown={message.sender.kind === "agent" || message.sender.kind === "daemon"}
        {...issueLinks}
        state={message.state}
      >
        {message.cloud_withheld ? (
          <span className="threads-note" role="status">
            {t("Cloud content unavailable")}
          </span>
        ) : (
          message.body
        )}
      </Turn>
      {(message.issue || message.task_id || message.origin || routed.length > 0 || recipient) && (
        <div className="threads-refs">
          {recipient && (
            <span className="threads-ref">
              {t("To {name}").replace("{name}", () => recipient)}
            </span>
          )}
          {message.origin && (
            <span className="threads-ref">
              {t("Reply to message {id}").replace("{id}", () => message.origin as string)}
            </span>
          )}
          {message.issue && <IssueRefLink id={message.issue} project={issueProject} />}
          {message.task_id && <span className="threads-ref">{t("task {task}").replace("{task}", () => String(message.task_id))}</span>}
          {routed.map((r) => (
            <span key={r.id} className="threads-ref">
              {t("Reply routed · {source}").replace("{source}", () => t(SOURCE_LABEL[r.source] ?? r.source))}
              {" — "}
              <StageLabel state={receiptState(r.state)} />
            </span>
          ))}
        </div>
      )}
      {replyTo && (
        <div className="threads-msg-actions">
          <Button
            variant="secondary"
            size="sm"
            disabled={writeBlock !== null}
            title={writeBlock ?? undefined}
            onClick={onReply}
          >
            {t("Reply as you")}
          </Button>
        </div>
      )}
      {message.error && <p className="threads-msg-error" role="status">{message.error}</p>}
    </article>
  );
}

/** A routed copy's `source` as a readable label; unknown values stay verbatim. */
export const SOURCE_LABEL: Record<string, string> = {
  worker_result: "worker result",
  worker_notice: "worker notice",
  job_event: "job event",
  nudge: "nudge",
  topic_notice: "topic notice",
  kickoff: "kickoff",
  job_dispatch: "job dispatch",
};

/** Every delivery state, in display order: attention states first. */
export const RECEIPT_ORDER: DeliveryState[] = ["failed", "refused", "interrupted", "unknown", "pending", "queued", "claimed", "running", "available", "completed"];

/** A receipt's state for display: an unsupported string shows as Unknown, never a guessed stage. */
export function receiptState(state: string): DeliveryState {
  return (RECEIPT_ORDER as string[]).includes(state) ? (state as DeliveryState) : "unknown";
}

/** A topic post: its transcript body and each recipient's real receipt. */
export function PostRow({ post }: { post: TopicPost }) {
  const t = useTranslate();
  const operator = post.sender.alias === "operator";
  return (
    <article className="threads-msg" data-role={operator ? "operator" : "agent"}>
      <Turn who={operator ? t("You") : post.sender.alias} at={fmtTime(post.created)} me={operator}>
        {post.body}
      </Turn>
      {post.deliveries.length > 0 && <DeliveryFeedback deliveries={post.deliveries} />}
    </article>
  );
}

/** Delivery feedback from the post's real receipts only. One receipt names its
 *  recipient and state. Several show a count summary by actual state, which
 *  expands natively into each recipient's own row. */
export function DeliveryFeedback({ deliveries }: { deliveries: PostDelivery[] }) {
  const t = useTranslate();
  const counts = new Map<DeliveryState, number>();
  for (const d of deliveries) {
    const s = receiptState(d.state);
    counts.set(s, (counts.get(s) ?? 0) + 1);
  }
  const states = RECEIPT_ORDER.filter((s) => counts.has(s));
  const name = (d: PostDelivery) => (typeof d.alias === "string" && d.alias.trim() !== "" ? d.alias : t("Unknown recipient"));
  const removed = (d: PostDelivery) => (d.removed ? ` ${t("(removed)")}` : "");

  if (deliveries.length === 1) {
    const d = deliveries[0];
    return (
      <div className="threads-receipts" aria-label={t("Delivery to members")}>
        <span className="threads-receipt-name">{`${name(d)}${removed(d)} · `}</span>
        <StageLabel state={receiptState(d.state)} />
      </div>
    );
  }

  return (
    <div className="threads-receipts" aria-label={t("Delivery to members")}>
      <details className="threads-receipt-details">
        <summary>
          {states.map((s, i) => (
            <span key={s}>
              {i > 0 && " · "}
              <StageLabel state={s} /> {counts.get(s)}
            </span>
          ))}
        </summary>
        {states.includes("available") && (
          <p className="threads-note threads-receipt-note">{t("Available in the recipient’s inbox; not read or seen.")}</p>
        )}
        <ul className="threads-receipt-list">
          {deliveries.map((d) => (
            <li key={`${d.uid}:${d.message ?? ""}`} data-removed={d.removed || undefined}>
              <span className="threads-receipt-name">{`${name(d)}${removed(d)}`}</span>
              <StageLabel state={receiptState(d.state)} />
            </li>
          ))}
        </ul>
      </details>
    </div>
  );
}
