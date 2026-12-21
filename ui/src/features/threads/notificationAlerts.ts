import { onPrivateReadsPaused, onPrivateSessionReset } from "../../lib/privateSession";
import { navigate } from "../../lib/useLocation";
import type {
  NotificationInbox as Inbox,
  NotificationPreferences,
} from "./humanThreadsClient";
import { playNotificationChime } from "./notificationSound";

/** The newest eligible unread alert intent already observed per room. */
const announced = new Map<string, number>();

/** Open background-tab desktop notifications keyed by room id. */
const desktopAlerts = new Map<string, Notification>();

const ANNOUNCED_PREFIX = "cadence.notif.announced.v1:";
const ANNOUNCED_CAP = 200;
export const DESKTOP_ALERTS_KEY = "cadence.desktop_alerts.v1";
const LOCAL_ASSIGNMENT_ALERTS_PREFIX = "cadence.notifications.local_assignments.v1:";

export function clearAnnouncedMemory(): void {
  announced.clear();
}

function hashStorageKey(value: string): string {
  let h1 = 0x811c9dc5;
  let h2 = 0x811c9dc5 ^ 0x9e3779b9;
  for (let i = 0; i < value.length; i += 1) {
    const c = value.charCodeAt(i);
    h1 = Math.imul(h1 ^ c, 0x01000193);
    h2 = Math.imul(h2 ^ (c + 1), 0x01000193);
  }
  return `${(h1 >>> 0).toString(16).padStart(8, "0")}${(h2 >>> 0).toString(16).padStart(8, "0")}`;
}

function readStoredAnnounced(humanId: string): Record<string, number> {
  try {
    const raw = localStorage.getItem(`${ANNOUNCED_PREFIX}${hashStorageKey(humanId)}`);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const out: Record<string, number> = {};
    for (const [k, v] of Object.entries(parsed)) {
      if (typeof v === "number" && Number.isSafeInteger(v) && v > 0) out[k] = v;
    }
    return out;
  } catch {
    return {};
  }
}

function writeStoredAnnounced(humanId: string, record: Record<string, number>): void {
  try {
    const entries = Object.entries(record);
    const bounded = entries.length > ANNOUNCED_CAP ? Object.fromEntries(entries.slice(-ANNOUNCED_CAP)) : record;
    localStorage.setItem(`${ANNOUNCED_PREFIX}${hashStorageKey(humanId)}`, JSON.stringify(bounded));
  } catch {
    // Ignore storage quota or restricted storage errors.
  }
}

export function clearStoredAnnounced(humanId?: string | null): void {
  try {
    if (humanId) {
      localStorage.removeItem(`${ANNOUNCED_PREFIX}${hashStorageKey(humanId)}`);
      return;
    }
    const remove: string[] = [];
    for (let i = 0; i < localStorage.length; i += 1) {
      const key = localStorage.key(i);
      if (key && key.startsWith(ANNOUNCED_PREFIX)) remove.push(key);
    }
    for (const key of remove) localStorage.removeItem(key);
  } catch {
    // Ignore storage access errors.
  }
}

export function closeDesktopNotifications(room?: string): void {
  if (room !== undefined) {
    const existing = desktopAlerts.get(room);
    if (existing) {
      try { existing.close(); } catch { /* ignore */ }
      desktopAlerts.delete(room);
    }
    return;
  }
  for (const n of desktopAlerts.values()) {
    try { n.close(); } catch { /* ignore */ }
  }
  desktopAlerts.clear();
}

export function desktopAlertsSupported(): boolean {
  return (
    typeof window !== "undefined" &&
    "Notification" in window &&
    typeof window.Notification?.requestPermission === "function"
  );
}

export function desktopAlertsActive(): boolean {
  if (!desktopAlertsSupported()) return false;
  if (window.Notification.permission !== "granted") return false;
  try {
    return localStorage.getItem(DESKTOP_ALERTS_KEY) === "on";
  } catch {
    return false;
  }
}

export function formatSenderPreview(
  sender: string | null | undefined,
  senderKind: "human" | "agent" | null | undefined,
  preview: string | null | undefined,
): string | null {
  const cleanPreview = preview?.trim();
  if (!cleanPreview) return null;
  const cleanSender = sender?.trim();
  if (!cleanSender) return cleanPreview;
  const label = senderKind === "agent" ? `@${cleanSender.replace(/^@+/, "")}` : cleanSender;
  return `${label}: ${cleanPreview}`;
}

