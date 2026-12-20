import { useMemo, useState } from "react";
import { useTranslate } from "../../lib/locale";
import type { MasterAppOrigin } from "../../lib/types";
import Link from "../../ui/Link";
import Md from "../../ui/Md";
import { IconCaret } from "../../ui/icons";
import { useAssistantActor } from "../assistant/AssistantIdentity";
import { displayName } from "../assistant/identity";
import {
  kvRows,
  RESUME_COMMAND,
  START_COMMAND,
  type MasterStatus,
  type TurnState,
} from "./master";
import PermissionsSlashCard from "./PermissionsSlashCard";
import { stepSummary, type ThreadEntry } from "./thread";
import { appOriginHref, DAY0_EXAMPLES, EXAMPLES } from "./homeHelpers";

/** The dock's one-line turn status (CAD-551, placed in `chatdock` by
 *  CAD-1462): the truthful queued/submitting/compacting/queued-count
 *  state, the live step while the turn works, the app-scope link, and
 *  Stop — the supported interruption, always outside the message rows.
 *  The working state's row presentation itself moved onto the turn's
 *  own name row (`AssistantActivity`), so nothing here re-paints a
 *  full-width loading bar inside the thread. */
export function WorkingRow({
  turn,
  appOrigin,
  step,
  resolveAppPath,
}: {
  turn: TurnState;
  appOrigin: MasterAppOrigin | null;
  step: ThreadEntry | null;
  /** CAD-1438: resolves an install id to its unique canonical path (or null). */
  resolveAppPath: (installId: string) => string | null;
}) {
  const t = useTranslate();
  const appHref = appOriginHref(appOrigin, resolveAppPath);
  if (turn.kind === "idle") return null;
  const stepText = step ? stepSummary(step.text) : null;
  return (
    <div className="workrow" role="status" aria-live="polite" data-turn={turn.kind}>
      {turn.kind === "queued" && (
        <span className="text-ink-400 min-w-0">
          {t("Queued")}{turn.summary ? ` — ${stepSummary(turn.summary)}` : ""}
        </span>
      )}
      {turn.kind === "submitting" && <span className="text-ink-400">{t("Sending…")}</span>}
      {turn.kind === "working" && stepText && (
        <span key={stepText} className="stepfade num text-ink-500 truncate min-w-0">
          {stepText}
        </span>
      )}
      {turn.kind === "working" && !stepText && (
        <span className="text-ink-500 min-w-0">{t("Turn in progress")}</span>
      )}
      {turn.kind === "working" && turn.compacting === true && (
        <span className="chip bg-warn/10 text-warn shrink-0">{t("compacting")}</span>
      )}
      {turn.kind === "working" && (turn.queued ?? 0) > 0 && (
        <span className="chip bg-ink-800 text-ink-400 shrink-0">{turn.queued} queued</span>
      )}
      <span className="flex-1" />
      {appHref && (turn.kind === "working" || turn.kind === "queued") && (
        <Link href={appHref} className="lnk text-micro shrink-0">
          {t("Open its conversation")} <span aria-hidden>↗</span>
        </Link>
      )}
    </div>
  );
}

/** A `/` command's answer card (CAD-551), kept client-side — a read's
 * result, a mutation's ack (the durable system line also lands via the
 * stream), or the failure the daemon returned. */
export const HOME_COMPOSER_ID = "cadence-home-composer";

export interface CmdResult {
  id: number;
  name: string;
  arg?: string;
  running?: boolean;
  ok?: boolean;
  text?: string;
  /** Composer-local rich slash cards handled completely in client state. */
  kind?: "permissions";
  /** This board cannot run the command: nothing was sent, and nothing failed. */
  unavailable?: boolean;
  /** The verb exists, but what was typed was not a use of it: nothing was sent. */
  notRun?: boolean;
  /** A JSON answer — listed as fields, with raw JSON one toggle away. */
  value?: unknown;
}

/**
 * A JSON command answer (CAD-551 r2): the fields as a compact key/value
 * list — model, effort, session, context, pending first — with the raw
 * pretty JSON one toggle away, never the only read.
 */
export function CmdJson({ value }: { value: unknown }) {
  const [raw, setRaw] = useState(false);
  const rows = useMemo(() => kvRows(value), [value]);
  const json = useMemo(() => JSON.stringify(value, null, 2), [value]);
  return (
    <div className="mt-1 min-w-0" data-kind="cmdjson">
      {rows.length > 0 && (
        <div className="flex justify-end -mt-1">
          <button type="button" className="lnk text-micro" onClick={() => setRaw((r) => !r)}>
            {raw ? "fields" : "raw"}
          </button>
        </div>
      )}
      {!raw && rows.length > 0 ? (
        <dl className="kvlist">
          {rows.map(([k, v]) => (
            <div key={k} className="kvrow">
              {/* CAD-569: the wrapped label keeps the full key one
                  hover away when a long wire name folds. */}
              <dt title={k}>{k}</dt>
              <dd>{v}</dd>
            </div>
          ))}
        </dl>
      ) : (
        <pre className="num text-micro overflow-x-auto">{json}</pre>
      )}
    </div>
  );
}

