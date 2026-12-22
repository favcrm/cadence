import { useTranslate } from "../../lib/locale";
import { TurnCard } from "../../ui/TurnCard";
import { useCanvas } from "./canvasStore";
import {
  closeBrowserDrawer,
  isBrowserPanelShown,
  openBrowser,
  useBrowserTab,
  type BrowserTabState,
} from "./browserStore";

export function GlobeIcon({ size = 14 }: { size?: number }) {
  return (
    <svg viewBox="0 0 24 24" width={size} height={size} fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
      <circle cx="12" cy="12" r="9" />
      <path d="M3 12h18M12 3c3 3.2 3 14.8 0 18M12 3c-3 3.2-3 14.8 0 18" />
    </svg>
  );
}

type Tone = "accent" | "warn" | "muted" | "fail";
export interface BrowserStatus {
  text: string;
  tone: Tone;
  pulse: boolean;
}

/** The one word for the tab, header and card. */
export function browserStatus(s: BrowserTabState, t: (english: string) => string): BrowserStatus {
  if (s.stop === "stopping") return { text: t("Stopping…"), tone: "warn", pulse: true };
  if (s.loadError) return { text: t("Can't load"), tone: "fail", pulse: false };
  switch (s.session?.state) {
    case "active":
      return {
        text: s.session.signedIn ? t("Reading · Read-only") : t("Reading"),
        tone: "accent",
        pulse: true,
      };
    case "handoff":
      return { text: t("Needs you"), tone: "warn", pulse: true };
    case "ended":
      return { text: t("Ended"), tone: "muted", pulse: false };
    default:
      return { text: t("No session"), tone: "muted", pulse: false };
  }
}

export const BROWSER_TONE: Record<Tone, string> = {
  accent: "var(--color-accent)",
  warn: "var(--color-warn)",
  muted: "var(--color-ink-500)",
  fail: "var(--color-fail)",
};

/** The tab's label: icon, name, a state dot, and the state in words for a
 *  screen reader. */
export function BrowserTabLabel() {
  const t = useTranslate();
  const b = useBrowserTab();
  const st = browserStatus(b, t);
  return (
    <>
      <GlobeIcon />
      <span className="sr-only">{t("Browser")}</span>
      <span className="bz-dot" style={{ "--c": BROWSER_TONE[st.tone] } as React.CSSProperties} data-pulse={st.pulse || undefined} aria-hidden />
      <span className="sr-only">{st.text}</span>
    </>
  );
}

/** Split an address for display only: scheme, real host, the rest. The host is
 *  what the URL parser reports (punycode stays punycode, never the userinfo a
 *  link can hide a look-alike host behind); nothing is matched against it. An
 *  address that does not parse is shown whole. */
function addressParts(address: string): { scheme: string; host: string; rest: string } | null {
  try {
    const u = new URL(address);
    if (!u.host) return null;
    return { scheme: `${u.protocol}//`, host: u.host, rest: `${u.pathname}${u.search}` };
  } catch {
    return null;
  }
}

/** The last page the assistant read, in the header and outside the live view
 *  only: inside it the provider's own address bar is the one that matters.
 *  One line. The path gives way first. Inline in the first row only while the
 *  whole host fits there (`hostFitsInRow`); otherwise on its own row under the
 *  header, where a host that still does not fit is clipped from its START, so
 *  the registrable end stays visible. */
export function BrowserAddress({ url }: { url: string }) {
  const t = useTranslate();
  const parts = addressParts(url);
  const displayHost = parts ? (parts.scheme === "https://" ? parts.host : `${parts.scheme}${parts.host}`) : "";
  return (
    <div className="bz-addr" aria-label={t("Page address")} title={parts ? `${parts.scheme}${parts.host}${parts.rest}` : url}>
      {parts ? (
        <>
          <b className="bz-host"><bdi>{displayHost}</bdi></b>
          {parts.rest !== "/" ? <span className="bz-rest">{parts.rest}</span> : null}
        </>
      ) : (
        <span className="bz-rest"><bdi>{url}</bdi></span>
      )}
    </div>
  );
}

/** Whether the address's whole host fits in the room the header's first row
 *  leaves it: the row's width less every other item on it and the gaps. That
 *  room does not depend on where the address sits, so moving it to its own row
 *  cannot flip the answer back. During a stop confirm the actions have their own
 *  row and are not counted. Widths are fractional, with a pixel to spare, so a
 *  rounded width never lets a host that is a fraction too wide stay and clip.
 *  An address that is not shown (a phone's sheet), or no layout at all (a test
 *  DOM), needs no row: no decision. */
