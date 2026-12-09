import { useContext, useEffect, useMemo, useRef, useState, type FormEvent, type KeyboardEvent, type ReactNode } from "react";
import { useTranslate } from "../../lib/locale";
import { useWriteBlock } from "../auth/WriteGate";
import { resources } from "../../lib/resources";
import { carriesSecret } from "../app-shell/chat/directive";
import { DateCalendarInput } from "../../ui/DateCalendarInput";
import { localTimeZoneShort, type DateCalendarMode } from "../../ui/dateCalendarModel";
import { TurnCard, type CardDensity, type CardTone } from "../../ui/TurnCard";
import { parseQuickChoices } from "./midRunSteering";
import QuickChoiceChips from "./QuickChoiceChips";
import { resolveSurfaceRef, sendToMaster, SurfaceSenderContext } from "./send";
import { newMessageId, type FormStatus, type ThreadEntry } from "./thread";
import {
  ACTION_MARK,
  CHECK,
  INPUTS,
  MAX_DEPTH,
  answeredData,
  asList,
  asText,
  binding,
  displayed,
  failedCheck,
  hasEmailCheck,
  parse,
  resolve,
  setAt,
  walk,
  type Comp,
  type Data,
} from "./formModel";

/**
 * CAD-2285 / CAD-2970: the master's A2UI form, drawn from the pilot catalog only.
 * Uses `<form noValidate>` with custom `failedCheck` validation and custom
 * `DateCalendarInput` (never native HTML5 validation bubbles or OS date pickers).
 * The answer is the operator's chat message citing the form (`refs` kind `surface`).
 */

const DRAFT = (key: string | number) => `cadence.form.${key}`;
function clock(at: string | null): string {
  if (!at) return "";
  const d = new Date(at);
  return Number.isNaN(d.getTime()) ? "" : d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false });
}

function readDraft(seq: string | number): Data | null {
  try {
    const raw = window.localStorage.getItem(DRAFT(seq));
    const v: unknown = raw ? JSON.parse(raw) : null;
    return v && typeof v === "object" && !Array.isArray(v) ? (v as Data) : null;
  } catch {
    return null;
  }
}
function writeDraft(seq: string | number, data: Data | null): void {
  try {
    if (data) window.localStorage.setItem(DRAFT(seq), JSON.stringify(data));
    else window.localStorage.removeItem(DRAFT(seq));
  } catch {
    /* a blocked store only loses the draft */
  }
}

