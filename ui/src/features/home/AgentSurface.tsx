import { useContext, useEffect, useMemo, useRef, useState, useSyncExternalStore, type FormEvent, type ReactNode } from "react";
import { useTranslate } from "../../lib/locale";
import { useWriteBlock } from "../auth/WriteGate";
import { resources } from "../../lib/resources";
import { carriesSecret } from "../app-shell/chat/directive";
import { TurnCard, type CardDensity, type CardStatus, type CardTone } from "../../ui/TurnCard";
import { openAgentSurface } from "../canvas/canvasStore";
import { createSurfaceControls, readOnlySurfaceKind, useAgentSurfaceView, type AgentSurfaceView, type SurfaceControls } from "./surfaceCanvas";
import AgentForm from "./AgentForm";
import { parseQuickChoices } from "./midRunSteering";
import QuickChoiceChips from "./QuickChoiceChips";
import { resolveSurfaceRef, sendToMaster, SurfaceSenderContext } from "./send";
import { newMessageId, type FormStatus, type ThreadEntry } from "./thread";
import {
  ACTION_MARK,
  asText,
  binding,
  isValidHtmlNumber,
  resolve,
} from "./formModel";
import {
  answeredBreakdown,
  asTone,
  filterAndSortRows,
  formatAmount,
  isChatV2Entry,
  parseChatV2Surface,
  readBreakdownItems,
  readCompareOptions,
  readKpis,
  readMetricWindows,
  readSeries,
  readTableColumns,
  readTableRows,
  surfaceHasSubmit,
  surfaceTitle,
  surfaceTitleComponent,
  wholeShares,
  type BreakdownItem,
  type ChatV2Surface,
  type KpiItem,
  type ReadOnlySurfaceKind,
  type SeriesPoint,
} from "./surfaceModel";

/**
 * CAD-2970: Unified A2UI surface renderer for `kind === "surface"` entries.
 * - Pilot v1 (`BASIC_CATALOG`) delegates to `AgentForm`.
 * - `CHAT_V2_CATALOG` (`cadence/chat-v2`) renders `MetricStrip`, `MiniChart`,
 *   `Breakdown`, `DataTable`, and `OptionCompare` inside `TurnCard`.
 * - Malformed payloads fail closed to plain-text `entry.text`.
 */

const VIZ_COLORS = [
  "var(--viz-1)",
  "var(--viz-2)",
  "var(--viz-3)",
  "var(--viz-4)",
  "var(--color-ink-500)",
  "var(--color-ink-400)",
];

function clock(at: string | null): string {
  if (!at) return "";
  const d = new Date(at);
  return Number.isNaN(d.getTime()) ? "" : d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false });
}

export default function AgentSurface({
  entry,
  status,
  density = "full",
  onOpenIssue,
}: {
  entry: ThreadEntry;
  status: FormStatus;
  density?: CardDensity;
  onOpenIssue?: (id: string) => void;
}) {
  if (!isChatV2Entry(entry)) {
    return <AgentForm entry={entry} status={status} density={density} />;
  }
  const quickChoices = parseQuickChoices(entry.payload?.choices);
  const showQuickChoices =
    quickChoices.length > 0 && (status.state === "open" || status.state === "failed");
  return (
    <>
      <ChatV2SurfaceCard entry={entry} status={status} density={density} onOpenIssue={onOpenIssue} />
      {showQuickChoices && (
        <ChatV2QuickChoices entry={entry} status={status} choices={quickChoices} />
      )}
    </>
  );
}

function ChatV2QuickChoices({
  entry,
  status,
  choices,
}: {
  entry: ThreadEntry;
  status: FormStatus;
  choices: ReturnType<typeof parseQuickChoices>;
}) {
  const block = useWriteBlock(false);
  const sender = useContext(SurfaceSenderContext);
  const surfaceRef = sender ? resolveSurfaceRef(entry, sender) : null;
  const msgId = useRef(newMessageId());
  if (block) return null;
  const busy = status.state === "sending";
  return (
    <div className="mt-2">
      <QuickChoiceChips
        choices={choices}
        busy={busy}
        onPick={(choice) => {
          if (sender) {
            if (!surfaceRef) return;
            sender.send(choice, msgId.current, surfaceRef);
            return;
          }
          void sendToMaster(choice, msgId.current, [{ kind: "surface", id: String(entry.seq) }]);
        }}
      />
    </div>
  );
}

