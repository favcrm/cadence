// CAD-1015: loaded first by the owned RPC adapter. Plain JavaScript is
// intentional: the same implementation is exercised by node:test and Pi.
// No socket, credential access, timers, model calls or resource side effects.
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { VERSION } from "@earendil-works/pi-coding-agent";

const TOOL_OUTPUT_MAX_CHARS = 32000;
const SILENT_TURNS_THRESHOLD = 5;
const SILENT_MS_THRESHOLD = 60_000;
const MAX_PROGRESS_REMINDERS = 3;
const PRUNE_TARGET = 70;

const truncateMiddle = (text, limit = TOOL_OUTPUT_MAX_CHARS, spillPath = null) => {
  if (typeof text !== "string" || text.length <= limit) return text;
  const markerFor = omitted =>
    spillPath
      ? `\n…[${omitted} chars omitted; full output: ${spillPath}]…\n`
      : `\n…[${omitted} chars omitted]…\n`;
  let marker = markerFor(text.length);
  let budget = Math.max(0, limit - marker.length);
  if (budget === 0) {
    return marker.length <= limit ? marker : marker.slice(0, limit);
  }
  let headLen = Math.floor(budget / 2);
  let tailLen = budget - headLen;
  let omitted = Math.max(0, text.length - headLen - tailLen);
  marker = markerFor(omitted);
  budget = Math.max(0, limit - marker.length);
  headLen = Math.floor(budget / 2);
  tailLen = budget - headLen;
  omitted = Math.max(0, text.length - headLen - tailLen);
  marker = markerFor(omitted);
  while (headLen + marker.length + tailLen > limit && (headLen > 0 || tailLen > 0)) {
    if (tailLen >= headLen) tailLen -= 1;
    else headLen -= 1;
    omitted = Math.max(0, text.length - headLen - tailLen);
    marker = markerFor(omitted);
  }
  return text.slice(0, headLen) + marker + text.slice(text.length - tailLen);
};

const isValidImageBlock = block =>
  typeof block?.data === "string" &&
  block.data.trim().length > 0 &&
  typeof block?.mimeType === "string" &&
  block.mimeType.trim().length > 0;

const sanitizeContent = (content, role, stripForeignThinking = false) => {
  if (!Array.isArray(content)) return content;
  const cleaned = [];
  let modified = false;
  for (const block of content) {
    if (!block || typeof block !== "object") {
      modified = true;
      continue;
    }
    if (block.type === "thinking") {
      const emptyThinking = !String(block.thinking ?? "").trim();
      if (emptyThinking || stripForeignThinking) {
        modified = true;
        continue;
      }
    }
    if (block.type === "image" && !isValidImageBlock(block)) {
      cleaned.push({ type: "text", text: "[image omitted: malformed attachment]" });
      modified = true;
      continue;
    }
    if (role === "toolResult" && block.type === "text" && typeof block.text === "string" && block.text.length > TOOL_OUTPUT_MAX_CHARS) {
      cleaned.push({ ...block, text: truncateMiddle(block.text, TOOL_OUTPUT_MAX_CHARS, null) });
      modified = true;
      continue;
    }
    cleaned.push(block);
  }
  return modified ? cleaned : content;
};

// OMP carries calls as native content blocks. Pi gateways may instead
// supply the separate toolCalls array. Neither shape may lose its results.
const inlineCall = block => block?.type === "toolCall" && block.id;
const hasCalls = message => (Array.isArray(message.toolCalls) && message.toolCalls.length > 0) ||
  (Array.isArray(message.content) && message.content.some(inlineCall));

