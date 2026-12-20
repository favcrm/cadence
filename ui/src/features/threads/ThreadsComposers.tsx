import { useState } from "react";
import { ApiError, api } from "../../lib/api";
import { fmtTime } from "../../lib/fmt";
import { useTranslate } from "../../lib/locale";
import { onPrivateSessionReset, withPrivateOperation } from "../../lib/privateSession";
import type { Agent } from "../../lib/types";
import { displayUiNotice, type UiNotice } from "../../lib/uiNotice";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import AgentAvatar, { lookFor } from "../agents/AgentAvatar";
import { activeTasks } from "../agents/AgentBlocks";
import { lifecycleBadge, lifecycleOf } from "../agents/agentView";
import Composer from "../app-shell/chat/Composer";
import { attachItems, removeAttach, setComposerContent } from "../app-shell/chat/composerStore";
import { asEntry, newMessageId, type ThreadEntry } from "../home/thread";
import { IssueRefLink } from "./IssueRefLink";
import { ThreadComposerFrame } from "./ThreadChatParts";
import { type ConversationRow, type ThreadMessage, type TopicPost } from "./threadsClient";
import { initialOf, type IssueProjects } from "./ThreadsTimelineRows";
import { boundedQuote, contextualReplyText, dmExpectation } from "./threadsView";

/** Envelope ids per composer scope, surviving a remount: a draft DM that
 *  lands as a real row swaps components under the same `threads:<alias>`
 *  key, and a repeat submit of the same envelope must reuse its client id
 *  (the daemon's idempotency), not mint a new message. Bounded so a long
 *  session can't grow it without limit. */
export const envelopeIds = new Map<string, { key: string; id: string }>();
onPrivateSessionReset(() => envelopeIds.clear());
export function envelopeId(scope: string, contentKey: string): string {
  const held = envelopeIds.get(scope);
  if (held && held.key === contentKey) return held.id;
  const id = newMessageId();
  envelopeIds.delete(scope);
  envelopeIds.set(scope, { key: contentKey, id });
  if (envelopeIds.size > 64) {
    const oldest = envelopeIds.keys().next().value;
    if (oldest !== undefined) envelopeIds.delete(oldest);
  }
  return id;
}

/** CAD-1591 contextual "Reply as you" context: the recorded sender of one
 *  pair-transcript message the operator is answering as themselves. The
 *  captured uid is the recipient constraint (`expected_recipient_uid`) sent
 *  on every attempt, so a replaced participant is refused, never silently
 *  re-addressed. Held in page state — never the URL, so a reload or a
 *  copied link cannot fabricate a reply context. */
export interface ReplyIntent {
  /** The recipient's DM route: the recorded sender's alias. */
  alias: string;
  /** The recorded sender's durable uid — the recipient constraint. */
  senderUid: string;
  /** The recorded sender's display label for the strip. */
  sender: string;
  /** The original message's id, quoted in the strip and the sent text. */
  messageId: string;
  created: number;
  /** The original body (the strip and the sent text bound it). */
  body: string;
  /** Back to the pair conversation under the list filters it was read
   *  with — the strip's backlink. */
  backHref: string;
  conversationTitle: string;
  /** Set when this intent's send was accepted; the context stays until an
   *  explicit cancel so post-submit edits keep their reply context. */
  sent?: boolean;
}

/** The composer scope of a contextual reply: the recorded sender uid and
 *  the original message id, so an in-flight or parked reply bundle can
 *  never land on the plain DM draft or another message's reply. */
export function replyScope(intent: Pick<ReplyIntent, "senderUid" | "messageId">): string {
  return `threads-reply:${intent.senderUid}:${intent.messageId}`;
}

/** Drop one composer's draft bundle: text/refs and every queued row. Used
 *  only for a scoped reply the operator explicitly cancels. */
export function clearScopedDraft(scope: string): void {
  setComposerContent(scope, "", []);
  for (const item of attachItems(scope)) removeAttach(scope, item.key);
}

/** Parse a thread page's entries, dropping any the Home model rejects. */
export function threadEntries(raw: unknown[]): ThreadEntry[] {
  return raw.map(asEntry).filter((e): e is ThreadEntry => e !== null);
}

/** Rows per read. */
export const PAGE = 50;

