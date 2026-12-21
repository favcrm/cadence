import { fmtTime } from "../../lib/fmt";
import { useTranslate } from "../../lib/locale";
import { fmtInZone } from "../../lib/timeZone";
import type {
  AgentEndpoint,
  AgentEndpointTargetKind,
  EndpointDelivery,
  Routine,
} from "../../lib/types";
import Button from "../../ui/Button";
import DrawerShell, { type DrawerMenuItem } from "../app-shell/shared/DrawerShell";
import {
  buildWebhookCurlSnippet,
  deliveryOutcomeTone,
  endpointAddress,
  endpointStatusMeta,
} from "./incomingEndpointHelpers";

export interface IncomingEndpointDetailDrawerProps {
  endpoint: AgentEndpoint;
  eventRoutines: Routine[];
  deliveries: EndpointDelivery[];
  writable: boolean;
  busy: boolean;
  viewerZone: string;
  revealedSecret: string | null;
  overlapExpiresAt: number | null;
  actionErr: string | null;
  menu: DrawerMenuItem[];
  editTargetKind: AgentEndpointTargetKind;
  editRoutineId: string;
  editAllowlist: string;
  editRateLimit: string;
  onEditTargetKind: (value: AgentEndpointTargetKind) => void;
  onEditRoutineId: (value: string) => void;
  onEditAllowlist: (value: string) => void;
  onEditRateLimit: (value: string) => void;
  onClose: () => void;
  onCopy: (value: string, msg: string) => void;
  onVerifyOnly: () => void;
  onPause: () => void;
  onVerifyAndEnable: () => void;
  onEnable: () => void;
  onRotateSecret: () => void;
  onSaveSettings: () => void;
  onRefreshDeliveries: () => void;
}

