import { useEffect, useRef, useState } from "react";
import { api } from "../../lib/api";
import { routinesApi } from "../agents/routinesApi";
import { useTranslate } from "../../lib/locale";
import { normalizeUrlInput } from "../../lib/urlInput";
import { resources } from "../../lib/resources";
import { useMaybeResource } from "../../lib/useResource";
import type {
  CustomMcpConnectionSummary,
  CustomMcpToolMode,
  CustomMcpToolPin,
} from "../../lib/types";
import Button from "../../ui/Button";
import { IconCheck, IconLock } from "../../ui/icons";
import DrawerShell, { type DrawerTab } from "../app-shell/shared/DrawerShell";
import { visibilityBadge } from "./connectionsView";
import {
  customMcpAuthLabel,
  customMcpAuthorizationUrl,
  customMcpErrorText,
  customMcpStatusView,
  parseCustomHeadersInput,
  validateCustomMcpUrlInput,
} from "./customMcpView";
import { openOAuthPopup } from "./oauthPermissions";
import {
  PolicyRadio,
  statusChipClass,
  type CustomMcpDrawerTab,
} from "./customMcpDrawerPrimitives";
import { CustomMcpAuthPanel } from "./CustomMcpAuthPanel";
import { CustomMcpToolsPanel } from "./CustomMcpToolsPanel";
import "./connections.css";

export type { CustomMcpDrawerTab } from "./customMcpDrawerPrimitives";
export { CustomMcpConnectDrawer } from "./CustomMcpConnectDrawer";

/**
 * Inspect and manage one connected Custom MCP server inside DrawerShell.
 * Non-owners see read-only tools, instructions, guide, and auth metadata.
 */
