import { useEffect, useId, useState } from "react";
import { ApiError, api } from "../../lib/api";
import { useTranslate } from "../../lib/locale";
import type { Agent } from "../../lib/types";
import { displayUiNotice, type UiNotice } from "../../lib/uiNotice";
import Button from "../../ui/Button";
import Select from "../../ui/Select";
import Composer from "../app-shell/chat/Composer";
import { isCloudEntry, pageCloudWithheld, type ThreadEntry } from "../home/thread";
import { ChannelsBackButton } from "./HumanThreads";
import { ThreadComposerFrame } from "./ThreadChatParts";
import { postToTopic, requestFromTopic, type ConversationRow } from "./threadsClient";
import { DmContext, OperatorComposer, envelopeId, envelopeIds, threadEntries, type ReplyIntent } from "./ThreadsComposers";
import { EntryRow, KIND_LABEL, liveMembers, type IssueProjects } from "./ThreadsTimelineRows";

/** New thread: choose a live agent and open its You ↔ agent conversation. */
export function NewThread({ agents, current, onOpen, onCancel, writeBlock }: {
  agents: string[];
  current: string | null;
  onOpen: (alias: string) => void;
  onCancel: () => void;
  writeBlock: string | null;
}) {
  const [alias, setAlias] = useState("");
  const id = useId();
  const t = useTranslate();
  return (
    <form noValidate className="threads-create-form" aria-label={t("New thread")} onSubmit={(event) => {
      event.preventDefault();
      if (writeBlock === null && agents.includes(alias)) onOpen(alias);
    }}>
      <div className="threads-create-body">
        <p className="threads-note">{t("Start a focused thread with a current agent.")}</p>
        <div className="threads-form-field">
          <label className="threads-field-label" htmlFor={id}>{t("Agent for new thread")}</label>
          <Select id={id} full searchable value={alias} onChange={setAlias}
            options={agents.map((agent) => ({ value: agent, label: agent }))}
            placeholder={agents.length === 0 ? t("No live agents") : t("Choose an agent")}
            disabled={writeBlock !== null} />
        </div>
        {current && <p className="threads-note">{t("Draft with {alias}").replace("{alias}", () => current)}</p>}
        {writeBlock && <p className="threads-note" role="status">{writeBlock}</p>}
      </div>
      <div className="threads-create-footer"><span className="threads-note">{t("No message is sent until you write one.")}</span>
        <div><Button variant="secondary" onClick={onCancel}>{t("Cancel")}</Button>
          <Button variant="primary" type="submit" disabled={writeBlock !== null || !agents.includes(alias)}>{t("Start thread")}</Button></div>
      </div>
    </form>
  );
}

/** A local draft You ↔ agent conversation. Nothing exists on the server until
 *  the first valid send; the empty thread read creates nothing. The send
 *  creates the thread, and the list then offers its canonical row. */