export function hostFitsInRow(head: HTMLElement): boolean {
  const items = Array.from(head.children) as HTMLElement[];
  const addr = items.find((el) => el.classList.contains("bz-addr"));
  const host = addr?.querySelector<HTMLElement>(".bz-host");
  if (!addr || !host || head.clientWidth === 0 || getComputedStyle(addr).display === "none") return true;
  const cs = getComputedStyle(head);
  const gap = parseFloat(cs.columnGap) || 0;
  let room = head.getBoundingClientRect().width - (parseFloat(cs.paddingLeft) || 0) - (parseFloat(cs.paddingRight) || 0)
    - (parseFloat(cs.borderLeftWidth) || 0) - (parseFloat(cs.borderRightWidth) || 0);
  const confirm = head.hasAttribute("data-confirm");
  for (const el of items) {
    if (el === addr || el.classList.contains("cv-bar") || (confirm && el.classList.contains("bz-actions"))) continue;
    const style = getComputedStyle(el);
    if (style.display === "none" || style.position === "absolute") continue;
    room -= el.getBoundingClientRect().width + gap;
  }
  // The host's text box keeps its full width even while its box clips it.
  const text = (host.firstElementChild as HTMLElement | null) ?? host;
  return text.getBoundingClientRect().width + 1 <= room;
}

const Icon = ({ d, children }: { d?: string; children?: React.ReactNode }) => (
  <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
    {d ? <path d={d} /> : children}
  </svg>
);

/** Header dock controls: stop confirmation, in-flight stop, or handoff/active actions. */
export function BrowserActions({
  b,
  phase,
  fresh,
  wait,
  takingOver,
  onTakeover,
  onView,
  onAskStop,
  onKeep,
  onStop,
  t,
}: {
  b: BrowserTabState;
  phase: string;
  fresh: boolean;
  wait: boolean;
  takingOver: boolean;
  onTakeover: () => void;
  onView: () => void;
  onAskStop: () => void;
  onKeep: () => void;
  onStop: () => void;
  t: (english: string) => string;
}) {
  const live = phase === "active" || phase === "handoff";
  if (b.stop === "confirm") {
    return (
      <>
        <span className="bz-ask" role="alert">
          {t("Stop the session?")}
          {b.session?.signedIn ? ` ${t("Anything signed in to this session is lost.")}` : ""}
        </span>
        {/* One group: a long question never leaves either answer alone on a row. */}
        <span key="answers" className="bz-answers">
          <button key="go" type="button" className="btn btn-sm btn-danger" data-bz-act="go" onClick={onStop}>
            {t("Stop session")}
          </button>
          <button key="keep" type="button" className="btn btn-sm" data-bz-act="keep" onClick={onKeep}>
            {t("Keep it running")}
          </button>
        </span>
      </>
    );
  }
  if (b.stop === "stopping") {
    return (
      <button key="stopping" type="button" className="btn btn-sm btn-danger" disabled aria-disabled="true" aria-busy="true" aria-label={t("Stopping…")}>
        <span className="btn-spin" aria-hidden />
        <span className="bz-lbl">{t("Stopping…")}</span>
      </button>
    );
  }
  if (!live) return null;
  const spin = wait ? <span className="btn-spin" aria-hidden /> : null;
  return (
    <>
      {phase === "active" ? (
        <button
          key="takeover"
          type="button"
          className="btn btn-sm"
          data-bz-act="takeover"
          aria-disabled={takingOver || undefined}
          aria-busy={takingOver || undefined}
          aria-label={t("Take over")}
          title={t("Take over")}
          onClick={onTakeover}
        >
          {takingOver ? (
            <span className="btn-spin" aria-hidden />
          ) : (
            <Icon>
              <path d="M18 11V6a2 2 0 0 0-4 0v4M14 10V4a2 2 0 0 0-4 0v6M10 10.5V5a2 2 0 0 0-4 0v9" />
              <path d="M18 11a2 2 0 1 1 4 0v3a8 8 0 0 1-8 8h-2c-2.5 0-4.2-1-5.8-2.9L3.5 16a2 2 0 0 1 2.9-2.7L6 13.7" />
            </Icon>
          )}
          <span className="bz-lbl">{t("Take over")}</span>
        </button>
      ) : null}
      {phase === "handoff" && fresh ? (
        <button
          key="view"
          type="button"
          className="cv-iconbtn"
          data-bz-act="view"
          aria-disabled={wait || undefined}
          aria-busy={wait || undefined}
          aria-label={t("Open live view again")}
          title={t("Open live view again")}
          onClick={onView}
        >
          {spin ?? <Icon d="M20 12a8 8 0 1 1-2.3-5.7M20 4v5h-5" />}
        </button>
      ) : phase === "handoff" ? (
        <button
          key="view"
          type="button"
          className="btn btn-sm btn-primary"
          data-bz-act="view"
          aria-disabled={wait || undefined}
          aria-busy={wait || undefined}
          aria-label={t("Open live view")}
          title={t("Open live view")}
          onClick={onView}
        >
          {spin ?? <Icon d="M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5" />}
          <span className="bz-lbl">{t("Open live view")}</span>
        </button>
      ) : null}
      {/* Distinct keys: React must never reuse the Open live view node as Stop
          session when a takeover ends under the person's focus. */}
      <button
        key="stop"
        type="button"
        className="btn btn-sm btn-danger"
        data-bz-act="stop"
        aria-label={t("Stop session")}
        title={t("Stop session")}
        onClick={b.stop === "failed" ? onStop : onAskStop}
      >
        <Icon><rect x="6" y="6" width="12" height="12" rx="1.5" /></Icon>
        <span className="bz-lbl">{t("Stop session")}</span>
      </button>
    </>
  );
}

