import { useRef, type ChangeEvent } from "react";
import { useTranslate } from "../../lib/locale";
import { TurnCard, type CardDensity, type CardStatus } from "../../ui/TurnCard";
import { useWriteBlock } from "../auth/WriteGate";
import { openTranscriptView } from "../canvas/canvasStore";
import { SCREEN_AUDIO_ACCEPT } from "../workspace-apps/screen/audioNormalize";
import { parseMeetingCapture, type MeetingCaptureCardModel } from "./chatCards";
import {
  addMeetingMarker,
  discardMeetingSession,
  formatOffsetMmSs,
  pauseMeetingRecording,
  resumeMeetingRecording,
  retryAllFailedMeetingChunks,
  setMeetingLanguage,
  startMeetingRecording,
  stopAndDraftMeetingMinutes,
  submitMeetingTranscript,
  uploadMeetingAudioFile,
  useMeetingSession,
  type MeetingCapturePhase,
} from "./meetingCaptureStore";
import type { ThreadEntry } from "./thread";

/**
 * CAD-2924: host-owned `meeting_capture` Action Card rendered inside the chat turn.
 * Controls stay in this card while live transcript lines stream to Canvas
 * (`TranscriptViewBody`); never renders raw transcript lines inside the bubble/card.
 */

const LANGUAGE_CHOICES: readonly { value: string; label: string }[] = [
  { value: "zh-HK", label: "Cantonese / HK" },
  { value: "yue", label: "Cantonese (yue)" },
  { value: "en", label: "English" },
  { value: "zh-CN", label: "Mandarin (zh-CN)" },
  { value: "auto", label: "Auto-detect" },
];

const METER_BARS = [0.35, 0.55, 0.78, 0.95, 0.7, 0.5, 0.88, 1, 0.65, 0.45, 0.72, 0.4] as const;

function MicIcon() {
  return (
    <svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
      <rect x="5.5" y="1.75" width="5" height="8" rx="2.5" />
      <path d="M3 7.5a5 5 0 0 0 10 0M8 12.5v2M5.5 14.5h5" />
    </svg>
  );
}

function statusForPhase(
  phase: MeetingCapturePhase,
  failedCount: number,
  t: (english: string) => string,
): CardStatus {
  if (phase === "recording") return { text: t("Recording"), tone: "fail" };
  if (phase === "paused") return { text: t("Paused"), tone: "warn" };
  if (phase === "starting" || phase === "processing") return { text: t("Transcribing…"), tone: "info" };
  if (phase === "submitted") return { text: t("Drafted"), tone: "ok" };
  if (failedCount > 0 || phase === "error") {
    return { text: failedCount > 0 ? t("Needs retry") : t("Error"), tone: "warn" };
  }
  if (phase === "ready") return { text: t("Transcript ready"), tone: "ok" };
  return { text: t("Ready"), tone: "accent" };
}

export function MeetingCaptureCard({
  entry,
  density = "full",
}: {
  entry: ThreadEntry;
  density?: CardDensity;
}) {
  const model = parseMeetingCapture(entry);
  if (!model) {
    return (
      <p className="text-micro text-ink-500 break-words chatcard-line" data-kind="meeting_capture">
        {entry.text}
      </p>
    );
  }
  return <MeetingCaptureCardLoaded model={model} density={density} />;
}