const repairToolPairs = list => {
  const out = [];
  const pending = new Set();
  let openAssistantIdx = -1;
  const closeDangling = () => {
    if (pending.size === 0 || openAssistantIdx < 0) {
      pending.clear();
      openAssistantIdx = -1;
      return;
    }
    const prev = out[openAssistantIdx];
    const keptCalls = Array.isArray(prev.toolCalls)
      ? prev.toolCalls.filter(call => call?.id && !pending.has(call.id))
      : [];
    const next = { ...prev };
    if (Array.isArray(prev.content) && prev.content.some(inlineCall)) {
      next.content = prev.content.filter(block => !inlineCall(block) || !pending.has(block.id));
      // The cached wire representation still includes the removed call.
      delete next.providerPayload;
    }
    if (keptCalls.length > 0) {
      next.toolCalls = keptCalls;
    } else {
      delete next.toolCalls;
      if (!Array.isArray(next.content) || next.content.every(block => blank(block))) {
        next.content = [{ type: "text", text: "(interrupted tool call)" }];
      }
    }
    out[openAssistantIdx] = next;
    pending.clear();
    openAssistantIdx = -1;
  };
  for (const message of list) {
    if (!message || typeof message !== "object") continue;
    if (message.role === "assistant") {
      closeDangling();
      if (Array.isArray(message.content)) {
        for (const block of message.content) if (inlineCall(block)) pending.add(block.id);
      }
      let assistant = message;
      if (Array.isArray(message.toolCalls)) {
        const valid = message.toolCalls.filter(call => call?.id);
        for (const call of valid) pending.add(call.id);
        if (valid.length !== message.toolCalls.length) assistant = { ...message, toolCalls: valid };
      }
      if (pending.size) openAssistantIdx = out.length;
      out.push(assistant);
    } else if (message.role === "toolResult") {
      if (message.toolCallId && pending.has(message.toolCallId)) {
        pending.delete(message.toolCallId);
        out.push(message);
        if (pending.size === 0) openAssistantIdx = -1;
      }
    } else {
      closeDangling();
      out.push(message);
    }
  }
  closeDangling();
  return out;
};

const msgCutKey = message => {
  if (!message || typeof message !== "object") return null;
  const callIds = Array.isArray(message.toolCalls) ? message.toolCalls.map(c => c?.id ?? "") : [];
  return JSON.stringify([message.role ?? "", callIds, message.toolCallId ?? "", message.content ?? ""]);
};
const msgModelKey = message => {
  const model = message?.model ?? message?.provider ?? message?.api;
  return typeof model === "string" && model.trim() ? model.trim() : null;
};

const sanitizeMessages = messages => {
  const raw = Array.isArray(messages) ? messages : [];
  let latestModel = null;
  for (let i = raw.length - 1; i >= 0; i -= 1) {
    if (raw[i]?.role === "assistant") {
      latestModel = msgModelKey(raw[i]);
      if (latestModel) break;
    }
  }
  const normalized = raw.map(message => {
    if (!message || typeof message !== "object") return message;
    const mKey = message.role === "assistant" ? msgModelKey(message) : null;
    const foreignThinking = Boolean(latestModel && mKey && mKey !== latestModel);
    const cleaned = sanitizeContent(message.content, message.role, foreignThinking);
    return cleaned === message.content ? message : { ...message, content: cleaned };
  });
  return repairToolPairs(nonEmpty(normalized));
};

const isRecoverableHistoryError = errorText => {
  const lower = String(errorText ?? "").toLowerCase();
  if (!lower) return false;
  return (
    lower.includes("400") ||
    lower.includes("422") ||
    lower.includes("invalid_request") ||
    lower.includes("thinking") ||
    lower.includes("signature") ||
    lower.includes("image")
  );
};

const hasVisibleAssistantText = message => {
  if (!message || message.role !== "assistant") return false;
  if (typeof message.content === "string") return message.content.trim().length > 0;
  if (!Array.isArray(message.content)) return false;
  return message.content.some(block => block?.type === "text" && String(block.text ?? "").trim().length > 0);
};

const appendFooterToMessage = (message, footer) => {
  if (!footer) return message;
  if (typeof message.content === "string") {
    return { ...message, content: `${message.content}\n\n${footer}` };
  }
  if (Array.isArray(message.content)) {
    return { ...message, content: [...message.content, { type: "text", text: `\n\n${footer}` }] };
  }
  return message;
};

