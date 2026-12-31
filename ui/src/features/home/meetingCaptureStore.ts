import { useSyncExternalStore } from "react";
import {
  beginPrivateOperation,
  onPrivateReadsPaused,
  onPrivateSessionReset,
  privateReadsAllowed,
  type PrivateOperation,
} from "../../lib/privateSession";

const storeText = (english: string): string => english;
import { resources } from "../../lib/resources";
import { sessionHeaders } from "../../lib/sessionKey";
import { openTranscriptView } from "../canvas/canvasStore";
import {
  RECORD_SEGMENT_SECONDS,
  normalizeAudioFile,
  startLiveMicrophoneCapture,
  type LiveMicrophoneCapture,
  type NormalizedAudioChunks,
  type WavAudioChunk,
} from "../workspace-apps/screen/audioNormalize";
import {
  clampTranscriptUtf8,
  normalizeFailureMessage,
  randomAudioSessionId,
  readErrorCode,
  transcribeFailureMessage,
  unavailableMessage,
} from "../workspace-apps/screen/screenAudioSession";
import { SPEECH_LANGUAGE_HINT, type MeetingCaptureCardModel } from "./chatCards";
import { sendToMaster } from "./send";

/**
 * CAD-2924: conversation-scoped live Meeting Minutes capture & upload state.
 * Keeps audio chunking and transcription out of React state and out of chat
 * composers; transcript lines stream exclusively to Canvas (`TranscriptViewBody`).
 */

export type MeetingCapturePhase =
  | "idle"
  | "starting"
  | "recording"
  | "paused"
  | "processing"
  | "ready"
  | "submitted"
  | "error";

export type MeetingChunkStatus = "queued" | "transcribing" | "done" | "failed";

export type MeetingMarkerKind = "decision" | "action";

export interface MeetingTranscriptChunk {
  index: number;
  requestId: string;
  startOffsetMs: number;
  durationMs: number;
  status: MeetingChunkStatus;
  text: string;
  errorCode: string | null;
  errorText: string | null;
  /** Retained only while queued / transcribing / failed for inline retry; cleared on success. */
  audioBase64: string;
}

export interface MeetingTranscriptMarker {
  id: string;
  kind: MeetingMarkerKind;
  offsetMs: number;
  createdAt: string;
  source?: "manual" | "minutes";
}

/** Find the chunk index that best covers `offsetMs`; -1 when no chunks exist yet. */
export function chunkIndexForOffset(
  chunks: readonly MeetingTranscriptChunk[],
  offsetMs: number,
): number {
  if (chunks.length === 0) return -1;
  for (let i = 0; i < chunks.length; i++) {
    const c = chunks[i]!;
    if (offsetMs >= c.startOffsetMs && offsetMs < c.startOffsetMs + Math.max(1, c.durationMs)) {
      return c.index;
    }
  }
  if (offsetMs < chunks[0]!.startOffsetMs) return chunks[0]!.index;
  return chunks[chunks.length - 1]!.index;
}

export interface MeetingCaptureSession {
  sessionId: string;
  title: string;
  language: string;
  phase: MeetingCapturePhase;
  elapsedMs: number;
  level: number;
  chunks: MeetingTranscriptChunk[];
  markers: MeetingTranscriptMarker[];
  error: { code: string; text: string } | null;
  submittedAt: string | null;
  highlightOffsetMs: number | null;
  highlightSeq: number;
}

export interface MeetingCaptureDeps {
  startLiveMic: (options: {
    segmentSeconds?: number;
    onLevel?: (level: number) => void;
    onElapsedMs?: (elapsedMs: number) => void;
    onSegment: (chunk: WavAudioChunk) => void;
  }) => Promise<LiveMicrophoneCapture>;
  normalizeFile: (
    file: Blob & { name?: string; lastModified?: number },
    options?: { signal?: AbortSignal },
  ) => Promise<NormalizedAudioChunks>;
  postJson: (
    path: string,
    body: Record<string, unknown>,
    signal: AbortSignal,
  ) => Promise<{ ok: boolean; status: number; body: unknown }>;
  sendTranscript: (
    text: string,
    conversation?: string,
  ) => Promise<{ ok: true } | { ok: false; error: string }>;
}

const DEFAULT_LANGUAGE = "zh-HK";

const defaultPostJson: MeetingCaptureDeps["postJson"] = async (path, body, signal) => {
  const op: PrivateOperation = beginPrivateOperation(signal);
  try {
    const res = await op.fetch(path, {
      method: "POST",
      credentials: "same-origin",
      cache: "no-store",
      headers: {
        "Content-Type": "application/json",
        "X-Cadence-Board": "1",
        ...sessionHeaders(),
      },
      body: JSON.stringify(body),
    });
    const parsed = (await res.json().catch(() => null)) as unknown;
    return { ok: res.ok, status: res.status, body: parsed };
  } finally {
    op.dispose();
  }
};