export function CmdCard({
  cmd,
  onOpenIssue,
  readOnly,
  permissionsHref,
}: {
  cmd: CmdResult;
  onOpenIssue: (id: string) => void;
  readOnly: boolean;
  permissionsHref: string;
}) {
  const t = useTranslate();
  return (
    <div className="cmdcard card px-3 py-2 ml-8 min-w-0" data-cmd={cmd.name}>
      <div className="flex items-center gap-2 text-micro">
        <span className="num text-accent font-medium">
          /{cmd.name}
          {cmd.arg ? ` ${cmd.arg}` : ""}
        </span>
        {cmd.running ? (
          <span className="steps-running text-ink-500">{t("running…")}</span>
        ) : cmd.unavailable ? (
          <span className="text-ink-500">{t("not available")}</span>
        ) : cmd.notRun ? (
          <span className="text-ink-500">{t("not run")}</span>
        ) : cmd.ok === false ? (
          <span className="text-fail">{t("failed")}</span>
        ) : (
          <span className="text-ink-500">{t("done")}</span>
        )}
      </div>
      {cmd.kind === "permissions" ? (
        <PermissionsSlashCard readOnly={readOnly} permissionsHref={permissionsHref} />
      ) : cmd.value !== undefined ? (
        <CmdJson value={cmd.value} />
      ) : (
        cmd.text && (
          <div className="issue-reader mt-1 text-secondary text-ink-300 break-words min-w-0">
            <Md text={cmd.text} onOpen={onOpenIssue} />
          </div>
        )
      )}
    </div>
  );
}

export function NotStarted({ status, hosted }: { status: MasterStatus; hosted: boolean | null }) {
  const t = useTranslate();
  const stopped = status.kind === "stopped";
  return (
    <div className="card px-4 py-4 space-y-3" data-empty="master">
      <h2 className="text-cardtitle font-semibold text-ink-100">
        {hosted === null ? t("Checking assistant availability…") : hosted ? t("Your assistant is unavailable") : stopped ? t("The master is stopped") : t("Start the master to chat")}
      </h2>
      <p className="text-secondary text-ink-400">
        {hosted === null ? t("Checking this board’s session and assistant state.") : hosted ? t("Your workspace administrator can check the assistant’s setup and restore it. You can send messages once it is available.") : t("The master is the agent you talk to here. It plans work with you and hands approved tickets to your agents. Start or resume it from a terminal on this machine:")}
      </p>
      {hosted === false && <pre className="num text-secondary text-ink-200 bg-ink-800 rounded px-3 py-2 overflow-x-auto">
        {stopped ? RESUME_COMMAND : START_COMMAND}
      </pre>}
      <div className="grid sm:grid-cols-2 gap-3 text-label">
        <div>
          <div className="slabel mb-1">{t("it can")}</div>
          <ul className="list-disc pl-4 space-y-0.5 text-ink-300">
            <li>{t("read the tracker, reports and what agents are doing")}</li>
            <li>{t("propose a plan — tickets with size and acceptance")}</li>
            <li>{t("dispatch tickets of a plan you approved")}</li>
            <li>{t("answer workers' questions, and bring you the ones it can't")}</li>
          </ul>
        </div>
        <div>
          <div className="slabel mb-1">{t("it can't")}</div>
          <ul className="list-disc pl-4 space-y-0.5 text-ink-300">
            <li>{t("approve its own plans — only you do, here or with `cadence plan approve`")}</li>
            <li>{t("start work outside an approved plan")}</li>
            <li>{t("merge, push or reach your git credentials")}</li>
            <li>{t("change settings or other agents")}</li>
          </ul>
        </div>
      </div>
    </div>
  );
}

export function Examples({
  onPick,
  disabled,
  workspaceEmpty = false,
  compact = false,
  sending = null,
}: {
  onPick: (text: string) => void;
  disabled: boolean;
  workspaceEmpty?: boolean;
  compact?: boolean;
  sending?: string | null;
}) {
  const t = useTranslate();
  const actor = useAssistantActor();
  const list = workspaceEmpty ? DAY0_EXAMPLES : EXAMPLES;
  return (
    <div className="card px-4 py-4" data-empty="thread">
      {!compact && (
        <h2 className="text-cardtitle font-semibold text-ink-100">{`${t("Ask")} ${displayName(actor.read, actor.scope, t)}`}</h2>
      )}
      <p className={compact ? "text-secondary text-ink-400" : "text-secondary text-ink-400 mt-1"}>
        {t(compact ? "Or jump straight in — tap any prompt to start:" : "Tap a prompt to start immediately:")}
      </p>
      <div className="mt-3 grid gap-2">
        {list.map((ex) => {
          const localized = t(ex);
          return (
            <button
              key={ex}
              type="button"
              disabled={disabled || sending !== null}
              onClick={() => onPick(localized)}
              className="flex items-center justify-between gap-3 text-left px-3 py-2 rounded border border-ink-700 text-secondary text-ink-200 hover:border-accent/60 hover:text-accent disabled:opacity-50 disabled:hover:border-ink-700 disabled:hover:text-ink-200"
            >
              <span>{localized}</span>
              <IconCaret size={12} className="shrink-0 opacity-60" />
            </button>
          );
        })}
      </div>
    </div>
  );
}
