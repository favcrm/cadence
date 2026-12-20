import type { AppDisplayI18n, ListingDisplayLocale } from "./appLocale";
import type { ScreenNavigation } from "./screen/screenProtocol";

/** The catalogue release an install or an upgrade pins: id + exact
 * version + digest, always carried together (CAD-1471/CAD-1565). It
 * names a release; it is never a grant by itself. */
export interface CatalogueLocator { id: string; version: string; digest: string }

/** `listing:` v1 (CAD-1129) — the OS-store card text. */
export interface SetupStep { slot?: string; connection?: string; label: string; help?: string; recommended?: string }
export interface ListingData { stores?: string[]; personal?: boolean }
export interface Listing {
  tagline?: string; icon?: string; category?: string; tags?: string[];
  publisher?: { name: string; url?: string };
  about?: string; can?: string[];
  screenshots?: { file: string; caption?: string }[];
  setup?: SetupStep[]; access_notes?: Record<string, string>;
  changes?: { version: string; notes: string[]; keeps?: string }[];
  data?: ListingData;
  i18n?: Record<string, ListingDisplayLocale> | null;
}

export interface Installation {
  install_id: string; name: string; title: string; version: string;
  summary: string; digest: string; catalog_generation: string; storage_kind: "workspace" | "legacy";
  /** The install's recorded upstream — `kind` is path/git/builtin (CAD-1129). */
  source?: { kind?: string; url?: string; sha?: string; dir?: string; path?: string; id?: string };
  /** Catalogue release locator recorded after an exact metadata match. Null on a path or Git install. */
  catalogue?: CatalogueLocator | null;
  /** Explicit private-upload provenance; absent or null means unknown. */
  source_kind?: "private" | null;
  project_link: string | null; approved: boolean | null; executable: boolean;
  /** CAD-1129 soft remove: epoch seconds of the mark, and when Restore stops working. */
  removed?: number | null; restore_after?: number | null;
  approval: { state: string }; guide: string; files: string[];
  /** Declared slot contract from the live bundle manifest (CAD-585): typed capability slots. */
  capabilities: Record<string, SlotDeclaration> | null;
  /** Untyped legacy slots from `needs.connections`, kept working as before. */
  connection_slots: string[];
  /** CAD-1543: the live bundle declares host SMTP custody (a screen lists `smtp.bind`). */
  smtp_custody?: boolean;
  /** Declared screen navigation (`app-screens/v1|v2` single-screen package). */
  navigation?: ScreenNavigation | null;
  /** The hosted index's routing hint, not a receipt or an approval. */
  screen_launch_tag?: string | null;
  /** CAD-2710: the screen's declared app views, as far as enum option labels go. Absent on an older daemon. */
  views?: DeclaredView[] | null;
  /** Display translations merged from `listing.i18n` and top-level `i18n`. */
  i18n?: AppDisplayI18n | null;
  listing?: Listing | null;
  /** Tenant lifecycle; absent on older/local responses, which mean active. */
  state?: "active" | "disabled" | "removed";
  disabled_at?: number | null;
  removed_at?: number | null;
  /** Hosted lifecycle deadline, in Unix milliseconds. */
  restore_until?: number | null;
  /**
   * CAD-1171: `execution: "host"` runs the workflow's capability step
   * in-process for the operator's own click — no worker, no owner PM and
   * no separate approve round. `"agent"` (the default, and what an older
   * daemon that omits the field means) keeps the worker path.
   */
  workflows?: { name: string; source_digest?: string; label?: string | null; capability_slots?: string[]; distinct?: string[]; execution?: "agent" | "host"; inputs: { name: string; ask?: string | null; optional?: boolean; kind?: string | null; example?: string | null; default?: string | null; context_default?: boolean }[] }[];
}
export type DeclaredViewCardIcon = "mic" | "edit" | "upload" | "document" | "sparkle" | "calendar" | "list" | "view";
export type DeclaredViewCardActionRun = "open_view" | "open_editable" | "audio_start";
export type DeclaredViewCardActionStyle = "primary" | "secondary";

export interface DeclaredViewCardField {
  param: string;
  label: Record<string, string>;
}

export interface DeclaredViewCardAction {
  run: DeclaredViewCardActionRun;
  label: Record<string, string>;
  style?: DeclaredViewCardActionStyle;
  params?: Record<string, string>;
}

export interface DeclaredViewCard {
  icon?: DeclaredViewCardIcon;
  title?: Record<string, string>;
  subtitle?: Record<string, string>;
  fields?: DeclaredViewCardField[];
  actions?: DeclaredViewCardAction[];
}

