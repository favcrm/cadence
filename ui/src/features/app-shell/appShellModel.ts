import type { ReactNode } from "react";
import type { AppDisplayI18n } from "../workspace-apps/appLocale";
import type { MediaChatAttach } from "../workspace-apps/screen/screenLifecycle";
import { screenTag } from "../workspace-apps/screen/screenProjection";
import type { ScreenDrawerSize, ScreenNavigation } from "../workspace-apps/screen/screenProtocol";
import type { RoutePatch } from "../workspace-apps/screen/screenRoute";
import { isSocialContent } from "../workspace-apps/socialContentSupport";
import type { AppContext, Installation } from "../workspace-apps/workspaceApps";
import type { ChatBinding, ChatScope } from "./chat/types";
import type { ConversationLinkRequest } from "./conversationClient";
import type { HostScope } from "./hostActions";

export type ParsedConversationLink = Omit<ConversationLinkRequest, "visit"> & { key: string };
export type OutletView = "list" | "new";

export function rawQueryValues(rawQuery: string, parameter: string): (string | null)[] {
  const values: (string | null)[] = [];
  for (const part of rawQuery.split("&")) {
    const separator = part.indexOf("=");
    const rawName = separator < 0 ? part : part.slice(0, separator);
    let name: string;
    try {
      name = decodeURIComponent(rawName.replace(/\+/g, " "));
    } catch {
      continue;
    }
    if (name !== parameter) continue;
    const rawValue = separator < 0 ? "" : part.slice(separator + 1);
    try {
      values.push(decodeURIComponent(rawValue.replace(/\+/g, " ")));
    } catch {
      values.push(null);
    }
  }
  return values;
}

/** Read host selectors only. Membership and current scope are checked
 *  separately against the installation's list and verified shell binding. */
export function parseConversationLink(href: string): ParsedConversationLink | null {
  const queryStart = href.indexOf("?");
  if (queryStart < 0) return null;
  const rawQuery = href.slice(queryStart + 1).split("#", 1)[0];
  const params = new URLSearchParams(rawQuery);
  const values = params.getAll("conversation");
  if (values.length === 0) return null;
  const rawValues = rawQueryValues(rawQuery, "conversation");
  const contextValues = params.getAll("ctx");
  const rawContexts = rawQueryValues(rawQuery, "ctx");
  let contextTarget: string | null = null;
  let contextError: string | null = null;
  if (contextValues.length > 1 || rawContexts.length > 1) {
    contextError = "This conversation link names more than one context — nothing was opened.";
  } else if (contextValues.length === 1 && (rawContexts.length !== 1 || rawContexts[0] === null)) {
    contextError = "This conversation link has a malformed context — nothing was opened.";
  } else if (contextValues.length === 1 && contextValues[0] === "") {
    contextError = "This conversation link does not name an active context — nothing was opened.";
  } else if (contextValues.length === 1) {
    contextTarget = contextValues[0];
  }
  const invalid = (error: string): ParsedConversationLink => ({
    key: JSON.stringify(["invalid", values, rawValues, contextTarget, contextError, error]),
    target: null,
    error,
    contextTarget,
    contextError,
  });
  if (values.length > 1 || rawValues.length > 1) {
    return invalid("This link names more than one conversation — nothing was opened.");
  }
  if (values.length !== 1 || rawValues.length !== 1 || rawValues[0] === null) {
    return invalid("This link has a malformed conversation id — nothing was opened.");
  }
  if (values[0] === "") {
    return invalid("This link does not name a conversation — nothing was opened.");
  }
  return {
    key: JSON.stringify(["target", values[0], contextTarget, contextError]),
    target: values[0],
    error: null,
    contextTarget,
    contextError,
  };
}

/** Verified installation identity for the board-level App menu.
 *  Reported only from the shell's HTTP receipt — never the bare
 *  route — so a forged installId cannot conjure menu entries. */
export interface ActiveInstallation {
  installId: string;
  kind: string;
  title: string;
  navigation?: ScreenNavigation | null;
  i18n?: AppDisplayI18n | null;
}

export interface AppShellHeaderTargets {
  breadcrumbs: HTMLElement | null;
  actions: HTMLElement | null;
}

/** Installed screen receives only the trusted native chat handoff and
 *  the shell's one verified app scope (CAD-1560). */
