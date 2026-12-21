import type { AppViewRef } from "./appView";
import type { RecordViewRef } from "./recordView";
import type { IncomingDelivery } from "./incomingDelivery";
import type { IssueViewRef, ProjectViewRef } from "./boardView";
import type { WikiViewRef } from "./wikiView";
import type { AgentSurfaceView } from "../home/surfaceCanvas";
import type { PaneLayout, Placement } from "./canvasLayout";

export type ArtifactKind = "md" | "pdf" | "html" | "image" | "csv" | "docx" | "xlsx" | "pptx";
/** A tab's kind includes views that are not versioned artifacts. */
export type TabKind = ArtifactKind | "app" | "record" | "workbook" | "project" | "issue" | "wiki" | "transcript" | "incoming_delivery" | "agent_surface";
export const ARTIFACT_KINDS: readonly ArtifactKind[] = ["md", "pdf", "html", "image", "csv", "docx", "xlsx", "pptx"];

export interface TranscriptViewRef {
  sessionId: string;
  title: string;
}

export const TRANSCRIPT_TAB_PREFIX = "transcript:";
export const transcriptViewId = (sessionId: string): string => `${TRANSCRIPT_TAB_PREFIX}${sessionId}`;

/** Link back to an owning ticket when an artifact was opened from an Issue Canvas. */
export interface SourceIssueLink {
  issue: string;
  project?: string | null;
  title?: string;
}
/** What a thread card carries — never the content. */
export interface ArtifactRef {
  id: string;
  version: number;
  kind: ArtifactKind;
  title: string;
  /** Absent when the opener does not know this version's size (CAD-2286: a
   *  document opened at an older version than the one its list row names). */
  bytes?: number;
  digest?: string;
  /** A generated image's shape (`16:9`), shown on its overlay; absent otherwise. */
  aspect?: string;
  /** Issue that surfaced this artifact, rendered as a back chip in CanvasDrawer. */
  sourceIssue?: SourceIssueLink;
}

/** What the board knows of one stored version (from its thread card). */
export interface VersionInfo {
  bytes?: number;
  digest?: string;
}

export interface CanvasTab {
  id: string;
  /** `app` is an app view (appView.ts): a reference, with none of the version fields in use. */
  kind: TabKind;
  /** Set exactly for an app view. */
  app?: AppViewRef;
  /** Set exactly for a record view. */
  record?: RecordViewRef;
  /** Set exactly for a project view. */
  project?: ProjectViewRef;
  /** Set exactly for an issue view. */
  issue?: IssueViewRef;
  /** Set exactly for a wiki view (CAD-3082). */
  wiki?: WikiViewRef;
  /** Set exactly for a live meeting transcript view (CAD-2924). */
  transcript?: TranscriptViewRef;
  incomingDelivery?: IncomingDelivery;
  /** A read-only snapshot mounted from the active private Home. */
  agentSurface?: { view: AgentSurfaceView; trigger: HTMLButtonElement };
  /** Set when opened from an issue reference row or tray reference. */
  sourceIssue?: SourceIssueLink;
  /** A retained chat attachment, not an artifact ID or URL. */
  workbook?: { id: string; conversation: string };
  title: string;
  /** Absent when the version that opened the tab had no known size. */
  bytes?: number;
  aspect?: string;
  /** The newest version the thread has announced. */
  latest: number;
  /** The version in view. */
  selected: number;
  /** Selected tracks `latest` until the operator picks an older one. */
  follow: boolean;
  /** Sizes and digests of the versions the thread has announced. */
  versions: Record<number, VersionInfo>;
  /** The turn that put the newest version, if known. */
  turn: string | null;
}

export type ArtifactTab = CanvasTab & { kind: ArtifactKind };
export const isArtifactTab = (tab: CanvasTab): tab is ArtifactTab =>
  tab.kind !== "app" &&
  tab.kind !== "record" &&
  tab.kind !== "workbook" &&
  tab.kind !== "project" &&
  tab.kind !== "issue" &&
  tab.kind !== "wiki" &&
  tab.kind !== "transcript" &&
  tab.kind !== "incoming_delivery" &&
  tab.kind !== "agent_surface";