const defaultSendTranscript: MeetingCaptureDeps["sendTranscript"] = (text, conversation) =>
  sendToMaster(text, undefined, undefined, undefined, conversation);

const defaultDeps: MeetingCaptureDeps = {
  startLiveMic: startLiveMicrophoneCapture,
  normalizeFile: (file, options) => normalizeAudioFile(file, options),
  postJson: defaultPostJson,
  sendTranscript: defaultSendTranscript,
};

let activeDeps: MeetingCaptureDeps = defaultDeps;

interface RuntimeHandles {
  mic: LiveMicrophoneCapture | null;
  abort: AbortController | null;
  pumping: boolean;
  drainWaiters: (() => void)[];
  nextOffsetMs: number;
  markerSeq: number;
}

const sessions = new Map<string, MeetingCaptureSession>();
const runtimes = new Map<string, RuntimeHandles>();
const sessionListeners = new Map<string, Set<() => void>>();

function getRuntime(sessionId: string): RuntimeHandles {
  let rt = runtimes.get(sessionId);
  if (!rt) {
    rt = {
      mic: null,
      abort: null,
      pumping: false,
      drainWaiters: [],
      nextOffsetMs: 0,
      markerSeq: 0,
    };
    runtimes.set(sessionId, rt);
  }
  return rt;
}

function emitSession(sessionId: string): void {
  const set = sessionListeners.get(sessionId);
  if (!set) return;
  for (const listener of [...set]) listener();
}

function updateSession(
  sessionId: string,
  updater: (prev: MeetingCaptureSession) => MeetingCaptureSession,
): MeetingCaptureSession | null {
  const prev = sessions.get(sessionId);
  if (!prev) return null;
  const next = updater(prev);
  if (next === prev) return prev;
  sessions.set(sessionId, next);
  emitSession(sessionId);
  return next;
}

function resolveDrainWaiters(rt: RuntimeHandles): void {
  if (rt.drainWaiters.length === 0) return;
  const waiters = rt.drainWaiters;
  rt.drainWaiters = [];
  for (const wake of waiters) wake();
}

function waitForQueueDrain(sessionId: string): Promise<void> {
  const rt = getRuntime(sessionId);
  const current = sessions.get(sessionId);
  const busy =
    rt.pumping ||
    !!current?.chunks.some((c) => c.status === "queued" || c.status === "transcribing");
  if (!busy) return Promise.resolve();
  return new Promise((resolve) => {
    rt.drainWaiters.push(resolve);
  });
}

function normalizeLanguageHint(language?: string): string {
  if (language && SPEECH_LANGUAGE_HINT.test(language)) return language;
  return DEFAULT_LANGUAGE;
}

/** Format millisecond offset into `[MM:SS]`-compatible `MM:SS` (or `H:MM:SS` >= 1h). */
export function formatOffsetMmSs(offsetMs: number): string {
  const totalSec = Math.max(0, Math.floor(offsetMs / 1000));
  const hours = Math.floor(totalSec / 3600);
  const mins = Math.floor((totalSec % 3600) / 60);
  const secs = totalSec % 60;
  if (hours > 0) {
    return `${hours}:${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}`;
  }
  return `${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}`;
}

export function ensureMeetingSession(model: MeetingCaptureCardModel): MeetingCaptureSession {
  const existing = sessions.get(model.sessionId);
  if (existing) {
    if (existing.title !== model.title) {
      return updateSession(model.sessionId, (prev) => ({ ...prev, title: model.title })) ?? existing;
    }
    return existing;
  }
  const initial: MeetingCaptureSession = {
    sessionId: model.sessionId,
    title: model.title,
    language: normalizeLanguageHint(model.language),
    phase: "idle",
    elapsedMs: 0,
    level: 0,
    chunks: [],
    markers: [],
    error: null,
    submittedAt: null,
    highlightOffsetMs: null,
    highlightSeq: 0,
  };
  sessions.set(model.sessionId, initial);
  return initial;
}

export function meetingSessionSnapshot(sessionId: string): MeetingCaptureSession | null {
  return sessions.get(sessionId) ?? null;
}

