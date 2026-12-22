import type { ReactNode } from "react";
import type { ThreadRef } from "../../../lib/types";
import type { TextAssistPurpose } from "../../../lib/textAssist";
import type { UiNotice } from "../../../lib/uiNotice";
import type { SlashCommand } from "../../home/master";
import type { PendingAttachment } from "../../home/thread";
import type { MentionCandidate } from "../../mentions/mentions";
import type { AttachDestination } from "./attach";
import type { ComposerAction } from "./ComposerControls";

export interface ComposerSend {
  body: string;
  refs: ThreadRef[];
  /** CAD-1168: daemon-minted ids of the retained uploads that are `ready`
   *  (plus local metadata so the pending bubble renders chips/previews). */
  attachments?: PendingAttachment[];
  /** One host-resolved library image pin. Not a file upload. */
  mediaRefs?: { asset_id: string; revision: number; sha256: string }[];
}

export interface ComposerMidRunControls {
  onSteerNow: (send: ComposerSend) => void | Promise<void>;
  onQueueNext: (send: ComposerSend) => void | Promise<void>;
  onSeparateTask: (send: ComposerSend) => void | Promise<void>;
  queuedCount?: number;
  onClearQueue?: () => void;
}

export interface ComposerProps {
  density: "compact" | "full";
  /** Why sending is blocked (read-only, absent master), or null. */
  block: string | null;
  /**
   * The draft/queue key — `home`, or `install|conversation`. The store
   * is module-scoped and keyed, so a remount restores this scope's text,
   * citation refs and files and never another's; an in-flight upload
   * survives the unmount. Required when the composer may unmount.
   */
  storeKey?: string;
  /** Replaces the draft; `n` is a reseed counter (a repeated seed still applies). */
  seed?: { text: string; n: number; refs?: ThreadRef[] };
  /**
   * Full density only: a complete `/verb [arg]` submits through here
   * (never to the thread). Compact panes with their own commands
   * (`/new`) pass it too; without it every submission is a send. `false`
   * means the words did not run and may be a message, so the box keeps them.
   */
  onCommand?: (name: string, arg: string) => boolean | void;
  /** The verbs the menu offers, when this board cannot run them all. */
  commands?: readonly SlashCommand[];
  /** A real send completed validation — deliver `body` (with `refs`).
   *  The returned promise settles when the destination's pending row
   *  owns the envelope; a rejected promise keeps the draft and files. */
  onSend: (send: ComposerSend) => void | Promise<void>;
  /** Any submission (send or command) — pin/follow hooks, before the send paints. */
  onSubmitted?: () => void;
  /** Focus the box after a send (the Home dock does). */
  refocusAfterSend?: boolean;
  /** Reveal an owning pane before an external request focuses this composer. */
  onReveal?: () => void;
  textareaId?: string;
  ariaLabel?: string;
  placeholder?: string;
  blockedPlaceholder?: string;
  /** True while startup state is still preparing (distinct from blocked/read-only). */
  preparing?: boolean;
  preparingPlaceholder?: string;
  /** Distinguishes genuine read-only sessions from unavailable/offline ones. */
  blockKind?: "readonly" | "unavailable";
  className?: string;
  /** Extra form attributes — Home's `data-composer` hook is one. */
  formProps?: Record<string, string | undefined>;
  /** The shared Attach picker/drop/chips. App mode enables it only from
   *  the live native projection; Home binds to its native Master thread. */
  attach?: boolean | {
    enabled: boolean;
    reason: string;
    destination?: AttachDestination;
  };
  /** A submission that is neither a send nor a known command surfaces
   *  this one-line notice (the unsupported-slash refusal and the
   *  unresolved-attachment hold). */
  onNotice?: (text: UiNotice) => void;
  /** The original submitted envelope is unresolved (a failed create kept
   *  it in the pane's outbox): an ordinary new submission is refused
   *  until the operator retries or discards it. Typing, refs and files
   *  stay editable — the box is never disabled and nothing is silently
   *  discarded. */
  originalUnresolved?: boolean;
  /** The operator asked to settle the unresolved original: the pane
   *  reveals its recovery control. */
  onResolveOriginal?: () => void;
  /** Compact only: host actions (CAD-1431) listed in a More actions menu. */
  actions?: ComposerAction[];
  prepareEdit?: {
    maxBytes: number;
    scope: string;
    sourceMediaTypes: string[];
    submit: (input: { asset_id: string; revision: number; sha256: string; instructions: string }, requestId: string) => Promise<void>;
  };
  /** CAD-1880: this pane's turn is stoppable. Stop takes the send slot while
   * a turn runs — the dock no longer carries a working row, so the action
   * that interrupts the turn sits where the next message would be sent.
   * Absent while the stream is down (last known state) and in read-only.
   */
  stop?: { onStop: () => void } | null;
  /** CAD-3112: when a run is active and user enters text, offer Steer now / Queue next / Separate task. */
  midRun?: ComposerMidRunControls | null;
  /** Optional Up-arrow handler when the composer is empty and no menu is open. */
  onArrowUpEmpty?: () => boolean;
  /** Optional `@mention` candidates shown when typing `@...`. */
  mentionCandidates?: MentionCandidate[];
  /** Allow leading `/note` without invoking the slash-command dispatcher. */
  allowNote?: boolean;
  /** Optional `/note` silent-post toggle (Channels). */
  showSilentToggle?: boolean;
  silent?: boolean;
  onSilentChange?: (next: boolean) => void;
  /** Permit sending an empty text body when at least one ready attachment is queued. */
  allowEmptyWithAttachments?: boolean;
  /** Optional model and reasoning-effort selector docked inside the footer. */
  modelControls?: ReactNode;
  /** Hosted assistant drafts can opt in; human-to-human threads do not. */
  textAssist?: boolean;
  /** Which assist contract this composer uses; Channels reaches its room route. */
  textAssistPurpose?: TextAssistPurpose;
  textAssistRoomId?: string;
}

export const PASTE_MIME_EXT: Record<string, string> = {
  "image/png": "png",
  "image/jpeg": "jpg",
  "image/webp": "webp",
  "image/gif": "gif",
  "application/pdf": "pdf",
};

export function normalizePastedFiles(raw: File[]): File[] {
  const stamp = new Date().toISOString().replace(/[:.]/g, "-");
  return raw.map((file, idx) => {
    const trimmed = file.name.trim();
    if (trimmed !== "" && /\.[a-z0-9]{1,10}$/i.test(trimmed)) return file;
    const ext = PASTE_MIME_EXT[file.type] ?? "png";
    const prefix = file.type.startsWith("image/") ? "screenshot" : "pasted-file";
    const suffix = raw.length > 1 ? `-${idx + 1}` : "";
    const name = `${prefix}-${stamp}${suffix}.${ext}`;
    return new File([file], name, { type: file.type || "image/png", lastModified: file.lastModified });
  });
}

/** CAD-2422: a message longer than this (UTF-8) is sent as a text attachment.
 *  Large enough for any ordinary message; small next to the 256 KiB model request. */
export const LONG_TEXT_BYTES = 32 * 1024;
