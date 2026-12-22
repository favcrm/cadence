import { useEffect, useRef } from "react";
import Button from "../../ui/Button";
import type { Installation, RemovePreview, UpgradeProposal } from "../workspace-apps/workspaceApps";
import type { HostedLifecycleAction } from "../workspace-apps/hostedPrivateLifecycle";
import { useModal } from "./shared";
import { useTranslate } from "../../lib/locale";

export interface ManageAppRemoveCardProps {
  inst: Installation;
  hosted: boolean;
  hostedAllowed: boolean;
  hostedPending: HostedLifecycleAction | null;
  removed: boolean;
  restorable: boolean;
  restoring: boolean;
  onRestore: () => void;
  onOpenRemove: () => void;
}

export function ManageAppRemoveCard({
  inst,
  hosted,
  hostedAllowed,
  hostedPending,
  removed,
  restorable,
  restoring,
  onRestore,
  onOpenRemove,
}: ManageAppRemoveCardProps) {
  const t = useTranslate();
  if (hosted && inst.source_kind !== "private") return null;
  return (
    <div className="card mcard">
      {hosted && !hostedAllowed ? (
        <>
          <h3>{t("Remove {title}").replace("{title}", () => inst.title)}</h3>
          <p>{t("Private-app removal and restore are not available in this workspace.")}</p>
        </>
      ) : removed ? (
        <>
          <h3>{t("Restore {title}").replace("{title}", () => inst.title)}</h3>
          <p>{hosted && hostedPending ? t("The app's current state could not be verified.") : restorable ? t("Removed apps restore within 30 days, with the same data.") : hosted && !Number.isSafeInteger(inst.restore_until) ? t("The restore deadline could not be verified.") : t("The restore window has closed.")}</p>
          {restorable && !hostedPending && (!hosted || hostedAllowed) && (
            <div className="mt-3">
              <Button className="btn-primary btn-sm" disabled={restoring} onClick={onRestore}>{restoring ? t("Restoring…") : t("Restore")}</Button>
            </div>
          )}
        </>
      ) : (
        <>
          <h3 className={hosted ? undefined : "text-fail"}>{t("Remove {title}").replace("{title}", () => inst.title)}</h3>
          <p>
            {hosted
              ? t("Removing this private app ends access. Its data is retained and it can be restored for 30 days.")
              : t("Takes the app and its data out of this workspace. You'll see exactly what goes before anything is deleted.")}
          </p>
          {(!hosted || (hostedAllowed && !hostedPending)) && (
            <div className="mt-3">
              <Button className="btn-danger btn-sm" onClick={onOpenRemove}>{t("Remove app…")}</Button>
            </div>
          )}
        </>
      )}
    </div>
  );
}

/** Render the daemon's compatibility receipt as one readable line per requirement. */
export function CompatibilityLines({ receipt }: { receipt: UpgradeProposal["compatibility"] }) {
  const t = useTranslate();
  if (!receipt) return null;
  if (!receipt.declared) return <p className="hint mt-2">{t("No host requirements declared.")}</p>;
  if (receipt.status === "unknown") return <p className="hint mt-2">{t("Compatibility could not be determined.")}</p>;
  if (receipt.checks.length === 0) return <p className="hint mt-2">{t("Compatibility requirements could not be read.")}</p>;
  return <ul className="hint mt-2" aria-label={t("Package compatibility")}>
    {receipt.checks.map((check, index) => {
      if (check.kind === "core") {
        const required = typeof check.required === "string" ? check.required : check.required.join(", ");
        return <li key={`core-${index}`}>Needs Cadence {required} — this host {check.host ?? "unknown"} {check.ok ? "✓" : "✗"}</li>;
      }
      const required = Array.isArray(check.required) ? check.required : [check.required];
      const supported = check.supported ?? [];
      return <li key={`contract-${check.contract ?? index}`}>
        Needs {check.contract ?? "host contract"} {required.map((major) => `v${major}`).join(", ")} — {check.ok
          ? "supported ✓"
          : `not supported (host supports ${supported.length ? supported.map((major) => `v${major}`).join(", ") : "none"}) ✗`}
      </li>;
    })}
  </ul>;
}

/**
 * The Remove confirmation: an alertdialog that takes focus, keeps Tab
 * inside and closes on Escape or Cancel (CAD-1209). Mounted only while
 * open so its focus handling starts and ends with it.
 */
export function RemoveDialog({ preview, removing, onCancel, onConfirm }: {
  preview: RemovePreview; removing: boolean; onCancel: () => void; onConfirm: () => void;
}) {
  const t = useTranslate();
  const ref = useModal<HTMLDivElement>(true, onCancel);
  return (
    <div className="scrim fixed inset-0 bg-black/50 z-50 grid place-items-center p-4" role="presentation" onClick={onCancel}>
      <div ref={ref} tabIndex={-1} className="modal card p-5 max-w-lg w-full" role="alertdialog" aria-modal="true"
        aria-labelledby="rmh" aria-describedby="rmd" onClick={(e) => e.stopPropagation()}>
        <h2 id="rmh" className="text-cardtitle font-medium text-ink-100 mb-3">Remove {preview.title}?</h2>
        <div id="rmd">
          {preview.personal_data && (
            <div className="alert warn mb-3">This app holds personal data. Its data is kept for restore.</div>
          )}
          <p className="text-label text-ink-400 mb-2">This is taken out of this workspace; its data is kept for 30 days, then deleted for good.</p>
          {preview.keeps?.data && <p className="text-label text-ink-500 mb-3">Keeps: {preview.keeps.data}</p>}
          <div className="alert info mb-4">Restorable for 30 days. Bring it back any time from Recently removed on the Apps page.</div>
          <p className="text-label text-ink-500 mb-4">Only want to pause it? Turn access off from the app's page instead — nothing is removed.</p>
        </div>
        <div className="flex gap-2 justify-end">
          <Button onClick={onCancel}>{t("Cancel")}</Button>
          <Button className="btn-danger-solid" disabled={removing} onClick={onConfirm}>
            {removing ? t("Removing…") : t("Remove {title}").replace("{title}", () => preview.title)}
          </Button>
        </div>
      </div>
    </div>
  );
}

export function HostedRemoveDialog({ inst, removing, onCancel, onConfirm }: {
  inst: Installation; removing: boolean; onCancel: () => void; onConfirm: () => void;
}) {
  const t = useTranslate();
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => { ref.current?.showModal(); }, []);
  const cancel = () => { ref.current?.close(); onCancel(); };
  return <dialog ref={ref} className="hosted-remove-dialog p-5" aria-labelledby="hosted-rmh" onCancel={(event) => { event.preventDefault(); if (!removing) cancel(); }}>
    <h1 id="hosted-rmh" className="text-cardtitle font-medium text-ink-100 mb-3">{t("Remove {title}?").replace("{title}", () => inst.title)}</h1>
    <p className="text-label text-ink-400 mb-2">{t("Installation: {id}").replace("{id}", () => inst.install_id)}</p>
    <p className="text-label text-ink-400 mb-2">{t("Removing this private app ends access. Its data is retained and it can be restored for 30 days.")}</p>
    <p className="text-label text-ink-400 mb-4">{t("Connection grants are revoked and are not restored.")}</p>
    <div className="flex gap-2 justify-end">
      <button type="button" className="btn" disabled={removing} onClick={cancel}>{t("Cancel")}</button>
      <Button variant="danger" disabled={removing} onClick={onConfirm}>{removing ? t("Removing…") : t("Remove {title}").replace("{title}", () => inst.title)}</Button>
    </div>
  </dialog>;
}
