import { useEffect, useState } from "react";
import { api } from "../../lib/api";
import { ApiError } from "../../lib/apiError";
import { useTranslate } from "../../lib/locale";
import { resources } from "../../lib/resources";
import type { AgentAccess } from "../../lib/types";
import { navigate } from "../../lib/useLocation";
import Button from "../../ui/Button";
import DrawerShell from "../app-shell/shared/DrawerShell";
import { ProfileBlock } from "./AgentProfile";
import { agentHandleProblem } from "./agentRoles";
import {
  Facts,
  Failed,
  Note,
  Panel,
  Row,
  Rows,
  reading,
  type TabContext,
} from "./agentTabPrimitives";
import { agentLocation } from "./agentView";
import { profileBody } from "./instructionsDoc";

function ModelSection({ c }: { c: TabContext }) {
  const t = useTranslate();
  if (c.hired) {
    return (
      <Panel title="Model">
        <Facts items={[["Model", c.hired.model === "inherit" ? t("Inherit from the runtime") : c.hired.model]]} />
      </Panel>
    );
  }
  return (
    <Panel title="Model, effort & usage">
      {c.profile ? <ProfileBlock agent={c.profile} /> : <Note>{t(c.detailFailed ? "Agent details are unavailable." : "Loading agent details…")}</Note>}
    </Panel>
  );
}

function RuntimeSection({ c }: { c: TabContext }) {
  const t = useTranslate();
  if (c.hired) return null;
  const a = c.detail?.agent;
  const identity: [string, unknown][] = a
    ? [
        ["thread", a.thread_id],
        ["session", a.session_id],
        ["endpoint", a.endpoint],
        ["pid", a.pid],
        ["model", a.model],
        ["generation", a.generation],
        ["cwd", a.cwd],
        ["sandbox", a.sandbox],
      ]
    : [];
  const shown = (v: unknown) => v !== null && v !== undefined && v !== "";
  return (
    <Panel title="Runtime">
      {a ? (
        <dl className="rc-kv">
          <dt>{t("runtime")}</dt>
          <dd>
            {a.provider} / {a.endpoint_kind} ·{" "}
            {c.observed && agentLocation(c.observed) === "cloud"
              ? t("cloud")
              : c.hosted
                ? t("agenticos gateway")
                : t("local")}
          </dd>
          <dt>{t("home")}</dt>
          <dd>{a.cwd ?? "—"}</dd>
          <dt>{t("team role")}</dt>
          <dd>{a.team_role ?? c.observed?.team_role ?? "—"}</dd>
          <dt>{t("profile")}</dt>
          <dd>{typeof a.params?.profile === "string" ? a.params.profile : "—"}</dd>
          {identity
            .filter(([, v]) => shown(v))
            .map(([k, v]) => (
              <div key={k} className="contents">
                <dt>{k}</dt>
                <dd title={String(v)}>{String(v)}</dd>
              </div>
            ))}
          {Object.entries(a.params ?? {})
            .filter(([k]) => k !== "profile")
            .map(([k, v]) => (
              <div key={k} className="contents">
                <dt title={`param ${k}`}>{k}</dt>
                <dd title={typeof v === "string" ? v : JSON.stringify(v)}>
                  {typeof v === "string" ? v : JSON.stringify(v)}
                </dd>
              </div>
            ))}
        </dl>
      ) : c.detailNotServed ? (
        <Note>{t("This board doesn’t report runtime details.")}</Note>
      ) : c.detailFailed ? (
        <Failed text="Agent details are unavailable." onRetry={c.retryDetail} />
      ) : (
        <Note>{t("Loading agent details…")}</Note>
      )}
      {c.resume && (
        <>
          <p className="text-label text-ink-400 my-2">
            {c.observed?.resume_hint ?? t("For use in a terminal by the operator.")}
          </p>
          <pre className="ap-code">{c.resume}</pre>
        </>
      )}
    </Panel>
  );
}

function KnowledgeSection({ c }: { c: TabContext }) {
  const t = useTranslate();
  const project = c.detail?.agent.turn_project ?? null;
  // A hosted profile's folder is keyed by its id, and the board names it. Only
  // a native agent's folder is built from its alias.
  const root = c.hired?.wiki_root ?? `agents/${c.alias}`;
  const folder = `${root}/knowledge`;
  return (
    <Panel title="Knowledge">
      <Rows>
        <Row left={t("Workspace wiki")} right="global/" />
        <Row
          left={t("Project notes of the ticket it works on")}
          right={project ? `projects/${project}/` : t("projects/<key>/ — only while on that ticket")}
        />
        <div className="ap-row">
          <span className="num min-w-0 break-words">{folder}</span>
          <Button variant="ghost" size="sm" href={`/wiki/${folder.split("/").map(encodeURIComponent).join("/")}`}>
            {t("Open")}
          </Button>
        </div>
      </Rows>
    </Panel>
  );
}