export function subscribeMeetingSession(sessionId: string, listener: () => void): () => void {
  let set = sessionListeners.get(sessionId);
  if (!set) {
    set = new Set();
    sessionListeners.set(sessionId, set);
  }
  set.add(listener);
  return () => {
    const current = sessionListeners.get(sessionId);
    if (!current) return;
    current.delete(listener);
    if (current.size === 0) sessionListeners.delete(sessionId);
  };
}

export function useMeetingSession(model: MeetingCaptureCardModel): MeetingCaptureSession {
  const ensured = ensureMeetingSession(model);
  return (
    useSyncExternalStore(
      (listener) => subscribeMeetingSession(model.sessionId, listener),
      () => sessions.get(model.sessionId) ?? ensured,
      () => sessions.get(model.sessionId) ?? ensured,
    ) ?? ensured
  );
}

export function useOptionalMeetingSession(sessionId: string): MeetingCaptureSession | null {
  return useSyncExternalStore(
    (listener) => subscribeMeetingSession(sessionId, listener),
    () => sessions.get(sessionId) ?? null,
    () => sessions.get(sessionId) ?? null,
  );
}

export function setMeetingLanguage(sessionId: string, language: string): void {
  const nextLang = language === "auto" || SPEECH_LANGUAGE_HINT.test(language) ? language : DEFAULT_LANGUAGE;
  updateSession(sessionId, (prev) =>
    prev.phase === "idle" || prev.phase === "error" || prev.phase === "ready"
      ? { ...prev, language: nextLang }
      : prev,
  );
}

async function runQuotePreflight(
  sessionId: string,
  signal: AbortSignal,
): Promise<{ code: string; text: string } | null> {
  if (!privateReadsAllowed()) {
    return {
      code: "unauthorized",
      text: storeText("Session verification is required before using audio transcription."),
    };
  }
  try {
    const res = await activeDeps.postJson("/api/chat-audio/quote", { session_id: sessionId }, signal);
    const body = res.body as { available?: unknown; unavailable_reason?: unknown } | null;
    if (!res.ok) {
      const code = readErrorCode(res.body) ?? (res.status === 403 ? "owner_required" : "unavailable");
      return { code, text: unavailableMessage(code, res.status, storeText) };
    }
    if (!body || typeof body.available !== "boolean") {
      return {
        code: "unavailable",
        text: storeText("Audio transcription is currently unavailable. Try again shortly."),
      };
    }
    if (!body.available) {
      const reason = typeof body.unavailable_reason === "string" ? body.unavailable_reason : "unavailable";
      return { code: reason, text: unavailableMessage(reason, 200, storeText) };
    }
    return null;
  } catch {
    return {
      code: "unavailable",
      text: storeText("Could not reach the audio transcription service. Check your connection and retry."),
    };
  }
}

function enqueueWavChunk(sessionId: string, wav: WavAudioChunk): void {
  const rt = getRuntime(sessionId);
  const startOffsetMs = rt.nextOffsetMs;
  rt.nextOffsetMs += wav.durationMs;
  const chunk: MeetingTranscriptChunk = {
    index: wav.index,
    requestId: `mc_req_${randomAudioSessionId()}_${wav.index}`,
    startOffsetMs,
    durationMs: wav.durationMs,
    status: "queued",
    text: "",
    errorCode: null,
    errorText: null,
    audioBase64: wav.base64,
  };
  updateSession(sessionId, (prev) => ({
    ...prev,
    elapsedMs: Math.max(prev.elapsedMs, startOffsetMs + wav.durationMs),
    chunks: [...prev.chunks, chunk],
  }));
  void pumpQueue(sessionId);
}