/** The thread's card for the session: a way back to a hidden tab, and to the
 *  panel when nothing else opened the drawer. Absent until there is a session
 *  to speak of. */
export function BrowserCard() {
  const t = useTranslate();
  const b = useBrowserTab();
  const canvas = useCanvas();
  if (b.availability !== "available") return null;
  const phase = b.session?.state ?? "none";
  // An ended session has nothing to open, and the card sits under the live turn.
  if (phase === "none" || phase === "ended") return null;
  const shown = isBrowserPanelShown(canvas, b);
  const statusText = browserStatus(b, t).text;
  const handoff = phase === "handoff" && !b.loadError && b.stop !== "stopping";
  const openLabel = t("Open Browser");
  // Only the real host, never the raw address (a look-alike can hide behind
  // userinfo), on a line of its own and never preceded by words that could push
  // its end out of the box: when it is too long, the START is what is clipped.
  const host = (phase === "active" || phase === "handoff") && b.session?.url ? (addressParts(b.session.url)?.host ?? "") : "";
  return (
    <div className="bz-card-wrap">
      {/* CAD-2440: the card system's summary shape, same markup and hooks. */}
      <TurnCard
        shape="button"
        kind="browser"
        className="bz-card"
        data-kind="session"
        open={shown}
        aria-label={[openLabel, statusText, host].filter(Boolean).join(" · ")}
        onClick={openBrowser}
        icon={<GlobeIcon size={16} />}
        subject={t("Browser")}
        meta={
          <>
            <span className="artmeta">{statusText}</span>
            {host ? <span className="artmeta bz-card-host" title={host}><span>{host}</span></span> : null}
          </>
        }
        trailing={handoff ? <span className="artopen">{openLabel}</span> : undefined}
      />
    </div>
  );
}

/** Header toggle for the Agent Browser drawer: gated on availability,
 *  carries the live status dot, and opens or closes the Browser tab. */
export function BrowserHeaderToggle() {
  const t = useTranslate();
  const b = useBrowserTab();
  const canvas = useCanvas();
  if (b.availability !== "available") return null;
  const shown = isBrowserPanelShown(canvas, b);
  const st = browserStatus(b, t);
  const label = `${t(shown ? "Hide Browser" : "Open Browser")} · ${st.text}`;
  return (
    <button
      type="button"
      className="btn btn-ghost bz-header-toggle"
      data-browser-toggle=""
      aria-pressed={shown}
      aria-controls="bz-panel"
      aria-label={label}
      title={label}
      onClick={() => (shown ? closeBrowserDrawer() : openBrowser())}
    >
      <GlobeIcon size={14} />
      <span
        className="bz-dot"
        style={{ "--c": BROWSER_TONE[st.tone] } as React.CSSProperties}
        data-pulse={st.pulse || undefined}
        aria-hidden
      />
    </button>
  );
}