/** One read: the rows of this conversation's kind, and its cursors. */
export type Pulled = {
  entries?: ThreadEntry[];
  posts?: TopicPost[];
  messages?: ThreadMessage[];
  withheld?: string | null;
  /** The DM read's issue order, separate from entry sequence/cursors. */
  read?: number;
  cursor: number;
  /** Raw rows remain below the backward boundary. */
  more_before: boolean;
  /** The LOWEST seq this page scanned: the backward continuation, present
   *  even when the page kept nothing (the daemon's `scanned_before`). */
  scanned_before: number | null;
  /** The daemon scanned a full page: raw rows may remain past `cursor`.
   *  This is the continuation decision now that a projection can filter a
   *  whole page away — a page can be full without keeping a single row, and
   *  empty without being the end. Absent on an older daemon. */
  more_after?: boolean;
  /** A forward read may have rows past `cursor`. Fallback only, for a
   *  daemon that does not report `more_after`. */
  full: boolean;
};

/** The oldest row of a page (pages are ascending). A FALLBACK only: the
 *  `before` continuation is `scanned_before` (see `earlierBoundary`), which
 *  a page that kept no rows still carries. */
export function oldestOf(p: Pulled): number | null {
  return p.entries?.[0]?.seq ?? p.posts?.[0]?.seq ?? p.messages?.[0]?.seq ?? null;
}

/** Merge rows by seq: dedupe, keep seq order, never drop a loaded row. */
export function mergeBySeq<T extends { seq: number }>(cur: T[] | null, incoming: T[]): T[] {
  const bySeq = new Map<number, T>();
  for (const r of [...(cur ?? []), ...incoming]) bySeq.set(r.seq, r);
  return [...bySeq.values()].sort((a, b) => a.seq - b.seq);
}

export function OperatorComposer({
  alias,
  agent,
  writeBlock,
  onSent,
  reply,
  onReplyCancel,
  onReplySent,
}: {
  alias: string;
  /** The recipient's roster row when it is live, else undefined. */
  agent?: Agent;
  writeBlock: string | null;
  onSent: () => void;
  /** The contextual reply this DM view is carrying, else null. */
  reply?: ReplyIntent | null;
  onReplyCancel?: () => void;
  onReplySent?: (intent: ReplyIntent) => void;
}) {
  // One client id per logical envelope: an exact retry after a failed
  // attempt reuses it (one DM, not two); any change to the submitted
  // body, refs or attachments mints a new id. The id lives in a module
  // map, so a draft→row remount of this composer keeps the same id.
  const t = useTranslate();
  const [notice, setNotice] = useState<UiNotice | null>(null);
  // A contextual reply owns its own composer scope (sender uid + original
  // message id): the plain DM draft is untouched, and a parked or
  // in-flight reply can never migrate into another conversation.
  const scope = reply ? replyScope(reply) : `threads:${alias}`;
  return (
    <ThreadComposerFrame
      showModes={false}
      allowAsk={false}
      helper={t(dmExpectation(agent))}
      notice={notice ? displayUiNotice(notice, t) : null}
    >
      {reply && onReplyCancel && <ReplyStrip reply={reply} onCancel={onReplyCancel} />}
      <Composer
        density="full"
        block={writeBlock}
        storeKey={scope}
        onSend={async ({ body, refs, attachments }) => {
          // A contextual reply sends the typed text plus the bounded quote
          // as ordinary message text — context, never a routing field.
          const text = reply
            ? contextualReplyText(body.trim(), { id: reply.messageId, body: reply.body })
            : body;
          const key = JSON.stringify({
            alias,
            body: text,
            refs,
            attachments: (attachments ?? []).map((a) => ({ id: a.id })),
            reply: reply?.messageId ?? null,
          });
          const id = envelopeId(scope, key);
          try {
            await withPrivateOperation(async (op) => {
              // The captured sender uid pins the recipient on every attempt
              // — plain sends carry no constraint.
              await api.threadSend(alias, text, id, refs, undefined, undefined, attachments, op, undefined, reply?.senderUid);
              op.assertCurrent();
              envelopeIds.delete(scope);
              onSent();
              // Only a contextual send completes a reply, and only the
              // exact intent this composer submitted — an older in-flight
              // send can never clear a newer reply to another message.
              if (reply) onReplySent?.(reply);
            });
            setNotice(null);
          } catch (e) {
            // A lost response cannot establish whether the server accepted it.
            setNotice({
              key: e instanceof ApiError && e.status >= 400 && e.status < 500
                ? "Send refused. Your draft is kept. "
                : "Delivery uncertain — check history before retrying. Your draft is kept. ",
              detail: e instanceof Error ? e.message : String(e),
            });
            throw e;
          }
        }}
        onNotice={setNotice}
        refocusAfterSend
        attach
        ariaLabel={reply
          ? t("Reply to {alias} as you").replace("{alias}", () => alias)
          : t("Message to {alias}").replace("{alias}", () => alias)}
        placeholder={reply
          ? t("Reply as you to {alias}…").replace("{alias}", () => alias)
          : t("Message {alias}…").replace("{alias}", () => alias)}
        className="card p-2.5 relative"
      />
    </ThreadComposerFrame>
  );
}