export function CustomMcpInspectDrawer({
  connection,
  canWrite,
  initialTab = "tools",
  onClose,
  onUpdated,
  onRevoked,
}: {
  connection: CustomMcpConnectionSummary;
  canWrite: boolean;
  initialTab?: CustomMcpDrawerTab;
  onClose: () => void;
  onUpdated: (next: CustomMcpConnectionSummary) => void;
  onRevoked: (id: string) => void;
}) {
  const t = useTranslate();
  const canEdit = canWrite || (connection.visibility === "personal" && connection.connected_by_you === true);
  const canEditPolicy = canWrite;
  const [tab, setTab] = useState<CustomMcpDrawerTab>(initialTab);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<{ ok: boolean; text: string } | null>(null);

  // Tool modes draft keyed by tool_name.
  const [modeDraft, setModeDraft] = useState<Record<string, CustomMcpToolMode>>(() =>
    Object.fromEntries((connection.tools ?? []).map((pin) => [pin.tool_name, pin.mode])),
  );

  // Agent guide draft & import URL.
  const [guideDraft, setGuideDraft] = useState(connection.agent_guide_md ?? "");
  const [guideSource, setGuideSource] = useState<string | null>(connection.agent_guide_source);
  const [importUrl, setImportUrl] = useState(connection.agent_guide_source ?? "");

  // Auth rotation & disconnect states.
  const [rotateKind, setRotateKind] = useState<"bearer" | "header" | "none">("bearer");
  const [rotateToken, setRotateToken] = useState("");
  const [rotateHeadersText, setRotateHeadersText] = useState("");
  const [revokeOpen, setRevokeOpen] = useState(false);
  const [revokeArmed, setRevokeArmed] = useState(false);

  // Routine & agent policy draft (for Policies tab).
  const agentsState = useMaybeResource(canEditPolicy ? resources.agents : null);
  useEffect(() => {
    if (canEditPolicy && tab === "policies") {
      void resources.agents.revalidate();
    }
  }, [canEditPolicy, tab]);
  const [policyLoaded, setPolicyLoaded] = useState(!canEditPolicy);
  const needsDetails = connection.tools === undefined;
  const [detailsLoading, setDetailsLoading] = useState(needsDetails);
  const [detailsError, setDetailsError] = useState<string | null>(null);
  const onUpdatedRef = useRef(onUpdated);
  onUpdatedRef.current = onUpdated;

  useEffect(() => {
    if (!needsDetails) {
      setDetailsLoading(false);
      setDetailsError(null);
      return;
    }
    let alive = true;
    setDetailsLoading(true);
    setDetailsError(null);
    api
      .customMcpList(true)
      .then((res) => {
        if (!alive) return;
        const full = res.connections.find((item) => item.id === connection.id);
        if (full) onUpdatedRef.current(full);
        setDetailsLoading(false);
      })
      .catch((e: unknown) => {
        if (!alive) return;
        setDetailsError(customMcpErrorText(e));
        setDetailsLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [connection.id, needsDetails]);
  const [baseVis, setBaseVis] = useState<"shared" | "personal">(connection.visibility);
  const [baseWriteMode, setBaseWriteMode] = useState<"ask_approval" | "read_only">("ask_approval");
  const [baseExt, setBaseExt] = useState(false);
  const [baseAgents, setBaseAgents] = useState<string[]>([]);
  const [visDraft, setVisDraft] = useState<"shared" | "personal">(connection.visibility);
  const [writeModeDraft, setWriteModeDraft] = useState<"ask_approval" | "read_only">("ask_approval");
  const [extDraft, setExtDraft] = useState(false);
  const [agentsDraft, setAgentsDraft] = useState<string[]>([]);

  useEffect(() => {
    setVisDraft(connection.visibility);
    setBaseVis(connection.visibility);
  }, [connection.id, connection.visibility]);

  useEffect(() => {
    if (!canEditPolicy) {
      setPolicyLoaded(true);
      return;
    }
    let alive = true;
    setPolicyLoaded(false);
    routinesApi
      .connectionPolicy(connection.id)
      .then((res) => {
        if (!alive) return;
        const p = res.policy;
        const vis = p.visibility === "personal" ? "personal" : "shared";
        const wm = p.write_mode === "read_only" ? "read_only" : "ask_approval";
        const ext = Boolean(p.allow_external_triggers);
        const ag = Array.isArray(p.allowed_agents) ? p.allowed_agents : [];
        setBaseVis(vis);
        setVisDraft(vis);
        setBaseWriteMode(wm);
        setWriteModeDraft(wm);
        setBaseExt(ext);
        setExtDraft(ext);
        setBaseAgents(ag);
        setAgentsDraft(ag);
        setPolicyLoaded(true);
      })
      .catch(() => {
        if (alive) setPolicyLoaded(true);
      });
    return () => {
      alive = false;
    };
  }, [canEditPolicy, connection.id]);

  const prevModesRef = useRef<{ id: string; modes: Record<string, CustomMcpToolMode> }>({
    id: connection.id,
    modes: Object.fromEntries((connection.tools ?? []).map((pin) => [pin.tool_name, pin.mode])),
  });

  useEffect(() => {
    const nextModes = Object.fromEntries((connection.tools ?? []).map((pin) => [pin.tool_name, pin.mode]));
    if (prevModesRef.current.id !== connection.id) {
      prevModesRef.current = { id: connection.id, modes: nextModes };
      setModeDraft(nextModes);
      return;
    }
    const prevModes = prevModesRef.current.modes;
    setModeDraft((cur) => {
      const merged: Record<string, CustomMcpToolMode> = {};
      for (const pin of connection.tools ?? []) {
        const draft = cur[pin.tool_name];
        const prevMode = prevModes[pin.tool_name];
        const hadUnsavedEdit = draft !== undefined && prevMode !== undefined && draft !== prevMode;
        merged[pin.tool_name] = hadUnsavedEdit && pin.mode === prevMode ? draft : pin.mode;
      }
      return merged;
    });
    prevModesRef.current = { id: connection.id, modes: nextModes };
  }, [connection.id, connection.snapshot_revision, connection.pending_revision, connection.tools]);

  useEffect(() => {
    setGuideDraft(connection.agent_guide_md ?? "");
    setGuideSource(connection.agent_guide_source);
    if (connection.agent_guide_source) setImportUrl(connection.agent_guide_source);
  }, [connection.id, connection.agent_guide_md, connection.agent_guide_source]);

  const [selectedScopes, setSelectedScopes] = useState<string[]>(connection.oauth_scopes);
  const popupCleanupRef = useRef<(() => void) | null>(null);
  useEffect(() => {
    setSelectedScopes(connection.oauth_scopes);
  }, [connection.id, connection.oauth_scopes]);
  useEffect(() => () => { popupCleanupRef.current?.(); }, []);

  useEffect(() => {
    setTab(initialTab);
  }, [initialTab, connection.id]);

  const statusView = customMcpStatusView(connection);
  const tools = connection.tools ?? [];
  const changedTools = tools
    .filter((pin) => modeDraft[pin.tool_name] && modeDraft[pin.tool_name] !== pin.mode)
    .map((pin) => ({ tool_name: pin.tool_name, mode: modeDraft[pin.tool_name]! }));
  const toolsDirty = changedTools.length > 0;
  const guideDirty = guideDraft !== (connection.agent_guide_md ?? "");
  const isOAuth = connection.auth_kind === "oauth" || connection.auth_kind === "oauth_static";
  const isStandingCatalog = !!connection.standing_read_profile || connection.standing_read_access === "confirm";
  const hasDrift =
    connection.status === "needs_review" ||
    connection.tools_summary.drifted > 0 ||
    connection.instructions_drifted;

  const returnTo =
    typeof window !== "undefined" ? `${window.location.origin}/settings/connections` : undefined;

  const runAction = async (key: string, fn: () => Promise<void>) => {
    if (!canEdit || busyAction) return;
    setBusyAction(key);
    setFeedback(null);
    try {
      await fn();
    } catch (e: unknown) {
      setFeedback({ ok: false, text: customMcpErrorText(e) });
    } finally {
      setBusyAction(null);
    }
  };

  const syncTools = () => runAction("sync", async () => {
    const res = await api.customMcpSync(connection.id);
    onUpdated(res.connection);
    setFeedback({ ok: true, text: t("Tool snapshot synced from remote MCP server.") });
  });

  const allowCatalogReads = () => runAction("catalog", async () => {
    if (!Number.isSafeInteger(connection.snapshot_revision) || connection.snapshot_revision <= 0) {
      throw new Error("Refresh and review the connection before allowing read access.");
    }
    const list = await api.customMcpList();
    const row = list.connections.find((item) => item.id === connection.id);
    const offer = list.standing_read_offers?.find((item) => {
      try {
        return new URL(item.endpoint_url).href === new URL(connection.endpoint_url).href &&
          item.required_scopes.length === connection.oauth_scopes.length &&
          item.required_scopes.every((scope) => connection.oauth_scopes.includes(scope)) &&
          (!connection.standing_read_profile || item.profile === connection.standing_read_profile);
      } catch { return false; }
    });
    if (!offer || !row || !row.connected_by_you || row.standing_read_access !== "confirm" ||
        row.endpoint_url !== connection.endpoint_url || row.snapshot_revision !== connection.snapshot_revision ||
        row.oauth_scopes.length !== offer.required_scopes.length ||
        !offer.required_scopes.every((scope) => row.oauth_scopes.includes(scope)) ||
        (row.standing_read_profile && row.standing_read_profile !== offer.profile)) {
      throw new Error("Cadence could not verify this Custom MCP connection.");
    }
    const res = await api.customMcpAllowCatalogReads(connection.id, connection.snapshot_revision);
    if (res.connection.id !== row.id || !res.connection.connected_by_you ||
        res.connection.endpoint_url !== row.endpoint_url || res.connection.standing_read_profile !== offer.profile ||
        res.connection.standing_read_access !== "allowed" ||
        res.connection.oauth_scopes.length !== offer.required_scopes.length ||
        !offer.required_scopes.every((scope) => res.connection.oauth_scopes.includes(scope))) {
      throw new Error("Cadence could not verify this Custom MCP connection.");
    }
    onUpdated(res.connection);
    setFeedback({ ok: true, text: t("Read access updated.") });
  });

  const saveToolModes = () => {
    if (changedTools.length === 0) return;
    return runAction("tools", async () => {
      const res = await api.customMcpUpdateTools(connection.id, changedTools);
      onUpdated(res.connection);
      setFeedback({ ok: true, text: t("Tool permissions saved.") });
    });
  };

  const acceptDrift = () => runAction("drift", async () => {
    const res = await api.customMcpAcceptDrift(connection.id, changedTools.length > 0 ? { tools: changedTools } : {});
    onUpdated(res.connection);
    setFeedback({ ok: true, text: t("Pending changes accepted into a new pinned revision.") });
  });

  const acceptToolDrift = (pin: CustomMcpToolPin) => runAction(`drift:${pin.tool_name}`, async () => {
    const draftMode = modeDraft[pin.tool_name];
    const includeMode =
      pin.pending_change !== "removed" && draftMode !== undefined && draftMode !== pin.mode;
    const res = await api.customMcpAcceptDrift(connection.id, {
      tool_names: [pin.tool_name],
      ...(includeMode ? { tools: [{ tool_name: pin.tool_name, mode: draftMode }] } : {}),
    });
    onUpdated(res.connection);
    const stillPending =
      res.connection.status === "needs_review" ||
      res.connection.tools_summary.drifted > 0 ||
      res.connection.instructions_drifted;
    setFeedback({
      ok: true,
      text: stillPending
        ? t("Accepted change for {tool}. Remaining changes still await review.").replace("{tool}", pin.tool_name)
        : t("Pending changes accepted into a new pinned revision."),
    });
  });

  const launchOAuthFlow = async (body: {
    return_to?: string;
    required_scopes?: string[];
    scope_mode?: "union" | "replace";
  }) => {
    const res = await api.customMcpOAuthStart(connection.id, { ...body, popup: true });
    const safeUrl = customMcpAuthorizationUrl(res);
    if (safeUrl === null) {
      setFeedback({ ok: false, text: t("Server did not return a valid https:// authorization URL.") });
      return;
    }
    if (typeof window === "undefined") return;
    popupCleanupRef.current?.();
    let blocked = false;
    popupCleanupRef.current = openOAuthPopup(safeUrl, {
      expectedOrigin: window.location.origin,
      onBlocked: () => {
        blocked = true;
        window.location.assign(safeUrl);
      },
      onComplete: async (result) => {
        popupCleanupRef.current = null;
        if (result.outcome === "connected") {
          try {
            const refreshed = await api.customMcpList(true);
            const updated = refreshed.connections.find((item) => item.id === connection.id);
            if (updated) onUpdatedRef.current(updated);
            setFeedback({ ok: true, text: t("OAuth permissions updated.") });
          } catch (e: unknown) {
            setFeedback({ ok: false, text: customMcpErrorText(e) });
          }
        } else if (result.outcome === "cancelled") {
          setFeedback({ ok: false, text: t("Authorization cancelled.") });
        } else {
          setFeedback({ ok: false, text: t("OAuth authorization could not complete.") });
        }
      },
    });
    if (blocked) popupCleanupRef.current = null;
  };

  const reconnectOAuth = () => runAction("oauth", () =>
    launchOAuthFlow(returnTo ? { return_to: returnTo } : {}),
  );

  const updatePermissionsOAuth = () => runAction("oauth-permissions", () =>
    launchOAuthFlow({
      ...(returnTo ? { return_to: returnTo } : {}),
      required_scopes: selectedScopes,
      scope_mode: "replace",
    }),
  );

  const importGuide = () => {
    const normalizedImportUrl = normalizeUrlInput(importUrl);
    const urlErr = validateCustomMcpUrlInput(normalizedImportUrl);
    if (urlErr !== null) {
      if (canEdit && !busyAction) setFeedback({ ok: false, text: t(urlErr) });
      return;
    }
    if (normalizedImportUrl !== importUrl) setImportUrl(normalizedImportUrl);
    return runAction("import-guide", async () => {
      const res = await api.customMcpImportGuide(connection.id, normalizedImportUrl);
      setGuideDraft(res.markdown);
      setGuideSource(res.source_url);
      setFeedback({ ok: true, text: t("Imported Markdown draft for review — click Save agent guide to apply.") });
    });
  };

  const saveGuide = () => runAction("save-guide", async () => {
    const res = await api.customMcpUpdateGuide(connection.id, { markdown: guideDraft, source: guideSource });
    onUpdated(res.connection);
    setFeedback({ ok: true, text: t("Workspace Agent Guide saved.") });
  });

  const savePolicy = () => {
    if (!canEditPolicy) return;
    return runAction("policy", async () => {
      const effectiveExt = visDraft === "shared" ? extDraft : false;
      const res = await routinesApi.connectionPolicySet(connection.id, {
        visibility: visDraft,
        write_mode: writeModeDraft,
        allow_external_triggers: effectiveExt,
        allowed_agents: agentsDraft,
      });
      const nextVis = res.policy.visibility === "personal" ? "personal" : "shared";
      const nextWm = res.policy.write_mode === "read_only" ? "read_only" : "ask_approval";
      const nextExt = Boolean(res.policy.allow_external_triggers);
      const nextAg = Array.isArray(res.policy.allowed_agents) ? res.policy.allowed_agents : [];
      setBaseVis(nextVis); setVisDraft(nextVis);
      setBaseWriteMode(nextWm); setWriteModeDraft(nextWm);
      setBaseExt(nextExt); setExtDraft(nextExt);
      setBaseAgents(nextAg); setAgentsDraft(nextAg);
      onUpdated({ ...connection, visibility: nextVis });
      setFeedback({ ok: true, text: t("Access settings saved.") });
    });
  };

  const toggleAllowedAgent = (alias: string) => {
    setAgentsDraft((prev) => (prev.includes(alias) ? prev.filter((item) => item !== alias) : [...prev, alias]));
  };

  const submitRotate = async () => {
    if (!canEdit || busyAction) return;
    let customHeaders: Array<{ name: string; value: string }> | undefined;
    if (rotateKind === "bearer" && !rotateToken.trim()) {
      setFeedback({ ok: false, text: t("Enter the new Bearer token.") });
      return;
    }
    if (rotateKind === "header") {
      const checked = parseCustomHeadersInput(rotateHeadersText);
      if (checked.error !== null) {
        setFeedback({ ok: false, text: t(checked.error) });
        return;
      }
      customHeaders = checked.headers;
    }
    setBusyAction("rotate");
    setFeedback(null);
    try {
      const res = await api.customMcpRotateAuth(connection.id, {
        auth_kind: rotateKind,
        ...(rotateKind === "bearer" ? { bearer_token: rotateToken.trim() } : {}),
        ...(rotateKind === "header" && customHeaders ? { custom_headers: customHeaders } : {}),
      });
      onUpdated(res.connection);
      setFeedback({ ok: true, text: t("Credentials updated.") });
    } catch (e: unknown) {
      setFeedback({ ok: false, text: customMcpErrorText(e) });
    } finally {
      setRotateToken("");
      setRotateHeadersText("");
      setBusyAction(null);
    }
  };

  const submitRevoke = () => {
    if (!canEdit || (!isStandingCatalog && !revokeArmed) || busyAction) return;
    setBusyAction("revoke");
    setFeedback(null);
    void api.customMcpRevoke(connection.id)
      .then(() => onRevoked(connection.id))
      .catch((e: unknown) => {
        setFeedback({ ok: false, text: customMcpErrorText(e) });
        setBusyAction(null);
      });
  };

  const okBanner = feedback?.ok ? <div className="custmcp-ok-banner" role="status">{feedback.text}</div> : null;

  const disconnectControl = canEdit && (
    <div className="border-t border-ink-700 pt-3 space-y-2">
      {!revokeOpen ? (
        <Button size="sm" variant="danger" disabled={busyAction !== null} onClick={() => setRevokeOpen(true)}>{t("Disconnect server…")}</Button>
      ) : (
        <div className="space-y-2">
          <p className="text-label text-ink-200 break-words">
            {t(isStandingCatalog ? "Disconnecting stops Atlas from using this connection." : "Disconnecting removes stored credentials and pinned tools for this Custom MCP server immediately.")}
          </p>
          {!isStandingCatalog && (
            <label className="flex items-start gap-2 text-label text-ink-300">
              <input type="checkbox" checked={revokeArmed} onChange={(e) => setRevokeArmed(e.target.checked)} disabled={busyAction !== null} className="mt-0.5" />
              <span>{t("I understand disconnecting disables all tools from this server.")}</span>
            </label>
          )}
          <div className="flex flex-wrap gap-2">
            <Button size="sm" variant="danger" loading={busyAction === "revoke"} disabled={(!isStandingCatalog && !revokeArmed) || busyAction !== null} onClick={submitRevoke}>
              {busyAction === "revoke" ? t("Disconnecting…") : t("Disconnect")}
            </Button>
            <Button size="sm" variant="ghost" disabled={busyAction !== null} onClick={() => { setRevokeOpen(false); setRevokeArmed(false); }}>
              {t("Cancel")}
            </Button>
          </div>
        </div>
      )}
    </div>
  );

  const toolsPanel = (
    <CustomMcpToolsPanel
      connection={connection}
      canEdit={canEdit}
      isOAuth={isOAuth}
      isStandingCatalog={isStandingCatalog}
      hasDrift={hasDrift}
      tools={tools}
      modeDraft={modeDraft}
      setModeDraft={setModeDraft}
      toolsDirty={toolsDirty}
      detailsLoading={detailsLoading}
      detailsError={detailsError}
      needsDetails={needsDetails}
      busyAction={busyAction}
      okBanner={okBanner}
      disconnectControl={disconnectControl}
      onAllowCatalogReads={() => void allowCatalogReads()}
      onSyncTools={() => void syncTools()}
      onReconnectOAuth={() => void reconnectOAuth()}
      onOpenAuthTab={() => setTab("auth")}
      onAcceptDrift={() => void acceptDrift()}
      onAcceptToolDrift={(pin) => void acceptToolDrift(pin)}
      onSaveToolModes={() => void saveToolModes()}
    />
  );

  const guidePanel = (
    <div className="space-y-4 min-w-0">
      {okBanner}
      <section className="space-y-1.5 min-w-0">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h4 className="slabel">{t("Pinned server instructions (initialize.instructions)")}</h4>
          <span className="chip bg-ink-800 text-ink-400">{t("Untrusted data")}</span>
        </div>
        <p className="text-micro text-ink-500 break-words">
          {t("Captured automatically when syncing tools and passed to agents on-demand inside an untrusted data wrapper.")}
        </p>
        {detailsLoading && connection.server_instructions === undefined ? (
          <p className="text-label text-ink-400" role="status">{t("Loading tools…")}</p>
        ) : connection.server_instructions?.trim() ? (
          <pre className="custmcp-pre" tabIndex={0}>{connection.server_instructions}</pre>
        ) : (
          <p className="text-label text-ink-400">{t("This server did not report initialize.instructions.")}</p>
        )}
        {connection.instructions_drifted && (
          <div className="rounded border border-warn/40 bg-warn/10 p-2.5 space-y-2">
            <p className="text-micro font-medium text-warn">{t("Pending upstream instructions (not yet pinned)")}</p>
            <pre className="custmcp-pre" tabIndex={0}>{connection.pending_server_instructions ?? t("(cleared upstream)")}</pre>
            {canEdit && (
              <Button size="sm" variant="primary" loading={busyAction === "drift"} disabled={busyAction !== null} onClick={() => void acceptDrift()}>
                {busyAction === "drift" ? t("Accepting…") : t("Accept all changes & pin revision")}
              </Button>
            )}
          </div>
        )}
      </section>
      <section className="space-y-2 border-t border-ink-700 pt-3 min-w-0">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h4 className="slabel">{t("Workspace Agent Guide (Owner-reviewed Markdown)")}</h4>
          {guideSource && <span className="text-micro text-ink-500 num break-all">{guideSource}</span>}
        </div>
        <p className="text-micro text-ink-400 break-words">
          {t("Optional owner-approved usage rules (workflow order, field defaults, or imported llms.txt notes) returned alongside find_tools({ id }).")}
        </p>
        {canEdit ? (
          <>
            <div className="flex flex-wrap gap-2">
              <input
                type="url" value={importUrl} onChange={(e) => setImportUrl(e.target.value)}
                placeholder="https://docs.example.com/llms.txt" aria-label={t("Import Markdown from URL")}
                className="field flex-1 min-w-[12rem] num" disabled={busyAction !== null}
              />
              <Button size="sm" variant="secondary" loading={busyAction === "import-guide"} disabled={busyAction !== null || importUrl.trim() === ""} onClick={() => void importGuide()}>
                {busyAction === "import-guide" ? t("Importing…") : t("Import llms.txt / Docs")}
              </Button>
            </div>
            <textarea
              rows={8} maxLength={32768} value={guideDraft} onChange={(e) => setGuideDraft(e.target.value)}
              placeholder="# Usage notes for agents&#10;- Call search_customers before create_invoice..."
              aria-label={t("Workspace Agent Guide Markdown")} className="field w-full num" disabled={busyAction !== null}
            />
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-micro text-ink-500 num">{guideDraft.length} / 32768</span>
              <div className="flex flex-wrap gap-2">
                {guideDraft !== "" && (
                  <Button size="sm" variant="ghost" disabled={busyAction !== null} onClick={() => { setGuideDraft(""); setGuideSource(null); }}>
                    {t("Clear draft")}
                  </Button>
                )}
                <Button size="sm" variant="primary" loading={busyAction === "save-guide"} disabled={busyAction !== null || !guideDirty} onClick={() => void saveGuide()}>
                  {busyAction === "save-guide" ? t("Saving…") : t("Save agent guide")}
                </Button>
              </div>
            </div>
          </>
        ) : connection.agent_guide_md?.trim() ? (
          <pre className="custmcp-pre" tabIndex={0}>{connection.agent_guide_md}</pre>
        ) : (
          <p className="text-label text-ink-400">{t("No workspace agent guide saved.")}</p>
        )}
      </section>
    </div>
  );

  const rosterAgents = agentsState?.data?.agents ?? [];
  const effectiveExt = visDraft === "shared" ? extDraft : false;
  const policyDirty =
    visDraft !== baseVis || writeModeDraft !== baseWriteMode || effectiveExt !== baseExt ||
    [...agentsDraft].sort().join(",") !== [...baseAgents].sort().join(",");

  const policiesPanel = (
    <div className="space-y-4 min-w-0">
      {okBanner}
      {!canEditPolicy ? (
        <div className="conn-policy" data-mcp-policy-readonly>
          <div className="conn-policy-group">
            <span className="slabel">{t("Who can use this server")}</span>
            <p className="text-label text-ink-200">{t(connection.visibility === "shared" ? "Shared with company" : "Just me (Personal)")}</p>
            <p className="text-micro text-ink-400 break-words">
              {connection.visibility === "shared"
                ? t("Everyone in the workspace and allowed agents can use enabled read tools.")
                : t("Only your own assistant turns can use this server.")}
            </p>
          </div>
          <div className="conn-policy-group">
            <span className="slabel">{t("Action safety")}</span>
            <p className="text-micro text-ink-400 break-words">
              {connection.visibility === "shared"
                ? t("Only workspace owners can approve writes or change sharing and agent policies.")
                : t("Only workspace owners can promote a personal connection to Shared with workspace.")}
            </p>
          </div>
        </div>
      ) : (
        <div className="conn-policy" data-connection-policy>
          {!policyLoaded && <p className="text-micro text-ink-500">{t("Loading access policies…")}</p>}
          <div className="conn-policy-group">
            <span className="slabel">{t("Who can use this server")}</span>
            <div className="conn-policy-grid" role="radiogroup" aria-label={t("Who can use this server")}>
              <PolicyRadio checked={visDraft === "shared"} disabled={busyAction !== null} title={t("Shared with workspace")} sub={t("Team members and assigned routines can use this connection.")} onClick={() => setVisDraft("shared")} />
              <PolicyRadio checked={visDraft === "personal"} disabled={busyAction !== null} title={t("Just me (Personal)")} sub={t("Only your turns and routines pinned to this account can use it.")} onClick={() => setVisDraft("personal")} />
            </div>
          </div>
          {visDraft === "shared" && connection.visibility === "personal" && (
            <div className="rounded border border-warn/40 bg-warn/10 p-2.5 text-micro text-ink-200 break-words" role="note">
              {t("Promoting to Shared resets any write tools set to Always allow back to Ask first, and shares this connection with the workspace.")}
            </div>
          )}
          {visDraft === "shared" ? (
            rosterAgents.length > 0 && (
              <div className="conn-policy-group">
                <span className="slabel">{t("Agent access")}</span>
                <p className="text-micro text-ink-400 break-words">
                  {t("All workspace agents may call this shared MCP server. Restrict access by switching to Personal or configuring agent permissions below.")}
                </p>
              <div className="space-y-1">
                {rosterAgents.map((agentRow) => {
                  const checked = agentsDraft.includes(agentRow.alias);
                  return (
                    <button key={agentRow.alias} type="button" role="checkbox" aria-checked={checked} disabled={busyAction !== null} className="conn-policy-toggle" onClick={() => toggleAllowedAgent(agentRow.alias)}>
                      <span className="conn-policy-box" aria-hidden>{checked ? "✓" : ""}</span>
                      <span className="min-w-0 break-words num">{agentRow.alias}</span>
                    </button>
                  );
                })}
              </div>
            </div>
            )
          ) : (
            <div className="conn-policy-group">
              <span className="slabel">{t("Agent access")}</span>
              <p className="text-micro text-ink-400 break-words">
                {t("Only your own assistant turns can use this server.")}
              </p>
            </div>
          )}
          <div className="conn-policy-group">
            <span className="slabel">{t("Action safety")}</span>
            <div className="conn-policy-grid" role="radiogroup" aria-label={t("Action safety")}>
              <PolicyRadio checked={writeModeDraft === "ask_approval"} disabled={busyAction !== null} title={t("Ask for approval first")} sub={t("Drafts and external writes wait for approval.")} onClick={() => setWriteModeDraft("ask_approval")} />
              <PolicyRadio checked={writeModeDraft === "read_only"} disabled={busyAction !== null} title={t("Read only")} sub={t("Agents can read data; external writes are blocked.")} onClick={() => setWriteModeDraft("read_only")} />
            </div>
          </div>
          {visDraft === "shared" && (
            <div className="conn-policy-group">
              <span className="slabel">{t("Incoming triggers")}</span>
              <button type="button" role="checkbox" aria-checked={extDraft} disabled={busyAction !== null} className="conn-policy-toggle" onClick={() => setExtDraft((v) => !v)}>
                <span className="conn-policy-box" aria-hidden>{extDraft ? "✓" : ""}</span>
                <span className="min-w-0 break-words">{t("Allow incoming emails or webhooks to trigger actions")}</span>
              </button>
            </div>
          )}
          {policyDirty && (
            <div>
              <Button size="sm" variant="primary" loading={busyAction === "policy"} disabled={busyAction !== null} onClick={() => void savePolicy()}>
                {busyAction === "policy" ? t("Saving…") : t("Save access settings")}
              </Button>
            </div>
          )}
        </div>
      )}
    </div>
  );

  const authPanel = (
    <CustomMcpAuthPanel
      connection={connection}
      canEdit={canEdit}
      isOAuth={isOAuth}
      isStandingCatalog={isStandingCatalog}
      busyAction={busyAction}
      okBanner={okBanner}
      disconnectControl={disconnectControl}
      selectedScopes={selectedScopes}
      setSelectedScopes={setSelectedScopes}
      rotateKind={rotateKind}
      setRotateKind={setRotateKind}
      rotateToken={rotateToken}
      setRotateToken={setRotateToken}
      rotateHeadersText={rotateHeadersText}
      setRotateHeadersText={setRotateHeadersText}
      onUpdatePermissionsOAuth={() => void updatePermissionsOAuth()}
      onReconnectOAuth={() => void reconnectOAuth()}
      onSubmitRotate={() => void submitRotate()}
    />
  );

  const tabs: DrawerTab[] = [
    { id: "tools", label: `${t("Pinned Tools")} (${tools.length})`, panel: toolsPanel },
    { id: "guide", label: t("Instructions & Guide"), panel: guidePanel },
    { id: "policies", label: t("Policies"), panel: policiesPanel },
    { id: "auth", label: t("Auth & Access"), panel: authPanel },
  ];

  const warningText = feedback && !feedback.ok ? feedback.text : undefined;

  return (
    <DrawerShell
      kind="custom-mcp" scrim="board" modal trapFocus size="md"
      label={connection.name} kicker={t("Custom MCP server")} title={connection.name} subtitle={connection.endpoint_host}
      pills={
        <>
          <span className={`chip ${statusChipClass(statusView.tone)}`}>{statusView.tone === "ok" && <IconCheck size={11} />}{t(statusView.label)}</span>
          <span className="chip bg-ink-800 text-ink-300"><IconLock size={11} />{t(customMcpAuthLabel(connection.auth_kind))}</span>
          <span className="chip bg-ink-800 text-ink-300">{t(visibilityBadge({ visibility: connection.visibility }))}</span>
        </>
      }
      warning={warningText} tabs={tabs} tab={tab}
      onTab={(nextId) => { if (nextId === "tools" || nextId === "guide" || nextId === "policies" || nextId === "auth") setTab(nextId); }}
      note={canEdit ? undefined : t("Read-only view — only workspace owners or the creator of a personal server can edit or disconnect it.")}
      onClose={onClose}
    />
  );
}
