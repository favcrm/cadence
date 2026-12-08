import { useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslate } from "../../lib/locale";
import Button from "../../ui/Button";

const MAX_UNITS = 128 * 1024;
const MAX_LINES = 2000;
const MAX_TOKENS = 4096;
// An incomplete quoted string consumes the rest of its displayed line. This
// keeps malformed input readable without retrying the quoted scan at each escape.
const JSON_TOKEN = /"(?:[^"\\]|\\[\s\S])*(?:(")|\\?$)|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?|\b(?:true|false|null)\b/g;

function previewLines(text: string) {
  let end = Math.min(text.length, MAX_UNITS);
  if (end < text.length && (text.charCodeAt(end - 1) & 0xfc00) === 0xd800) end--;
  const lines: string[] = [];
  let start = 0;
  for (let i = 0; i < end; i++) {
    const ch = text.charCodeAt(i);
    if (ch !== 10 && ch !== 13) continue;
    lines.push(text.slice(start, i));
    if (ch === 13 && i + 1 < end && text.charCodeAt(i + 1) === 10) i++;
    start = i + 1;
    if (lines.length === MAX_LINES) return { lines, truncated: start < text.length };
  }
  if (start < end) lines.push(text.slice(start, end));
  return { lines, truncated: end < text.length };
}

function tintJson(lines: string[]): ReactNode[] {
  const nextSymbol = /\s*(\S)?/y;
  const isKey = (row: number, end: number) => {
    // A colon may follow on a later line. Only a final token can scan
    // past its row, and it stops at the first non-blank character.
    for (let i = row; i < lines.length; i++) {
      nextSymbol.lastIndex = i === row ? end : 0;
      const symbol = nextSymbol.exec(lines[i])?.[1];
      if (symbol !== undefined) return symbol === ":";
    }
    return false;
  };
  let budget = MAX_TOKENS;
  return lines.map((line, row) => {
    if (!budget) return line;
    const parts: ReactNode[] = [];
    let start = 0;
    for (const match of line.matchAll(JSON_TOKEN)) {
      const token = match[0];
      const index = match.index;
      if (index > start) parts.push(line.slice(start, index));
      start = index + token.length;
      const kind = token[0] !== '"' ? "value" : match[1] && isKey(row, start) ? "key" : "string";
      parts.push(<span key={index} className={`wk-source-${kind}`}>{token}</span>);
      if (--budget === 0) break;
    }
    if (!parts.length) return line;
    if (start < line.length) parts.push(line.slice(start));
    return parts;
  });
}

export default function WikiSourcePreview({
  text,
  format,
  label,
  footLabel,
}: {
  text: string;
  format: "json" | "text";
  label?: string;
  footLabel?: string;
}) {
  const t = useTranslate();
  const [wrap, setWrap] = useState(false);
  const [copyStatus, setCopyStatus] = useState<"copied" | "failed" | null>(null);
  const attempt = useRef(0);
  const { lines, truncated } = useMemo(() => {
    const preview = previewLines(text);
    return { lines: format === "json" ? tintJson(preview.lines) : preview.lines, truncated: preview.truncated };
  }, [text, format]);

  async function copyRaw() {
    const current = ++attempt.current;
    setCopyStatus(null);
    let outcome: "copied" | "failed" = "copied";
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      outcome = "failed";
    }
    if (current === attempt.current) setCopyStatus(outcome);
  }

  return <section className="wk-source">
    <div className="wk-source-bar">
      <div className="wk-source-label">
        <strong>{label ?? t("File source")}</strong>
        <span className="num">{lines.length} {t(truncated ? "lines shown" : "lines")}</span>
      </div>
      <div className="wk-source-options">
        <label><input type="checkbox" checked={wrap} onChange={(event) => setWrap(event.currentTarget.checked)} />{t("Wrap lines")}</label>
        <Button onClick={() => void copyRaw()}>{t("Copy raw")}</Button>
      </div>
    </div>
    <div className="wk-source-scroll" data-wrap={wrap || undefined} role="region" aria-label={label ?? t("File source")} tabIndex={0}>
      {lines.map((line, index) => <div className="wk-source-line" key={index}>
        <span className="wk-source-number" aria-hidden="true">{index + 1}</span><code>{line}</code>
      </div>)}
    </div>
    <div className="wk-source-foot">
      <span>{t(truncated ? "Showing the first part of this file" : (footLabel ?? "Original text"))}</span>
      <span role="status">{copyStatus === "copied" ? t("Copied raw text") : copyStatus === "failed" ? t("Could not copy. Select and copy the text instead.") : null}</span>
    </div>
  </section>;
}