export function DraftDm({
  alias,
  writeBlock,
  threadsTick,
  liveStamp,
  issueProjects,
  agents,
  onBack,
  onSent,
  reply,
  onReplyCancel,
  onReplySent,
}: {
  alias: string;
  writeBlock: string | null;
  threadsTick: number;
  liveStamp: unknown;
  issueProjects: IssueProjects;
  /** The live roster; null while it loads. */
  agents: Agent[] | null;
  onBack?: () => void;
  onSent: () => void;
  /** The contextual reply this draft view is carrying, else null. */
  reply: ReplyIntent | null;
  onReplyCancel: () => void;
  onReplySent: (intent: ReplyIntent) => void;
}) {
  const [entries, setEntries] = useState<ThreadEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [withheld, setWithheld] = useState<string | null>(null);
  const t = useTranslate();
  useEffect(() => {
    setEntries(null);
    setWithheld(null);
    setError(null);
  }, [alias]);
  useEffect(() => {
    let live = true;
    // No `conversation` selector: the home read of an alias with no thread is empty.
    api
      .thread(alias, { tail: true, limit: 50 })
      .then((p) => {
        if (!live) return;
        setError(null);
        const status = pageCloudWithheld(p);
        setWithheld(status);
        setEntries(threadEntries(p.entries).filter((entry) => status === null || !isCloudEntry(entry)));
      })
      .catch((e: unknown) => {
        if (live) setError(e instanceof ApiError ? e.message : String(e));
      });
    return () => {
      live = false;
    };
  }, [alias, threadsTick, liveStamp]);
  return (
    <div className="threads-timeline">
      <header className="threads-head">
        <ChannelsBackButton onBack={onBack} />
        <div className="threads-kicker">{t(KIND_LABEL.operator)}</div>
        <h2>{t("You ↔ {alias}").replace("{alias}", () => alias)}</h2>
      </header>
      <DmContext alias={alias} agents={agents} issueProjects={issueProjects} />
      <div className="threads-messages" aria-live="polite">
        {withheld !== null && (
          <p className="threads-note" role="status">{t("Cloud content unavailable")}</p>
        )}
        {error ? (
          <p className="threads-note" role="status">This conversation could not load: {error}</p>
        ) : entries === null ? (
          <p className="threads-note">Loading…</p>
        ) : (
          <>
            {entries.map((e) => <EntryRow key={e.seq} entry={e} issueProjects={issueProjects} />)}
            {withheld === null && entries.length === 0 && <p className="threads-note">{t("No messages yet. Sending starts the thread.")}</p>}
          </>
        )}
      </div>
      <OperatorComposer
        alias={alias}
        agent={agents?.find((a) => a.alias === alias)}
        writeBlock={writeBlock}
        onSent={onSent}
        reply={reply}
        onReplyCancel={onReplyCancel}
        onReplySent={onReplySent}
      />
    </div>
  );
}

/** Logical-envelope identity for a group send: the group composer forwards
 *  no refs or attachments, so the key is the mode, the target and the body.
 *  Same key → same client id on retry; a change mints a new id. */
function groupEnvelopeKey(mode: "post" | "ask", target: string, body: string): string {
  return JSON.stringify({ mode, target: mode === "ask" ? target : "", body: body.trim() });
}

/** Group posts notify; Ask agent sends one request to one selected member. */
export function GroupComposer({
  row,
  writeBlock,
  onSent,
}: {
  row: ConversationRow;
  writeBlock: string | null;
  onSent: () => void;
}) {
  const [mode, setMode] = useState<"post" | "ask">("post");
  const members = liveMembers(row);
  const [target, setTarget] = useState("");
  const t = useTranslate();
  const [notice, setNotice] = useState<UiNotice | null>(null);
  const noMembers = members.length === 0;
  const askBlocked = mode === "ask" && (noMembers || !members.some((m) => m.alias === target));

  return (
    <ThreadComposerFrame
      modeLabel={t("Group message type")}
      allowAsk
      mode={mode}
      onMode={setMode}
      targetLabel={t("Member to ask")}
      target={target}
      onTarget={setTarget}
      targetOptions={members.map((m) => ({ id: m.alias as string, label: m.alias as string }))}
      targetPlaceholder={noMembers ? t("No current members") : t("Choose a member")}
      helper={mode === "post"
        ? t("A post notifies members. It does not start agents.")
        : t("One request, to the member you choose. Nothing else is sent.")}
      notice={notice ? displayUiNotice(notice, t) : null}
    >
      <Composer
        density="full"
        block={writeBlock !== null ? writeBlock : askBlocked ? "Choose a current member to ask" : null}
        storeKey={`threads-group:${row.id}`}
        onSend={async ({ body }) => {
          const scope = `threads-group:${row.id}`;
          const id = envelopeId(scope, groupEnvelopeKey(mode, target, body));
          try {
            if (mode === "ask") {
              await requestFromTopic(row.id, target, body, id);
            } else {
              await postToTopic(row.id, body, id);
            }
            envelopeIds.delete(scope);
            setNotice(null);
            onSent();
          } catch (e) {
            // The draft stays for an explicit same-id retry; say why it failed.
            setNotice(e instanceof Error ? e.message : String(e));
            throw e;
          }
        }}
        onNotice={setNotice}
        refocusAfterSend
        ariaLabel={mode === "post" ? t("Post to group") : t("Ask one member")}
        placeholder={mode === "post" ? t("Post to the group…") : t("Ask one member…")}
        className="card p-2.5 relative"
      />
    </ThreadComposerFrame>
  );
}
