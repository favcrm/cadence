export type HostedLocalHarness = "omp" | "pi" | "claude" | "codex" | "cursor" | "devin";

export interface HostedLocalAgentActivity {
  status: "idle" | "busy" | "blocked" | "offline";
  summary?: string | null;
  issue_id?: string | null;
  updated_at?: string | null;
}

export interface HostedLocalRunnerSpawnManifest {
  spawn_allowed: boolean;
  repos: string[];
  harnesses: HostedLocalHarness[];
  max_concurrent: number;
  active_lanes: number;
}

export interface HostedLocalDaemonAgent {
  agent_id: string;
  label: string;
  adapter: string;
  delivery: "push" | "turn" | "pull";
  client_agent_id: string;
  default_assignment_alias: boolean;
  registration_state: "current" | "expired" | "revoked";
  presence: "online" | "offline";
  activity: HostedLocalAgentActivity;
}

export interface HostedLocalDaemonRunner {
  runner_id: string;
  host_label: string | null;
  platform: string | null;
  owner_subject_id: string;
  presence: "online" | "offline";
  registration_state: "current" | "expired" | "revoked";
  spawn_manifest: HostedLocalRunnerSpawnManifest;
  agents: HostedLocalDaemonAgent[];
}

export interface HostedLocalDaemonsResponse {
  version: string;
  runners: HostedLocalDaemonRunner[];
}

export interface HostedLocalDispatchSpawnSpec {
  runner_id: string;
  provider: HostedLocalHarness;
  model?: string;
  effort?: "low" | "medium" | "high" | "xhigh" | "max";
  repo: string;
  profile_id?: string;
}

export interface HostedLocalDispatchResumeSpec {
  runner_id: string;
  prior_assignment_id?: string;
  lane_alias?: string;
  target_agent_id?: string;
  model?: string;
  effort?: "low" | "medium" | "high" | "xhigh" | "max";
}

export type HostedLocalDispatchRequest =
  | { idempotency_key: string; mode: "seat"; target_agent_id: string; note?: string }
  | { idempotency_key: string; mode: "spawn"; spawn: HostedLocalDispatchSpawnSpec; note?: string }
  | { idempotency_key: string; mode: "resume"; resume: HostedLocalDispatchResumeSpec; note?: string };

export interface HostedLocalCancelRequest {
  assignment_id: string;
  expected_generation: number;
  operation_id: string;
}

export interface HostedLocalRetryRequest {
  assignment_id: string;
  expected_generation: number;
  operation_id: string;
  note?: string;
  model?: string;
  effort?: "low" | "medium" | "high" | "xhigh" | "max";
}

export interface HostedLocalDispatchResponse {
  assignment: {
    assignment_id: string;
    issue_id: string;
    action?: "dispatch" | "start" | "resume";
    state: string;
    generation?: number;
    target_agent_id?: string;
    spawn?: HostedLocalDispatchSpawnSpec;
    resume?: HostedLocalDispatchResumeSpec;
  };
  replayed: boolean;
}

/** AOS-403 / AOS-750 / CAD-2094: workspace-owned agent incoming endpoints. */
export type AgentEndpointKind = "email" | "webhook";
export type AgentEndpointState = "disabled" | "enabled" | "paused";
export type AgentEndpointAuthMode = "bearer" | "hmac_sha256";
export type AgentEndpointTargetKind = "routine" | "inbox";

export interface AgentEndpoint {
  id: string;
  agent_uid: string;
  kind: AgentEndpointKind;
  slug: string;
  state: AgentEndpointState;
  verified: boolean;
  config_revision: number;
  deleted_at: number | null;
  sender_allowlist: string[];
  target_kind: AgentEndpointTargetKind;
  routine_id: string | null;
  binding_workflow: string;
  binding_digest: string;
  owner_subject_id: string;
  auth_mode: AgentEndpointAuthMode | null;
  secret_hint: string | null;
  secret_rotated_at: number | null;
  prev_secret_expires_at: number | null;
  rate_limit_rpm: number;
  webhook_url: string | null;
  hold_capacity: number;
  created_at: number;
  updated_at: number;
}

export interface EndpointDelivery {
  id: string;
  endpoint_id: string;
  event_id: string;
  mail_id: string | null;
  r2_key: string | null;
  sender: string;
  subject: string | null;
  spf: string | null;
  dkim: string | null;
  dmarc: string | null;
  auth_withheld: boolean;
  outcome: "pending" | "admitted" | "held" | "refused";
  refusal_code: string | null;
  routine_id: string | null;
  run_id: string | null;
  session_object_name: string | null;
  message_id: string | null;
  created_at: number;
  settled_at: number | null;
}

export interface EndpointsPayload {
  endpoints: AgentEndpoint[];
}

export interface EndpointDetailPayload {
  endpoint: AgentEndpoint;
  deliveries: EndpointDelivery[];
}

export interface EndpointDeliveriesPayload {
  deliveries: EndpointDelivery[];
}

export interface EndpointCreateResult {
  ok: boolean;
  endpoint: AgentEndpoint;
  secret?: string;
}

export interface EndpointRotateResult {
  ok: boolean;
  endpoint: AgentEndpoint;
  secret: string;
  previous_secret_expires_at: number | null;
}
