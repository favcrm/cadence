/**
 * CAD-1726: the adapter every conversation host (Home, the app pane) uses
 * to hand its thread to the canvas. It reads artifact cards and the running
 * turn out of the `ThreadItem`s the host already renders — nothing is ever
 * parsed from message text, tool output or URLs.
 */
import { useEffect, useRef } from "react";
import { HOME_VIEW_SCOPE, parseIssueRef, parseProjectRef, parseViewRef, parseWikiRef, recordCardView, viewCardAppView, viewHere, type ViewScope } from "../home/chatCards";
import { isArtifactPutCall, itemMessage, toolSteps, type ThreadItem } from "../home/thread";
import { normalizeIssueView, normalizeProjectView } from "./boardView";
import { normalizeWikiView } from "./wikiView";
import {
  ARTIFACT_KINDS,
  feedCanvas,
  type ArtifactKind,
  type ArtifactRef,
  type FeedCard,
  type FeedIssue,
  type FeedInput,
  type FeedProject,
  type FeedRecord,
  type FeedView,
  type FeedWiki,
  type Surface,
  type Working,
} from "./canvasStore";
import { noteChatActivity } from "./canvasChrome";

/** A stored artifact card's payload, validated; null when malformed. */
export function artifactRef(payload: Record<string, unknown> | null | undefined): ArtifactRef | null {
  if (!payload) return null;
  const { id, version, kind, title, bytes, digest } = payload;
  if (typeof id !== "string" || !/^art-[A-Za-z0-9]+$/.test(id)) return null;
  if (typeof version !== "number" || !Number.isInteger(version) || version < 1) return null;
  if (typeof kind !== "string" || !ARTIFACT_KINDS.includes(kind as ArtifactKind)) return null;
  return {
    id,
    version,
    kind: kind as ArtifactKind,
    title: typeof title === "string" && title.trim() ? title : "Untitled",
    bytes: typeof bytes === "number" && Number.isFinite(bytes) ? bytes : 0,
    digest: typeof digest === "string" && /^[0-9a-f]{64}$/.test(digest) ? digest : undefined,
  };
}

/** Artifact ids a tool call asks to add a version to: `artifact put … --id art-x`
 *  (the thread keeps only the first 160 characters of a command, so the
 *  master gives `--id` first). */
function putTargets(text: string): string[] {
  if (!isArtifactPutCall(text)) return [];
  const m = /--id[ =](art-[A-Za-z0-9]+)/.exec(text);
  return m ? [m[1]] : [];
}

export interface FeedParts {
  cards: FeedCard[];
  views: FeedView[];
  records: FeedRecord[];
  projects: FeedProject[];
  issues: FeedIssue[];
  wikis: FeedWiki[];
  working: Working | null;
  turn: string | null;
}

/**
 * `liveAfter`: entries at or below this seq are history (the host's mount
 * point); only later ones may open the drawer by themselves. `running`:
 * the message id of the turn the host says is running (null when none); the
 * strip and the chip follow that turn, not the newest operator message, which
 * may be a follow-up queued behind it.
 */