const createHarnessState = () => {
  let startedAt = Date.now();
  let spillSeq = 0;
  let lastUserRef = null;
  let silentSinceMs = Date.now();
  let remindersSent = 0;
  let lastObservedAssistantCount = 0;
  let stableCutKey = null;
  let lastGoodMessages = null;
  let lastProjected = null;
  let hadToolInTurn = false;
  let rollbackNextContext = false;

  const reset = () => {
    startedAt = Date.now();
    lastUserRef = null;
    silentSinceMs = Date.now();
    remindersSent = 0;
    lastObservedAssistantCount = 0;
    stableCutKey = null;
    lastGoodMessages = null;
    lastProjected = null;
    hadToolInTurn = false;
    rollbackNextContext = false;
  };

  const markTurnStart = () => {
    hadToolInTurn = false;
  };

  const noteTurnEnd = event => {
    const msg = event?.message;
    const stopReason = msg?.stopReason ?? event?.stopReason ?? null;
    const errText = event?.error ?? msg?.errorMessage ?? msg?.error ?? "";
    const wasToolTurn = hadToolInTurn;
    hadToolInTurn = false;
    if ((stopReason === "error" || isRecoverableHistoryError(errText)) && !wasToolTurn && lastGoodMessages) {
      rollbackNextContext = true;
    } else if (stopReason !== "error" && !errText && lastProjected) {
      lastGoodMessages = lastProjected;
    }
  };

  const applyRollbackIfDue = rawMessages => {
    const list = Array.isArray(rawMessages) ? rawMessages : [];
    if (!rollbackNextContext || !lastGoodMessages) return list;
    rollbackNextContext = false;
    const tailUser = list.findLast(m => m?.role === "user");
    const lastGoodTail = lastGoodMessages.at(-1);
    const hasTail = tailUser && lastGoodTail === tailUser;
    return hasTail || !tailUser ? lastGoodMessages : [...lastGoodMessages, tailUser];
  };

  const projectWindow = (messages, pinned = []) => {
    const res = windowed(messages, pinned, stableCutKey);
    stableCutKey = res.cutKey;
    lastProjected = res.messages;
    if (lastGoodMessages === null) lastGoodMessages = res.messages;
    return res.messages;
  };

  const spillToolResult = event => {
    hadToolInTurn = true;
    const content = event?.content;
    if (!Array.isArray(content)) return undefined;
    let changed = false;
    const outDir = (process.env.CADENCE_PI_OUTPUT_DIR ?? "").trim();
    const nextContent = content.map(block => {
      if (block?.type !== "text" || typeof block.text !== "string" || block.text.length <= TOOL_OUTPUT_MAX_CHARS) {
        return block;
      }
      changed = true;
      let spillPath = null;
      if (outDir) {
        try {
          mkdirSync(outDir, { recursive: true, mode: 0o700 });
          spillSeq += 1;
          const filePath = join(outDir, `out-${spillSeq}.txt`);
          writeFileSync(filePath, block.text, { encoding: "utf8", mode: 0o600 });
          spillPath = filePath;
        } catch {
          spillPath = null;
        }
      }
      return { ...block, text: truncateMiddle(block.text, TOOL_OUTPUT_MAX_CHARS, spillPath) };
    });
    return changed ? { content: nextContent } : undefined;
  };

  const attachMeterAndProgress = (projected, fullSanitized) => {
    const dropped = Math.max(0, fullSanitized.length - projected.length);
    const assistants = fullSanitized.filter(m => m?.role === "assistant");
    if (assistants.length === 0 && dropped === 0) return projected;

    let inTokens = 0;
    let cachedTokens = 0;
    let outTokens = 0;
    let costUsd = 0;
    let lastContextTokens = 0;
    for (const msg of assistants) {
      const u = msg.usage;
      if (!u || typeof u !== "object") continue;
      const inp = Number(u.input ?? u.input_tokens ?? 0) || 0;
      const cached = Number(u.cacheRead ?? u.cache_read ?? u.cached_tokens ?? 0) || 0;
      const out = Number(u.output ?? u.output_tokens ?? 0) || 0;
      const total = Number(u.totalTokens ?? (inp + cached + out)) || 0;
      const cost = Number(u.cost?.total ?? u.cost_usd ?? 0) || 0;
      inTokens += inp;
      cachedTokens += cached;
      outTokens += out;
      costUsd += cost;
      if (total > 0) lastContextTokens = total;
    }

    const parts = [`turn ${assistants.length}`, `messages ${projected.length}/${MESSAGES_MAX}`];
    if (lastContextTokens > 0) parts.push(`context ${lastContextTokens.toLocaleString("en-US")} tokens`);
    if (inTokens > 0 || outTokens > 0) {
      parts.push(`in ${inTokens.toLocaleString("en-US")} (cached ${cachedTokens.toLocaleString("en-US")}) out ${outTokens.toLocaleString("en-US")}`);
    }
    if (costUsd > 0) parts.push(`$${costUsd.toFixed(2)}`);
    const elapsedMin = (Date.now() - startedAt) / 60_000;
    if (elapsedMin >= 0.1) parts.push(`${elapsedMin.toFixed(1)} min`);
    if (dropped > 0) parts.push(`windowed (${dropped} dropped)`);
    let footer = `[cadence-meter] ${parts.join(" | ")}`;

    // Silence-budget progress nudge: count consecutive tool-only assistant turns since last user message or visible text.
    const lastUserIdx = fullSanitized.findLastIndex(m => m?.role === "user");
    const currentUserRef = lastUserIdx >= 0 ? fullSanitized[lastUserIdx] : null;
    if (currentUserRef !== lastUserRef) {
      lastUserRef = currentUserRef;
      remindersSent = 0;
      silentSinceMs = Date.now();
    }
    if (assistants.length < lastObservedAssistantCount) {
      remindersSent = 0;
    }
    lastObservedAssistantCount = assistants.length;
    let silentTurns = 0;
    for (let i = fullSanitized.length - 1; i > lastUserIdx; i -= 1) {
      const msg = fullSanitized[i];
      if (msg?.role !== "assistant") continue;
      if (hasVisibleAssistantText(msg)) break;
      if (hasCalls(msg)) silentTurns += 1;
    }
    if (silentTurns === 0) {
      silentSinceMs = Date.now();
    } else if (
      remindersSent < MAX_PROGRESS_REMINDERS &&
      (silentTurns >= SILENT_TURNS_THRESHOLD || Date.now() - silentSinceMs >= SILENT_MS_THRESHOLD)
    ) {
      remindersSent += 1;
      silentSinceMs = Date.now();
      footer += "\n[cadence-progress] Update the user in one brief sentence with your next finding, plan change, or blocker alongside your next tool call.";
    }

    // Attach only to the newest toolResult so the opening system/bootstrap and
    // newest user message remain byte-identical.
    const tailIdx = projected.findLastIndex(m => m?.role === "toolResult");
    if (tailIdx < 0) return projected;
    const next = projected.slice();
    next[tailIdx] = appendFooterToMessage(next[tailIdx], footer);
    return next;
  };

  return { reset, markTurnStart, noteTurnEnd, applyRollbackIfDue, spillToolResult, projectWindow, attachMeterAndProgress };
};

