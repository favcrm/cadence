import {
  ORIGINAL_DOWNLOAD_VERB,
  parseChild,
  parseInit,
  SCREEN_RECORDS_V1,
  type AudioRequest,
  type AudioSessionRequest,
  type CallRequest,
  type ChildToHost,
  type ScreenDrawerVerb,
  type SlotRequest,
  type ToolRequest,
  type WhatsAppComposeProvider,
  type WhatsAppMediaRequest,
  type WhatsAppMediaTranscribeRequest,
  type WhatsAppReplyBounds,
} from "./screenProtocol";
import type { MountReceipt } from "./screenLifecycleTypes";

/**
 * The closed receive side every mounted frame shares (CAD-1006): source,
 * opaque-origin, single-init, tag/nonce/generation and the closed child
 * vocabulary are checked here and nowhere else. A subclass decides only
 * what a child's `ready` opts into and what is pushed after it. Teardown
 * precedes replacement.
 */
export abstract class FrameChannel {
  protected port: MessagePort | null = null;
  protected ready = false;
  protected closed = false;
  private initialized = false;
  private loads = 0;
  constructor(protected source: Window, protected receipt: MountReceipt,
    protected removeFrame: () => void, protected failed: () => void, private onReady: () => void) {}
  /** The child's one `ready`: record its opt-in, or refuse it (return false closes). */
  protected abstract accept(ready: Extract<ChildToHost, { op: "ready" }>): boolean;
  /** Send the negotiated shape (called once after `ready`). */
  protected abstract send(): void;
  /** A screen.v2 `asset` request (only after `ready`). A frame kind that has
   *  no image channel refuses it: the default closes the port. */
  protected asset(_ref: string): void { this.close(true); }
  /** screen.v2 `call` / `slot` / `tool` ops: a frame kind with no action
   *  host closes. */
  protected call(_request: CallRequest): void { this.close(true); }
  protected slot(_request: SlotRequest): void { this.close(true); }
  protected tool(_request: ToolRequest): void { this.close(true); }
  protected recordsRights(): readonly string[] | undefined { return undefined; }
  /** CAD-1777 — whether this frame may use the host's local drawer UI verbs,
   *  and which of them. Only the screen channel can ever say yes; a
   *  primary admits both, a drawer frame only `close`. */
  protected drawerCapable(): boolean | readonly ScreenDrawerVerb[] { return false; }
  protected textAssistCapable(): boolean { return false; }
  /** Opaque state is ignored unless this frame kind explicitly understands it. */
  protected state(_data: string): void {}
  /** screen.v2 unsaved-edit leave warning hint: a frame kind without it closes. */
  protected leave(_unsaved: boolean): void { this.close(true); }
  protected whatsappCompose(_conversationId: string | null, _provider?: WhatsAppComposeProvider): void { this.close(true); }
  protected whatsappReplyLayout(_nomination: number, _bounds: WhatsAppReplyBounds | null): void { this.close(true); }
  protected whatsappReplyInsetReady(_nomination: number, _seq: number, _px: number): void { this.close(true); }
  protected whatsappMedia(_request: WhatsAppMediaRequest): void { this.close(true); }
  protected whatsappMediaTranscribe(_request: WhatsAppMediaTranscribeRequest): void { this.close(true); }
  protected whatsappPdfPreview(_conversationId: string, _messageId: string, _provider?: WhatsAppComposeProvider): void { this.close(true); }
  protected whatsappThreadUnread(_conversationId: string, _provider: WhatsAppComposeProvider, _unread: boolean): void { this.close(true); }
  /** screen.v2 host-mediated audio capture/upload: a frame kind without it closes. */
  protected audio(_request: AudioRequest): void { this.close(true); }
  protected audioSession(_request: AudioSessionRequest): void { this.close(true); }
  receive(event: Pick<MessageEvent, "origin" | "source" | "data" | "ports">): void {
    if (this.closed || event.source !== this.source) return;
    if (event.origin !== "null") {
      event.ports.forEach(p => p.close()); this.close(true); return;
    }
    const init = parseInit(event.data);
    if (!init || init.tag !== this.receipt.tag || init.bridge_nonce !== this.receipt.bridge_nonce ||
        init.generation !== this.receipt.generation || event.ports.length !== 1 || this.initialized) {
      event.ports.forEach(p => p.close()); this.close(true); return;
    }
    this.initialized = true;
    this.port = event.ports[0];
    this.port.onmessage = event => {
      if (this.closed) return;
      const child = parseChild(event.data, this.recordsRights(), this.drawerCapable(), this.textAssistCapable());
      if (!child || child.op === "state" && !this.ready) {
        console.warn("screen frame closed: protocol violation (unparsable or early message)");
        this.close(true); return;
      }
      if (child.op === "ready") {
        if (this.ready || !this.accept(child)) { this.close(true); return; }
        this.ready = true;
        this.send();
        if (!this.closed) this.onReady();
      }
      if (child.op === "asset") {
        if (!this.ready) { this.close(true); return; }
        this.asset(child.ref);
      }
      if (child.op === "leave") {
        if (!this.ready) { this.close(true); return; }
        this.leave(child.unsaved);
      }
      if (child.op === "audio") {
        if (!this.ready) { this.close(true); return; }
        this.audio(child);
      }
      if (child.op === "audio-session") {
        if (!this.ready) { this.close(true); return; }
        this.audioSession(child);
      }
      if (child.op === "whatsapp-compose") {
        if (!this.ready) { this.close(true); return; }
        this.whatsappCompose(child.conversation_id, child.provider);
      }
      if (child.op === "whatsapp-reply-layout") {
        if (!this.ready) { this.close(true); return; }
        this.whatsappReplyLayout(child.nomination, child.bounds);
      }
      if (child.op === "whatsapp-reply-inset-ready") {
        if (!this.ready) { this.close(true); return; }
        this.whatsappReplyInsetReady(child.nomination, child.seq, child.px);
      }
      if (child.op === "whatsapp-media") {
        if (!this.ready) { this.close(true); return; }
        this.whatsappMedia(child);
      }
      if (child.op === "whatsapp-media-transcribe") {
        if (!this.ready) { this.close(true); return; }
        this.whatsappMediaTranscribe(child);
      }
      if (child.op === "whatsapp-pdf-preview") {
        if (!this.ready) { this.close(true); return; }
        this.whatsappPdfPreview(child.conversation_id, child.message_id, child.provider);
      }
      if (child.op === "whatsapp-thread-unread") {
        if (!this.ready) { this.close(true); return; }
        this.whatsappThreadUnread(child.conversation_id, child.provider, child.unread);
      }
      if (child.op === "call" || child.op === "slot" || child.op === "tool") {
        if (!this.ready) { this.close(true); return; }
        if (child.op === "call") this.call(child);
        else if (child.op === "slot") this.slot(child);
        else this.tool(child);
      }
      if (child.op === "state") this.state(child.data);
      // No local draft content is persisted.
    };
    this.port.onmessageerror = () => this.close(true);
    this.port.start();
  }
  load(): void { if (++this.loads > 1) this.close(true); }
  close(report = false): void {
    if (this.closed) return;
    this.closed = true;
    if (this.port) { this.port.onmessage = null; this.port.onmessageerror = null; this.port.close(); }
    this.port = null;
    this.removeFrame();
    if (report) this.failed();
  }
}

