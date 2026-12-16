import { useState } from "react";
import { useTranslate } from "../../lib/locale";
import { resources } from "../../lib/resources";
import { EMAIL_CONNECTIONS_HREF, routePath } from "../../lib/router";
import type { Connection, ConnectionProvider } from "../../lib/types";
import { useMaybeResource } from "../../lib/useResource";
import Link from "../../ui/Link";
import { IconClose, IconConnection } from "../../ui/icons";
import { enrollmentSupport } from "../settings/connectionsView";

export interface Day0ConnectAction {
  key: "whatsapp" | "email" | "calendar_or_drive";
  label: string;
  href: string;
}

const DISMISS_KEY_PREFIX = "cadence-day0-connect-dismissed:";
const EMAIL_FIRST_ROLES = new Set(["bookkeeper", "finance", "sales", "operations"]);

function dismissStorageKey(): string {
  if (typeof window === "undefined") return `${DISMISS_KEY_PREFIX}default`;
  return `${DISMISS_KEY_PREFIX}${window.location.host || "default"}`;
}

function readDismissed(): boolean {
  try {
    if (typeof window === "undefined") return false;
    return window.localStorage.getItem(dismissStorageKey()) === "1";
  } catch {
    return false;
  }
}

function writeDismissed(): void {
  try {
    if (typeof window === "undefined") return;
    window.localStorage.setItem(dismissStorageKey(), "1");
  } catch {
    /* ignore storage unavailability */
  }
}

function currentRoleParam(): string | null {
  if (typeof window === "undefined") return null;
  const raw = new URLSearchParams(window.location.search).get("role")?.trim().toLowerCase();
  return raw || null;
}

function isEnrollable(provider: ConnectionProvider | undefined): boolean {
  return provider !== undefined && enrollmentSupport(provider).shapes.length > 0;
}

function providerHref(provider: string): string {
  return routePath({
    screen: "settings",
    section: "connections",
    page: { kind: "addProvider", provider },
  });
}

function findInstalledWabaHref(
  wabaHref: string | null | undefined,
  resolveAppPath?: (installId: string) => string | null,
): string | null {
  if (wabaHref) return wabaHref;
  const apps = resources.apps.get().data;
  if (apps && resolveAppPath) {
    const installedWaba = apps.find(
      (app) => app.name === "waba" && app.removed == null && (app.state ?? "active") === "active",
    );
    if (installedWaba) {
      const resolved = resolveAppPath(installedWaba.project);
      if (resolved) return `${resolved}?waba=connection`;
    }
  }
  return null;
}

export function buildDay0ConnectActions({
  providers,
  wabaHref,
  resolveAppPath,
}: {
  providers: readonly ConnectionProvider[] | null;
  wabaHref?: string | null;
  resolveAppPath?: (installId: string) => string | null;
}): Day0ConnectAction[] {
  const bySlug = new Map<string, ConnectionProvider>(
    (providers ?? []).map((p) => [p.provider, p]),
  );

  const installedWabaHref = findInstalledWabaHref(wabaHref, resolveAppPath);
  const favcrmWhatsapp = bySlug.get("favcrm_whatsapp");
  const genericWhatsapp = bySlug.get("whatsapp");
  const whatsappAction: Day0ConnectAction = installedWabaHref
    ? { key: "whatsapp", label: "Connect WhatsApp", href: installedWabaHref }
    : isEnrollable(favcrmWhatsapp)
      ? { key: "whatsapp", label: "Connect WhatsApp", href: providerHref(favcrmWhatsapp!.provider) }
      : isEnrollable(genericWhatsapp)
        ? { key: "whatsapp", label: "Connect WhatsApp", href: providerHref(genericWhatsapp!.provider) }
        : { key: "whatsapp", label: "Connect WhatsApp", href: routePath({ screen: "appsExplore" }) };

  const gmail = bySlug.get("gmail");
  const emailAction: Day0ConnectAction = isEnrollable(gmail)
    ? { key: "email", label: "Connect Gmail", href: providerHref("gmail") }
    : { key: "email", label: "Connect Email", href: EMAIL_CONNECTIONS_HREF };

  const calendar = bySlug.get("googlecalendar");
  const drive = bySlug.get("googledrive");
  const thirdAction: Day0ConnectAction | null = isEnrollable(calendar)
    ? { key: "calendar_or_drive", label: "Connect Google Calendar", href: providerHref("googlecalendar") }
    : isEnrollable(drive)
      ? { key: "calendar_or_drive", label: "Connect Google Drive", href: providerHref("googledrive") }
      : null;

  const actions: Day0ConnectAction[] = [whatsappAction, emailAction];
  if (thirdAction) actions.push(thirdAction);
  return actions;
}

