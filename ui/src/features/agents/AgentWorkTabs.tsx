import { useState } from "react";
import { fmtTime } from "../../lib/fmt";
import { navigate } from "../../lib/useLocation";
import { setComposerDraft } from "../app-shell/chat/composerStore";
import { useTranslate } from "../../lib/locale";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import type { AgentDetail } from "../../lib/types";
import {
  AgentActivity,
  AgentQueue,
  AssignedTaskList,
  WorkBlock,
  agentThreadHref,
  detailTasksNotOnRoster,
  partitionActiveTasks,
} from "./AgentBlocks";
import { MASTER } from "../home/master";
import InstructionsEditor from "./InstructionsEditor";
import { contextOf, isOwnKind, nativeChange } from "./instructionsDoc";
import {
  HISTORY_FILTERS,
  historyKind,
  type HistoryFilter,
} from "./agentTabModel";
import { AgentChannels } from "./AgentChannels";
import {
  Facts,
  Failed,
  ItemDrawer,
  ManageRow,
  NOT_RECORDED,
  Note,
  Panel,
  Row,
  Rows,
  reading,
  type Fact,
  type TabContext,
} from "./agentTabPrimitives";

/** First-job chips: open the agent's thread with the text in the composer.
 *  Nothing is sent; the operator reviews it first. */
export function FirstJobs({ alias, tasks }: { alias: string; tasks: string[] }) {
  const t = useTranslate();
  return (
    <div className="rc-sugs" style={{ marginTop: "0.5rem" }}>
      {tasks.map((task) => (
        <button
          key={task}
          type="button"
          className="rc-sug"
          title={t("Opens the thread with this text ready to send")}
          onClick={() => {
            setComposerDraft(`threads:${alias}`, task);
            navigate(`/threads?dm=${encodeURIComponent(alias)}`);
          }}
        >
          {task}
        </button>
      ))}
    </div>
  );
}

function NowCard({ c, onlyDoing = false }: { c: TabContext; onlyDoing?: boolean }) {
  const t = useTranslate();
  const parts = c.observed ? partitionActiveTasks(c.observed) : null;
  if (c.detailFailed && !c.observed) {
    return (
      <div className="ap-now">
        <b>{t("Agent details are unavailable.")}</b>
      </div>
    );
  }
  if (reading(c) && !c.observed) return <Note>{t("Loading…")}</Note>;
  const working = Boolean(
    c.observed &&
      (c.observed.running > 0 ||
        (onlyDoing ? (parts?.doing.length ?? 0) > 0 : (c.observed.tasks?.length ?? 0) > 0)),
  );
  if (c.observed && working) {
    return (
      <div className="ap-now">
        <WorkBlock
          agent={c.observed}
          onOpenIssue={c.onOpenIssue}
          tasks={onlyDoing ? parts?.doing : undefined}
        />
        <div className="rc-sugs" style={{ marginTop: "0.5rem" }}>
          <Button size="sm" href={agentThreadHref(c.alias)}>
            {t("Open thread")}
          </Button>
        </div>
      </div>
    );
  }
  if (onlyDoing && parts && (parts.queue.length > 0 || parts.attention.length > 0)) {
    return (
      <div className="ap-now">
        <b>{t("Nothing right now")}</b>
      </div>
    );
  }
  return (
    <div className="ap-now">
      <b>{t("Nothing right now")}</b>
      {c.writable && c.role && c.role.first_tasks.length > 0 && (
        <>
          <small>{t("Give it a job:")}</small>
          <FirstJobs alias={c.alias} tasks={c.role.first_tasks} />
        </>
      )}
    </div>
  );
}

function resultRows(detail: AgentDetail | null) {
  return (detail?.events ?? []).filter((e) => /finished|report|completed|merged/.test(e.kind));
}

function EventRow({ e }: { e: AgentDetail["events"][number] }) {
  return (
    <Row
      left={
        <>
          <span className="num">#{e.seq}</span> {e.kind}
          {(e.task_id || e.job_id) && <small> {e.task_id ?? e.job_id}</small>}
        </>
      }
      right={fmtTime(e.at)}
    />
  );
}

function attentionNotes(agent: TabContext["observed"], t: (english: string) => string): string[] {
  if (!agent) return [];
  const notes: string[] = [];
  if (agent.fenced) notes.push(t("Recovery required"));
  if (agent.unknown > 0) notes.push(t("{count} outcome unknown").replace("{count}", String(agent.unknown)));
  if (agent.stalled) {
    const secs = agent.silent_secs ?? 0;
    const time = secs < 60 ? `${Math.floor(secs)}s` : secs < 3600 ? `${Math.floor(secs / 60)}m` : `${Math.floor(secs / 3600)}h ${Math.floor((secs % 3600) / 60)}m`;
    notes.push(t("Stalled · {time}").replace("{time}", () => time));
  }
  if (agent.state === "waiting_input") notes.push(t("Waiting for input"));
  if (
    agent.state === "blocked_by_quota" ||
    agent.quota?.state === "blocked" ||
    agent.usage_limit?.state === "blocked"
  ) notes.push(t("blocked by quota"));
  return notes;
}

