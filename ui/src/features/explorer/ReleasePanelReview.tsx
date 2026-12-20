import type {
  AccessDiff,
  InstallCheck,
  UpgradeProposal,
} from "../workspace-apps/workspaceApps";
import { accessLines } from "./releasePanelModel";

/** The reviewed access as added/removed/changed slots, never invented. */
export function AccessReview({
  diff,
  fresh,
  t,
}: {
  diff: AccessDiff | undefined;
  fresh: boolean;
  t: (s: string) => string;
}) {
  const rows = accessLines(diff);
  const empty =
    rows.added.length === 0 &&
    rows.removed.length === 0 &&
    rows.changed.length === 0;
  return (
    <div>
      <h3>{t("Access")}</h3>
      {empty ? (
        <p>
          {fresh
            ? t("This release declares no access changes to review.")
            : t("No access changes from the installed release.")}
        </p>
      ) : (
        <ul>
          {rows.added.map((slot) => (
            <li key={`a-${slot}`}>
              {t("Added")}: {slot}
            </li>
          ))}
          {rows.changed.map((slot) => (
            <li key={`c-${slot}`}>
              {t("Changed")}: {slot}
            </li>
          ))}
          {rows.removed.map((slot) => (
            <li key={`r-${slot}`}>
              {t("Removed")}: {slot}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** The daemon's compatibility receipt as readable lines; an undetermined
 * answer is shown as such and blocks Apply upstream via `compatible`. */
export function CompatibilityLines({
  proposal,
  compatible,
  t,
}: {
  proposal: InstallCheck | UpgradeProposal;
  compatible: boolean;
  t: (s: string) => string;
}) {
  const receipt = proposal.compatibility;
  if (!receipt) return <p>{t("No host requirements declared.")}</p>;
  if (!receipt.declared) return <p>{t("No host requirements declared.")}</p>;
  if (receipt.status === "unknown")
    return <p>{t("Compatibility could not be determined.")}</p>;
  if (receipt.checks.length === 0) {
    return (
      <p>
        {compatible
          ? t("Compatible with this workspace.")
          : t("Compatibility requirements could not be read.")}
      </p>
    );
  }
  return (
    <ul>
      {receipt.checks.map((check, index) => {
        if (check.kind === "core") {
          const required =
            typeof check.required === "string"
              ? check.required
              : check.required.join(", ");
          return (
            <li key={`core-${index}`}>
              {t("Needs Cadence {required} — this host {host}")
                .replace("{required}", required)
                .replace("{host}", check.host ?? "unknown")}{" "}
              {check.ok ? "✓" : "✗"}
            </li>
          );
        }
        const required = Array.isArray(check.required)
          ? check.required
          : [check.required];
        const supported = check.supported ?? [];
        return (
          <li key={`contract-${check.contract ?? index}`}>
            {check.ok
              ? t("Needs {contract} {required} — supported")
                  .replace("{contract}", check.contract ?? "host contract")
                  .replace(
                    "{required}",
                    required.map((major) => `v${major}`).join(", "),
                  )
              : t(
                  "Needs {contract} {required} — not supported (host supports {supported})",
                )
                  .replace("{contract}", check.contract ?? "host contract")
                  .replace(
                    "{required}",
                    required.map((major) => `v${major}`).join(", "),
                  )
                  .replace(
                    "{supported}",
                    supported.length
                      ? supported.map((major) => `v${major}`).join(", ")
                      : "none",
                  )}{" "}
            {check.ok ? "✓" : "✗"}
          </li>
        );
      })}
    </ul>
  );
}
