import { useEffect, useId, useState } from "react";
import { api, ApiError } from "../../../lib/api";
import { useTranslate } from "../../../lib/locale";
import { resources } from "../../../lib/resources";
import type { Connection, HostedAccount } from "../../../lib/types";
import { useMaybeResource } from "../../../lib/useResource";
import Button from "../../../ui/Button";
import Switch from "../../../ui/Switch";
import { routinesApi } from "../../agents/routinesApi";
import { toolAsksFirst, visibilityConfirmed } from "../connectionsView";

/**
 * CAD-2428: what a hosted platform account lets the assistant do, and who in the company
 * can use it. The visibility switch only widens or narrows who may use the account — it
 * never revokes or clears the credential, unlike the board-local Personal switch.
 */
export function HostedAccountPanel({
  row,
  hosted,
  canWrite,
  toolsLoading = false,
  onChanged,
  onVisibilityChange,
}: {
  row: Connection;
  hosted: HostedAccount;
  canWrite: boolean;
  toolsLoading?: boolean;
  onChanged: () => void;
  onVisibilityChange?: (vis: "personal" | "shared") => void;
}) {
  const t = useTranslate();
  const switchId = useId();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The list answer is the truth; this only bridges the moment between a saved change and it.
  const [saved, setSaved] = useState<"personal" | "shared" | null>(null);
  useEffect(() => {
    setSaved(null);
    setError(null);
  }, [row.id, hosted.visibility]);
  const shared = (saved ?? hosted.visibility) === "shared";
  const toggle = () => {
    if (saving) return;
    const next = shared ? "personal" : "shared";
    setSaving(true);
    setError(null);
    api
      .connectionVisibility(row.id, { visibility: next })
      .then((reply) => {
        if (!visibilityConfirmed(reply, next)) {
          setError("Could not confirm the change. Refresh to see who can use this account.");
          return;
        }
        setSaved(next);
        onVisibilityChange?.(next);
        onChanged();
      })
      .catch((e: unknown) =>
        setError(
          e instanceof ApiError && e.status === 403
            ? "Only the workspace owner can change who uses this account."
            : e instanceof ApiError && e.status === 404
              ? "This account was not found. Refresh and try again."
              : "Could not change who can use this account. Nothing was changed.",
        ),
      )
      .finally(() => setSaving(false));
  };
  return (
    <>
      <section className="conn-section" data-hosted-account>
        <span className="slabel">{t("What Nova can do")}</span>
        {toolsLoading ? (
          <div className="conn-group">
            <p className="text-micro text-ink-500 break-words m-0" role="status">{t("Loading tools…")}</p>
          </div>
        ) : hosted.tools.length === 0 ? (
          <div className="conn-group">
            <p className="text-micro text-ink-500 break-words m-0">{t("No tools are available for this account right now.")}</p>
          </div>
        ) : (
          <div className="conn-group conn-group-list">
            <ul className="conn-cap-list" aria-label={t("What Nova can do")}>
              {hosted.tools.map((tool) => (
                <li key={tool.slug} className="conn-cap-row" data-tool-effect={tool.effect}>
                  <span className="conn-cap-name">{tool.label}</span>
                  <span className={`chip shrink-0 ${toolAsksFirst(tool) ? "conn-chip-warn" : "conn-chip-muted"}`}>
                    {toolAsksFirst(tool) ? t("asks you first") : t("Read")}
                  </span>
                </li>
              ))}
            </ul>
          </div>
        )}
      </section>
      {hosted.canChangeVisibility && canWrite && (
        <section className="conn-section">
          <span className="slabel">{t("Who can use this account")}</span>
          <div className="conn-group conn-group-row">
            <label htmlFor={switchId} className="conn-share-row">
              <span className="conn-share-copy">
                <strong>{t("Shared with company")}</strong>
                <small>
                  {t("Everyone in the company can use this account. Turning it off keeps the account connected, for you only.")}
                </small>
              </span>
              <Switch
                id={switchId}
                checked={shared}
                pending={saving}
                label={t("Shared with company")}
                onToggle={toggle}
              />
            </label>
            {error && (
              <p className="text-label text-fail break-words m-0" role="alert">{t(error)}</p>
            )}
          </div>
        </section>
      )}
    </>
  );
}

