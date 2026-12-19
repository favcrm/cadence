import { Suspense } from "react";
import type { Viewer } from "../features/projects/work";
import { isPersonalOwnerSession, settingsNavGroups } from "../features/settings/settingsNav";
import { useLocale } from "../lib/locale";
import type { Route, SettingsSection } from "../lib/router";
import type { Health, Meta, Project } from "../lib/types";
import RouteErrorBoundary from "../ui/RouteErrorBoundary";
import { ScreenLoading } from "../ui/ScreenLoading";
import {
  AdvancedCustody,
  Connections,
  Daemons,
  DocumentTypes,
  EmailAccount,
  EmailSending,
  General,
  HostedStatus,
  MasterPermissions,
  Members,
  Memory,
  ModelDefaults,
  PlatformAccount,
  Preferences,
  Security,
  SettingsLayout,
  TechnicalSupport,
  Templates,
  Update,
} from "./lazyRoutes";

export interface SettingsRoutesProps {
  route: Extract<Route, { screen: "settings" }>;
  href: string;
  search: string;
  meta: Meta;
  project: string;
  projects: Project[];
  health: Health | null | "unavailable";
  hostedBoard: boolean;
  documentsHosted: boolean;
  managedFiles: boolean;
  emailAvailable: boolean;
  settingsTarget: SettingsSection | null;
  readOnly: boolean;
  boardReadOnly: boolean;
  viewer: Viewer;
  viewerSub: string | null;
  personalIdentity: string;
  partialUpdates: boolean;
  hrefFor: (route: Route) => string;
  filterHref: (key: string) => string;
  openIssue: (id: string) => void;
  writeError: (e: unknown, verb: string) => void;
  reload: () => void;
  refresh: () => void;
}

export function SettingsRoutes({
  route,
  href,
  search,
  meta,
  project,
  projects,
  health,
  hostedBoard,
  documentsHosted,
  managedFiles,
  emailAvailable,
  settingsTarget,
  readOnly,
  boardReadOnly,
  viewer,
  viewerSub,
  personalIdentity,
  partialUpdates,
  hrefFor,
  filterHref,
  openIssue,
  writeError,
  reload,
  refresh,
}: SettingsRoutesProps) {
  const { t } = useLocale();
  return (
    <SettingsLayout
      groups={settingsNavGroups({ ...meta, hosted: hostedBoard }).map((group) => ({
        label: group.label,
        items: group.items.map((item) => ({
          label: item.label,
          icon: item.icon,
          href: hrefFor({ screen: "settings", section: item.section }),
          on: route.section === item.section,
        })),
      }))}
    >
      <RouteErrorBoundary resetKey={href} onReload={reload}>
      <Suspense fallback={<div className="px-4 lg:px-8 py-6"><ScreenLoading label={t("Loading settings…")} /></div>}>
      {/* Mount nothing that's about to redirect: its failed read would flash first. */}
      {!settingsTarget && !(route.section === "models" && meta === null) && (<>
      {route.section === "memory" && (
        <Memory project={project} projects={projects} projectHref={filterHref} onError={writeError} />
      )}
      {route.section === "models" && <ModelDefaults />}
      {/* CAD-2115: Members is hosted-only. The board names it in
          `settings_sections` when it serves the page, and a native board
          never does — so a direct link here mounts nothing, and
          `settingsRedirect` has already moved the URL off. */}
      {route.section === "members" && meta?.settings_sections?.includes("members") && (
        <Members
          viewer={viewer}
          projects={projects
            .filter((p) => !p.archived)
            .map((p) => ({ key: p.key, name: p.name?.trim() || p.key }))}
        />
      )}
      {/* CAD-2286: hosted only, offered while the board names `documents`
          in `settings_sections`. The page reads the shared probe and
          says when the lifecycle is unavailable or unsupported. */}
      {route.section === "documents" && meta?.settings_sections?.includes("documents") && (
        <DocumentTypes hosted={documentsHosted} viewer={viewer} viewerSub={viewerSub} />
      )}
      {route.section === "connections" && (route.page?.kind === "email" ? (
        <EmailSending viewer={viewer} fixedUnsubscribeAddress={Boolean(meta?.settings_sections)} focusSenders={route.page.focusSenders} />
      ) : route.page?.kind === "emailAccount" ? (
        <EmailAccount key={route.page.id} id={route.page.id} viewer={viewer} hostedBoard={Boolean(meta?.settings_sections)} />
      ) : (
        <Connections viewer={viewer} page={route.page} hostedBoard={Boolean(meta?.settings_sections)} emailAvailable={emailAvailable} />
      ))}
      {route.section === "templates" && (
        <Templates viewer={{ operator: viewer.operator, hosted: false }} />
      )}
      {route.section === "preferences" && <Preferences organizationDefault={!meta?.settings_sections} />}
      {(() => {
        const isPersonalOwner = isPersonalOwnerSession(viewer, readOnly, viewerSub);
        return (
          <>
            {route.section === "security" && meta?.settings_sections?.includes("security") && (
              <Security onSessionInvalidated={refresh} isOwner={isPersonalOwner} />
            )}
            {route.section === "support" && hostedBoard && meta.signed_in === true && meta.settings_sections?.includes("support") && (
              <TechnicalSupport search={search} />
            )}
            {route.section === "general" && (
              <General
                documentPolicy={
                  managedFiles && isPersonalOwner
                    ? { hosted: documentsHosted, viewer, viewerSub }
                    : undefined
                }
              />
            )}
          </>
        );
      })()}
      {route.section === "account" && <PlatformAccount key={personalIdentity} hosted={hostedBoard} />}
      {route.section === "daemons" && meta?.settings_sections?.includes("daemons") && (
        <Daemons onOpenIssue={openIssue} />
      )}
      {route.section === "update" && (meta?.settings_sections
        ? <HostedStatus meta={meta} canReadConnections={viewer.operator === true} partialUpdates={partialUpdates} />
        : <Update viewer={viewer} health={health} />)}
      {route.section === "custody" && <AdvancedCustody viewer={viewer} />}
      {route.section === "permissions" && <MasterPermissions viewer={{ ...viewer, boardReadOnly, signedIn: meta?.signed_in === true, sessionId: meta?.session?.id ?? null }} />}
      </>)}
      </Suspense>
      </RouteErrorBoundary>
    </SettingsLayout>
  );
}