function ChatV2SurfaceCard({
  entry,
  status,
  density,
  onOpenIssue,
}: {
  entry: ThreadEntry;
  status: FormStatus;
  density: CardDensity;
  onOpenIssue?: (id: string) => void;
}) {
  const surface = useMemo(() => parseChatV2Surface(entry), [entry]);
  const sender = useContext(SurfaceSenderContext);
  if (!surface || (sender && surfaceHasSubmit(surface) && !resolveSurfaceRef(entry, sender))) {
    return (
      <div className="agentform-fallback text-secondary text-ink-300 whitespace-pre-wrap break-words" data-kind="surface-fallback">
        {entry.text}
      </div>
    );
  }
  const hasBreakdown = surface.order.some((c) => c.component === "Breakdown");
  if (hasBreakdown) {
    return <BreakdownCard entry={entry} surface={surface} status={status} density={density} />;
  }
  const kind = readOnlySurfaceKind(surface);
  if (kind) {
    return <ReadOnlySurfaceCard entry={entry} surface={surface} kind={kind} density={density} onOpenIssue={onOpenIssue} />;
  }
  if (!surfaceHasSubmit(surface)) {
    return (
      <div className="agentform-fallback text-secondary text-ink-300 whitespace-pre-wrap break-words" data-kind="surface-fallback">
        {entry.text}
      </div>
    );
  }
  return <AgentForm entry={entry} status={status} density={density} />;
}

type ReadOnlyBodyProps = {
  surface: ChatV2Surface;
  controls: SurfaceControls;
  density: CardDensity;
  headerAction?: ReactNode;
  snapshot?: boolean;
  onOpenIssue?: (id: string) => void;
};

function ReadOnlySurfaceCard({ entry, surface, kind, density, onOpenIssue }: {
  entry: ThreadEntry;
  surface: ChatV2Surface;
  kind: ReadOnlySurfaceKind;
  density: CardDensity;
  onOpenIssue?: (id: string) => void;
}) {
  const t = useTranslate();
  const view = useAgentSurfaceView(entry, surface, kind);
  const localControls = useRef<SurfaceControls | null>(null);
  const controls = view?.controls ?? (localControls.current ??= createSurfaceControls());
  const title = surfaceTitle(surface) || (kind === "metrics" ? t("Metrics") : kind === "table" ? t("Table") : t("Comparison"));
  const headerAction = view ? (
    <button type="button" className="chip chip-sans chip-btn surface-canvas-open" aria-label={`${t("Open in canvas")}: ${title}`} onClick={(e) => openAgentSurface(view, title, e.currentTarget)}>
      {t("Open in canvas")}
    </button>
  ) : undefined;
  return <ReadOnlySurfaceBody kind={kind} surface={surface} controls={controls} density={density} headerAction={headerAction} onOpenIssue={onOpenIssue} />;
}

export function AgentSurfaceSnapshot({ view, onOpenIssue }: { view: AgentSurfaceView; onOpenIssue?: (id: string) => void }) {
  return <ReadOnlySurfaceBody kind={view.kind} surface={view.surface} controls={view.controls} density="full" snapshot onOpenIssue={onOpenIssue} />;
}

function ReadOnlySurfaceBody({ kind, ...props }: ReadOnlyBodyProps & { kind: ReadOnlySurfaceKind }) {
  if (kind === "metrics") return <MetricsCard {...props} />;
  if (kind === "table") return <DataTableCard {...props} />;
  return <CompareCard {...props} />;
}

