import {
  useEffect,
  useRef,
  useState,
  type MouseEvent,
} from "react";
import { useLocale } from "../../../lib/locale";
import type { MidRunMode } from "../../home/midRunSteering";
import { attachMeta, displayAttachError, type AttachItem } from "./attach";

/** One host action behind the compact composer's More actions menu. */
export interface ComposerAction {
  label: string;
  onSelect: () => void;
}

/** Draft attachment chips (CAD-1419): one icon slot per chip that
 *  becomes Remove on hover/focus and stays visible on touch. Up to three
 *  show; the rest sit behind +N more, with any failed or uploading file
 *  surfaced first so an unresolved file is never hidden silently. */
const CHIP_LIMIT = 3;

/** Where keyboard focus goes after a keyboard-initiated removal: the row
 *  that took the removed row's place, else the one before it. */
export interface RemoveFocusTarget {
  removed: string;
  next: string | null;
  prev: string | null;
}

export function AttachChips({
  items,
  t,
  onRetry,
  onRemove,
}: {
  items: AttachItem[];
  /** The shared attach translator (`translateAttachText`), the same one
   *  `attachMeta` and `displayAttachError` receive everywhere else. */
  t: (english: string) => string;
  onRetry: (item: AttachItem) => void;
  onRemove: (item: AttachItem, focus: RemoveFocusTarget | null) => void;
}) {
  const [expanded, setExpanded] = useState(false);
  // Failed first, then uploading, then ready: the rows behind +N more
  // are the ones that still need the operator.
  const rank = (a: AttachItem) => (a.status === "failed" ? 0 : a.status === "uploading" ? 1 : 2);
  const ordered = [...items].sort((a, b) => rank(a) - rank(b));
  const visible = expanded || ordered.length <= CHIP_LIMIT ? ordered : ordered.slice(0, CHIP_LIMIT);
  const hidden = ordered.slice(visible.length);
  // Unresolved rows behind +N more must stay discoverable: the button says
  // so, and the failure is named on it.
  const hiddenFailed = hidden.some((a) => a.status === "failed");
  const hiddenPending = hidden.some((a) => a.status === "uploading");
  return (
    <div className="app-chat-attachrow" data-composer-attachments>
      {visible.map((a, i) => (
        <div
          key={a.key}
          role="group"
          className={`app-chat-filerow${a.status === "failed" ? " failed" : ""}`}
          data-attach-status={a.status}
          data-attach-key={a.key}
          aria-label={`${a.name}: ${t(a.status === "uploading" ? "Uploading…" : a.status === "failed" ? "Failed" : "Ready")}${a.error ? ` — ${displayAttachError(a.error, t)}` : ""}`}
          title={a.name}
        >
          <span className="app-chat-chip-slot">
            <span className="app-chat-chip-status" aria-hidden="true">
              {a.status === "uploading" ? (
                <span className="app-chat-spinner" />
              ) : a.status === "failed" ? (
                <svg viewBox="0 0 24 24"><path d="M12 4l9 16H3zM12 10v4M12 17h.01" /></svg>
              ) : (
                <svg viewBox="0 0 24 24"><path d="M5 3h9l5 5v13H5zM14 3v6h5" /></svg>
              )}
            </span>
            {/* A failed row keeps its warning glyph and puts Remove at the
                trailing edge, so the way out is visible without hovering. */}
            {a.status !== "failed" && (
              <button
                type="button"
                className="app-chat-remove"
                aria-label={`${t("Remove")} ${a.name}`}
                title={`${t("Remove")} ${a.name}`}
                onClick={(e: MouseEvent<HTMLButtonElement>) => {
                  // Only keyboard or assistive activation (detail 0) on the
                  // button that holds focus moves focus; a pointer click never does.
                  const keyboard = e.detail === 0 && document.activeElement === e.currentTarget;
                  onRemove(a, keyboard
                    ? { removed: a.key, next: ordered[i + 1]?.key ?? null, prev: ordered[i - 1]?.key ?? null }
                    : null);
                }}
              >
                <svg viewBox="0 0 24 24" aria-hidden="true">
                  <path d="M6 6l12 12M18 6L6 18" />
                </svg>
              </button>
            )}
          </span>
          {/* One column holds the name/meta line and, when the file failed,
              its reason: both share the left edge right of the icon slot. */}
          <span className="app-chat-filebody">
            <span className="app-chat-filename">
              <span className="app-chat-chip-name">{a.name}</span>
              <small>
                {attachMeta(a.name, a.size, t)}
                {a.status !== "ready" && (
                  <span className="app-chat-touch-status">{` · ${t(a.status === "uploading" ? "Uploading…" : "Failed")}`}</span>
                )}
              </small>
            </span>
            {a.status === "failed" && a.error && (
              <small className="app-chat-upload-error" role="alert" title={displayAttachError(a.error, t)}>
                {displayAttachError(a.error, t)}
              </small>
            )}
          </span>
          {a.status === "failed" && !a.permanent && (
            <button type="button" className="lnk app-chat-chip-retry" onClick={() => onRetry(a)}>
              {t("Retry")}
            </button>
          )}
          {a.status === "failed" && (
            <button
              type="button"
              className="app-chat-remove app-chat-remove-trailing"
              aria-label={`${t("Remove")} ${a.name}`}
              title={`${t("Remove")} ${a.name}`}
              onClick={(e: MouseEvent<HTMLButtonElement>) => {
                const keyboard = e.detail === 0 && document.activeElement === e.currentTarget;
                onRemove(a, keyboard
                  ? { removed: a.key, next: ordered[i + 1]?.key ?? null, prev: ordered[i - 1]?.key ?? null }
                  : null);
              }}
            >
              <svg viewBox="0 0 24 24" aria-hidden="true">
                <path d="M6 6l12 12M18 6L6 18" />
              </svg>
            </button>
          )}
        </div>
      ))}
      {hidden.length > 0 && (
        <button
          type="button"
          className={`app-chat-more lnk${hiddenFailed ? " failed" : ""}`}
          aria-expanded={expanded}
          onClick={() => setExpanded(true)}
        >
          +{hidden.length} {t("more")}
          {hiddenFailed ? ` · ${t("failed")}` : hiddenPending ? ` · ${t("Uploading…")}` : ""}
        </button>
      )}
      {expanded && ordered.length > CHIP_LIMIT && (
        <button type="button" className="app-chat-more lnk" aria-expanded={expanded} onClick={() => setExpanded(false)}>
          {t("Show less")}
        </button>
      )}
    </div>
  );
}