export function orderConnectActions(
  actions: readonly Day0ConnectAction[],
  role: string | null | undefined,
): Day0ConnectAction[] {
  const normalized = role?.trim().toLowerCase() ?? "";
  const emailFirst = EMAIL_FIRST_ROLES.has(normalized);
  const rank: Record<Day0ConnectAction["key"], number> = emailFirst
    ? { email: 0, calendar_or_drive: 1, whatsapp: 2 }
    : { whatsapp: 0, email: 1, calendar_or_drive: 2 };
  return [...actions].sort((a, b) => rank[a.key] - rank[b.key]);
}

export function countEnrolledConnections(rows: readonly Connection[]): number {
  return rows.filter((row) => row.kind === "enrolled").length;
}

export default function Day0ConnectBar({
  hosted,
  readOnly,
  disabled = false,
  compact = false,
  wabaHref = null,
  resolveAppPath,
}: {
  hosted: boolean | null;
  readOnly: boolean;
  disabled?: boolean;
  compact?: boolean;
  wabaHref?: string | null;
  resolveAppPath?: (installId: string) => string | null;
}) {
  const t = useTranslate();
  const [dismissed, setDismissed] = useState<boolean>(() => readDismissed());

  const eligible = hosted === true && !readOnly && !disabled && !dismissed;
  const connections = useMaybeResource(eligible ? resources.connectionsSummary : null);
  const enrolledCount = connections?.data ? countEnrolledConnections(connections.data) : null;
  const shouldLoadProviders = eligible && enrolledCount === 0;
  const providers = useMaybeResource(shouldLoadProviders ? resources.connectionProviders : null);

  if (!eligible || enrolledCount === null || enrolledCount > 0) {
    return null;
  }

  const actions = orderConnectActions(
    buildDay0ConnectActions({
      providers: providers?.data ?? null,
      wabaHref,
      resolveAppPath,
    }),
    currentRoleParam(),
  );

  const handleDismiss = () => {
    writeDismissed();
    setDismissed(true);
  };

  return (
    <section
      className={compact ? "card px-3.5 py-3 mb-3" : "card px-4 py-3.5 mb-3"}
      data-day0-connect
      aria-label={t("Connect a business tool")}
    >
      <div className="flex items-start justify-between gap-3">
        <div className="flex items-start gap-2.5 min-w-0">
          <IconConnection size={16} className="text-accent mt-0.5 shrink-0" />
          <div className="min-w-0">
            <h2 className="text-secondary font-semibold text-ink-100">
              {t("Connect a business tool to put your AI team to work")}
            </h2>
            {!compact && (
              <p className="text-micro text-ink-400 mt-0.5">
                {t("Link WhatsApp, Gmail, or Google Drive in one click — replies and changes still ask your approval first.")}
              </p>
            )}
          </div>
        </div>
        <button
          type="button"
          className="text-ink-500 hover:text-ink-200 p-1 rounded shrink-0"
          aria-label={t("Dismiss")}
          onClick={handleDismiss}
        >
          <IconClose size={12} />
        </button>
      </div>

      <div className="mt-2.5 flex flex-wrap items-center gap-2">
        {actions.map((action, index) => (
          <Link
            key={action.key}
            href={action.href}
            data-connect-action={action.key}
            className={
              index === 0
                ? "btn btn-sm btn-primary"
                : "btn btn-sm"
            }
          >
            {t(action.label)}
          </Link>
        ))}
        <Link
          href={routePath({ screen: "settings", section: "connections" })}
          className="lnk text-micro ml-1"
        >
          {t("All connections")}
        </Link>
      </div>
    </section>
  );
}