export function readAssignmentAlertKeys(humanId: string | undefined): Set<string> {
  if (!humanId) return new Set();
  try {
    if (typeof localStorage === "undefined") return new Set();
    const raw = localStorage.getItem(`${LOCAL_ASSIGNMENT_ALERTS_PREFIX}${humanId}`);
    if (!raw) return new Set();
    const parsed = JSON.parse(raw) as unknown;
    return Array.isArray(parsed)
      ? new Set(parsed.filter((item): item is string => typeof item === "string"))
      : new Set();
  } catch {
    return new Set();
  }
}

export function writeAssignmentAlertKeys(humanId: string | undefined, keys: ReadonlySet<string>): void {
  if (!humanId) return;
  try {
    if (typeof localStorage === "undefined") return;
    localStorage.setItem(
      `${LOCAL_ASSIGNMENT_ALERTS_PREFIX}${humanId}`,
      JSON.stringify([...keys].slice(-64)),
    );
  } catch {
    // Best-effort client persistence only.
  }
}

/** The thread route the Threads page reads (`?h=<room>`). */
export function threadHref(room: string): string {
  return `/threads?h=${encodeURIComponent(room)}`;
}

/** Visible-thread suppression: a message in the thread the user is viewing is read, never an alert. */
export function activeRoom(): string | null {
  if (typeof window === "undefined") return null;
  if (document.visibilityState !== "visible") return null;
  const path = window.location.pathname;
  if (path !== "/threads") return null;
  return new URLSearchParams(window.location.search).get("h");
}

/** The viewer's own IANA zone, sent with every preference save. */
export function browserZone(): string {
  return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
}

/**
 * Surface only newly observed, eligible unread DM/mention intents. Advance the
 * cursor before interruption preferences so quiet/muted/visible alerts do not
 * reappear later; ordinary group posts never inherit an old mention.
 */
export function surfaceNew(
  next: Inbox,
  toast: { show: (title: string, room: string, target?: { href: string; note: string; translateNote?: boolean }) => void },
  t: (english: string) => string,
): void {
  const active = activeRoom();
  const stored = readStoredAnnounced(next.human.id);
  let dirty = false;
  let playSound = false;
  for (const g of next.groups) {
    const hash = hashStorageKey(g.room);
    const seen = Math.max(announced.get(g.room) ?? 0, stored[hash] ?? 0);
    if (g.alert_seq <= seen) {
      if ((announced.get(g.room) ?? 0) < seen) announced.set(g.room, seen);
      continue;
    }
    announced.set(g.room, g.alert_seq);
    delete stored[hash];
    stored[hash] = g.alert_seq;
    dirty = true;
    const isDm = g.kind === "dm";
    if (g.room === active || g.muted || (!isDm && !g.mention)) continue;
    if (isQuietNow(next.preferences)) continue;
    if (isDm ? !next.preferences.dm : !next.preferences.mention) continue;
    const title = t(isDm ? "New direct message in {title}" : "New mention in {title}").replace("{title}", () => g.title);
    const snippet = next.preferences.preview
      ? formatSenderPreview(g.latest_sender, g.latest_sender_kind, g.latest_preview)
      : null;
    if (snippet !== null) {
      toast.show(title, g.room, { href: threadHref(g.room), note: snippet, translateNote: false });
    } else {
      toast.show(title, g.room);
    }
    if (next.preferences.sound) playSound = true;
    if (!next.push.available && desktopAlertsActive() && typeof document !== "undefined" && document.visibilityState !== "visible") {
      try {
        closeDesktopNotifications(g.room);
        const desktop = new window.Notification(title, {
          body: snippet ?? t("Unread channel messages"),
          tag: `cadence-thread-${hash}`,
        });
        desktop.onclick = () => {
          try { window.focus(); } catch { /* ignore */ }
          navigate(threadHref(g.room));
          closeDesktopNotifications(g.room);
        };
        desktop.onclose = () => {
          if (desktopAlerts.get(g.room) === desktop) desktopAlerts.delete(g.room);
        };
        desktopAlerts.set(g.room, desktop);
      } catch {
        // Ignore restricted desktop Notification errors.
      }
    }
  }
  if (dirty) writeStoredAnnounced(next.human.id, stored);
  if (playSound) playNotificationChime();
}

/** Invalid IANA zones fail closed, matching push delivery's quiet-hours policy. */
export function isQuietNow(prefs: NotificationPreferences): boolean {
  if (prefs.quiet !== "22-08") return false;
  try {
    const hour = Number(new Intl.DateTimeFormat("en", {
      timeZone: prefs.zone,
      hour: "numeric",
      hourCycle: "h23",
    }).format(new Date()));
    return !Number.isInteger(hour) || hour < 8 || hour >= 22;
  } catch {
    return true;
  }
}

onPrivateReadsPaused(() => {
  closeDesktopNotifications();
});

onPrivateSessionReset(() => {
  closeDesktopNotifications();
  clearStoredAnnounced();
  announced.clear();
});