/** One declared app view: an enum param's `labels` are value -> locale -> text (CAD-2710), plus optional `card` (CAD-3142). */
export interface DeclaredView {
  id: string;
  params?: Record<string, { labels?: Record<string, Record<string, string>> }>;
  card?: DeclaredViewCard;
}
/** A write acknowledgement, distinct from a later installation read. */
export type CommittedInstallation = Installation & { committed: true };

/** One declared `needs.capabilities` slot: the result the app needs. Reviewed providers own the matching tools. */
export interface SlotDeclaration {
  schema: number; capability: string; version: number;
  action: string; resource_kind: string; effect: string;
}
export interface AppContext {
  id: string; install_id: string; revision: number; digest: string; state: string;
  config: { schema: number; label: string; input_defaults: Record<string, string> };
}
export interface ActionMapping {
  capability: string; version: number; action: string; resource_kind: string;
  effect: string; semantics: string; scopes: string[];
  input_contract: string; output_contract: string;
}
export interface Connection {
  id: string; provider: string; account: string; kind: string;
  scopes: string[];
  descriptor: { action_mappings: ActionMapping[] } | null;
  status: { manifest_status: string; custody_available: boolean; adapter_registered: boolean };
}
/** One field a bound connection's re-derived receipt changed (CAD-1119). */
export interface BindingChange { field: string; from: unknown; to: unknown }
/**
 * The daemon's view of a configured binding against its connection now:
 * `current`; `migrates` silently on next use (provider bookkeeping only);
 * `needs_confirm` when the slot contract changed; `unavailable` with why.
 */
export interface BindingDrift {
  state: "current" | "migrates" | "needs_confirm" | "unavailable";
  changes?: BindingChange[];
  reason?: string;
}
export interface AppBinding {
  id: string; install_id: string; context_id: string | null; slot: string;
  revision: number; state: string; digest: string;
  config: { bundle_digest: string; connection_id?: string; provider: string; account?: string; mapping?: ActionMapping;
    connection_kind?: string; tool_slug?: string; declaration?: SlotDeclaration;
    publish?: { destination_id: string; destination_label: string; toolkit: string } };
  drift?: BindingDrift;
}

export interface PlatformToolRequest {
  id: string;
  install_id: string;
  slot: string;
  bundle_digest: string;
  tool_slug: string;
  state: "pending" | "approved" | "denied" | "stale";
  management_url: string;
}

/** Declared access changed by a checked bundle (CAD-1565): which
 * connection slots appear/disappear and which capability slot
 * declarations differ between the installed and checked manifests. */
export interface AccessDiff {
  connections: { added: string[]; removed: string[] };
  capabilities: Record<string, { before: SlotDeclaration | null; after: SlotDeclaration | null }>;
}

