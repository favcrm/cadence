/**
 * Pure OAuth permission grouping, diff computation, presets, and centered popup
 * OAuth helper for Custom MCP connectors (Cloudflare matrix + Stripe diff UX).
 */

export type OAuthScopeVerb = "read" | "write" | "other";
export type OAuthModuleLevel = "off" | "read" | "write";

export interface HumanizedOAuthScope {
  scope: string;
  moduleKey: string;
  moduleLabel: string;
  verb: OAuthScopeVerb;
  description: string;
}

export interface OAuthPermissionModuleGroup {
  moduleKey: string;
  moduleLabel: string;
  readScopes: string[];
  writeScopes: string[];
  otherScopes: string[];
  allScopes: string[];
  level: OAuthModuleLevel;
}

export interface OAuthPermissionSelectionDiff {
  added: string[];
  removed: string[];
  unchanged: string[];
  dirty: boolean;
}

export interface OAuthPopupResult {
  outcome: "connected" | "cancelled" | "failed";
  connectionId: string | null;
}

const IDENTITY_SCOPES = new Set(["openid", "profile", "email", "offline_access"]);

const MODULE_LABELS: Record<string, string> = {
  bookings: "Bookings & Schedules",
  booking_payments: "Booking Payments",
  events: "Events & Check-in",
  membership: "Memberships & Tiers",
  loyalty: "Loyalty & Rewards",
  surveys: "Surveys & Forms",
  shop: "Shop & Orders",
  invoices: "Invoices & AR",
  campaigns: "Campaigns & Segments",
  blog: "CMS & Blog",
  crm: "CRM & Helpdesk",
  contacts: "Contacts & Leads",
  conversations: "Inbox Conversations",
  tasks: "CRM Tasks",
  messages: "Outbound Messages",
  artifacts: "Generated Artifacts",
  custom_fields: "Custom Fields",
  audit: "Audit Log",
};

const SCOPE_DESCRIPTIONS: Record<string, string> = {
  openid: "Verify your identity",
  profile: "View your basic workspace profile",
  "contacts:read": "Read customer profiles & leads",
  "contacts:write": "Create & update customer profiles",
  "bookings:read": "Read bookings, services & schedules",
  "bookings:write": "Create & update bookings",
  "bookings:cancel": "Cancel unpaid bookings",
  "bookings:refund": "Request booking refunds",
  "booking_payments:read": "Read recorded booking payments",
  "events:read": "Read events & registrations",
  "events:write": "Create events & attendee check-ins",
  "crm:read": "Read CRM tickets & deals",
  "crm:write": "Create & update CRM records",
  "membership:read": "Read members & tiers",
  "membership:write": "Manage memberships & plans",
  "loyalty:read": "Read points & reward balances",
  "loyalty:write": "Issue points, stamps & rewards",
  "shop:read": "Read products & orders",
  "shop:write": "Manage products & orders",
  "invoices:read": "Read invoices & payment status",
  "invoices:write": "Create & update invoices",
  "campaigns:read": "Read campaigns, segments & templates",
  "campaigns:write": "Draft & update campaigns",
  "conversations:read": "Read customer inbox conversations",
  "tasks:read": "Read CRM tasks",
  "tasks:write": "Create & update CRM tasks",
  "messages:write": "Send customer messages",
  "artifacts:write": "Create files & artifacts",
  "custom_fields:read": "Read custom fields",
  "custom_fields:write": "Create & update custom fields",
  "blog:read": "Read blog articles & categories",
  "blog:write": "Create & publish blog content",
  "surveys:read": "Read surveys & responses",
  "surveys:write": "Create & publish surveys",
  "audit:read": "Read audit history",
  "audit:write": "Create audit records",
};

function titleCaseModule(raw: string): string {
  return raw
    .split(/[_-]+/)
    .filter(Boolean)
    .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
    .join(" ");
}

/** Humanizes any `resource:action` or free-form OAuth scope string. */
export function humanizeOAuthScope(scope: string): HumanizedOAuthScope {
  const trimmed = scope.trim();
  const colonIdx = trimmed.indexOf(":");
  const dotIdx = colonIdx === -1 ? trimmed.lastIndexOf(".") : -1;
  const splitIdx = colonIdx !== -1 ? colonIdx : dotIdx;

  let moduleKey = trimmed;
  let action = "";
  if (splitIdx > 0 && splitIdx < trimmed.length - 1) {
    moduleKey = trimmed.slice(0, splitIdx);
    action = trimmed.slice(splitIdx + 1).toLowerCase();
  }

  let verb: OAuthScopeVerb = "other";
  if (action === "read" || action === "readonly" || action === "list" || action === "view") {
    verb = "read";
  } else if (
    action === "write" ||
    action === "edit" ||
    action === "manage" ||
    action === "cancel" ||
    action === "refund" ||
    action === "admin"
  ) {
    verb = "write";
  }

  const moduleLabel = MODULE_LABELS[moduleKey] ?? titleCaseModule(moduleKey);
  const description =
    SCOPE_DESCRIPTIONS[trimmed] ??
    (verb === "read"
      ? `Read ${moduleLabel}`
      : verb === "write"
        ? `Modify ${moduleLabel}`
        : `Access ${trimmed}`);

  return {
    scope: trimmed,
    moduleKey,
    moduleLabel,
    verb,
    description,
  };
}

