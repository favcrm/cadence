import { useCallback, useEffect, useRef, useState } from "react";
import { ApiError } from "../../lib/api";
import { fmtTime } from "../../lib/fmt";
import { useTranslate } from "../../lib/locale";
import Link from "../../ui/Link";
import {
  composerDraftState,
  requestComposerFocus,
  setComposerDraft,
} from "../app-shell/chat/composerStore";
import AgentAvatar, { lookFor } from "../agents/AgentAvatar";
import { cleanAgentAlias } from "./mentionStatus";
import {
  HUMAN_LIVE_POLL_MS,
  HUMAN_POLL_MS,
  isHumanThreadsStreamLive,
  subscribeHumanThreadsStream,
  useAllChannelRoomPreviews,
} from "./humanThreadsStream";
import {
  humanAgents,
  humanMe,
  humanPeople,
  listHumanRooms,
  type HumanActiveAgent,
  type HumanAgent,
  type HumanMember,
  type HumanMe,
  type HumanPerson,
  type HumanRoomSummary,
} from "./humanThreadsClient";

/** Shared hooks, skeletons, avatars, and sidebar rows for Channels & DMs (CAD-1412 / CAD-2711 / CAD-2765). */

export const PAGE = 50;

const KIND_LABEL: Record<HumanRoomSummary["kind"], string> = {
  dm: "DM",
  human_group: "Channel",
  mixed_group: "Channel",
};

export function messageOf(e: unknown): string {
  return e instanceof ApiError || e instanceof Error ? e.message : String(e);
}

export interface HumanRoomState {
  id: string;
  /** Null when this person can no longer read the room. */
  members: HumanMember[] | null;
  denied: boolean;
  canManage: boolean;
  agentChainCount: number;
  agentChainLimit: number;
  activeAgents?: HumanActiveAgent[];
}

export function isDenial(e: unknown): boolean {
  return e instanceof ApiError && (e.status === 403 || e.message === "Room not found");
}

export function isCursorRefusal(e: unknown): boolean {
  return e instanceof ApiError && (
    e.code === "human_room_cursor_invalid"
    || e.code === "human_room_cursor_numeric"
    || e.code === "human_room_cursor_format"
  );
}

export function useHumanMe(enabled: boolean): { me: HumanMe | null; error: string | null; loading: boolean } {
  const [state, setState] = useState<{ me: HumanMe | null; error: string | null; loading: boolean }>({
    me: null,
    error: null,
    loading: enabled,
  });
  useEffect(() => {
    if (!enabled) return;
    let live = true;
    setState({ me: null, error: null, loading: true });
    humanMe()
      .then((me) => live && setState({ me, error: null, loading: false }))
      .catch((e: unknown) => live && setState({ me: null, error: messageOf(e), loading: false }));
    return () => {
      live = false;
    };
  }, [enabled]);
  return state;
}

export function useHumanPeople(enabled: boolean): { people: HumanPerson[] | null; error: string | null } {
  const [state, setState] = useState<{ people: HumanPerson[] | null; error: string | null }>({ people: null, error: null });
  useEffect(() => {
    if (!enabled) return;
    let live = true;
    humanPeople()
      .then((people) => live && setState({ people, error: null }))
      .catch((e: unknown) => live && setState({ people: null, error: messageOf(e) }));
    return () => {
      live = false;
    };
  }, [enabled]);
  return state;
}

export function useHumanAgents(enabled: boolean): { agents: HumanAgent[] | null; error: string | null } {
  const [state, setState] = useState<{ agents: HumanAgent[] | null; error: string | null }>({ agents: null, error: null });
  useEffect(() => {
    if (!enabled) return;
    let live = true;
    humanAgents()
      .then((agents) => live && setState({ agents, error: null }))
      .catch((e: unknown) => live && setState({ agents: null, error: messageOf(e) }));
    return () => {
      live = false;
    };
  }, [enabled]);
  return state;
}

