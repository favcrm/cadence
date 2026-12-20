import type { AppDetail, AppOutputsPayload, AppRunsPayload, AppsPayload, OutboxDetail, OutboxList } from "../types";
import { get, post } from "./http";

/**
 * `GET /api/apps` — every installed app, one row per `<project>/<app>`
 * (CAD-557). `?project=` scopes the list to one project.
 */
export const apps = (project?: string) =>
  get<AppsPayload>(project ? `/api/apps?project=${encodeURIComponent(project)}` : "/api/apps");

/**
 * `GET /api/apps/<project>/<name>` — one app: guide, checked workflow
 * summaries, rubrics, bindings, install record, doctor findings.
 */
export const app = (project: string, name: string) =>
  get<AppDetail>(`/api/apps/${encodeURIComponent(project)}/${encodeURIComponent(name)}`);

/**
 * `GET /api/apps/<project>/<name>/runs` — the plans/epics proposed
 * from this app's workflows, by the recorded `plan.workflow`
 * provenance (CAD-563).
 */
export const appRuns = (project: string, name: string) =>
  get<AppRunsPayload>(
    `/api/apps/${encodeURIComponent(project)}/${encodeURIComponent(name)}/runs`,
  );

/**
 * `GET /api/apps/<project>/<name>/outputs` — the outbox items this
 * app's runs produced (CAD-563); operator-only, like `/api/outbox`.
 */
export const appOutputs = (project: string, name: string) =>
  get<AppOutputsPayload>(
    `/api/apps/${encodeURIComponent(project)}/${encodeURIComponent(name)}/outputs`,
  );

/**
 * `POST /api/apps/<project>/<name>/approve` — relays the daemon's
 * `app_approve`; operator-only on the board, so the body is `{}` —
 * attribution is the board's proven connection, not a field.
 */
export const appApprove = (project: string, name: string) =>
  post<Record<string, unknown>>(
    `/api/apps/${encodeURIComponent(project)}/${encodeURIComponent(name)}/approve`,
    {},
  );

/**
 * `POST /api/apps/<project>/<name>/team` — relays the daemon's
 * `app_set_team`; operator-only. The body carries the app's default
 * team as `<input>=<agent>` pairs (CAD-577).
 */
export const appSetTeam = (project: string, name: string, team: string[]) =>
  post<Record<string, unknown>>(
    `/api/apps/${encodeURIComponent(project)}/${encodeURIComponent(name)}/team`,
    { team },
  );

/**
 * `POST /api/apps/<project>/<name>/worker` — relays the daemon's
 * `app_add_worker`: join a new Devin worker for one team role, with a
 * unique role-prefixed alias, under the operator. Operator-only
 * (CAD-577).
 */
export const appAddWorker = (project: string, name: string, role: string) =>
  post<{ alias?: string; role?: string }>(
    `/api/apps/${encodeURIComponent(project)}/${encodeURIComponent(name)}/worker`,
    { role },
  );

/** `GET /api/outbox` — the `local` platform's published items (operator-only). */
export const outbox = () => get<OutboxList>("/api/outbox");

/** `GET /api/outbox?effect_id=` — one item, rendered post included. */
export const outboxItem = (effectId: string) =>
  get<OutboxDetail>(`/api/outbox?effect_id=${encodeURIComponent(effectId)}`);
