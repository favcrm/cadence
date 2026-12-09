import { Window } from "happy-dom";

const win = new Window({ url: "http://127.0.0.1/" });
Object.assign(globalThis, {
  window: win,
  document: win.document,
  Element: win.Element,
  HTMLElement: win.HTMLElement,
  HTMLTextAreaElement: win.HTMLTextAreaElement,
  HTMLInputElement: win.HTMLInputElement,
  SVGElement: win.SVGElement,
  Node: win.Node,
  Event: win.Event,
  MouseEvent: win.MouseEvent,
  KeyboardEvent: win.KeyboardEvent,
  CustomEvent: win.CustomEvent,
  MutationObserver: win.MutationObserver,
  addEventListener: win.addEventListener.bind(win),
  removeEventListener: win.removeEventListener.bind(win),
  IS_REACT_ACT_ENVIRONMENT: true,
});

import React from "react";
import { createRoot } from "react-dom/client";
import AssistantMemoryTab from "../src/features/agents/AssistantMemoryTab";
import { findReplacementEntries, summarizeMemoryConflict } from "../src/features/agents/memoryConflict";
import { translateUiText } from "../src/lib/locale";

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(msg);
}

const LABELS = [
  "Memory conflict resolution",
  "Memory conflict detected — choose which version to keep",
  "Server rev",
  "Server latest (Keep Old)",
  "Your draft (Keep New)",
  "Conflict diff preview",
  "Keep New",
  "Keep Old",
  "Keep Old (Undo)",
  "Recent fact replacement",
  "Source",
  "Created by",
  "Manual edit vs server revision",
  "Assistant memory update",
  "Preview truncated",
  "+{n} more",
  "Unknown",
];

