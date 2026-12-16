import { useTranslate } from "../../lib/locale";
import { IconAgents, IconCaret, IconDocuments, IconThreads, IconWiki } from "../../ui/icons";
import { AssistantFace, useAssistantActor } from "../assistant/AssistantIdentity";
import { displayName } from "../assistant/identity";
import HomeWhatsAppPairCard from "./HomeWhatsAppPairCard";
import "./day0Welcome.css";

interface Day0ActionCardSpec {
  id: "whatsapp" | "invoice" | "quote" | "company";
  tone: "tile-ok" | "tile-accent" | "tile-warn";
  roleMatch: string | null;
  title: string;
  desc: string;
  meta: string;
  prompt: string;
}

const DAY0_ACTION_CARDS: readonly Day0ActionCardSpec[] = [
  {
    id: "whatsapp",
    tone: "tile-ok",
    roleMatch: "whatsapp-cs",
    title: "Draft a bilingual WhatsApp customer reply",
    desc: "Test reply tone and quality immediately — no live WhatsApp number required.",
    meta: "Instant · Zero OAuth",
    prompt: "Paste a customer WhatsApp inquiry and draft a polished bilingual reply.",
  },
  {
    id: "invoice",
    tone: "tile-accent",
    roleMatch: "bookkeeper",
    title: "Extract HK supplier invoice & ledger entry",
    desc: "Pull vendor, HKD totals, and AP ledger coding without Drive or Gmail OAuth.",
    meta: "Bookkeeping · Zero OAuth",
    prompt: "Extract vendor, date, and HKD totals from a receipt or invoice I upload.",
  },
  {
    id: "quote",
    tone: "tile-accent",
    roleMatch: null,
    title: "Draft HK B2B quotation & follow-up tickets",
    desc: "Turn brief requirements into commercial terms plus trackable team tickets.",
    meta: "Commercial + Tickets",
    prompt: "Draft a Hong Kong client quotation outline and turn the follow-ups into tracked tickets.",
  },
  {
    id: "company",
    tone: "tile-warn",
    roleMatch: null,
    title: "Recommend my first specialist & built-in app",
    desc: "Match your workflow to a ready-made specialist and workspace app — zero OAuth.",
    meta: "Team Setup · 1 Click",
    prompt: "Recommend my first AI specialist and built-in workspace app — no external account setup needed.",
  },
];

function cardIcon(id: Day0ActionCardSpec["id"]) {
  switch (id) {
    case "whatsapp":
      return <IconThreads size={17} />;
    case "invoice":
      return <IconDocuments size={17} />;
    case "quote":
      return <IconWiki size={17} />;
    case "company":
      return <IconAgents size={17} />;
  }
}

function readRoleFromLocation(): string | null {
  if (typeof window === "undefined") return null;
  const raw = new URLSearchParams(window.location.search).get("role")?.trim().toLowerCase();
  return raw || null;
}

export default function Day0WelcomeCard({
  onPick,
  disabled,
  sending = null,
}: {
  onPick: (prompt: string) => void;
  disabled: boolean;
  sending?: string | null;
}) {
  const t = useTranslate();
  const actor = useAssistantActor();
  const assistantName = displayName(actor.read, actor.scope, t);
  const roleHint = readRoleFromLocation();

  return (
    <section
      className="card day0-welcome"
      data-empty="thread"
      data-day0-welcome
      aria-label={assistantName}
    >
      <div className="day0-welcome-head">
        <AssistantFace size={24} active={false} />
        <h2 className="day0-welcome-name">{assistantName}</h2>
      </div>
      <p className="day0-welcome-copy">
        {t("Hi, I'm {name} — ready to help with daily work. Pick any zero-OAuth task below to start right away:").replace(
          "{name}",
          assistantName,
        )}
      </p>
      <div className="day0-action-grid">
        {DAY0_ACTION_CARDS.map((card) => {
          const recommended = card.roleMatch !== null && card.roleMatch === roleHint;
          const localizedPrompt = t(card.prompt);
          return (
            <button
              key={card.id}
              type="button"
              disabled={disabled || sending !== null}
              data-action-id={card.id}
              data-recommended={recommended ? "true" : undefined}
              onClick={() => onPick(localizedPrompt)}
              className={recommended ? "day0-action-card is-recommended" : "day0-action-card"}
            >
              <span className={`day0-icon-tile ${card.tone}`} aria-hidden="true">
                {cardIcon(card.id)}
              </span>
              <span className="day0-action-body">
                <span className="day0-action-top">
                  <span className="day0-action-title">{t(card.title)}</span>
                  {recommended && (
                    <span className="chip chip-accent">{t("Recommended for you")}</span>
                  )}
                </span>
                <span className="day0-action-desc">{t(card.desc)}</span>
                <span className="day0-action-foot">
                  <span>{t(card.meta)}</span>
                  <IconCaret size={11} className="day0-action-arrow" />
                </span>
              </span>
            </button>
          );
        })}
      </div>
      <HomeWhatsAppPairCard defaultOpen={roleHint === "whatsapp-cs"} disabled={disabled} />
    </section>
  );
}
