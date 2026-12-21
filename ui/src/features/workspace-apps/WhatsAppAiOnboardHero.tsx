import Button from "../../ui/Button";
import { IconThreads } from "../../ui/icons";
import { useTranslate } from "../../lib/locale";

export default function WhatsAppAiOnboardHero({
  headingId,
  isOwner,
  onStartSetup,
  onOpenDebug,
}: {
  headingId: string;
  isOwner: boolean;
  onStartSetup: () => void;
  onOpenDebug?: () => void;
}) {
  const t = useTranslate();

  return (
    <section className="wa-conn-card wa-onboard-hero">
      <div className="wa-onboard-hero-copy">
        <h2 id={headingId}>{t("Set up your WhatsApp CS Agent")}</h2>
        <p>
          {t(
            "Start setup in Assistant chat to share your business info, FAQs, and tone using guided A2UI forms. Automatic replies stay paused until you review and activate.",
          )}
        </p>
      </div>
      <div className="wa-onboard-actions">
        {isOwner ? (
          <>
            <Button
              type="button"
              variant="primary"
              icon={<IconThreads size={14} />}
              onClick={onStartSetup}
            >
              {t("Start Setup in Chat")}
            </Button>
            {onOpenDebug && (
              <Button
                type="button"
                variant="ghost"
                onClick={onOpenDebug}
              >
                {t("Test dry-run gate")}
              </Button>
            )}
          </>
        ) : (
          <span className="wa-badge muted">
            {t("Ask a workspace owner to run CS Agent setup")}
          </span>
        )}
      </div>
      <div className="wa-onboard-foot">
        <span>{t("Grounded answers only")}</span>
        <span aria-hidden="true">·</span>
        <span>{t("Pauses 30m on human takeover")}</span>
        <span aria-hidden="true">·</span>
        <span>{t("Escalates unknown questions")}</span>
      </div>
    </section>
  );
}
