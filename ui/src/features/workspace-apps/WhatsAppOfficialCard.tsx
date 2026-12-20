import Button from "../../ui/Button";
import { IconConnection, IconInfo, IconRefresh, IconWarning } from "../../ui/icons";
import { useTranslate } from "../../lib/locale";
import type { OfficialWhatsAppActionName, OfficialWhatsAppSnapshot } from "./whatsappSettings";
import type { OfficialConfirmKind, officialBadgeMeta } from "./whatsAppSettingsModel";

export interface WhatsAppOfficialCardProps {
  cardHeadingId: string;
  official: OfficialWhatsAppSnapshot;
  officialMeta: ReturnType<typeof officialBadgeMeta>;
  isOwner: boolean;
  busy: boolean;
  busyAction: string | null;
  officialUncertain: boolean;
  officialConfirm: OfficialConfirmKind;
  officialAuthUrl: string | null;
  onRecheck: () => void;
  onOfficialMutation: (action: OfficialWhatsAppActionName, notice?: string) => void;
  onSetOfficialConfirm: (confirm: OfficialConfirmKind) => void;
  onOpenAiTab: () => void;
}

export function WhatsAppOfficialCard({
  cardHeadingId,
  official,
  officialMeta,
  isOwner,
  busy,
  busyAction,
  officialUncertain,
  officialConfirm,
  officialAuthUrl,
  onRecheck,
  onOfficialMutation,
  onSetOfficialConfirm,
  onOpenAiTab,
}: WhatsAppOfficialCardProps) {
  const t = useTranslate();

  return (
    <section className="wa-conn-card" aria-labelledby={cardHeadingId}>
      <div className="wa-conn-head">
        <div className="wa-conn-identity">
          <span className="wa-section-icon" aria-hidden="true">
            <IconConnection size={18} />
          </span>
          <div className="wa-conn-identity-text">
            <h2 id={cardHeadingId}>
              {official.available && official.display_phone_number
                ? official.display_phone_number
                : t("Official API")}
            </h2>
            <p>
              {official.available && official.verified_name
                ? official.verified_name
                : t("Meta Business Cloud API via FavCRM")}
            </p>
          </div>
        </div>
        <div className="wa-conn-head-right">
          <span className={`wa-badge ${officialMeta.tone}`}>
            <span className={`wa-dot ${officialMeta.dot}`} aria-hidden="true" />
            {t(officialMeta.cardLabel)}
          </span>
          {isOwner && !officialUncertain && !officialConfirm ? (
            <Button
              size="sm"
              variant="ghost"
              icon={<IconRefresh size={13} />}
              aria-label={t("Refresh")}
              disabled={busy}
              onClick={() => onRecheck()}
            />
          ) : null}
        </div>
      </div>

      {officialUncertain ? (
        <>
          <div className="wa-notice warn" role="alert">
            <div className="wa-notice-body">
              <IconWarning size={15} />
              <div>
                <strong>{t("Couldn’t confirm the latest status")}</strong>
                <p>
                  {t(
                    "The request timed out before confirming whether anything changed. Check status before trying again.",
                  )}
                </p>
              </div>
            </div>
          </div>
          {isOwner ? (
            <div className="wa-card-footer">
              <div className="wa-card-footer-left">
                <Button
                  variant="primary"
                  icon={<IconRefresh size={13} />}
                  loading={busyAction === "recheck"}
                  disabled={busy}
                  onClick={() => onRecheck()}
                >
                  {t("Check status")}
                </Button>
              </div>
            </div>
          ) : null}
        </>
      ) : isOwner && officialConfirm === "pause" ? (
        <div
          className="wa-inline-confirm warn"
          role="region"
          aria-label={t("Pause Official API?")}
        >
          <strong>{t("Pause Official API?")}</strong>
          <p>
            {t(
              "Pauses Official API messaging for this workspace without disconnecting Meta or FavCRM.",
            )}
          </p>
          <div className="wa-actions-row">
            <Button
              variant="primary"
              loading={busyAction === "official:stop"}
              disabled={busy}
              onClick={() => onOfficialMutation("stop", t("Official API paused."))}
            >
              {t("Pause now")}
            </Button>
            <Button
              variant="ghost"
              disabled={busy}
              onClick={() => onSetOfficialConfirm(null)}
            >
              {t("Cancel")}
            </Button>
          </div>
        </div>
      ) : isOwner && officialConfirm === "disconnect" ? (
        <div
          className="wa-inline-confirm danger"
          role="region"
          aria-label={t("Disconnect FavCRM workspace?")}
        >
          <strong>{t("Disconnect FavCRM workspace?")}</strong>
          <p>
            {t(
              "Revokes the FavCRM grant for this workspace and stops Official API access until re-linked.",
            )}
          </p>
          <div className="wa-actions-row">
            <Button
              variant="danger"
              loading={busyAction === "official:disconnect"}
              disabled={busy}
              onClick={() =>
                onOfficialMutation("disconnect", t("FavCRM workspace disconnected."))
              }
            >
              {t("Disconnect FavCRM")}
            </Button>
            <Button
              variant="ghost"
              disabled={busy}
              onClick={() => onSetOfficialConfirm(null)}
            >
              {t("Cancel")}
            </Button>
          </div>
        </div>
      ) : !official.available ? (
        <>
          <div className="wa-notice warn">
            <div className="wa-notice-body">
              <IconWarning size={15} />
              <div>
                <strong>{t("Official WhatsApp status unavailable")}</strong>
                <p>{t("Try checking status again in a moment.")}</p>
              </div>
            </div>
          </div>
          <div className="wa-card-footer">
            <div className="wa-card-footer-left">
              <Button
                size="sm"
                loading={busyAction === "recheck"}
                disabled={busy}
                onClick={() => onRecheck()}
              >
                {t("Retry")}
              </Button>
            </div>
          </div>
        </>
      ) : official.paused ? (
        <>
          <div className="wa-notice warn">
            <div className="wa-notice-body">
              <IconInfo size={15} />
              <div>
                <strong>{t("Official API is paused")}</strong>
                <p>
                  {t(
                    "Workspace pause overlay is active. Your FavCRM and Meta setup remains untouched—resume anytime.",
                  )}
                </p>
              </div>
            </div>
          </div>
          {isOwner ? (
            <div className="wa-card-footer">
              <div className="wa-card-footer-left">
                <Button
                  variant="primary"
                  loading={busyAction === "official:start"}
                  disabled={busy}
                  onClick={() =>
                    onOfficialMutation("start", t("Official API resumed."))
                  }
                >
                  {t("Resume")}
                </Button>
              </div>
              <div className="wa-card-footer-right">
                <Button
                  loading={busyAction === "official:connect"}
                  disabled={busy}
                  onClick={() => onOfficialMutation("connect")}
                >
                  {t("Manage in FavCRM")} ↗
                </Button>
              </div>
            </div>
          ) : null}
        </>
      ) : official.connected ? (
        <>
          <div className="wa-rows">
            <div className="wa-row">
              <span className="wa-row-label">{t("Status")}</span>
              <span className="wa-row-val">{t("Active · Messages & webhooks live")}</span>
            </div>
            {official.company_name ? (
              <div className="wa-row">
                <span className="wa-row-label">{t("Business")}</span>
                <span className="wa-row-val">{official.company_name}</span>
              </div>
            ) : null}
            {official.display_phone_number ? (
              <div className="wa-row">
                <span className="wa-row-label">{t("Phone number")}</span>
                <span className="wa-row-val wa-mono">
                  {official.display_phone_number}
                </span>
              </div>
            ) : null}
            {official.webhook ? (
              <div className="wa-row">
                <span className="wa-row-label">{t("Webhook")}</span>
                <span className="wa-row-val">
                  {official.webhook.subscribed
                    ? t("Subscribed")
                    : t("Pending verification")}
                </span>
              </div>
            ) : null}
            <div className="wa-row">
              <span className="wa-row-label">{t("Features")}</span>
              <span className="wa-row-val">
                {t("Inbox, Templates, Broadcasts & AI Agent")}
              </span>
            </div>
            <div className="wa-row">
              <span className="wa-row-label">{t("AI automation")}</span>
              <span className="wa-row-val">
                <Button size="sm" variant="ghost" onClick={() => onOpenAiTab()}>
                  {t("Configure in AI Agent →")}
                </Button>
              </span>
            </div>
          </div>
          {isOwner ? (
            <div className="wa-card-footer">
              <div className="wa-card-footer-left">
                <Button disabled={busy} onClick={() => onSetOfficialConfirm("pause")}>
                  {t("Pause")}
                </Button>
                <Button
                  loading={busyAction === "official:rescope"}
                  disabled={busy}
                  onClick={() =>
                    onOfficialMutation("rescope", t("FavCRM permissions updated."))
                  }
                >
                  {t("Rescope")}
                </Button>
                <Button
                  variant="danger"
                  disabled={busy}
                  onClick={() => onSetOfficialConfirm("disconnect")}
                >
                  {t("Disconnect")}
                </Button>
              </div>
              <div className="wa-card-footer-right">
                <Button
                  loading={busyAction === "official:connect"}
                  disabled={busy}
                  onClick={() => onOfficialMutation("connect")}
                >
                  {t("Manage in FavCRM")} ↗
                </Button>
              </div>
            </div>
          ) : null}
        </>
      ) : official.binding_status !== "active" ? (
        <>
          <div className="wa-status-box">
            <IconConnection size={16} />
            <div>
              <strong>
                {official.binding_status === "revoked"
                  ? t("FavCRM connection disconnected")
                  : t("Connect your FavCRM account")}
              </strong>
              <p>
                {official.binding_status === "revoked"
                  ? t("Reconnect with FavCRM to restore Official WhatsApp Business API access.")
                  : t(
                      "Sign in or choose your FavCRM company to enable Official WhatsApp Business API.",
                    )}
              </p>
            </div>
          </div>
          {isOwner ? (
            <div className="wa-card-footer">
              <div className="wa-card-footer-left">
                <Button
                  variant="primary"
                  loading={busyAction === "official:connect"}
                  disabled={busy}
                  onClick={() => onOfficialMutation("connect")}
                >
                  {t("Connect with FavCRM")} ↗
                </Button>
              </div>
            </div>
          ) : null}
        </>
      ) : (
        <>
          <div className="wa-status-box">
            <IconConnection size={16} />
            <div>
              <strong>{t("Set up your WhatsApp number")}</strong>
              <p>
                {official.company_name
                  ? t(
                      "Linked to {name}. Connect a Meta Business Cloud number through FavCRM to start messaging.",
                    ).replace("{name}", () => official.available && official.company_name ? official.company_name : "")
                  : t(
                      "Connect a Meta Business Cloud number through FavCRM to unlock Templates, Broadcasts, and AI Agent.",
                    )}
              </p>
            </div>
          </div>
          {isOwner ? (
            <div className="wa-card-footer">
              <div className="wa-card-footer-left">
                <Button
                  variant="primary"
                  loading={busyAction === "official:connect"}
                  disabled={busy}
                  onClick={() => onOfficialMutation("connect")}
                >
                  {t("Set up WhatsApp number in FavCRM")} ↗
                </Button>
                <Button
                  loading={busyAction === "official:rescope"}
                  disabled={busy}
                  onClick={() =>
                    onOfficialMutation("rescope", t("FavCRM permissions updated."))
                  }
                >
                  {t("Rescope")}
                </Button>
                <Button
                  variant="danger"
                  disabled={busy}
                  onClick={() => onSetOfficialConfirm("disconnect")}
                >
                  {t("Disconnect")}
                </Button>
              </div>
            </div>
          ) : null}
        </>
      )}

      {officialAuthUrl ? (
        <div className="wa-notice" role="status">
          <div className="wa-notice-body">
            <IconInfo size={15} />
            <div>
              <strong>{t("FavCRM authorization link ready")}</strong>
              <p>
                <a href={officialAuthUrl} target="_blank" rel="noopener noreferrer">
                  {t("Continue setup in FavCRM")} ↗
                </a>
              </p>
            </div>
          </div>
        </div>
      ) : null}
    </section>
  );
}