async function pumpQueue(sessionId: string): Promise<void> {
  const rt = getRuntime(sessionId);
  if (rt.pumping) return;
  const session = sessions.get(sessionId);
  if (!session) return;
  const queued = session.chunks.find((c) => c.status === "queued");
  if (!queued) {
    resolveDrainWaiters(rt);
    return;
  }
  const abort = (rt.abort ??= new AbortController());
  if (abort.signal.aborted) {
    resolveDrainWaiters(rt);
    return;
  }

  rt.pumping = true;
  let canRedispatch = queued.errorCode === "rate_limited";
  let currentRequestId = queued.requestId;

  updateSession(sessionId, (prev) => ({
    ...prev,
    chunks: prev.chunks.map((c) =>
      c.index === queued.index ? { ...c, status: "transcribing", errorCode: null, errorText: null } : c,
    ),
  }));

  try {
    for (;;) {
      const latest = sessions.get(sessionId);
      const lang = latest?.language;
      const normalizedLang = lang && lang !== "auto" && SPEECH_LANGUAGE_HINT.test(lang) ? lang : undefined;
      const payload: Record<string, unknown> = {
        session_id: sessionId,
        request_id: currentRequestId,
        audio_base64: queued.audioBase64,
        ...(normalizedLang ? { language: normalizedLang } : {}),
        ...(normalizedLang === "zh-HK" || normalizedLang === "yue" ? { output_script: "zh-Hant-HK" } : {}),
      };
      const res = await activeDeps.postJson("/api/chat-audio/transcribe", payload, abort.signal);
      if (abort.signal.aborted) return;

      const body = res.body as { text?: unknown; code?: unknown } | null;
      if (canRedispatch && res.status === 409 && body && body.code === "generation_released") {
        canRedispatch = false;
        currentRequestId = `mc_req_${randomAudioSessionId()}_${queued.index}`;
        updateSession(sessionId, (prev) => ({
          ...prev,
          chunks: prev.chunks.map((c) =>
            c.index === queued.index ? { ...c, requestId: currentRequestId } : c,
          ),
        }));
        continue;
      }

      if (!res.ok || !body || typeof body.text !== "string") {
        const code = readErrorCode(res.body) ?? (res.status === 403 ? "owner_required" : "failed");
        const text = transcribeFailureMessage(code, storeText);
        updateSession(sessionId, (prev) => ({
          ...prev,
          error: { code, text },
          chunks: prev.chunks.map((c) =>
            c.index === queued.index
              ? { ...c, status: "failed", errorCode: code, errorText: text }
              : c,
          ),
        }));
      } else {
        const cleanText = body.text.trim();
        updateSession(sessionId, (prev) => {
          const chunks = prev.chunks.map((c) =>
            c.index === queued.index
              ? {
                  ...c,
                  status: "done" as const,
                  text: cleanText,
                  errorCode: null,
                  errorText: null,
                  audioBase64: "",
                }
              : c,
          );
          const hasFailure = chunks.some((c) => c.status === "failed");
          return {
            ...prev,
            chunks,
            error: hasFailure ? prev.error : null,
          };
        });
      }
      break;
    }
  } catch {
    if (!abort.signal.aborted) {
      const text = storeText("Network interrupted while transcribing. Retry failed segments.");
      updateSession(sessionId, (prev) => ({
        ...prev,
        error: { code: "network", text },
        chunks: prev.chunks.map((c) =>
          c.index === queued.index
            ? { ...c, status: "failed", errorCode: "network", errorText: text }
            : c,
        ),
      }));
    }
  } finally {
    rt.pumping = false;
    const after = sessions.get(sessionId);
    if (!abort.signal.aborted && after?.chunks.some((c) => c.status === "queued")) {
      queueMicrotask(() => {
        void pumpQueue(sessionId);
      });
    } else {
      resolveDrainWaiters(rt);
    }
  }
}

function micSetupMessage(err: unknown): string {
  const msg = err instanceof Error ? err.message : String(err ?? "");
  if (msg === "microphone_unsupported" || msg === "webaudio_unsupported") {
    return storeText("Live microphone recording is unavailable in this browser. Upload an audio file instead.");
  }
  if (/notallowed|permission|denied/i.test(msg)) {
    return storeText("Microphone permission was denied. Allow microphone access or upload an audio file.");
  }
  return storeText("Could not start microphone capture. Try uploading an audio file instead.");
}

export async function startMeetingRecording(sessionId: string): Promise<boolean> {
  const existing = sessions.get(sessionId);
  if (!existing || (existing.phase !== "idle" && existing.phase !== "error" && existing.phase !== "submitted" && existing.phase !== "ready")) {
    return false;
  }
  const rt = getRuntime(sessionId);
  if (rt.mic) {
    await rt.mic.abort().catch(() => {});
    rt.mic = null;
  }
  rt.abort?.abort();
  rt.abort = new AbortController();
  rt.nextOffsetMs = 0;

  updateSession(sessionId, (prev) => ({
    ...prev,
    phase: "starting",
    elapsedMs: 0,
    level: 0,
    chunks: [],
    markers: [],
    error: null,
    submittedAt: null,
  }));

  const refusal = await runQuotePreflight(sessionId, rt.abort.signal);
  if (refusal) {
    updateSession(sessionId, (prev) => ({
      ...prev,
      phase: "error",
      error: refusal,
    }));
    return false;
  }

  try {
    const mic = await activeDeps.startLiveMic({
      segmentSeconds: RECORD_SEGMENT_SECONDS,
      onLevel: (level) => {
        updateSession(sessionId, (prev) =>
          prev.phase === "recording" ? { ...prev, level } : prev,
        );
      },
      onElapsedMs: (elapsedMs) => {
        updateSession(sessionId, (prev) =>
          prev.phase === "recording" ? { ...prev, elapsedMs: Math.max(prev.elapsedMs, elapsedMs) } : prev,
        );
      },
      onSegment: (chunk) => {
        enqueueWavChunk(sessionId, chunk);
      },
    });
    if (rt.abort?.signal.aborted) {
      await mic.abort().catch(() => {});
      return false;
    }
    rt.mic = mic;
    const latest = updateSession(sessionId, (prev) => ({
      ...prev,
      phase: "recording",
      error: null,
    }));
    openTranscriptView({ sessionId, title: latest?.title ?? existing.title });
    return true;
  } catch (err) {
    updateSession(sessionId, (prev) => ({
      ...prev,
      phase: "error",
      error: { code: "microphone_failed", text: micSetupMessage(err) },
    }));
    return false;
  }
}

