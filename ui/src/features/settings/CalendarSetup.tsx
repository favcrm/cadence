import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { api, ApiError } from "../../lib/api";
import { useTranslate } from "../../lib/locale";
import type { CalendarBoardSetup, ConnectionAssetsPayload } from "../../lib/types";
import Button from "../../ui/Button";
import type { HostedReturn } from "./connectionsView";
import { hostedConnectError, hostedConnectUrl, UI_HOSTED_REFUSED } from "./hostedConnect";

type Mode = "personal" | "shared";
type Load = "loading" | "unsupported" | "error" | CalendarBoardSetup;

function isLane(value: unknown): value is CalendarBoardSetup[Mode] {
  return value === null || (
    typeof value === "object" &&
    "id" in value && typeof value.id === "string" && /^con_[A-Za-z0-9_-]{1,76}$/.test(value.id) &&
    "status" in value && typeof value.status === "string" &&
    ["active", "pending", "expired", "error"].includes(value.status) &&
    "selected_calendar" in value && (value.selected_calendar === null || typeof value.selected_calendar === "string")
  );
}

function isCalendarSetup(value: unknown): value is CalendarBoardSetup {
  return value !== null && typeof value === "object" &&
    "availability" in value && typeof value.availability === "string" &&
    ["available", "disabled", "unavailable"].includes(value.availability) &&
    "can_share" in value && typeof value.can_share === "boolean" &&
    "personal" in value && isLane(value.personal) &&
    "shared" in value && isLane(value.shared) && (value.can_share || value.shared === null);
}

function isCalendarPicker(value: unknown): value is ConnectionAssetsPayload {
  return value !== null && typeof value === "object" &&
    "kind" in value && value.kind === "google_calendar" &&
    "selected" in value && (value.selected === null || typeof value.selected === "string") &&
    "assets" in value && Array.isArray(value.assets) && value.assets.every((item: unknown) =>
      item !== null && typeof item === "object" &&
      "value" in item && typeof item.value === "string" &&
      "label" in item && typeof item.label === "string" &&
      "selectable" in item && typeof item.selectable === "boolean"
    );
}

export function useCalendarSetup(enabled: boolean) {
  const [state, setState] = useState<Load>("loading");
  const [revision, setRevision] = useState(0);
  useEffect(() => {
    if (!enabled) return;
    const abort = new AbortController();
    setState("loading");
    api.calendarSetup(abort.signal).then((setup) => {
      if (!abort.signal.aborted) setState(isCalendarSetup(setup) ? setup : "error");
    }).catch((error: unknown) => {
      if (abort.signal.aborted) return;
      setState(error instanceof ApiError && error.status === 404 ? "unsupported" : "error");
    });
    return () => abort.abort();
  }, [enabled, revision]);
  const refresh = () => {
    setState("loading");
    setRevision((n) => n + 1);
  };
  return { state, refresh };
}

export default function CalendarSetup({ state, refresh, onChanged, outcome, onDismiss }: {
  state: Load;
  refresh: () => void;
  onChanged: (connectionId: string) => void;
  outcome?: HostedReturn["outcome"] | null;
  onDismiss?: () => void;
}) {
  const t = useTranslate();
  const headingId = useId();
  const heading = useRef<HTMLHeadingElement>(null);
  const reload = () => {
    heading.current?.focus();
    refresh();
  };
  const changed = (connectionId: string) => {
    reload();
    onChanged(connectionId);
  };
  if (state === "unsupported") return null;
  const needsCalendar = typeof state === "object" && state.availability === "available" && (
    (state.personal?.status === "active" && state.personal.selected_calendar === null) ||
    (state.can_share && state.shared?.status === "active" && state.shared.selected_calendar === null)
  );
  return (
    <section className="min-w-0 space-y-2 mb-4" aria-labelledby={headingId}>
      <h2 ref={heading} id={headingId} tabIndex={-1} className="slabel">Google Calendar</h2>
      {outcome && (outcome !== "connected" || needsCalendar) && (
        <div className="flex flex-wrap items-center gap-2" role={outcome === "connected" ? "status" : "alert"}>
          <p className={`text-label min-w-0 flex-1 ${outcome === "connected" ? "text-ink-300" : "text-fail"}`}>
            {outcome !== "connected"
              ? t("Google Calendar sign-in did not complete. Try again from the same access mode below.")
              : t("Choose a calendar in the access mode you connected to finish setup.")}
          </p>
          <Button size="sm" variant="ghost" onClick={onDismiss}>{t("Dismiss")}</Button>
        </div>
      )}
      {state === "loading" ? <p role="status" className="text-label text-ink-400">{t("Loading Google Calendar…")}</p> :
        state === "error" ? (
          <div className="flex flex-wrap items-center gap-2">
            <p role="alert" className="text-label text-ink-400">{t("Google Calendar setup could not be loaded.")}</p>
            <Button size="sm" onClick={reload}>{t("Retry")}</Button>
          </div>
        ) : (
          <>
            {state.availability !== "available" && (
              <p className="text-label text-ink-400">
                {state.availability === "disabled" ? t("Google Calendar enrollment is off.") : t("Google Calendar setup is unavailable.")}
              </p>
            )}
            <div className="settings-rows">
              <CalendarLane key={state.personal?.id ?? "personal"} mode="personal" lane={state.personal} available={state.availability === "available"} refresh={reload} onChanged={changed} />
              {state.can_share === true && <CalendarLane key={state.shared?.id ?? "shared"} mode="shared" lane={state.shared} available={state.availability === "available"} refresh={reload} onChanged={changed} />}
            </div>
          </>
        )}
    </section>
  );
}