function dedupe(values: readonly string[]): string[] {
  const out: string[] = [];
  const seen = new Set<string>();
  for (const v of values) {
    const trimmed = v.trim();
    if (!trimmed || seen.has(trimmed)) continue;
    seen.add(trimmed);
    out.push(trimmed);
  }
  return out;
}

/**
 * Groups supported + granted OAuth scopes by resource module so Cadence can
 * render a compact Cloudflare-style Off / Read / Read + Write permission matrix.
 * Identity scopes (`openid`, `profile`, etc.) are omitted from module rows.
 */
export function groupOAuthScopes(
  supportedScopes: readonly string[],
  grantedScopes: readonly string[],
): OAuthPermissionModuleGroup[] {
  const combined = dedupe([...supportedScopes, ...grantedScopes]).filter(
    (s) => !IDENTITY_SCOPES.has(s),
  );
  const grantedSet = new Set(grantedScopes.map((s) => s.trim()));
  const byModule = new Map<
    string,
    {
      moduleKey: string;
      moduleLabel: string;
      readScopes: string[];
      writeScopes: string[];
      otherScopes: string[];
      allScopes: string[];
    }
  >();

  for (const scope of combined) {
    const info = humanizeOAuthScope(scope);
    let group = byModule.get(info.moduleKey);
    if (!group) {
      group = {
        moduleKey: info.moduleKey,
        moduleLabel: info.moduleLabel,
        readScopes: [],
        writeScopes: [],
        otherScopes: [],
        allScopes: [],
      };
      byModule.set(info.moduleKey, group);
    }
    group.allScopes.push(scope);
    if (info.verb === "read") group.readScopes.push(scope);
    else if (info.verb === "write") group.writeScopes.push(scope);
    else group.otherScopes.push(scope);
  }

  return Array.from(byModule.values()).map((group) => {
    const hasWrite = group.writeScopes.some((s) => grantedSet.has(s));
    const hasRead =
      group.readScopes.some((s) => grantedSet.has(s)) ||
      group.otherScopes.some((s) => grantedSet.has(s));
    const level: OAuthModuleLevel = hasWrite ? "write" : hasRead ? "read" : "off";
    return {
      ...group,
      level,
    };
  });
}

/** Computes the target scope array for a module level change inside a group list. */
export function setModulePermissionLevel(
  groups: readonly OAuthPermissionModuleGroup[],
  currentSelectedScopes: readonly string[],
  moduleKey: string,
  nextLevel: OAuthModuleLevel,
): string[] {
  const group = groups.find((g) => g.moduleKey === moduleKey);
  if (!group) return dedupe(currentSelectedScopes);
  const groupSet = new Set(group.allScopes);
  const next = new Set(dedupe(currentSelectedScopes).filter((s) => !groupSet.has(s)));
  if (nextLevel === "read") {
    const readTargets = group.readScopes.length > 0 ? group.readScopes : group.otherScopes;
    for (const s of readTargets) next.add(s);
  } else if (nextLevel === "write") {
    for (const s of group.allScopes) next.add(s);
  }
  return Array.from(next);
}

/** Applies a coarse preset (`read_all` or `read_write_all`) across all module groups. */
export function applyPermissionPreset(
  groups: readonly OAuthPermissionModuleGroup[],
  preset: "read_all" | "read_write_all",
  currentGrantedScopes: readonly string[] = [],
): string[] {
  const preservedIdentity = dedupe(currentGrantedScopes).filter((s) => IDENTITY_SCOPES.has(s));
  const out = new Set<string>(preservedIdentity);
  for (const group of groups) {
    if (preset === "read_all") {
      const reads = group.readScopes.length > 0 ? group.readScopes : group.otherScopes;
      for (const s of reads) out.add(s);
    } else {
      for (const s of group.allScopes) out.add(s);
    }
  }
  return Array.from(out);
}

/** Computes exact added / removed / unchanged permission diff between two scope sets. */
export function computePermissionSelectionDiff(
  previousScopes: readonly string[],
  nextScopes: readonly string[],
): OAuthPermissionSelectionDiff {
  const prev = dedupe(previousScopes);
  const next = dedupe(nextScopes);
  const prevSet = new Set(prev);
  const nextSet = new Set(next);
  const added = next.filter((s) => !prevSet.has(s));
  const removed = prev.filter((s) => !nextSet.has(s));
  const unchanged = next.filter((s) => prevSet.has(s));
  return {
    added,
    removed,
    unchanged,
    dirty: added.length > 0 || removed.length > 0,
  };
}

