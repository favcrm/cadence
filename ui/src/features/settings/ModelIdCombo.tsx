import { useEffect, useId, useMemo, useRef, useState } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import { InformationCircleIcon } from "@hugeicons/core-free-icons";
import { ago, fact } from "./modelDefaultsModel";
import type { AgentCatalog, AgentCatalogModel } from "../../lib/types";

export function HelpHint({ text, label = "About agent settings" }: { text: string; label?: string }) {
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const tooltip = useRef<HTMLDivElement>(null);
  const hideTimer = useRef<number | undefined>(undefined);
  const [open, setOpen] = useState(false);

  function hide() {
    window.clearTimeout(hideTimer.current);
    tooltip.current?.hidePopover();
  }

  function show() {
    window.clearTimeout(hideTimer.current);
    const button = trigger.current;
    const popup = tooltip.current;
    if (!button || !popup) return;
    popup.showPopover();
    const anchor = button.getBoundingClientRect();
    const bounds = popup.getBoundingClientRect();
    popup.style.left = `${Math.max(12, Math.min(anchor.left, window.innerWidth - bounds.width - 12))}px`;
    popup.style.top = `${anchor.bottom + 8 + bounds.height <= window.innerHeight - 12
      ? anchor.bottom + 8
      : Math.max(12, anchor.top - bounds.height - 8)}px`;
  }

  function leave() {
    window.clearTimeout(hideTimer.current);
    hideTimer.current = window.setTimeout(() => {
      if (!trigger.current?.matches(":focus") && !tooltip.current?.matches(":hover")) hide();
    }, 120);
  }

  useEffect(() => () => window.clearTimeout(hideTimer.current), []);

  useEffect(() => {
    if (!open) return;
    const dismiss = (event: globalThis.KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      hide();
    };
    document.addEventListener("keydown", dismiss, true);
    window.addEventListener("scroll", hide, true);
    window.addEventListener("resize", hide);
    return () => {
      document.removeEventListener("keydown", dismiss, true);
      window.removeEventListener("scroll", hide, true);
      window.removeEventListener("resize", hide);
    };
  }, [open]);

  return <span className="agent-help-wrap">
    <button ref={trigger} type="button" className="agent-help" aria-label={label} aria-describedby={id} aria-expanded={open}
      onFocus={show} onBlur={hide} onClick={show}
      onPointerEnter={(event) => { if (event.pointerType !== "touch") show(); }} onPointerLeave={leave}>
      <HugeiconsIcon icon={InformationCircleIcon} size={16} strokeWidth={1.7} aria-hidden="true" />
    </button>
    <div ref={tooltip} id={id} role="tooltip" popover="auto" className="agent-help-tooltip"
      onToggle={(event) => setOpen(event.newState === "open")}
      onPointerEnter={() => window.clearTimeout(hideTimer.current)} onPointerLeave={leave}>{text}</div>
  </span>;
}

export function ModelIdCombo({
  value,
  disabled,
  placeholder,
  catalog,
  knownIds,
  onValue,
  onPick,
}: {
  value: string;
  disabled: boolean;
  placeholder: string;
  catalog: AgentCatalog | undefined;
  knownIds: string[];
  onValue: (id: string) => void;
  onPick: (hit: AgentCatalogModel) => void;
}) {
  const [open, setOpen] = useState(false);
  const [cursor, setCursor] = useState(0);
  const matches = useMemo(() => {
    const query = value.trim().toLowerCase();
    return (catalog?.models ?? []).filter((item) => !query || item.id.toLowerCase().includes(query));
  }, [catalog, value]);
  const exact = (catalog?.models ?? []).find((item) => item.id === value.trim());
  const hint = exact
    ? `known to ${catalog?.source} · ${catalog ? ago(catalog.fetchedAt) : ""}`
    : value.trim()
      ? "not in the catalog — the id and details stay as typed"
      : `type an id, or pick one from ${catalog?.source || "the host catalog"}`;

  function close() {
    setOpen(false);
  }

  function pick(index: number) {
    const hit = matches[index];
    if (!hit) return;
    onPick(hit);
    close();
  }

  return (
    <div className="fld">
      <span className="slabel" id="agent-model-id-label">id</span>
      <HelpHint text={hint} label="About model IDs" />
      <div className="combo">
        <input
          className="field"
          role="combobox"
          aria-expanded={open}
          aria-autocomplete="list"
          aria-controls="agent-model-catalog"
          aria-labelledby="agent-model-id-label"
          value={value}
          disabled={disabled}
          placeholder={placeholder}
          autoComplete="off"
          spellCheck={false}
          onFocus={() => {
            setCursor(0);
            setOpen(true);
          }}
          onChange={(event) => {
            onValue(event.target.value);
            setCursor(0);
            setOpen(true);
          }}
          onKeyDown={(event) => {
            if (event.key === "ArrowDown" || event.key === "ArrowUp") {
              event.preventDefault();
              if (!open) {
                setOpen(true);
                return;
              }
              setCursor((current) => {
                const next = current + (event.key === "ArrowDown" ? 1 : -1);
                return Math.max(0, Math.min(matches.length - 1, next));
              });
            } else if (event.key === "Enter" && open) {
              event.preventDefault();
              pick(cursor);
            } else if (event.key === "Escape" && open) {
              event.preventDefault();
              event.stopPropagation();
              close();
            }
          }}
          onBlur={() => {
            window.setTimeout(close, 120);
          }}
        />
        {open && <div className="select-pop">
          <ul className="select-list" id="agent-model-catalog" role="listbox">
            {matches.length === 0 ? (
              <li className="select-empty">{catalog ? "no model matches" : "no catalog for this provider"}</li>
            ) : (
              matches.map((item, index) => (
                <li
                  key={item.id}
                  className="select-opt"
                  role="option"
                  data-active={String(index === cursor)}
                  aria-selected={item.id === value.trim()}
                  onMouseDown={(event) => {
                    event.preventDefault();
                    pick(index);
                  }}
                >
                  <span className="select-copy">
                    <span className="select-label">{item.id}</span>
                    <span className="select-hint">
                      {item.ctx} · out {item.out} · thinking {fact(item.thinking)} · images {fact(item.images)}
                    </span>
                  </span>
                  <span className="select-badge">{knownIds.includes(item.id) ? "added" : "new"}</span>
                </li>
              ))
            )}
          </ul>
        </div>}
      </div>
    </div>
  );
}
