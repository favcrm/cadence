import { useMemo, useRef, useState } from "react";
import { useTranslate } from "../../lib/locale";
import Button from "../../ui/Button";
import ConfirmDialog from "../app-shell/shared/ConfirmDialog";
import { newMessageId } from "../home/thread";
import { slugifyHandle } from "../mentions/mentions";
import AddToChannelDialog, { type AddToChannelTab } from "./AddToChannelDialog";
import { cleanAgentAlias } from "./mentionStatus";
import { useChannelRoomPreviews } from "./humanThreadsStream";
import {
  createHumanGroup,
  removeHumanMember,
  type HumanActiveAgent,
  type HumanAgent,
  type HumanMember,
  type HumanMe,
  type HumanPerson,
  type HumanRoomSummary,
} from "./humanThreadsClient";
import {
  DetailsPanelSkeleton,
  insertChannelMention,
  MemberAvatar,
  messageOf,
  resolveBoardAgentLook,
  type BoardAgentHint,
} from "./humanThreadsShared";

function PersonNote({ error }: { error: string | null }) {
  const t = useTranslate();
  if (!error) return null;
  return (
    <p className="threads-note" role="status">
      {t("People unavailable: {error}").replace("{error}", error)}
    </p>
  );
}

/** The Details rail / sheet for a Channel or DM: Teammates, Shared Agents, Active Guardrails, and Remove ConfirmDialog. */
export function HumanContextPanel({
  room,
  me,
  members,
  denied,
  canManage,
  agentChainCount = 0,
  agentChainLimit = 0,
  activeAgents,
  people,
  peopleError,
  agents,
  boardAgents,
  hideRoomHeader = false,
  onMentionInserted,
  onChanged,
  onOpened,
}: {
  room: HumanRoomSummary;
  me: HumanMe;
  members: HumanMember[] | null;
  denied: boolean;
  canManage?: boolean;
  agentChainCount?: number;
  agentChainLimit?: number;
  activeAgents?: readonly HumanActiveAgent[];
  people: HumanPerson[] | null;
  peopleError: string | null;
  agents: HumanAgent[] | null;
  boardAgents?: readonly BoardAgentHint[] | null;
  hideRoomHeader?: boolean;
  onMentionInserted?: () => void;
  onChanged: () => void;
  onOpened: (id: string) => void;
}) {
  const t = useTranslate();
  const [error, setError] = useState<string | null>(null);
  const [addDialogTab, setAddDialogTab] = useState<AddToChannelTab | null>(null);
  const [memberFilter, setMemberFilter] = useState("");
  const [pendingRemove, setPendingRemove] = useState<HumanMember | null>(null);
  const [removing, setRemoving] = useState(false);
  const [removeError, setRemoveError] = useState<string | null>(null);
  const envelope = useRef<{ key: string; id: string } | null>(null);
  const livePreviews = useChannelRoomPreviews(room.id);

  const agentLiveStateByAlias = useMemo(() => {
    const map = new Map<string, "queued" | "working" | "streaming">();
    for (const a of activeAgents ?? []) {
      map.set(cleanAgentAlias(a.alias).toLowerCase(), a.state);
    }
    for (const p of livePreviews) {
      map.set(cleanAgentAlias(p.alias).toLowerCase(), p.state);
    }
    return map;
  }, [activeAgents, livePreviews]);

  const agentLookLookup = useMemo(() => {
    const byUid = new Map<string, string>();
    const byAlias = new Map<string, string>();
    for (const a of boardAgents ?? []) {
      const look = resolveBoardAgentLook(a);
      if (look) byAlias.set(a.alias.toLowerCase(), look);
    }
    for (const a of agents ?? []) {
      const look = a.look ?? byAlias.get(a.alias.toLowerCase());
      if (look) {
        byUid.set(a.uid, look);
        byAlias.set(a.alias.toLowerCase(), look);
      }
    }
    return { byUid, byAlias };
  }, [agents, boardAgents]);

  if (members === null) {
    if (denied) {
      return (
        <div className="threads-context-body">
          <p className="threads-note">{t("No access to this channel.")}</p>
        </div>
      );
    }
    return <DetailsPanelSkeleton />;
  }

  const isGroup = room.kind === "human_group" || room.kind === "mixed_group";
  const mayManage = canManage ?? room.creator === me.id;
  const roomTitle = room.title.trim() || (room.kind === "dm" ? t("Direct message") : t("Channel"));

  const confirmRemoveMember = async () => {
    if (!pendingRemove) return;
    setRemoving(true);
    setRemoveError(null);
    try {
      await removeHumanMember(room.id, pendingRemove.kind, pendingRemove.id);
      setPendingRemove(null);
      onChanged();
    } catch (e) {
      setRemoveError(messageOf(e));
    } finally {
      setRemoving(false);
    }
  };

  const humanMembers = members.filter((m) => m.kind === "human");
  const agentMembers = members.filter((m) => m.kind === "agent");
  const existingMemberIds = new Set(members.map((m) => m.id));
  const query = memberFilter.trim().toLowerCase();
  const shownHumans = query === ""
    ? humanMembers
    : humanMembers.filter((m) => m.label.toLowerCase().includes(query));
  const brakePaused = agentChainLimit > 0 && agentChainCount >= agentChainLimit;

  const startSharedChannelFromDm = () => {
    const humans = members
      .filter((m) => m.kind === "human" && m.id !== me.id)
      .map((m) => people?.find((p) => p.id === m.id)?.subject);
    if (humans.some((s) => s === undefined)) {
      setError(t("A member is not on the current roster"));
      return;
    }
    setError(null);
    const subjects = humans as string[];
    const key = JSON.stringify(subjects);
    if (envelope.current?.key !== key) envelope.current = { key, id: newMessageId() };
    createHumanGroup({ kind: "human_group", client_id: envelope.current.id, humans: subjects, agents: [] })
      .then((nextRoom) => {
        envelope.current = null;
        onOpened(nextRoom);
      })
      .catch((e: unknown) => setError(messageOf(e)));
  };

  const lookForMember = (m: HumanMember): string | undefined =>
    m.kind === "agent"
      ? (m.look ?? agentLookLookup.byUid.get(m.id) ?? agentLookLookup.byAlias.get(cleanAgentAlias(m.label).toLowerCase()))
      : undefined;

  const renderMemberRow = (m: HumanMember) => {
    const canRemove =
      isGroup &&
      mayManage &&
      ((m.kind === "human" && m.id !== room.creator && m.id !== me.id) || m.kind === "agent");
    const aliasClean = cleanAgentAlias(m.label);
    const displayLabel = m.kind === "agent" ? `@${aliasClean}` : m.label;
    const liveState = m.kind === "agent" ? agentLiveStateByAlias.get(aliasClean.toLowerCase()) : undefined;
    const standbyLabel =
      liveState === "streaming"
        ? t("Replying…")
        : liveState === "queued" || liveState === "working"
          ? t("Working…")
          : t("Standby · replies on @mention");
    const mentionHandle = m.kind === "agent" ? aliasClean : slugifyHandle(m.label) || m.label;
    const canMentionClick = m.kind === "agent" || m.id !== me.id;
    const personBody = (
      <span className="threads-person">
        <MemberAvatar
          kind={m.kind}
          label={m.label}
          look={lookForMember(m)}
          size={26}
        />
        {m.kind === "agent" ? (
          <div className="threads-person-copy">
            <span className="threads-person-name">{displayLabel}</span>
            <span
              className="threads-agent-standby"
              data-state={liveState ? "busy" : "standby"}
            >
              <span className="threads-agent-standby-dot" aria-hidden="true" />
              <span>{standbyLabel}</span>
            </span>
          </div>
        ) : (
          <span className="threads-person-name">{displayLabel}</span>
        )}
      </span>
    );
    return (
      <li key={`${m.kind}:${m.id}`} data-kind={m.kind}>
        {canMentionClick ? (
          <button
            type="button"
            className="threads-member-mention-btn"
            title={t("Insert @mention")}
            onClick={() => {
              insertChannelMention(room.id, mentionHandle);
              onMentionInserted?.();
            }}
          >
            {personBody}
          </button>
        ) : (
          personBody
        )}
        {canRemove && (
          <Button
            variant="ghost"
            size="sm"
            className="threads-remove-btn"
            onClick={() => {
              setRemoveError(null);
              setPendingRemove(m);
            }}
          >
            {t("Remove")}
          </Button>
        )}
      </li>
    );
  };

  return (
    <div className="threads-context-body">
      {!hideRoomHeader && (
        <div className="threads-context-room">
          <span className="threads-context-room-badge" aria-hidden="true">
            {room.kind === "dm" ? "@" : "#"}
          </span>
          <div className="threads-context-room-meta">
            <strong className="threads-context-room-title">{roomTitle}</strong>
            <span className="threads-context-room-sub">
              {room.kind === "dm"
                ? t("Direct message")
                : `${members.length} ${t(members.length === 1 ? "member" : "members")}`}
            </span>
          </div>
        </div>
      )}

      <section className="threads-context-section" aria-label={t("Teammates")}>
        <div className="threads-context-heading">
          <h3 className="threads-context-title">{t("Teammates")}</h3>
          <span className="threads-context-count">{humanMembers.length}</span>
          {isGroup && mayManage && (
            <Button
              variant="secondary"
              size="sm"
              className="threads-section-add"
              onClick={() => setAddDialogTab("people")}
            >
              {t("+ Add")}
            </Button>
          )}
        </div>
        {humanMembers.length >= 5 && (
          <div className="threads-member-filter-wrap">
            <input
              type="search"
              className="field threads-member-filter"
              value={memberFilter}
              onChange={(e) => setMemberFilter(e.target.value)}
              placeholder={t("Filter members…")}
              aria-label={t("Filter members")}
            />
          </div>
        )}
        <ul className="threads-roster" data-roster-humans="">
          {shownHumans.map(renderMemberRow)}
          {shownHumans.length === 0 && query !== "" && (
            <li className="threads-note">{t("No members match “{query}”.").replace("{query}", memberFilter.trim())}</li>
          )}
        </ul>

        {room.kind === "dm" && (
          <div className="threads-add">
            <Button variant="secondary" size="sm" disabled={people === null} onClick={startSharedChannelFromDm}>
              {t("Start shared channel")}
            </Button>
          </div>
        )}
      </section>

      {isGroup && (
        <section className="threads-context-section" aria-label={t("Shared Agents")}>
          <div className="threads-context-heading">
            <h3 className="threads-context-title">{t("Shared Agents")}</h3>
            <span className="threads-context-count">{agentMembers.length}</span>
            {mayManage && (
              <Button
                variant="secondary"
                size="sm"
                className="threads-section-add"
                onClick={() => setAddDialogTab("agents")}
              >
                {t("+ Add")}
              </Button>
            )}
          </div>
          {agentMembers.length > 0 ? (
            <ul className="threads-roster" data-roster-agents="">
              {agentMembers.map(renderMemberRow)}
            </ul>
          ) : (
            <p className="threads-note">{t("No shared agents added yet.")}</p>
          )}
        </section>
      )}

      <section className="threads-context-section" aria-label={t("Active Guardrails")}>
        <details className="threads-guardrails-card" open={brakePaused || undefined}>
          <summary className="threads-guardrails-summary">
            <span className="threads-context-title">{t("Active Guardrails")}</span>
            <span className="threads-guardrails-pill" data-paused={brakePaused ? "true" : undefined}>
              {brakePaused
                ? t("Paused")
                : agentChainLimit > 0
                  ? `${agentChainCount}/${agentChainLimit}`
                  : t("Active")}
            </span>
          </summary>
          <ul className="threads-guardrails" data-active-guardrails="">
            <li>
              <strong>{t("Membership ACL")}</strong>
              <span>{t("Only admitted members receive notifications or @mentions.")}</span>
            </li>
            <li>
              <strong>{t("Personal assistants")}</strong>
              <span>{t("Human @mentions notify bell inbox only; private assistants stay isolated.")}</span>
            </li>
            {room.kind === "dm" ? (
              <li>
                <strong>{t("1:1 DM isolation")}</strong>
                <span>{t("Shared agents cannot join direct messages.")}</span>
              </li>
            ) : (
              <li>
                <strong>{t("Human-Turn Brake")}</strong>
                <span>
                  {agentChainLimit <= 0
                    ? t("Inactive until a shared agent joins this channel.")
                    : agentChainCount >= agentChainLimit
                      ? t("Paused after consecutive agent turns until a human posts.")
                      : t("Agent hops: {count}/{limit} before human turn required.")
                          .replace("{count}", String(agentChainCount))
                          .replace("{limit}", String(agentChainLimit))}
                </span>
              </li>
            )}
          </ul>
        </details>
      </section>

      <PersonNote error={peopleError} />
      {error && <p className="threads-note" role="status">{error}</p>}

      {pendingRemove && (
        <ConfirmDialog
          title={t(pendingRemove.kind === "agent" ? "Remove agent" : "Remove member")}
          role="alertdialog"
          initialFocus="cancel"
          body={
            <div className="threads-remove-card">
              <div className="threads-remove-target">
                <MemberAvatar
                  kind={pendingRemove.kind}
                  label={pendingRemove.label}
                  look={lookForMember(pendingRemove)}
                  size={28}
                />
                <span className="threads-remove-target-copy">
                  <strong>{pendingRemove.kind === "agent" ? `@${cleanAgentAlias(pendingRemove.label)}` : pendingRemove.label}</strong>
                  <span className="threads-remove-role">
                    {t(pendingRemove.kind === "agent" ? "Shared agent" : "Teammate")}
                  </span>
                </span>
              </div>
              <p className="threads-note m-0">
                {t(
                  pendingRemove.kind === "agent"
                    ? "Removing @{name} stops future @mentions in this channel from queueing turns."
                    : "Removing {name} revokes access to future messages and earlier channel history before re-invite.",
                ).replace("{name}", () => pendingRemove.label)}
              </p>
            </div>
          }
          confirmLabel={t(removing ? "Removing…" : "Remove")}
          confirmVariant="danger"
          pending={removing}
          error={removeError}
          onConfirm={() => void confirmRemoveMember()}
          onCancel={() => {
            if (!removing) {
              setPendingRemove(null);
              setRemoveError(null);
            }
          }}
        />
      )}
      {isGroup && mayManage && addDialogTab !== null && (
        <AddToChannelDialog
          open
          initialTab={addDialogTab}
          me={me}
          roomId={room.id}
          existingMemberIds={existingMemberIds}
          agents={agents}
          agentsError={null}
          onAdded={onChanged}
          onClose={() => setAddDialogTab(null)}
        />
      )}
    </div>
  );
}
