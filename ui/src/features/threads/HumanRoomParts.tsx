import { useMemo } from "react";
import { fmtTime } from "../../lib/fmt";
import { useTranslate } from "../../lib/locale";
import Button from "../../ui/Button";
import { IconPanelRight } from "../../ui/icons";
import Md, { healStreamingMarkdown } from "../../ui/Md";
import type { MentionOutcome } from "../mentions/mentions";
import { ChannelTurn } from "./ThreadChatParts";
import { cleanAgentAlias } from "./mentionStatus";
import type { HumanRoomPage } from "./humanThreadsClient";
import { MemberAvatar } from "./humanThreadsShared";
import { toEpochMs, type LiveAgentView, type PendingChannelPost } from "./humanRoomModel";

export function MentionOutcomes({
  outcomes,
}: {
  outcomes: MentionOutcome[];
}) {
  const t = useTranslate();
  const visible = useMemo(
    () => outcomes.filter((o) => o.kind !== "notified" && o.kind !== "queued"),
    [outcomes],
  );
  if (visible.length === 0) return null;
  const labelFor = (o: MentionOutcome) => {
    switch (o.kind) {
      case "silent":
        return `${o.handle} · ${t("silent")}`;
      case "blocked_dm":
        return `${o.handle} · ${t("blocked in DM")}`;
      case "blocked_chain":
        return `${o.handle} · ${t("paused (turn limit)")}`;
      case "blocked_acl":
        return `${o.handle} · ${t("not in channel")}`;
      default:
        return `${o.handle} · ${o.kind}`;
    }
  };
  return (
    <div className="threads-outcomes" aria-label={t("Mention routing outcomes")}>
      {visible.map((o, idx) => (
        <span
          key={`${o.handle}-${o.kind}-${idx}`}
          className="threads-outcome"
          data-kind={o.kind}
          title={o.reason ?? o.label}
        >
          {labelFor(o)}
        </span>
      ))}
    </div>
  );
}

/** Mobile-only back button to return from an open room/conversation to the Channels list. */
export function ChannelsBackButton({ onBack }: { onBack?: () => void }) {
  const t = useTranslate();
  if (!onBack) return null;
  return (
    <Button
      variant="ghost"
      size="sm"
      onClick={onBack}
      aria-label={t("Back to channels")}
      className="threads-back-btn"
    >
      <span aria-hidden="true">←</span> {t("Channels")}
    </Button>
  );
}

export function HumanRoomHeader({
  onBack,
  headerTitle,
  headerSub,
  denied,
  error,
  currentPage,
  agentIdentity,
  isDm,
  onInvite,
  onOpenContext,
  detailsOpen,
}: {
  onBack?: () => void;
  headerTitle: string;
  headerSub: string | null;
  denied: boolean;
  error: string | null;
  currentPage: HumanRoomPage | null;
  agentIdentity: {
    byId: ReadonlyMap<string, { alias: string; look?: string | null }>;
    byAlias: ReadonlyMap<string, { id?: string; look?: string | null }>;
  };
  isDm: boolean;
  onInvite: () => void;
  onOpenContext: () => void;
  detailsOpen: boolean;
}) {
  const t = useTranslate();
  const memberCount = currentPage?.members.length ?? 0;
  const previewMembers = currentPage?.members.slice(0, 4) ?? [];
  const overflowMembers = Math.max(0, memberCount - previewMembers.length);

  return (
    <header className="threads-head">
      <ChannelsBackButton onBack={onBack} />
      <div className="threads-head-title">
        <h2>{headerTitle}</h2>
        {headerSub !== null ? (
          <div className="threads-kicker">{headerSub}</div>
        ) : !denied && error === null ? (
          <span className="threads-skel threads-skel-kicker threads-skel-pulse" aria-hidden="true" />
        ) : null}
      </div>
      <div className="threads-head-actions">
        {previewMembers.length > 0 && (
          <div
            className="threads-avatar-stack"
            title={currentPage?.members.map((m) => m.label).join(", ")}
            aria-label={`${memberCount} ${t(memberCount === 1 ? "member" : "members")}`}
          >
            {previewMembers.map((m) => {
              const look = m.kind === "agent"
                ? (m.look ?? agentIdentity.byId.get(m.id)?.look ?? agentIdentity.byAlias.get(cleanAgentAlias(m.label).toLowerCase())?.look)
                : undefined;
              return (
                <MemberAvatar
                  key={`${m.kind}:${m.id}`}
                  kind={m.kind}
                  label={m.label}
                  look={look}
                  size={24}
                />
              );
            })}
            {overflowMembers > 0 && <span className="threads-avatar-more">+{overflowMembers}</span>}
          </div>
        )}
        {!isDm && currentPage?.can_manage && (
          <Button
            variant="secondary"
            size="sm"
            onClick={onInvite}
          >
            {t("+ Invite")}
          </Button>
        )}
        <Button
          variant="ghost"
          size="sm"
          icon={<IconPanelRight size={14} />}
          onClick={onOpenContext}
          aria-expanded={detailsOpen}
          className="threads-context-toggle"
        >
          {t("Details")}
        </Button>
      </div>
    </header>
  );
}

