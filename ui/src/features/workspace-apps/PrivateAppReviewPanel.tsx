import { ApiError } from "../../lib/apiError";
import { useTranslate } from "../../lib/locale";
import type { HostedPrivateReview, PrivateReview } from "./privateAppUpload";
import type { Installation } from "./workspaceApps";

/** Renders requested access, technical details, and review warnings/errors for a checked private app. */
export function PrivateAppReviewPanel({ review, installation, hostedReview, provenance, error, errorRequestId }: {
  review: PrivateReview;
  installation?: Installation;
  hostedReview: HostedPrivateReview | null;
  provenance: { url: string; digest: string } | null;
  error: string | null;
  errorRequestId: string | null;
}) {
  const t = useTranslate();
  return (
    <>
      <section aria-label={t("Requested access")} className="pa-section">
        <h4 className="pa-legend">{t("Requested access")}</h4>
        <div className="pa-perm-card">
          <div className="pa-perm-row">
            <span className="pa-perm-k">{t("Connections")}</span>
            <span className="pa-perm-v break-words">
              {review.declared.connections.length
                ? review.declared.connections.join(", ")
                : <span className="text-ink-400">{t("No named connections requested.")}</span>}
            </span>
          </div>
          <div className="pa-perm-row">
            <span className="pa-perm-k">{t("Capabilities")}</span>
            <div className="pa-perm-v">
              {Object.keys(review.declared.capabilities).length === 0 ? (
                <span className="text-ink-400">{t("No separate access grants requested.")}</span>
              ) : (
                <ul className="list-disc pl-4 space-y-1">
                  {Object.entries(review.declared.capabilities).map(([name, value]) => (
                    <li key={name} className="break-words">
                      {describeCapability(value, t)} <span className="text-ink-400 num">({name})</span>
                    </li>
                  ))}
                </ul>
              )}
            </div>
          </div>
          {review.screens.length > 0 && (
            <div className="pa-perm-row">
              <span className="pa-perm-k">{t("Screens")}</span>
              <div className="pa-perm-v space-y-1.5">
                {review.screens.map((screen) => (
                  <div key={screen.tag} className="space-y-0.5">
                    <p>{t("Screen operations")}: {screen.operations === null ? t("Not declared") : screen.operations.length === 0 ? t("None") : null}</p>
                    {screen.operations && screen.operations.length > 0 && (
                      <ul className="list-disc break-words pl-4">
                        {screen.operations.map((operation) => <li key={operation}>{screenOperationLabel(operation, t)}</li>)}
                      </ul>
                    )}
                    <p className="break-words text-ink-400">{t("Screen tools")}: {screen.tools === null ? t("Not declared") : screen.tools.join(", ") || t("None")}</p>
                  </div>
                ))}
              </div>
            </div>
          )}
          {review.screens.some((screen) => screen.remote_image_origins.length > 0) && (
            <div className="pa-perm-row">
              <span className="pa-perm-k">{t("Loads images from")}</span>
              <span className="pa-perm-v break-all">
                {review.screens.flatMap((screen) => screen.remote_image_origins).join(", ")}
              </span>
            </div>
          )}
          {(installation || review.target) && (
            <div className="pa-perm-row">
              <span className="pa-perm-k">{t("Changes since installed version")}</span>
              <div className="pa-perm-v">
                {review.access.connections.added.length === 0 && review.access.connections.removed.length === 0 && Object.keys(review.access.capabilities).length === 0 ? (
                  <span className="text-ink-400">{t("No declared access changes.")}</span>
                ) : (
                  <ul className="list-disc pl-4 space-y-1">
                    {review.access.connections.added.map((name) => <li key={`add-${name}`}>{t("Added connection")}: <code>{name}</code></li>)}
                    {review.access.connections.removed.map((name) => <li key={`remove-${name}`}>{t("Removed connection")}: <code>{name}</code></li>)}
                    {Object.entries(review.access.capabilities).map(([name, change]) => (
                      <li key={name} className="break-words">
                        {name}: {change.before && <>{describeCapability(change.before, t)} → </>}
                        {change.after ? describeCapability(change.after, t) : t("Removed")}
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            </div>
          )}
        </div>
        {review.previousScreens && JSON.stringify(review.previousScreens) !== JSON.stringify(review.screens) && (
          <p className="text-label text-warn">{t("Screen access changed. Review the details below.")}</p>
        )}
      </section>

      <details className="pa-tech-details">
        <summary>{t("Technical details")}</summary>
        <div className="mt-3 space-y-2 break-words text-micro text-ink-300">
          <p>{t("App")}: <code>{review.name}</code></p>
          <p>{t("Package digest")}: <code className="break-all">{review.digest}</code></p>
          {(provenance || hostedReview) && <>
            <p>{t("GitHub release URL")}: <code className="break-all">{hostedReview?.source ?? provenance?.url}</code></p>
            <p>{t("Downloaded ZIP SHA-256")}: <code className="break-all">{hostedReview?.zipSha256 ?? provenance?.digest}</code></p>
          </>}
          {Object.entries(review.declared.capabilities).map(([name, value]) =>
            <p key={name}><code>{name}</code>: {formatCapability(value)}</p>)}
          {Object.entries(review.access.capabilities).map(([name, { before, after }]) => (
            <p key={`change-${name}`}><code>{name}</code>: {before && <>{formatCapability(before)} → </>}{after ? formatCapability(after) : t("Removed")}</p>
          ))}
          {review.previousScreens && <ScreenList label={t("Previous screen access")} entries={review.previousScreens} />}
          <ScreenList label={t("Screen access in this version")} entries={review.screens} />
          {review.structural
            ? <section><h4>{t("Package changes")}</h4>{(["added", "changed", "removed"] as const).map((kind) =>
                <p key={kind}>{t(kind === "added" ? "Added" : kind === "changed" ? "Changed" : "Removed")}: {review.structural?.[kind].join(", ") || t("None")}</p>)}</section>
            : <p>{t("Package files")}: {review.files.join(", ")}</p>}
        </div>
      </details>

      {((hostedReview?.willRevokeGrants === true || review.willRevokeGrants === true) ||
        ((hostedReview?.willRevokeGrants ?? review.willRevokeGrants) !== false &&
          ((installation && review.digest !== installation.digest) || (review.target && review.digest !== review.target.digest)))) && (
        <p className="alert warn">
          {(() => {
            const count = hostedReview?.activeBindingsCount ?? review.activeBindingsCount;
            return typeof count === "number" && count > 0
              ? t("Updating this app revokes {count} connection or tool grants. Reconnect them after the update.")
                  .replace("{count}", () => String(count))
              : t("Updating this app revokes its connection and tool grants. Reconnect them after the update.");
          })()}
        </p>
      )}
      <p className="alert warn">{t("This check does not scan for secrets or review app behavior.")}</p>
      {review.warnings && <p className="alert fail" role="alert">{t("The package reported warnings. Resolve them before installing.")}</p>}
      {error && (
        <div className="space-y-1">
          <p className="alert fail" role="alert">{error}</p>
          {errorRequestId && <p className="text-micro text-ink-400 num">Ref: {errorRequestId}</p>}
        </div>
      )}
    </>
  );
}

export function packageCheckError(cause: unknown, source: "upload" | "github"): string {
  if (cause instanceof ApiError) {
    if (cause.status === 403) return "Only a current workspace owner can install private apps.";
    if (source === "upload" && cause.status === 404) return "Private app uploads are not available on this workspace yet.";
    switch (cause.code) {
      case "host_incompatible": return "This package requests features or platform tools this workspace does not support.";
      case "app_exists": return "An app with this name already exists in this workspace.";
      case "installation_stale": return "The app or package changed. Check it again before installing.";
      case "github_release_url":
      case "github_asset_not_found": return "Use a ZIP link from a tagged public GitHub release.";
      case "github_asset_unpinned": return "This release has no ZIP checksum. Upload the ZIP instead.";
      case "github_asset_changed": return "The ZIP no longer matches its release checksum. Check the release again.";
      case "payload_too_large": return "Choose a non-empty ZIP no larger than 8 MiB.";
      case "content_type": return "Choose a ZIP app package.";
      case "invalid_archive":
      case "manifest_invalid": return cause.message || "The package structure or manifest is invalid.";
      case "capability_unavailable": return "This workspace cannot verify the package right now. Try again shortly.";
    }
    if (cause.code && cause.message && cause.message.length <= 240 &&
        cause.message !== "The package check failed." &&
        cause.message !== "The GitHub package could not be fetched.") {
      return cause.message;
    }
  }
  return source === "github"
    ? "The GitHub package could not be fetched or checked. Check the release URL and try again."
    : "The package could not be checked. Check the ZIP and try again.";
}

type Capability = PrivateReview["declared"]["capabilities"][string];

function screenOperationLabel(operation: string, t: (english: string) => string): string {
  switch (operation) {
    case "calendar.query": return t("Read workspace calendar items, including task and routine titles");
    case "routines.list": return t("Read workspace routines");
    case "connections.assets": return t("Read connected account lists");
    case "connections.connect": return t("Start connecting a workspace account");
    case "connections.ads.campaigns": return t("Import existing ad campaigns and 7-day reporting from connected ad accounts");
    case "connections.ads.report.accounts": return t("List connected Meta ad accounts for live reporting");
    case "connections.ads.report.read": return t("Read live reporting metrics from a connected Meta ad account");
    case "catalog.call": return t("Run a granted platform tool with app data");
    case "mcp.connections.list": return t("List connected external MCP providers");
    case "mcp.connect": return t("Start connecting an external MCP provider");
    case "mcp.call": return t("Read data from a connected external MCP provider");
    case "mcp.write": return t("Perform write actions through a connected external MCP provider");
    case "smtp.test-send": return t("Send a test email through the configured account");
    default: return operation;
  }
}

function describeCapability(value: Capability, t: (english: string) => string): string {
  if (value.capability === "file.upload") return t("Attach files to this app");
  if (value.effect === "send") return t("Publish through a connected account");
  if (value.capability === "catalog.tool" && value.action === "invoke")
    return t(value.effect === "read" ? "Read with an approved tool" : "Prepare drafts with an approved tool");
  const effect = t(value.effect === "read" ? "Read from a connected account" : "Prepare drafts with a connected account");
  return `${effect} · ${value.capability.replace(/[.-]/g, " ")} / ${value.action.replace(/_/g, " ")}`;
}

function formatCapability(value: Capability): string {
  return `${value.capability} v${value.version} / ${value.action} / ${value.resource_kind} (${value.effect})`;
}

function ScreenList({ label, entries }: { label: string; entries: PrivateReview["screens"] }) {
  const t = useTranslate();
  return <div className="text-label"><p className="text-ink-400">{label}</p>{entries.map((screen) => <div key={screen.tag}>
    <p><code>{screen.tag}</code> · {screen.host_contract ?? t("No host contract")}</p>
    <p>{t("Operations")}: {screen.operations === null ? t("Not declared") : screen.operations.join(", ") || t("None")}</p>
    <p>{t("Platform tools")}: {screen.tools === null ? t("Not declared") : screen.tools.join(", ") || t("None")}</p>
    <p>{t("Remote image origins")}: {screen.remote_image_origins.join(", ") || t("None")}</p>
  </div>)}</div>;
}
