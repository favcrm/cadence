import type { ArtifactKind } from "./canvasStore";

export type ComparableArtifactKind = "md" | "csv" | "html" | "image";
export type TextCompareKind = "md" | "csv";
export type CompareMode = "changes" | "split";

export type DiffEntry =
  | {
      kind: "context" | "removed" | "added";
      oldLine: number | null;
      newLine: number | null;
      text: string;
    }
  | {
      kind: "fold";
      count: number;
    };

export interface TextDiffResult {
  entries: DiffEntry[];
  addedCount: number;
  removedCount: number;
  unchangedCount: number;
  truncated: boolean;
}

const MAX_LCS_CELLS = 250_000;
const CONTEXT_RADIUS = 2;

export function isComparableArtifactKind(kind: ArtifactKind): kind is ComparableArtifactKind {
  return kind === "md" || kind === "csv" || kind === "html" || kind === "image";
}

export function isTextCompareKind(kind: ArtifactKind): kind is TextCompareKind {
  return kind === "md" || kind === "csv";
}

/** Pick the default comparison baseline for `head`: nearest older version, else newest other version. */
export function defaultBaseVersion(versions: readonly number[], head: number): number | null {
  const others = versions.filter((v) => v !== head).sort((a, b) => a - b);
  if (others.length === 0) return null;
  let older: number | null = null;
  for (const v of others) {
    if (v < head) older = v;
  }
  return older ?? others[0] ?? null;
}

export function decodeArtifactText(bytes: ArrayBuffer): string {
  return new TextDecoder("utf-8").decode(bytes);
}

function splitLines(text: string): string[] {
  if (text.length === 0) return [];
  const normalized = text.endsWith("\n") ? text.slice(0, -1) : text;
  return normalized.split(/\r?\n/);
}

type RawDiffLine = {
  kind: "context" | "removed" | "added";
  oldLine: number | null;
  newLine: number | null;
  text: string;
};

function foldContext(raw: readonly RawDiffLine[], radius = CONTEXT_RADIUS): DiffEntry[] {
  if (raw.length === 0) return [];
  const hasChanges = raw.some((line) => line.kind !== "context");
  if (!hasChanges) return [];

  const keep = Array.from({ length: raw.length }, () => false);
  for (let i = 0; i < raw.length; i += 1) {
    if (raw[i]?.kind !== "context") {
      const start = Math.max(0, i - radius);
      const end = Math.min(raw.length - 1, i + radius);
      for (let j = start; j <= end; j += 1) keep[j] = true;
    }
  }

  const out: DiffEntry[] = [];
  let hidden = 0;
  for (let i = 0; i < raw.length; i += 1) {
    if (keep[i]) {
      if (hidden > 0) {
        if (hidden <= 2) {
          for (let k = i - hidden; k < i; k += 1) out.push(raw[k]!);
        } else {
          out.push({ kind: "fold", count: hidden });
        }
        hidden = 0;
      }
      out.push(raw[i]!);
    } else {
      hidden += 1;
    }
  }
  if (hidden > 0) {
    if (hidden <= 2) {
      for (let k = raw.length - hidden; k < raw.length; k += 1) out.push(raw[k]!);
    } else {
      out.push({ kind: "fold", count: hidden });
    }
  }
  return out;
}

/** Compute bounded line-level diff between two UTF-8 text revisions. */
export function diffArtifactText(beforeText: string, afterText: string): TextDiffResult {
  const before = splitLines(beforeText);
  const after = splitLines(afterText);

  let prefix = 0;
  while (prefix < before.length && prefix < after.length && before[prefix] === after[prefix]) {
    prefix += 1;
  }

  let suffix = 0;
  while (
    suffix < before.length - prefix &&
    suffix < after.length - prefix &&
    before[before.length - 1 - suffix] === after[after.length - 1 - suffix]
  ) {
    suffix += 1;
  }

  const midA = before.slice(prefix, before.length - suffix);
  const midB = after.slice(prefix, after.length - suffix);

  const raw: RawDiffLine[] = [];
  let addedCount = 0;
  let removedCount = 0;
  let unchangedCount = prefix + suffix;
  let truncated = false;

  for (let i = 0; i < prefix; i += 1) {
    raw.push({ kind: "context", oldLine: i + 1, newLine: i + 1, text: before[i]! });
  }

  if (midA.length === 0 && midB.length === 0) {
    // Identical in middle slice.
  } else if (midA.length * midB.length > MAX_LCS_CELLS) {
    truncated = true;
    for (let i = 0; i < midA.length; i += 1) {
      removedCount += 1;
      raw.push({ kind: "removed", oldLine: prefix + i + 1, newLine: null, text: midA[i]! });
    }
    for (let j = 0; j < midB.length; j += 1) {
      addedCount += 1;
      raw.push({ kind: "added", oldLine: null, newLine: prefix + j + 1, text: midB[j]! });
    }
  } else {
    const m = midA.length;
    const n = midB.length;
    const dp = new Int32Array((m + 1) * (n + 1));
    const stride = n + 1;
    for (let i = m - 1; i >= 0; i -= 1) {
      for (let j = n - 1; j >= 0; j -= 1) {
        if (midA[i] === midB[j]) {
          dp[i * stride + j] = dp[(i + 1) * stride + (j + 1)] + 1;
        } else {
          const down = dp[(i + 1) * stride + j];
          const right = dp[i * stride + (j + 1)];
          dp[i * stride + j] = down >= right ? down : right;
        }
      }
    }

    let i = 0;
    let j = 0;
    while (i < m || j < n) {
      if (i < m && j < n && midA[i] === midB[j]) {
        unchangedCount += 1;
        raw.push({
          kind: "context",
          oldLine: prefix + i + 1,
          newLine: prefix + j + 1,
          text: midA[i]!,
        });
        i += 1;
        j += 1;
      } else if (j < n && (i === m || dp[i * stride + (j + 1)] >= dp[(i + 1) * stride + j])) {
        addedCount += 1;
        raw.push({
          kind: "added",
          oldLine: null,
          newLine: prefix + j + 1,
          text: midB[j]!,
        });
        j += 1;
      } else {
        removedCount += 1;
        raw.push({
          kind: "removed",
          oldLine: prefix + i + 1,
          newLine: null,
          text: midA[i]!,
        });
        i += 1;
      }
    }
  }

  for (let k = 0; k < suffix; k += 1) {
    const oldIdx = before.length - suffix + k;
    const newIdx = after.length - suffix + k;
    raw.push({ kind: "context", oldLine: oldIdx + 1, newLine: newIdx + 1, text: before[oldIdx]! });
  }

  return {
    entries: foldContext(raw),
    addedCount,
    removedCount,
    unchangedCount,
    truncated,
  };
}