export function pauseMeetingRecording(sessionId: string): void {
  const rt = getRuntime(sessionId);
  rt.mic?.pause();
  updateSession(sessionId, (prev) =>
    prev.phase === "recording" ? { ...prev, phase: "paused", level: 0 } : prev,
  );
}

export function resumeMeetingRecording(sessionId: string): void {
  const rt = getRuntime(sessionId);
  rt.mic?.resume();
  updateSession(sessionId, (prev) =>
    prev.phase === "paused" ? { ...prev, phase: "recording" } : prev,
  );
}

export function addMeetingMarker(sessionId: string, kind: MeetingMarkerKind): MeetingTranscriptMarker | null {
  const session = sessions.get(sessionId);
  if (!session || (session.phase !== "recording" && session.phase !== "paused")) return null;
  const rt = getRuntime(sessionId);
  const marker: MeetingTranscriptMarker = {
    id: `mk_${++rt.markerSeq}`,
    kind,
    offsetMs: session.elapsedMs,
    createdAt: new Date().toISOString(),
  };
  updateSession(sessionId, (prev) => ({
    ...prev,
    markers: [...prev.markers, marker],
  }));
  return marker;
}

export async function uploadMeetingAudioFile(
  sessionId: string,
  file: Blob & { name?: string; lastModified?: number },
): Promise<boolean> {
  const existing = sessions.get(sessionId);
  if (!existing) return false;
  const rt = getRuntime(sessionId);
  if (rt.mic) {
    await rt.mic.abort().catch(() => {});
    rt.mic = null;
  }
  rt.abort?.abort();
  rt.abort = new AbortController();
  rt.nextOffsetMs = 0;

  updateSession(sessionId, (prev) => ({
    ...prev,
    phase: "processing",
    elapsedMs: 0,
    level: 0,
    chunks: [],
    markers: [],
    error: null,
    submittedAt: null,
  }));

  const refusal = await runQuotePreflight(sessionId, rt.abort.signal);
  if (refusal) {
    updateSession(sessionId, (prev) => ({
      ...prev,
      phase: "error",
      error: refusal,
    }));
    return false;
  }

  try {
    const normalized = await activeDeps.normalizeFile(file, { signal: rt.abort.signal });
    if (rt.abort.signal.aborted) return false;
    openTranscriptView({ sessionId, title: existing.title });
    for (const chunk of normalized.chunks) {
      enqueueWavChunk(sessionId, chunk);
    }
    await waitForQueueDrain(sessionId);
    if (rt.abort.signal.aborted) return false;
    updateSession(sessionId, (prev) => ({
      ...prev,
      phase: "ready",
    }));
    return true;
  } catch (err) {
    updateSession(sessionId, (prev) => ({
      ...prev,
      phase: "error",
      error: {
        code: "normalize_failed",
        text: normalizeFailureMessage(err, storeText),
      },
    }));
    return false;
  }
}

export function retryMeetingChunk(sessionId: string, chunkIndex: number): boolean {
  const session = sessions.get(sessionId);
  const target = session?.chunks.find((c) => c.index === chunkIndex);
  if (!session || !target || target.status !== "failed" || !target.audioBase64) return false;
  const rt = getRuntime(sessionId);
  if (!rt.abort || rt.abort.signal.aborted) {
    rt.abort = new AbortController();
  }
  updateSession(sessionId, (prev) => ({
    ...prev,
    chunks: prev.chunks.map((c) =>
      c.index === chunkIndex ? { ...c, status: "queued", errorText: null } : c,
    ),
  }));
  void pumpQueue(sessionId);
  return true;
}

