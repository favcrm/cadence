import type { MouseEvent } from "react";
import Button from "../../ui/Button";
import { IconCheck, IconWarning } from "../../ui/icons";
import { useTranslate } from "../../lib/locale";
import { navigate } from "../../lib/useLocation";
import type { AgentProfileSummary, AppAgentSelection } from "./workspaceApps";
import type { WabaAiControlState } from "./whatsappSettings";

export const HIRE_WHATSAPP_CS_HREF = "/agents?recruit=1&role=whatsapp-cs";

export function handleSpaNavigation(href: string) {
  return (event: MouseEvent<HTMLAnchorElement>) => {
    if (
      event.metaKey ||
      event.ctrlKey ||
      event.shiftKey ||
      event.altKey ||
      event.button !== 0
    ) {
      return;
    }
    event.preventDefault();
    navigate(href);
  };
}

export function WhatsAppMissingAgentCard({
  isOwner,
  alertMessage,
}: {
  isOwner: boolean;
  alertMessage?: string;
}) {
  const t = useTranslate();

  return (
    <section
      className="wa-conn-card wa-agent-status-card is-empty"
      data-waba-agent-status="missing"
    >
      <div className="wa-conn-head">
        <div className="wa-conn-identity">
          <span className="wa-section-icon wa-section-icon--warn" aria-hidden="true">
            <IconWarning size={18} />
          </span>
          <div className="wa-conn-identity-text">
            <div className="wa-agent-status-title-row">
              <h3>{t("Add a WhatsApp AI specialist (@whatsapp-cs)")}</h3>
              <span className="wa-badge warn">{t("No WABA agent profile")}</span>
            </div>
            <p>
              {alertMessage ??
                t(
                  "WhatsApp AI auto-reply requires a dedicated WhatsApp CS Agent profile rather than your Personal Assistant.",
                )}
            </p>
          </div>
        </div>
        <div className="wa-conn-head-right">
          {isOwner ? (
            <a
              className="btn btn-primary btn-sm"
              href={HIRE_WHATSAPP_CS_HREF}
              onClick={handleSpaNavigation(HIRE_WHATSAPP_CS_HREF)}
            >
              {t("Add @whatsapp-cs")}
            </a>
          ) : (
            <span className="wa-badge muted">
              {t("Ask a workspace owner to add @whatsapp-cs in Agents.")}
            </span>
          )}
        </div>
      </div>
    </section>
  );
}

export function WhatsAppAgentStatusCard({
  installId,
  isOwner,
  boundAgent,
  boundProfile,
  activeWhatsappProfile,
  activeRoutine,
  noWabaProfile,
  appAgentSupported,
  bindingBusy,
  actionBusy,
  onBindAgent,
}: {
  installId: string;
  isOwner: boolean;
  boundAgent: AppAgentSelection["agent"] | null;
  boundProfile: AgentProfileSummary | null;
  activeWhatsappProfile: AgentProfileSummary | null;
  activeRoutine: WabaAiControlState["routines"][number] | null;
  noWabaProfile: boolean;
  appAgentSupported: boolean;
  bindingBusy: boolean;
  actionBusy: boolean;
  onBindAgent: (profileId: string) => void;
}) {
  const t = useTranslate();

  if (boundAgent) {
    const manageHref = `/apps/manage/${encodeURIComponent(installId)}`;
    return (
      <section
        className="wa-conn-card wa-agent-status-card is-bound"
        data-waba-agent-status="bound"
      >
        <div className="wa-conn-head">
          <div className="wa-conn-identity">
            <span className="wa-section-icon" aria-hidden="true">
              <IconCheck size={18} />
            </span>
            <div className="wa-conn-identity-text">
              <div className="wa-agent-status-title-row">
                <h3>{t("WhatsApp AI specialist")}</h3>
                <span className="wa-badge ok">{t("Bound")}</span>
              </div>
              <p>
                @{boundAgent.name}
                {boundProfile?.catalogue === "whatsapp-cs"
                  ? " · @whatsapp-cs"
                  : activeRoutine
                    ? ` · ${activeRoutine.name}`
                    : ""}
              </p>
            </div>
          </div>
          {isOwner && (
            <div className="wa-conn-head-right">
              <a
                className="btn btn-secondary btn-sm"
                href={manageHref}
                onClick={handleSpaNavigation(manageHref)}
              >
                {t("Manage agent")}
              </a>
            </div>
          )}
        </div>
      </section>
    );
  }

  if (activeWhatsappProfile) {
    const manageHref = `/apps/manage/${encodeURIComponent(installId)}`;
    return (
      <section
        className="wa-conn-card wa-agent-status-card is-unbound"
        data-waba-agent-status="unbound"
      >
        <div className="wa-conn-head">
          <div className="wa-conn-identity">
            <span className="wa-section-icon wa-section-icon--warn" aria-hidden="true">
              <IconWarning size={18} />
            </span>
            <div className="wa-conn-identity-text">
              <div className="wa-agent-status-title-row">
                <h3>{t("No specialist bound to WhatsApp")}</h3>
                <span className="wa-badge warn">{t("Unassigned")}</span>
              </div>
              <p>
                {t(
                  "@{name} is ready in your workspace. Bind it as the default WhatsApp AI agent so auto-replies use your CS specialist instead of Personal Assistant.",
                ).replace("{name}", () => activeWhatsappProfile.name)}
              </p>
            </div>
          </div>
          {isOwner && (
            <div className="wa-conn-head-right">
              {appAgentSupported ? (
                <Button
                  type="button"
                  size="sm"
                  variant="primary"
                  loading={bindingBusy}
                  disabled={actionBusy || bindingBusy}
                  onClick={() => void onBindAgent(activeWhatsappProfile.id)}
                >
                  {t("Bind @{name}").replace("{name}", () => activeWhatsappProfile.name)}
                </Button>
              ) : (
                <a
                  className="btn btn-primary btn-sm"
                  href={manageHref}
                  onClick={handleSpaNavigation(manageHref)}
                >
                  {t("Manage agent")}
                </a>
              )}
            </div>
          )}
        </div>
      </section>
    );
  }

  if (noWabaProfile) {
    return <WhatsAppMissingAgentCard isOwner={isOwner} />;
  }

  return null;
}
