import { translateUiText } from "../../../lib/locale";
import { beginPrivateOperation } from "../../../lib/privateSession";
import { sessionHeaders } from "../../../lib/sessionKey";
import {
  AudioNormalizeError,
  normalizeAudioFile,
  sniffAudioContainer,
  type NormalizedAudioChunks,
} from "./audioNormalize";
import {
  clampTranscriptUtf8,
  normalizeFailureMessage,
  normalizeRefusalCode,
  readErrorCode,
  transcribeFailureMessage,
  unavailableMessage,
} from "./screenAudioSession";
import type {
  ActionRefusal,
  ScreenAudioLanguage,
  WhatsAppComposeProvider,
} from "./screenProtocol";
import type { WhatsAppMediaDownloadResult } from "./screenServices";

export type WhatsAppMediaTranscribeResult =
  | { ok: true; text: string; durationSeconds: number; sha256: string }
  | { ok: false; refusal: ActionRefusal };

interface QuoteReply {
  available: boolean;
  max_duration_seconds: number;
  unavailable_reason: string | null;
}

interface TranscribeReply {
  text: string;
  duration_ms: number;
  repeated: boolean;
}

export type WhatsAppTranscribePostJson = (
  path: string,
  body: Record<string, unknown>,
  signal: AbortSignal,
) => Promise<{ ok: boolean; status: number; body: unknown }>;

async function defaultPostJson(
  path: string,
  body: Record<string, unknown>,
  signal: AbortSignal,
): Promise<{ ok: boolean; status: number; body: unknown }> {
  const op = beginPrivateOperation(signal);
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
    const parsed = await res.json().catch(() => null);
    return { ok: res.ok, status: res.status, body: parsed };
  } finally {
    op.dispose();
  }
}

function isAudioMediaPayload(mimeType: string, bytes: ArrayBuffer): boolean {
  const baseMime = mimeType.split(";", 1)[0]?.trim().toLowerCase() ?? "";
  if (baseMime.startsWith("audio/")) return true;
  if (baseMime === "" || baseMime === "application/octet-stream" || baseMime === "application/ogg") {
    return sniffAudioContainer(new Uint8Array(bytes.slice(0, 64))) !== null;
  }
  return false;
}

function defaultFileNameForAudio(fileName: string | null, mimeType: string): string {
  if (fileName && fileName.trim()) return fileName.trim();
  const baseMime = mimeType.split(";", 1)[0]?.trim().toLowerCase() ?? "";
  if (baseMime === "audio/mpeg") return "voice-note.mp3";
  if (baseMime === "audio/mp4" || baseMime === "audio/aac") return "voice-note.m4a";
  if (baseMime === "audio/wav" || baseMime === "audio/x-wav") return "voice-note.wav";
  if (baseMime === "audio/webm") return "voice-note.webm";
  return "voice-note.ogg";
}

function buildChunkRequestId(args: {
  provider: WhatsAppComposeProvider;
  sha256: string;
  chunkIndex: number;
  language: ScreenAudioLanguage;
  outputScript: "zh-Hant-HK" | null;
}): string {
  const safeHash = args.sha256.replace(/[^a-fA-F0-9]/g, "").slice(0, 32) || "audio";
  const lang = args.language || "auto";
  const script = args.outputScript ? "hk" : "raw";
  return `wa-stt.${args.provider}.${safeHash}.${args.chunkIndex}.${lang}.${script}`.slice(0, 128);
}

/**
 * Host-mediated transcription of an inbound/outbound WhatsApp audio message.
 * Reuses the board's existing `/api/app-screen-audio/*` broker and 16 kHz PCM16
 * WAV normalization so raw audio never leaves the host for speech recognition.
 */
