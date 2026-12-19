import type { DocumentsProbe } from "../features/documents/documentsClient";
import { presetPresentation } from "../features/projects/presetModel";
import { useLocale } from "../lib/locale";
import type { Route } from "../lib/router";
import type { Meta, Project } from "../lib/types";
import { wikiAvailable } from "../lib/wikiAvailable";
import Link from "../ui/Link";
import SectionTabs from "../ui/SectionTabs";

export interface ProjectSubnavProps {
  route: Route;
  meta: Meta;
  projects: Project[];
  workflowsOn: boolean;
  documentsHosted: boolean;
  documentsProbeData: DocumentsProbe | null | undefined;
  viewedProjectArchived: boolean;
  viewedProjectViewerReadOnly: boolean;
  viewedProjectSlug: string | null;
  hrefFor: (route: Route) => string;
}

export function ProjectSubnav({
  route,
  meta,
  projects,
  workflowsOn,
  documentsHosted,
  documentsProbeData,
  viewedProjectArchived,
  viewedProjectViewerReadOnly,
  viewedProjectSlug,
  hrefFor,
}: ProjectSubnavProps) {
  const { t } = useLocale();
  return (
    <>
      {(route.screen === "issue" || (route.screen === "projects" && route.slug)) && (
        <SectionTabs
          label={route.screen === "issue" ? route.project : route.slug!}
          tabs={[
            {
              label: "Overview",
              href: hrefFor({ screen: "projects", slug: route.screen === "issue" ? route.project : route.slug, section: "overview" }),
              on: route.screen === "projects" && route.section === "overview",
            },
            // CAD-2240: the project timeline is a hosted-board read.
            ...(meta?.hosted !== true ? [] : [{
              label: presetPresentation(
                projects.find((p) => p.key === (route.screen === "issue" ? route.project : route.slug))?.preset,
              ).activityTabLabel,
              href: hrefFor({
                screen: "projects",
                slug: route.screen === "issue" ? route.project : route.slug,
                section: "timeline",
              }),
              on: route.screen === "projects" && route.section === "timeline",
            }]),
            {
              label: "Work",
              href: hrefFor({
                screen: "projects",
                slug: route.screen === "issue" ? route.project : route.slug,
                section: "issues",
              }),
              on: route.screen === "issue" || route.section === "issues",
            },
            {
              label: "Plan",
              href: hrefFor({
                screen: "projects",
                slug: route.screen === "issue" ? route.project : route.slug,
                section: "plan",
              }),
              on: route.screen === "projects" && (route.section === "plan" || route.section === "milestones" || route.section === "epics"),
            },
            ...(!wikiAvailable(meta) && !workflowsOn ? [] : [{
              label: "Context",
              href: hrefFor({
                screen: "projects",
                slug: route.screen === "issue" ? route.project : route.slug,
                section: wikiAvailable(meta) ? "context" : "workflows",
              }),
              on: route.screen === "projects" && (route.section === "context" || route.section === "workflows"),
            }]),
            ...(!documentsHosted || documentsProbeData?.kind !== "available" ? [] : [{
              label: "Documents",
              href: hrefFor({
                screen: "projects",
                slug: route.screen === "issue" ? route.project : route.slug,
                section: "documents",
              }),
              on: route.screen === "projects" && route.section === "documents",
            }]),
            ...(!(
              projects.find((p) => p.key === (route.screen === "issue" ? route.project : route.slug))?.financials_enabled ||
              (route.screen === "projects" && route.section === "financials")
            ) ? [] : [{
              label: "Financials",
              href: hrefFor({
                screen: "projects",
                slug: route.screen === "issue" ? route.project : route.slug,
                section: "financials",
              }),
              on: route.screen === "projects" && route.section === "financials",
            }]),
            // CAD-1950: access is a property of the project, so its
            // control lives on the project page rather than in a list.
            {
              label: "Settings",
              href: hrefFor({
                screen: "projects",
                slug: route.screen === "issue" ? route.project : route.slug,
                section: "settings",
              }),
              on: route.screen === "projects" && route.section === "settings",
            },
          ]}
        />
      )}
      {viewedProjectArchived && viewedProjectSlug && (
        <div
          role="status"
          className="flex flex-wrap items-center justify-between gap-2 border-b border-amber-500/30 bg-amber-500/10 px-4 lg:px-8 py-2 text-label text-ink-200"
        >
          <span>{t("This project is archived · Read-only")}</span>
          {!(route.screen === "projects" && route.section === "settings") && (
            <Link
              className="lnk"
              href={hrefFor({ screen: "projects", slug: viewedProjectSlug, section: "settings" })}
            >
              {t("Manage in settings")}
            </Link>
          )}
        </div>
      )}
      {!viewedProjectArchived && viewedProjectViewerReadOnly && viewedProjectSlug && (
        <div
          role="status"
          className="flex flex-wrap items-center justify-between gap-2 bg-ink-900/60 px-4 lg:px-8 py-2 text-label text-ink-300"
        >
          <span>{t("Viewer access · Read-only")}</span>
        </div>
      )}
    </>
  );
}