export function PendingPostRow({
  pending,
  roomMentionNames,
  onRetry,
  onRemove,
}: {
  pending: PendingChannelPost;
  roomMentionNames: string[];
  onRetry: (entry: PendingChannelPost) => void;
  onRemove: (clientId: string) => void;
}) {
  const t = useTranslate();
  return (
    <div>
      <article
        className={`threads-msg threads-msg-pending is-${pending.status}`}
        data-client-id={pending.client_id}
        data-role="operator"
      >
        {pending.silent && (
          <div className="threads-silent-row">
            <span className="threads-silent-badge">{t("Silent note")}</span>
          </div>
        )}
        <ChannelTurn
          who={t("You")}
          at={fmtTime(pending.created)}
          me
          senderKind="human"
          status={pending.status}
          inlineFormat
          mentionNames={roomMentionNames}
          after={
            pending.status === "failed" ? (
              <div className="threads-pending-actions" role="status">
                <span className="threads-pending-err">{pending.error || t("Failed to send")}</span>
                <button
                  type="button"
                  className="threads-pending-btn is-retry"
                  onClick={() => onRetry(pending)}
                >
                  {t("Retry")}
                </button>
                <button
                  type="button"
                  className="threads-pending-btn"
                  onClick={() => onRemove(pending.client_id)}
                >
                  {t("Remove")}
                </button>
              </div>
            ) : null
          }
        >
          {pending.body}
        </ChannelTurn>
      </article>
    </div>
  );
}

export function LiveAgentRow({
  agent,
  nowMs,
  roomMentionNames,
}: {
  agent: LiveAgentView;
  nowMs: number;
  roomMentionNames: string[];
}) {
  const t = useTranslate();
  const secs = Math.max(0, Math.floor((nowMs - toEpochMs(agent.startedAt)) / 1000));
  const hasPreview = typeof agent.text === "string" && agent.text.length > 0;
  const healed = hasPreview ? healStreamingMarkdown(agent.text!) : "";
  return (
    <div>
      <article
        className="threads-msg threads-msg-live"
        data-live-agent={agent.id}
        data-live-state={agent.state}
        data-role="member"
      >
        <ChannelTurn
          who={`@${agent.alias}`}
          me={false}
          senderKind="agent"
          avatar={
            <MemberAvatar
              kind="agent"
              label={agent.alias}
              look={agent.look}
              size={28}
            />
          }
        >
          {hasPreview ? (
            <div className="answer threads-live-stream">
              <div className="answer-body issue-reader">
                <Md text={healed} idTokens mentionNames={roomMentionNames} />
                <span className="preview-caret" aria-hidden />
              </div>
            </div>
          ) : (
            <div className="threads-live-working">
              <span className="workdot live" aria-hidden />
              <span className="threads-live-status">
                {agent.step || t(agent.state === "queued" ? "Queued…" : "Thinking…")}
              </span>
              <span className="threads-live-elapsed num">{secs}s</span>
            </div>
          )}
        </ChannelTurn>
      </article>
    </div>
  );
}
