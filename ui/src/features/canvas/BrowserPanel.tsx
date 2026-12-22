import { useEffect, useLayoutEffect, useRef, useState, type FocusEvent } from "react";
import { createPortal } from "react-dom";
import { useTranslate } from "../../lib/locale";
import { validateWebUrl } from "../../lib/urlInput";
import { IconClose } from "../../ui/icons";
import { EmptyState } from "../app-shell/shared/States";
import { previewBrowser, viewBrowser, type BrowserPreview } from "./browserClient";
import {
  alertBrowser,
  browserSnapshot,
  cancelStop,
  confirmStop,
  needsStopConfirm,
  refreshBrowser,
  requestStop,
  startBrowserSession,
  takeoverBrowserSession,
  useBrowserTab,
} from "./browserStore";
import {
  BROWSER_TONE,
  BrowserActions,
  BrowserAddress,
  GlobeIcon,
  browserStatus,
  hostFitsInRow,
} from "./BrowserPanelParts";

export {
  BrowserCard,
  BrowserHeaderToggle,
  BrowserTabLabel,
  GlobeIcon,
  browserStatus,
  type BrowserStatus,
} from "./BrowserPanelParts";

/** How long a live view may take to load before it is given up on. */
const FRAME_WAIT_MS = 20000;

type ViewerState =
  | { phase: "idle" }
  | { phase: "connecting" }
  | {
      phase: "loading" | "open";
      url: string;
      n: number;
      /** True once this open frame stayed read-only across handoff -> active. */
      handedBack: boolean;
      /** True while "Open live view again" fetches a fresh URL over an existing frame. */
      reopening: boolean;
    };

/** The origin of a URL, or null when it does not parse. */
function originOf(value: string): string | null {
  try {
    return new URL(value).origin;
  } catch {
    return null;
  }
}

/**
 * The Browser tab's panel. Rendered while the tab exists and merely hidden
 * when another tab is active, so a live view in progress survives a tab
 * switch. The viewer URL lives only in this component's state, from the
 * person's click until the frame is torn down, and every teardown resets the
 * viewer to idle so the next open fetches a fresh URL. Failures the person
 * has to act on are toasts (`alertBrowser`); the panel itself stays plain.
 */
