import { useState } from "react";
import { useTranslate } from "../../lib/locale";
import { OPT_IN_TOOL_GROUPS } from "../agents/profileTools";
import type { AgentProfileCreateProposal } from "./stagedWrite";

/**
 * Shared staged preview for `agent_profile_propose_create` rows.
 * Renders compact summary chips, an explicit amber warning whenever opt-in
 * capabilities (`enabled_tools`) are requested, and a collapsible metadata
 * disclosure preserving open state across re-renders.
 */
export default function AgentProfileCreatePreview({
  proposal,
  compact = false,
}: {
  proposal: AgentProfileCreateProposal;
  compact?: boolean;
}) {
  const t = useTranslate();
  const [advOpen, setAdvOpen] = useState(false);
  const apps = proposal.allowedApps.length > 0 ? proposal.allowedApps : proposal.appLinks;

  return (
    <div className="dx-agent-create" data-agent-create-proposal={proposal.alias}>
      <div className="rc-kst-row" data-agent-create-chips>
        <span className="rc-kst" data-chip="alias">
          <bdi>@{proposal.alias}</bdi>
        </span>
        <span className="rc-kst" data-chip="catalogue">
          <bdi>{proposal.catalogue ?? t("custom")}</bdi>
        </span>
        {proposal.defaultProject && (
          <span className="rc-kst" data-chip="default_project">
            {t("project")}: <bdi>{proposal.defaultProject}</bdi>
          </span>
        )}
        {apps.length > 0 && (
          <span className="rc-kst" data-chip="allowed_apps">
            {t("apps")}: <bdi>{apps.join(", ")}</bdi>
          </span>
        )}
        <span className="rc-kst" data-chip="knowledge_files">
          {proposal.knowledgeFiles.length}{" "}
          {proposal.knowledgeFiles.length === 1 ? t("knowledge file") : t("knowledge files")}
        </span>
        {proposal.skills.length > 0 && (
          <span className="rc-kst" data-chip="skills">
            {t("skills")}: <bdi>{proposal.skills.join(", ")}</bdi>
          </span>
        )}
      </div>

      {proposal.enabledTools.length > 0 && (
        <section
          className="dx-elevated-warn"
          role="alert"
          data-elevated-capabilities
          aria-label={t("Elevated / Opt-In Capabilities")}
        >
          <h5 className="dx-elevated-warn-title">{t("Elevated / Opt-In Capabilities")}</h5>
          <ul className="dx-elevated-warn-list">
            {proposal.enabledTools.map((toolId) => {
              const meta = OPT_IN_TOOL_GROUPS.find((g) => g.id === toolId);
              return (
                <li key={toolId} data-opt-in-tool={toolId}>
                  <code className="op-code">{toolId}</code>
                  {meta ? (
                    <>
                      {" — "}
                      <strong>{t(meta.label)}</strong>: {t(meta.text)}
                    </>
                  ) : null}
                  {toolId === "whatsapp_auto_reply" && (
                    <span className="dx-elevated-warn-callout" data-whatsapp-auto-reply-warning>
                      {" "}
                      {t("Autonomous outbound WhatsApp replies (whatsapp_auto_reply) — confirm this is intended before approving.")}
                    </span>
                  )}
                </li>
              );
            })}
          </ul>
        </section>
      )}

      <details
        className="rc-hire-adv"
        open={advOpen}
        onToggle={(event) => setAdvOpen(event.currentTarget.open)}
      >
        <summary>
          <span className="rc-hire-adv-title">
            {t("Optional: customize alias, callers, project & skills")}
          </span>
          <span className="rc-hire-adv-meta">@{proposal.alias}</span>
        </summary>
        <div className="rc-hire-adv-body">
          <dl className="rc-kv">
            <dt>{t("alias")}</dt>
            <dd><bdi>@{proposal.alias}</bdi></dd>
            {proposal.name && (
              <>
                <dt>{t("name")}</dt>
                <dd><bdi>{proposal.name}</bdi></dd>
              </>
            )}
            <dt>{t("callers")}</dt>
            <dd>
              <bdi>
                {proposal.allowedCallers.length > 0
                  ? proposal.allowedCallers.join(", ")
                  : t("Default")}
              </bdi>
            </dd>
            <dt>{t("project")}</dt>
            <dd><bdi>{proposal.defaultProject ?? t("None")}</bdi></dd>
            <dt>{t("skills")}</dt>
            <dd>
              <bdi>
                {proposal.skills.length > 0 ? proposal.skills.join(", ") : t("None")}
              </bdi>
            </dd>
            {proposal.approveSkillDrafts.length > 0 && (
              <>
                <dt>{t("skill drafts")}</dt>
                <dd>
                  <bdi>
                    {proposal.approveSkillDrafts
                      .map((pin) =>
                        `${pin.name}${pin.revision !== null ? ` v${pin.revision}` : ""}${pin.digest ? ` (${pin.digest.slice(0, 12)}…)` : ""}`,
                      )
                      .join(", ")}
                  </bdi>
                </dd>
              </>
            )}
            {proposal.appLinks.length > 0 && (
              <>
                <dt>{t("app links")}</dt>
                <dd><bdi>{proposal.appLinks.join(", ")}</bdi></dd>
              </>
            )}
            {proposal.knowledgeFiles.length > 0 && (
              <>
                <dt>{t("knowledge")}</dt>
                <dd>
                  <bdi>{proposal.knowledgeFiles.map((k) => k.path).join(", ")}</bdi>
                </dd>
              </>
            )}
            {proposal.model && (
              <>
                <dt>{t("model")}</dt>
                <dd><bdi>{proposal.model}</bdi></dd>
              </>
            )}
          </dl>
          {!compact && proposal.responsibilities && (
            <div className="rc-blk">
              <h4>{t("Instructions")}</h4>
              <pre className="ap-code"><bdi>{proposal.responsibilities}</bdi></pre>
            </div>
          )}
          <p className="rc-note">
            {t("Ask Master in chat to adjust these fields before approving, or customize the profile after creation.")}
          </p>
        </div>
      </details>
    </div>
  );
}
