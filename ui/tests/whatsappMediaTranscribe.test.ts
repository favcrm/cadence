import { encodeWav16kMonoPcm16 } from "../src/features/workspace-apps/screen/audioNormalize";
import { ScreenChannel, type MountReceipt, type ScreenActions } from "../src/features/workspace-apps/screen/screenLifecycle";
import {
  parseChild,
  SCREEN_RECORDS_V1,
  SCREEN_V2,
  SCREEN_WHATSAPP_TRANSCRIBE_V1,
  type ScreenPush,
} from "../src/features/workspace-apps/screen/screenProtocol";
import {
  transcribeWhatsAppMedia,
  type WhatsAppMediaTranscribeResult,
} from "../src/features/workspace-apps/screen/whatsappMediaTranscribe";

declare const process: { exit(code: number): never };

function check(condition: unknown, label: string): asserts condition {
  if (!condition) throw new Error(`whatsappMediaTranscribe test failed: ${label}`);
}

function makeWavBytes(seconds: number): Uint8Array {
  const sampleRate = 16_000;
  const frames = Math.floor(seconds * sampleRate);
  const samples = new Float32Array(frames);
  for (let i = 0; i < frames; i++) {
    samples[i] = Math.sin((2 * Math.PI * 440 * i) / sampleRate) * 0.25;
  }
  return encodeWav16kMonoPcm16(samples);
}

function makeBuffer(bytes: Uint8Array): ArrayBuffer {
  const out = new Uint8Array(bytes.byteLength);
  out.set(bytes);
  return out.buffer;
}