function MeetingCaptureCardLoaded({
  model,
  density,
}: {
  model: MeetingCaptureCardModel;
  density: CardDensity;
}) {
  const t = useTranslate();
  const block = useWriteBlock(false);
  const readOnly = block !== null;
  const session = useMeetingSession(model);
  const fileRef = useRef<HTMLInputElement | null>(null);

  const doneCount = session.chunks.filter((c) => c.status === "done").length;
  const failedCount = session.chunks.filter((c) => c.status === "failed").length;
  const pendingCount = session.chunks.filter((c) => c.status === "queued" || c.status === "transcribing").length;
  const decisionCount = session.markers.filter((m) => m.kind === "decision").length;
  const actionCount = session.markers.filter((m) => m.kind === "action").length;

  const isLive = session.phase === "recording";
  const isActive = isLive || session.phase === "paused" || session.phase === "processing" || session.chunks.length > 0 || session.phase === "submitted";
  const languageOptions = LANGUAGE_CHOICES.some((o) => o.value === session.language)
    ? LANGUAGE_CHOICES
    : [{ value: session.language, label: session.language }, ...LANGUAGE_CHOICES];

  const onUploadChange = (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file || readOnly) return;
    void uploadMeetingAudioFile(model.sessionId, file);
  };

  const openCanvas = () => {
    openTranscriptView({ sessionId: model.sessionId, title: model.title });
  };

  let footer: React.ReactNode = null;
  if (session.phase === "idle" || session.phase === "error") {
    footer = (
      <div className="mc-actions">
        <button
          type="button"
          className="btn btn-primary btn-sm"
          disabled={readOnly}
          onClick={() => void startMeetingRecording(model.sessionId)}
          data-mc-start
        >
          {t("Start recording")}
        </button>
        <button
          type="button"
          className="btn btn-ghost btn-sm"
          disabled={readOnly}
          onClick={() => fileRef.current?.click()}
          data-mc-upload
        >
          {t("Upload audio")}
        </button>
      </div>
    );
  } else if (session.phase === "starting" || session.phase === "processing") {
    footer = (
      <div className="mc-actions">
        <button type="button" className="btn btn-ghost btn-sm" onClick={openCanvas} data-mc-open-transcript>
          {t("Open Transcript")}
        </button>
        <span className="text-micro text-ink-400" data-mc-busy>
          {session.phase === "starting" ? t("Checking microphone…") : t("Finishing transcription…")}
        </span>
      </div>
    );
  } else if (session.phase === "recording" || session.phase === "paused") {
    footer = (
      <div className="mc-actions">
        {isLive ? (
          <button
            type="button"
            className="btn btn-ghost btn-sm"
            disabled={readOnly}
            onClick={() => pauseMeetingRecording(model.sessionId)}
            data-mc-pause
          >
            {t("Pause")}
          </button>
        ) : (
          <button
            type="button"
            className="btn btn-ghost btn-sm"
            disabled={readOnly}
            onClick={() => resumeMeetingRecording(model.sessionId)}
            data-mc-resume
          >
            {t("Resume")}
          </button>
        )}
        <button
          type="button"
          className="btn btn-ghost btn-sm"
          disabled={readOnly}
          onClick={() => addMeetingMarker(model.sessionId, "decision")}
          data-mc-mark-decision
        >
          {t("+ Decision")}
        </button>
        <button
          type="button"
          className="btn btn-ghost btn-sm"
          disabled={readOnly}
          onClick={() => addMeetingMarker(model.sessionId, "action")}
          data-mc-mark-action
        >
          {t("+ Action")}
        </button>
        <button
          type="button"
          className="btn btn-primary btn-sm"
          disabled={readOnly}
          onClick={() => void stopAndDraftMeetingMinutes(model.sessionId)}
          data-mc-stop
        >
          {t("Stop & draft")}
        </button>
        {session.phase === "paused" && (
          <button
            type="button"
            className="btn btn-ghost btn-sm"
            disabled={readOnly}
            onClick={() => void discardMeetingSession(model.sessionId)}
            data-mc-discard
          >
            {t("Discard")}
          </button>
        )}
      </div>
    );
  } else if (session.phase === "ready") {
    footer = (
      <div className="mc-actions">
        {failedCount > 0 && (
          <button
            type="button"
            className="btn btn-ghost btn-sm"
            disabled={readOnly}
            onClick={() => retryAllFailedMeetingChunks(model.sessionId)}
            data-mc-retry-all
          >
            {t("Retry failed")} ({failedCount})
          </button>
        )}
        <button
          type="button"
          className="btn btn-primary btn-sm"
          disabled={readOnly || pendingCount > 0}
          onClick={() => void submitMeetingTranscript(model.sessionId)}
          data-mc-submit
        >
          {t("Draft minutes")}
        </button>
        <button type="button" className="btn btn-ghost btn-sm" onClick={openCanvas} data-mc-open-transcript>
          {t("Open Transcript")}
        </button>
        <button
          type="button"
          className="btn btn-ghost btn-sm"
          disabled={readOnly}
          onClick={() => void discardMeetingSession(model.sessionId)}
          data-mc-discard
        >
          {t("Discard")}
        </button>
      </div>
    );
  } else {
    footer = (
      <div className="mc-actions">
        <button type="button" className="btn btn-ghost btn-sm" onClick={openCanvas} data-mc-open-transcript>
          {t("Open Transcript")}
        </button>
        <button
          type="button"
          className="btn btn-ghost btn-sm"
          disabled={readOnly}
          onClick={() => void discardMeetingSession(model.sessionId)}
          data-mc-new-take
        >
          {t("New take")}
        </button>
      </div>
    );
  }

  return (
    <TurnCard
      kind="meeting_capture"
      density={density}
      className="card chatcard mc-card"
      bodyClassName="chatcard-body mc-body"
      data-kind="meeting_capture"
      data-session-id={model.sessionId}
      data-phase={session.phase}
      label={`${t("Meeting Minutes")}: ${model.title}`}
      icon={<MicIcon />}
      kindLabel={t("Meeting Minutes")}
      subject={<bdi>{model.title}</bdi>}
      status={statusForPhase(session.phase, failedCount, t)}
      footer={footer}
    >
      <input
        ref={fileRef}
        type="file"
        accept={SCREEN_AUDIO_ACCEPT}
        className="sr-only"
        tabIndex={-1}
        aria-hidden
        onChange={onUploadChange}
      />

      {!isActive ? (
        <div className="mc-idle-row">
          <label className="mc-lang-label">
            <span className="text-micro text-ink-400">{t("Language")}</span>
            <select
              className="mc-lang-select"
              value={session.language}
              disabled={readOnly || session.phase === "starting"}
              onChange={(e) => setMeetingLanguage(model.sessionId, e.target.value)}
              aria-label={t("Language")}
            >
              {languageOptions.map((opt) => (
                <option key={opt.value} value={opt.value}>
                  {t(opt.label)}
                </option>
              ))}
            </select>
          </label>
          <span className="text-micro text-ink-400 mc-canvas-hint">
            {t("Live transcript streams to Canvas.")}
          </span>
        </div>
      ) : (
        <div className="mc-telemetry">
          <div className="mc-timer-row">
            <span className="mc-dot" data-live={isLive || undefined} aria-hidden />
            <span className="mc-clock num" data-mc-elapsed>
              {formatOffsetMmSs(session.elapsedMs)}
            </span>
            <div className="mc-meter" aria-hidden>
              {METER_BARS.map((weight, idx) => {
                const height = isLive
                  ? Math.max(18, Math.min(100, Math.round(18 + session.level * weight * 82)))
                  : 22;
                return <span key={idx} className="mc-meter-bar" style={{ height: `${height}%` }} />;
              })}
            </div>
            <button
              type="button"
              className="lnk text-micro mc-canvas-link"
              onClick={openCanvas}
              data-mc-canvas-link
            >
              {t("Open Transcript")}
            </button>
          </div>
          <div className="mc-meta-row text-micro text-ink-400">
            <span className="num">
              {doneCount} {t("chunks synced")}
            </span>
            {pendingCount > 0 && (
              <span className="num">
                · {pendingCount} {t("queued")}
              </span>
            )}
            {failedCount > 0 && (
              <span className="num text-warn">
                · {failedCount} {t("failed")}
              </span>
            )}
            {decisionCount > 0 && (
              <span className="mc-tag num">
                {decisionCount} {t("Decisions")}
              </span>
            )}
            {actionCount > 0 && (
              <span className="mc-tag num">
                {actionCount} {t("Actions")}
              </span>
            )}
          </div>
        </div>
      )}

      {session.error && (
        <p className="mc-error text-micro text-fail" role="alert" data-mc-error>
          {t(session.error.text)}
        </p>
      )}
    </TurnCard>
  );
}