export function retryAllFailedMeetingChunks(sessionId: string): number {
  const session = sessions.get(sessionId);
  if (!session) return 0;
  const failed = session.chunks.filter((c) => c.status === "failed" && c.audioBase64);
  if (failed.length === 0) return 0;
  const rt = getRuntime(sessionId);
  if (!rt.abort || rt.abort.signal.aborted) {
    rt.abort = new AbortController();
  }
  updateSession(sessionId, (prev) => ({
    ...prev,
    error: null,
    chunks: prev.chunks.map((c) =>
      c.status === "failed" && c.audioBase64 ? { ...c, status: "queued", errorText: null } : c,
    ),
  }));
  void pumpQueue(sessionId);
  return failed.length;
}

export function formatMeetingTranscriptMessage(session: MeetingCaptureSession): string {
  const header = `Meeting transcript: ${session.title} (${session.sessionId})`;
  const meta = `Duration: ${formatOffsetMmSs(session.elapsedMs)} · Language: ${session.language}`;
  const markerLines = session.markers.map(
    (m) => `- [${formatOffsetMmSs(m.offsetMs)}] ${m.kind === "decision" ? "Decision" : "Action"}`,
  );
  const transcriptLines: string[] = [];
  for (const chunk of session.chunks) {
    const ts = `[${formatOffsetMmSs(chunk.startOffsetMs)}]`;
    if (chunk.status === "done" && chunk.text.trim()) {
      transcriptLines.push(`${ts} ${chunk.text.trim()}`);
    } else if (chunk.status === "failed") {
      transcriptLines.push(`${ts} [untranscribed audio segment]`);
    }
  }
  const parts = [
    header,
    meta,
    `Draft Meeting Minutes v1 as a markdown artifact (\`artifact_put\`) with [MM:SS] citations and explicit To Confirm items. Start with a Markdown # title, then the standalone paragraph "Session: ${session.sessionId}", then a blank line. This header links the citations to this transcript.`,
  ];
  if (markerLines.length > 0) {
    parts.push(["Markers:", ...markerLines].join("\n"));
  }
  parts.push(["Transcript:", ...transcriptLines].join("\n"));
  return clampTranscriptUtf8(parts.join("\n\n"));
}

export async function submitMeetingTranscript(sessionId: string): Promise<boolean> {
  const current = sessions.get(sessionId);
  if (!current) return false;
  const hasUsableChunk = current.chunks.some((c) => c.status === "done" && c.text.trim() !== "");
  const hasFailed = current.chunks.some((c) => c.status === "failed");
  if (!hasUsableChunk && !hasFailed) {
    updateSession(sessionId, (prev) => ({
      ...prev,
      phase: "ready",
      error: {
        code: "empty_transcript",
        text: storeText("No speech was captured yet."),
      },
    }));
    return false;
  }
  const conversation = resources.masterThread.get().data?.conversation;
  const messageBody = formatMeetingTranscriptMessage(current);
  updateSession(sessionId, (prev) => ({ ...prev, phase: "processing" }));
  const sent = await activeDeps.sendTranscript(messageBody, conversation);
  if (!sent.ok) {
    updateSession(sessionId, (prev) => ({
      ...prev,
      phase: "ready",
      error: { code: "send_failed", text: sent.error },
    }));
    return false;
  }
  updateSession(sessionId, (prev) => ({
    ...prev,
    phase: "submitted",
    error: null,
    submittedAt: new Date().toISOString(),
  }));
  return true;
}

export async function stopAndDraftMeetingMinutes(sessionId: string): Promise<boolean> {
  const current = sessions.get(sessionId);
  if (!current) return false;
  const rt = getRuntime(sessionId);

  updateSession(sessionId, (prev) => ({
    ...prev,
    phase: "processing",
    level: 0,
  }));

  if (rt.mic) {
    const finished = await rt.mic.finish().catch(() => null);
    rt.mic = null;
    if (finished) {
      updateSession(sessionId, (prev) => ({
        ...prev,
        elapsedMs: Math.max(prev.elapsedMs, finished.durationSeconds * 1000),
      }));
    }
  }

  await waitForQueueDrain(sessionId);
  const afterDrain = sessions.get(sessionId);
  if (!afterDrain) return false;

  if (afterDrain.chunks.some((c) => c.status === "failed")) {
    updateSession(sessionId, (prev) => ({
      ...prev,
      phase: "ready",
      error: prev.error ?? {
        code: "chunk_failed",
        text: storeText("Some audio segments did not finish transcribing. Retry to complete."),
      },
    }));
    return false;
  }

  return submitMeetingTranscript(sessionId);
}