export function feedParts(items: ThreadItem[], liveAfter: number, running: string | null, viewScope: ViewScope = HOME_VIEW_SCOPE): FeedParts {
  const operatorTurns = new Set<string>();
  let turn: string | null = null;
  let lastOperator = -1;
  items.forEach((item, i) => {
    if (item.type === "operator" && item.entry.message) {
      operatorTurns.add(item.entry.message);
      turn = item.entry.message;
      lastOperator = i;
    }
  });
  const cards: FeedCard[] = [];
  const views: FeedView[] = [];
  const records: FeedRecord[] = [];
  const projects: FeedProject[] = [];
  const issues: FeedIssue[] = [];
  const wikis: FeedWiki[] = [];
  for (const item of items) {
    if (item.type === "record") {
      const ref = recordCardView(item.entry);
      const message = item.entry.message ?? null;
      if (ref) records.push({ key: `record:${item.key}`, ref, live: item.entry.seq > liveAfter, operatorTurn: message !== null && operatorTurns.has(message), turn: message });
      continue;
    }
    if (item.type === "view") {
      const model = parseViewRef(item.entry);
      const ref = model && viewCardAppView(model, viewScope);
      const message = item.entry.message ?? null;
      if (ref) views.push({ key: `view:${item.key}`, ref, ...(model?.placement ? { placement: model.placement } : {}), ...(model && viewHere(model, viewScope) ? { here: true as const } : {}), live: item.entry.seq > liveAfter, operatorTurn: message !== null && operatorTurns.has(message), turn: message });
      continue;
    }
    if (item.type === "project") {
      const model = parseProjectRef(item.entry);
      const ref = model ? normalizeProjectView(model) : null;
      const message = item.entry.message ?? null;
      if (ref) projects.push({ key: `project:${item.key}`, ref, live: item.entry.seq > liveAfter, operatorTurn: message !== null && operatorTurns.has(message), turn: message });
      continue;
    }
    if (item.type === "issue") {
      const model = parseIssueRef(item.entry);
      const ref = model ? normalizeIssueView(model) : null;
      const message = item.entry.message ?? null;
      if (ref) issues.push({ key: `issue:${item.key}`, ref, live: item.entry.seq > liveAfter, operatorTurn: message !== null && operatorTurns.has(message), turn: message });
      continue;
    }
    if (item.type === "wiki") {
      const model = parseWikiRef(item.entry);
      const ref = model ? normalizeWikiView(model) : null;
      const message = item.entry.message ?? null;
      if (ref) wikis.push({ key: `wiki:${item.key}`, ref, live: item.entry.seq > liveAfter, operatorTurn: message !== null && operatorTurns.has(message), turn: message });
      continue;
    }
    if (item.type !== "artifact") continue;
    const ref = artifactRef(item.entry.payload);
    if (!ref) continue;
    const message = item.entry.message ?? null;
    cards.push({
      key: `${ref.id}@${ref.version}`,
      ref,
      live: item.entry.seq > liveAfter,
      operatorTurn: message !== null && operatorTurns.has(message),
      turn: message,
    });
  }
  let working: Working | null = null;
  if (running !== null) {
    turn = running;
    const own = (m: string | null | undefined) => !m || m === running;
    const start = items.findIndex((i) => i.type === "operator" && i.entry.message === running);
    const tail = items.slice((start >= 0 ? start : lastOperator) + 1);
    const updating = new Set<string>();
    for (const item of tail) {
      if (item.type !== "tools") continue;
      for (const s of toolSteps(item.entries.filter((x) => own(x.message)))) {
        // Only a put still waiting for its result is "updating"; a landed one
        // reads "updated to vN" from the tab itself.
        if (!s.done) for (const id of putTargets(s.call.text)) updating.add(id);
      }
    }
    working = { turn, updating: [...updating] };
  }
  return { cards, views, records, projects, issues, wikis, working, turn };
}

/** The highest stored seq among the items — the mount watermark. */
export function topSeq(items: ThreadItem[]): number {
  let top = 0;
  for (const item of items) {
    if (item.type === "pending") continue;
    const entries = item.type === "tools" ? item.entries : [item.entry];
    for (const e of entries) top = Math.max(top, e.seq);
  }
  return top;
}

const NO_PENDING_DISMISSAL: readonly string[] = [];

function completedViewRequests(items: ThreadItem[], localRequests: ReadonlySet<string>, wikiEnabled = true): Set<string> {
  const completed = new Set<string>();
  // undefined: no stored send since the previous result; null: ambiguous or foreign.
  let request: string | null | undefined;
  let precedingView: string | null = null;
  for (const item of items) {
    if (item.type === "answer") {
      // A hosted result may be untagged. Infer only a successful reply
      // trailing its matching view, not a terminal error after a tool ran.
      const { message, payload } = item.entry;
      if (message) completed.add(message);
      else if (precedingView !== null && precedingView === request && payload?.status !== "failed" &&
               !(typeof payload?.error === "string" && payload.error.trim())) completed.add(precedingView);
      request = undefined;
    } else if (item.type === "operator") {
      const turn = item.entry.message ?? null;
      request = turn !== null && localRequests.has(turn) && (request === undefined || request === turn) ? turn : null;
    } else if (item.type === "system") {
      request = null;
    } else if (item.type === "tools") {
      if (item.entries.some((entry) => entry.message != null && entry.message !== request &&
          (request !== undefined || !completed.has(entry.message)))) request = null;
    } else if (item.type !== "pending") {
      const turn = item.entry.message;
      if (turn == null ? (item.type === "view" || item.type === "wiki") : turn !== request && (request !== undefined || !completed.has(turn))) request = null;
    }
    // The hosted projection can put reasoning and earlier text parts of
    // the same final message between its view and saved completion.
    if (item.type !== "thinking" && item.type !== "commentary") {
      const validWiki = wikiEnabled && item.type === "wiki" && parseWikiRef(item.entry) !== null;
      precedingView = item.type === "view" || validWiki ? item.entry.message ?? null : null;
    }
  }
  return completed;
}