// CAD-1076: never hand the provider an empty text block. A command that
// printed nothing, an empty prompt or blank text becomes one stable
// placeholder; strict gateways refuse empty text, and a refused history
// is refused on every later call of the session.
const EMPTY_TEXT = "(no output)";
const blank = block => block?.type === "text" && !String(block.text ?? "").trim();
const filled = content => typeof content === "string"
  ? (content.trim() ? content : EMPTY_TEXT)
  : !Array.isArray(content) ? content
  : content.some(block => !blank(block)) ? content.filter(block => !blank(block))
  : [{ type: "text", text: EMPTY_TEXT }];
const nonEmpty = messages => (Array.isArray(messages) ? messages : []).map(message =>
  ["user", "toolResult", "custom"].includes(message?.role)
    ? { ...message, content: filled(message.content) } : message);

// CAD-1526: the gateway publishes a maximum message count per request — the
// inference contract caps `messages` at 100 (AgenticOS
// `packages/contracts/src/inference.ts`, and the provider registry declares
// the same bound), answered with `400 Field "messages" exceeds the
// published maximum`. A session that grows past it fails on every later
// turn, and compaction cannot recover it: compaction is a size bound, not a
// count bound, so it refuses with "session too small" while the request is
// still over the maximum. Bound the count here, where the projection already
// runs, and keep a margin so a tool round inside one turn cannot cross the
// published maximum between two hooks.
const MESSAGES_MAX = 100;
const MESSAGES_KEEP = MESSAGES_MAX - 10;