async function main() {
  for (const label of LABELS) {
    assert(translateUiText(label, "zh-TW") !== label, `zh-TW missing for: ${label}`);
  }
  const diff = summarizeMemoryConflict("Payment: Net 30", "Payment: Net 45");
  assert(diff.added === 1 && diff.removed === 1, "diff summary counts changed lines");

  const mkHist = (id: string, actor: string) => ({
    id,
    turn_id: "turn_1",
    op: "write_topic",
    target: "MEMORY.md",
    actor,
    at: "2026-12-09T00:00:00Z",
    before_exists: true,
    before_sha: "sha_a",
    after_sha: "sha_b",
    added: ["a"],
    removed: ["b"],
    undone_by: null,
  });
  const filtered = findReplacementEntries(
    [mkHist("h_user", "users/u1"), mkHist("h_sys", "system/cron"), mkHist("h_pa", "assistant:pa")],
    new Set(),
  );
  assert(filtered.length === 1 && filtered[0].id === "h_pa", "allowlist filters only assistant/agent replacement entries");

  const largeA = Array.from({ length: 20 }, (_, i) => `old line ${i + 1}`).join("\n");
  const largeB = Array.from({ length: 20 }, (_, i) => `new line ${i + 1}`).join("\n");
  assert(summarizeMemoryConflict(largeA, largeB).truncated === true, "flags truncated when >16 diff lines");

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const originalFetch = globalThis.fetch;

  let currentText = "Pacific Link: Net 30 Days";
  let currentSha = "sha_initial_111";
  let history = [
    {
      id: "h_rep",
      op: "write_topic",
      target: "MEMORY.md",
      actor: "assistant:ap_1",
      at: "2026-12-09T00:50:00Z",
      added: ["Pacific Link: Net 15 Days", "Line B", "Line C"],
      removed: ["Pacific Link: Net 30 Days", "Old B", "Old C"],
      undone_by: null as string | null,
    },
  ];
  let conflictFailuresRemaining = 1;
  const editCalls: Array<{ target: string; content: string; expected_sha?: string }> = [];
  const undoCalls: string[] = [];
  const toasts: string[] = [];

  globalThis.fetch = async (input, init) => {
    const url = new URL(String(input), win.location.href);
    const body = init?.body ? JSON.parse(String(init.body)) : {};
    if (url.pathname === "/api/member-assistant/memory-get") {
      return Response.json({
        files: [{ target: "MEMORY.md", text: currentText, sha: currentSha, line_count: 1, cap: 80 }],
        topics: [],
        history,
      });
    }
    if (url.pathname === "/api/member-assistant/memory-edit") {
      editCalls.push(body);
      if (conflictFailuresRemaining > 0) {
        conflictFailuresRemaining -= 1;
        currentText = conflictFailuresRemaining === 0 ? "Pacific Link: Net 15 Days" : "Pacific Link: Net 20 Days";
        currentSha = currentSha === "sha_server_222" ? "sha_refresh999" : "sha_server_222";
        return Response.json(
          { error: "conflict", code: "revision_conflict", message: "Changed on disk" },
          { status: 409 },
        );
      }
      currentText = body.content;
      currentSha = "sha_saved_333";
      return Response.json({ ok: true, sha: currentSha });
    }
    if (url.pathname === "/api/member-assistant/memory-undo") {
      undoCalls.push(body.history_id);
      history = history.map((h) => (h.id === body.history_id ? { ...h, undone_by: "h_undo" } : h));
      currentText = "Pacific Link: Net 30 Days";
      return Response.json({ ok: true });
    }
    throw new Error(`Unexpected fetch ${url.pathname}`);
  };

  try {
    await React.act(async () => {
      root.render(React.createElement(AssistantMemoryTab, { writable: true, onToast: (_k, msg) => toasts.push(msg) }));
    });

    // Replacement arbitration card renders for assistant fact replacement with full metadata
    const replaceCard = host.querySelector('[data-memory-replacement-card="h_rep"]');
    assert(Boolean(replaceCard), "renders replacement arbitration card for assistant history entry");
    assert(
      replaceCard?.textContent?.includes("Source:") &&
        replaceCard?.textContent?.includes("Created by:") &&
        replaceCard?.textContent?.includes("rev: h_rep") &&
        replaceCard?.textContent?.includes("2026-12-09T00:50:00Z") &&
        replaceCard?.textContent?.includes("+2 more"),
      "replacement card renders Source, Created by, rev, timestamp, and overflow count",
    );

    const undoBtn = [...(replaceCard?.querySelectorAll("button") ?? [])].find((b) => b.textContent === "Keep Old (Undo)");
    assert(Boolean(undoBtn), "Keep Old (Undo) button renders on replacement card");
    await React.act(async () => {
      undoBtn?.click();
    });
    assert(undoCalls[0] === "h_rep", "Keep Old (Undo) calls memory-undo with history id");
    assert(!host.querySelector('[data-memory-replacement-card="h_rep"]'), "undone entry removes replacement card");

    // Edit draft & hit 409 conflict
    const textarea = host.querySelector("textarea") as HTMLTextAreaElement;
    assert(Boolean(textarea), "memory textarea renders");
    await React.act(async () => {
      const setter = Object.getOwnPropertyDescriptor(win.HTMLTextAreaElement.prototype, "value")?.set;
      setter?.call(textarea, "Pacific Link: Net 45 Days");
      textarea.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const saveBtn = [...host.querySelectorAll("button")].find((b) => b.textContent === "Save");
    await React.act(async () => {
      saveBtn?.click();
    });

    const conflictCard = host.querySelector("[data-memory-conflict-card]");
    assert(Boolean(conflictCard), "409 conflict opens side-by-side MemoryConflictCard");
    assert(
      conflictCard?.textContent?.includes("Net 15 Days") &&
        conflictCard?.textContent?.includes("Net 45 Days") &&
        conflictCard?.textContent?.includes("Source:") &&
        conflictCard?.textContent?.includes("Created by:") &&
        conflictCard?.textContent?.includes("rev: sha_server_2"),
      "conflict card compares server latest and draft side-by-side with Source/Created by/rev",
    );

    // Second 409 during Keep New refreshes conflict card with latest sha instead of clearing it
    conflictFailuresRemaining = 1;
    const keepNewBtn = [...(conflictCard?.querySelectorAll("button") ?? [])].find((b) => b.textContent === "Keep New");
    await React.act(async () => {
      keepNewBtn?.click();
    });
    const refreshedCard = host.querySelector("[data-memory-conflict-card]");
    assert(Boolean(refreshedCard?.textContent?.includes("rev: sha_refresh9")), "second 409 keeps card open and refreshes serverSha");

    // Next Keep New succeeds cleanly
    const keepNewRetryBtn = [...(refreshedCard?.querySelectorAll("button") ?? [])].find((b) => b.textContent === "Keep New");
    await React.act(async () => {
      keepNewRetryBtn?.click();
    });
    assert(editCalls.length === 3, "Keep New retry re-submits memory-edit");
    assert(editCalls[2].content === "Pacific Link: Net 45 Days", "Keep New preserves user draft content");
    assert(!host.querySelector("[data-memory-conflict-card]"), "conflict card closes after Keep New succeeds");

    // Large diff (>16 lines) surfaces Preview truncated + Keep Old resolves cleanly
    conflictFailuresRemaining = 1;
    await React.act(async () => {
      const setter = Object.getOwnPropertyDescriptor(win.HTMLTextAreaElement.prototype, "value")?.set;
      setter?.call(textarea, largeB);
      textarea.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await React.act(async () => {
      [...host.querySelectorAll("button")].find((b) => b.textContent === "Save")?.click();
    });
    assert(
      host.querySelector("[data-memory-conflict-card]")?.textContent?.includes("Preview truncated"),
      "large diff renders Preview truncated indicator",
    );
    const countBeforeKeepOld = editCalls.length;
    const keepOldBtn = [...(host.querySelector("[data-memory-conflict-card]")?.querySelectorAll("button") ?? [])].find(
      (b) => b.textContent === "Keep Old",
    );
    await React.act(async () => {
      keepOldBtn?.click();
    });
    assert(editCalls.length === countBeforeKeepOld, "Keep Old resolves conflict without extra save mutation");
    assert(!host.querySelector("[data-memory-conflict-card]"), "conflict card closes after Keep Old");
  } finally {
    globalThis.fetch = originalFetch;
    await React.act(async () => root.unmount());
  }
}

void main()
  .then(() => console.log("memory conflict resolver checks passed"))
  .catch((error: unknown) => {
    console.error(error);
    (globalThis as typeof globalThis & { process: { exitCode: number } }).process.exitCode = 1;
  });