export function ConnectionPolicyPanel({
  row,
  canWrite,
  onChanged,
}: {
  row: Connection;
  canWrite: boolean;
  onChanged: () => void;
}) {
  const t = useTranslate();
  const baseVis = row.policy?.visibility ?? "shared";
  const baseMode = row.policy?.write_mode ?? "ask_approval";
  const baseExt = row.policy?.allow_external_triggers ?? false;
  const baseDef = row.policy?.is_default ?? false;
  const baseAgents = row.policy?.allowed_agents ?? [];

  const [visibility, setVisibility] = useState<"shared" | "personal">(baseVis);
  const [writeMode, setWriteMode] = useState<"ask_approval" | "read_only">(baseMode);
  const [allowExternal, setAllowExternal] = useState(baseExt);
  const [isDefault, setIsDefault] = useState(baseDef);
  const [allowedAgents, setAllowedAgents] = useState<string[]>(baseAgents);
  const [saving, setSaving] = useState(false);
  const [statusMsg, setStatusMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const agentsState = useMaybeResource(resources.agents);

  useEffect(() => {
    setVisibility(row.policy?.visibility ?? "shared");
    setWriteMode(row.policy?.write_mode ?? "ask_approval");
    setAllowExternal(row.policy?.allow_external_triggers ?? false);
    setIsDefault(row.policy?.is_default ?? false);
    setAllowedAgents(row.policy?.allowed_agents ?? []);
    setStatusMsg(null);
  }, [
    row.id,
    row.policy?.visibility,
    row.policy?.write_mode,
    row.policy?.allow_external_triggers,
    row.policy?.is_default,
    row.policy?.policy_revision,
  ]);

  useEffect(() => {
    if (visibility === "personal") {
      void resources.agents.revalidate();
    }
  }, [visibility]);

  const effectiveExt = visibility === "shared" ? allowExternal : false;
  const effectiveDef = visibility === "personal" ? isDefault : false;
  const effectiveAgents = visibility === "personal" ? allowedAgents : [];
  const baseAgentsKey = [...baseAgents].sort().join(",");
  const currAgentsKey = [...effectiveAgents].sort().join(",");
  const dirty =
    visibility !== baseVis ||
    writeMode !== baseMode ||
    effectiveExt !== baseExt ||
    effectiveDef !== baseDef ||
    currAgentsKey !== baseAgentsKey;
  const clearsShared = baseVis === "shared" && visibility === "personal";
  const rosterAgents = agentsState?.data?.agents ?? [];

  const toggleAllowedAgent = (alias: string) => {
    setAllowedAgents((prev) =>
      prev.includes(alias) ? prev.filter((item) => item !== alias) : [...prev, alias],
    );
  };

  const savePolicy = async () => {
    if (saving || !canWrite) return;
    setSaving(true);
    setStatusMsg(null);
    try {
      const res = await routinesApi.connectionPolicySet(row.id, {
        visibility,
        write_mode: writeMode,
        allow_external_triggers: effectiveExt,
        is_default: effectiveDef,
        allowed_agents: effectiveAgents,
      });
      setStatusMsg({
        ok: true,
        text: res.shared_credential_cleared
          ? "Shared credential cleared and account switched to Personal."
          : "Access settings saved.",
      });
      onChanged();
    } catch {
      setStatusMsg({
        ok: false,
        text: "Could not save access settings.",
      });
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="conn-policy" data-connection-policy>
      <div className="conn-policy-group">
        <span className="slabel">{t("Who can use this account")}</span>
        <div className="conn-policy-grid" role="radiogroup" aria-label={t("Who can use this account")}>
          <button
            type="button"
            role="radio"
            aria-checked={visibility === "shared"}
            disabled={!canWrite || saving}
            className="conn-policy-opt"
            onClick={() => setVisibility("shared")}
          >
            <b>{t("Shared with workspace")}</b>
            <small>{t("Team members and assigned routines can use this connection.")}</small>
          </button>
          <button
            type="button"
            role="radio"
            aria-checked={visibility === "personal"}
            disabled={!canWrite || saving}
            className="conn-policy-opt"
            onClick={() => setVisibility("personal")}
          >
            <b>{t("Just me (Personal)")}</b>
            <small>{t("Only your turns and routines pinned to this account can use it.")}</small>
          </button>
        </div>
        {clearsShared && (
          <p className="text-micro text-warn mt-1 break-words" role="status">
            {t(
              "Switching a shared workspace account to Personal clears the stored shared credential first so you can connect your own account.",
            )}
          </p>
        )}
        {visibility === "personal" && (
          <>
            <button
              type="button"
              role="checkbox"
              aria-checked={isDefault}
              disabled={!canWrite || saving}
              className="conn-policy-toggle mt-1"
              onClick={() => setIsDefault((v) => !v)}
            >
              <span className="conn-policy-box" aria-hidden>
                {isDefault ? "✓" : ""}
              </span>
              <span className="min-w-0 break-words">
                {t("Default personal account for this service")}
              </span>
            </button>
            {rosterAgents.length > 0 && (
              <div className="mt-2 space-y-1.5 min-w-0">
                <span className="slabel">{t("Agent access")}</span>
                <p className="text-micro text-ink-400 break-words">
                  {allowedAgents.length === 0
                    ? t("All workspace agents can use this personal account on your turns. Select specific agents to restrict access.")
                    : t("Only checked agents may call this personal account.")}
                </p>
                <div className="space-y-1">
                  {rosterAgents.map((agentRow) => {
                    const checked = allowedAgents.includes(agentRow.alias);
                    return (
                      <button
                        key={agentRow.alias}
                        type="button"
                        role="checkbox"
                        aria-checked={checked}
                        disabled={!canWrite || saving}
                        className="conn-policy-toggle"
                        onClick={() => toggleAllowedAgent(agentRow.alias)}
                      >
                        <span className="conn-policy-box" aria-hidden>
                          {checked ? "✓" : ""}
                        </span>
                        <span className="min-w-0 break-words num">{agentRow.alias}</span>
                      </button>
                    );
                  })}
                </div>
              </div>
            )}
          </>
        )}
      </div>

      <div className="conn-policy-group">
        <span className="slabel">{t("Action safety")}</span>
        <div className="conn-policy-grid" role="radiogroup" aria-label={t("Action safety")}>
          <button
            type="button"
            role="radio"
            aria-checked={writeMode === "ask_approval"}
            disabled={!canWrite || saving}
            className="conn-policy-opt"
            onClick={() => setWriteMode("ask_approval")}
          >
            <b>{t("Ask for approval first")}</b>
            <small>{t("Drafts and external writes wait for approval.")}</small>
          </button>
          <button
            type="button"
            role="radio"
            aria-checked={writeMode === "read_only"}
            disabled={!canWrite || saving}
            className="conn-policy-opt"
            onClick={() => setWriteMode("read_only")}
          >
            <b>{t("Read only")}</b>
            <small>{t("Agents can read data; external writes are blocked.")}</small>
          </button>
        </div>
      </div>

      {visibility === "shared" && (
        <div className="conn-policy-group">
          <span className="slabel">{t("Incoming triggers")}</span>
          <button
            type="button"
            role="checkbox"
            aria-checked={allowExternal}
            disabled={!canWrite || saving}
            className="conn-policy-toggle"
            onClick={() => setAllowExternal((v) => !v)}
          >
            <span className="conn-policy-box" aria-hidden>
              {allowExternal ? "✓" : ""}
            </span>
            <span className="min-w-0 break-words">
              {t("Allow incoming emails or webhooks to trigger actions")}
            </span>
          </button>
        </div>
      )}

      {statusMsg && (
        <p
          className={`text-label break-words ${statusMsg.ok ? "text-ink-300" : "text-fail"}`}
          role={statusMsg.ok ? "status" : "alert"}
        >
          {t(statusMsg.text)}
        </p>
      )}

      {canWrite && dirty && (
        <div>
          <Button size="sm" variant="primary" onClick={() => void savePolicy()} loading={saving}>
            {t("Save access settings")}
          </Button>
        </div>
      )}
    </div>
  );
}
