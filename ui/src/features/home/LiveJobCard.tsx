import { useEffect, useState } from "react";
import { activityTimeMs } from "../../lib/fmt";
import { useTranslate } from "../../lib/locale";
import type { AgentFeedItem } from "../../lib/types";
import { isolate } from "../decisions/stagedWrite";
import {
  feedStepProgress,
  formatFeedAge,
  formatFeedClock,
  jobLifecycleState,
  liveElapsedSeconds,
} from "./feedRailModel";

function stepSegmentClass(status: "done" | "active" | "wait" | "fail"): string {
  if (status === "done") return "is-ok";
  if (status === "active") return "is-live";
  if (status === "fail") return "is-fail";
  return "";
}

function stepDotClass(status: "done" | "active" | "wait" | "fail"): string {
  if (status === "done") return "sdot ok";
  if (status === "active") return "sdot live";
  if (status === "fail") return "sdot fail";
  return "sdot muted";
}

/**
 * Compact live job card for the Home right rail `In progress` section.
 * Clicking the title opens the full detail drawer; clicking `▾` toggles inline
 * phase tracking + single-line steer / stalled recovery without leaving Home.
 */
export function LiveJobCard({
  item,
  inlineOpen,
  readOnly,
  onToggleInline,
  onOpen,
  onSteer,
  onCheckStatus,
  onOpenIssue,
  onAsk,
}: {
  item: AgentFeedItem;
  inlineOpen: boolean;
  readOnly: boolean;
  onToggleInline: () => void;
  onOpen: (target: HTMLButtonElement) => void;
  onSteer?: (item: AgentFeedItem, note: string) => void;
  onCheckStatus: () => void;
  onOpenIssue?: (id: string) => void;
  onAsk?: (item: AgentFeedItem) => void;
}) {
  const t = useTranslate();
  const lifecycle = jobLifecycleState(item);
  const stalled = lifecycle === "stalled";
  const [nowMs, setNowMs] = useState(() => Date.now());
  const [note, setNote] = useState("");

  useEffect(() => {
    if (stalled || typeof window === "undefined") return;
    const reduced = window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches ?? false;
    if (reduced) return;
    const timer = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [stalled]);

  const elapsed = !stalled ? liveElapsedSeconds(item, nowMs) : null;
  const updatedMs = activityTimeMs(item.updated_at);
  const ageText =
    elapsed !== null
      ? formatFeedClock(elapsed)
      : updatedMs > 0
        ? formatFeedAge(Math.max(0, (nowMs - updatedMs) / 1000))
        : "";
  const progress = feedStepProgress(item.steps);

  return (
    <div
      className={`rail-card rc-live-card${stalled ? " is-stalled" : ""}${inlineOpen ? " is-inline-open" : ""}`}
    >
      <div className="rc-live-head">
        <span className={`sdot ${stalled ? "live-warn" : "live"}`} aria-hidden="true" />
        <div className="rc-body">
          <h4 className="rc-heading">
            <button
              type="button"
              className="rc-title"
              onClick={(event) => onOpen(event.currentTarget)}
            >
              <bdi>{isolate(item.latest_action || item.task_title)}</bdi>
            </button>
          </h4>
          <div className="rc-context">
            <span className={`status-txt ${stalled ? "warn" : "ok"}`}>
              {stalled ? t("Stalled") : t("In progress")}
            </span>
            {" · "}
            <span className="rc-source">
              <bdi>{isolate(item.alias)}</bdi>
            </span>
            {" · "}
            <span className={`rc-meta${item.ticket_id ? "" : " direct"}`}>
              {item.ticket_id ?? t("Direct job")}
            </span>
            {progress ? (
              <span className="num">
                {" · "}
                {progress.current}/{progress.total}
              </span>
            ) : null}
          </div>
        </div>
        <div className="rc-tail">
          {ageText ? <span className="rc-age num">{ageText}</span> : null}
          <button
            type="button"
            className="rc-peek-btn"
            aria-expanded={inlineOpen}
            aria-label={inlineOpen ? t("Collapse inline tracking") : t("Track and steer inline")}
            title={inlineOpen ? t("Collapse inline tracking") : t("Track and steer inline")}
            onClick={onToggleInline}
          >
            ▾
          </button>
        </div>
      </div>

      {item.steps && item.steps.length > 0 ? (
        <div className="rc-phase-bar" aria-hidden="true">
          {item.steps.map((step, idx) => (
            <span
              key={`${step.label}:${idx}`}
              className={`rc-phase-seg ${stepSegmentClass(step.status)}`}
              title={step.label}
            />
          ))}
        </div>
      ) : null}

      {inlineOpen ? (
        <div className="rc-inline-body">
          {stalled ? (
            <div className="rc-stall-reason">
              {item.latest_action ||
                t("No recent daemon heartbeat reported past threshold; execution liveness unconfirmed.")}
            </div>
          ) : null}

          {item.steps && item.steps.length > 0 ? (
            <ul className="rc-inline-steps">
              {item.steps.map((step, idx) => (
                <li
                  key={`${step.label}:${idx}`}
                  className={step.status === "wait" ? "is-wait" : undefined}
                >
                  <span className={stepDotClass(step.status)} aria-hidden="true" />
                  <span>{step.label}</span>
                </li>
              ))}
            </ul>
          ) : null}

          {stalled ? (
            <div className="rc-recovery">
              <button type="button" className="rc-act-btn" onClick={onCheckStatus}>
                {t("Check status")}
              </button>
              {item.ticket_id && onOpenIssue ? (
                <button
                  type="button"
                  className="rc-act-btn"
                  onClick={() => onOpenIssue(item.ticket_id!)}
                >
                  {t("Open {id}").replace("{id}", item.ticket_id)}
                </button>
              ) : null}
              {!readOnly && onAsk ? (
                <button type="button" className="rc-act-btn" onClick={() => onAsk(item)}>
                  {t("Ask")}
                </button>
              ) : null}
            </div>
          ) : !readOnly && onSteer ? (
            <form
              noValidate
              className="rc-steer-form"
              onSubmit={(event) => {
                event.preventDefault();
                const trimmed = note.trim();
                if (!trimmed) return;
                onSteer(item, trimmed);
                setNote("");
              }}
            >
              <input
                type="text"
                className="rc-steer-input"
                name="note"
                maxLength={160}
                value={note}
                onChange={(event) => setNote(event.currentTarget.value)}
                placeholder={t("Steer {alias}…").replace("{alias}", item.alias)}
                aria-label={t("Steer {alias}").replace("{alias}", item.alias)}
              />
              <button type="submit" className="rc-steer-send">
                {t("Send")}
              </button>
            </form>
          ) : null}

          <div className="rc-inline-foot">
            <span>{item.runner_label || item.ticket_id || t("Direct job")}</span>
            <button
              type="button"
              className="rc-detail-link"
              onClick={(event) => onOpen(event.currentTarget)}
            >
              {t("Full details")} ›
            </button>
          </div>
        </div>
      ) : null}
    </div>
  );
}
