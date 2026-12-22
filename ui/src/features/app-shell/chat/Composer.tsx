import { askBody, citesArtifact } from "../../canvas/askRefs";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type KeyboardEvent,
} from "react";
import type { ThreadRef } from "../../../lib/types";
import { useLocale } from "../../../lib/locale";
import { onPrivateSessionReset } from "../../../lib/privateSession";
import { useTextAssist } from "../../../lib/useTextAssist";
import { requestRoomTextAssist } from "../../../lib/textAssist";
import { parseSlash, SLASH_COMMANDS, slashMatches, WORKSPACE_SKILLS_COMMAND, type SlashCommand } from "../../home/master";
import type { MidRunMode } from "../../home/midRunSteering";
import WorkspaceSkillPicker from "../../home/WorkspaceSkillPicker";
import MentionPicker from "../../mentions/MentionPicker";
import { handleMentionKeyDown } from "../../mentions/candidates";
import {
  applyMention,
  filterMentionCandidates,
  findActiveMention,
  splitComposerHighlights,
  startsWithNote,
  type MentionCandidate,
} from "../../mentions/mentions";
import { unresolvedHint, unresolvedHintNotice, type AttachItem } from "./attach";
import {
  AttachChips,
  ComposerActions,
  IconSend,
  IconStop,
  type ComposerAction,
  type RemoveFocusTarget,
} from "./ComposerControls";
import {
  ComposerAttachButton,
  ComposerFooter,
  ComposerLibraryImageChip,
  ComposerRefsRow,
  ComposerSlashMenu,
} from "./ComposerOverlays";
import {
  LONG_TEXT_BYTES,
  normalizePastedFiles,
  type ComposerMidRunControls,
  type ComposerProps,
  type ComposerSend,
} from "./composerTypes";
import {
  addFiles,
  attachHold,
  attachItems as storedAttachItems,
  captureReady,
  composerDraftState,
  consumeSeed,
  onComposerFocusRequest,
  removeAttach,
  reserveDraft,
  retryAttach,
  setComposerContent,
  setComposerDraft,
  setComposerRefs,
  settleDraft,
  settleReady,
  subscribeAttach,
  subscribeDraft,
  removeLibraryImagePin,
} from "./composerStore";

/**
 * The ONE composer (CAD-1168): Home and every app pane render the same
 * input stack. It lives beside the other shared chat pieces
 * (Conversation, directives) rather than under `home/` because
 * `app-shell/chat` is the layer both surfaces already converge on —
 * Home keeps only the full-density extras passed in as props.
 *
 * The draft, its auto-grow and the IME-safe Enter/Shift+Enter behaviour
 * are owned here. Draft and attachment-queue lifetime are the caller's:
 * both are held in `composerStore` under a caller-chosen key, so a
 * remount (conversation switch, Home route change) restores them and an
 * in-flight upload keeps running while the composer is unmounted.
 *
 * Density changes layout, never access: both densities share the same
 * Attach picker/drop/chips and the same send-gating rules. `compact`
 * (app panes, the approved CAD-1168 mock) renders the bordered card,
 * icon Attach and the circular up-arrow Send; `full` (Home) keeps its
 * slash menu and ref chips beside the same controls.
 *
 * Send is withheld while any queued file is unresolved — uploading or
 * failed — so an operator's Enter can never silently drop a source
 * (the defect this slice repairs). A resolved send clears only the
 * rows it actually carried; failed rows stay for Retry/remove. An
 * upload that completes after its row was removed updates nothing.
 */
export type { AttachItem, ComposerAction, ComposerMidRunControls, ComposerProps, ComposerSend };

const prepareAttempts = new Map<string, string>();
onPrivateSessionReset(() => prepareAttempts.clear());
/** CAD-2422: per composer key, the long text already copied into an
 *  attachment row and that row, so the next send carries the row in its
 *  place while the text itself never leaves the box until it is sent. */
const pastedText = new Map<string, { text: string; itemKey: string }>();