export async function transcribeWhatsAppMedia(args: {
  conversationId: string;
  messageId: string;
  provider: WhatsAppComposeProvider;
  language?: ScreenAudioLanguage;
  actionToken: string;
  signal: AbortSignal;
  getLocale: () => "en" | "zh-TW";
  downloadMedia: (
    conversationId: string,
    messageId: string,
    signal: AbortSignal,
    provider: WhatsAppComposeProvider,
  ) => Promise<WhatsAppMediaDownloadResult>;
  normalize?: (
    file: Blob & { name?: string; lastModified?: number },
    options?: { signal?: AbortSignal },
  ) => Promise<NormalizedAudioChunks>;
  postJson?: WhatsAppTranscribePostJson;
}): Promise<WhatsAppMediaTranscribeResult> {
  const t = (english: string) => translateUiText(english, args.getLocale());
  const postJson = args.postJson ?? defaultPostJson;
  const normalize = args.normalize ?? normalizeAudioFile;
  const language: ScreenAudioLanguage = args.language ?? "";

  try {
    const quoteRes = await postJson(
      "/api/app-screen-audio/quote",
      { action_token: args.actionToken },
      args.signal,
    );
    if (!quoteRes.ok) {
      const code = readErrorCode(quoteRes.body) ?? (quoteRes.status === 403 ? "forbidden" : "unavailable");
      return { ok: false, refusal: { code, text: unavailableMessage(code, quoteRes.status, t) } };
    }
    const quote = quoteRes.body as QuoteReply | null;
    if (!quote || typeof quote.available !== "boolean") {
      return {
        ok: false,
        refusal: {
          code: "unavailable",
          text: t("Audio transcription is currently unavailable. Try again shortly."),
        },
      };
    }
    if (!quote.available) {
      const reason = normalizeRefusalCode(quote.unavailable_reason, "unavailable");
      return { ok: false, refusal: { code: reason, text: unavailableMessage(reason, 200, t) } };
    }
  } catch (error) {
    if (args.signal.aborted) {
      return { ok: false, refusal: { code: "cancelled", text: t("Transcription cancelled.") } };
    }
    if (error instanceof Error && /session|verif|auth/i.test(error.message)) {
      return {
        ok: false,
        refusal: {
          code: "unauthorized",
          text: t("Session verification is required before using audio transcription."),
        },
      };
    }
    return {
      ok: false,
      refusal: {
        code: "unavailable",
        text: t("Could not reach the audio transcription service. Check your connection and retry."),
      },
    };
  }

  const downloaded = await args.downloadMedia(
    args.conversationId,
    args.messageId,
    args.signal,
    args.provider,
  );
  if (!downloaded.ok) {
    return { ok: false, refusal: downloaded.refusal };
  }
  if (!isAudioMediaPayload(downloaded.mimeType, downloaded.bytes)) {
    return {
      ok: false,
      refusal: {
        code: "unsupported_audio_format",
        text: t("This attachment is not a supported audio message."),
      },
    };
  }

  let normalized: NormalizedAudioChunks;
  try {
    const blob = Object.assign(
      new Blob([downloaded.bytes], { type: downloaded.mimeType || "audio/ogg" }),
      { name: defaultFileNameForAudio(downloaded.fileName, downloaded.mimeType) },
    );
    normalized = await normalize(blob, { signal: args.signal });
  } catch (error) {
    if (args.signal.aborted) {
      return { ok: false, refusal: { code: "cancelled", text: t("Transcription cancelled.") } };
    }
    const code = error instanceof AudioNormalizeError ? error.code : "decode_failed";
    return {
      ok: false,
      refusal: { code, text: normalizeFailureMessage(error, t) },
    };
  }

  const outputScript = args.getLocale() === "zh-TW" ? "zh-Hant-HK" : null;
  const parts: string[] = [];

  for (const chunk of normalized.chunks) {
    if (args.signal.aborted) {
      return { ok: false, refusal: { code: "cancelled", text: t("Transcription cancelled.") } };
    }
    const requestId = buildChunkRequestId({
      provider: args.provider,
      sha256: downloaded.sha256,
      chunkIndex: chunk.index,
      language,
      outputScript,
    });
    try {
      const res = await postJson(
        "/api/app-screen-audio/transcribe",
        {
          action_token: args.actionToken,
          request_id: requestId,
          audio_base64: chunk.base64,
          ...(language ? { language } : {}),
          ...(outputScript ? { output_script: outputScript } : {}),
        },
        args.signal,
      );
      if (!res.ok || !res.body || typeof (res.body as TranscribeReply).text !== "string") {
        const code = readErrorCode(res.body) ?? "failed";
        return {
          ok: false,
          refusal: { code, text: transcribeFailureMessage(code, t) },
        };
      }
      const trimmed = (res.body as TranscribeReply).text.trim();
      if (trimmed) parts.push(trimmed);
    } catch {
      if (args.signal.aborted) {
        return { ok: false, refusal: { code: "cancelled", text: t("Transcription cancelled.") } };
      }
      return {
        ok: false,
        refusal: {
          code: "network",
          text: t("Network interrupted while transcribing. Retry failed segments."),
        },
      };
    }
  }

  return {
    ok: true,
    text: clampTranscriptUtf8(parts.join("\n")),
    durationSeconds: normalized.durationSeconds,
    sha256: downloaded.sha256,
  };
}