function SurfaceFrame({ surface, snapshot, kind, density, label, status, icon, headerAction, children }: {
  surface: ChatV2Surface;
  snapshot?: boolean;
  kind: ReadOnlySurfaceKind;
  density: CardDensity;
  label: string;
  status?: CardStatus;
  icon: ReactNode;
  headerAction?: ReactNode;
  children: ReactNode;
}) {
  const { title, context } = useMemo(() => {
    const heading = surfaceTitleComponent(surface);
    const value = heading ? resolve(heading.text, surface.data) : undefined;
    const title = typeof value === "string" ? value.trim() : "";
    let context: ReactNode[] | undefined;
    for (const component of surface.order) {
      if (component.component === "Divider") {
        (context ??= []).push(<hr key={component.id} className="agentform-hr" />);
      } else if (component !== heading && component.component === "Text") {
        const text = resolve(component.text, surface.data);
        if (typeof text !== "string" || !text.trim()) continue;
        (context ??= []).push(<p key={component.id} className="agentform-lead whitespace-pre-wrap break-words">{text}</p>);
      }
    }
    return { title, context };
  }, [surface]);
  if (snapshot) {
    return <>
      {status && <span className="turncard-status cv-agent-surface-status" data-tone={status.tone}>{status.text}</span>}
      {context}
      {children}
    </>;
  }
  return (
    <TurnCard kind={kind} density={density} className="card surface-card" data-kind={`surface-${kind}`}
      label={title ? `${label}: ${title}` : label} kindLabel={label} subject={title || undefined}
      status={status} icon={icon} headerAction={headerAction}>
      {context}
      {children}
    </TurnCard>
  );
}

function MetricsCard({ surface, controls, density, snapshot, headerAction }: ReadOnlyBodyProps) {
  const t = useTranslate();
  const strip = surface.order.find((c) => c.component === "MetricStrip");
  const chart = surface.order.find((c) => c.component === "MiniChart");
  const windows = useMemo(() => (strip?.windows ? readMetricWindows(resolve(strip.windows, surface.data)) : []), [strip, surface.data]);
  const controlState = useSyncExternalStore(controls.subscribe, controls.getSnapshot, controls.getSnapshot);
  const selectedWin = controlState.window ?? (typeof strip?.window === "string" ? strip.window : windows[0]?.window ?? "");
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);

  const activeWin = windows.find((w) => w.window === selectedWin);
  const kpis: KpiItem[] = activeWin?.kpis ?? (strip ? readKpis(resolve(strip.items, surface.data)) : []);
  const series: SeriesPoint[] = activeWin?.series ?? (chart ? readSeries(resolve(chart.data, surface.data)) : []);
  const seriesLabel = typeof chart?.seriesLabel === "string" ? chart.seriesLabel : t("Primary");
  const secondaryLabel = typeof chart?.secondaryLabel === "string" ? chart.secondaryLabel : t("Secondary");
  const hasSecondary = series.some((pt) => pt.secondary !== undefined);

  const badge = selectedWin || (typeof strip?.window === "string" ? strip.window : undefined);

  return (
    <SurfaceFrame
      surface={surface} kind="metrics" density={density} snapshot={snapshot} label={t("Metrics")}
      status={badge && (!snapshot || windows.length <= 1 || !activeWin) ? { text: badge, tone: "info" } : undefined} headerAction={headerAction}
      icon={
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" aria-hidden="true">
          <path d="M2.5 13.5h11M4.5 11V7.5M8 11V4.5M11.5 11V6" />
        </svg>
      }
    >
      {windows.length > 1 && (
        <div className="surface-kpi-controls">
          <div className="surface-seg" role="group" aria-label={t("Timeframe")}>
            {windows.map((w) => (
              <button
                key={w.window}
                type="button"
                aria-pressed={w.window === selectedWin}
                onClick={() => {
                  controls.update({ window: w.window });
                  setHoverIdx(null);
                }}
              >
                {w.window}
              </button>
            ))}
          </div>
        </div>
      )}

      {kpis.length > 0 && (
        <div className="surface-kpi-grid" data-count={kpis.length}>
          {kpis.map((k, idx) => (
            <div key={`${k.label}-${idx}`} className="surface-kpi-tile">
              <span className="surface-kpi-label">{k.label}</span>
              <span className="surface-kpi-val num">{k.value}</span>
              {k.delta && (
                <span className="surface-kpi-delta num" data-tone={k.tone ?? "muted"}>
                  {k.delta}
                </span>
              )}
            </div>
          ))}
        </div>
      )}

      {series.length > 0 && (
        <div className="surface-chart-area">
          <div className="surface-chart-head">
            <span className="surface-chart-legend">
              <span className="surface-legend-item">
                <i className="surface-legend-dot" style={{ background: "var(--viz-1)" }} />
                {seriesLabel}
              </span>
              {hasSecondary && (
                <span className="surface-legend-item">
                  <i className="surface-legend-line" style={{ background: "var(--viz-2)" }} />
                  {secondaryLabel}
                </span>
              )}
            </span>
            <span className="num text-micro text-ink-500">
              {hoverIdx !== null && series[hoverIdx]
                ? `${series[hoverIdx].label}: ${series[hoverIdx].value}${series[hoverIdx].secondary !== undefined ? ` · ${series[hoverIdx].secondary}` : ""}`
                : t("Hover a bar to inspect")}
            </span>
          </div>
          <MiniBarLineSvg series={series} onHover={setHoverIdx} />
        </div>
      )}
    </SurfaceFrame>
  );
}

