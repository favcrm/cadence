import { readdirSync, readFileSync } from "node:fs";
import { join, relative } from "node:path";
import { fileURLToPath } from "node:url";

/**
 * Strip JS/TSX comments while keeping newlines intact so reported line numbers match source.
 * String/template literals are preserved so `//` or `<form>` text inside JSX expressions isn't misread
 * as a comment, and JSDoc/block/line comment examples don't trigger false positives.
 */
function stripComments(source) {
  let out = "";
  let i = 0;
  let quote = null;
  while (i < source.length) {
    const ch = source[i];
    const next = source[i + 1];
    if (quote !== null) {
      out += ch;
      if (ch === "\n" && quote !== "`") {
        quote = null;
        i += 1;
        continue;
      }
      if (ch === "\\" && i + 1 < source.length) {
        out += next;
        i += 2;
        continue;
      }
      if (ch === quote) quote = null;
      i += 1;
      continue;
    }
    if (ch === "/" && next === "/") {
      while (i < source.length && source[i] !== "\n") {
        out += " ";
        i += 1;
      }
      continue;
    }
    if (ch === "/" && next === "*") {
      i += 2;
      out += "  ";
      while (i < source.length && !(source[i] === "*" && source[i + 1] === "/")) {
        out += source[i] === "\n" ? "\n" : " ";
        i += 1;
      }
      if (i < source.length) {
        out += "  ";
        i += 2;
      }
      continue;
    }
    if (ch === "'" || ch === '"' || ch === "`") {
      quote = ch;
    }
    out += ch;
    i += 1;
  }
  return out;
}

function findFormTagEnd(cleaned, startIndex) {
  let i = startIndex;
  let quote = null;
  let braceDepth = 0;
  while (i < cleaned.length) {
    const ch = cleaned[i];
    if (quote !== null) {
      if (ch === "\\" && i + 1 < cleaned.length) {
        i += 2;
        continue;
      }
      if (ch === quote) quote = null;
      i += 1;
      continue;
    }
    if (ch === "'" || ch === '"' || ch === "`") {
      quote = ch;
      i += 1;
      continue;
    }
    if (ch === "{") {
      braceDepth += 1;
      i += 1;
      continue;
    }
    if (ch === "}") {
      if (braceDepth > 0) braceDepth -= 1;
      i += 1;
      continue;
    }
    if (ch === ">" && braceDepth === 0) {
      return i;
    }
    i += 1;
  }
  return cleaned.length - 1;
}

/**
 * Every `<form>` under `ui/src/` must set `noValidate` so browser-native HTML5
 * validation tooltips never preempt custom inline `role="alert"` validation.
 */
export function formsMissingNoValidate(entries) {
  const missing = [];
  for (const { path, content } of entries) {
    const cleaned = stripComments(content);
    const openRe = /<form(?=[\s>/])/g;
    let match;
    while ((match = openRe.exec(cleaned)) !== null) {
      const end = findFormTagEnd(cleaned, match.index);
      const tag = cleaned.slice(match.index, end + 1);
      if (!/(?:^|\s)noValidate(?:\s*=\s*\{\s*true\s*\}|(?=[\s/>]))/.test(tag)) {
        const line = cleaned.slice(0, match.index).split("\n").length;
        missing.push({ path, line });
      }
    }
  }
  return missing;
}

function collectTsxFiles(root, dir = root) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) return collectTsxFiles(root, full);
    return entry.name.endsWith(".tsx")
      ? [{ path: relative(root, full), content: readFileSync(full, "utf8") }]
      : [];
  });
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const root = fileURLToPath(new URL("../src", import.meta.url));
  const missing = formsMissingNoValidate(collectTsxFiles(root));
  if (missing.length > 0) {
    console.error("Forms in ui/src must set noValidate (disable native HTML5 validation tooltips):");
    for (const item of missing) {
      console.error(`  ${item.path}:${item.line}`);
    }
    process.exitCode = 1;
  }
}
