import type { WorkProgress } from "../generated/board-api";

/** One declared `inputs:` entry in a workflow's frontmatter (CAD-496). */
export interface WorkflowInput {
  name: string;
  ask?: string | null;
  optional?: boolean;
  /** The declared shape (`kind: slug`), when the workflow pins one. */
  kind?: string | null;
  /** An example value the run form shows in the empty field. */
  example?: string | null;
}

/**
 * `GET /api/projects/<key>/workflows` row — one stored workflow beside
 * PROJECT.md. `approved` is `true`/`false`, or the string
 * "unknown — daemon unreachable" when approvals cannot be read.
 * `error` marks a file that never parsed (a symlink, broken template).
 */
export interface WorkflowRow {
  project: string;
  /** Stored name, or `<app>/<workflow>` for an installed app's (CAD-547). */
  name: string;
  /** The app an `<app>/<wf>` row comes from — absent on stored workflows. */
  app?: string;
  title?: string | null;
  goal?: string | null;
  tickets?: number | null;
  inputs?: WorkflowInput[] | null;
  approved?: boolean | string | null;
  digest?: string | null;
  errors?: string[];
  notes?: string[];
  error?: string;
}

export interface WorkflowsPayload {
  workflows: WorkflowRow[];
}

/**
 * `GET /api/projects/<key>/workflows/<name>/preview` — what
 * `plan propose --workflow` would render for the current inputs, or
 * the refusal in `error` with its named `code` (the daemon's
 * one_line / not_distinct / render_diverged).
 */
export interface WorkflowPreview {
  project: string;
  name: string;
  rendered?: string | null;
  error?: string;
  code?: string | null;
  approved?: boolean | string | null;
  digest?: string | null;
}

/**
 * `GET /api/outbox` — one published `local`-platform item (CAD-546):
 * the effect's project, title and a bounded `preview` of the rendered
 * post, plus the item's outbox path and its board link.
 */
export interface OutboxItem {
  effect_id: string;
  project: string;
  title: string;
  published_at: string;
  post_sha256?: string;
  content_sha256?: string;
  attachments?: { name: string; sha256: string; bytes: number }[];
  preview?: string;
  path?: string;
  board_url?: string;
}

export interface OutboxList {
  items: OutboxItem[];
}

/** `GET /api/outbox?effect_id=` — the item plus its rendered post. */
export interface OutboxDetail {
  item: OutboxItem & { post?: string | null };
}

/**
 * The Apps board's approval word (CAD-557) — why `approved` is false:
 * a matching recorded digest, a record whose digest moved (`changed`),
 * none at all (`unapproved`), or an unreadable approval store
 * (`unknown` — never shown as granted).
 */
export type AppApproval = "approved" | "changed" | "unapproved" | "unknown";

/** Where an app was installed from — a git install pins its commit SHA. */
export interface AppSource {
  kind?: string;
  path?: string;
  url?: string;
  sha?: string;
}

/** One declared connection slot and its effective binding. */
export interface AppSlot {
  slot: string;
  /** The bound connection's name; `null` reads "unbound". */
  bound: string | null;
}

/**
 * `GET /api/apps` row — one installed app per project (`app::ls`).
 * `error` marks a row that never described (a symlink, a stray record,
 * a broken manifest) — the rest of the fields may be absent.
 */
export interface AppRow {
  project: string;
  name: string | null;
  title?: string;
  version?: string;
  /** The app's one-line purpose (`summary:` in app.md), when declared. */
  summary?: string | null;
  /** The bundle's workflow names — bare `do-check`, not `app/do-check`. */
  workflows?: string[];
  /** The card's primary action: the first workflow and its human label. */
  primary?: { workflow: string; label?: string | null } | null;
  connections?: AppSlot[];
  digest?: string;
  state?: string;
  removed?: number | boolean | null;
  approved?: boolean | string | null;
  approval?: AppApproval | string;
  source?: AppSource | null;
  /** The app's default team (CAD-577): input role → agent alias. */
  team?: Record<string, string>;
  installed_at?: string;
  installed_by?: string;
  updated_at?: string;
  error?: string;
}

export interface AppsPayload {
  apps: AppRow[];
  count: number;
}