export function IncomingEndpointDetailDrawer({
  endpoint: ep,
  eventRoutines,
  deliveries,
  writable,
  busy,
  viewerZone,
  revealedSecret,
  overlapExpiresAt,
  actionErr,
  menu,
  editTargetKind,
  editRoutineId,
  editAllowlist,
  editRateLimit,
  onEditTargetKind,
  onEditRoutineId,
  onEditAllowlist,
  onEditRateLimit,
  onClose,
  onCopy,
  onVerifyOnly,
  onPause,
  onVerifyAndEnable,
  onEnable,
  onRotateSecret,
  onSaveSettings,
  onRefreshDeliveries,
}: IncomingEndpointDetailDrawerProps) {
  const t = useTranslate();
  const addr = endpointAddress(ep);
  const status = endpointStatusMeta(ep);
  const fmtStamp = (ts: number) => fmtInZone(ts, viewerZone) ?? fmtTime(ts);
  const curl = ep.kind === "webhook" ? buildWebhookCurlSnippet(ep, revealedSecret) : "";

  return (
    <DrawerShell
      key={ep.id}
      kind="endpoint"
      scrim="board"
      modal
      trapFocus
      size="md"
      preventClose={busy}
      label={addr}
      title={
        ep.kind === "email"
          ? t("Email · {slug}").replace("{slug}", ep.slug)
          : t("Webhook · {slug}").replace("{slug}", ep.slug)
      }
      subtitle={addr}
      pills={
        <span className="rtn-pill" data-tone={status.tone}>
          <span className="rtn-pill-dot" aria-hidden />
          {t(status.label)}
        </span>
      }
      warning={
        !ep.verified
          ? t("Endpoint starts disabled and unverified. External deliveries are rejected at edge until verified and enabled.")
          : ep.state === "paused"
            ? t("Paused: valid deliveries are held in bounded backlog (up to {cap} items) until re-enabled.").replace(
                "{cap}",
                String(ep.hold_capacity),
              )
            : undefined
      }
      onClose={onClose}
      menu={menu}
      secondary={
        writable
          ? !ep.verified
            ? (
                <Button size="sm" variant="secondary" onClick={onVerifyOnly} disabled={busy}>
                  {t("Verify only")}
                </Button>
              )
            : ep.state === "enabled"
              ? (
                  <Button size="sm" variant="secondary" onClick={onPause} disabled={busy}>
                    {t("Pause")}
                  </Button>
                )
              : undefined
          : undefined
      }
      primary={
        writable
          ? !ep.verified
            ? (
                <Button size="sm" variant="primary" onClick={onVerifyAndEnable} loading={busy}>
                  {t("Verify & enable")}
                </Button>
              )
            : ep.state !== "enabled"
              ? (
                  <Button size="sm" variant="primary" onClick={onEnable} loading={busy}>
                    {ep.state === "paused" ? t("Resume") : t("Enable")}
                  </Button>
                )
              : undefined
          : undefined
      }
      tabs={[
        {
          id: "overview",
          label: t("Overview"),
          panel: (
            <div className="rtn-drawer-form">
              {actionErr && (
                <p className="text-label text-fail" role="alert">
                  {actionErr}
                </p>
              )}

              {revealedSecret && (
                <div className="rtn-ep-secret-box" data-secret-reveal>
                  <div className="flex items-center justify-between gap-2">
                    <span className="slabel text-warn">{t("One-time secret — shown once")}</span>
                    <Button
                      size="sm"
                      variant="primary"
                      onClick={() => onCopy(revealedSecret, t("Copied secret."))}
                    >
                      {t("Copy secret")}
                    </Button>
                  </div>
                  <code className="rtn-ep-code num">{revealedSecret}</code>
                  <p className="text-micro text-ink-400">
                    {overlapExpiresAt
                      ? t("Prior secret remains accepted until {at} (15-minute overlap window). Closing clears this reveal.").replace(
                          "{at}",
                          fmtStamp(overlapExpiresAt),
                        )
                      : t("Store this secret now — it cannot be read again once you close this drawer.")}
                  </p>
                </div>
              )}

              <div className="rtn-card-box">
                <div className="flex items-center justify-between gap-2">
                  <span className="slabel">
                    {ep.kind === "email" ? t("Email address") : t("Webhook URL")}
                  </span>
                  <Button
                    size="sm"
                    variant="secondary"
                    onClick={() =>
                      onCopy(
                        addr,
                        ep.kind === "email"
                          ? t("Copied endpoint email.")
                          : t("Copied webhook URL."),
                      )
                    }
                  >
                    {t("Copy")}
                  </Button>
                </div>
                <code className="rtn-ep-code num">{addr}</code>
                <dl className="space-y-1">
                  <div className="rtn-kv">
                    <dt>{t("Revision")}</dt>
                    <dd className="num">rev {ep.config_revision ?? "—"}</dd>
                  </div>
                  <div className="rtn-kv">
                    <dt>{t("Hold capacity")}</dt>
                    <dd className="num">{ep.hold_capacity}</dd>
                  </div>
                  {ep.kind === "webhook" && (
                    <>
                      <div className="rtn-kv">
                        <dt>{t("Auth profile")}</dt>
                        <dd className="num">{ep.auth_mode}</dd>
                      </div>
                      <div className="rtn-kv">
                        <dt>{t("Secret hint")}</dt>
                        <dd className="num">{ep.secret_hint ?? t("Hidden")}</dd>
                      </div>
                      {ep.prev_secret_expires_at && ep.prev_secret_expires_at > Date.now() && (
                        <div className="rtn-kv">
                          <dt>{t("Overlap expires")}</dt>
                          <dd className="num">{fmtStamp(ep.prev_secret_expires_at)}</dd>
                        </div>
                      )}
                    </>
                  )}
                </dl>
              </div>

              {ep.kind === "webhook" && (
                <div className="rtn-card-box">
                  <div className="flex items-center justify-between gap-2">
                    <span className="slabel">{t("Credentials & curl test")}</span>
                    <div className="flex flex-wrap gap-1.5">
                      <Button
                        size="sm"
                        variant="secondary"
                        onClick={() => onCopy(curl, t("Copied curl snippet."))}
                      >
                        {t("Copy curl")}
                      </Button>
                      {writable && (
                        <Button
                          size="sm"
                          variant="secondary"
                          onClick={onRotateSecret}
                          disabled={busy}
                        >
                          {t("Rotate secret")}
                        </Button>
                      )}
                    </div>
                  </div>
                  <pre className="rtn-ep-code num">{curl}</pre>
                </div>
              )}

              {writable && (
                <div className="rtn-card-box">
                  <span className="slabel">{t("Routing & limits")}</span>
                  <div className="rtn-field">
                    <label htmlFor="ep-edit-target">{t("Delivery target")}</label>
                    <select
                      id="ep-edit-target"
                      className="rtn-input"
                      value={editTargetKind}
                      onChange={(e) =>
                        onEditTargetKind(e.target.value === "routine" ? "routine" : "inbox")
                      }
                    >
                      <option value="inbox">{t("Isolated inbox")}</option>
                      <option value="routine">{t("Event routine")}</option>
                    </select>
                  </div>
                  {editTargetKind === "routine" && (
                    <div className="rtn-field">
                      <label htmlFor="ep-edit-routine">{t("Event routine")}</label>
                      <select
                        id="ep-edit-routine"
                        className="rtn-input"
                        value={editRoutineId}
                        onChange={(e) => onEditRoutineId(e.target.value)}
                      >
                        <option value="">{t("Choose an event routine…")}</option>
                        {editRoutineId && !eventRoutines.some((r) => r.id === editRoutineId) && (
                          <option value={editRoutineId}>{editRoutineId}</option>
                        )}
                        {eventRoutines.map((r) => (
                          <option key={r.id} value={r.id}>
                            {r.name} ({r.status})
                          </option>
                        ))}
                      </select>
                    </div>
                  )}
                  {ep.kind === "email" ? (
                    <div className="rtn-field">
                      <label htmlFor="ep-edit-allowlist">{t("Sender allowlist")}</label>
                      <textarea
                        id="ep-edit-allowlist"
                        rows={2}
                        className="rtn-input num"
                        value={editAllowlist}
                        onChange={(e) => onEditAllowlist(e.target.value)}
                        placeholder="billing@supplier.com, *@partner.com"
                      />
                    </div>
                  ) : (
                    <div className="rtn-field">
                      <label htmlFor="ep-edit-rpm">{t("Rate limit (req/min, 1–600)")}</label>
                      <input
                        id="ep-edit-rpm"
                        type="number"
                        min={1}
                        max={600}
                        className="rtn-input num"
                        value={editRateLimit}
                        onChange={(e) => onEditRateLimit(e.target.value)}
                      />
                    </div>
                  )}
                  <div className="flex justify-end">
                    <Button size="sm" variant="secondary" onClick={onSaveSettings} disabled={busy}>
                      {t("Save settings")}
                    </Button>
                  </div>
                </div>
              )}
            </div>
          ),
        },
        {
          id: "deliveries",
          label: t("Recent deliveries"),
          badge: deliveries.length > 0 ? <span className="num">{deliveries.length}</span> : undefined,
          panel: (
            <div className="rtn-drawer-form">
              <div className="flex justify-end">
                <Button size="sm" variant="secondary" onClick={onRefreshDeliveries} disabled={busy}>
                  {t("Refresh")}
                </Button>
              </div>
              {deliveries.length === 0 ? (
                <p className="text-label text-ink-500">{t("No deliveries recorded yet.")}</p>
              ) : (
                <div className="ap-rows">
                  {deliveries.map((d) => (
                    <div key={d.id} className="ap-row flex-wrap gap-2">
                      <span className="min-w-0 flex-1">
                        <b className="text-ink-200">{d.subject || d.event_id}</b>
                        <small className="block text-micro text-ink-400">
                          {d.sender}
                          {d.refusal_code ? ` · ${d.refusal_code}` : ""}
                          {d.auth_withheld ? ` · ${t("DKIM/DMARC fail — body withheld")}` : ""}
                        </small>
                      </span>
                      <span className="flex items-center gap-2">
                        <span className="rtn-pill" data-tone={deliveryOutcomeTone(d.outcome)}>
                          <span className="rtn-pill-dot" aria-hidden />
                          {d.outcome}
                        </span>
                        <small className="num">
                          {d.created_at != null ? fmtStamp(d.created_at) : "—"}
                        </small>
                      </span>
                    </div>
                  ))}
                </div>
              )}
            </div>
          ),
        },
      ]}
    />
  );
}