/**
 * Feed the canvas from a host's thread. The first loaded page of a
 * conversation is history (its artifacts never open the drawer); anything
 * stored after it is live.
 */
export function useCanvasFeed(opts: {
  conversation: string | null;
  surface: Surface;
  composerKey: string | null;
  items: ThreadItem[];
  loaded: boolean;
  running: string | null;
  autoOpen?: FeedInput["autoOpen"];
  /** Only replies to sends from this mounted personal chat can auto-open. */
  localViewRequests?: ReadonlySet<string>;
  /** Fail-closed gate: personal/home hosts pass wikiEnabled=false when wiki is unavailable. */
  wikiEnabled?: boolean;
  /** Where a `view_ref` card opens its tab (the app pane's install and context); default: Home's. */
  viewScope?: ViewScope;
}): void {
  const { conversation, surface, composerKey, items, loaded, running, autoOpen, localViewRequests, wikiEnabled = true } = opts;
  const scopeInstall = opts.viewScope?.installId ?? null;
  const scopeContext = opts.viewScope?.contextId ?? HOME_VIEW_SCOPE.contextId;
  const showHere = opts.viewScope?.showHere;
  const mark = useRef<{ conversation: string | null; seq: number | null }>({ conversation: null, seq: null });
  // The newest stored seq this host has shown, so a later one can light the chat rail while the canvas is expanded.
  const seen = useRef<{ conversation: string | null; seq: number }>({ conversation: null, seq: 0 });
  useEffect(() => {
    if (!loaded || conversation === null) return;
    const top = topSeq(items);
    if (seen.current.conversation === conversation && top > seen.current.seq) noteChatActivity();
    seen.current = { conversation, seq: top };
  }, [conversation, items, loaded]);
  useEffect(() => {
    if (mark.current.conversation !== conversation) mark.current = { conversation, seq: null };
    if (conversation === null || (!loaded && !localViewRequests)) return;
    if (loaded && mark.current.seq === null) mark.current.seq = topSeq(items);
    const parts = feedParts(loaded ? items : [], mark.current.seq ?? 0, localViewRequests ? null : running, { installId: scopeInstall, contextId: scopeContext, showHere });
    if (!wikiEnabled) parts.wikis = [];
    let pendingDismissal: string[] | undefined;
    if (localViewRequests) {
      const answered = completedViewRequests(items, localViewRequests, wikiEnabled);
      // With no verified active ID, closing must suppress every unresolved
      // local send already present. Canceled sends may never have a result.
      parts.turn = running !== null && !answered.has(running) ? running : null;
      if (parts.turn === null) {
        for (const item of items) {
          if (item.type !== "operator" &&
              !(item.type === "pending" && (item.pending.state !== "failed" || item.pending.delivery === "unconfirmed"))) continue;
          const turn = itemMessage(item);
          if (turn !== null && localViewRequests.has(turn) && !answered.has(turn)) {
            (pendingDismissal ??= []).push(turn);
          }
        }
      }
      // Tail reloads can renumber local entries. Use the original send id
      // as both proof of liveness and the once-per-request identity.
      parts.views = parts.views.flatMap((view) => {
        const turn = view.turn;
        return turn !== null && localViewRequests.has(turn) && answered.has(turn)
          ? [{ ...view, key: `requested-view:${turn}`, live: true, operatorTurn: true }]
          : [];
      });
      parts.wikis = parts.wikis.flatMap((wikiItem) => {
        const turn = wikiItem.turn;
        return turn !== null && localViewRequests.has(turn) && answered.has(turn)
          ? [{ ...wikiItem, key: `requested-wiki:${turn}`, live: true, operatorTurn: true }]
          : [];
      });
    }
    feedCanvas({ conversation, surface, composerKey, autoOpen, showHere, ...parts,
      pendingDismissal: localViewRequests ? pendingDismissal ?? NO_PENDING_DISMISSAL : undefined,
    });
  }, [conversation, surface, composerKey, items, loaded, running, autoOpen, localViewRequests, wikiEnabled, scopeInstall, scopeContext, showHere]);
}
