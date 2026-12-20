import { useId, useMemo, useState, type ReactNode } from "react";
import { useTranslate } from "../../lib/locale";
import type { MentionBadgeStatus } from "../threads/mentionStatus";
import { foldable, inlineTokens, lineCount, segments, type Inline } from "./operatorText";

/** CAD-1168 (approved mock): "Assistant 09:33" label above the body, no
 *  avatars. Home, the app panes, agent chats and Threads share it; density
 *  only changes the body text size. CAD-2362 (operator decision): the
 *  operator's own bubble carries no "You" row — its side and tint say who
 *  sent it — and its time sits under the bubble, shown on hover or focus
 *  (always on touch). `showName` keeps the row for an outgoing message that
 *  another person sent (a shared thread). `atAlways` keeps a delivery state
 *  ("sending…", "not sent") visible: it is information, not a timestamp. */
export function Bubble({
  who,
  at,
  children,
  me,
  live,
  showName,
  atAlways,
  avatar,
}: {
  who: string;
  at?: string;
  children: ReactNode;
  me?: boolean;
  /** CAD-1462: subtle right-aligned live state on the name row (the
   *  mock's `.who .live`) — the working indicator for the turn this
   *  row belongs to. */
  live?: ReactNode;
  showName?: boolean;
  atAlways?: boolean;
  avatar?: ReactNode;
}) {
  if (me && !showName) {
    return (
      <div className="min-w-0 ml-6 text-right chat-me" data-chat-message="user">
        <span className="sr-only">{who}</span>
        <div className="min-w-0">{children}</div>
        {at ? (
          <div className="chat-me-at num" data-always={atAlways ? "" : undefined}>
            {at}
          </div>
        ) : null}
      </div>
    );
  }
  const inner = (
    <>
      <div className={`flex items-baseline gap-2 text-micro text-ink-500 mb-1.5 ${me ? "justify-end" : ""}`}>
        <span className="text-label font-medium text-ink-200">{who}</span>
        {at ? <span className="num">{at}</span> : null}
        {live ? <span className="chat-live num">{live}</span> : null}
      </div>
      <div className="min-w-0">{children}</div>
    </>
  );
  if (avatar && !me) {
    return (
      <div className="min-w-0 flex items-start gap-2.5" data-chat-message="assistant">
        <div className="shrink-0 mt-0.5" aria-hidden="true">{avatar}</div>
        <div className="min-w-0 flex-1">{inner}</div>
      </div>
    );
  }
  return (
    <div className={`min-w-0 ${me ? "ml-6 text-right" : ""}`} data-chat-message={me ? "user" : "assistant"}>
      {inner}
    </div>
  );
}

function MentionStatusGlyph({ status }: { status: MentionBadgeStatus }) {
  if (status.state === "queued") {
    return (
      <span className="op-mention-ind" aria-hidden="true">
        <span className="op-mention-spinner" />
      </span>
    );
  }
  if (status.state === "failed") {
    return (
      <span className="op-mention-ind" aria-hidden="true">
        <span className="op-mention-bang">!</span>
      </span>
    );
  }
  return (
    <span className="op-mention-ind op-mention-tick" aria-hidden="true">
      <svg
        width="11"
        height="11"
        viewBox="0 0 12 12"
        fill="none"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
        strokeLinejoin="round"
      >
        <path d="M2.2 6.4L4.9 9.1L9.8 3.2" />
      </svg>
    </span>
  );
}

/** One inline token as React text — never markup (CAD-2362). */
function InlineToken({
  token,
  mentionStatus,
}: {
  token: Inline;
  mentionStatus?: ReadonlyMap<string, MentionBadgeStatus>;
}) {
  switch (token.kind) {
    case "code":
      return <code className="op-code">{token.text}</code>;
    case "strong":
      return <strong>{token.text}</strong>;
    case "em":
      return <em>{token.text}</em>;
    case "link":
      return (
        <a className="lnk" href={token.href} target="_blank" rel="noopener noreferrer">
          {token.text}
        </a>
      );
    case "mention": {
      const status = mentionStatus?.get(token.handle);
      return (
        <span
          className="op-mention"
          data-mention={token.handle}
          data-mention-status={status?.state}
          title={status?.label}
        >
          <span>{token.text}</span>
          {status ? (
            <>
              <MentionStatusGlyph status={status} />
              <span className="sr-only">{` (${status.label})`}</span>
            </>
          ) : null}
        </span>
      );
    }
    default:
      return <>{token.text}</>;
  }
}

