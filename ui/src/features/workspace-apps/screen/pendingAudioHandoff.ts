import type { ScreenAudioLanguage } from "./screenProtocol";

export interface PendingAudioHandoff {
  streamPromise: Promise<MediaStream>;
  language: ScreenAudioLanguage;
}

interface StoredHandoff extends PendingAudioHandoff {
  timer: ReturnType<typeof setTimeout>;
  claimed: boolean;
  cancelled: boolean;
}

const HANDOFF_TTL_MS = 15_000;
const pendingHandoffs = new Map<string, StoredHandoff>();

export function stopMediaStreamTracks(stream: MediaStream | null | undefined): void {
  if (!stream || typeof stream.getTracks !== "function") return;
  for (const track of stream.getTracks()) {
    try {
      track.stop();
    } catch {
      // ignore track cleanup errors
    }
  }
}

function disposeEntry(key: string, entry: StoredHandoff): void {
  if (entry.claimed || entry.cancelled) return;
  entry.cancelled = true;
  clearTimeout(entry.timer);
  if (pendingHandoffs.get(key) === entry) {
    pendingHandoffs.delete(key);
  }
  void entry.streamPromise.then(
    (stream) => stopMediaStreamTracks(stream),
    () => undefined,
  );
}

/**
 * Synchronously start `getUserMedia` inside a real human DOM click gesture and
 * park the resulting `Promise<MediaStream>` in memory for the target mount.
 * Never persisted to URL or web storage; automatically stops tracks if unclaimed.
 */
export function startPendingAudioHandoff(
  key: string,
  language: ScreenAudioLanguage = "",
): boolean {
  if (!key) return false;
  if (typeof navigator === "undefined" || typeof navigator.mediaDevices?.getUserMedia !== "function") {
    return false;
  }
  const existing = pendingHandoffs.get(key);
  if (existing) {
    disposeEntry(key, existing);
  }
  let streamPromise: Promise<MediaStream>;
  try {
    streamPromise = navigator.mediaDevices.getUserMedia({
      audio: {
        echoCancellation: true,
        noiseSuppression: true,
        autoGainControl: true,
        channelCount: 1,
      },
    });
  } catch (err) {
    streamPromise = Promise.reject(err);
  }
  // Attach a no-op rejection handler so fast errors before claim never trigger unhandledrejection.
  streamPromise.catch(() => undefined);

  const entry: StoredHandoff = {
    streamPromise,
    language,
    claimed: false,
    cancelled: false,
    timer: setTimeout(() => disposeEntry(key, entry), HANDOFF_TTL_MS),
  };
  pendingHandoffs.set(key, entry);
  return true;
}

/** Claim and transfer ownership of a pending host microphone handoff once. */
export function claimPendingAudioHandoff(key: string): PendingAudioHandoff | null {
  const entry = pendingHandoffs.get(key);
  if (!entry || entry.claimed || entry.cancelled) return null;
  entry.claimed = true;
  clearTimeout(entry.timer);
  pendingHandoffs.delete(key);
  return { streamPromise: entry.streamPromise, language: entry.language };
}

/** Abort any unclaimed pending handoff for `key` and release its microphone tracks. */
export function cancelPendingAudioHandoff(key: string): void {
  if (!key) return;
  const entry = pendingHandoffs.get(key);
  if (entry) disposeEntry(key, entry);
}

/** Test-only cleanup helper to clear all pending handoffs and stop any tracks. */
export function resetPendingAudioHandoffs(): void {
  for (const [key, entry] of Array.from(pendingHandoffs.entries())) {
    disposeEntry(key, entry);
  }
}