function CalendarLane({ mode, lane, available, refresh, onChanged }: {
  mode: Mode;
  lane: CalendarBoardSetup[Mode];
  available: boolean;
  refresh: () => void;
  onChanged: (connectionId: string) => void;
}) {
  const t = useTranslate();
  const titleId = useId();
  const selectId = useId();
  const pickerCancelId = useId();
  const warningId = useId();
  const disconnectCancelId = useId();
  const returnFocus = useRef<string | null>(null);
  const mounted = useRef(false);
  useLayoutEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [picker, setPicker] = useState<ConnectionAssetsPayload | null>(null);
  const [showReconnect, setShowReconnect] = useState(false);
  const [draft, setDraft] = useState("");
  const [confirmDisconnect, setConfirmDisconnect] = useState(false);
  const personal = mode === "personal";
  const active = lane?.status === "active";
  const hasChoices = picker?.assets.some((asset) => asset.selectable) === true;
  useLayoutEffect(() => {
    const focusId = confirmDisconnect ? disconnectCancelId :
      picker !== null ? (hasChoices ? selectId : pickerCancelId) : returnFocus.current;
    if (focusId !== null) document.getElementById(focusId)?.focus();
    if (!confirmDisconnect && picker === null) returnFocus.current = null;
  }, [confirmDisconnect, disconnectCancelId, hasChoices, picker, pickerCancelId, selectId]);

  const connect = async () => {
    setBusy(true);
    setError(null);
    try {
      const raw = hostedConnectUrl(await api.calendarConnect(mode, lane?.id));
      if (!mounted.current) return;
      const url = raw === null ? null : new URL(raw);
      if (url === null || url.username || url.password || url.pathname !== "/v2/connectors/google-calendar/consent") {
        setError(UI_HOSTED_REFUSED);
        return;
      }
      window.location.assign(url.href);
    } catch (cause) {
      if (!mounted.current) return;
      if (cause instanceof ApiError && cause.status === 409 && cause.code === "disabled") {
        refresh();
      } else {
        setError(hostedConnectError(cause));
      }
    } finally {
      setBusy(false);
    }
  };

  const choose = async (openerId: string) => {
    if (lane === null) return;
    setBusy(true);
    setError(null);
    try {
      const assets = await api.calendarAssets(lane.id);
      if (!isCalendarPicker(assets)) throw new Error("Invalid Calendar assets");
      if (!mounted.current) return;
      returnFocus.current = openerId;
      setShowReconnect(false);
      setPicker(assets);
      setDraft(assets.selected ?? "");
    } catch {
      setShowReconnect(true);
      setError("Google Calendar could not list your calendars.");
    } finally {
      setBusy(false);
    }
  };

  const pin = async () => {
    if (lane === null || !picker?.assets.some((asset) => asset.value === draft && asset.selectable)) return;
    setBusy(true);
    setError(null);
    try {
      const { asset } = await api.calendarPin(lane.id, draft);
      if (asset.kind !== "google_calendar" || asset.value !== draft) throw new Error("Unconfirmed calendar pin");
      returnFocus.current = null;
      setPicker(null);
      onChanged(lane.id);
    } catch {
      setError("Could not confirm that the calendar was pinned. Reload before retrying.");
    } finally {
      setBusy(false);
    }
  };

  const disconnect = async () => {
    if (lane === null || !confirmDisconnect) return;
    setBusy(true);
    setError(null);
    try {
      const response = await api.calendarDisconnect(lane.id);
      if (response.revoked !== true || response.connection_id !== lane.id) throw new Error("Unconfirmed disconnect");
      returnFocus.current = null;
      setConfirmDisconnect(false);
      onChanged(lane.id);
    } catch {
      setError("Could not confirm that Google Calendar was disconnected. Reload before retrying.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="min-w-0 space-y-2 px-3 py-2.5" aria-labelledby={titleId}>
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="min-w-0 space-y-1">
          <h3 id={titleId} className="text-label font-medium text-ink-100">{personal ? t("User only") : t("Workspace shared")}</h3>
          <p className="text-label text-ink-400 break-words">{personal ? t("Only you can use the calendar you select.") : t("Authorised members and agents can use the calendar you select.")}</p>
          {lane !== null && <p className="text-label text-ink-300 break-words">{active ? lane.selected_calendar ?? t("No calendar pinned") : t("Reconnect needed")}</p>}
        </div>
        {!confirmDisconnect && picker === null && (
          <div className="flex flex-wrap gap-1.5">
            {available && (active ? (
              <Button id={`${titleId}-choose`} size="sm" loading={busy} onClick={(event) => void choose(event.currentTarget.id)}>{t("Choose calendar")}</Button>
            ) : (
              <Button size="sm" loading={busy} onClick={() => void connect()}>{lane === null ? t("Connect Google Calendar") : t("Reconnect Google Calendar")}</Button>
            ))}
            {available && active && showReconnect && (
              <Button size="sm" disabled={busy} onClick={() => void connect()}>{t("Reconnect Google Calendar")}</Button>
            )}
            {lane !== null && (
              <Button id={`${titleId}-disconnect`} size="sm" disabled={busy} onClick={(event) => {
                returnFocus.current = event.currentTarget.id;
                setError(null);
                setConfirmDisconnect(true);
              }}>{t("Disconnect account")}</Button>
            )}
          </div>
        )}
      </div>
      {picker !== null && (
        <form noValidate className="space-y-2" aria-labelledby={titleId} onSubmit={(event) => { event.preventDefault(); if (!busy) void pin(); }}>
          {hasChoices ? (
            <div className="grid gap-1 max-w-sm">
              <label htmlFor={selectId} className="text-label text-ink-200">{t("Calendar to pin")}</label>
              <select id={selectId} name="calendar" className="input w-full min-w-0" value={draft} disabled={busy} onChange={(event) => setDraft(event.target.value)}>
                <option value="">{t("Choose calendar")}</option>
                {picker.assets.map((asset) => <option key={asset.value} value={asset.value} disabled={!asset.selectable}>{asset.label}</option>)}
              </select>
            </div>
          ) : <p className="text-label text-ink-400">{t("No calendars are available to pin for this connection.")}</p>}
          <div className="flex flex-wrap gap-1.5">
            <Button size="sm" type="submit" variant="primary" loading={busy} disabled={draft === picker.selected || !picker.assets.some((asset) => asset.value === draft && asset.selectable)}>{t("Pin calendar")}</Button>
            <Button id={pickerCancelId} size="sm" variant="ghost" disabled={busy} onClick={() => { setPicker(null); setError(null); }}>{t("Cancel")}</Button>
          </div>
        </form>
      )}
      {confirmDisconnect && (
        <div className="space-y-2" role="group" aria-labelledby={titleId} aria-describedby={warningId}>
          <p id={warningId} className="text-label text-ink-400">{t("Disconnecting stops future reads. It does not delete earlier results.")}</p>
          <div className="flex flex-wrap gap-1.5">
            <Button size="sm" variant="danger" loading={busy} onClick={() => void disconnect()}>{t("Disconnect account")}</Button>
            <Button id={disconnectCancelId} size="sm" variant="ghost" disabled={busy} onClick={() => { setConfirmDisconnect(false); setError(null); }}>{t("Cancel")}</Button>
          </div>
        </div>
      )}
      {error && <p className="text-label text-fail break-words" role="alert">{t(error)}</p>}
    </section>
  );
}