/** Operator prose with its inline marks, line breaks as typed. */
export function OperatorInline({
  text,
  command,
  mentionStatus,
  mentionNames,
}: {
  text: string;
  command?: string;
  mentionStatus?: ReadonlyMap<string, MentionBadgeStatus>;
  mentionNames?: readonly string[];
}) {
  const tokens = useMemo(
    () => inlineTokens(command ? text.slice(command.length) : text, mentionNames),
    [text, command, mentionNames],
  );
  return (
    <span className="whitespace-pre-wrap">
      {command && <code className="op-code" data-skill-command="">{command}</code>}
      {tokens.map((tok, i) => (
        <InlineToken key={i} token={tok} mentionStatus={mentionStatus} />
      ))}
    </span>
  );
}

/**
 * CAD-2362: the operator's own message on every chat surface — inline
 * Markdown, a pasted payload or fenced block as a code block, and a long
 * message folded after `FOLD_LINES` lines with its line count, Show all and
 * Copy. Copy takes the text as written (a form answer's readable lines).
 */
export function OperatorText({
  text,
  highlightSkillCommand = false,
  mentionStatus,
  mentionNames,
}: {
  text: string;
  highlightSkillCommand?: boolean;
  mentionStatus?: ReadonlyMap<string, MentionBadgeStatus>;
  mentionNames?: readonly string[];
}) {
  const t = useTranslate();
  const parts = useMemo(() => segments(text), [text]);
  const fold = useMemo(() => foldable(parts), [parts]);
  const [open, setOpen] = useState(false);
  const bodyId = useId();
  // Match the leading workspace skill tag only; this is syntax, not a receipt.
  const command = highlightSkillCommand ? /^\/skill:[a-z0-9][a-z0-9-]{0,31}(?=\s|$)/.exec(text)?.[0] : undefined;
  const body = parts.map((s, i) =>
    s.kind === "code" ? (
      <pre key={i} className="op-pre num" data-lang={s.lang ?? undefined}>
        {s.text}
      </pre>
    ) : (
      <OperatorInline
        key={i}
        text={s.text}
        command={i === 0 ? command : undefined}
        mentionStatus={mentionStatus}
        mentionNames={mentionNames}
      />
    ),
  );
  if (!fold) return <>{body}</>;
  const lines = lineCount(parts);
  return (
    <div className="op-fold" data-open={open ? "" : undefined}>
      {/* Focus landing on a clipped link opens the message, so it is never invisible. */}
      <div className="op-fold-body" id={bodyId} onFocus={() => setOpen(true)}>
        {body}
      </div>
      <div className="op-fold-foot">
        <span className="num">
          {parts.some((s) => s.kind === "code" && s.lang === "json") ? "JSON · " : ""}
          {lines} {t("lines")}
        </span>
        <span className="op-fold-actions">
          <button type="button" className="lnk" aria-expanded={open} aria-controls={bodyId} onClick={() => setOpen((o) => !o)}>
            {open ? t("Show less") : t("Show all")}
          </button>
          <CopyControl text={text} label={t("Copy message")} />
        </span>
      </div>
    </div>
  );
}

/** The one Copy affordance for an answer, hover/focus-revealed in the turn
 *  head so it never sits on top of the answer text. With a `label` it is a
 *  plain always-visible link (a folded operator message's foot). */
export function CopyControl({ text, label, userCopy = false }: { text: string; label?: string; userCopy?: boolean }) {
  const t = useTranslate();
  const [copied, setCopied] = useState(false);
  return (
    <button
      type="button"
      className={label ? "lnk" : "lnk turn-copy"}
      aria-label={label ?? t("Copy answer")}
      data-user-copy={userCopy || undefined}
      onClick={() => {
        void navigator.clipboard
          ?.writeText(text)
          .then(() => {
            setCopied(true);
            window.setTimeout(() => setCopied(false), 1600);
          })
          .catch(() => undefined);
      }}
    >
      {copied ? t("Copied") : t("Copy")}
    </button>
  );
}