function HandleSection({ c }: { c: TabContext }) {
  const t = useTranslate();
  const [draft, setDraft] = useState(c.alias);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setDraft(c.alias);
    setError(null);
  }, [c.alias]);
  if (!c.hired || !c.hostedBoard) return null;
  if (!c.writable) {
    return (
      <Panel title="Mention handle">
        <Facts items={[["Handle", `@${c.alias}`]]} />
      </Panel>
    );
  }
  const next = draft.trim();
  const dirty = next !== c.alias;
  const problem = dirty ? agentHandleProblem(next, c.otherAliases ?? []) : null;

  async function saveHandle() {
    if (!c.hired || !c.writable || saving || !dirty || problem !== null) return;
    setSaving(true);
    setError(null);
    try {
      const { profile: stored } = await api.agentProfile(c.hired.id);
      const { profile: saved } = await api.saveAgentProfile(c.hired.id, {
        ...profileBody(stored, stored.responsibilities, stored.revision),
        name: next,
      });
      await resources.agents.refresh();
      c.toast("ok", t("Handle updated"));
      c.onRenamed?.(saved.name);
    } catch (e) {
      if (e instanceof ApiError && e.status === 409 && e.code === "alias_taken") {
        setError(t("An agent with this name already exists."));
      } else if (e instanceof ApiError && e.status === 409) {
        setError(t("Someone else changed this agent, so nothing was saved. Reload to see the current handle."));
      } else {
        setError(e instanceof Error ? e.message : String(e));
      }
    } finally {
      setSaving(false);
    }
  }

  return (
    <Panel title="Mention handle">
      <form noValidate
        className="rc-fld"
        onSubmit={(e) => {
          e.preventDefault();
          void saveHandle();
        }}
      >
        <label className="rc-fld">
          <span className="lab">{t("Handle")}</span>
          <input
            className="field num"
            value={draft}
            aria-invalid={problem !== null}
            disabled={saving}
            onChange={(e) => {
              setDraft(e.target.value);
              setError(null);
            }}
          />
        </label>
        {problem ? (
          <span className="bad" role="alert">
            {t(problem)}
          </span>
        ) : (
          <span className="hint">
            {t("How you will mention it: @{name}").replace("{name}", () => next || c.alias)}
          </span>
        )}
        {error && (
          <span className="bad" role="alert">
            {error}
          </span>
        )}
        <div className="flex items-center gap-2 pt-1">
          <Button type="submit" variant="secondary" size="sm" disabled={saving || !dirty || problem !== null}>
            {saving ? t("Saving…") : t("Save handle")}
          </Button>
        </div>
      </form>
    </Panel>
  );
}

/** The gear: everything about the agent that isn't one of its sections. */
export function AgentSettingsDrawer({ c, onClose }: { c: TabContext; onClose: () => void }) {
  const t = useTranslate();
  const body = (
    <div className="ap-body">
      <HandleSection c={c} />
      <ModelSection c={c} />
      {c.stats.some(([, value]) => value !== "—") && (
        <Panel title="Figures">
          <Facts items={c.stats.map(([label, value]) => [label, value])} />
        </Panel>
      )}
      <RuntimeSection c={c} />
      <KnowledgeSection c={c} />
      {!c.hired && <Access c={c} />}
    </div>
  );
  return (
    <DrawerShell
      kind="agent-settings"
      scrim="board"
      modal
      trapFocus
      size="md"
      label={t("Agent settings")}
      title={t("Settings")}
      subtitle={c.alias}
      onClose={onClose}
    >
      {body}
    </DrawerShell>
  );
}

/**
 * CAD-1085: durable Capabilities, Connections and Access & security on the
 * agent page. Every fact is read from the daemon (grants and connection
 * metadata) or the already-loaded agent detail; custody facts are stated as
 * reported, and a locked key makes connection metadata unavailable rather
 * than claiming a credential works.
 */