// Prefix-stable hysteresis windowing: pass through until `MESSAGES_KEEP`,
// then batch-prune older rounds down to `PRUNE_TARGET` and reuse that cut
// boundary across subsequent turns so KV-cache prefixes stay unchanged while
// never crossing `MESSAGES_MAX` or splitting tool call/result pairs.
const windowed = (messages, pinned = [], stableCutKey = null) => {
  const list = Array.isArray(messages) ? messages : [];
  if (list.length <= MESSAGES_KEEP) return { messages: list, cutKey: null };
  let head = 0;
  while (head < list.length && ["system", "developer"].includes(list[head]?.role)) head += 1;
  // The opening message (the master's bootstrap, a worker's task), the newest
  // user message (the instruction this turn answers) and the current turn's
  // guidance are authoritative: they are kept when a long tool run would
  // otherwise window them out. Only what sits before the window is carried.
  const anchored = new Set(pinned);
  if (list[head]?.role === "user") anchored.add(list[head]);
  for (let i = list.length - 1; i > head; i -= 1) {
    if (list[i]?.role === "user") {
      anchored.add(list[i]);
      break;
    }
  }
  const carriedFor = cutIdx => [...anchored]
    .filter(message => list.indexOf(message) >= head && list.indexOf(message) < cutIdx)
    .sort((a, b) => list.indexOf(a) - list.indexOf(b));

  const cutIdx = stableCutKey ? list.findIndex(m => msgCutKey(m) === stableCutKey) : -1;
  if (cutIdx >= head && list[cutIdx]?.role !== "toolResult") {
    const carried = carriedFor(cutIdx);
    const total = head + carried.length + (list.length - cutIdx);
    if (total <= MESSAGES_KEEP) {
      return {
        messages: [...list.slice(0, head), ...carried, ...list.slice(cutIdx)],
        cutKey: stableCutKey,
      };
    }
  }

  const target = Math.max(PRUNE_TARGET - head - anchored.size, 1);
  const hard = Math.max(MESSAGES_MAX - head - anchored.size, 2);
  // The unit that ends at `end`: a run of results comes with the call that
  // produced it, and a run whose call is gone is not whole and never kept.
  const unitEndingAt = end => {
    let start = end - 1;
    if (list[start]?.role !== "toolResult") return { start, whole: true };
    while (start > head && list[start - 1]?.role === "toolResult") start -= 1;
    const call = start - 1;
    return call >= head && list[call]?.role === "assistant"
      ? { start: call, whole: true }
      : { start, whole: false };
  };
  let start = list.length;
  let end = list.length;
  let used = 0;
  while (start > head) {
    const unit = unitEndingAt(start);
    const size = start - unit.start;
    // Batch down to `target` (PRUNE_TARGET), while letting a single newest
    // round use the `hard` margin up to `MESSAGES_MAX`.
    if (unit.whole && used + size <= (used === 0 ? hard : target)) {
      start = unit.start;
      used += size;
      continue;
    }
    if (used > 0) break;
    // Nothing is kept yet and this unit cannot be sent: leave it out whole.
    end = unit.start;
    start = unit.start;
  }
  const carried = carriedFor(start);
  const cutKey = start < end ? msgCutKey(list[start]) : null;
  return {
    messages: [...list.slice(0, head), ...carried, ...list.slice(start, end)],
    cutKey,
  };
};

