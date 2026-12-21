import {
  EMPTY_THREAD,
  lastSeq,
  mergePage,
  pageConversation,
  resumeSeq,
  type ThreadState,
} from "./threadState";

/** A fresh client message id. */
export function newMessageId(rand: () => number = Math.random, now: () => number = Date.now): string {
  return `ui-${now().toString(36)}-${Math.floor(rand() * 36 ** 6).toString(36)}`;
}

/** One page of `GET /api/threads/<alias>`. */
export interface ThreadPageLike {
  thread?: unknown;
  entries?: unknown[];
  /** Backward reads only (CAD-328): older entries remain. Absent on a
   *  daemon that predates `tail`/`before` — it answered a forward page. */
  more_before?: boolean;
  /** CAD-1700: the complete thread's newest visible assistant reply seq
   *  (0 when none), independent of the page cursor. Absent on a daemon
   *  that predates it. */
  reply_seq?: number;
  /** CAD-1853: the last `seq` this page scanned, past every row the
   *  projection filtered out. Absent on a daemon that predates it. */
  cursor?: number;
  /** CAD-1853: backward reads only — the LOWEST `seq` this page scanned, the
   *  `before` continuation past every row the projection filtered out. */
  scanned_before?: number;
  /** CAD-1853: forward reads only — the scan filled the page, so raw rows may
   *  remain beyond it. `false` is exhaustion; absent on a daemon that
   *  predates it. */
  more_after?: boolean;
  cloud_withheld?: string;
}

/** How the store reads pages: forward after a seq, the newest page, or
 *  the page below a seq. */
export interface PageReader {
  after: (after: number, limit: number) => Promise<ThreadPageLike>;
  tail: (limit: number) => Promise<ThreadPageLike>;
  before: (before: number, limit: number) => Promise<ThreadPageLike>;
}

/** Entries fetched per page — the newest page on open, each "earlier". */
export const PAGE = 200;
/** Forward catch-up pages before giving up and reopening on the tail. */
const CATCH_UP_PAGES = 2;

function notFound(e: unknown): boolean {
  return (e as { status?: number }).status === 404;
}

/**
 * Load the thread for display (CAD-328). With nothing held, read the
 * NEWEST page (`tail`) — never the whole history from the start; the
 * stream then resumes after its last seq. With entries held (a
 * refetch), catch up forward a couple of pages; a longer gap reopens on
 * the tail. Pending messages survive either way. A daemon that ignores
 * `tail` answers a forward page (no `more_before`): that page is kept
 * and `moreBefore` stays unknown. A 404 (no such agent) is the "master
 * not started" state, not a failure.
 */