export default function Composer({
  density,
  block,
  storeKey,
  seed,
  onCommand,
  commands,
  onSend,
  onSubmitted,
  refocusAfterSend,
  onReveal,
  textareaId,
  ariaLabel,
  placeholder,
  blockedPlaceholder = "Read-only · Sending is unavailable",
  preparing = false,
  preparingPlaceholder = "Preparing assistant…",
  blockKind = "readonly",
  className,
  formProps,
  attach = false,
  onNotice,
  originalUnresolved = false,
  onResolveOriginal,
  actions,
  prepareEdit,
  stop = null,
  midRun = null,
  onArrowUpEmpty,
  mentionCandidates,
  allowNote = false,
  showSilentToggle = false,
  silent = false,
  onSilentChange,
  allowEmptyWithAttachments = false,
  modelControls,
  textAssist = false,
  textAssistPurpose = "chat",
  textAssistRoomId,
}: ComposerProps) {
  const { t, locale } = useLocale();
  const compact = density === "compact";
  const disabled = !!block || preparing;
  const translateAttachText = t;
  const key = storeKey ?? "composer";
  // The draft cell is the ONE owner of text, refs, edit version and the
  // in-flight handoff reservation. The box renders this snapshot, so a
  // remount and a settlement can never leave a stale second copy.
  const subscribeDraftCell = useCallback((listener: () => void) => subscribeDraft(key, listener), [key]);
  const readDraftCell = useCallback(() => composerDraftState(key), [key]);
  const cell = useSyncExternalStore(subscribeDraftCell, readDraftCell);
  const draft = cell.text;
  const refs = cell.refs;
  const hasArtifactRef = citesArtifact(refs);
  const libraryImage = cell.libraryImage;
  const libraryPin = libraryImage?.state === "ready" ? libraryImage.pin : null;
  const setDraft = (next: string) => setComposerDraft(key, next);
  const setRefs = (next: ThreadRef[]) => setComposerRefs(key, next);
  // The queue lives in the store, keyed like the draft: a remount
  // restores it and an in-flight upload keeps running. `useSyncExternalStore`
  // re-renders this composer on every queue change.
  const subscribeQueue = useCallback((listener: () => void) => subscribeAttach(key, listener), [key]);
  const readQueue = useCallback(() => storedAttachItems(key), [key]);
  const attachItems = useSyncExternalStore(subscribeQueue, readQueue);
  const [dropping, setDropping] = useState(false);
  const [midRunMode, setMidRunMode] = useState<MidRunMode>("queue");
  const fileInput = useRef<HTMLInputElement>(null);
  // A keyboard removal waits here until its commit paints, so focus lands
  // on the surviving row's own Remove button (or the composer when none).
  const pendingFocus = useRef<RemoveFocusTarget | null>(null);
  useEffect(() => {
    const pending = pendingFocus.current;
    if (!pending) return;
    pendingFocus.current = null;
    // A no-op removal (the row was already gone) moves nothing.
    if (attachItems.some((a) => a.key === pending.removed)) return;
    const form = box.current?.form;
    const rowRemove = (k: string | null) => {
      if (k === null || !form) return null;
      const row = Array.from(form.querySelectorAll<HTMLElement>("[data-attach-key]")).find((el) => el.dataset.attachKey === k);
      return row?.querySelector<HTMLButtonElement>(".app-chat-remove") ?? null;
    };
    (rowRemove(pending.next) ?? rowRemove(pending.prev) ?? box.current)?.focus({ preventScroll: true });
  });
  const [hi, setHi] = useState(0);
  // Esc dismisses the menu for THIS verb text — the next keystroke
  // reopens it (or a cleared draft does).
  const [menuOffFor, setMenuOffFor] = useState<string | null>(null);
  const [skillsFor, setSkillsFor] = useState<string | null>(null);
  const [caret, setCaret] = useState<number>(0);
  const [mentionHi, setMentionHi] = useState<number>(0);
  const [mentionOffFor, setMentionOffFor] = useState<string | null>(null);
  const box = useRef<HTMLTextAreaElement>(null);
  const highlightMirror = useRef<HTMLDivElement>(null);
  const revealRef = useRef(onReveal);
  revealRef.current = onReveal;
  useLayoutEffect(() => {
    let frame: number | null = null;
    const off = onComposerFocusRequest((requestedKey) => {
      if (requestedKey !== key) return;
      revealRef.current?.();
      if (frame !== null) cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        frame = null;
        box.current?.focus();
      });
    });
    return () => {
      off();
      if (frame !== null) cancelAnimationFrame(frame);
    };
  }, [key]);
  useEffect(() => {
    if (seed && seed.n > 0 && consumeSeed(key, seed)) {
      setComposerContent(key, seed.text, seed.refs ?? []);
      if (!disabled) box.current?.focus();
    }
  }, [seed]);
  // The box can mount while its pane is hidden. Size it once visible and
  // whenever its available width changes, as well as when its text changes.
  const resizeBox = useCallback(() => {
    const el = box.current;
    if (!el || el.clientWidth === 0) return;
    const mirror = highlightMirror.current;
    el.style.height = "auto";
    if (mirror) mirror.style.height = "auto";
    el.style.height = `${Math.max(el.scrollHeight, mirror?.hasAttribute("data-text-assist") ? mirror.scrollHeight : 0)}px`;
    if (mirror) {
      mirror.style.height = el.style.height;
      mirror.scrollTop = el.scrollTop;
      mirror.scrollLeft = el.scrollLeft;
    }
  }, []);
  useEffect(() => {
    const el = box.current;
    // No observer where the API is missing; the initial measure above stays.
    if (!el || typeof ResizeObserver === "undefined") return;
    let width = el.clientWidth;
    const observer = new ResizeObserver(() => {
      if (el.clientWidth === width) return;
      width = el.clientWidth;
      resizeBox();
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [compact, resizeBox]);

  // Slash completion is a full-density extra (Home's commands); compact
  // mode routes slash verbs through onCommand without sending them
  // as ordinary chat.
  const skillsEnabled = !compact && commands?.includes(WORKSPACE_SKILLS_COMMAND);
  const browse = skillsEnabled ? /^\/skills(?:\n([\s\S]*))?$/i.exec(draft.trim()) : null;
  const skillPickerOpen = !disabled && browse !== null && draft === skillsFor;
  const menu = !compact && (onCommand !== undefined || skillsEnabled);
  const slash = menu ? parseSlash(draft) : null;
  const verbDraft = menu && draft.startsWith("/") && !draft.includes(" ") ? draft.slice(1) : null;
  const matches =
    !skillPickerOpen && verbDraft !== null && draft !== menuOffFor ? slashMatches(verbDraft.toLowerCase(), commands) : [];
  useEffect(() => setHi(0), [verbDraft]);
  const hiClamped = Math.min(hi, Math.max(0, matches.length - 1));

  const complete = (c: SlashCommand) => {
    setDraft(`/${c.name}${c.arg ? " " : ""}`);
    setMenuOffFor(null);
  };

  const activeMention =
    !compact &&
    !disabled &&
    !skillPickerOpen &&
    matches.length === 0 &&
    mentionCandidates &&
    mentionCandidates.length > 0
      ? findActiveMention(draft, caret)
      : null;
  const mentionSpanKey = activeMention ? `${activeMention.start}:${activeMention.query}` : null;
  const mentionMatches =
    activeMention && mentionCandidates && mentionSpanKey !== mentionOffFor
      ? filterMentionCandidates(mentionCandidates, activeMention.query)
      : [];
  const selectableMentionIndices = mentionMatches
    .map((candidate, index) => (candidate.active ? index : -1))
    .filter((index) => index >= 0);
  const mentionHiClamped =
    selectableMentionIndices.length === 0
      ? -1
      : selectableMentionIndices.includes(mentionHi)
        ? mentionHi
        : selectableMentionIndices[0]!;
  const assist = useTextAssist({
    editor: box,
    purpose: textAssistPurpose,
    scope: key,
    draft,
    request: textAssistRoomId
      ? (input, signal) => requestRoomTextAssist(textAssistRoomId, input, signal)
      : undefined,
    enabled: textAssist && !disabled && !silent && !activeMention && !skillPickerOpen &&
      !draft.trimStart().startsWith("/") && !refs.length && !attachItems.length && !libraryImage,
  });
  useEffect(() => {
    setMentionHi(0);
  }, [mentionSpanKey]);

  const completeMention = (candidate: MentionCandidate) => {
    if (!activeMention || !candidate.active) return;
    const applied = applyMention(draft, activeMention, candidate);
    setDraft(applied.text);
    setCaret(applied.caret);
    setMentionOffFor(null);
    requestAnimationFrame(() => {
      const el = box.current;
      if (!el) return;
      el.focus();
      el.setSelectionRange(applied.caret, applied.caret);
    });
  };

  // A command has gone: empty the box, which closes the menu, and keep focus.
  const finishCommand = () => {
    setDraft("");
    setMenuOffFor(null);
    if (refocusAfterSend) box.current?.focus();
  };

  // A bare refused verb is a typo, so the next keystroke replaces it instead of
  // joining it (`/nosuch/new`). Words after a verb are the person's to edit.
  const keepRefused = (arg: string) => {
    if (arg === "") box.current?.select();
  };
  const prepare = () => {
    const instructions = draft.trim();
    if (!prepareEdit || !libraryPin || !prepareEdit.sourceMediaTypes.includes(libraryPin.media_type) || disabled || !instructions) {
      onNotice?.("Preparing an edit is unavailable. Check the image and try again.");
      return;
    }
    if (new TextEncoder().encode(instructions).length > prepareEdit.maxBytes) {
      onNotice?.({ key: "Edit instructions are too long. Keep them within {bytes} bytes.", slots: { bytes: String(prepareEdit.maxBytes) } });
      return;
    }
    const reservation = reserveDraft(key);
    if (reservation === null) {
      onNotice?.("Still sending the previous message — wait for it to settle");
      return;
    }
    const input = { asset_id: libraryPin.asset_id, revision: libraryPin.revision, sha256: libraryPin.sha256, instructions };
    const fingerprint = JSON.stringify([key, prepareEdit.scope, input]);
    const requestId = prepareAttempts.get(fingerprint) ?? crypto.randomUUID();
    prepareAttempts.set(fingerprint, requestId);
    void prepareEdit.submit(input, requestId).then(() => {
      if (prepareAttempts.get(fingerprint) === requestId) prepareAttempts.delete(fingerprint);
      settleDraft(reservation, "prepare");
    }, () => settleDraft(reservation, false));
  };


  const submit = (modeOverride?: MidRunMode) => {
    const body = draft.trim();
    const hasReadyFiles = attachItems.some((item) => item.status === "ready" && item.id !== undefined);
    // `disabled` covers read-only, unavailable, and preparing states — the box and
    // Send are disabled and no submission leaves the composer.
    if ((!body && !(allowEmptyWithAttachments && hasReadyFiles)) || disabled) return;
    if (browse) {
      setSkillsFor(draft);
      setMenuOffFor(draft);
      return;
    }
    // An unresolved original submission owns this key: a new ordinary
    // submission is refused until the operator retries or discards it,
    // so the earlier intent can never be silently replaced. The newer
    // text, refs and files stay editable and are not discarded.
    if (originalUnresolved) {
      onNotice?.("The previous message was not sent — retry or discard it before sending again");
      onResolveOriginal?.();
      return;
    }
    if (libraryImage?.state === "pending") {
      onNotice?.("Wait for the image reference to attach, or remove it before sending");
      return;
    }
    // A queued file that is still uploading or that failed is never
    // silently dropped: the send waits until every row is ready or
    // removed, and the notice says exactly why.
    const hold = unresolvedHintNotice(attachHold(key));
    if (hold !== null) {
      onNotice?.(hold);
      return;
    }
    // CAD-2422: a message is never compacted or shortened on its way to the
    // model, so a very long one goes as a text file the assistant pages
    // through instead (`chat_attachment_read`). The first send copies the
    // text into an attachment row and stops; the text stays in the box, so a
    // failed or removed upload never loses it. Once that row is ready, the
    // next send carries the row with a short line instead of the text.
    let outgoing = body;
    const bodyBytes = new TextEncoder().encode(body).length;
    if (bodyBytes > LONG_TEXT_BYTES && !parseSlash(body)) {
      const kb = String(Math.ceil(bodyBytes / 1024));
      if (!attachEnabled) {
        onNotice?.({ key: "This message is too long to send ({kb} KB, the limit is 32 KB). Attach it as a text file instead.", slots: { kb } });
        return;
      }
      const pasted = pastedText.get(key);
      const row = pasted && storedAttachItems(key).some((item) => item.key === pasted.itemKey);
      if (pasted && row && pasted.text === body) {
        // The hold above already stopped a send while the row uploads or
        // failed, so the row is ready here.
        outgoing = t("Please read the attached text.");
      } else {
        // An edited text replaces its earlier copy rather than adding one.
        if (pasted && row) removeAttach(key, pasted.itemKey);
        const name = `pasted-text-${new Date().toISOString().replace(/[:.]/g, "-")}.txt`;
        addFiles(key, [new File([body], name, { type: "text/plain" })], attachDestination);
        const added = storedAttachItems(key).at(-1);
        if (added) pastedText.set(key, { text: body, itemKey: added.key });
        onNotice?.({ key: "The long text ({kb} KB) will be sent as {name}. Press Send again once it has uploaded; the text stays here until then.", slots: { kb, name } });
        return;
      }
    }
    const cmd = (showSilentToggle || allowNote) && startsWithNote(body) ? null : parseSlash(body);
    if (cmd && onCommand === undefined) {
      onSubmitted?.();
      // A verb that the host does not handle is not ordinary chat.
      onNotice?.({ key: 'Unsupported command "/{name}" — it was not sent', slots: { name: cmd.name } });
      return;
    } else if (cmd) {
      onSubmitted?.();
      if (onCommand?.(cmd.name, cmd.arg) !== false) finishCommand();
      else keepRefused(cmd.arg);
    } else {
      // Pin before a pending row paints, so a follow effect scrolls into view.
      onSubmitted?.();
      // Capture the ready rows by key+generation, not by file id: two
      // distinct rows can legitimately share a dedup id, and a later row
      // must survive this send's settlement.
      let ready: ReturnType<typeof captureReady>;
      try {
        ready = captureReady(key, attachEnabled ? attachDestination : undefined);
      } catch (e) {
        onNotice?.(e instanceof Error ? e.message : String(e));
        return;
      }
      // Reserve this key's original envelope before handing it off: a
      // second submit (double event, or a remount whose box still shows
      // the text) finds the reservation and is refused. The reservation
      // lives in the store, so it survives the unmount — and its handle
      // still finds the cell if the scope moves to the created
      // conversation while the handoff is in flight.
      const reservation = reserveDraft(key);
      if (reservation === null) {
        onNotice?.("Still sending the previous message — wait for it to settle");
        return;
      }
      // The whole envelope — original key, body, refs, ready files — is
      // handed to the destination's pending row before anything is
      // cleared. A rejected handoff releases the reservation and keeps
      // the draft, refs and files for an explicit retry.
      const deliver =
        stop !== null && midRun && !cmd
          ? (modeOverride ?? midRunMode) === "steer"
            ? midRun.onSteerNow
            : (modeOverride ?? midRunMode) === "separate"
              ? midRun.onSeparateTask
              : midRun.onQueueNext
          : onSend;
      let handoff: void | Promise<void>;
      try {
        handoff = deliver({
          // A cited artifact is expanded into the body: refs are stored for the
          // board, only the body reaches the agent.
          body: askBody(outgoing, refs),
          refs,
          // Only ready rows ride a send — gating above already withheld
          // it while anything unresolved remained.
          attachments: ready.ids,
          mediaRefs: libraryPin
            ? [{ asset_id: libraryPin.asset_id, revision: libraryPin.revision, sha256: libraryPin.sha256 }]
            : undefined,
        });
      } catch {
        // A synchronous handoff failure must release the reservation,
        // not wedge the composer behind a handoff that never settled.
        settleDraft(reservation, false);
        return;
      }
      const settle = (accepted: boolean) => {
        if (accepted && outgoing !== body) pastedText.delete(key);
        if (accepted) {
          // Remove exactly the rows this send carried; a failed row, a
          // file queued after the send's resolution, or a later distinct
          // row that shares the retained id stays put.
          settleReady(ready);
        }
        settleDraft(reservation, accepted);
        if (accepted && refocusAfterSend) box.current?.focus();
      };
      if (handoff && typeof (handoff as Promise<void>).then === "function") {
        void (handoff as Promise<void>).then(() => settle(true), () => settle(false));
      } else {
        settle(true);
      }
    }
  };
  const onKey = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229) return;
    if (
      activeMention &&
      handleMentionKeyDown(e, {
        matches: mentionMatches,
        selectableIndices: selectableMentionIndices,
        highlightedIndex: mentionHiClamped,
        onHighlight: setMentionHi,
        onSelect: completeMention,
        onDismiss: () => setMentionOffFor(mentionSpanKey),
      })
    ) {
      return;
    }
    if (matches.length) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setHi((h) => Math.min(h + 1, matches.length - 1));
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        setHi((h) => Math.max(h - 1, 0));
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        setMenuOffFor(draft);
        return;
      }
      if (e.key === "Tab") {
        e.preventDefault();
        complete(matches[hiClamped]);
        return;
      }
      if (e.key === "Enter" && !e.shiftKey) {
        e.preventDefault();
        // An exact verb submits; a prefix completes to the highlighted row.
        if (browse || (slash && SLASH_COMMANDS.some((c) => c.name === slash.name))) submit();
        else complete(matches[hiClamped]);
        return;
      }
    }
    if (assist.onKey(e, setDraft)) return;
    if (e.key === "ArrowUp" && !e.shiftKey && !e.altKey && !e.ctrlKey && !e.metaKey && draft === "" && !matches.length && !disabled) {
      if (onArrowUpEmpty?.()) {
        e.preventDefault();
        return;
      }
    }
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      submit();
    }
  };

  const attachEnabled = typeof attach === "boolean" ? attach : (attach?.enabled ?? false);
  const attachDestination = typeof attach === "object" ? attach?.destination : undefined;
  const addSelected = (files: Iterable<File>) => {
    if (attachEnabled) addFiles(key, files, attachDestination);
  };

  const attachChips =
    attachItems.length > 0 ? (
      <AttachChips
        items={attachItems}
        t={translateAttachText}
        onRetry={(item) => retryAttach(key, item.key)}
        onRemove={(item, focus) => {
          pendingFocus.current = focus;
          removeAttach(key, item.key);
        }}
      />
    ) : null;

  const textareaClass = compact
    ? "app-chat-box app-chat-textarea"
    : "app-chat-textarea w-full resize-none bg-transparent text-body text-ink-100 placeholder:text-ink-500 outline-none disabled:opacity-50 min-h-[2.75rem] max-h-40 overflow-y-auto";

  const highlightSpans = useMemo(
    () =>
      splitComposerHighlights(draft, {
        candidates: mentionCandidates,
        highlightCommand:
          commands && commands.length > 0 ? true : allowNote || showSilentToggle ? "note" : false,
      }),
    [draft, mentionCandidates, commands, allowNote, showSilentToggle],
  );
  const hasHighlights = !disabled && highlightSpans.some((s) => s.kind !== "text");
  const showMirror = hasHighlights || assist.suffix !== "";

  const syncHighlightScroll = useCallback(() => {
    if (!highlightMirror.current || !box.current) return;
    highlightMirror.current.scrollTop = box.current.scrollTop;
    highlightMirror.current.scrollLeft = box.current.scrollLeft;
  }, []);

  useLayoutEffect(() => {
    resizeBox();
  }, [draft, showMirror, assist.suffix, disabled, preparingPlaceholder, blockedPlaceholder, placeholder, compact, t, hasArtifactRef, resizeBox]);

  const boxEl = (
    <>
    {libraryImage ? (
      <ComposerLibraryImageChip
        pin={libraryPin}
        disabled={disabled}
        onRemove={() => removeLibraryImagePin(key, libraryImage)}
        t={t}
      />
    ) : null}
    <div className="composer-input-wrap" data-has-hl={showMirror ? "" : undefined}>
      {showMirror && (
        <div
          ref={highlightMirror}
          className={`${textareaClass} composer-hl-mirror`}
          data-text-assist={assist.suffix ? "" : undefined}
          aria-hidden="true"
        >
          {highlightSpans.map((span, idx) =>
            span.kind === "text" ? (
              span.text
            ) : (
              <span key={idx} className="composer-hl-tok" data-kind={span.kind}>
                {span.text}
              </span>
            ),
          )}
          {draft.endsWith("\n") ? "\u200b" : null}
          {assist.suffix && <span ref={assist.ghost} className="text-assist-ghost">{assist.suffix}</span>}
        </div>
      )}
      {assist.suffix && <span className="sr-only" role="status">
        {locale === "zh-TW" ? "建議文字：" : "Suggested text: "}{assist.suffix}
      </span>}
      <textarea
        ref={box}
        id={textareaId}
        value={draft}
        {...assist.inputProps}
        onChange={(e) => {
          assist.edited(e);
          setSkillsFor(null);
          setMentionOffFor(null);
          setCaret(e.target.selectionStart ?? e.target.value.length);
          setDraft(e.target.value);
        }}
        onClick={(e) => setCaret(e.currentTarget.selectionStart ?? e.currentTarget.value.length)}
        onKeyUp={(e) => setCaret(e.currentTarget.selectionStart ?? e.currentTarget.value.length)}
        onSelect={(e) => {
          assist.inputProps.onSelect(e);
          setCaret(e.currentTarget.selectionStart ?? e.currentTarget.value.length);
        }}
        onScroll={syncHighlightScroll}
        onKeyDown={onKey}
        onPaste={(e) => {
          if (disabled || !attachEnabled || !e.clipboardData) return;
          const files =
            e.clipboardData.files.length > 0
              ? Array.from(e.clipboardData.files)
              : Array.from(e.clipboardData.items ?? [])
                  .filter((item) => item.kind === "file")
                  .map((item) => item.getAsFile())
                  .filter((file): file is File => file !== null);
          if (files.length === 0) return;
          e.preventDefault();
          addSelected(normalizePastedFiles(files));
        }}
        rows={1}
        disabled={disabled}
        placeholder={t(preparing ? preparingPlaceholder : block ? blockedPlaceholder : hasArtifactRef ? "Say what to change…" : (placeholder ?? ""))}
        aria-label={t(ariaLabel ?? "Message to Assistant")}
        aria-expanded={matches.length > 0 || mentionMatches.length > 0 || undefined}
        className={textareaClass}
      />
    </div>
    </>
  );

  const attachInput = attachEnabled ? (
    <input
      ref={fileInput}
      type="file"
      multiple
      className="sr-only"
      aria-hidden="true"
      tabIndex={-1}
      onChange={(e) => {
        addSelected(Array.from(e.target.files ?? []));
        e.target.value = "";
      }}
    />
  ) : null;
  const attachControl = () => (
    <ComposerAttachButton
      attach={attach}
      attachEnabled={attachEnabled}
      disabled={disabled}
      onPick={() => fileInput.current?.click()}
      t={t}
    />
  );
  const sendHeld = unresolvedHint(attachHold(key), translateAttachText);
  // A reservation from a previous submit (even one made before a
  // remount) keeps Send off until its settlement releases it. An
  // unresolved original submission holds Send too, until its explicit
  // Retry or Discard.
  const reserved = cell.reserved;
  const imagePending = libraryImage?.state === "pending";
  const hasReadyAttachments = attachItems.some((item) => item.status === "ready" && item.id !== undefined);
  const sendBlocked = disabled || (!draft.trim() && !(allowEmptyWithAttachments && hasReadyAttachments)) || (!browse && (sendHeld !== null || reserved || originalUnresolved || imagePending));
  const sendTitle = browse ? "Run command" : imagePending ? "Attaching image reference…" : sendHeld ?? (reserved ? "Sending…" : originalUnresolved ? "Retry or discard the previous message first" : null);

  // Drop handling is scoped to the composer surface itself — the same
  // selection path and limits as the picker; a drag that only crosses
  // the composer never navigates or uploads elsewhere.
  const dropProps = attachEnabled
    ? {
        onDragOver: (e: React.DragEvent) => {
          if (disabled) return;
          if (e.dataTransfer.types.includes("Files")) {
            e.preventDefault();
            setDropping(true);
          }
        },
        onDragLeave: (e: React.DragEvent) => {
          if (e.currentTarget.contains(e.relatedTarget as Node)) return;
          setDropping(false);
        },
        onDrop: (e: React.DragEvent) => {
          setDropping(false);
          if (disabled) return;
          if (e.dataTransfer.files.length > 0) {
            e.preventDefault();
            addSelected(Array.from(e.dataTransfer.files));
          }
        },
      }
    : {};

  const refsRow = <ComposerRefsRow refs={refs} onRemove={(r) => setRefs(refs.filter((x) => x !== r))} t={t} />;

  if (compact) {
    return (
      <form noValidate
        className={className}
        {...formProps}
        data-dropping={dropping || undefined}
        {...dropProps}
        onSubmit={(e) => {
          e.preventDefault();
          submit();
        }}
      >
        {refsRow}
        {attachChips}
        <div className="app-chat-composer" data-density="compact">
          {textareaId && (
            <label className="sr-only" htmlFor={textareaId}>
              {t(ariaLabel ?? "Message to Assistant")}
            </label>
          )}
          {boxEl}
          <div className="app-chat-composer-tools">
            {attachInput}
            {attachControl()}
            {modelControls}
            {actions && actions.length > 0 && <ComposerActions actions={actions} disabled={disabled} />}
            {prepareEdit && libraryPin && (
              prepareEdit.sourceMediaTypes.includes(libraryPin.media_type)
                ? <button type="button" className="lnk text-label min-h-8 px-2" disabled={disabled || reserved || !draft.trim()} onClick={prepare}>{t("Prepare edit")}</button>
                : <span className="text-micro text-ink-400 px-2" role="status" data-prepare-unsupported={libraryPin.media_type}>
                    {t("Image edit unavailable for {type} images.").replace("{type}", libraryPin.media_type.replace(/^image\//, "").toUpperCase())}
                  </span>
            )}
            {stop ? <IconStop onStop={stop.onStop} /> : <IconSend disabled={sendBlocked} title={t(sendTitle ?? "Send")} />}
          </div>
        </div>
      </form>
    );
  }

  return (
    <form noValidate
      className={className}
      data-preparing={preparing ? "" : undefined}
      data-blocked={!preparing && block ? "" : undefined}
      data-dropping={dropping || undefined}
      {...formProps}
      {...dropProps}
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
    >
      {!preparing && block && blockKind === "readonly" && (
        <div className="text-label text-ink-300 mb-2 font-medium">{t("Read-only conversation")}</div>
      )}
      {skillPickerOpen && (
        <WorkspaceSkillPicker
          onSelect={(name) => {
            setDraft(`/skill:${name} ${browse[1] ?? ""}`);
            setSkillsFor(null);
            box.current?.focus();
          }}
          onClose={(restoreFocus) => {
            setSkillsFor(null);
            if (restoreFocus) box.current?.focus();
          }}
        />
      )}
      <ComposerSlashMenu
        matches={matches}
        highlighted={hiClamped}
        onHighlight={setHi}
        onSelect={complete}
        t={t}
      />
      {mentionMatches.length > 0 && (
        <MentionPicker
          candidates={mentionMatches}
          highlighted={mentionHiClamped}
          onHighlight={setMentionHi}
          onSelect={completeMention}
        />
      )}
      {refsRow}
      {attachChips}
      {boxEl}
      <ComposerFooter
        attachInput={attachInput}
        attach={attach}
        attachEnabled={attachEnabled}
        disabled={disabled}
        onPickAttach={() => fileInput.current?.click()}
        modelControls={modelControls}
        showSilentToggle={showSilentToggle}
        silent={silent}
        onSilentChange={onSilentChange}
        preparing={preparing}
        block={block}
        midRun={midRun}
        stop={stop}
        hasDraftText={draft.trim().length > 0}
        midRunMode={midRunMode}
        onSelectMidRunMode={setMidRunMode}
        onSubmitMidRunMode={(chosen) => submit(chosen)}
        sendBlocked={sendBlocked}
        sendTitle={sendTitle}
        hasSlash={Boolean(slash)}
        t={t}
      />
    </form>
  );
}