export function Work({ c }: { c: TabContext }) {
  const t = useTranslate();
  const detail = c.detail;
  const results = resultRows(detail);
  const parts = c.observed ? partitionActiveTasks(c.observed) : null;
  const detailOnly = detailTasksNotOnRoster(parts, detail?.tasks);
  const notes = attentionNotes(c.observed, t);
  const unavailable = c.detailFailed && !c.observed;
  const attentionCount = notes.length + (parts?.attention.length ?? 0);
  const hostedProfileId =
    c.hostedBoard && c.alias !== MASTER
      ? (c.hired?.id ?? (c.doc.kind === "hosted" && c.doc.read === "ready" ? (c.doc.profile?.id ?? null) : null))
      : null;
  return (
    <div className="ap-body">
      <Panel title="Doing now" mark="doing">
        <NowCard c={c} onlyDoing />
        {c.observed && (
          <div className="mt-2">
            <AgentActivity agent={c.observed} />
          </div>
        )}
      </Panel>
      <Panel title="Queue" mark="queue">
        {c.observed ? <AgentQueue agent={c.observed} /> : <Note>{t(unavailable ? "Agent details are unavailable." : reading(c) ? "Loading…" : "Nothing queued.")}</Note>}
        {parts && <AssignedTaskList alias={c.alias} tasks={parts.queue} />}
        {detailOnly.length > 0 && (
          <div className="mt-3">
            <h4 className="slabel mb-2">{t("Tasks")} · {t("assigned in flight")}</h4>
            <Rows>
              {detailOnly.map((task) => (
                <Row
                  key={task}
                  left={
                    <Link className="lnk num" href={agentThreadHref(c.alias)} data-task={task}>
                      {task}
                    </Link>
                  }
                />
              ))}
            </Rows>
          </div>
        )}
        {(detail?.on?.length ?? 0) > 0 && (
          <div className="mt-3">
            <h4 className="slabel mb-2">{t("Issues")} · {t("bound through the job")}</h4>
            <div className="flex flex-wrap gap-1.5">
              {detail!.on!.map((id) => (
                <button key={id} type="button" className="lnk" onClick={() => c.onOpenIssue(id)}>
                  {id}
                </button>
              ))}
            </div>
          </div>
        )}
      </Panel>
      <Panel title="Needs attention" mark="attention">
        {notes.map((note) => (
          <p key={note} className="text-label text-warn">{note}</p>
        ))}
        {parts && <AssignedTaskList alias={c.alias} tasks={parts.attention} />}
        {attentionCount === 0 && (
          <Note>{t(unavailable ? "Needs attention could not be read." : reading(c) && !c.observed ? "Loading…" : "Nothing needs attention.")}</Note>
        )}
      </Panel>
      <Panel title="Results" mark="results">
        {c.detailNotServed ? (
          <Note>{t(NOT_RECORDED)}</Note>
        ) : c.detailFailed && !detail ? (
          <Note>{t("Agent details are unavailable.")}</Note>
        ) : detail?.events_error && results.length === 0 ? (
          <p role="alert" className="text-label text-fail">
            {t("The event history could not be read:")} {detail.events_error}
          </p>
        ) : results.length ? (
          <Rows>
            {results.map((e) => (
              <EventRow key={e.seq} e={e} />
            ))}
          </Rows>
        ) : (
          <Note>{t(reading(c) ? "Loading…" : "No results yet.")}</Note>
        )}
      </Panel>
      {hostedProfileId && <AgentChannels profileId={hostedProfileId} />}
    </div>
  );
}

