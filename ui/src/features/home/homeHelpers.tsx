import { useEffect, useState, type ReactNode } from "react";
import { useTranslate } from "../../lib/locale";
import type { MasterAppOrigin } from "../../lib/types";
import { useAssistantActor } from "../assistant/AssistantIdentity";
import { displayName } from "../assistant/identity";
import { formatElapsed } from "./turnText";
import type { ThreadItem } from "./thread";

export const EXAMPLES = [
  "Plan a small feature for one of my projects and show me the tickets before anyone starts.",
  "What is every agent working on right now, and is anything stuck?",
  "Summarise what changed on the tracker since yesterday.",
];

export const DAY0_EXAMPLES = [
  "Paste a customer WhatsApp inquiry and draft a polished bilingual reply.",
  "Extract vendor, date, and HKD totals from a receipt or invoice I upload.",
  "Draft a Hong Kong client quotation outline and turn the follow-ups into tracked tickets.",
  "Recommend my first AI specialist and built-in workspace app — no external account setup needed.",
];

/**
 * The in-flight turn line (CAD-551): the pulse and elapsed clock while a
 * turn works, the live step cross-fading as it moves, queued/compacting
 * badges, and Stop → `/stop`. `queued`/`submitting` give the operator
 * the honest "behind a turn"/"still sending" states instead of silence.
 */
export function appOriginHref(
  origin: MasterAppOrigin | null,
  resolveAppPath: (installId: string) => string | null,
): string | null {
  if (!origin || typeof origin !== "object") return null;
  const { install_id, context_id, conversation_id } = origin;
  // Strict, fail-closed ids: malformed or foreign shapes give no link. An
  // empty context is a real destination (a no-context app conversation),
  // so it only omits the `ctx` selector.
  const strict = (id: unknown): id is string => typeof id === "string" && id.length > 0 && id.trim() === id;
  if (!strict(install_id) || !strict(conversation_id)) return null;
  if (context_id !== "" && !strict(context_id)) return null;
  // CAD-1438: the canonical `/apps/<key>` route, resolved against the
  // authorized install list. An ambiguous, removed or unknown install has
  // no link — never another key's route. `install` pins the immutable id
  // so a reinstalled/renamed app at the same key can never open this
  // context and conversation under the replacement.
  const appPath = resolveAppPath(install_id);
  if (appPath === null) return null;
  const ctx = context_id === "" ? "" : `ctx=${encodeURIComponent(context_id)}&`;
  return `${appPath}?install=${encodeURIComponent(install_id)}&${ctx}conversation=${encodeURIComponent(conversation_id)}`;
}

/** CAD-1462: the subtle live state on the running turn's own name row
 *  (the approved mock's `.who .live`): pulse dot, "Working" and the
 *  elapsed clock right-aligned beside the row's real name and
 *  timestamp. The row itself supplies who/when; Stop and the truthful
 *  queued/submitting/compacting information stay in the dock's status
 *  line, outside the message rows. */
export function AssistantActivity({ since }: { since: number | null }) {
  const t = useTranslate();
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  const elapsed = since !== null && Number.isFinite(since) ? formatElapsed(Math.max(0, Math.floor(now / 1000 - since)), t) : null;
  return (
    <span className="flex gap-1.5 items-center" data-assistant-activity>
      <span className="workdot live" aria-hidden />
      <span>{t("Working")}</span>
      {/* The 1s-ticking counter is decorative — the dock `.workrow`
         role=status already announces the truthful state, so this
         stays silent (CAD-1419: no elapsed-second SR chatter). */}
      {elapsed !== null && <span className="text-ink-500" aria-hidden>{elapsed}</span>}
    </span>
  );
}

/** A timestamped Assistant name row — the mock's `.who` — for in-flight
 *  content that has no bubble of its own (tool steps, commentary), so
 *  the running turn still shows its name, timestamp and live state on
 *  one header. `at` is the anchored entry's own timestamp. */
export function AssistantNameRow({ at, live }: { at?: string; live: ReactNode }) {
  const t = useTranslate();
  const actor = useAssistantActor();
  return (
    <div className="flex gap-2 items-center text-micro text-ink-400" data-kind="assistant-name">
      <span className="text-ink-100 font-medium">{displayName(actor.read, actor.scope, t)}</span>
      {at ? <span>{at}</span> : null}
      {/* The same `.chat-live` wrapper Bubble uses: right-aligned accent. */}
      <span className="chat-live num">{live}</span>
    </div>
  );
}

/** The item the running turn's name-row activity belongs to: the last
 *  thread item holding a stored entry stamped with the turn's own
 *  `message` id. Stored entries are per-turn, so commentary, tool
 *  groups and the answering row of THIS turn carry it; a newer queued
 *  or failed pending message — or another conversation's turn —
 *  carries a different id and can never steal the indicator. A pending
 *  row holds no stored entry yet, so it never matches; an unidentified
 *  turn anchors nothing here rather than guessing a row. */
export function activityAnchor(items: ThreadItem[], message: string | undefined | null): string | null {
  if (typeof message !== "string" || message === "") return null;
  let found: string | null = null;
  let answerKey: string | null = null;
  let cardKey: string | null = null;
  for (const item of items) {
    // An artifact card sits after the run that put it (or between two runs'
    // cards): the header never rides on one while the run itself is there.
    if (item.type === "artifact" || item.type === "image" || item.type === "video") {
      if (item.entry.message === message) cardKey = item.key;
      continue;
    }
    const entries =
      item.type === "tools"
        ? item.entries
        : item.type === "pending"
          ? []
          : [item.entry];
    if (entries.some((e) => e.message === message)) {
      found = item.key;
      if (item.type === "answer") answerKey = item.key;
    }
  }
  // An answer bubble carries the indicator on its own timestamped name
  // row — prefer it over in-progress steps/commentary of the same turn.
  return answerKey ?? found ?? cardKey;
}