/** Each instance owns one frame generation. Teardown precedes replacement. */
/** Verbs whose planner runs against the consumed mount receipt: the original download and
 *  the social publish relays send the host-held action token, never a frame-supplied credential. */
export const RECEIPT_TOKEN_VERBS: readonly string[] = [ORIGINAL_DOWNLOAD_VERB, "publish.draft.confirm", "publish.draft.schedule"];

export function admitsWhatsAppComposer(receipt: MountReceipt): boolean {
  return receipt.tag === "waba" && receipt.host_contract === SCREEN_RECORDS_V1 && !!receipt.action_token &&
    ["whatsapp.conversations.show", "whatsapp.reply.prepare", "whatsapp.reply.send", "whatsapp.reply.status"].every(verb => receipt.operations?.includes(verb));
}

export function admitsWhatsAppMediaDownload(receipt: MountReceipt): boolean {
  return receipt.tag === "waba" && receipt.host_contract === SCREEN_RECORDS_V1 && !!receipt.action_token &&
    !!receipt.operations?.includes("whatsapp.messages");
}

const WHATSAPP_MEDIA_FALLBACK_FILENAMES: Readonly<Record<string, string>> = {
  "image/jpeg": "whatsapp-image.jpg",
  "image/png": "whatsapp-image.png",
  "image/webp": "whatsapp-image.webp",
  "video/mp4": "whatsapp-video.mp4",
  "video/webm": "whatsapp-video.webm",
  "video/3gpp": "whatsapp-video.3gp",
  "video/quicktime": "whatsapp-video.mov",
  "audio/mpeg": "whatsapp-audio.mp3",
  "audio/ogg": "whatsapp-audio.ogg",
  "audio/mp4": "whatsapp-audio.m4a",
  "audio/aac": "whatsapp-audio.aac",
  "audio/wav": "whatsapp-audio.wav",
  "audio/webm": "whatsapp-audio.webm",
  "application/pdf": "whatsapp-document.pdf",
  "text/plain": "whatsapp-document.txt",
  "text/csv": "whatsapp-document.csv",
  "application/vnd.openxmlformats-officedocument.wordprocessingml.document": "whatsapp-document.docx",
  "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet": "whatsapp-document.xlsx",
  "application/vnd.openxmlformats-officedocument.presentationml.presentation": "whatsapp-document.pptx",
};

export function fallbackWhatsAppMediaFileName(mimeType: string): string {
  return WHATSAPP_MEDIA_FALLBACK_FILENAMES[mimeType] ?? "whatsapp-media.bin";
}