/** One step of a bundle workflow, from the canonical render (CAD-563). */
export interface AppWorkflowStep {
  /** The ticket's title, input names standing in for values. */
  title: string;
  /** The `agent:` line's value — an input name when it is `{{input}}`. */
  agent?: string | null;
  size?: string | null;
}

/** One bundle workflow's checked summary, as `app show` reports it. */
export interface AppWorkflow {
  /** The app-qualified name — `studio/do-check`. */
  name: string;
  ok?: boolean;
  errors?: string[];
  notes?: string[];
  title?: string | null;
  /** The workflow's human label (`label:`), when declared. */
  label?: string | null;
  tickets?: number | null;
  inputs?: WorkflowInput[] | null;
  /** The steps, in order (CAD-563 r2). */
  steps?: AppWorkflowStep[] | null;
  /** Inputs whose values must differ at render. */
  distinct?: string[] | null;
  uses?: string[];
}

/** A bundle rubric's name and body. */
export interface AppRubric {
  name: string;
  body: string;
}

/**
 * This app's row of `cadence app doctor` — its slot findings. Absent
 * (`null`) when the app is missing from the scan.
 */
export interface AppDoctor {
  project: string;
  app: string;
  slots_ok?: { slot: string; connection: string; verified?: string }[];
  unbound?: string[];
  unknown_connection?: { slot: string; connection: string }[];
  stray_bindings?: string[];
  connection_check?: string;
}

/**
 * `GET /api/apps/<project>/<name>` — the row plus the agent guide, the
 * checked workflow summaries, the rubrics, the install record and the
 * doctor findings.
 */
export interface AppDetail extends Omit<AppRow, "workflows"> {
  project: string;
  name: string;
  guide?: string;
  workflows?: AppWorkflow[];
  rubrics?: AppRubric[];
  record?: Record<string, unknown> | null;
  doctor?: AppDoctor | null;
}

/** One ticket of an app run's plan, as `plan_json` reports it. */
export interface RunTicket {
  id: string;
  title: string;
  status: string;
  size?: string | null;
  /** S=1, M=3, L=8 — the size-weighted progress unit. */
  weight?: number;
  owner?: string | null;
  blocked_by?: string[];
  acceptance?: number;
}

/** The plan block of a run — `plan show`'s shape (CAD-563). */
export interface AppRunPlan {
  /** `proposed` | `approved` | `rejected`. */
  state: string;
  proposed_by?: string | null;
  proposed_at?: string | null;
  decided_by?: string | null;
  decided_at?: string | null;
  reason?: string | null;
  tickets: RunTicket[];
  /** `plan.rs` counts by status (backlog, ready, doing, ...), not by bucket. */
  progress: Omit<WorkProgress, "counts"> & { counts: Record<string, number> };
}

/**
 * `GET /api/apps/<project>/<name>/runs` row — one plan/epic proposed
 * from this app's workflows, by the recorded `plan.workflow`
 * provenance (CAD-563).
 */
export interface AppRun {
  epic: string;
  title: string;
  /** The epic's derived status (rollup over its tickets). */
  status: string;
  /** `<app>/<wf>` — the provenance the epic records. */
  workflow: string;
  plan: AppRunPlan;
}

export interface AppRunsPayload {
  project: string;
  name: string;
  runs: AppRun[];
}

/**
 * `GET /api/apps/<project>/<name>/outputs` — the outbox items this
 * app's runs produced (CAD-563), each naming the runs it is attributed
 * to, plus the sends those runs staged and the operator has not
 * released. Operator-only, like `/api/outbox`: a board that cannot
 * prove the operator gets the route's refusal.
 */
export interface AppOutputsPayload {
  project: string;
  name: string;
  items: AppRunOutput[];
  /** Staged sends awaiting the operator's release (or in flight). */
  pending?: AppPendingSend[];
}

/** One published item, with the runs it is attributed to. */
export interface AppRunOutput extends OutboxItem {
  runs?: string[];
}

/** One staged send of the app's runs the operator has not released. */
export interface AppPendingSend {
  effect_id: string;
  /** `waiting` (awaiting the release) or `decided` (in flight). */
  state: string;
  title?: string | null;
  runs: string[];
}