export default function AgentForm({
  entry,
  status,
  density = "full",
}: {
  entry: ThreadEntry;
  status: FormStatus;
  /** CAD-2440: the thread's density; the assistant panel is compact. */
  density?: CardDensity;
}) {
  const t = useTranslate();
  const sender = useContext(SurfaceSenderContext);
  const surfaceRef = sender ? resolveSurfaceRef(entry, sender) : null;
  const draftKey = sender ? `${sender.draftScope}:${surfaceRef?.form ?? surfaceRef?.id ?? entry.seq}` : entry.seq;
  const block = useWriteBlock(false);
  const surface = useMemo(() => parse(entry), [entry]);
  const open = status.state === "open" || status.state === "failed";
  const [local, setLocal] = useState<Data>(() => (surface ? { ...surface.data, ...(open ? readDraft(draftKey) ?? {} : {}) } : {}));
  const answer = status.state === "sent" ? status.answer : null;
  const answered = useMemo(
    () => (surface && answer !== null ? answeredData(walk(surface.comps), surface.data, answer) : null),
    [surface, answer],
  );
  const data = answered?.data ?? local;
  const [errors, setErrors] = useState<Record<string, string>>({});
  const message = useRef(newMessageId());
  const sent = useRef(false);
  const tzShort = useMemo(() => localTimeZoneShort(), []);

  useEffect(() => {
    if (status.state === "sent" || status.state === "closed") writeDraft(draftKey, null);
    if (status.state === "open") sent.current = false;
  }, [status.state, draftKey]);
  const root = useRef<HTMLElement>(null);

  if (!surface || (sender && !surfaceRef)) {
    return (
      <div className="agentform-fallback text-secondary text-ink-300 whitespace-pre-wrap break-words" data-kind="form-fallback">
        {entry.text}
      </div>
    );
  }
  const order = walk(surface.comps);
  const inputs = order.filter((c) => INPUTS.has(c.component));
  const buttons = order.filter((c) => c.component === "Button");
  const titleComp = order.find(
    (c) =>
      c.component === "Text" &&
      typeof c.text === "string" &&
      !buttons.some((button) => button.child === c.id),
  );
  const titleText = titleComp ? asText(resolve(titleComp.text, data)) : "";
  const disabled = status.state !== "open" || block !== null || (sender !== null && !sender.canSend);

  const update = (path: string | null, value: unknown) => {
    if (path === null || disabled) return;
    const next = setAt(data, path, value);
    setLocal(next);
    writeDraft(draftKey, next);
    setErrors({});
  };

  const label = (c: Comp): string => asText(resolve(c.label, data));
  const shown = (c: Comp): string => {
    const v = resolve(c.value, data);
    if (c.component === "CheckBox") return v === true ? t("Yes") : t("No");
    if (c.component === "ChoicePicker") {
      const opts = Array.isArray(c.options) ? (c.options as { label?: unknown; value?: unknown }[]) : [];
      const names = (displayed(c, data) as string[]).map((x) => asText(resolve(opts.find((o) => o.value === x)?.label, data)) || x);
      return names.join(", ") || "—";
    }
    return asText(v) || "—";
  };

  const submit = (button: Comp) => {
    if (sent.current) return;
    const bad: Record<string, string> = {};
    for (const c of order) {
      const why = failedCheck(c, data);
      if (why) bad[c.id] = why;
    }
    if (Object.keys(bad).length > 0) {
      setErrors(bad);
      const first = order.find((c) => bad[c.id]);
      if (first) {
        root.current
          ?.querySelector<HTMLElement>(`[data-form-field="${CSS.escape(first.id)}"] :is(input,textarea,button)`)
          ?.focus();
      }
      return;
    }
    const event = ((button.action as Record<string, unknown> | undefined)?.event ?? {}) as { name?: unknown; context?: unknown };
    const context: Data = {};
    if (event.context && typeof event.context === "object") {
      for (const [k, v] of Object.entries(event.context as Data)) {
        const input = inputs.find((c) => binding(c.value) !== null && binding(c.value) === binding(v));
        context[k] = input ? displayed(input, data) : null;
      }
    }
    const lines = inputs.map((c) => `${label(c) || c.id}: ${shown(c)}`.replace(/\s*[\r\n\u2028\u2029]+\s*/g, " "));
    const action = {
      version: "1.0",
      action: { name: event.name, surfaceId: surface.id, sourceComponentId: button.id, timestamp: new Date().toISOString(), context },
    };
    const json = JSON.stringify(action);
    if (carriesSecret(json)) {
      setErrors({ [button.id]: "This answer carries a reserved key and was not sent." });
      return;
    }
    const text = [`Form answer (${surface.id}):`, ...lines].join("\n") + ACTION_MARK + json;
    writeDraft(draftKey, null);
    sent.current = true;
    if (sender && surfaceRef) sender.send(text, message.current, surfaceRef);
    else if (!sender) {
      const conversation = resources.masterThread.get().data?.conversation;
      void sendToMaster(text, message.current, [{ kind: "surface", id: String(entry.seq) }], undefined, conversation);
    }
  };

  const onFormSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!disabled && buttons[0]) submit(buttons[0]);
  };

  const field = (c: Comp, body: ReactNode, legend = true, hint?: string): ReactNode => {
    const err = errors[c.id];
    const id = `form-${entry.seq}-${c.id}`;
    return (
      <fieldset
        key={c.id}
        className="agentform-field"
        data-form-field={c.id}
        data-invalid={err ? "true" : undefined}
        aria-describedby={err ? `${id}-err` : undefined}
      >
        {legend && (label(c) || hint) && (
          <legend>
            <span className="agentform-legend-row">
              <span>{label(c)}</span>
              {hint && <span className="agentform-hint">{hint}</span>}
            </span>
          </legend>
        )}
        {body}
        {err && (
          <p className="field-err text-micro text-fail" id={`${id}-err`} role="alert">
            {err === CHECK ? t(err) : err}
          </p>
        )}
      </fieldset>
    );
  };

  const render = (c: Comp | undefined, depth = 1): ReactNode => {
    if (!c || depth > MAX_DEPTH) return null;
    if (c === titleComp) return null;
    const kids = (list: unknown) =>
      (Array.isArray(list) ? list : []).map((k) => render(typeof k === "string" ? surface.comps.get(k) : undefined, depth + 1));
    switch (c.component) {
      case "Card":
        return <div key={c.id} className="agentform-col">{render(surface.comps.get(asText(c.child)), depth + 1)}</div>;
      case "Column":
        return <div key={c.id} className="agentform-col">{kids(c.children)}</div>;
      case "Row":
        return <div key={c.id} className="agentform-row">{kids(c.children)}</div>;
      case "Divider":
        return <hr key={c.id} className="agentform-hr" />;
      case "Text": {
        const s = asText(resolve(c.text, data));
        if (!s) return null;
        return <p key={c.id} className={c.variant === "caption" ? "agentform-lead" : "agentform-text"}>{s}</p>;
      }
      case "Button":
        return null;
      case "CheckBox":
        return field(
          c,
          <label className="agentform-checkrow">
            <input
              type="checkbox"
              checked={resolve(c.value, data) === true}
              disabled={disabled}
              onChange={(e) => update(binding(c.value), e.target.checked)}
            />
            <span>{label(c)}</span>
          </label>,
          false,
        );
      case "ChoicePicker": {
        const opts = Array.isArray(c.options) ? (c.options as { label?: unknown; value?: unknown }[]) : [];
        const one = c.variant === "mutuallyExclusive";
        const picked = asList(resolve(c.value, data));
        const pick = (v: string) => update(binding(c.value), one ? [v] : picked.includes(v) ? picked.filter((x) => x !== v) : [...picked, v]);
        const choices = opts.map((o) => {
          const value = asText(o.value);
          return { value, text: asText(resolve(o.label, data)) || value };
        });
        if (choices.some(({ text }) => text.length > 24)) {
          return field(
            c,
            <div className="agentform-opts agentform-opts-rows">
              {choices.map(({ value, text }) => (
                <label key={value} className="agentform-option">
                  <input
                    type={one ? "radio" : "checkbox"}
                    name={`form-${entry.seq}-${c.id}`}
                    checked={picked.includes(value)}
                    disabled={disabled}
                    onChange={() => pick(value)}
                  />
                  <span>{text}</span>
                </label>
              ))}
            </div>,
          );
        }
        const keys = (e: KeyboardEvent<HTMLButtonElement>, i: number) => {
          if (!one || !["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].includes(e.key)) return;
          e.preventDefault();
          const next = (i + (e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 1) + choices.length) % choices.length;
          pick(choices[next].value);
          (e.currentTarget.parentElement?.children[next] as HTMLElement | undefined)?.focus();
        };
        const focusIndex = Math.max(0, choices.findIndex(({ value }) => picked.includes(value)));
        return field(
          c,
          <div className="agentform-opts" role={one ? "radiogroup" : "group"} aria-label={label(c) || undefined}>
            {choices.map(({ value: v, text }, i) => {
              const on = picked.includes(v);
              return (
                <button
                  key={v}
                  type="button"
                  className="chip chip-sans chip-btn"
                  role={one ? "radio" : undefined}
                  aria-checked={one ? on : undefined}
                  aria-pressed={one ? undefined : on}
                  tabIndex={one ? (i === focusIndex ? 0 : -1) : undefined}
                  disabled={disabled}
                  onClick={() => pick(v)}
                  onKeyDown={(e) => keys(e, i)}
                >
                  {text}
                </button>
              );
            })}
          </div>,
          true,
          one ? undefined : t("multi-select"),
        );
      }
      case "TextField": {
        const v = asText(resolve(c.value, data));
        const set = (s: string) => update(binding(c.value), s);
        const ph = asText(resolve(c.placeholder, data)) || undefined;
        const isNumber = c.variant === "number";
        const isEmail = hasEmailCheck(c);
        const hint = c.variant === "longText" ? undefined : isNumber ? t("number") : isEmail ? t("email") : undefined;
        return field(
          c,
          c.variant === "longText" ? (
            <textarea
              className="field agentform-input"
              rows={3}
              value={v}
              placeholder={ph}
              disabled={disabled}
              aria-label={label(c) || undefined}
              aria-invalid={errors[c.id] ? true : undefined}
              onChange={(e) => set(e.target.value)}
            />
          ) : (
            <input
              className={isNumber ? "field num agentform-input" : "field agentform-input"}
              type="text"
              inputMode={isNumber ? "decimal" : isEmail ? "email" : "text"}
              value={v}
              placeholder={ph}
              disabled={disabled}
              aria-label={label(c) || undefined}
              aria-invalid={errors[c.id] ? true : undefined}
              onChange={(e) => set(e.target.value)}
            />
          ),
          true,
          hint,
        );
      }
      case "DateTimeInput": {
        const mode: DateCalendarMode =
          c.enableDate === true && c.enableTime === true ? "datetime" : c.enableTime === true ? "time" : "date";
        const minVal = typeof c.min === "string" ? c.min : asText(resolve(c.min, data)) || undefined;
        const maxVal = typeof c.max === "string" ? c.max : asText(resolve(c.max, data)) || undefined;
        return field(
          c,
          <DateCalendarInput
            id={`form-${entry.seq}-${c.id}`}
            mode={mode}
            value={asText(resolve(c.value, data))}
            min={minVal}
            max={maxVal}
            disabled={disabled}
            aria-label={label(c) || undefined}
            aria-invalid={errors[c.id] ? true : undefined}
            aria-describedby={errors[c.id] ? `form-${entry.seq}-${c.id}-err` : undefined}
            onChange={(nextVal) => update(binding(c.value), nextVal)}
          />,
          true,
          tzShort || undefined,
        );
      }
      default:
        return null;
    }
  };

  const sentAt = status.state === "sent" ? clock(status.at) : "";
  const chip: { tone: CardTone; text: string } =
    status.state === "sent"
      ? { tone: "ok", text: `✓ ${t("Sent")}${sentAt ? ` · ${sentAt}` : ""}` }
      : status.state === "closed"
        ? { tone: "muted", text: t("Closed") }
        : status.state === "failed"
          ? { tone: "fail", text: t(status.pending.delivery === "unconfirmed" ? "Delivery unconfirmed" : "Not sent") }
          : status.state === "sending"
            ? { tone: "muted", text: t("Sending…") }
            : { tone: "accent", text: t("Waiting for you") };

  const formLabel = t("Form from the assistant");
  const primaryButton = buttons[0];
  const primaryWords = primaryButton
    ? asText(resolve(surface.comps.get(asText(primaryButton.child))?.text, data)) || t("Send answer")
    : t("Send answer");
  const primaryCls = primaryButton?.variant === "borderless"
    ? "lnk text-label"
    : primaryButton?.variant === "default"
      ? "btn btn-sm"
      : "btn btn-sm btn-primary";

  const showReceipt = status.state === "sent" && answered?.known === true && inputs.length > 0;
  const buttonErr = primaryButton ? errors[primaryButton.id] : undefined;
  const quickChoices = parseQuickChoices(entry.payload?.choices);
  const sendQuickChoice = (choice: string) => {
    if (disabled || sent.current) return;
    sent.current = true;
    if (sender) {
      if (!surfaceRef) {
        sent.current = false;
        return;
      }
      sender.send(choice, message.current, surfaceRef);
      return;
    }
    void sendToMaster(choice, message.current, [{ kind: "surface", id: String(entry.seq) }]);
  };

  return (
    <TurnCard
      ref={root}
      kind="form"
      density={density}
      className="card agentform"
      bodyClassName="agentform-body"
      data-kind="form"
      data-form-state={status.state}
      label={titleText ? `${formLabel}: ${titleText}` : formLabel}
      icon={
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" aria-hidden="true">
          <rect x="2.75" y="2" width="10.5" height="12" rx="2" />
          <path d="M5.25 5.5h5.5M5.25 8h5.5M5.25 10.5h3" />
        </svg>
      }
      kindLabel={t("Form")}
      subject={titleText || undefined}
      status={{ text: chip.text, tone: chip.tone, attrs: { "data-form-status": status.state } }}
      footer={
        open && primaryButton ? (
          status.state === "failed" ? (
            <div className="agentform-foot">
              <span className="text-micro text-fail" role="alert">{status.pending.delivery === "unconfirmed" ? t("Delivery unconfirmed") : status.pending.error ?? t("Not sent")}</span>
              <span className="text-micro text-ink-500">{t("Use Retry on your message below.")}</span>
            </div>
          ) : (
            <div className="agentform-foot">
              <span className="text-micro text-ink-500">{block ?? t("Goes to the assistant as your message.")}</span>
              {buttonErr && <span className="text-micro text-fail" role="alert">{t(buttonErr)}</span>}
              <button
                type="button"
                className={primaryCls}
                onClick={() => submit(primaryButton)}
                disabled={disabled}
              >
                {primaryWords}
              </button>
            </div>
          )
        ) : undefined
      }
    >
      <form noValidate onSubmit={onFormSubmit}>
        {showReceipt ? (
          <dl className="form-receipt-grid agentform-receipt">
            {inputs.map((c) => (
              <div key={c.id} className="form-receipt-row">
                <dt><bdi>{label(c) || t("Answer")}</bdi></dt>
                <dd><bdi>{shown(c)}</bdi></dd>
              </div>
            ))}
          </dl>
        ) : (
          render(surface.comps.get("root"))
        )}
      </form>
      {open && !block && quickChoices.length > 0 && (
        <div className="mt-2">
          <QuickChoiceChips
            choices={quickChoices}
            busy={disabled}
            onPick={sendQuickChoice}
          />
        </div>
      )}
      {status.state === "closed" && <p className="text-micro text-ink-500">{t("A newer message closed this form.")}</p>}
      {answered && !answered.known && <p className="text-micro text-ink-500">{t("Sent. Your answer is the message below.")}</p>}
    </TurnCard>
  );
}
