import { useTranslate } from "../../lib/locale";
import type { ActionContext } from "./screen/screenActions";
import type {
  AppContext,
  Installation,
  WorkspaceAppSnapshot,
} from "./workspaceApps";

export type Section =
  | "Board"
  | "Library"
  | "Runs"
  | "Needs you"
  | "Publish"
  | "Settings"
  | "Schedule"
  | "Sources";
/** CAD-1137: the app page's snapshot — the same read set the cache stores. */
export type Snapshot = WorkspaceAppSnapshot;

/** Display-only stale content while AppShell obtains fresh scope receipts.
 *  This never mounts the app screen or any workspace controls. */
export function WorkspaceAppCachedPreview({
  snapshot,
  contextId,
}: {
  snapshot: Snapshot;
  contextId: string | null;
}) {
  const t = useTranslate();
  const context = contextId === null
    ? null
    : snapshot.contexts.find((value) =>
      value.id === contextId && value.install_id === snapshot.installation.install_id && value.state === "active",
    ) ?? null;
  const runs = context
    ? snapshot.runs.filter((run) => run.install_id === snapshot.installation.install_id && run.context_id === context.id).slice(0, 3)
    : [];
  return (
    <section className="card px-4 py-5" aria-label={t("Cached workspace preview")} role="status">
      <p className="text-micro text-ink-500">{t("Previously viewed · verifying access")}</p>
      <h2 className="mt-1 text-cardtitle font-medium text-ink-100">
        {snapshot.installation.title || snapshot.installation.name}
      </h2>
      {context ? (
        <>
          <p className="mt-1 text-micro text-ink-500">{context.config.label}</p>
          {runs.length > 0 ? (
            <ul className="mt-4 space-y-2" aria-label={t("Previously viewed runs")}>
              {runs.map((run) => (
                <li key={run.id} className="rounded border border-line/50 px-3 py-2">
                  <span className="text-label text-ink-200">{run.snapshot.workflow.title}</span>
                  <span className="ml-2 text-micro text-ink-500">{run.state}</span>
                </li>
              ))}
            </ul>
          ) : (
            <p className="mt-3 text-label text-ink-400">{t("No recent activity in this context.")}</p>
          )}
        </>
      ) : (
        <p className="mt-3 text-label text-ink-400">{t("Workspace details will appear after access is verified.")}</p>
      )}
    </section>
  );
}

/** The installed version, shown where the app's own name is — an update is
 *  only visible to a person who can see what is installed. */
export function AppVersion({ version }: { version?: string }) {
  if (!version) return null;
  return <span className="text-micro text-ink-500" data-app-version={version}> · v{version}</span>;
}

export type SocialDestination = { contextId: string; conversationId: string };
export type DestinationProof = {
  visitKey: string;
  selectionEpoch: number;
  installId: string;
  contextId: string;
  conversationId: string;
  ownerSignature: string;
  conversationAsOf: number;
};
export type ReadyOwnerSnapshot = { snapshot: Snapshot; signature: string; context: AppContext };
export type SavedContextInvocation = {
  action: ActionContext;
  visitKey: string | null;
  href: string;
  selectionEpoch: number;
};

export function sameInstallation(left: Installation, right: Installation): boolean {
  return left.install_id === right.install_id && left.version === right.version && left.digest === right.digest;
}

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

export function workspaceHrefMatches(path: string, installId: string, appKey?: string): boolean {
  const prefix = "/app-installations/";
  if (path.startsWith(prefix) && !path.slice(prefix.length).includes("/")) {
    try { return decodeURIComponent(path.slice(prefix.length)) === installId; }
    catch { return false; }
  }
  const appPrefix = "/apps/";
  if (!appKey || !path.startsWith(appPrefix) || path.slice(appPrefix.length).includes("/")) return false;
  try { return decodeURIComponent(path.slice(appPrefix.length)) === appKey; }
  catch { return false; }
}

export function parseSocialDestination(href: string, installId: string, appKey?: string): SocialDestination | null {
  const queryStart = href.indexOf("?");
  const path = queryStart < 0 ? href : href.slice(0, queryStart);
  if (!workspaceHrefMatches(path, installId, appKey)) return null;
  if (queryStart < 0) return null;
  const rawQuery = href.slice(queryStart + 1).split("#", 1)[0];
  const params = new URLSearchParams(rawQuery);
  const contextIds = params.getAll("ctx");
  const rawContextIds = rawQueryValues(rawQuery, "ctx");
  const conversationIds = params.getAll("conversation");
  const rawConversationIds = rawQueryValues(rawQuery, "conversation");
  if (
    contextIds.length !== 1 || rawContextIds.length !== 1 ||
    conversationIds.length !== 1 || rawConversationIds.length !== 1 ||
    rawContextIds[0] === null || rawConversationIds[0] === null ||
    contextIds[0] === "" || conversationIds[0] === "" ||
    contextIds[0] !== rawContextIds[0] || conversationIds[0] !== rawConversationIds[0]
  ) return null;
  return { contextId: contextIds[0], conversationId: conversationIds[0] };
}
