import type { ReactNode } from "react";
import type { ThreadRef } from "../../../lib/types";
import type { Density } from "../../home/ThreadView";
import type { PendingAttachment, ThreadItem } from "../../home/thread";
import type { Viewer } from "../../projects/work";
import type { ConversationContextProof, ConversationLinkRequest } from "../conversationClient";
import type { AppChat } from "./contract";
import type { FileUploadProjection } from "./descriptorClient";
import type { ChatBinding, MediaComposerTarget } from "./types";

export type ConversationMode =
  | { kind: "home" }
  | {
      kind: "app";
      /** All four come from the route and the shell's own state, never from
       *  a message, a descriptor or a stored draft. */
      installId: string;
      contextId: string;
      screen: string | null;
      recordOpen: boolean;
      /** The route context's display name, shown only when the descriptor asks. */
      contextName: string | null;
      /** The scope line's text: the real context, else the installed app's name. */
      scopeLabel: string;
      /** The validated descriptor for this install, or null (plain chat). */
      descriptor: AppChat | null;
      /** A one-shot host URL selector; native list membership proves it. */
      conversationRequest: ConversationLinkRequest | null;
      /** The current host context receipt, compared with a URL scope selector. */
      contextProof?: ConversationContextProof;
      /** The verified installation's canonical `/apps/<key>` path — shareable
       *  links emit it. Null (ambiguous/unresolved) means no link renders. */
      appPath?: string | null;
      /** The installed screen's tag: an assistant resource link can open it in the canvas. */
      screenTag?: string | null;
      /** The installed app's display name: a canvas tab names the app from it when the install cannot be read. */
      appLabel?: string | null;
      /** Separate live native capability projection, not app-chat schema data. */
      fileUpload: FileUploadProjection;
      fileUploadLoading: boolean;
    };

export type AppMode = Extract<ConversationMode, { kind: "app" }>;

export interface HomeListProps {
  mode: { kind: "home" };
  highlightSkillCommand?: boolean;
  /** Hosted operator Home can open the same staged request from its thread and rail. */
  homeToolApprovals?: boolean;
  items: ThreadItem[];
  /** The Home conversation this list shows; its live preview text (CAD-2228)
   *  is painted on the turn that is generating. */
  conversation?: string | null;
  readOnly: boolean;
  liveAfter: number;
  /** The running turn's message id, when a turn runs: a grouped turn uses it
   *  to show typing instead of a finished-looking answer. */
  running?: string | null;
  /** A turn is verified working but the host gave no id for it (hosted boards). */
  runningUnnamed?: boolean;
  /** Messages still queued behind the running turn: a run's send skips them. */
  queued?: string[];
  /** Whether the whole thread has no `turn_result`. Every host passes its
   *  full list, not the rendered window. */
  legacyTranscript: boolean;
  onOpenIssue: (id: string) => void;
  onRetry: (
    message: string,
    text: string,
    refs?: ThreadRef[],
    attachments?: PendingAttachment[],
  ) => void;
  onDiscard: (message: string) => void;
  onReusePrompt?: (text: string, refs?: ThreadRef[]) => void;
  onRerunPrompt?: (text: string, refs?: ThreadRef[]) => void;
  turnBusy?: boolean;
  /** Extra content under a row (Home's plan cards). */
  after?: (item: ThreadItem) => ReactNode;
  /** CAD-1462: the running turn's activity for this item — a `header`
   *  slot inside the item's own bubble name row, or a standalone
   *  `row` name row placed before/after the item (the mock's `.who` row
   *  for content that has no bubble of its own). */
  activity?: (item: ThreadItem) => ItemActivity | null;
}

/** Where an item's live activity lands. */
export type ItemActivity =
  | { kind: "header"; node: ReactNode }
  | {
      kind: "row";
      node: ReactNode;
      position: "before" | "after";
      /** The running turn has no stored row of its own, so this row rides an
       *  EARLIER item. Grouping that item's run would hide the row, so the
       *  run renders flat instead. */
      fallback?: true;
    };

export interface AppPaneProps {
  mode: AppMode;
  density: Density;
  viewer: Viewer;
  binding: ChatBinding;
  /** Refresh the live projection after the native endpoint refuses upload. */
  onFileUploadUnavailable: () => void;
  collapsed: boolean;
  /** A decision is waiting for this person; the shell can reveal the assistant. */
  onPendingDecision?: (pending: boolean) => void;
  onWaitingChange?: (waiting: boolean) => void;
  onCollapsed: (next: boolean) => void;
  /** The shell's own navigation for the `open-view` card action. */
  onOpenView: (view: string) => void;
  /** CAD-2512: moves the live app page to a section/record (a same-app view card). */
  onShowRoute?: (route: { section: string; view: "list" | "new"; record_id: string | null; segment_id: string | null }) => void;
  onMediaTarget?: (target: MediaComposerTarget) => () => void;
  /** Host-triggered one-shot prompt request (e.g., WABA CS Agent onboarding CTA). */
  promptRequest?: { id: number; installId: string; text: string } | null;
}
