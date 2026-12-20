import {
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import { useTranslate } from "../lib/localeText";
import { IconCheck, IconChevron } from "./icons";
import {
  closedSelect,
  filterOptions,
  flipPlacement,
  openSelect,
  optionBadgeText,
  reduceOutside,
  reducePick,
  reduceQuery,
  reduceSelectKey,
  showsSearch,
  type SelectModel,
  type SelectOption,
} from "./selectLogic";

export type { SelectOption };

export type SelectProps = {
  value: string;
  /** Commits the option's `value` string. */
  onChange: (value: string) => void;
  options: SelectOption[];
  /** Selected values for multi-select usage (renders checkmarks/aria-selected for all picks). */
  selectedValues?: readonly string[];
  /** Keep the dropdown open and preserve search focus after picking an item. */
  keepOpenOnPick?: boolean;
  /** Notifies the parent when the search box query changes (e.g. server-backed search). */
  onSearchChange?: (query: string) => void;
  /** Observe actual open/close transitions, including keyboard and outside dismissal. */
  onOpenChange?: (open: boolean) => void;
  loading?: boolean;
  emptyText?: string;
  placeholder?: string;
  /** Force the search field. It also appears on its own above 8 options. */
  searchable?: boolean;
  disabled?: boolean;
  id?: string;
  /** `sm` is 1.75rem, `md` is 2rem — the same scale as Button. */
  size?: "sm" | "md";
  full?: boolean;
  className?: string;
  title?: string;
  "aria-label"?: string;
  /** Forwarded to the trigger, so a labelled field can mark it invalid
   *  (`Field`'s control props) and point it at its hint and error. */
  "aria-invalid"?: boolean;
  "aria-describedby"?: string;
};

/**
 * Select-only combobox: a button trigger plus a portaled listbox.
 * Keyboard: Up/Down/Home/End move, Enter/Space pick, Escape closes,
 * and a typed prefix jumps (unless the search field is showing).
 */
export function Select({
  value,
  onChange,
  options,
  selectedValues,
  keepOpenOnPick = false,
  onSearchChange,
  onOpenChange,
  loading = false,
  emptyText,
  placeholder,
  searchable,
  disabled,
  id,
  size = "md",
  full,
  className,
  title,
  ...rest
}: SelectProps) {
  const t = useTranslate();
  const ariaLabel = rest["aria-label"];
  const ariaInvalid = rest["aria-invalid"];
  const ariaDescribedBy = rest["aria-describedby"];
  const reactId = useId();
  const base = id ?? reactId;
  const listId = `${base}-listbox`;
  const [model, setModel] = useState<SelectModel>(closedSelect);
  const modelRef = useRef(model);
  modelRef.current = model;
  const triggerRef = useRef<HTMLButtonElement>(null);
  const popRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const keyClick = useRef(false);
  // Set when a close should return focus to the trigger after the portal
  // unmounts. Tab leaves it clear so the browser can move to the next control.
  const restoreTrigger = useRef(false);
  const searchOn = showsSearch(options, searchable);
  const list = filterOptions(options, searchOn ? model.query : "");
  const selected = options.find((option) => option.value === value);
  const activeId = model.open && model.active >= 0 ? `${base}-opt-${model.active}` : undefined;

  const apply = (nextModel: SelectModel) => {
    const queryChanged = nextModel.query !== modelRef.current.query;
    const openChanged = nextModel.open !== modelRef.current.open;
    modelRef.current = nextModel;
    setModel(nextModel);
    if (queryChanged) onSearchChange?.(nextModel.query);
    if (openChanged) onOpenChange?.(nextModel.open);
  };

  const finish = (pick: string | null, nextModel: SelectModel, restore: boolean) => {
    const wasOpen = modelRef.current.open;
    apply(nextModel);
    if (pick !== null) {
      onChange(pick);
      if (keepOpenOnPick && nextModel.open && searchOn) {
        searchRef.current?.focus();
      }
    }
    if (restore && wasOpen && !nextModel.open) restoreTrigger.current = true;
  };

  const onListKey = (event: ReactKeyboardEvent) => {
    if (disabled) return;
    const current = modelRef.current;
    const result = reduceSelectKey(
      current,
      options,
      searchOn,
      value,
      event.key,
      Date.now(),
      {
        meta: event.metaKey,
        ctrl: event.ctrlKey,
        alt: event.altKey,
      },
      keepOpenOnPick,
    );
    if (result.prevent) event.preventDefault();
    // Escape that closes the open list belongs to the list: a drawer or dialog
    // listening above (DrawerShell on the window) must not close as well.
    if (event.key === "Escape" && current.open) event.stopPropagation();
    if (result.model !== current || result.pick !== null) {
      const closing = current.open && !result.model.open;
      finish(result.pick, result.model, closing && event.key !== "Tab");
    }
  };

  useLayoutEffect(() => {
    if (model.open || !restoreTrigger.current) return;
    restoreTrigger.current = false;
    triggerRef.current?.focus();
  }, [model.open]);

  useEffect(() => {
    if (disabled && modelRef.current.open) finish(null, closedSelect(), false);
  }, [disabled]);

  useEffect(() => {
    if (!model.open) return;
    const onPointer = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (triggerRef.current?.contains(target) || popRef.current?.contains(target)) return;
      finish(null, reduceOutside(modelRef.current), true);
    };
    document.addEventListener("pointerdown", onPointer);
    return () => document.removeEventListener("pointerdown", onPointer);
  }, [model.open]);

  useEffect(() => {
    if (!model.open || !searchOn) return;
    searchRef.current?.focus();
  }, [model.open, searchOn]);

  useEffect(() => {
    if (!model.open || model.active < 0) return;
    document.getElementById(`${base}-opt-${model.active}`)?.scrollIntoView({ block: "nearest" });
  }, [model.open, model.active, base]);

  useLayoutEffect(() => {
    if (!model.open) return;
    const place = () => {
      const trigger = triggerRef.current;
      const pop = popRef.current;
      if (!trigger || !pop) return;
      const rect = trigger.getBoundingClientRect();
      const gap = 4;
      // The popup is never narrower than its trigger, nor wider than the viewport minus an 8px gutter.
      const width = Math.min(Math.max(rect.width, 160), window.innerWidth - 16);
      const placement = flipPlacement(rect, pop.offsetHeight, window.innerHeight, gap);
      let left = rect.left;
      const maxLeft = window.innerWidth - width - 8;
      if (left > maxLeft) left = Math.max(8, maxLeft);
      const top = placement === "below" ? rect.bottom + gap : Math.max(8, rect.top - gap - pop.offsetHeight);
      pop.style.top = `${top}px`;
      pop.style.left = `${left}px`;
      pop.style.width = `${width}px`;
      pop.dataset.placement = placement;
    };
    place();
    window.addEventListener("resize", place);
    window.addEventListener("scroll", place, true);
    return () => {
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", place, true);
    };
  }, [model.open, model.query, list.length]);

  let lastGroup: string | undefined;
  const rows: ReactNode[] = [];
  list.forEach((option, index) => {
    if (option.group && option.group !== lastGroup) {
      rows.push(
        <li key={`group-${option.group}-${index}`} role="presentation" className="select-group">
          {option.group}
        </li>,
      );
    }
    lastGroup = option.group;
    const badge = optionBadgeText(option);
    const active = index === model.active;
    const isPicked = selectedValues ? selectedValues.includes(option.value) : option.value === value;
    rows.push(
      <li
        key={`${option.value}-${index}`}
        id={`${base}-opt-${index}`}
        role="option"
        aria-selected={isPicked}
        aria-disabled={option.disabled || undefined}
        data-active={active || undefined}
        className="select-opt"
        onMouseDown={(event) => {
          if (keepOpenOnPick && searchOn) event.preventDefault();
        }}
        onMouseEnter={() => {
          if (!option.disabled) apply({ ...modelRef.current, active: index });
        }}
        onClick={() => {
          const result = reducePick(modelRef.current, option, keepOpenOnPick);
          finish(result.pick, result.model, result.pick !== null && !keepOpenOnPick);
        }}
      >
        <span className="select-check" aria-hidden="true">
          {isPicked ? <IconCheck size={12} /> : null}
        </span>
        <span className="select-copy">
          <span className="select-label">{option.label}</span>
          {option.hint ? <span className="select-hint">{option.hint}</span> : null}
        </span>
        {badge ? <span className="select-badge">{badge}</span> : null}
      </li>,
    );
  });

  const pop =
    model.open && typeof document !== "undefined"
      ? createPortal(
          <div className="select-pop" ref={popRef} data-placement="below">
            {searchOn ? (
              <input
                ref={searchRef}
                className="select-search"
                value={model.query}
                placeholder={t("Search")}
                aria-label={t("Search options")}
                aria-controls={listId}
                aria-activedescendant={activeId}
                onChange={(event) => apply(reduceQuery(modelRef.current, options, event.target.value, value))}
                onKeyDown={(event) => {
                  if (
                    event.key === "ArrowDown" ||
                    event.key === "ArrowUp" ||
                    event.key === "Home" ||
                    event.key === "End" ||
                    event.key === "Enter" ||
                    event.key === "Escape" ||
                    event.key === "Tab"
                  ) {
                    onListKey(event);
                  }
                }}
              />
            ) : null}
            <ul
              id={listId}
              role="listbox"
              aria-multiselectable={keepOpenOnPick || undefined}
              aria-label={ariaLabel}
              tabIndex={-1}
              className="select-list"
              onKeyDown={onListKey}
            >
              {rows.length > 0 ? (
                rows
              ) : (
                <li role="presentation" className="select-empty">
                  {loading ? t("Searching…") : emptyText ?? t("No matches")}
                </li>
              )}
            </ul>
          </div>,
          triggerRef.current?.closest("dialog") ?? document.body,
        )
      : null;

  return (
    <div className={["select", size === "sm" ? "select-sm" : "", full ? "select-full" : "", className ?? ""].filter(Boolean).join(" ")}>
      <button
        ref={triggerRef}
        id={id}
        type="button"
        className="select-trigger"
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded={model.open}
        aria-controls={listId}
        aria-activedescendant={activeId}
        aria-label={ariaLabel}
        aria-invalid={ariaInvalid || undefined}
        aria-describedby={ariaDescribedBy}
        title={title}
        disabled={disabled}
        onClick={() => {
          // Enter/Space already ran the listbox key handler and the browser
          // then synthesizes a click. Ignore that second activation.
          if (keyClick.current) {
            keyClick.current = false;
            return;
          }
          if (disabled) return;
          const current = modelRef.current;
          if (current.open) finish(null, closedSelect(), true);
          else apply(openSelect(options, value));
        }}
        onKeyDown={(event) => {
          if (event.key === "Enter" || event.key === " ") {
            keyClick.current = true;
            setTimeout(() => {
              keyClick.current = false;
            }, 0);
          }
          onListKey(event);
        }}
      >
        <span className={selected ? "select-value" : "select-value select-placeholder"}>
          {selected?.label ?? placeholder ?? t("Select")}
        </span>
        <IconChevron size={12} className="select-caret" />
      </button>
      {pop}
    </div>
  );
}

export default Select;
