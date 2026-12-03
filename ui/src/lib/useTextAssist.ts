import { useCallback, useLayoutEffect, useRef, useState, useSyncExternalStore, type ChangeEvent, type KeyboardEvent, type RefObject } from "react";
import { useLocale } from "./locale";
import { requestTextAssist, subscribeTextAssist, textAssistAvailable, type TextAssistPurpose } from "./textAssist";

const PAUSE_MS = 250;
const MAX_DRAFT = 2000;
const off = () => false;
const likelyCredential = /-----BEGIN [A-Z ]*PRIVATE KEY-----|\b(?:sk-(?:or-v1-|proj-)?|gh[pousr]_|AKIA)[a-zA-Z0-9_-]{12,}|\b(?:password|token|secret|api[ _-]?key)\s*[:=]\s*\S/i;

interface Options {
  editor: RefObject<HTMLTextAreaElement | null>;
  purpose: TextAssistPurpose;
  scope: string;
  draft: string;
  enabled: boolean;
  maxLength?: number;
  invalidationKey?: unknown;
  getContext?(signal: AbortSignal): Promise<{
    action_token: string;
    context: { kind: "whatsapp_thread"; provider: "linked" | "official"; conversation_id: string; message_revision: string };
    current(signal: AbortSignal): Promise<boolean>;
  } | null>;
}

const atEnd = (editor: HTMLTextAreaElement, draft: string) =>
  editor.value === draft && editor.selectionStart === draft.length && editor.selectionEnd === draft.length;

export function useTextAssist({ editor, purpose, scope, draft, enabled, maxLength, getContext, invalidationKey }: Options) {
  const { locale } = useLocale();
  const canRequest = useCallback(() => textAssistAvailable(purpose), [purpose]);
  const available = useSyncExternalStore(subscribeTextAssist, canRequest, off);
  const [focused, setFocused] = useState(false);
  const [composing, setComposing] = useState(false);
  const [editedDraft, setEditedDraft] = useState<{ draft: string; scope: string } | null>(null);
  const [candidate, setCandidate] = useState<{ draft: string; scope: string; text: string; signal: AbortSignal; invalidationKey: unknown; current?: (signal: AbortSignal) => Promise<boolean> } | null>(null);
  const controller = useRef<AbortController | null>(null);
  const contextRef = useRef(getContext);
  contextRef.current = getContext;
  const active = enabled && available && focused && !composing;
  const suffix = active && candidate?.scope === scope && candidate.draft === draft && candidate.invalidationKey === invalidationKey && !candidate.signal.aborted ? candidate.text : "";

  function invalidate(): void {
    controller.current?.abort();
    setCandidate(null);
  }

  const edited = (event: ChangeEvent<HTMLTextAreaElement>) => {
    invalidate();
    if (!available) return;
    const input = event.nativeEvent as InputEvent;
    if (input.isComposing || input.inputType === "insertFromPaste") {
      setEditedDraft(null);
      return;
    }
    setEditedDraft({ scope, draft: event.currentTarget.value });
  };

  useLayoutEffect(() => {
    const editedHere = editedDraft?.scope === scope && editedDraft.draft === draft;
    if (!active || draft.length > MAX_DRAFT || likelyCredential.test(draft) ||
        (purpose === "chat" ? !editedHere || draft.trim().length < 4 : !editedHere && draft !== "")) return;
    const input = editor.current;
    if (!input || !atEnd(input, draft) || input.ownerDocument.activeElement !== input) return;
    const request = new AbortController();
    controller.current = request;
    const { signal } = request;
    const stillCurrent = () => !signal.aborted && editor.current === input &&
      input.ownerDocument.activeElement === input && atEnd(input, draft);
    const timer = setTimeout(() => {
      void (async () => {
        if (!stillCurrent()) return;
        const prepared = purpose === "chat" ? null : await contextRef.current?.(signal);
        if (!stillCurrent() || (purpose !== "chat" && !prepared)) return;
        const result = await requestTextAssist({ purpose, request_id: crypto.randomUUID(), draft,
          ...(prepared ? { action_token: prepared.action_token, context: prepared.context } : {}), locale: locale === "zh-TW" ? "zh-HK" : "en" }, signal);
        if (!stillCurrent() || !result || (maxLength !== undefined && draft.length + result.completion.length > maxLength) ||
            (prepared && !await prepared.current(signal)) || !stillCurrent()) return;
        setCandidate({ scope, draft, text: result.completion, signal, invalidationKey, current: prepared?.current });
      })().catch(() => {});
    }, PAUSE_MS);
    return () => {
      clearTimeout(timer);
      request.abort();
      if (controller.current === request) controller.current = null;
    };
  }, [active, draft, editedDraft, editor, locale, maxLength, purpose, scope, invalidationKey]);

  const onKey = (event: KeyboardEvent<HTMLTextAreaElement>, onAccept: (next: string) => void): boolean => {
    if (event.defaultPrevented || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229 ||
        event.shiftKey || event.altKey || event.ctrlKey || event.metaKey) return false;
    if (event.key === "Escape") {
      const visible = !!suffix;
      invalidate();
      if (visible) {
        event.preventDefault();
        event.stopPropagation();
      }
      return visible;
    }
    if (event.key !== "Tab" || !suffix || !atEnd(event.currentTarget, draft)) return false;
    event.preventDefault();
    const accepted = candidate!;
    const input = event.currentTarget;
    if (accepted.current) {
      setCandidate(null);
      void accepted.current(accepted.signal).then(current => {
        if (!current || accepted.signal.aborted || input.ownerDocument.activeElement !== input || !atEnd(input, draft)) return;
        invalidate();
        setEditedDraft(null);
        onAccept(draft + accepted.text);
      }).catch(() => {});
    } else {
      invalidate();
      setEditedDraft(null);
      onAccept(draft + suffix);
    }
    return true;
  };

  return { suffix, edited, onKey, inputProps: {
    onFocus: () => { setFocused(true); },
    onBlur: () => { invalidate(); setFocused(false); setEditedDraft(null); },
    onSelect: (event: { currentTarget: HTMLTextAreaElement }) => {
      if (!atEnd(event.currentTarget, event.currentTarget.value)) invalidate();
    },
    onCompositionStart: () => { invalidate(); setComposing(true); setEditedDraft(null); },
    onCompositionEnd: () => setComposing(false),
  } };
}