void (async () => {
  // 1. Protocol parsing for SCREEN_WHATSAPP_TRANSCRIBE_V1 and whatsapp-media-transcribe
  const readyParsed = parseChild({
    v: 1,
    op: "ready",
    accepts: [SCREEN_V2, SCREEN_RECORDS_V1, SCREEN_WHATSAPP_TRANSCRIBE_V1],
  });
  check(
    readyParsed?.op === "ready" &&
      (readyParsed.accepts as readonly string[] | undefined)?.includes(SCREEN_WHATSAPP_TRANSCRIBE_V1),
    "ready accepts screen-whatsapp-transcribe.v1",
  );

  const validReq = parseChild({
    v: 2,
    op: "whatsapp-media-transcribe",
    id: "wt-1",
    conversation_id: "14155550100@s.whatsapp.net",
    message_id: "wamid-123",
    provider: "official",
    language: "zh",
  });
  check(
    validReq?.op === "whatsapp-media-transcribe" &&
      validReq.provider === "official" &&
      validReq.language === "zh",
    "parses valid whatsapp-media-transcribe request",
  );

  check(
    parseChild({
      v: 2,
      op: "whatsapp-media-transcribe",
      id: "wt-2",
      conversation_id: "c1",
      message_id: "m1",
      extra: true,
    }) === null,
    "rejects unknown fields on whatsapp-media-transcribe",
  );
  check(
    parseChild({
      v: 2,
      op: "whatsapp-media-transcribe",
      id: "wt-3",
      conversation_id: "c1",
      message_id: "m1",
      language: "yue-HK",
    }) === null,
    "rejects unsupported language tag on whatsapp-media-transcribe",
  );

  // 2. Helper: quote refusal stops before download
  let downloadCalled = 0;
  const quoteDenied = await transcribeWhatsAppMedia({
    conversationId: "conv-1",
    messageId: "msg-1",
    provider: "official",
    actionToken: "tok-1",
    signal: new AbortController().signal,
    getLocale: () => "en",
    downloadMedia: async () => {
      downloadCalled += 1;
      return { ok: false, refusal: { code: "failed", text: "should not run" } };
    },
    postJson: async (path) => {
      check(path === "/api/app-screen-audio/quote", "calls quote first");
      return { ok: false, status: 403, body: { code: "owner_required" } };
    },
  });
  check(
    !quoteDenied.ok && quoteDenied.refusal.code === "owner_required" && downloadCalled === 0,
    "quote refusal aborts before downloading media",
  );

  // 3. Helper: non-audio attachment refused cleanly
  const nonAudio = await transcribeWhatsAppMedia({
    conversationId: "conv-1",
    messageId: "msg-2",
    provider: "linked",
    actionToken: "tok-1",
    signal: new AbortController().signal,
    getLocale: () => "en",
    downloadMedia: async () => ({
      ok: true,
      bytes: new TextEncoder().encode("%PDF-1.7\n").buffer,
      mimeType: "application/pdf",
      fileName: "doc.pdf",
      sha256: "a".repeat(64),
    }),
    postJson: async () => ({
      ok: true,
      status: 200,
      body: { available: true, max_duration_seconds: 60, unavailable_reason: null },
    }),
  });
  check(
    !nonAudio.ok && nonAudio.refusal.code === "unsupported_audio_format",
    "rejects non-audio media payload",
  );

  // 4. Helper: multi-chunk WAV + zh-TW -> output_script: zh-Hant-HK + deterministic request_id
  const longWav = makeBuffer(makeWavBytes(50)); // 50s -> 2 chunks (45s + 5s)
  const transcribeBodies: Array<Record<string, unknown>> = [];
  const multiOk = await transcribeWhatsAppMedia({
    conversationId: "conv-1",
    messageId: "msg-3",
    provider: "official",
    language: "zh",
    actionToken: "tok-1",
    signal: new AbortController().signal,
    getLocale: () => "zh-TW",
    downloadMedia: async () => ({
      ok: true,
      bytes: longWav,
      mimeType: "audio/wav",
      fileName: "ptt.wav",
      sha256: "b".repeat(64),
    }),
    postJson: async (path, body) => {
      if (path === "/api/app-screen-audio/quote") {
        return {
          ok: true,
          status: 200,
          body: { available: true, max_duration_seconds: 60, unavailable_reason: null },
        };
      }
      transcribeBodies.push(body);
      const idx = transcribeBodies.length;
      return {
        ok: true,
        status: 200,
        body: { text: idx === 1 ? "第一段" : "第二段", duration_ms: 45_000, repeated: false },
      };
    },
  });
  check(
    multiOk.ok &&
      multiOk.text === "第一段\n第二段" &&
      multiOk.durationSeconds === 50 &&
      multiOk.sha256 === "b".repeat(64),
    "joins multi-chunk transcripts cleanly",
  );
  check(transcribeBodies.length === 2, "dispatches two chunks for 50s WAV");
  check(
    transcribeBodies[0]?.output_script === "zh-Hant-HK" &&
      transcribeBodies[0]?.language === "zh" &&
      transcribeBodies[0]?.request_id === `wa-stt.official.${"b".repeat(32)}.0.zh.hk` &&
      transcribeBodies[1]?.request_id === `wa-stt.official.${"b".repeat(32)}.1.zh.hk`,
    "passes output_script zh-Hant-HK and deterministic request_id per chunk",
  );

  // 5. ScreenChannel lifecycle: capability gate, concurrency cap (max 2), and abort on close
  const nonce = "c".repeat(64);
  const digest = "a".repeat(64);
  const receipt: MountReceipt = {
    mount: `/api/app-screen/${"d".repeat(64)}`,
    bridge_nonce: nonce,
    generation: 1,
    tag: "waba",
    host_contract: SCREEN_RECORDS_V1,
    operations: ["whatsapp.messages"],
    action_token: "act-1",
    install_id: "inst-1",
    context_id: "ctx-1",
    digest,
    display_scope_key: "e".repeat(64),
    display_session_key: "f".repeat(64),
    remote_images: [],
  };
  const projection: ScreenPush = {
    v: 2,
    op: "screen",
    install_id: "inst-1",
    digest,
    tag: "waba",
    context_id: "ctx-1",
    installation: {
      install_id: "inst-1",
      name: "waba",
      title: "WhatsApp Business",
      version: "0.5.17",
      digest,
      summary: "WABA",
    },
    contexts: [{ id: "ctx-1", label: "ctx" }],
    runs: [],
    outbox: [],
    now: 1700000000,
    publish_intents: { status: "ok", withheld: 0, rows: [] },
    actions: ["whatsapp.messages"],
  };

  // Unnegotiated child closes on whatsapp-media-transcribe
  {
    let failed = 0;
    let onFailed!: () => void;
    const failedPromise = new Promise<void>((resolve) => {
      onFailed = resolve;
    });
    const actions: ScreenActions = {
      call: async () => ({ ok: true, data: null }),
      planner: async () => ({ code: "forbidden", text: "no" }),
      onSlot: () => {},
      onLink: () => {},
      onWhatsAppMediaDownload: async () => ({
        ok: false,
        refusal: { code: "unavailable", text: "no" },
      }),
      onWhatsAppMediaTranscribe: async () => ({
        ok: true,
        text: "hello",
        durationSeconds: 1,
        sha256: "e".repeat(64),
      }),
    };
    const source = {} as Window;
    const ch = new ScreenChannel(
      source,
      receipt,
      projection,
      () => {},
      () => {
        failed += 1;
        onFailed();
      },
      () => {},
      undefined,
      actions,
    );
    const pair = new MessageChannel();
    pair.port2.start();
    ch.receive({
      source,
      origin: "null",
      data: { v: 1, op: "init", tag: "waba", bridge_nonce: nonce, generation: 1 },
      ports: [pair.port1],
    });
    pair.port2.postMessage({ v: 1, op: "ready", accepts: [SCREEN_V2, SCREEN_RECORDS_V1] });
    pair.port2.postMessage({
      v: 2,
      op: "whatsapp-media-transcribe",
      id: "t-unopt",
      conversation_id: "c1",
      message_id: "m1",
    });
    await failedPromise;
    check(failed === 1, "closes frame if whatsapp-media-transcribe sent without opt-in");
    ch.close();
    pair.port2.close();
  }

  // Negotiated child: concurrency cap of 2 and close aborts in-flight
  {
    let failed = 0;
    const resolvers: Array<(v: WhatsAppMediaTranscribeResult) => void> = [];
    const signals: AbortSignal[] = [];
    const actions: ScreenActions = {
      call: async () => ({ ok: true, data: null }),
      planner: async () => ({ code: "forbidden", text: "no" }),
      onSlot: () => {},
      onLink: () => {},
      onWhatsAppMediaDownload: async () => ({
        ok: false,
        refusal: { code: "unavailable", text: "no" },
      }),
      onWhatsAppMediaTranscribe: ({ signal }) => {
        signals.push(signal);
        return new Promise((resolve) => {
          resolvers.push(resolve);
        });
      },
    };
    const source = {} as Window;
    const ch = new ScreenChannel(source, receipt, projection, () => {}, () => { failed += 1; }, () => {}, undefined, actions);
    const pair = new MessageChannel();
    const replies: Array<Record<string, unknown>> = [];
    const waiters: Array<{
      match: (msg: Record<string, unknown>) => boolean;
      resolve: (msg: Record<string, unknown>) => void;
    }> = [];
    const waitForReply = (
      match: (msg: Record<string, unknown>) => boolean,
    ): Promise<Record<string, unknown>> => {
      const existing = replies.find(match);
      if (existing) return Promise.resolve(existing);
      return new Promise((resolve) => {
        waiters.push({ match, resolve });
      });
    };
    pair.port2.onmessage = (event) => {
      const msg = event.data as Record<string, unknown>;
      replies.push(msg);
      for (let i = waiters.length - 1; i >= 0; i -= 1) {
        const waiter = waiters[i]!;
        if (waiter.match(msg)) {
          waiters.splice(i, 1);
          waiter.resolve(msg);
        }
      }
    };
    pair.port2.start();
    ch.receive({
      source,
      origin: "null",
      data: { v: 1, op: "init", tag: "waba", bridge_nonce: nonce, generation: 1 },
      ports: [pair.port1],
    });
    pair.port2.postMessage({
      v: 1,
      op: "ready",
      accepts: [SCREEN_V2, SCREEN_RECORDS_V1, SCREEN_WHATSAPP_TRANSCRIBE_V1],
    });
    pair.port2.postMessage({
      v: 2,
      op: "whatsapp-media-transcribe",
      id: "t-1",
      conversation_id: "c1",
      message_id: "m1",
      provider: "official",
    });
    pair.port2.postMessage({
      v: 2,
      op: "whatsapp-media-transcribe",
      id: "t-2",
      conversation_id: "c1",
      message_id: "m2",
    });
    pair.port2.postMessage({
      v: 2,
      op: "whatsapp-media-transcribe",
      id: "t-3",
      conversation_id: "c1",
      message_id: "m3",
    });
    const busyReply = await waitForReply(
      (r) => r.op === "whatsapp-media-transcribe-reply" && r.id === "t-3",
    );
    check(failed === 0, "negotiated child does not fail");
    check(resolvers.length === 2, "at most 2 concurrent transcriptions");
    check(
      busyReply?.ok === false && (busyReply.refusal as { code: string })?.code === "busy",
      "3rd concurrent transcription returns busy refusal",
    );
    resolvers[0]?.({ ok: true, text: "Hi there", durationSeconds: 2, sha256: "f".repeat(64) });
    const okReply = await waitForReply(
      (r) => r.op === "whatsapp-media-transcribe-reply" && r.id === "t-1",
    );
    check(
      okReply?.ok === true && okReply.text === "Hi there" && okReply.duration_seconds === 2,
      "forwards successful transcription reply",
    );
    ch.close();
    check(signals[1]?.aborted === true, "close aborts still-in-flight transcription");
    pair.port2.close();
  }
})().catch((error) => {
  console.error(error);
  process.exit(1);
});