export async function discardMeetingSession(sessionId: string): Promise<void> {
  const rt = getRuntime(sessionId);
  rt.abort?.abort();
  rt.abort = null;
  if (rt.mic) {
    await rt.mic.abort().catch(() => {});
    rt.mic = null;
  }
  rt.nextOffsetMs = 0;
  resolveDrainWaiters(rt);
  updateSession(sessionId, (prev) => ({
    ...prev,
    phase: "idle",
    elapsedMs: 0,
    level: 0,
    chunks: [],
    markers: [],
    error: null,
    submittedAt: null,
  }));
}

/** Focus the Canvas Transcript view and scroll/highlight the chunk covering `offsetMs`. */
export function jumpToTranscriptTimestamp(sessionId: string, offsetMs: number): boolean {
  const session = sessions.get(sessionId);
  if (!session) return false;
  const safeOffset = Math.max(0, Math.round(offsetMs));
  updateSession(sessionId, (prev) => ({
    ...prev,
    highlightOffsetMs: safeOffset,
    highlightSeq: prev.highlightSeq + 1,
  }));
  openTranscriptView({ sessionId, title: session.title });
  return true;
}

const MINUTES_SESSION_RE = /\b(mc_[a-zA-Z0-9_-]+)\b/;
const HEADING_LINE_RE = /^#{1,6}\s+(.+?)\s*#*$/;
const TIMESTAMP_TOKEN_RE = /\[(\d{1,2}:\d{2}(?::\d{2})?)\]/g;

function classifyMinutesHeading(heading: string): MeetingMarkerKind | null {
  const normalized = heading.trim().toLowerCase();
  if (!normalized || /to\s+confirm|待確認|open\s+questions?/i.test(normalized)) return null;
  if (/decision|決議|決定/i.test(normalized)) return "decision";
  if (/action\s*items?|\bactions?\b|follow[- ]?ups?|next\s*steps?|行動項目|待辦|跟進/i.test(normalized)) {
    return "action";
  }
  return null;
}

/** The session paragraph immediately below the title is the only declaration.
 * Session-like text elsewhere, such as snippets or comments, is content. */
export function minutesSessionId(markdown: string): string | null {
  return /^ {0,3}#[ \t]+[^\r\n]+\r?\n(?:[ \t]*\r?\n)* {0,3}Session:[ \t]*(mc_[a-zA-Z0-9_-]+)[ \t]*(?=\r?\n(?:[ \t]*\r?\n| {0,3}#{1,6}(?:[ \t]|\r?\n|$)|$)|$)/.exec(markdown)?.[1] ?? null;
}

/**
 * Extract `decision` and `action` `[MM:SS]` timestamp markers (plus optional `mc_...` session id)
 * from a Meeting Minutes Markdown artifact.
 */
export function extractMinutesMarkers(markdown: string): {
  sessionId: string | null;
  markers: Array<{ kind: MeetingMarkerKind; offsetMs: number }>;
} {
  const sessionId = minutesSessionId(markdown) ?? MINUTES_SESSION_RE.exec(markdown)?.[1] ?? null;
  const markers: Array<{ kind: MeetingMarkerKind; offsetMs: number }> = [];
  const seen = new Set<string>();
  let currentKind: MeetingMarkerKind | null = null;

  for (const rawLine of markdown.split(/\r?\n/)) {
    const headingMatch = HEADING_LINE_RE.exec(rawLine.trim());
    if (headingMatch) {
      currentKind = classifyMinutesHeading(headingMatch[1] ?? "");
      continue;
    }
    if (!currentKind) continue;
    TIMESTAMP_TOKEN_RE.lastIndex = 0;
    let tokenMatch: RegExpExecArray | null;
    while ((tokenMatch = TIMESTAMP_TOKEN_RE.exec(rawLine)) !== null) {
      const offsetMs = parseTimestampTokenMs(tokenMatch[1] ?? "");
      if (offsetMs === null) continue;
      const key = `${currentKind}:${offsetMs}`;
      if (seen.has(key)) continue;
      seen.add(key);
      markers.push({ kind: currentKind, offsetMs });
    }
  }
  return { sessionId, markers };
}

/**
 * Sync `decision` / `action` markers parsed from a drafted Meeting Minutes Markdown artifact
 * into `sessionId`'s transcript markers while preserving manual markers.
 */