/** The turn running in the thread, and what it is changing in the canvas. */
export interface Working {
  turn: string | null;
  /** Artifact ids this turn has asked to add a version to (`--id`). */
  updating: string[];
}

export type Surface = "home" | "app";

export interface PdfOverlayDoc {
  title: string;
  bytes: ArrayBuffer | null;
  mime: string;
  fileName?: string;
  loading?: boolean;
  error?: string | null;
}

export interface CanvasState {
  conversation: string | null;
  /** Which host feeds the canvas (decides how much room the chat keeps). */
  surface: Surface;
  /** The composer draft key of the conversation in view (Ask to change). */
  composerKey: string | null;
  open: boolean;
  tabs: CanvasTab[];
  active: string | null;
  working: Working | null;
  /** The single-view layout; old saved split layouts are not restored. */
  layout: PaneLayout;
  /** The most recently opened view. */
  lastOpened: string | null;
  /** CAD-2883: wide/full-canvas PDF overlay drawer stacked above the stage without unmounting tabs. */
  pdfOverlay: PdfOverlayDoc | null;
}

/** One card in the conversation, as the feed describes it. */
export interface FeedCard {
  /** Stable per entry: `${id}@${version}`. */
  key: string;
  ref: ArtifactRef;
  /** Arrived after the view mounted (not history). */
  live: boolean;
  /** The turn it belongs to started with an operator message. */
  operatorTurn: boolean;
  /** The turn (queued message id) the card belongs to. */
  turn: string | null;
}

/** A `view_ref` card in the conversation: a reference to an app screen. */
export interface FeedView {
  /** Stable per entry. */
  key: string;
  ref: AppViewRef;
  /** CAD-2635: where the card asks for the view; absent or unknown: today's behaviour. */
  placement?: Placement;
  /** The card is for the app page already on screen: it moves that page (`showHere`), never a canvas tab. */
  here?: true;
  live: boolean;
  operatorTurn: boolean;
  turn: string | null;
}

/** A `detail` record card in the conversation (CAD-2543). */
export interface FeedRecord {
  /** Stable per entry. */
  key: string;
  ref: RecordViewRef;
  live: boolean;
  operatorTurn: boolean;
  turn: string | null;
}

/** A `project_ref` card in the conversation (CAD-2913). */
export interface FeedProject {
  key: string;
  ref: ProjectViewRef;
  live: boolean;
  operatorTurn: boolean;
  turn: string | null;
}

/** An `issue_ref` card in the conversation (CAD-2913). */
export interface FeedIssue {
  key: string;
  ref: IssueViewRef;
  live: boolean;
  operatorTurn: boolean;
  turn: string | null;
}

/** A `wiki_ref` card in the conversation (CAD-3082). */
export interface FeedWiki {
  key: string;
  ref: WikiViewRef;
  live: boolean;
  operatorTurn: boolean;
  turn: string | null;
}

export interface FeedInput {
  conversation: string | null;
  surface: Surface;
  composerKey: string | null;
  cards: FeedCard[];
  /** `view_ref` cards (CAD-2475); absent: none. */
  views?: FeedView[];
  /** `detail` record cards (CAD-2543); absent: none. */
  records?: FeedRecord[];
  /** `project_ref` cards (CAD-2913); absent: none. */
  projects?: FeedProject[];
  /** `issue_ref` cards (CAD-2913); absent: none. */
  issues?: FeedIssue[];
  /** `wiki_ref` cards (CAD-3082); absent: none. */
  wikis?: FeedWiki[];
  /** Moves the live app page to a route (CAD-2512). */
  showHere?: (route: AppViewRef["route"]) => void;
  working: Working | null;
  /** The turn in flight, if any — a close is remembered against it. */
  turn: string | null;
  /** Personal chat's unresolved requests when no active turn is verified; present even if empty. */
  pendingDismissal?: readonly string[];
  /** Default true; false keeps every card manual; "views" opens requested app views and wiki views only. */
  autoOpen?: boolean | "views";
}

/** An artifact took the active tab: "user" for a card or tab click, "auto"
 *  for the feed's one auto-open per turn. The session tab (browserStore.ts) is
 *  not modelled here; it listens instead. */
export type FocusSource = "user" | "auto";