export default function BrowserPanel({ conversation, active, sheet, expanded, canExpand, onExpand, onClose, tabRow }: {
  conversation: string;
  active: boolean;
  sheet: boolean;
  expanded: boolean;
  canExpand: boolean;
  onExpand: () => void;
  onClose: () => void;
  tabRow?: HTMLElement | null;
}) {
  const t = useTranslate();
  const b = useBrowserTab();
  const [viewer, setViewer] = useState<ViewerState>({ phase: "idle" });
  const [startUrl, setStartUrl] = useState("");
  const [urlError, setUrlError] = useState<string | null>(null);
  const [preview, setPreview] = useState<BrowserPreview | null>(null);
  const attempt = useRef(0);
  const frames = useRef(0);
  const dockRef = useRef<HTMLDivElement | null>(null);
  const root = useRef<HTMLDivElement | null>(null);
  const heading = useRef<HTMLElement | null>(null);
  // The control inside the panel that last held focus. Cleared the moment
  // focus leaves the panel on purpose; used only if that very node is removed.
  const claim = useRef<HTMLElement | null>(null);
  const st = browserStatus(b, t);
  const phase = b.session?.state ?? "none";
  const live = phase === "active" || phase === "handoff";
  const stopping = b.stop === "stopping";
  const viewing = viewer.phase === "loading" || viewer.phase === "open";
  // A handback tears a frame that is still loading down, and so does any
  // other non-handoff phase. A stop in flight does not: the view stays (inert)
  // until the stop has succeeded. A frame already open when the person presses
  // Done stays view-only (inert) while the assistant reads on: the same node,
  // never reloaded — even if a "Open live view again" reopen was in flight.
  const viewOnly = phase === "active" && viewer.phase === "open";
  // A new takeover never inherits the frame kept view-only: the person sees the
  // assistant's new request and opens a fresh view on purpose. It is hidden in
  // the same render the takeover arrives in (no moment where it takes input),
  // then torn down.
  const carried = phase === "handoff" && viewing && viewer.handedBack;
  const fresh = viewing && !carried;
  const showFrame = viewing && ((phase === "handoff" && !carried) || viewOnly);
  const asking = phase === "handoff" && !stopping && !showFrame;
  const wait = viewer.phase === "connecting" || (viewing && viewer.reopening && phase === "handoff");
  const starting = b.action === "starting";
  const takingOver = b.action === "taking_over";
  const frameBusy = wait || starting || takingOver || (showFrame && viewer.phase === "loading");
  const loadingUrl = showFrame && viewer.phase === "loading" ? viewer.url : null;
  const instructions = b.session?.instructions ?? "";
  const quota = b.session?.quota ?? null;

  // Where the header puts the address: inline while its whole host fits, else
  // on its own row. Measured again when the header or any item in it resizes,
  // on the next frame so the move never feeds back into the same observation.
  const head = useRef<HTMLElement | null>(null);
  const [addrBelow, setAddrBelow] = useState(false);
  const addrUrl = live && !showFrame ? b.session?.url ?? "" : "";
  const docked = tabRow !== undefined;
  useLayoutEffect(() => {
    const el = head.current;
    if (!el || !addrUrl) {
      setAddrBelow(false);
      return;
    }
    const measure = () => setAddrBelow(!hostFitsInRow(el));
    measure();
    if (typeof ResizeObserver === "undefined") return;
    let frame = 0;
    const ro = new ResizeObserver(() => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(measure);
    });
    ro.observe(el);
    for (const item of Array.from(el.children)) ro.observe(item);
    return () => {
      cancelAnimationFrame(frame);
      ro.disconnect();
    };
  }, [addrUrl, b.stop, phase, viewing, wait, sheet, expanded, st.text, docked]);

  useEffect(() => {
    if (viewOnly) {
      if (!viewer.handedBack || viewer.reopening) {
        if (viewer.reopening) attempt.current++;
        setViewer((v) => (v.phase === "open" ? { ...v, handedBack: true, reopening: false } : v));
      }
      return;
    }
    if (phase !== "handoff" || carried) {
      if (viewer.phase !== "idle") {
        attempt.current++;
        setViewer({ phase: "idle" });
      }
    }
  }, [phase, viewOnly, carried, viewer]);

  // Clicking directly into a cross-origin iframe from outside the panel moves
  // `document.activeElement` to the iframe without firing `focusin` on `#bz-panel`.
  useEffect(() => {
    if (!active || !showFrame) return;
    const onWindowBlur = () => {
      const at = document.activeElement;
      if (at instanceof HTMLIFrameElement && box.current?.contains(at)) {
        claim.current = at;
      }
    };
    window.addEventListener("blur", onWindowBlur);
    return () => window.removeEventListener("blur", onWindowBlur);
  }, [active, showFrame]);

  // Focus inside the visible frame goes with the takeover: it moves to the
  // tab, or the heading, never onto Stop, and only if the person is still
  // where the view was. An inactive tab keeps its hands off focus.
  const box = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    if (!active || !viewOnly) return;
    const at = document.activeElement;
    if (at !== document.body && !(at && box.current?.contains(at))) return;
    claim.current = null;
    (document.getElementById("bz-tab") ?? heading.current)?.focus();
  }, [active, viewOnly]);

  // The frame is refused by the board's own CSP: say so now. Only an enforced
  // `frame-src` violation for the viewer's own origin counts. (A frame refused
  // by the provider's X-Frame-Options or frame-ancestors, or one that answers
  // with an error page, still fires `load`: nothing here can tell.)
  useEffect(() => {
    if (loadingUrl === null) return;
    const viewerOrigin = originOf(loadingUrl);
    const giveUp = () => {
      setViewer({ phase: "idle" });
      alertBrowser("Couldn't load the live view. Check your connection, or it may not be allowed on this board yet.");
    };
    const onViolation = (e: Event) => {
      const ev = e as Event & { effectiveDirective?: string; disposition?: string; blockedURI?: string };
      if (ev.disposition === "report" || ev.effectiveDirective !== "frame-src") return;
      if (viewerOrigin === null || originOf(ev.blockedURI ?? "") !== viewerOrigin) return;
      giveUp();
    };
    document.addEventListener("securitypolicyviolation", onViolation);
    // A frame that never answers is reported, not left spinning.
    const id = setTimeout(giveUp, FRAME_WAIT_MS);
    return () => {
      document.removeEventListener("securitypolicyviolation", onViolation);
      clearTimeout(id);
    };
  }, [loadingUrl]);

  // The control that held focus was removed (Stop, a refused frame): focus
  // must not fall to the page. It goes to the retry on a failure, and
  // otherwise to the tab, or to the panel's heading when the strip has no tab.
  // Once, and never when the person has moved on: a focus that left the panel
  // cleared the claim, and a focus that is still somewhere is left alone.
  useEffect(() => {
    const was = claim.current;
    if (!active || was === null || was.isConnected || document.activeElement !== document.body) return;
    claim.current = null;
    const specific =
      b.stop === "failed" ? '[data-bz-act="stop"]'
      : phase === "handoff" && !fresh ? '[data-bz-act="view"]'
      : null;
    (specific ? root.current?.querySelector<HTMLElement>(specific) : null)?.focus();
    if (document.activeElement === document.body) (document.getElementById("bz-tab") ?? heading.current)?.focus();
  });

  // A fast 503: the focus the stop left on the dock (or nowhere) goes to the retry.
  useEffect(() => {
    if (b.stop !== "failed") return;
    const at = document.activeElement;
    // Nowhere, the dock, or the places the rescue parks focus while a stop is
    // in flight (the heading or the tab): all of them are the panel's, not the person's choice.
    if (at === document.body || at === dockRef.current || at === heading.current || at === document.getElementById("bz-tab")) {
      root.current?.querySelector<HTMLElement>('[data-bz-act="stop"]')?.focus();
    }
  }, [b.stop]);

  const onFocusIn = (e: FocusEvent<HTMLElement>) => { claim.current = e.target; };
  const onFocusOut = (e: FocusEvent<HTMLElement>) => {
    const to = e.relatedTarget as Node | null;
    // To nothing (a click on bare page) or to anything outside the panel.
    if ((to === null && e.target.isConnected) || (to !== null && !e.currentTarget.contains(to))) claim.current = null;
  };

  // Focus a control in the panel, but only if the person's focus is still in
  // the panel (or nowhere): a late answer must never pull keystrokes away from
  // the chat draft, least of all into the provider's page.
  const focusSoon = (selector: string) => requestAnimationFrame(() => {
    const at = document.activeElement;
    if (at !== document.body && !root.current?.contains(at)) return;
    root.current?.querySelector<HTMLElement>(selector)?.focus();
  });

  const openView = async () => {
    const mine = ++attempt.current;
    const had = fresh;
    if (had) {
      setViewer((v) => (v.phase === "loading" || v.phase === "open" ? { ...v, reopening: true } : v));
    } else {
      setViewer({ phase: "connecting" });
    }
    try {
      const r = await viewBrowser(conversation);
      if (mine !== attempt.current) return;
      if (r.kind === "not_in_handoff") {
        // The takeover is over: the read that follows says so.
        setViewer({ phase: "idle" });
        void refreshBrowser();
        return;
      }
      setViewer({ phase: "loading", url: r.url, n: ++frames.current, handedBack: false, reopening: false });
      // Into the frame only if the person is still where they clicked (the
      // button, or nowhere) and nothing else has been opened since: a stop
      // confirm or the chat draft keeps the keystrokes.
      requestAnimationFrame(() => {
        const at = document.activeElement;
        if (at !== document.body && at?.getAttribute("data-bz-act") !== "view") return;
        if (browserSnapshot().stop !== "idle") return;
        root.current?.querySelector<HTMLElement>("[data-bz-frame]")?.focus();
      });
    } catch {
      if (mine !== attempt.current) return;
      // A failed reopen leaves the frame the person already has.
      if (had) {
        setViewer((v) => (v.phase === "loading" || v.phase === "open" ? { ...v, reopening: false } : v));
      } else {
        setViewer({ phase: "idle" });
      }
      alertBrowser("Couldn't open the live view.");
    }
  };

  const ask = () => {
    const confirming = needsStopConfirm(browserSnapshot());
    requestStop();
    if (confirming) focusSoon('[data-bz-act="keep"]');
  };
  const keep = () => {
    cancelStop();
    focusSoon('[data-bz-act="stop"]');
  };
  const stop = () => {
    void confirmStop();
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    // Esc cancels a pending stop first; only then does it reach the drawer.
    if (e.key === "Escape" && b.stop === "confirm") {
      e.preventDefault();
      keep();
    }
  };

  const onView = () => { if (!wait) void openView(); };
  const onStart = async (e?: React.FormEvent) => {
    e?.preventDefault();
    if (starting) return;
    const trimmed = startUrl.trim();
    if (trimmed !== "") {
      const checked = validateWebUrl(trimmed, { allowHttp: true });
      if (!checked.ok) {
        setUrlError(t(checked.error));
        return;
      }
      setUrlError(null);
      setStartUrl(checked.url);
      if (await startBrowserSession(checked.url)) void openView();
      return;
    }
    setUrlError(null);
    if (await startBrowserSession("")) void openView();
  };
  const onTakeover = async () => {
    if (takingOver) return;
    if (await takeoverBrowserSession()) void openView();
  };

  useEffect(() => {
    if (!active || phase !== "active" || showFrame) {
      setPreview(null);
      return;
    }
    let cancelled = false;
    void previewBrowser(conversation).then((shot) => {
      if (!cancelled) setPreview(shot);
    }).catch(() => {
      if (!cancelled) setPreview(null);
    });
    return () => { cancelled = true; };
  }, [active, conversation, phase, showFrame, b.session?.url]);

  const hasDock = b.stop === "confirm" || stopping || live;
  const signedInReading = phase === "active" && b.session?.signedIn === true;
  const showPreview = phase === "active" && !showFrame && preview !== null;
  const canvasActions = sheet ? null : <>
    <button type="button" className="cv-iconbtn" onClick={onExpand} disabled={!canExpand} aria-pressed={expanded} aria-label={t("Expand canvas")} title={t("Expand canvas")}>
      <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
        {expanded ? <path d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5" /> : <path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5" />}
      </svg>
    </button>
    <button type="button" className="cv-iconbtn" onClick={onClose} aria-label={t("Close canvas")}><IconClose size={12} /></button>
  </>;

  return (
    <div
      className="bz-panel"
      role="tabpanel"
      id="bz-panel"
      aria-labelledby={docked ? "bz-tab" : "bz-heading"}
      hidden={!active}
      ref={root}
      onKeyDown={onKeyDown}
      onFocus={onFocusIn}
      onBlur={onFocusOut}
    >
      {tabRow && createPortal(canvasActions, tabRow)}
      <header ref={head} className="cv-head bz-head" hidden={docked && !live && !hasDock && !frameBusy} data-confirm={b.stop === "confirm" || undefined} data-addr={addrBelow ? "below" : undefined}>
        {sheet && !docked ? (
          <button type="button" className="cv-iconbtn cv-back" onClick={onClose} aria-label={t("Back to chat")}>
            <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
              <path d="m15 18-6-6 6-6" />
            </svg>
          </button>
        ) : null}
        {!docked && <span className="bz-globe"><GlobeIcon size={14} /></span>}
        {(!docked || signedInReading) && <span className="bz-title">
          {!docked && <b id="bz-heading" tabIndex={-1} ref={heading}>{t("Browser")}</b>}
          <span className="bz-badge" style={{ "--c": BROWSER_TONE[st.tone] } as React.CSSProperties} role="status" title={docked ? st.text : undefined}>
            {signedInReading ? (
              <svg viewBox="0 0 24 24" width="11" height="11" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
                <rect x="4" y="11" width="16" height="10" rx="2" />
                <path d="M8 11V7a4 4 0 0 1 8 0v4" />
              </svg>
            ) : null}
            {docked ? <span className="sr-only">{st.text}</span> : st.text}
          </span>
        </span>}
        {live && !showFrame && b.session?.url ? <BrowserAddress url={b.session.url} /> : <span className="bz-gap" />}
        {hasDock ? (
          <div className="bz-actions" ref={dockRef} data-bz-dock tabIndex={-1} role="group" aria-label={t("Browser session actions")}>
            <BrowserActions
              b={b}
              phase={phase}
              fresh={fresh}
              wait={wait}
              takingOver={takingOver}
              onTakeover={() => void onTakeover()}
              onView={onView}
              onAskStop={ask}
              onKeep={keep}
              onStop={stop}
              t={t}
            />
          </div>
        ) : null}
        {!docked && canvasActions}
        {frameBusy ? (
          <div className="cv-bar" aria-hidden data-bz-loading>
            <i className="cv-bar-run" />
          </div>
        ) : null}
      </header>
      {/* Fixed slots, whatever the rest shows (stopping, a failed stop, a failed
          read): React must never remount the frame, which would load the bearer
          URL again. The frame is inert while the session is being stopped:
          nothing typed into a view that is going away reaches the page. */}
      <div className="cv-body bz-body" data-canvas-body data-frame={(showFrame || showPreview) || undefined}>
        {!live ? (
          <div className="bz-empty" data-phase={phase} data-limit={b.action === "quota_limit" || undefined}>
            <span className="bz-empty-icon" aria-hidden="true">
              <GlobeIcon size={18} />
            </span>
            <EmptyState title={b.action === "quota_limit" ? t("Workspace browser limit reached") : phase === "ended" ? t("Session ended") : t("No browser session")} />
            <p className="bz-empty-sub">
              {b.action === "quota_limit"
                ? t("Stop an active session or wait for idle close.")
                : phase === "ended"
                  ? t("Enter a site to open a fresh session.")
                  : t("Open a live browser you and your assistant can share.")}
            </p>
            <div className="bz-launch-wrap">
              <form className="bz-launch" noValidate onSubmit={(e) => void onStart(e)}>
                <div className="bz-url-field">
                  <span className="bz-url-prefix" aria-hidden="true">
                    <GlobeIcon size={13} />
                  </span>
                  <input
                    type="url"
                    inputMode="url"
                    autoCapitalize="none"
                    autoCorrect="off"
                    spellCheck={false}
                    className="bz-url-input"
                    value={startUrl}
                    onChange={(e) => {
                      setStartUrl(e.target.value);
                      if (urlError !== null) setUrlError(null);
                    }}
                    placeholder="example.com"
                    aria-label={t("Starting URL")}
                    aria-invalid={urlError !== null || undefined}
                    aria-describedby={urlError !== null ? "bz-url-err" : "bz-url-hint"}
                    disabled={starting}
                  />
                </div>
                <button
                  type="submit"
                  className="btn btn-sm btn-primary"
                  data-bz-act="start"
                  aria-disabled={starting || undefined}
                  aria-busy={starting || undefined}
                >
                  {starting ? <span className="btn-spin" aria-hidden /> : null}
                  <span>{t("Start browser")}</span>
                </button>
              </form>
              {urlError !== null ? (
                <p id="bz-url-err" className="bz-url-error" role="alert">
                  {urlError}
                </p>
              ) : (
                <p id="bz-url-hint" className="bz-launch-hint">
                  {t("https:// is added automatically · leave blank for a new tab")}
                </p>
              )}
            </div>
            {quota ? (
              <p className="bz-quota">
                {`${quota.active} / ${quota.limit} ${t("active")}`}
              </p>
            ) : null}
          </div>
        ) : null}
        {asking && instructions ? (
          <div className="bz-says">
            <small>{t("Your assistant:")}</small>
            <p id="bz-says-t">{instructions}</p>
            <p className="bz-says-note">{t("Read-only for your assistant once you finish.")}</p>
          </div>
        ) : null}
        {showPreview ? (
          <div className="bz-preview">
            <img src={`data:image/jpeg;base64,${preview.data}`} alt={t("Current browser page")} />
          </div>
        ) : null}
        {showFrame && (viewer.phase === "loading" || viewer.phase === "open") ? (
          <div className="bz-viewer" ref={box} data-phase={viewer.phase} inert={stopping || viewOnly || undefined}>
            <iframe
              key={viewer.n}
              data-bz-frame
              title={t("Live view")}
              src={viewer.url}
              // The provider's page needs its own scripts and forms; it is a
              // different origin (the client refuses the board's own), so none
              // of this reaches the board.
              sandbox="allow-scripts allow-same-origin allow-forms"
              referrerPolicy="no-referrer"
              onLoad={() => setViewer((v) => (v.phase === "loading" ? { ...v, phase: "open" } : v))}
            />
          </div>
        ) : null}
        {/* Outside the inert box, which assistive tech skips; always mounted so live announcements fire reliably. */}
        <span className="sr-only" role="status">{viewOnly ? t("Live view, view only while the assistant reads.") : ""}</span>
      </div>
    </div>
  );
}