/** CAD-1591: the contextual reply banner above a DM composer. It names the
 *  operator-authored reply explicitly ("Replying as you"), shows the
 *  original message's id, time and a bounded excerpt, and links back to
 *  the pair conversation it came from. The quote travels inside the sent
 *  body as ordinary text — it is context, never a routing field. Cancel
 *  drops the scoped reply draft and the context. */
export function ReplyStrip({ reply, onCancel }: { reply: ReplyIntent; onCancel: () => void }) {
  const t = useTranslate();
  return (
    <div className="threads-replyctx">
      <div className="threads-replyctx-head">
        <strong>
          {t("Replying as you to {alias}").replace("{alias}", () => reply.alias)}
        </strong>
        <Button variant="ghost" size="sm" onClick={onCancel}>
          {t("Cancel reply")}
        </Button>
      </div>
      <blockquote className="threads-replyctx-quote">
        {boundedQuote(reply.body)}
      </blockquote>
      <div className="threads-replyctx-meta">
        <span className="threads-ref">
          {t("{sender} · message {id} · {at}")
            .replace("{sender}", () => reply.sender)
            .replace("{id}", () => reply.messageId)
            .replace("{at}", () => fmtTime(reply.created))}
        </span>
        <Link href={reply.backHref} className="threads-ref">{reply.conversationTitle}</Link>
      </div>
      <p className="threads-note">
        {reply.sent
          ? t("Reply queued — the context stays until you cancel this reply.")
          : t("Your message and this quote go to {alias} — nothing is sent as an agent.")
              .replace("{alias}", () => reply.alias)}
      </p>
    </div>
  );
}

/** The DM's recipient context strip: the live roster's avatar, lifecycle
 *  badge and first active task as the recorded work context. An agent
 *  absent from a loaded roster — removed or otherwise unregistered —
 *  says so; while the roster is still loading nothing is claimed. */
export function DmContext({
  alias,
  agents,
  issueProjects,
}: {
  alias: string;
  /** The live roster; null while it loads. */
  agents: Agent[] | null;
  issueProjects: IssueProjects;
}) {
  const t = useTranslate();
  const agent = agents?.find((a) => a.alias === alias);
  const badge = agent ? lifecycleBadge(agent, t) : null;
  const task = agent ? activeTasks(agent)[0] : undefined;
  const issueProject = task?.issue ? issueProjects.get(task.issue) : undefined;
  return (
    <div className="threads-recipient">
      {agent ? (
        <AgentAvatar
          slug={lookFor(agent.alias)}
          active={lifecycleOf(agent) === "active"}
          still={lifecycleOf(agent) !== "active"}
          size={26}
        />
      ) : (
        <span aria-hidden className="threads-avatar">{initialOf(alias)}</span>
      )}
      <span className="threads-recipient-line">
        <strong>{t("To {alias}").replace("{alias}", () => alias)}</strong>
        {badge && (
          <span className={`stateb tone-${badge.tone}`}>
            <i aria-hidden="true" />
            {badge.label}
          </span>
        )}
        {!agent && (
          <span className="threads-ref">
            {agents !== null
              ? t("Not in the live roster — removed or unavailable")
              : t("Loading roster…")}
          </span>
        )}
      </span>
      <span className="threads-recipient-work">
        {task ? (
          <>
            {task.issue ? <IssueRefLink id={task.issue} project={issueProject} /> : null}
            <span className="threads-ref">{task.title ?? task.task}</span>
          </>
        ) : agent ? (
          <span className="threads-ref">{t("No recorded work context")}</span>
        ) : null}
      </span>
    </div>
  );
}

/** Agent-to-agent conversations have no composer. The honest generic
 *  action opens a plain direct message to one chosen participant — no
 *  reply context, no quote. Contextual replies live on each transcript
 *  message ("Reply as you"), pinned to that message's recorded sender. */
export function ReplyBar({
  row,
  openDm,
  writeBlock,
}: {
  row: ConversationRow;
  openDm: (alias: string) => void;
  writeBlock: string | null;
}) {
  const t = useTranslate();
  const agents = row.participants.filter((p) => p.kind === "agent" && !p.removed && p.alias);
  return (
    <div className="threads-reply">
      <span>{t("Agent conversation · read only.")}</span>
      {agents.map((p) => (
        <Button
          key={p.uid ?? p.alias ?? "agent"}
          variant="secondary"
          size="sm"
          disabled={writeBlock !== null}
          title={writeBlock ?? undefined}
          onClick={() => openDm(p.alias as string)}
        >
          {t("Message {alias}").replace("{alias}", () => p.alias as string)}
        </Button>
      ))}
    </div>
  );
}