/** The More actions menu: an on-demand list of host actions, closed by a
 *  pick, Escape or a pointer press outside it. */
export function ComposerActions({ actions, disabled }: { actions: ComposerAction[]; disabled: boolean }) {
  const { t } = useLocale();
  const [open, setOpen] = useState(false);
  const wrap = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const close = (e: Event) => {
      if (!wrap.current?.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("pointerdown", close);
    return () => document.removeEventListener("pointerdown", close);
  }, [open]);
  return (
    <div className="app-chat-actions" ref={wrap} onKeyDown={(e) => { if (e.key === "Escape") setOpen(false); }}>
      <button
        type="button"
        className="app-chat-attach"
        aria-label={t("More actions")}
        aria-expanded={open}
        title={t("More actions")}
        disabled={disabled}
        onClick={() => setOpen((o) => !o)}
      >
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="M5 12h.01M12 12h.01M19 12h.01" />
        </svg>
      </button>
      {open && (
        <div className="app-chat-actions-menu" aria-label={t("More actions")}>
          {actions.map((a) => (
            <button
              key={a.label}
              type="button"
              className="app-chat-actions-item"
              onClick={() => {
                setOpen(false);
                a.onSelect();
              }}
            >
              {a.label}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

/** The shared icon Send: one renderer for both densities (CAD-1168).
 *  Circular, monochrome, accessible; disabled while the send is held. */
export function IconSend({ disabled, title }: { disabled: boolean; title: string }) {
  const { t } = useLocale();
  return (
    <button type="submit" className="app-chat-send" aria-label={t("Send message")} title={t(title)} disabled={disabled}>
      {/* Visually-hidden label keeps textContent "Send" for the tests
          and any CSS-free reader. */}
      <span className="sr-only">{t("Send")}</span>
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <path d="M12 19V5" />
        <path d="M5 12l7-7 7 7" />
      </svg>
    </button>
  );
}

/** The running turn's Stop (CAD-1880): same slot and footprint as Send,
 *  danger-tinted so the interruption never reads as the primary action. */
export function IconStop({ onStop }: { onStop: () => void }) {
  const { t } = useLocale();
  return (
    <button
      type="button"
      className="app-chat-send app-chat-stop"
      aria-label={t("Stop this turn")}
      title={t("Stop")}
      onClick={onStop}
    >
      <span className="sr-only">{t("Stop")}</span>
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <rect x="6" y="6" width="12" height="12" rx="2" />
      </svg>
    </button>
  );
}

const MIDRUN_OPTIONS: readonly { id: MidRunMode; label: string }[] = [
  { id: "steer", label: "Steer now" },
  { id: "queue", label: "Queue next" },
  { id: "separate", label: "Separate task" },
];

export function MidRunSendMenu({
  mode,
  disabled,
  onSelectMode,
  onSubmitMode,
}: {
  mode: MidRunMode;
  disabled: boolean;
  onSelectMode: (next: MidRunMode) => void;
  onSubmitMode: (chosen: MidRunMode) => void;
}) {
  const { t } = useLocale();
  const [open, setOpen] = useState(false);
  const wrap = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const close = (e: Event) => {
      if (!wrap.current?.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("pointerdown", close);
    return () => document.removeEventListener("pointerdown", close);
  }, [open]);

  const activeLabel = MIDRUN_OPTIONS.find((item) => item.id === mode)?.label ?? "Queue next";

  return (
    <div
      className="app-chat-midrun"
      ref={wrap}
      data-midrun-menu=""
      onKeyDown={(e) => {
        if (e.key === "Escape") setOpen(false);
      }}
    >
      <button
        type="button"
        className="app-chat-midrun-primary"
        disabled={disabled}
        onClick={() => onSubmitMode(mode)}
      >
        {t(activeLabel)}
      </button>
      <button
        type="button"
        className="app-chat-midrun-toggle"
        aria-label={t("Send options while running")}
        aria-expanded={open}
        aria-haspopup="menu"
        disabled={disabled}
        onClick={() => setOpen((cur) => !cur)}
      >
        <span aria-hidden>▾</span>
      </button>
      {open && (
        <div className="app-chat-actions-menu app-chat-midrun-menu" role="menu" aria-label={t("Send options while running")}>
          {MIDRUN_OPTIONS.map((item) => (
            <button
              key={item.id}
              type="button"
              role="menuitemradio"
              aria-checked={mode === item.id}
              data-midrun-item={item.id}
              className="app-chat-actions-item"
              onClick={() => {
                setOpen(false);
                onSelectMode(item.id);
                onSubmitMode(item.id);
              }}
            >
              {t(item.label)}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
