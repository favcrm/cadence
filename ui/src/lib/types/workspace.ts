import type * as Api from "../generated/board-api";

/** GET /api/meta — what this client may do and who writes credit to,
 *  plus the build identity of the serving binary and the daemon's when
 *  reachable. Tailnet-shared boards resolve the actor from Tailscale
 *  identity headers; `read_only` boards refuse every write. */
export type Meta = Api.MetaResponse & {
  /** A hosted board sets this when its Worker serves /api/wiki. */
  wiki?: boolean;
  /** Hosted recent pages and Wiki name lookup use /api/wiki/discovery. */
  wiki_discovery?: true;
  wiki_managed_files?: true;
  wiki_agent_email?: true;
  /** Optional capability flags advertised by a hosted board's /api/meta. */
  my_work?: boolean;
  milestones?: boolean;
  workflows?: boolean;
  work_conversations?: boolean;
  human_threads?: boolean;
  credential_requests?: boolean;
  app_automatic_updates?: boolean;
  app_private_removal?: boolean;
  screen_launch_scope?: true;
  /** Authenticated tenant workspace selector for the copyable support reference. */
  support_workspace_id?: string;
  /** The Settings sections this board serves for this viewer. Absent: not stated. */
  settings_sections?: readonly string[];
};

export interface Health {
  ok: boolean;
  pm_dir?: string;
  pm_present: boolean;
  projects: number;
  issues: number;
  daemon: string;
  embedded: boolean;
}

/** GET /api/memories — one project-memory card. */
export interface MemoryQuorumCheck {
  eligible: boolean;
  reason?: string | null;
}

export interface MemoryQuorum {
  /** Whether this current revision is available to agents. */
  eligible: boolean;
  reason?: string | null;
  /** Whether the candidate's policy permits native finalization. */
  accept?: MemoryQuorumCheck | null;
  /** Whether revalidation requirements permit native finalization. */
  verify?: MemoryQuorumCheck | null;
}

export interface MemoryFinalization {
  operation: string;
  cycle: number;
  digest: string;
  finalized_at: string;
  finalizer: string;
}

/** A lesson's freshness as retrieval reads it (CAD-395). */
export interface MemoryEvidence {
  /** verified | unverified | withheld (stale or unused-expired). */
  state: "verified" | "unverified" | "withheld" | string;
  /** "verified <date>", "unverified (last verified <date>)", "unverified" or "withheld". */
  label: string;
  /** Why a withheld lesson is not injected. */
  reason?: string | null;
  /** The verify finalization time — not the raw verified_at field. */
  last_verified?: string | null;
  window_days?: number | null;
}

/** Bounded policy projection; canonical audit history stays in project memory. */
export interface MemoryPolicyV2 {
  revision: number;
  nature: string;
  provenance: string;
  audience: string;
  roles: string[];
  author_vendor?: string | null;
  contributors_count: number;
  evidence_refs_count: number;
  requirements: string[];
  verification_condition?: {
    check_id: string;
    source_revision?: string | null;
    target_revision?: string | null;
  } | null;
  feedback: {
    used_reports: number;
    wrong_reports: number;
    reread_reports: number;
    last_used_at?: string | null;
  };
}

export interface MemoryCard {
  project: string;
  slug: string;
  type: string;
  status: string;
  confidence: string;
  scope: {
    project: boolean;
    components: string[];
    paths: string[];
    providers: string[];
    tags: string[];
  };
  source?: string | null;
  author?: string | null;
  created: string;
  verified_at?: string | null;
  /** Absent on older daemons; absence shows no evidence label. */
  evidence?: MemoryEvidence | null;
  supersedes?: string | null;
  /** Semantic revision digest used by native review/finalization. */
  revision_digest?: string | null;
  review_cycle?: number | null;
  active_operation?: string | null;
  /** Immutable receipts retained across review cycles. */
  review_count?: number | null;
  finalization_count?: number | null;
  /** V2 returns the latest eight decisions; full counts/history are retained. */
  finalized_operations?: MemoryFinalization[] | null;
  /** Absent on older daemons or for an existing legacy record. */
  policy?: MemoryPolicyV2 | null;
  /** Absent on older daemons; absence means verification is unavailable. */
  quorum?: MemoryQuorum | null;
  fact: string;
  path: string;
}

/** GET /api/memories/<project>/<slug> — card + raw body. */
export interface MemoryDetail extends MemoryCard {
  body: string;
}

/** CAD-561: the update another process has in flight (the marker). */
export interface PendingUpdate {
  phase: string;
  target: string;
  from?: string | null;
  by: string;
  since: number;
}

/** One in-flight turn an update waits on. */
export interface WaitingTurn {
  alias: string;
  message: string;
  state: string;
  age_secs: number;
}

/** `GET /api/update` — the Settings Update card's whole view. */
export interface UpdateStatus {
  current: { sha: string | null; version: string | null };
  check: UpdateCheck | null;
  /** Complete check when its summary cannot safely be represented to older tabs. */
  check_with_unavailable_summary?: UpdateCheck | null;
  checked_at: number | null;
  checking: boolean;
  update_available: boolean;
  changes_available?: boolean;
  change_count: number | null;
  changes: string[] | null;
  migration: boolean;
  blockers: string[];
  running: boolean;
  lines: string[];
  result: Record<string, unknown> | null;
  error: string | null;
  pending: PendingUpdate | null;
  waiting: WaitingTurn[];
}

/** `cadence update --check`'s report, as the board caches it. */
export interface UpdateCheck {
  current: string | null;
  current_version: string | null;
  target: string;
  target_version: string | null;
  up_to_date: boolean;
  changes_available?: boolean;
  changes: string[] | null;
  change_count: number | null;
  schema: { current: number | null; target: number | null; migration: boolean };
  lease: Record<string, unknown> | null;
  waiters: WaitingTurn[];
  blockers: string[];
}

/** `GET /api/update/banner` — non-null while an update is draining. */
export interface UpdateBanner {
  pending: PendingUpdate;
  waiting: WaitingTurn[];
  count: number;
}