export function useHumanRooms(enabled: boolean) {
  const [rooms, setRooms] = useState<HumanRoomSummary[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const latest = useRef(0);
  const load = useCallback(async () => {
    const n = ++latest.current;
    try {
      const out = await listHumanRooms();
      if (n === latest.current) {
        setRooms(out);
        setError(null);
      }
    } catch (e) {
      if (n === latest.current) setError(messageOf(e));
    } finally {
      if (n === latest.current) setRefreshing(false);
    }
  }, []);
  const reload = useCallback(() => {
    setRefreshing(true);
    return load();
  }, [load]);
  useEffect(() => {
    if (!enabled) return;
    void load();
    let pollMs = isHumanThreadsStreamLive() ? HUMAN_LIVE_POLL_MS : HUMAN_POLL_MS;
    let timer = window.setInterval(() => void load(), pollMs);
    const restart = (nextMs: number) => {
      if (nextMs === pollMs) return;
      window.clearInterval(timer);
      pollMs = nextMs;
      timer = window.setInterval(() => void load(), pollMs);
    };
    const unsubscribe = subscribeHumanThreadsStream((msg) => {
      if (msg.kind === "open") {
        restart(HUMAN_LIVE_POLL_MS);
        if (msg.reconnected) void load();
        return;
      }
      if (msg.kind === "degraded") {
        restart(HUMAN_POLL_MS);
        return;
      }
      if (msg.scopes.includes("rooms")) void load();
    });
    return () => {
      window.clearInterval(timer);
      unsubscribe();
    };
  }, [enabled, load]);
  return { rooms, error, refreshing, reload };
}

export interface BoardAgentHint {
  alias: string;
  look?: string | null;
  params?: Record<string, unknown> | null;
}

export function resolveBoardAgentLook(agent: BoardAgentHint): string | undefined {
  if (typeof agent.look === "string" && agent.look) return agent.look;
  const paramLook = agent.params?.look;
  return typeof paramLook === "string" && paramLook ? paramLook : undefined;
}

export function MemberAvatar({
  kind,
  label,
  look,
  size = 26,
}: {
  kind: "human" | "agent";
  label: string;
  look?: string | null;
  size?: number;
}) {
  if (kind === "agent") {
    const alias = cleanAgentAlias(label) || "agent";
    return <AgentAvatar slug={lookFor(alias)} look={look ?? undefined} still size={size} />;
  }
  const initial = label.trim().charAt(0).toUpperCase() || "?";
  return (
    <span
      aria-hidden
      className="threads-avatar"
      data-kind="human"
      style={{ width: size, height: size }}
    >
      {initial}
    </span>
  );
}

export function ConversationListSkeleton() {
  const t = useTranslate();
  return (
    <div className="threads-skel-group threads-skel-list" role="status" aria-busy="true">
      <span className="sr-only">{t("Loading conversations…")}</span>
      {[
        { title: "64%", pill: "2.2rem" },
        { title: "52%", pill: "1.4rem" },
        { title: "72%", pill: "2.2rem" },
        { title: "46%", pill: "1.4rem" },
      ].map((item, idx) => (
        <div key={idx} className="threads-skel-row" aria-hidden="true">
          <span className="threads-skel threads-skel-sigil" />
          <span className="threads-skel threads-skel-pulse" style={{ width: item.title, height: "0.78rem" }} />
          <span className="threads-skel threads-skel-pulse" style={{ width: item.pill, height: "0.7rem", marginLeft: "auto" }} />
        </div>
      ))}
    </div>
  );
}

export function ChannelTimelineSkeleton() {
  const t = useTranslate();
  return (
    <div className="threads-skel-group threads-skel-timeline" role="status" aria-busy="true">
      <span className="sr-only">{t("Loading…")}</span>
      <div className="threads-skel-msg" aria-hidden="true">
        <span className="threads-skel threads-skel-circle threads-skel-pulse" />
        <div className="threads-skel-lines">
          <span className="threads-skel threads-skel-pulse" style={{ width: "6.5rem", height: "0.68rem" }} />
          <span className="threads-skel threads-skel-bubble threads-skel-pulse" style={{ width: "74%", height: "2.4rem" }} />
        </div>
      </div>
      <div className="threads-skel-msg is-me" aria-hidden="true">
        <span className="threads-skel threads-skel-bubble threads-skel-pulse" style={{ width: "56%", height: "2.25rem" }} />
      </div>
      <div className="threads-skel-msg" aria-hidden="true">
        <span className="threads-skel threads-skel-circle threads-skel-pulse" />
        <div className="threads-skel-lines">
          <span className="threads-skel threads-skel-pulse" style={{ width: "7.5rem", height: "0.68rem" }} />
          <span className="threads-skel threads-skel-bubble threads-skel-pulse" style={{ width: "84%", height: "3.25rem" }} />
        </div>
      </div>
    </div>
  );
}

export function DetailsPanelSkeleton({ hideRoomHeader = false }: { hideRoomHeader?: boolean } = {}) {
  const t = useTranslate();
  return (
    <div className="threads-context-body threads-skel-group" role="status" aria-busy="true">
      <span className="sr-only">{t("Loading participants…")}</span>
      {!hideRoomHeader && (
        <div className="threads-context-room" aria-hidden="true">
          <span className="threads-skel threads-skel-pulse" style={{ width: "2rem", height: "2rem", borderRadius: "0.45rem" }} />
          <div className="threads-skel-lines" style={{ flex: 1 }}>
            <span className="threads-skel threads-skel-pulse" style={{ width: "62%", height: "0.85rem" }} />
            <span className="threads-skel threads-skel-pulse" style={{ width: "42%", height: "0.68rem" }} />
          </div>
        </div>
      )}
      <div className="threads-context-section" aria-hidden="true">
        <span className="threads-skel threads-skel-pulse" style={{ width: "4.8rem", height: "0.68rem", marginBottom: "0.55rem" }} />
        <div className="threads-skel-roster">
          {[0, 1].map((idx) => (
            <div key={idx} className="threads-skel-member">
              <span className="threads-skel threads-skel-circle threads-skel-pulse" />
              <span className="threads-skel threads-skel-pulse" style={{ width: idx === 0 ? "58%" : "44%", height: "0.78rem" }} />
            </div>
          ))}
        </div>
      </div>
      <div className="threads-context-section" aria-hidden="true">
        <span className="threads-skel threads-skel-pulse" style={{ width: "5.5rem", height: "0.68rem", marginBottom: "0.55rem" }} />
        <div className="threads-skel-roster">
          <div className="threads-skel-member">
            <span className="threads-skel threads-skel-circle threads-skel-pulse" />
            <span className="threads-skel threads-skel-pulse" style={{ width: "50%", height: "0.78rem" }} />
          </div>
        </div>
      </div>
    </div>
  );
}

/** Append `@handle ` cleanly to the room's composer draft and focus it (CAD-2910). */
export function insertChannelMention(roomId: string, rawHandle: string): void {
  const handle = rawHandle.replace(/^@+/, "").trim();
  if (!handle) return;
  const key = `threads-human:${roomId}`;
  const current = composerDraftState(key).text;
  const needsSpace = current.length > 0 && !/\s$/.test(current);
  setComposerDraft(key, `${current}${needsSpace ? " " : ""}@${handle} `);
  requestComposerFocus(key);
}

/** Client-routed channel & DM rows in the left sidebar. */
export function HumanRoomRows({
  rooms,
  openId,
  hrefFor,
}: {
  rooms: HumanRoomSummary[];
  openId: string | null;
  hrefFor: (id: string) => string;
}) {
  const t = useTranslate();
  const allPreviews = useAllChannelRoomPreviews();
  return (
    <>
      {rooms.map((room) => {
        const title = room.title.trim() || (room.kind === "dm" ? t("Direct message") : t("Channel"));
        const isDm = room.kind === "dm";
        const roomPreviews = allPreviews.get(room.id) ?? [];
        const live =
          roomPreviews.find((entry) => entry.state === "streaming") ??
          roomPreviews.find((entry) => entry.state === "working") ??
          roomPreviews[0];
        const liveSuffix = live
          ? t(
              live.state === "streaming"
                ? "replying…"
                : live.state === "queued"
                  ? "queued…"
                  : "thinking…",
            )
          : null;
        const previewText = room.last_post_preview?.trim() || "";
        const hasPreview = previewText.length > 0;
        const previewPrefix =
          !isDm && room.last_post_sender?.trim() ? `${room.last_post_sender.trim()}: ` : "";
        return (
          <li key={room.id}>
            <Link
              href={hrefFor(room.id)}
              aria-current={room.id === openId ? "true" : undefined}
              className={room.id === openId ? "threads-row on" : "threads-row"}
            >
              <span className="threads-row-top">
                <span className="threads-row-title">
                  <span className="threads-row-sigil" aria-hidden="true">
                    {isDm ? "@" : "#"}
                  </span>
                  {title}
                </span>
                {room.unread > 0 ? (
                  <span className="threads-unread-pill" aria-label={`${room.unread} ${t("unread")}`}>
                    {room.unread}
                  </span>
                ) : room.last_post_at ? (
                  <time className="threads-row-time num">{fmtTime(room.last_post_at)}</time>
                ) : !live ? (
                  <span className="threads-row-kind">{t(KIND_LABEL[room.kind])}</span>
                ) : null}
              </span>
              {live && liveSuffix ? (
                <span className="threads-row-sub">
                  <span className="threads-row-live">
                    <span className="threads-row-live-dot" aria-hidden="true" />
                    @{cleanAgentAlias(live.alias)} {liveSuffix}
                  </span>
                </span>
              ) : hasPreview ? (
                <span className="threads-row-sub">
                  <span className="threads-row-preview">
                    {previewPrefix}
                    {previewText}
                  </span>
                </span>
              ) : null}
            </Link>
          </li>
        );
      })}
    </>
  );
}