export default function install(pi) {
  const harness = createHarnessState();
  pi.on("tool_result", event => harness.spillToolResult(event));

  // These semantics were verified on this exact runtime: awaited lifecycle
  // boundaries and synchronous streaming custom-message queue admission.
  // An upgrade must be validated, not silently granted this capability.
  if (VERSION !== "1.0.0") {
    pi.on("session_start", harness.reset);
    pi.on("session_shutdown", harness.reset);
    pi.on("session_before_switch", harness.reset);
    pi.on("turn_end", harness.noteTurnEnd);
    pi.on("agent_end", harness.noteTurnEnd);
    pi.on("context", event => {
      const recovered = harness.applyRollbackIfDue(event.messages);
      const sanitized = sanitizeMessages(recovered);
      const projected = harness.projectWindow(sanitized);
      return { messages: harness.attachMeterAndProgress(projected, sanitized) };
    });
    return;
  }
  let pending = null;
  let current = null;
  let accepting = false;
  const seen = new Map();

  const reset = () => {
    pending = null;
    current = null;
    accepting = false;
    seen.clear();
    harness.reset();
  };
  pi.on("session_start", reset);
  pi.on("session_shutdown", reset);
  pi.on("session_before_switch", reset);
  pi.on("agent_start", () => {
    // A retry within the same Cadence run keeps its existing binding.
    if (pending !== null) {
      current = pending;
      pending = null;
    }
    accepting = false;
    harness.markTurnStart();
  });
  pi.on("turn_start", () => { accepting = current !== null; });
  // Closing admission at turn_end, not only agent_settled, prevents input
  // during the final asynchronous listener/drain window. Load this guard
  // before other extensions whose turn_end handlers might yield to I/O.
  pi.on("turn_end", event => {
    accepting = false;
    harness.noteTurnEnd(event);
  });
  pi.on("agent_end", event => {
    accepting = false;
    harness.noteTurnEnd(event);
  });
  pi.on("agent_settled", reset);
  // Cancellation may leave an accepted message unconsumed in the core queue
  // or history. The adapter clears the queue before dispatching a successor;
  // this projection also excludes old guidance from every later model input.
  pi.on("context", event => {
    const recovered = harness.applyRollbackIfDue(event.messages);
    const filtered = recovered.filter(message =>
      message.role !== "custom" || message.customType !== "cadence-turn-guidance"
      || (current !== null && message.details?.turn === current));
    const sanitized = sanitizeMessages(filtered);
    // The current turn's guidance is authoritative too: pin it, so a turn
    // longer than the window cannot drop the constraints the operator set for
    // work that is still running. Nothing stale is pinned — the filter above
    // admits only this turn's guidance.
    const projected = harness.projectWindow(sanitized, sanitized.filter(message =>
      message.role === "custom" && message.customType === "cadence-turn-guidance"));
    return { messages: harness.attachMeterAndProgress(projected, sanitized) };
  });

  const receipt = (operation, request, turn, outcome, reason = null) => {
    pi.appendEntry("cadence-turn-input", {
      version: 1, operation, request, turn, outcome, reason,
    });
  };
  const parse = (args, operation) => {
    try {
      if (args.length > 4096) throw new Error("oversize");
      const value = JSON.parse(args);
      const allowed = operation === "steer" ? ["request", "turn", "text"] : ["request", "turn"];
      if (!value || typeof value !== "object" || Array.isArray(value)
          || Object.keys(value).some(key => !allowed.includes(key))
          || typeof value.request !== "string" || !value.request || value.request.length > 160
          || typeof value.turn !== "string" || !value.turn || value.turn.length > 160
          || (operation === "steer" && (typeof value.text !== "string"
              || !value.text.trim() || Array.from(value.text).length > 500))) {
        throw new Error("invalid");
      }
      return value;
    } catch {
      receipt(operation, null, null, "rejected", "invalid turn-input envelope");
      return null;
    }
  };

  pi.registerCommand("cadence-bind-turn", {
    description: "Internal owned-RPC turn binding; never starts model work",
    handler: async (args, ctx) => {
      const value = parse(args, "bind");
      if (value === null) return;
      if (ctx.mode !== "rpc" || !ctx.isIdle() || current !== null || pending !== null) {
        receipt("bind", value.request, value.turn, "rejected", "runtime is not available for a new binding");
        return;
      }
      pending = value.turn;
      receipt("bind", value.request, value.turn, "bound");
    },
  });

  pi.registerCommand("cadence-abandon-turn", {
    description: "Internal cleanup of an exact unused binding after prompt refusal",
    handler: async (args, ctx) => {
      const value = parse(args, "abandon");
      if (value === null) return;
      if (ctx.mode !== "rpc" || !ctx.isIdle() || accepting || current !== null) {
        receipt("abandon", value.request, value.turn, "rejected", "an active run cannot be abandoned");
        return;
      }
      if (pending !== value.turn) {
        receipt("abandon", value.request, value.turn, "skipped_inactive", "unused binding does not match");
        return;
      }
      pending = null;
      receipt("abandon", value.request, value.turn, "cleared");
    },
  });

  pi.registerCommand("cadence-steer-turn", {
    description: "Internal exact-turn guidance; idle/stale/closing runs are refused",
    handler: async (args, ctx) => {
      const value = parse(args, "steer");
      if (value === null) return;
      if (ctx.mode !== "rpc") {
        receipt("steer", value.request, value.turn, "rejected", "owned RPC mode required");
        return;
      }
      if (!accepting || ctx.isIdle() || ctx.signal?.aborted || current !== value.turn) {
        receipt("steer", value.request, value.turn, "skipped_inactive", "target turn is not accepting input");
        return;
      }
      const previous = seen.get(value.request);
      if (previous !== undefined) {
        receipt("steer", value.request, value.turn,
          previous === value.text ? "queued" : "rejected",
          previous === value.text ? "duplicate" : "message id changed content");
        return;
      }
      if (seen.size >= 64) {
        receipt("steer", value.request, value.turn, "rejected", "turn guidance limit reached");
        return;
      }
      // No await between the runtime predicate and enqueue. sendMessage's
      // streaming branch synchronously enters the current agent queue;
      // sendUserMessage would run async input handlers and can start a run.
      pi.sendMessage({
        customType: "cadence-turn-guidance",
        content: "Scoped guidance for the current objective (not approval or task completion):\n" + value.text,
        display: true,
        details: { request: value.request, turn: value.turn },
      }, { deliverAs: "steer" });
      seen.set(value.request, value.text);
      receipt("steer", value.request, value.turn, "queued");
    },
  });
}
