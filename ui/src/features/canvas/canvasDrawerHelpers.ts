import { useEffect, useState } from "react";
import type { HtmlView } from "./ArtifactView";
import type { ArtifactTab } from "./canvasStore";

/** Versions the store keeps per artifact (the daemon prunes older ones). */
export const KEPT_VERSIONS = 20;

export const FOOT: Record<string, string[]> = {
  html: ["sandboxed frame", "no scripts · no network"],
  md: ["board Markdown renderer", "no raw HTML"],
  pdf: ["inline PDF"],
  image: ["inline image"],
  csv: ["table · first 2,000 rows · 50 columns"],
  docx: ["Word document"],
  xlsx: ["Excel workbook"],
  pptx: ["PowerPoint deck"],
};

export const HTML_SOURCE_FOOT = ["source", "read-only"];
export const HTML_VIEWS: readonly [HtmlView, string][] = [
  ["rendered", "Rendered"],
  ["source", "HTML"],
];
export const FOCUS_MODAL = "dialog:modal, [aria-modal='true']";

export function useViewport(): number {
  const [w, setW] = useState(() => window.innerWidth);
  useEffect(() => {
    const on = () => setW(window.innerWidth);
    window.addEventListener("resize", on);
    return () => window.removeEventListener("resize", on);
  }, []);
  return w;
}

/** The stable app workspace box; the assistant lives beyond its right edge. */
export function appWorkspaceBounds(): { left: number; right: number; top: number } | null {
  const pane = document.querySelector<HTMLElement>("#app-shell-workspace");
  const bounds = pane?.getBoundingClientRect();
  return bounds && bounds.width > 0 ? { left: bounds.left, right: bounds.right, top: bounds.top } : null;
}

/** The passage the operator selected inside the document, or "". */
export function selectedPassage(root: HTMLElement | null): string {
  const sel = window.getSelection();
  if (!root || !sel || sel.isCollapsed || !sel.anchorNode || !root.contains(sel.anchorNode)) return "";
  return sel.toString().trim().slice(0, 1200);
}

export function cssEscape(value: string): string {
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") return CSS.escape(value);
  return value.replace(/(["\\])/g, "\\$1");
}

export function defaultTemplateSlug(title: string): string {
  const slug = title
    .toLowerCase()
    .replace(/\.[a-z0-9]+$/i, "")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48);
  return slug || "quotation-draft";
}

export function focusFallback(fallbackArtifactId?: string | null): void {
  const target = document.querySelector<HTMLElement>("#app-shell-chat-box, [data-composer] textarea")
    ?? (fallbackArtifactId ? document.querySelector<HTMLElement>(`[data-artifact="${cssEscape(fallbackArtifactId)}"]`) : null)
    ?? document.querySelector<HTMLElement>("main button, main a, main input, nav a, button");
  target?.focus();
}

/** A control that takes typed text: Esc leaves it before it leaves anything else. */
export function isTextField(el: Element | null): boolean {
  return el instanceof HTMLElement && (el.isContentEditable || el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement || el instanceof HTMLInputElement);
}

export function minutesArtifactKey(conversation: string, tab: ArtifactTab): string {
  return JSON.stringify([conversation, tab.id, tab.selected]);
}