export async function loadThread(
  read: PageReader,
  current: ThreadState | null,
  limit = PAGE,
): Promise<ThreadState> {
  const held = current ?? EMPTY_THREAD;
  let state = held;
  try {
    const resume = held.cloudRefreshNeeded ? null : resumeSeq(held);
    if (resume !== null) {
      let after: number = resume;
      for (let i = 0; i < CATCH_UP_PAGES; i++) {
        const page = await read.after(after, limit);
        // A cursor only belongs to its original conversation. A default Home
        // switch can return an empty catch-up even when the new tail is full.
        if (pageConversation(page) !== state.conversation) break;
        const visible = (page.entries ?? []).length;
        state = mergePage(state, page);
        if (state.cloudRefreshNeeded) break;
        // CAD-1853: resume past every row the daemon scanned, not just the
        // ones it kept. A page of another source's cloud entries is filtered
        // out of the projection, shows nothing, and still carries the cursor
        // beyond them; ignoring it would read the same hidden page forever.
        const next: number =
          typeof page.cursor === "number" &&
          Number.isSafeInteger(page.cursor) &&
          page.cursor > after
            ? page.cursor
            : (lastSeq(state) ?? after);
        if (next > after) state = { ...state, cursor: next };
        // Exhaustion is a property of the RAW scan, not of the kept rows: a
        // projection can hide every row of a FULL page, so a small visible
        // count no longer proves the thread's end. Prefer the daemon's own
        // raw-page answer; a daemon that predates it keeps the visible-count
        // rule.
        const exhausted =
          typeof page.more_after === "boolean"
            ? !page.more_after
            : visible > 0 && visible < limit;
        if (exhausted) return state;
        if (next <= after) return state;
        after = next;
      }
      // Too far behind to replay: reopen on the newest page.
    }
    const page = await read.tail(limit);
    const conversation = pageConversation(page);
    const switched = conversation !== held.conversation && (held.conversation !== undefined || held.entries.length > 0);
    // A null tail cannot tell whether Home switched or its first send failed.
    // Reset the transcript, but leave retry envelopes bound to their original
    // destination. Home only presents them when that destination is known.
    const base = switched
      ? { ...EMPTY_THREAD, pending: conversation === undefined
        ? held.pending
        : held.pending.filter((p) => p.conversation === conversation) }
      : state.cloudRefreshNeeded || state.cloudWithheld != null
        ? state
        : { ...EMPTY_THREAD, pending: held.pending, replySeq: state.replySeq };
    const fresh = mergePage(base, page);
    const scanned = Math.max(
      typeof page.cursor === "number" && Number.isSafeInteger(page.cursor)
        ? page.cursor
        : 0,
      resumeSeq(fresh) ?? 0,
    );
    // The tail is a BACKWARD read too. Its lowest scanned seq is where
    // "earlier" continues, even when the projection kept none of the page —
    // without it a fully filtered tail leaves older history unreachable,
    // because there is no held entry to page below.
    const older =
      typeof page.scanned_before === "number" &&
      Number.isSafeInteger(page.scanned_before) &&
      page.scanned_before > 0
        ? page.scanned_before
        : null;
    return {
      ...fresh,
      cloudRefreshNeeded: false,
      ...(scanned > 0 ? { cursor: scanned } : {}),
      ...(older !== null ? { older } : {}),
      moreBefore: typeof page.more_before === "boolean" ? page.more_before : null,
    };
  } catch (e) {
    if (notFound(e)) return { ...held, exists: false, missing: true };
    throw e;
  }
}

/** The page older than what `state` holds, or null when none is left. */
export function fetchEarlier(
  read: PageReader,
  state: ThreadState,
  limit = PAGE,
): Promise<ThreadPageLike> | null {
  // Continue below the last BACKWARD SCAN, not below the oldest held entry:
  // a projection can hide a whole page, so the oldest held seq does not move
  // and paging from it would re-read the same hidden page forever. The
  // daemon's `scanned_before` is that boundary; without it (an older daemon)
  // the first held entry is all we have.
  const first = state.entries[0]?.seq;
  const before =
    first === undefined
      ? state.older
      : state.older === undefined
        ? first
        : Math.min(first, state.older);
  if (before === undefined || before <= 1) return null;
  return read.before(before, limit);
}

/**
 * Fold an older page into the CURRENT state (stream frames may have
 * landed while it was in flight): merge by seq, and record whether
 * anything older remains.
 */
export function applyEarlier(state: ThreadState | null, page: ThreadPageLike): ThreadState {
  if (state && pageConversation(page) !== state.conversation) return state;
  const merged = mergePage(state, page);
  // The backward boundary only moves DOWN as pages fold in; keeping the
  // smallest boundary read so far is what makes repeated "earlier" presses
  // cross hidden pages instead of asking for the same one again.
  const scanned =
    typeof page.scanned_before === "number" &&
    Number.isSafeInteger(page.scanned_before) &&
    page.scanned_before > 0
      ? page.scanned_before
      : undefined;
  const older =
    scanned === undefined
      ? state?.older
      : state?.older === undefined
        ? scanned
        : Math.min(state.older, scanned);
  return {
    ...merged,
    moreBefore: page.more_before === true,
    ...(older !== undefined ? { older } : {}),
  };
}

/** Items rendered at most, until the operator asks for earlier ones. */
export const WINDOW = 300;

/**
 * The last `limit` items and how many are hidden above them — the
 * thread view renders a bounded window however long the thread grows
 * (a live stream keeps appending).
 */
export function visibleWindow<T>(items: T[], limit = WINDOW): { shown: T[]; hidden: number } {
  const hidden = Math.max(0, items.length - limit);
  return { shown: hidden ? items.slice(hidden) : items, hidden };
}
