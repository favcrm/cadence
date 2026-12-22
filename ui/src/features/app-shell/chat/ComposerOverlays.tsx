import type { ReactNode } from "react";
import { askLabel } from "../../canvas/askRefs";
import type { ThreadRef } from "../../../lib/types";
import type { SlashCommand } from "../../home/master";
import type { MidRunMode } from "../../home/midRunSteering";
import { IconSend, IconStop, MidRunSendMenu } from "./ComposerControls";
import type { ComposerMidRunControls, ComposerProps } from "./composerTypes";

export function ComposerRefsRow({
  refs,
  onRemove,
  t,
}: {
  refs: ThreadRef[];
  onRemove: (ref: ThreadRef) => void;
  t: (english: string) => string;
}) {
  if (refs.length === 0) return null;
  return (
    <div className="refsrow" aria-label={t("cited rows")} data-composer-refs>
      <span className="text-micro text-ink-500">{t("re:")}</span>
      {refs.map((r) => (
        <button
          key={`${r.kind}:${r.id}`}
          type="button"
          className="refchip num"
          title={`${t("remove the")} ${r.kind}:${r.id} ${t("reference")}`}
          onClick={() => onRemove(r)}
        >
          {askLabel(r)} <span aria-hidden>×</span>
        </button>
      ))}
    </div>
  );
}

export function ComposerSlashMenu({
  matches,
  highlighted,
  onHighlight,
  onSelect,
  t,
}: {
  matches: readonly SlashCommand[];
  highlighted: number;
  onHighlight: (index: number) => void;
  onSelect: (command: SlashCommand) => void;
  t: (english: string) => string;
}) {
  if (matches.length === 0) return null;
  return (
    <ul className="slashmenu" role="listbox" aria-label={t("slash commands")}>
      {matches.map((c, i) => (
        <li key={c.name} role="option" aria-selected={i === highlighted}>
          <button
            type="button"
            className={`slashrow${i === highlighted ? " on" : ""}`}
            onMouseEnter={() => onHighlight(i)}
            onClick={() => onSelect(c)}
          >
            <span className="num text-accent shrink-0">/{c.name}</span>
            {c.arg && <span className="num text-ink-500 shrink-0">{c.arg}</span>}
            <span className="flex-1 min-w-0 truncate text-ink-500 text-left">{t(c.blurb)}</span>
            <span
              className={`chip shrink-0 ${
                c.kind === "read"
                  ? "bg-ink-800 text-ink-500"
                  : c.kind === "set"
                    ? "bg-info/10 text-info"
                    : "bg-warn/10 text-warn"
              }`}
            >
              {t(c.kind)}
            </span>
          </button>
        </li>
      ))}
    </ul>
  );
}

export function ComposerLibraryImageChip({
  pin,
  disabled,
  onRemove,
  t,
}: {
  pin: { preview: string; title: string } | null;
  disabled: boolean;
  onRemove: () => void;
  t: (english: string) => string;
}) {
  return (
    <div className="col-span-full flex items-center gap-2 text-label mb-2" data-library-image-chip="">
      {pin ? (
        <>
          <img src={pin.preview} alt="" width={40} height={40} className="size-10 rounded object-cover" />
          <span className="min-w-0 truncate">{pin.title}</span>
        </>
      ) : (
        <span role="status">{t("Attaching image reference…")}</span>
      )}
      <button type="button" className="lnk" disabled={disabled} onClick={onRemove}>
        {t("Remove")}
      </button>
    </div>
  );
}