export function History({ c }: { c: TabContext }) {
  const t = useTranslate();
  const [filter, setFilter] = useState<HistoryFilter>("all");
  const [open, setOpen] = useState<string | null>(null);
  const detail = c.detail;
  if (c.hired) {
    const changed = c.doc.kind === "hosted" ? c.doc.profile : null;
    return (
      <div className="ap-body">
        {changed && (
          <>
            <Rows>
              <Row
                left={`${t("Profile last changed")} · ${t("revision")} ${changed.revision}`}
                right={fmtTime(new Date(changed.updated_at).toISOString())}
              />
            </Rows>
            <Note>{t("This board records when the profile last changed, not who changed it or which field.")}</Note>
          </>
        )}
        <Note>{t("No other history yet: it has no runtime.")}</Note>
      </div>
    );
  }
  const running = (detail?.running ?? []).map((m) => ({
    key: `m-${m.id}`,
    name: t("Turn running"),
    line: m.summary ?? String(m.task ?? m.id),
    group: "turns" as const,
    facts: [
      ["Message", m.id],
      ["Task", m.task],
      ["Started", m.created ? fmtTime(m.created) : null],
    ] as Fact[],
  }));
  const events = (detail?.events ?? []).map((e) => {
    // Instructions edits record who made them; say so, or say it is not recorded.
    const edit = nativeChange(e);
    return {
      key: `e-${e.seq}`,
      name: edit ? t("Instructions edited") : e.kind,
      line: [
        edit ? (edit.by ? t("By {actor}").replace("{actor}", () => edit.by as string) : c.operator ? t("Who isn’t recorded") : null) : (e.task_id ?? e.job_id),
        fmtTime(e.at),
      ]
        .filter(Boolean)
        .join(" · "),
      group: historyKind(e.kind),
      facts: [
        ["Event", `#${e.seq}`],
        ["Task", e.task_id],
        ["Job", e.job_id],
        ["Changed by", edit?.by],
        ["When", fmtTime(e.at)],
      ] as Fact[],
    };
  });
  const all = [...running, ...events];
  const rows = all.filter((r) => filter === "all" || r.group === filter);
  const shown = all.find((r) => r.key === open);
  return (
    <div className="ap-body">
      {!c.detailNotServed && (
        <div className="rc-cats" role="group" aria-label={t("Filter history")}>
          {HISTORY_FILTERS.map((f) => (
            <button
              key={f.id}
              type="button"
              className="rc-cat"
              aria-pressed={filter === f.id}
              onClick={() => setFilter(f.id)}
            >
              {t(f.label)}
            </button>
          ))}
        </div>
      )}
      {detail?.events_error && (
        <p role="alert" className="text-label text-fail">
          {t("The event history could not be read:")} {detail.events_error}
        </p>
      )}
      {c.detailNotServed ? (
        <Note>{t(NOT_RECORDED)}</Note>
      ) : c.detailFailed && !detail ? (
        <Note>{t("Agent details are unavailable.")}</Note>
      ) : rows.length ? (
        <Rows>
          {rows.map((r) => (
            <ManageRow key={r.key} id={r.key} name={r.name} line={r.line} onOpen={() => setOpen(r.key)} />
          ))}
        </Rows>
      ) : (
        <Note>{t(reading(c) ? "Loading…" : "No events yet.")}</Note>
      )}
      {!c.detailNotServed && <Note>{t("Recent events only. An older edit may not be listed.")}</Note>}
      {shown && (
        <ItemDrawer title={shown.name} onClose={() => setOpen(null)}>
          <Facts items={shown.facts} />
        </ItemDrawer>
      )}
    </div>
  );
}

export function Instructions({ c }: { c: TabContext }) {
  const t = useTranslate();
  const doc = c.doc;
  const context = contextOf(doc.draft ?? doc.served ?? "", doc.kind, doc.applies, doc.builtInInstructionTokens);
  const editor = (reason?: string) => (
    <div className="ap-body">
      {reason && <Note>{t(reason)}</Note>}
      <InstructionsEditor
        doc={doc}
        writable={c.writable && doc.kind !== null}
        resetTo={c.role?.instructions ?? null}
        placeholder={c.instructionsPlaceholder}
        onGuidedSetup={c.onGuidedSetup}
        contextHeading={context.heading}
        contextLines={context.lines}
        contextNote={
          <p className="ap-drawer-lead">
            {t("Skills in full, wiki pages the agent reads, earlier sessions, and a repository’s own agent instructions file during project work.")}
          </p>
        }
      />
    </div>
  );
  if (isOwnKind(doc.kind)) {
    if (doc.read === "failed") return <Failed text="The instructions could not be read." onRetry={doc.retry} />;
    if (doc.read === "unsupported") return <Note>{t("The master’s instructions are not edited here.")}</Note>;
    if (doc.read !== "ready") return <Note>{t("Loading instructions…")}</Note>;
    return editor();
  }
  if (c.hired) {
    if (doc.kind === "hosted") {
      if (doc.read === "failed") return <Failed text="The instructions could not be read." onRetry={doc.retry} />;
      if (doc.read !== "ready") return <Note>{t("Loading instructions…")}</Note>;
      return editor(c.writable ? undefined : (c.readOnlyReason ?? undefined));
    }
    return c.hired.job ? (
      <p className="rc-profile-job">{c.hired.job}</p>
    ) : (
      <Note>{t("There are no instructions to show for this agent.")}</Note>
    );
  }
  if (c.detailNotServed) {
    if (c.role?.instructions) return <p className="rc-profile-job">{c.role.instructions}</p>;
    return <Note>{c.role ? t("This agent was hired as {role}.").replace("{role}", () => c.role!.title) : t("This board doesn’t show job text for this agent.")}</Note>;
  }
  if (c.detailFailed && !c.detail) return <Note>{t("Agent details are unavailable.")}</Note>;
  if (!c.detail) return <Note>{t("Loading agent details…")}</Note>;
  if (doc.served === null) {
    return (
      <Note>
        {c.role
          ? t("The job text is visible to the operator. This agent was hired as {role}.").replace(
              "{role}",
              () => c.role!.title,
            )
          : t("This agent's instructions are not shown by the board, so they cannot be edited here.")}
      </Note>
    );
  }
  return editor(
    doc.kind === null
      ? c.alias === MASTER
        ? "The master’s instructions are not edited here."
        : "This agent’s job comes from its settings profile, which this board cannot edit."
      : c.writable
        ? undefined
        : (c.readOnlyReason ?? undefined),
  );
}