function Access({ c }: { c: TabContext }) {
  const t = useTranslate();
  const [access, setAccess] = useState<AgentAccess | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [notServed, setNotServed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let live = true;
    setAccess(null);
    setFailure(null);
    setNotServed(false);
    api
      .agentAccess(c.alias)
      .then((data) => {
        if (live) setAccess(data);
      })
      .catch((error: unknown) => {
        if (!live) return;
        if (error instanceof ApiError && error.status === 501 && error.code === "not_implemented") setNotServed(true);
        else setFailure(error instanceof ApiError ? error.message : String(error));
      });
    return () => {
      live = false;
    };
  }, [c.alias, attempt]);
  const capabilities = c.detail?.agent.capabilities ?? null;
  const capabilityNames = capabilities ? Object.keys(capabilities).sort() : [];
  const custody = access?.custody ?? null;
  const isolated = custody !== null && custody.isolation !== "none";
  return (
    <div className="space-y-4">
      <section>
        <div className="ap-panel-h">
          <h3>{t("Capabilities")}</h3>
        </div>
        {capabilityNames.length > 0 ? (
          <ul className="text-label text-ink-300 space-y-0.5">
            {capabilityNames.map((name) => (
              <li key={name} className="num break-words">{name}</li>
            ))}
          </ul>
        ) : c.detailFailed && !c.detail ? (
          <p className="text-label text-ink-500">{t("Agent details are unavailable.")}</p>
        ) : reading(c) ? (
          <p className="text-label text-ink-500">{t("Loading agent details…")}</p>
        ) : (
          <p className="text-label text-ink-500">
            {t("No callable capability inventory is reported for this agent yet.")}
          </p>
        )}
      </section>

      <section>
        <div className="ap-panel-h">
          <h3>{t("Connections")}</h3>
        </div>
        {notServed ? (
          <p className="text-label text-ink-500">{t("This board doesn’t record connection access.")}</p>
        ) : failure ? (
          <p className="text-label text-warn" role="alert">
            {t(failure)}{" "}
            <button type="button" className="lnk" onClick={() => setAttempt((n) => n + 1)}>
              {t("Retry")}
            </button>
          </p>
        ) : access === null ? (
          <p className="text-label text-ink-500">{t("Reading connection access…")}</p>
        ) : access.grants.length === 0 ? (
          <p className="text-label text-ink-500">
            {t("This agent holds no connection grants. Credentials stay in custody; an agent receives only authorized operations.")}
          </p>
        ) : (
          <ul className="space-y-1">
            {access.grants.map((grant) => {
              const row = access.connections.find(
                (candidate) =>
                  candidate.provider === grant.platform && candidate.account === grant.account,
              );
              const usable =
                row !== undefined &&
                row.status.adapter_registered &&
                row.status.descriptor_available &&
                row.status.custody_available;
              return (
                <li key={`${grant.platform}:${grant.account}`} className="text-label min-w-0">
                  <span className="text-ink-200 num break-words">
                    {grant.platform} · {grant.account}
                  </span>
                  <span className="text-ink-500"> — {grant.scopes.join(", ")}</span>
                  <span className={usable ? "text-ink-400" : "text-warn"}>
                    {" · "}
                    {usable
                      ? t("connection available")
                      : row === undefined
                        ? t("connection not listed")
                        : t("connection unavailable")}
                  </span>
                </li>
              );
            })}
          </ul>
        )}
        {access?.connections_error ? (
          <p className="text-micro text-warn mt-1" role="status">
            {t("Connection metadata is unavailable while protected custody is locked — the grants above are still durable.")}
          </p>
        ) : null}
        <p className="text-micro text-ink-500 mt-1">
          {t("Network access is not checked here. These rows record authority, not a provider probe.")}
        </p>
      </section>

      <section>
        <div className="ap-panel-h">
          <h3>{t("Access & security")}</h3>
        </div>
        {custody === null ? (
          <p className="text-label text-ink-500">{t("Custody state is not reported.")}</p>
        ) : (
          <dl className="text-label space-y-1">
            <div className="flex flex-wrap gap-x-2">
              <dt className="text-ink-500">{t("Encrypted store")}</dt>
              <dd className="text-ink-200">{custody.configured ? t("configured") : t("not configured")}</dd>
            </div>
            <div className="flex flex-wrap gap-x-2">
              <dt className="text-ink-500">{t("Key session")}</dt>
              <dd className="text-ink-200">
                {custody.fenced ? t("fenced") : custody.unlocked ? t("unlocked") : t("locked")}
              </dd>
            </div>
            <div className="flex flex-wrap gap-x-2">
              <dt className="text-ink-500">{t("Runtime isolation")}</dt>
              <dd className={isolated ? "text-ink-200" : "text-warn"}>
                {isolated ? custody.isolation : t("none — storage only")}
              </dd>
            </div>
            <div className="flex flex-wrap gap-x-2">
              <dt className="text-ink-500">{t("Protected execution")}</dt>
              <dd className={custody.protected && isolated ? "text-ink-200" : "text-warn"}>
                {custody.protected && isolated ? t("reported protected") : t("unavailable")}
              </dd>
            </div>
          </dl>
        )}
        <p className="text-micro text-ink-500 mt-1">
          {t("Credentials, decryption and management permits never reach this agent. Changing grants or custody is the operator's action in Settings.")}
        </p>
        {c.writable && (
          <div className="flex flex-wrap gap-2 mt-2">
            <Button size="sm" onClick={() => navigate("/settings/permissions")}>
              {t("Master permissions")}
            </Button>
            <Button size="sm" onClick={() => navigate("/settings/connections")}>
              {t("Connections")}
            </Button>
          </div>
        )}
      </section>
    </div>
  );
}