export type AppShellScreenChildren = (
  onMediaAttach: MediaChatAttach,
  contextId: string,
  screen: {
    /** CAD-1615 / CAD-1777 — the board-wide drawer the app screen may ask
     *  for. Absent for a read-only or screen-reader view, so its frames
     *  cannot drive it. `independent` marks a negotiated
     *  `screen-surfaces.v1` request, which the shell mounts as its own
     *  fixed child overlay instead of promoting the primary. */
    onScreenDrawer?: (mode: "outlet" | "drawer", surface?: string, independent?: boolean, size?: "narrow" | "wide") => void;
    onRoute?: (patch: RoutePatch, navigation: ScreenNavigation) => void;
    presentation: "outlet" | "drawer";
    /** The fixed overlay target the primary portals its child
     *  drawer frame into; null while the overlay is closed. */
    drawerTarget: HTMLElement | null;
    /** A connect that left the board asked for this drawer surface to be
     *  re-opened on return; null when the return named none. */
    restoreDrawer: { surface: string; size?: ScreenDrawerSize } | null;
    /** The outlet opened it (or the screen cannot mount): drop the hint. */
    onRestoreDrawerConsumed: () => void;
    /** The screen went away: the drawer closes with it. */
    onScreenClosed: () => void;
    /** Verified `(installation, contexts)` already fetched by AppShell so WorkspaceApp does not re-fetch or block on it. */
    initialScope?: { installation: Installation; contexts: AppContext[] };
    /** Notify AppShell of the mounted screen lifecycle so one unified loading surface spans the entire transition. */
    onScreenState?: (state: "loading" | "ready" | "fallback") => void;
    /** Suppress the child screen's duplicate overlay while AppShell renders the single unified loading surface. */
    suppressLoadingOverlay?: boolean;
  },
) => ReactNode;

export type { ChatBinding, ChatScope };

/** The chat send's App scope: empty wants plain chat, a selected but
 *  inactive context blocks early, otherwise the server proves the
 *  binding on send. Pure — unit-tested through the mounted suite. */
export function chatBinding({ installId, wanted, known, activeIds }: {
  installId: string;
  wanted: string;
  known: boolean;
  activeIds: string[];
}): ChatBinding {
  if (wanted === "") return { scope: null, error: null };
  if (known && !activeIds.includes(wanted)) {
    return {
      scope: null,
      error: `Context “${wanted}” is not active in this installation — pick a current one before sending.`,
    };
  }
  return { scope: { install_id: installId, context_id: wanted }, error: null };
}

/** The apps the shell sets up a General context for: an installation that
 *  mounts a screen (portable or Social's native workspace) and has none. */
export function wantsGeneralContext(installation: Installation | null): installation is Installation {
  return (
    installation !== null &&
    installation.removed == null &&
    (isSocialContent(installation) || screenTag(installation) !== null)
  );
}

export function contextLabel(contexts: AppContext[], contextId: string): string | null {
  if (!contextId) return null;
  return contexts.find((c) => c.id === contextId)?.config.label ?? null;
}

/** The daemon-stamped App binding on an entry's payload, if verified. */
export function entryApp(payload: unknown): {
  install_id: string;
  context_id: string;
} | null {
  const app = (payload as { app?: unknown } | null)?.app;
  if (!app || typeof app !== "object") return null;
  const row = app as Record<string, unknown>;
  if (row.verified !== true || typeof row.install_id !== "string" || typeof row.context_id !== "string") {
    return null;
  }
  return { install_id: row.install_id, context_id: row.context_id };
}

/**
 * CAD-813: the most recent operator chat message the daemon stamped
 * with exactly `scope`'s verified App binding — the only
 * `message_id` a proposal-request mint may name. Entries read back
 * from the shared master-thread store are the source: a pending send
 * or a foreign-scope message never qualifies. `null` when the
 * operator has not sent a scoped message in this App yet.
 */
export function latestScopedChatMessage(
  state: { entries?: { role?: string; message?: string | null; payload?: unknown }[] } | null,
  scope: HostScope,
): string | null {
  if (scope.contextId === "") return null;
  const entries = state?.entries ?? [];
  for (let i = entries.length - 1; i >= 0; i--) {
    const entry = entries[i];
    if (entry.role !== "operator" || typeof entry.message !== "string") continue;
    const bound = entryApp(entry.payload);
    if (bound?.install_id === scope.installId && bound.context_id === scope.contextId) {
      return entry.message;
    }
  }
  return null;
}
