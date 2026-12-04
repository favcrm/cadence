/**
 * CAD-1726: "Ask to change" as a reference chip.
 *
 * The composer cites it as a `ThreadRef {kind: "artifact", id}` — the chip.
 * `thread_send` stores refs on the entry for the board; it never hands them to
 * the agent, so at send time the chip is expanded into the message body
 * (`askBody`), which is what the master actually receives: the artifact id,
 * the version and the quoted passage. The ref id itself is only
 * `<artifact id>@v<version>#<n>` — the daemon refuses control characters and
 * more than 240 characters in an id, so the passage lives here, not in it.
 */
import type { ThreadRef } from "../../lib/types";
import { ISSUE_REF_ID } from "../home/chatCards";

export const ASK_KIND = "artifact";
export const TRANSCRIPT_REF_KIND = "transcript";
const ID = /^(art-[A-Za-z0-9]+)@v(\d+)#\d+$/;
const TRANSCRIPT_ID = /^(mc_[0-9a-f]{16,32})@(\d+)#\d+$/;

interface AskInfo {
  artifact: string;
  version: number;
  title: string;
  /** The selected passage; empty means the whole artifact. */
  passage: string;
}

interface TranscriptAskInfo {
  sessionId: string;
  title: string;
  timestamp: string;
  offsetMs: number;
  passage: string;
}

const known = new Map<string, AskInfo>();
const knownTranscripts = new Map<string, TranscriptAskInfo>();
let counter = 0;

export function makeAskRef(info: AskInfo): ThreadRef {
  const id = `${info.artifact}@v${info.version}#${++counter}`;
  known.set(id, info);
  return { kind: ASK_KIND, id };
}

export function makeTranscriptRef(info: TranscriptAskInfo): ThreadRef {
  const id = `${info.sessionId}@${Math.max(0, Math.round(info.offsetMs))}#${++counter}`;
  knownTranscripts.set(id, info);
  return { kind: TRANSCRIPT_REF_KIND, id };
}

export function parseAskRef(ref: ThreadRef): { artifact: string; version: number } | null {
  if (ref.kind !== ASK_KIND) return null;
  const m = ID.exec(ref.id);
  return m ? { artifact: m[1], version: Number(m[2]) } : null;
}

export function parseTranscriptRef(ref: ThreadRef): { sessionId: string; offsetMs: number } | null {
  if (ref.kind !== TRANSCRIPT_REF_KIND) return null;
  const m = TRANSCRIPT_ID.exec(ref.id);
  return m ? { sessionId: m[1], offsetMs: Number(m[2]) } : null;
}

/** The chip's text: the passage and version (“passage” · v2), else the artifact or cited transcript segment. */
export function askLabel(ref: ThreadRef): string {
  const transcript = parseTranscriptRef(ref);
  if (transcript) {
    const info = knownTranscripts.get(ref.id);
    if (!info) return `[${Math.floor(transcript.offsetMs / 1000)}s]`;
    const quote = info.passage.replace(/\s+/g, " ").trim();
    const short = quote ? `“${quote.slice(0, 44)}${quote.length > 44 ? "…" : ""}”` : info.title;
    return `[${info.timestamp}] ${short}`;
  }
  const parsed = parseAskRef(ref);
  if (!parsed) return `${ref.kind}:${ref.id}`;
  const info = known.get(ref.id);
  const what = info?.passage ? `“${info.passage.replace(/\s+/g, " ").slice(0, 48)}${info.passage.length > 48 ? "…" : ""}”` : info?.title ?? parsed.artifact;
  return `${what} · v${parsed.version}`;
}

/** True when a draft cites an artifact (the composer asks what to change). */
export function citesArtifact(refs: readonly ThreadRef[]): boolean {
  return refs.some((r) => r.kind === ASK_KIND || r.kind === TRANSCRIPT_REF_KIND);
}

/**
 * The agent-facing body: citation context followed by the user's own words.
 */
export function askBody(body: string, refs: readonly ThreadRef[]): string {
  const blocks: string[] = [];
  for (const ref of refs) {
    if (ref.kind === "issue" && ISSUE_REF_ID.test(ref.id)) {
      blocks.push(`Cited issue: ${ref.id}`);
      continue;
    }
    const transcript = parseTranscriptRef(ref);
    if (transcript) {
      const info = knownTranscripts.get(ref.id);
      const title = info?.title ? ` "${info.title}"` : "";
      const ts = info?.timestamp ?? "00:00";
      if (info?.passage) {
        blocks.push(
          `From meeting transcript${title} (${transcript.sessionId}) at [${ts}]:\n${info.passage
            .split("\n")
            .map((l) => `> ${l}`)
            .join("\n")}`,
        );
      } else {
        blocks.push(`From meeting transcript${title} (${transcript.sessionId}) at [${ts}]:`);
      }
      continue;
    }
    const parsed = parseAskRef(ref);
    if (!parsed) continue;
    const info = known.get(ref.id);
    const title = info?.title ? ` "${info.title}"` : "";
    const head = `About artifact ${parsed.artifact} (version ${parsed.version})${title}`;
    if (info?.passage) {
      blocks.push(`${head}, this passage:\n${info.passage.split("\n").map((l) => `> ${l}`).join("\n")}`);
    } else {
      blocks.push(`${head} (the whole artifact):`);
    }
  }
  return blocks.length ? `${blocks.join("\n\n")}\n\n${body}` : body;
}
