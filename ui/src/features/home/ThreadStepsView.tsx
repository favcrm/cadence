import { useContext, useId, useMemo, useState, type ReactNode } from "react";
import { useTranslate } from "../../lib/locale";
import { buildSkillDraftFromSteps } from "../agents/skillSafety";
import { isArtifactPutCall, stepSummary, toolSteps, type ThreadEntry, type ToolStep } from "./thread";
import { groupToolSteps, stampMs, type Density } from "./threadTraceModel";
import { SkillDraftReviewContext } from "./TurnRichCards";
import {
  callCarriesSecret,
  errorReason,
  formatGroupLabel,
  formatStepDuration,
  parseStepDetail,
  resultCount,
  stepCarriesSecret,
  stepDisplay,
  toolKey,
  toolLabel,
  type StepCategory,
} from "./turnText";

/**
 * A run of tool calls and results (CAD-551): one collapsed row that
 * opens into the paired steps. A refusal reads "refused", not "error";
 * a call still running shows the pulse instead of a result. Opening and
 * closing animate through the grid-rows height trick (styles.css).
 */
const STEP_ICON_SHAPES: Record<StepCategory, ReactNode> = {
  search: <><circle cx="7" cy="7" r="4.5" /><path d="M10.5 10.5L14 14" /></>,
  code: <path d="M5 4.5L2 8l3 3.5M11 4.5L14 8l-3 3.5M9 3l-2 10" />,
  reminder: <><rect x="2.5" y="3" width="11" height="10.5" rx="1.5" /><path d="M5.5 1.5v3M10.5 1.5v3M2.5 6.5h11" /></>,
  ticket: <path d="M3 4h10M3 8h10M3 12h6" />,
  form: <><rect x="2.5" y="2.5" width="11" height="11" rx="1.5" /><path d="M5.5 6h5M5.5 9.5h3" /></>,
  decide: <path d="M3 4.5h4.5l2 3.5-2 3.5H3zM9.5 4.5h3.5M9.5 11.5h3.5" />,
  web: <><circle cx="8" cy="8" r="5.5" /><path d="M2.5 8h11M8 2.5c1.8 2 1.8 9 0 11M8 2.5c-1.8 2-1.8 9 0 11" /></>,
  file: <><path d="M4 2.5h5.5L12.5 5.5v8H4z" /><path d="M9.5 2.5v3h3" /></>,
  message: <path d="M2.5 3.5h11v7.5H6l-3.5 2.5z" />,
  app: <path d="M6 3.5v3M10 3.5v3M4.5 6.5h7v2a3.5 3.5 0 0 1-7 0zM8 12v2" />,
  tool: <path d="M9.8 2.7a3.2 3.2 0 0 0-3.9 4.5L2.7 10.4a1.2 1.2 0 0 0 1.7 1.7l3.2-3.2a3.2 3.2 0 0 0 4.5-3.9l-1.8 1.8-1.9-.4-.4-1.9z" />,
};

function TraceSvg({ size, strokeWidth, className, children }: { size: number; strokeWidth: number; className?: string; children: ReactNode }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={strokeWidth} strokeLinecap="round" strokeLinejoin="round" className={className} aria-hidden>
      {children}
    </svg>
  );
}

function StepCategoryIcon({ category, size = 13 }: { category: StepCategory; size?: number }) {
  return <TraceSvg size={size} strokeWidth={1.6}>{STEP_ICON_SHAPES[category]}</TraceSvg>;
}

const TRACE_STATUS_SHAPES: Record<"ok" | "fail" | "wait" | "live", ReactNode> = {
  live: <path d="M14 8a6 6 0 1 1-1.76-4.24" />,
  wait: <path d="M5.5 8V3.5a1 1 0 0 1 2 0V8M7.5 7V2.5a1 1 0 0 1 2 0V8M9.5 7.5V3.5a1 1 0 0 1 2 0V9.5c0 2.5-1.5 4.5-4 4.5-2 0-3.5-1.2-4.2-3L2.5 8.5a1 1 0 0 1 1.8-.8l1.2 1.8" />,
  fail: <><circle cx="8" cy="8" r="6" /><path d="M8 5v3.5M8 11h.01" /></>,
  ok: <path d="M3.5 8.5l3 3 6-6.5" />,
};

