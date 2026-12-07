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
import { baseName } from "../wiki/paths";

export const ASK_KIND = "artifact";
export const TRANSCRIPT_REF_KIND = "transcript";
export const WIKI_REF_KIND = "wiki";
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

export interface WikiAskInfo {
  path: string;
  rev?: string | null;
  title?: string;
  section?: string | null;
  page?: number | null;
  passage?: string;
}

const known = new Map<string, AskInfo>();
const knownTranscripts = new Map<string, TranscriptAskInfo>();
const knownWikis = new Map<string, WikiAskInfo>();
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

function stripControlChars(value: string): string {
  let out = "";
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (code >= 0x20 && code !== 0x7f) out += value[i];
  }
  return out;
}

export function makeWikiRef(info: WikiAskInfo): ThreadRef {
  const seq = ++counter;
  const suffix = `#${seq}`;
  const cleanPath = stripControlChars(info.path);
  const id =
    cleanPath && cleanPath.length + suffix.length <= 200
      ? `${cleanPath}${suffix}`
      : `wiki-ref${suffix}`;
  knownWikis.set(id, info);
  return { kind: WIKI_REF_KIND, id };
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

export function parseWikiRefChip(ref: ThreadRef): WikiAskInfo | null {
  if (ref.kind !== WIKI_REF_KIND) return null;
  const stored = knownWikis.get(ref.id);
  if (stored) return stored;
  const stripped = ref.id.replace(/#\d+$/, "");
  return stripped && stripped !== "wiki-ref" ? { path: stripped } : null;
}

/** The chip's text: the passage and version (“passage” · v2), else the artifact, transcript or wiki ref. */
export function askLabel(ref: ThreadRef): string {
  const wiki = parseWikiRefChip(ref);
  if (wiki) {
    const name = wiki.title?.trim() || baseName(wiki.path);
    const quote = wiki.passage?.replace(/\s+/g, " ").trim();
    if (quote) {
      return `Wiki: ${name} · “${quote.slice(0, 36)}${quote.length > 36 ? "…" : ""}”`;
    }
    const loc = wiki.section ? ` · ${wiki.section}` : wiki.page ? ` · p.${wiki.page}` : "";
    return `Wiki: ${name}${loc}`;
  }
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

/** True when a draft cites an artifact, transcript or wiki ref (the composer asks what to change). */
export function citesArtifact(refs: readonly ThreadRef[]): boolean {
  return refs.some((r) => r.kind === ASK_KIND || r.kind === TRANSCRIPT_REF_KIND || r.kind === WIKI_REF_KIND);
}

/**
 * The body the master receives: one header per artifact, transcript or wiki reference
 * with the quoted passage, then the operator's own words.
 */
export function askBody(body: string, refs: readonly ThreadRef[]): string {
  const blocks: string[] = [];
  for (const ref of refs) {
    const wiki = parseWikiRefChip(ref);
    if (wiki) {
      const rev = wiki.rev ? ` @ rev ${wiki.rev}` : "";
      const loc = wiki.section
        ? ` (${wiki.section})`
        : wiki.page
          ? ` (page ${wiki.page})`
          : "";
      const head = `About wiki file ${wiki.path}${rev}${loc}:`;
      const passage = wiki.passage?.trim();
      if (passage) {
        blocks.push(`${head}\n${passage.split("\n").map((l) => `> ${l}`).join("\n")}`);
      } else {
        blocks.push(head);
      }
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