export interface CompatibilityCheck {
  kind: "core" | "contract";
  required: string | number[];
  host?: string;
  contract?: string;
  supported?: number[];
  stage?: string | null;
  ok: boolean;
}
export interface CompatibilityReceipt {
  schema: number;
  ok: boolean | null;
  compatible?: boolean | null;
  status?: string;
  declared: boolean;
  core?: string | null;
  contracts?: Record<string, number[]>;
  unmet?: string | null;
  host?: { core: string; contracts: Record<string, number[]> } | null;
  checks: CompatibilityCheck[];
}
export interface UpgradeProposal {
  install_id: string; name: string; version: string; digest: string;
  expected_digest: string; expected_generation: string;
  structural_diff: { added: string[]; changed: string[]; removed: string[] };
  /** The provenance the daemon authorized for this proposal — required
   *  to equal the locator the caller pinned when one was sent. */
  catalogue?: CatalogueLocator | null;
  access_diff?: AccessDiff;
  compatibility?: CompatibilityReceipt; notes?: string[];
  secret_warnings: unknown[];
}
export interface ArtifactReceipt { id: string; step_id: string; digest: string; media_type: string; size: number }
export interface TextArtifact { id: string; digest: string; media_type: string; size: number; text: string }
export interface WorkspaceRun {
  id: string; install_id: string; context_id: string | null; state: string;
  snapshot_digest: string; approved_digest: string | null;
  snapshot: {
    workflow: { title: string; source_digest?: string; execution?: "agent" | "host"; steps: { id: string; kind: string; assignee: string; dependencies: string[]; instruction: string }[]; publication_slot?: string | null }; inputs: Record<string, string>; owner_pm: string;
    context?: { id: string; revision: number; digest: string } | null;
    publication?: { slot: string; binding: { id: string; revision: number; digest: string } | null };
    capabilities?: Record<string, { id: string; revision: number; digest: string }>;
    quotes?: Record<string, CapabilityQuote["quote"]>;
    source?: { receipt_id: string; post: { id: string; caption: string } } | null;
    assignments: Record<string, { alias: string; role: string; provider: string }>;
    input_origins?: Record<string, "app_default" | "context_default" | "run_override">;
  };
  steps: { step_id: string; task_id: string; state: string; message_id: string | null }[];
  failure?: { kind: "refused" | "uncertain"; reason: string; step_id: string };
  /** Run epochs in seconds (CAD-1123). */
  created?: number; updated?: number;
  /** The recorded execution approval, when there is one (CAD-1123 R4). */
  approval?: { by: string; at: number };
  artifacts: ArtifactReceipt[];
  reviews: { step_id: string; artifact_digest: string; reviewer: string; decision: string; rationale: string; asset_receipt_id?: string; asset_digest?: string }[];
}
export interface ImageReceipt {
  id: string; run_id: string; slot: string; digest: string; binding_digest: string;
  asset: { media_type: string; digest: string; size: number } | null;
  result: { schema: number; kind: string; provider: string; model: string; aspect_ratio: string; job_id: string; charge: { currency: string; scale: number; amount: string }; price_version: string; quoted_micros: number; repeated: boolean; asset_sha256: string; asset_media_type: string; source_receipt_id: string | null; source_post_id: string | null };
}
export interface ImageAsset {
  receipt_id: string; media_type: string; digest: string; size: number; base64: string;
}
export interface SourcePost {
  id: string; caption: string; permalink: string; published_at: string | null;
  published_at_unix: number | null; media_kind: string; preview_url: string | null;
}
export interface SourceReceipt {
  id: string; run_id: string; slot: string; digest: string; binding_digest: string;
  result: {
    schema: 1; kind: "social.source.posts"; provider: "agenticos_external";
    source_tool: "read_instagram_posts" | "scrapecreators.instagram.user.posts"; handle: string;
    profile_verified: boolean; empty_reason: string | null;
    posts: SourcePost[]; more_available: boolean;
    charge?: { currency: string; scale: number; amount: string } | null;
  };
}
export interface CapabilityQuote {
  slot: string;
  model?: string;
  binding_digest: string;
  quote_digest: string;
  quote: { schema: 1; currency: "USD"; unit_price_micros: number; units: number; total_price_micros: number; price_revision: string };
}
/** CAD-1177: a retained standalone tool invocation receipt. The `result`
 *  payload shape is tool-owned (e.g. `social.source.posts` for the
 *  Instagram read); the envelope fields are host-stamped. */
export interface ToolReceipt {
  id: string; request_id: string; install_id: string; alias: string; slot: string;
  binding_digest: string; input_digest: string; digest: string;
  input: Record<string, unknown>;
  result: { kind?: string; handle?: string; posts?: SourcePost[]; profile_verified?: boolean;
    empty_reason?: string | null; charge?: { currency: string; scale: number; amount: string } | null;
    [key: string]: unknown };
  asset?: { media_type: string; digest: string; size: number } | null;
  /** Host-stamped creation epoch seconds; the frame reads it as fetched_at. */
  created_at?: number;
}
export interface AppEffect {
  effect_id: string; request: string; state: string; needs_you: boolean; digest: string;
  authorization_kind: "app_artifact";
  authority: {
    install_id: string; run_id: string; context: { id: string } | null;
    artifact_id: string; artifact_digest: string;
    binding: { id: string; revision: number; digest: string };
    [key: string]: unknown;
  };
  record: {
    title?: string; platform?: string; account?: string;
    input?: { text?: string; title?: string };
    preview?: string;
    outcome?: { kind?: string; verified?: boolean; result?: unknown; error?: string };
    [key: string]: unknown;
  };
}
export interface CreateRun {
  install_id: string; workflow: string; inputs: Record<string, string>;
  request_id: string;
  /** CAD-1171: required for an agent run; omitted for a host workflow, which has no owner PM. */
  owner_pm?: string;
  context_id?: string;
  source_receipt_id?: string; selected_post_id?: string;
}
/** CAD-1123 HP2: one operator gesture. Owner PM and worker roles come from the install team. */
export interface StartRun {
  install_id: string; workflow: string; inputs: Record<string, string>;
  request_id: string; expected_quotes: Record<string, CapabilityQuote["quote"]>; context_id?: string;
  source_receipt_id?: string; selected_post_id?: string;
}
/** The installation's default team (owner PM and one worker alias per workflow role). */
export interface InstallTeam { owner_pm: string; roles: Record<string, string>; revision: number }
export interface WorkspaceOutbox {
  item: {
    effect_id: string; project: null; title: string; published_at: string;
    scope: string; authorization_kind: "app_artifact";
    post?: string | null; preview?: string;
    authority_digest: string; input_digest: string;
    provenance: Record<string, unknown>;
    [key: string]: unknown;
  };
}
export type BindingCreate = { slot: string; connection_id: string; request_id: string; context_id?: string };