export function TraceStatusIcon({ state }: { state: "ok" | "fail" | "wait" | "live" }) {
  return (
    <span className={`turntrace-glyph is-${state}`} aria-hidden>
      <TraceSvg size={13} strokeWidth={1.8} className={state === "live" ? "turntrace-spin" : undefined}>{TRACE_STATUS_SHAPES[state]}</TraceSvg>
    </span>
  );
}

function StepResultTag({ step, secret, t }: { step: ToolStep; secret: boolean; t: (s: string) => string }) {
  if (secret || !step.result || step.call.kind !== "tool_call") return null;
  const text = step.result.text;
  if (callCarriesSecret(text)) return null;
  const label = toolLabel(step.summary);
  let shown: string | null;
  if (!step.error && (isArtifactPutCall(step.call.text) || toolKey(step.summary) === "artifact_put")) shown = t("in the canvas");
  else if (label === null) shown = stepSummary(text);
  else if (step.error) shown = stepSummary(errorReason(text) ?? text);
  else if (/^\s*[{[]/.test(text)) {
    const count = resultCount(text);
    shown = count === null ? null : count === 1 ? t("1 result") : t("{n} results").replace("{n}", String(count));
  } else shown = stepSummary(text);
  if (!shown) return null;
  return <span className="step-result num truncate max-w-[36%] text-ink-500" title={text}>{shown}</span>;
}

/** Lazy per-step detail drawer: parses & formats ONLY when `open` is true. */
function StepDetailDrawer({ step, id, durLabel }: { step: ToolStep; id: string; durLabel: string | null }) {
  const t = useTranslate();
  const [mode, setMode] = useState<"formatted" | "raw">("formatted");
  const [copied, setCopied] = useState(false);
  const secret = stepCarriesSecret(step);
  const detail = useMemo(
    () => parseStepDetail(step.call.text, step.result?.text ?? null, step.error, secret, t),
    [step.call.text, step.result?.text, step.error, secret, t],
  );
  const hasRaw = !detail.redacted && (detail.rawInput !== "" || detail.rawOutput !== "");
  const copySource = detail.rawInput || detail.rawOutput;

  return (
    <div className="step-detail" id={id}>
      <div className="step-detail-bar">
        <span className="step-detail-title num">
          <span className="step-detail-name">{detail.title}</span>
          {durLabel !== null && <span className="step-detail-dur">{"· "}{durLabel}</span>}
        </span>
        <div className="step-detail-actions">
          {hasRaw && (
            <div className="step-seg" role="group" aria-label={t("Format")}>
              <button type="button" className="step-seg-btn" aria-pressed={mode === "formatted"} onClick={() => setMode("formatted")}>{t("Formatted")}</button>
              <button type="button" className="step-seg-btn" aria-pressed={mode === "raw"} onClick={() => setMode("raw")}>{t("Raw JSON")}</button>
            </div>
          )}
          {copySource !== "" && (
            <button
              type="button"
              className="step-copy-btn"
              onClick={() => {
                void navigator.clipboard?.writeText(copySource).then(() => {
                  setCopied(true);
                  window.setTimeout(() => setCopied(false), 1400);
                }).catch(() => undefined);
              }}
            >
              {copied ? t("Copied") : t("Copy")}
            </button>
          )}
        </div>
      </div>

      {mode === "formatted" || detail.redacted ? (
        <div className="step-detail-body">
          {detail.error && <div className="step-detail-error" role="alert">{detail.error}</div>}
          {detail.code !== null && <><span className="step-detail-kicker num">{t("Code")}</span><pre className="step-detail-pre num">{detail.code}</pre></>}
          {detail.output !== null && detail.output !== "" && <><span className="step-detail-kicker num">{t("Output")}</span><pre className="step-detail-pre num">{detail.output}</pre></>}
          {detail.fields.length > 0 && (
            <dl className="step-detail-kv">
              {detail.fields.map((f, idx) => (
                <div key={`${f.label}-${idx}`} className="step-detail-kv-row"><dt className="num">{f.label}</dt><dd className={f.mono ? "num" : undefined}>{f.value}</dd></div>
              ))}
            </dl>
          )}
          {!detail.error && detail.code === null && !detail.output && detail.fields.length === 0 && (
            <span className="text-micro text-ink-500">{t("No details recorded.")}</span>
          )}
        </div>
      ) : (
        <div className="step-detail-body">
          {detail.rawInput !== "" && <><span className="step-detail-kicker num">{t("Input")}</span><pre className="step-detail-pre num">{detail.rawInput}</pre></>}
          {detail.rawOutput !== "" && <><span className="step-detail-kicker num">{t("Output")}</span><pre className="step-detail-pre num">{detail.rawOutput}</pre></>}
        </div>
      )}
    </div>
  );
}

function StepRowItem({ step }: { step: ToolStep }) {
  const t = useTranslate();
  const [open, setOpen] = useState(false);
  const detailId = useId();
  const secret = stepCarriesSecret(step);
  const info = stepDisplay(step.call.text, step.summary, t, secret);
  const isResultOnly = step.call.kind === "tool_result";
  const status = !step.done ? "running" : step.refused ? "refused" : step.error ? "error" : "done";
  const markCls = !step.done ? "step-live" : step.refused ? "text-warn" : step.error ? "text-fail" : "text-ok";
  const dur = step.done && step.result ? formatStepDuration(stampMs(step.call.created), stampMs(step.result.created), t) : null;

  return (
    <li className="step-item" data-status={status}>
      <button type="button" className="step-row step-row-btn" aria-expanded={open} aria-controls={detailId} onClick={() => setOpen((o) => !o)}>
        <span aria-hidden className={`step-mark ${markCls}`}>
          {isResultOnly ? "←" : !step.done ? "◌" : step.refused ? "⊘" : step.error ? "✕" : <StepCategoryIcon category={info.category} size={12} />}
        </span>
        {secret ? (
          <span className="step-what min-w-0 flex-1 truncate">{info.verb}</span>
        ) : !info.known ? (
          <span className="num min-w-0 flex-1 truncate" title={step.summary}>{step.summary}</span>
        ) : (
          <span className="step-what min-w-0 flex-1 truncate" title={step.summary}>
            {info.verb}{info.subject !== "" && <span className="step-subject"> · {info.subject}</span>}
          </span>
        )}
        {step.refused && <span className="step-tag text-warn shrink-0">{t("refused")}</span>}
        {step.error && !step.refused && <span className="step-tag text-fail shrink-0">{t("error")}</span>}
        <StepResultTag step={step} secret={secret} t={t} />
        {dur?.slow && <span className="step-dur num shrink-0">{dur.label}</span>}
        <span className="step-row-caret num shrink-0" aria-hidden>›</span>
      </button>
      {open && <StepDetailDrawer step={step} id={detailId} durLabel={dur?.label ?? null} />}
    </li>
  );
}

function StepGroupItem({ groupKey, steps }: { groupKey: string; steps: ToolStep[] }) {
  const t = useTranslate();
  const [open, setOpen] = useState(false);
  const listId = useId();
  const first = steps[0]!;
  const secret = steps.some(stepCarriesSecret);
  const info = stepDisplay(first.call.text, first.summary, t, secret);
  const label = formatGroupLabel(groupKey, info.verb, steps.length, t);
  const failed = steps.filter((s) => s.error).length;
  const running = steps.some((s) => !s.done);
  const targets = secret
    ? ""
    : [...new Set(steps.map((s) => stepDisplay(s.call.text, s.summary, t, false).subject).filter(Boolean))].slice(0, 3).join(" · ");

  return (
    <li className="step-item" data-status={running ? "running" : failed > 0 ? "error" : "done"}>
      <button type="button" className="step-row step-row-btn step-group-btn" aria-expanded={open} aria-controls={listId} onClick={() => setOpen((o) => !o)}>
        <span aria-hidden className={`step-mark ${running ? "step-live" : failed > 0 ? "text-fail" : "text-ink-400"}`}>
          {running ? "◌" : <StepCategoryIcon category={info.category} size={12} />}
        </span>
        <span className="step-what min-w-0 flex-1 truncate">{label}{targets !== "" && <span className="step-subject"> · {targets}</span>}</span>
        {failed > 0 && <span className="step-tag text-fail shrink-0">{failed} {failed === 1 ? t("error") : t("errors")}</span>}
        <span className="step-row-caret num shrink-0" aria-hidden>›</span>
      </button>
      {open && (
        <ul className="step-sublist" id={listId}>
          {steps.map((s, idx) => <StepRowItem key={s.id ?? `sg${s.call.seq}-${idx}`} step={s} />)}
        </ul>
      )}
    </li>
  );
}

/** The tool rows themselves, with no outer disclosure of their own (CAD-1881):
 *  standalone groups own the `steps-head`, a turn's trace lists them flat
 *  under its single head in chronological order, folding adjacent same-kind
 *  calls. */
export function ToolRows({ entries, newestFirst = false }: { entries: ThreadEntry[]; newestFirst?: boolean }) {
  const grouped = useMemo(() => {
    const paired = toolSteps(entries);
    const ordered = newestFirst ? paired.slice().reverse() : paired;
    return groupToolSteps(ordered);
  }, [entries, newestFirst]);
  return (
    <ul className="steps-inner">
      {grouped.map((item) =>
        item.kind === "group" ? (
          <StepGroupItem key={item.key} groupKey={item.groupKey} steps={item.steps} />
        ) : (
          <StepRowItem key={item.key} step={item.step} />
        ),
      )}
    </ul>
  );
}

export function MakeSkillButton({ steps }: { steps: readonly ToolStep[] }) {
  const t = useTranslate();
  const skillSource = useContext(SkillDraftReviewContext);
  if (!skillSource?.writable || !skillSource.openCreateDraft || steps.length < 2) return null;
  const openDraft = skillSource.openCreateDraft;
  return (
    <button
      type="button"
      className="lnk text-micro shrink-0 whitespace-nowrap"
      data-make-skill-btn=""
      onClick={(e) => openDraft(buildSkillDraftFromSteps(steps), e.currentTarget)}
    >
      {t("Make this a Skill")}
    </button>
  );
}

export function StepsGroup({ entries, density = "full" }: { entries: ThreadEntry[]; density?: Density }) {
  const t = useTranslate();
  const [open, setOpen] = useState(false);
  const steps = useMemo(() => toolSteps(entries), [entries]);
  const refused = steps.filter((s) => s.refused).length;
  const failed = steps.filter((s) => s.error && !s.refused).length;
  const running = steps.some((s) => !s.done);
  const last = steps[steps.length - 1];
  const completedSteps = steps.filter((s) => s.done && !s.error && !s.refused);
  const canCaptureSkill = !running && failed === 0 && refused === 0 && completedSteps.length >= 2;
  return (
    <div className="steps min-w-0" data-kind="tools" data-density={density} data-open={open || undefined}>
      <div className="steps-head-row flex flex-wrap items-center justify-between gap-2 min-w-0">
        <button
          type="button"
          className="steps-head flex-1 min-w-0"
          aria-expanded={open}
          onClick={() => setOpen((o) => !o)}
        >
          <span className="steps-caret num shrink-0" aria-hidden>
            ›
          </span>
          <span className="shrink-0">
            {steps.length} {t("tool")} {steps.length === 1 ? t("step") : t("steps")}
          </span>
          {running && <span className="steps-running shrink-0">· {t("running")}</span>}
          {failed > 0 && (
            <span className="text-fail shrink-0">· {failed === 1 ? t("error") : `${failed} ${t("errors")}`}</span>
          )}
          {refused > 0 && (
            <span className="text-warn shrink-0">· {refused === 1 ? t("refused") : `${refused} ${t("refused")}`}</span>
          )}
          {last && (
            <span className="num truncate min-w-0 text-ink-500">
              · {(() => {
                const secret = stepCarriesSecret(last);
                return last.call.kind === "tool_call"
                  ? stepDisplay(last.call.text, last.summary, t, secret).verb
                  : secret
                    ? t("Result withheld")
                    : last.summary;
              })()}
            </span>
          )}
        </button>
        {canCaptureSkill && <MakeSkillButton steps={completedSteps} />}
      </div>
      <div className="steps-body">
        <ToolRows entries={entries} />
      </div>
    </div>
  );
}