export function ComposerAttachButton({
  attach,
  attachEnabled,
  disabled,
  onPick,
  t,
}: {
  attach: ComposerProps["attach"];
  attachEnabled: boolean;
  disabled: boolean;
  onPick: () => void;
  t: (english: string) => string;
}) {
  if (!attach) return null;
  return (
    <button
      type="button"
      className="app-chat-attach"
      aria-label={attachEnabled ? t("Attach files") : `${t("Attach files unavailable")}: ${typeof attach === "object" ? attach.reason : t("unavailable")}`}
      title={attachEnabled
        ? t("Attach files (text or PDF 10 MiB, video 20 MiB)")
        : typeof attach === "object" ? attach.reason : t("Attach is unavailable")}
      disabled={disabled || !attachEnabled}
      onClick={onPick}
    >
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <path d="M21 12.5l-8.5 8.5a5.5 5.5 0 01-7.8-7.8l9-9a3.67 3.67 0 015.2 5.2l-8.5 8.5a1.83 1.83 0 01-2.6-2.6l7.8-7.8" />
      </svg>
    </button>
  );
}

export function ComposerFooter({
  attachInput,
  attach,
  attachEnabled,
  disabled,
  onPickAttach,
  modelControls,
  showSilentToggle,
  silent,
  onSilentChange,
  preparing,
  block,
  midRun,
  stop,
  hasDraftText,
  midRunMode,
  onSelectMidRunMode,
  onSubmitMidRunMode,
  sendBlocked,
  sendTitle,
  hasSlash,
  t,
}: {
  attachInput: ReactNode;
  attach: ComposerProps["attach"];
  attachEnabled: boolean;
  disabled: boolean;
  onPickAttach: () => void;
  modelControls?: ReactNode;
  showSilentToggle: boolean;
  silent: boolean;
  onSilentChange?: (next: boolean) => void;
  preparing: boolean;
  block: string | null;
  midRun: ComposerMidRunControls | null;
  stop: ComposerProps["stop"];
  hasDraftText: boolean;
  midRunMode: MidRunMode;
  onSelectMidRunMode: (next: MidRunMode) => void;
  onSubmitMidRunMode: (chosen: MidRunMode) => void;
  sendBlocked: boolean;
  sendTitle: string | null;
  hasSlash: boolean;
  t: (english: string) => string;
}) {
  return (
    /* CAD-2792: clean footer row — attach, model & effort pills, optional /note toggle (Channels only), then send. */
    <div className="composer-foot" data-composer-foot="">
      {attachInput}
      <ComposerAttachButton
        attach={attach}
        attachEnabled={attachEnabled}
        disabled={disabled}
        onPick={onPickAttach}
        t={t}
      />
      {modelControls}
      {showSilentToggle && onSilentChange && (
        <button
          type="button"
          className="composer-silent-toggle"
          aria-pressed={silent}
          disabled={disabled}
          title={t("Silent note — post without notifying members or waking agents")}
          onClick={() => onSilentChange(!silent)}
        >
          <span>/note</span>
        </button>
      )}
      {/* A held send's reason is on the failed file's own row; this
          line is only for a blocked (read-only or unavailable) composer. */}
      {!preparing && block ? (
        <p className="text-micro text-ink-500 min-w-0 flex-1 break-words" data-composer-block="">
          {t(block)}
        </p>
      ) : midRun && (midRun.queuedCount ?? 0) > 0 ? (
        <div className="flex items-center gap-1.5 text-micro text-ink-400 flex-1 min-w-0" data-midrun-queue-badge="">
          <span className="truncate num">
            {midRun.queuedCount} {t("Queued for next turn")}
          </span>
          {midRun.onClearQueue && (
            <button
              type="button"
              className="lnk text-ink-500 hover:text-ink-200 shrink-0"
              onClick={midRun.onClearQueue}
              aria-label={t("Clear queue")}
            >
              ×
            </button>
          )}
        </div>
      ) : (
        <span className="flex-1" />
      )}
      {stop ? (
        <div className="flex items-center gap-1.5 shrink-0">
          {midRun && hasDraftText && (
            <MidRunSendMenu
              mode={midRunMode}
              disabled={sendBlocked}
              onSelectMode={onSelectMidRunMode}
              onSubmitMode={onSubmitMidRunMode}
            />
          )}
          <IconStop onStop={stop.onStop} />
        </div>
      ) : (
        <IconSend disabled={sendBlocked} title={t(sendTitle ?? (hasSlash ? "Run command" : "Send"))} />
      )}
    </div>
  );
}