/**
 * Computes candidate batched scopes for the Stripe-style Pre-Consent Modal:
 * - starts from existing granted scopes + current app's requested scopes
 * - optionally adds all `*:read` scopes advertised in `supportedScopes`
 * - optionally adds all write scopes advertised in `supportedScopes` (only for
 *   currently relevant / installed modules when `includeAllRead` is off, or all when on)
 */
export function computePreConsentScopes(opts: {
  existingScopes: readonly string[];
  requestedScopes: readonly string[];
  supportedScopes: readonly string[];
  includeAllRead: boolean;
  includeWrite: boolean;
}): string[] {
  const existing = dedupe(opts.existingScopes);
  const requested = dedupe(opts.requestedScopes);
  const supported = dedupe(opts.supportedScopes);
  const out = new Set<string>([...existing, ...requested]);

  if (opts.includeAllRead) {
    for (const s of supported) {
      if (IDENTITY_SCOPES.has(s)) continue;
      if (humanizeOAuthScope(s).verb === "read") out.add(s);
    }
  }

  if (opts.includeWrite) {
    const requestedModules = new Set(requested.map((s) => humanizeOAuthScope(s).moduleKey));
    for (const s of supported) {
      if (IDENTITY_SCOPES.has(s)) continue;
      const info = humanizeOAuthScope(s);
      if (info.verb === "write" && (opts.includeAllRead || requestedModules.has(info.moduleKey))) {
        out.add(s);
      }
    }
  }

  return Array.from(out);
}

/**
 * Opens an OAuth authorization flow in a centered browser popup and listens for the
 * strict same-origin `agenticos:mcp-oauth-complete` postMessage from `/v2/connections/mcp/oauth/callback`.
 * Calls `onBlocked` immediately when `window.open` returns `null` so the caller can
 * fall back to a same-tab redirect. Returns a cleanup function.
 */
export function openOAuthPopup(
  authorizationUrl: string,
  opts: {
    expectedOrigin: string;
    onComplete: (result: OAuthPopupResult) => void;
    onBlocked?: () => void;
    onClosedWithoutComplete?: () => void;
  },
): () => void {
  if (typeof window === "undefined") {
    opts.onBlocked?.();
    return () => {};
  }

  const width = 560;
  const height = 720;
  const dualLeft = typeof window.screenLeft === "number" ? window.screenLeft : window.screenX ?? 0;
  const dualTop = typeof window.screenTop === "number" ? window.screenTop : window.screenY ?? 0;
  const outerW = window.outerWidth || window.innerWidth || 1200;
  const outerH = window.outerHeight || window.innerHeight || 800;
  const left = Math.max(0, Math.round(dualLeft + (outerW - width) / 2));
  const top = Math.max(0, Math.round(dualTop + (outerH - height) / 2));
  const features = `popup=yes,width=${width},height=${height},left=${left},top=${top},resizable=yes,scrollbars=yes`;

  const popup = window.open(authorizationUrl, "cadence_mcp_oauth", features);
  if (!popup) {
    opts.onBlocked?.();
    return () => {};
  }

  let settled = false;
  let timer: ReturnType<typeof setInterval> | null = null;

  const cleanup = () => {
    window.removeEventListener("message", onMessage);
    if (timer !== null) {
      clearInterval(timer);
      timer = null;
    }
  };

  const onMessage = (event: MessageEvent<unknown>) => {
    if (event.origin !== opts.expectedOrigin) return;
    if (!event.data || typeof event.data !== "object" || Array.isArray(event.data)) return;
    const msg = event.data as Record<string, unknown>;
    if (msg.type !== "agenticos:mcp-oauth-complete" || msg.toolkit !== "custom_mcp") return;
    const outcome = msg.outcome;
    if (outcome !== "connected" && outcome !== "cancelled" && outcome !== "failed") return;
    const connectionId = typeof msg.connection_id === "string" ? msg.connection_id : null;
    settled = true;
    cleanup();
    try {
      popup.close();
    } catch {
      /* cross-origin close best-effort */
    }
    opts.onComplete({ outcome, connectionId });
  };

  window.addEventListener("message", onMessage);
  timer = setInterval(() => {
    if (settled) return;
    try {
      if (popup.closed) {
        settled = true;
        cleanup();
        opts.onClosedWithoutComplete?.();
      }
    } catch {
      /* ignore COOP check errors */
    }
  }, 400);

  return () => {
    settled = true;
    cleanup();
  };
}