function MiniBarLineSvg({ series, onHover }: { series: SeriesPoint[]; onHover: (idx: number | null) => void }) {
  const max = Math.max(1, ...series.map((s) => s.value)) * 1.15;
  const secVals = series.map((s) => s.secondary).filter((v): v is number => v !== undefined);
  const secMin = secVals.length > 0 ? Math.min(...secVals) * 0.92 : 0;
  const secMax = secVals.length > 0 ? Math.max(...secVals, secMin + 1) : 100;

  const W = 560;
  const H = 102;
  const padX = 24;
  const padY = 10;
  const slot = (W - padX * 2) / Math.max(1, series.length);
  const barW = Math.min(44, slot * 0.44);
  const gridYs = [0.25, 0.55, 0.85].map((f) => H * f);

  const linePts: { x: number; y: number }[] = [];
  return (
    <svg className="surface-chart-svg" viewBox="0 0 560 124" role="img" aria-label="Trend chart">
      {gridYs.map((gy) => (
        <line
          key={gy}
          x1={padX}
          y1={gy}
          x2={W - padX}
          y2={gy}
          stroke="var(--color-ink-700)"
          strokeDasharray="3 3"
          strokeWidth={1}
          opacity={0.7}
        />
      ))}
      <line x1={padX} y1={H} x2={W - padX} y2={H} stroke="var(--color-ink-700)" strokeWidth={1} />
      {series.map((pt, i) => {
        const x = padX + i * slot + (slot - barW) / 2;
        const h = Math.max(6, (Math.max(0, pt.value) / max) * (H - padY));
        const y = H - h;
        const cx = x + barW / 2;
        if (pt.secondary !== undefined) {
          const span = Math.max(1, secMax - secMin);
          const sy = H - ((pt.secondary - secMin) / span) * (H - padY);
          linePts.push({ x: cx, y: sy });
        }
        return (
          <g
            key={`${pt.label}-${i}`}
            className="surface-chart-bar"
            onPointerEnter={() => onHover(i)}
            onPointerLeave={() => onHover(null)}
          >
            <rect x={x} y={y} width={barW} height={h} rx={4} fill="var(--viz-1)" fillOpacity={0.78} />
            <text
              x={cx}
              y={H + 17}
              textAnchor="middle"
              fontSize={10.5}
              fill="var(--color-ink-500)"
              fontFamily="var(--font-mono)"
            >
              {pt.label}
            </text>
          </g>
        );
      })}
      {linePts.length > 1 && (
        <polyline
          fill="none"
          stroke="var(--viz-2)"
          strokeWidth={2}
          strokeLinecap="round"
          strokeLinejoin="round"
          points={linePts.map((p) => `${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(" ")}
        />
      )}
      {linePts.map((p, i) => (
        <circle
          key={i}
          cx={p.x}
          cy={p.y}
          r={3.4}
          fill="var(--color-ink-850)"
          stroke="var(--viz-2)"
          strokeWidth={2}
        />
      ))}
    </svg>
  );
}

function BreakdownCard({
  entry,
  surface,
  status,
  density,
}: {
  entry: ThreadEntry;
  surface: ChatV2Surface;
  status: FormStatus;
  density: CardDensity;
}) {
  const t = useTranslate();
  const sender = useContext(SurfaceSenderContext);
  const surfaceRef = sender ? resolveSurfaceRef(entry, sender) : null;
  const block = useWriteBlock(false);
  const bk = surface.order.find((c) => c.component === "Breakdown")!;
  const button = surface.order.find((c) => c.component === "Button");
  const title = surfaceTitle(surface);
  const currency = typeof bk.currency === "string" ? bk.currency : undefined;
  const unit = typeof bk.unit === "string" ? bk.unit : undefined;
  const target = typeof bk.target === "number" && Number.isFinite(bk.target) ? bk.target : undefined;
  const totalLabel = typeof bk.totalLabel === "string" && bk.totalLabel.trim() ? bk.totalLabel : t("Allocated total");

  const initial = useMemo(() => readBreakdownItems(resolve(bk.items, surface.data)), [bk.items, surface.data]);
  const open = status.state === "open" || status.state === "failed";
  const disabled = status.state !== "open" || block !== null || (sender !== null && (!sender.canSend || !surfaceRef));
  const answer = status.state === "sent" ? status.answer : null;
  const answered = useMemo(() => (answer !== null ? answeredBreakdown(surface, answer) : null), [surface, answer]);

  const [localItems, setLocalItems] = useState<BreakdownItem[]>(initial);
  const [drafts, setDrafts] = useState<Record<number, string>>({});
  const [active, setActive] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const message = useRef(newMessageId());
  const sent = useRef(false);

  useEffect(() => {
    if (status.state === "open") sent.current = false;
  }, [status.state]);

  const items = answered?.known ? answered.items : localItems;
  const amounts = items.map((x) => x.amount);
  const total = amounts.reduce((s, n) => s + n, 0);
  const shares = wholeShares(amounts);
  const maxVal = Math.max(1, target ?? total * 1.25, ...amounts);

  const submit = () => {
    if (sent.current || disabled || !button) return;
    for (const [idx, raw] of Object.entries(drafts)) {
      if (raw.trim() !== "" && !isValidHtmlNumber(raw)) {
        setError(t("Enter valid non-negative numbers for every allocation."));
        void idx;
        return;
      }
    }
    const event = ((button.action as Record<string, unknown> | undefined)?.event ?? {}) as { name?: unknown; context?: unknown };
    const ctx: Record<string, unknown> = {};
    const path = binding(bk.items);
    if (event.context && typeof event.context === "object" && path) {
      for (const [k, v] of Object.entries(event.context as Record<string, unknown>)) {
        if (binding(v) === path) ctx[k] = items;
      }
    }
    const action = {
      version: "1.0",
      action: { name: event.name, surfaceId: surface.id, sourceComponentId: button.id, timestamp: new Date().toISOString(), context: ctx },
    };
    const json = JSON.stringify(action);
    if (carriesSecret(json)) {
      setError("This allocation carries a reserved key and was not sent.");
      return;
    }
    const lines = items.map((it, i) => `${it.label}: ${formatAmount(it.amount, currency, unit)} (${shares[i]}%)`);
    const text = [`Form answer (${surface.id}):`, ...lines].join("\n") + ACTION_MARK + json;
    sent.current = true;
    if (sender && surfaceRef) sender.send(text, message.current, surfaceRef);
    else if (!sender) {
      const conversation = resources.masterThread.get().data?.conversation;
      void sendToMaster(text, message.current, [{ kind: "surface", id: String(entry.seq) }], undefined, conversation);
    }
  };

  const onFormSubmit = (e: FormEvent) => {
    e.preventDefault();
    submit();
  };
  const clearDraft = (index: number) =>
    setDrafts((cur) => {
      const next = { ...cur };
      delete next[index];
      return next;
    });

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

  const buttonWords = button
    ? asText(resolve(surface.comps.get(asText(button.child))?.text, surface.data)) || t("Send allocation")
    : t("Send allocation");

  return (
    <TurnCard
      kind="breakdown"
      density={density}
      className="card surface-card"
      data-kind="surface-breakdown"
      data-form-state={status.state}
      label={title ? `${t("Breakdown")}: ${title}` : t("Breakdown")}
      kindLabel={t("Breakdown")}
      subject={title ?? undefined}
      status={{ text: chip.text, tone: chip.tone }}
      icon={
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" aria-hidden="true">
          <rect x="2.5" y="4" width="11" height="3" rx="1" />
          <rect x="2.5" y="9" width="7" height="3" rx="1" />
        </svg>
      }
      footer={
        open && button ? (
          <div className="agentform-foot">
            <span className="text-micro text-ink-500">{block ?? t("Goes to the assistant as your message.")}</span>
            {error && <span className="text-micro text-fail" role="alert">{error}</span>}
            <div className="surface-foot-actions">
              <button
                type="button"
                className="btn btn-sm"
                disabled={disabled}
                onClick={() => {
                  setLocalItems(initial);
                  setDrafts({});
                  setError(null);
                }}
              >
                {t("Reset")}
              </button>
              <button type="button" className="btn btn-sm btn-primary" disabled={disabled} onClick={submit}>
                {buttonWords}
              </button>
            </div>
          </div>
        ) : undefined
      }
    >
      <form noValidate onSubmit={onFormSubmit} className="surface-bk-form">
        <div className="surface-bk-head">
          <div>
            <div className="text-micro text-ink-500">{totalLabel}</div>
            <div className="surface-bk-total num">{formatAmount(total, currency, unit)}</div>
          </div>
          {target !== undefined && (
            <div className="text-micro text-ink-400 num">
              {t("Target")}: {formatAmount(target, currency, unit)}
            </div>
          )}
        </div>

        <div className="surface-bk-bar" data-active={active !== null ? "1" : undefined} aria-hidden="true">
          {items.map((item, i) =>
            item.amount > 0 ? (
              <div
                key={`${item.label}-${i}`}
                className="surface-bk-seg"
                data-hot={active === i ? "1" : undefined}
                style={{ flexGrow: item.amount, background: VIZ_COLORS[i % VIZ_COLORS.length] }}
              />
            ) : null,
          )}
        </div>

        <ul className="surface-bk-list">
          {items.map((item, i) => {
            const color = VIZ_COLORS[i % VIZ_COLORS.length];
            const pct = `${Math.min(100, Math.max(0, (item.amount / maxVal) * 100)).toFixed(1)}%`;
            return (
              <li
                key={`${item.label}-${i}`}
                className="surface-bk-item"
                onPointerEnter={() => setActive(i)}
                onPointerLeave={() => setActive(null)}
              >
                <div className="surface-bk-row">
                  <span className="surface-bk-swatch" style={{ background: color }} aria-hidden="true" />
                  <span className="surface-bk-name">{item.label}</span>
                  <span className="surface-bk-share num">{shares[i]}%</span>
                  <input
                    type="text"
                    inputMode="decimal"
                    className="field num surface-bk-input"
                    disabled={disabled}
                    aria-label={item.label}
                    value={drafts[i] ?? String(item.amount)}
                    onBlur={() => clearDraft(i)}
                    onChange={(e) => {
                      const raw = e.target.value;
                      setDrafts((cur) => ({ ...cur, [i]: raw }));
                      setError(null);
                      if (raw.trim() === "") {
                        setLocalItems((prev) => prev.map((entryItem, at) => (at === i ? { ...entryItem, amount: 0 } : entryItem)));
                        return;
                      }
                      if (isValidHtmlNumber(raw)) {
                        const val = Math.max(0, Number(raw));
                        setLocalItems((prev) => prev.map((entryItem, at) => (at === i ? { ...entryItem, amount: val } : entryItem)));
                      }
                    }}
                  />
                </div>
                <input
                  type="range"
                  className="surface-bk-range"
                  min={0}
                  max={Math.round(maxVal)}
                  step={Math.max(1, Math.round(maxVal / 100))}
                  disabled={disabled}
                  aria-label={`${item.label} slider`}
                  value={Math.min(maxVal, item.amount)}
                  style={{ "--seg-color": color, "--pct": pct } as React.CSSProperties}
                  onChange={(e) => {
                    const val = Number(e.target.value);
                    clearDraft(i);
                    setError(null);
                    setLocalItems((prev) => prev.map((entryItem, at) => (at === i ? { ...entryItem, amount: val } : entryItem)));
                  }}
                />
              </li>
            );
          })}
        </ul>
      </form>
      {status.state === "closed" && <p className="text-micro text-ink-500">{t("A newer message closed this allocation.")}</p>}
    </TurnCard>
  );
}

function DataTableCard({ surface, controls, density, snapshot, headerAction, onOpenIssue }: ReadOnlyBodyProps) {
  const t = useTranslate();
  const tbl = surface.order.find((c) => c.component === "DataTable")!;
  const columns = useMemo(() => readTableColumns(tbl.columns), [tbl.columns]);
  const rows = useMemo(() => readTableRows(resolve(tbl.rows, surface.data)), [tbl.rows, surface.data]);
  const rowKeys = useMemo(() => {
    const keys = new Map<Record<string, unknown>, number>();
    rows.forEach((row, index) => keys.set(row, index));
    return keys;
  }, [rows]);
  const filterCol = typeof tbl.filterColumn === "string" ? tbl.filterColumn : undefined;
  const disclosureKey = typeof tbl.disclosureKey === "string" ? tbl.disclosureKey : undefined;
  const totalCount = typeof tbl.totalCount === "number" ? tbl.totalCount : undefined;

  const filterValues = useMemo(() => {
    if (!filterCol) return [];
    const seen = new Set<string>();
    for (const r of rows) {
      const v = String(r[filterCol] ?? "").trim();
      if (v) seen.add(v);
    }
    return [...seen];
  }, [rows, filterCol]);

  const controlState = useSyncExternalStore(controls.subscribe, controls.getSnapshot, controls.getSnapshot);
  const filterVal = controlState.filter ?? "__all__";
  const sortKey = controlState.sort?.key ?? null;
  const sortAsc = controlState.sort?.asc ?? true;

  const visibleRows = useMemo(
    () => filterAndSortRows(rows, filterCol, filterVal, sortKey, sortAsc),
    [rows, filterCol, filterVal, sortKey, sortAsc],
  );

  const countText = totalCount !== undefined ? `${visibleRows.length} of ${totalCount}` : `${visibleRows.length} rows`;

  const renderCell = (col: (typeof columns)[number], row: Record<string, unknown>, isFirst: boolean): ReactNode => {
    const val = String(row[col.key] ?? "");
    let main: ReactNode = val;
    if (col.kind === "issue") {
      main = onOpenIssue ? (
        <button type="button" className="surface-issue-ref" onClick={() => onOpenIssue(val)}>
          {val}
        </button>
      ) : (
        <span className="surface-issue-ref">{val}</span>
      );
    } else if (col.kind === "status") {
      const tone = asTone(row[`${col.key}_tone`]) ?? "muted";
      main = (
        <span className="turncard-status surface-inline-status" data-tone={tone}>
          {val}
        </span>
      );
    }
    const note = isFirst && disclosureKey && typeof row[disclosureKey] === "string" ? String(row[disclosureKey]) : "";
    return (
      <>
        {main}
        {note && (
          <details className="surface-row-details">
            <summary>{t("Details")}</summary>
            <div className="surface-row-details-body">{note}</div>
          </details>
        )}
      </>
    );
  };

  return (
    <SurfaceFrame
      surface={surface} kind="table" density={density} snapshot={snapshot} label={t("Table")}
      status={{ text: countText, tone: "muted" }} headerAction={headerAction}
      icon={
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" aria-hidden="true">
          <rect x="2" y="3" width="12" height="10" rx="1.5" />
          <path d="M2 6.5h12M6.5 6.5V13" />
        </svg>
      }
    >
      {filterValues.length > 0 && (
        <div className="surface-tbl-filters" role="group" aria-label={t("Filter rows")}>
          <button
            type="button"
            className="chip chip-sans chip-btn"
            aria-pressed={filterVal === "__all__"}
            onClick={() => controls.update({ filter: "__all__" })}
          >
            {t("All")} ({rows.length})
          </button>
          {filterValues.map((fv) => (
            <button
              key={fv}
              type="button"
              className="chip chip-sans chip-btn"
              aria-pressed={filterVal === fv}
              onClick={() => controls.update({ filter: fv })}
            >
              {fv}
            </button>
          ))}
        </div>
      )}

      <div className="surface-tbl-flush">
        <table className="surface-tbl">
          <thead>
            <tr>
              {columns.map((col) => (
                <th key={col.key}>
                  {col.sortable ? (
                    <button
                      type="button"
                      onClick={() => {
                        controls.update({ sort: { key: col.key, asc: sortKey === col.key ? !sortAsc : true } });
                      }}
                    >
                      {col.label} {sortKey === col.key ? (sortAsc ? "↑" : "↓") : ""}
                    </button>
                  ) : (
                    col.label
                  )}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {visibleRows.map((row) => (
              <tr key={rowKeys.get(row)}>
                {columns.map((col, cIdx) => (
                  <td key={col.key} className={col.kind === "number" ? "num" : undefined}>
                    {renderCell(col, row, cIdx === 0)}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </SurfaceFrame>
  );
}

function CompareCard({ surface, controls, density, snapshot, headerAction }: ReadOnlyBodyProps) {
  const t = useTranslate();
  const cmp = surface.order.find((c) => c.component === "OptionCompare")!;
  const options = useMemo(() => readCompareOptions(resolve(cmp.options, surface.data)), [cmp.options, surface.data]);
  const controlState = useSyncExternalStore(controls.subscribe, controls.getSnapshot, controls.getSnapshot);
  const selectedId = controlState.option ?? (options.find((o) => o.recommended)?.id ?? options[0]?.id ?? "");

  return (
    <SurfaceFrame
      surface={surface} kind="compare" density={density} snapshot={snapshot} label={t("Comparison")}
      status={{ text: `${options.length} ${t("options")}`, tone: "muted" }} headerAction={headerAction}
      icon={
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" aria-hidden="true">
          <rect x="2" y="3" width="5" height="10" rx="1" />
          <rect x="9" y="3" width="5" height="10" rx="1" />
        </svg>
      }
    >
      <div className="surface-cmp-grid">
        {options.map((opt) => {
          const picked = opt.id === selectedId;
          return (
            <button
              key={opt.id}
              type="button"
              className="surface-opt-card"
              aria-pressed={picked}
              onClick={() => controls.update({ option: opt.id })}
            >
              <div className="surface-opt-head">
                <strong>
                  <span className="surface-opt-check" aria-hidden="true">✓</span>
                  {opt.title}
                </strong>
                {opt.badge && (
                  <span className="turncard-status surface-inline-status" data-tone={opt.badgeTone ?? (opt.recommended ? "ok" : "muted")}>
                    {opt.badge}
                  </span>
                )}
              </div>
              <dl className="surface-kv-list">
                {opt.details.map((d, idx) => (
                  <div key={`${d.label}-${idx}`} className="surface-kv-row">
                    <dt>{d.label}</dt>
                    <dd>{d.value}</dd>
                  </div>
                ))}
              </dl>
            </button>
          );
        })}
      </div>
    </SurfaceFrame>
  );
}
