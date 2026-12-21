import { useTranslate } from "../../../lib/locale";
import Button from "../../../ui/Button";
import Link from "../../../ui/Link";
import { resourceAppView, resourceHref } from "../assistantResourceNavigation";
import { openAppView, useCanvas } from "../../canvas/canvasStore";
import {
  formatUsdMicros,
  type Operation,
  RECORD_FIELDS,
  recordFieldText,
  resultValues,
  STANDING_LABELS,
  standingLabel,
} from "./assistantOperationsModel";

export function AssistantOperationCard({ operation, installId, contextId, busy, decide, appPath, screenTag, appLabel }: {
  operation: Operation;
  installId: string;
  contextId: string;
  busy: boolean;
  decide: (operation: Operation, decision: "allow_once" | "allow_always" | "deny") => void;
  /** The verified canonical `/apps/<key>` path for resource links; null means no link. */
  appPath: string | null;
  /** The installed screen's tag; with it a resource link can open in the canvas. */
  screenTag: string | null;
  appLabel: string | null;
}) {
  const t = useTranslate();
  // The canvas shows once the conversation is fed to it; before that there is nothing to open into.
  const canvasReady = useCanvas().conversation !== null;
  const request = operation.permission_request;
  const requestMatches = request !== null && request.scope.install_id === installId &&
    request.scope.context_id === contextId && request.scope.action_id === operation.action_id &&
    (!request.allow_always || Object.hasOwn(STANDING_LABELS, operation.action_id));
  const requiresTagPreview = operation.action_id === "customer.tags.update";
  // A declared record change is decided only from its authoritative typed
  // preview, which must name this request's record. Legacy tag preview and
  // Social actions keep their existing gate.
  const recordPreview = request?.recordPreview ?? null;
  const recordPreviewReady = recordPreview !== null && request !== null && recordPreview.record_id === request.scope.resource_id;
  // Only a host-declared record request needs a valid record preview. Any
  // other request keeps its legacy gate (exact tag preview or none).
  const recordKind = request?.previewKind === "record";
  const mediaKind = request?.previewKind === "media_refine";
  const mediaPreview = request?.mediaPreview ?? null;
  const mediaPreviewReady = mediaKind && mediaPreview !== null && request !== null &&
    mediaPreview.asset_id === request.scope.resource_id && mediaPreview.allow_once === true &&
    operation.action_id === "media.refine.prepare";
  const recordPreviewMissing = recordKind && !recordPreviewReady;
  const previewReady = requiresTagPreview
    ? request?.preview !== null && request?.preview !== undefined
    : mediaKind ? mediaPreviewReady : !recordKind || recordPreviewReady;
  const title = operation.action_id.replaceAll(".", " · ");
  const resultRows = resultValues(operation.result);
  return (
    <article className="app-assistant-card" data-operation-status={operation.status}>
      <div className="app-assistant-card-head">
        <strong className="text-label text-ink-100">{title}</strong>
        <span className="text-micro text-ink-400">{operation.status.replaceAll("_", " ")}</span>
      </div>
      <p className="text-label text-ink-300">{operation.summary}</p>
      {operation.status === "pending_permission" && request === null && <p className="text-micro text-fail" role="alert">{t("The permission request is unavailable or invalid. No decision is available.")}</p>}
      {operation.status === "pending_permission" && request && (
        <div className="app-assistant-permission" role="group" aria-label={t("Permission request")}>
          <p className="text-label text-warn">{request.reason}</p>
          {!requestMatches ? <p className="text-micro text-fail" role="alert">{t("The permission scope does not match this installation and action; no decision is available.")}</p> : <>
            <p className="text-micro text-ink-400">{t("Only this action on")} {request.scope.resource_id} {t("in this installation.")}</p>
            {requiresTagPreview && request.preview === null && <p className="text-micro text-fail" role="alert">{t("The required current tag-change preview is missing or invalid. No permission decision is available.")}</p>}
            {recordPreviewMissing && recordPreview === null && <p className="text-micro text-fail" role="alert">{t("The required record change preview is missing or invalid. No permission decision is available.")}</p>}
            {recordPreview !== null && (
              <div className="app-assistant-tag-preview" aria-label={t("Customer record change preview")}>
                <strong className="text-label text-ink-100">{recordPreview.record_id}</strong>
                {!recordPreviewReady && <p className="text-micro text-fail" role="alert">{t("This preview does not match the requested record. No permission decision is available.")}</p>}
                <dl>
                  {RECORD_FIELDS.filter((field) => recordPreview.before !== null && recordPreview.before[field] !== undefined || recordPreview.after[field] !== undefined).map((field) => (
                    <div key={field}>
                      <dt>{field.replaceAll("_", " ")}</dt>
                      <dd>{recordFieldText(recordPreview.before, field)} → {recordFieldText(recordPreview.after, field)}</dd>
                    </div>
                  ))}
                  <div><dt>{t("Record revision")}</dt><dd>{recordPreview.expected_revision}</dd></div>
                </dl>
              </div>
            )}
            {mediaKind && mediaPreview === null && <p className="text-micro text-fail" role="alert">{t("The required image refinement preview is missing or invalid. No permission decision is available.")}</p>}
            {mediaPreview !== null && (
              <div className="app-assistant-tag-preview" aria-label={t("Library image refinement preview")}>
                <strong className="text-label text-ink-100">{mediaPreview.title}</strong>
                {!mediaPreviewReady && <p className="text-micro text-fail" role="alert">{t("This preview does not match the requested library image. No permission decision is available.")}</p>}
                <dl>
                  <div><dt>{t("Source")}</dt><dd>{mediaPreview.asset_id}</dd></div>
                  <div><dt>{t("Revision")}</dt><dd>{mediaPreview.revision}</dd></div>
                  <div><dt>{t("Original")}</dt><dd>{mediaPreview.sha256}</dd></div>
                  <div><dt>{t("Instructions")}</dt><dd>{mediaPreview.instructions}</dd></div>
                  <div><dt>{t("Model")}</dt><dd>{mediaPreview.model}</dd></div>
                  <div><dt>{t("Estimated price")}</dt><dd>{t("about {price}").replace("{price}", formatUsdMicros(mediaPreview.quote.total_price_micros))}</dd></div>
                </dl>
              </div>
            )}
            {requiresTagPreview && request.preview !== null && (
              <div className="app-assistant-tag-preview" aria-label={t("Customer tag change preview")}>
                <strong className="text-label text-ink-100">{request.preview.customer_label}</strong>
                <dl>
                  <div><dt>{t("Before")}</dt><dd>{request.preview.before_tags.length ? request.preview.before_tags.join(", ") : t("No tags")}</dd></div>
                  <div><dt>{t("After")}</dt><dd>{request.preview.after_tags.length ? request.preview.after_tags.join(", ") : t("No tags")}</dd></div>
                  <div><dt>{t("Record revision")}</dt><dd>{request.preview.expected_revision}</dd></div>
                </dl>
              </div>
            )}
            <div className="app-assistant-controls">
              <Button size="sm" variant="primary" disabled={busy || !previewReady} onClick={() => decide(operation, "allow_once")}>{t("Allow once")}</Button>
              {request.allow_always && Object.hasOwn(STANDING_LABELS, operation.action_id) && <Button size="sm" disabled={busy || !previewReady} onClick={() => decide(operation, "allow_always")}>{t(standingLabel(request, operation.action_id))}</Button>}
              <Button size="sm" variant="danger" disabled={busy || !previewReady} onClick={() => decide(operation, "deny")}>{t("Deny this request")}</Button>
            </div>
          </>}
        </div>
      )}
      {operation.status === "running" && <p className="text-micro text-info" role="status">{t("In progress")}</p>}
      {operation.status === "denied" && <p className="text-micro text-ink-400">{t("No standing permission was created.")}</p>}
      {operation.status === "failed" && operation.error && <p className="text-micro text-fail" role="alert">{operation.error}</p>}
      {resultRows.length > 0 && (
        <dl className="app-assistant-result">
          {resultRows.map(([key, value]) => <div key={key}><dt>{key}</dt><dd>{value}</dd></div>)}
        </dl>
      )}
      {operation.resource_refs.length > 0 && (
        <ul className="app-assistant-resources" aria-label={t("Result resources")}>
          {operation.resource_refs.map((ref, index) => {
            const href = resourceHref(appPath, installId, contextId, ref);
            const view = resourceAppView(appPath, installId, contextId, screenTag, ref, appLabel);
            return (
              <li key={`${ref.kind}:${ref.id}:${index}`}>
                {href ? <Link className="lnk text-label" href={href}>{ref.label}</Link> : <span className="text-label text-ink-300">{ref.label}</span>}
                {view && canvasReady ? <button type="button" className="lnk text-label app-assistant-canvas-open" onClick={() => openAppView(view)}>{t("Open in canvas")}</button> : null}
              </li>
            );
          })}
        </ul>
      )}
    </article>
  );
}