export function syncMinutesMarkers(sessionId: string, markdown: string): number {
  const session = sessions.get(sessionId);
  if (!session) return 0;
  const extracted = extractMinutesMarkers(markdown);
  if (extracted.sessionId !== null && extracted.sessionId !== sessionId) return 0;
  if (extracted.sessionId === null && extracted.markers.length === 0) return 0;

  const manual = session.markers.filter((m) => m.source !== "minutes");
  const keyFor = (kind: MeetingMarkerKind, offsetMs: number) => {
    const slot = session.chunks.length > 0 ? chunkIndexForOffset(session.chunks, offsetMs) : offsetMs;
    return `${kind}:${slot}`;
  };
  const manualKeys = new Set(manual.map((m) => keyFor(m.kind, m.offsetMs)));
  const seenExtracted = new Set<string>();
  const filteredExtracted: Array<{ kind: MeetingMarkerKind; offsetMs: number }> = [];
  for (const m of extracted.markers) {
    const k = keyFor(m.kind, m.offsetMs);
    if (manualKeys.has(k) || seenExtracted.has(k)) continue;
    seenExtracted.add(k);
    filteredExtracted.push(m);
  }

  const existingMinutes = session.markers.filter((m) => m.source === "minutes");
  const existingSig = existingMinutes.map((m) => `${m.kind}:${m.offsetMs}`).join("|");
  const nextSig = filteredExtracted.map((m) => `${m.kind}:${m.offsetMs}`).join("|");
  if (existingSig === nextSig) return 0;

  const rt = getRuntime(sessionId);
  const now = new Date().toISOString();
  const nextMinutes: MeetingTranscriptMarker[] = filteredExtracted.map((m) => ({
    id: `mk_${++rt.markerSeq}`,
    kind: m.kind,
    offsetMs: m.offsetMs,
    createdAt: now,
    source: "minutes",
  }));

  updateSession(sessionId, (prev) => ({
    ...prev,
    markers: [...prev.markers.filter((m) => m.source !== "minutes"), ...nextMinutes],
  }));
  return nextMinutes.length;
}

/** Toggle a `decision` or `action` marker on a specific transcript chunk row (works in any phase with chunks). */
export function toggleMeetingRowMarker(
  sessionId: string,
  kind: MeetingMarkerKind,
  offsetMs: number,
): boolean {
  const session = sessions.get(sessionId);
  if (!session || session.chunks.length === 0) return false;
  const targetIdx = chunkIndexForOffset(session.chunks, offsetMs);
  if (targetIdx < 0) return false;

  const existsOnChunk = session.markers.some(
    (m) => m.kind === kind && chunkIndexForOffset(session.chunks, m.offsetMs) === targetIdx,
  );

  if (existsOnChunk) {
    updateSession(sessionId, (prev) => ({
      ...prev,
      markers: prev.markers.filter(
        (m) => !(m.kind === kind && chunkIndexForOffset(prev.chunks, m.offsetMs) === targetIdx),
      ),
    }));
    return false;
  }

  const rt = getRuntime(sessionId);
  const marker: MeetingTranscriptMarker = {
    id: `mk_${++rt.markerSeq}`,
    kind,
    offsetMs: Math.max(0, Math.round(offsetMs)),
    createdAt: new Date().toISOString(),
    source: "manual",
  };
  updateSession(sessionId, (prev) => ({
    ...prev,
    markers: [...prev.markers, marker],
  }));
  return true;
}

/** Parse `[MM:SS]` or `[HH:MM:SS]` string (without brackets) to millisecond offset. */
export function parseTimestampTokenMs(raw: string): number | null {
  const m = /^(?:(\d{1,2}):)?(\d{2}):(\d{2})$/.exec(raw.trim());
  if (!m) return null;
  const hours = m[1] ? Number(m[1]) : 0;
  const mins = Number(m[2]);
  const secs = Number(m[3]);
  if (mins >= 60 || secs >= 60) return null;
  return (hours * 3600 + mins * 60 + secs) * 1000;
}

function abortAllRuntimes(): void {
  for (const [, rt] of runtimes) {
    rt.abort?.abort();
    rt.abort = null;
    if (rt.mic) {
      void rt.mic.abort().catch(() => {});
      rt.mic = null;
    }
    resolveDrainWaiters(rt);
  }
}

onPrivateReadsPaused(() => {
  abortAllRuntimes();
});

onPrivateSessionReset(() => {
  abortAllRuntimes();
  sessions.clear();
  runtimes.clear();
  for (const [, listeners] of sessionListeners) {
    for (const listener of [...listeners]) listener();
  }
});

/** Test-only overrides for deterministic mic, normalization, audio broker, and send mocks. */
export function setMeetingCaptureDeps(overrides: Partial<MeetingCaptureDeps> | null): void {
  activeDeps = overrides ? { ...defaultDeps, ...overrides } : defaultDeps;
}

export function resetMeetingCaptureStore(): void {
  abortAllRuntimes();
  sessions.clear();
  runtimes.clear();
  activeDeps = defaultDeps;
}
