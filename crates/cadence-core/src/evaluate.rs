//! The one versioned JSON entry point every non-native host calls.
//!
//! Input `{v: 1, op, input}`; output `{ok: true, op, value}` (`op` echoes the request) or
//! `{ok: false, code, message}`. The rules live in typed Rust functions
//! ([`manifest_preflight`]); [`evaluate`] only decodes, dispatches and encodes.
//! Domain input only: not caller authentication, and not a host
//! compatibility decision (the native host stays authoritative for that).
//!
//! `app.requirements.evaluate` is the one compatibility answer a non-native
//! host may quote. It parses the exact manifest with the same rules as the
//! native `needs.requires` parser and evaluates them against a target profile
//! the *caller* supplies. There is no default profile: the native registry
//! ([`crate::app_compat::SUPPORTED_CONTRACTS`]) describes this binary, not a
//! Worker, a tenant or any other host, and is never substituted here. An
//! absent or malformed target refuses; a valid target that does not meet the
//! package reports `compatible: false` with the per-requirement checks.
//!
//! `app.screen.integrity` runs the one screen declaration/integrity validator
//! ([`crate::app_screen_decl`]) over a declaration and host-computed
//! size/sha256 *facts*, so a non-native host answers exactly what the native
//! install/mount guard answers without shipping asset bodies through the ABI.
//! The caller also supplies the app's `screens/<tag>/` package count, checked
//! against the same [`MAX_SCREENS`] the native bundle scan enforces before any
//! declaration work. The facts and the count are the caller's own report: the
//! op proves the declaration agrees with them, and the caller must hash the
//! exact bytes it installed. It grants no install, mount, execution or effect
//! authority.
//!
//! `app.screen.asset-integrity` runs that same check under the host-owned
//! operation admission: the declaration, assets and `screen_count` are
//! identical and every shared rule still applies, but each `operations` token
//! is checked as a bounded typed host token only. Which operations a host
//! serves, and whether each is a CALL or a host-confirmed SLOT, is that
//! host's closed vocabulary and permission classification — not the core's.
//! The value is the same `app` tag and carries no operation grant; the caller
//! must apply its own operation set and its own grants before publishing,
//! installing or re-validating a package. `app.screen.integrity` keeps
//! refusing an operation this core does not serve.
//!
//! `agent.form.check` runs the one agent-form validator
//! ([`crate::agent_form::check`]) the native `master ask-form` gate runs, so
//! a non-native host refuses exactly what the daemon refuses and builds the
//! same fallback text and digest. It is a shape check only: who may ask,
//! in which conversation and on which turn stays the host's own decision.
//!
//! `agent.form.compile` takes the agent's flat field list instead of an
//! envelope, builds the envelope ([`crate::agent_form::compile`]) and runs
//! the same check, so its value is the check's plus the `form`.

use crate::app_compat::{Compat, ContractStage, HostContracts, SemVer, parse_requires};
use crate::app_screen_decl::{
    MAX_SCREENS, ScreenAssetFact, validate_facts, validate_facts_asset_integrity,
};
use crate::frontmatter::split_front;
use crate::issue::{self, ReadinessInput, ReadinessValue, ValidateInput, ValidateValue};
use crate::works::{self, Decision, Draft, State, Violation};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_yaml::Value as Yaml;
use std::collections::BTreeMap;

pub const CONTRACT_VERSION: u32 = 1;
/// Native `MAX_FILE_BYTES` (and the published bundle grammar's `fileBytes`).
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
/// A manifest can escape to six bytes per input byte inside the envelope.
pub const MAX_INPUT_BYTES: usize = 6 * MAX_MANIFEST_BYTES + 4_096;

/// `target.contracts` — a profile names at most this many host contracts,
/// the same bound the manifest's `requires.contracts` carries.
const MAX_TARGET_CONTRACTS: usize = 16;
/// Majors one profile entry may declare — the manifest's own contract bound.
const MAX_TARGET_MAJORS: usize = 8;
/// A contract name is a bounded dotted tag, as in the manifest grammar.
const CONTRACT_NAME_CAP: usize = 32;
/// A contract major is a small positive integer, as in the manifest grammar.
const CONTRACT_MAJOR_MAX: u64 = 99;

/// Closed set of refusal codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    /// The envelope is malformed, oversize, unversioned or names no known op.
    InvalidCommand,
    /// The manifest is not a well-formed `app.md` with a valid `needs.requires`,
    /// or a screen package set is not well formed: its app-level screen count,
    /// its declaration grammar and bounds, or its declared↔supplied size/sha256
    /// facts disagree.
    InvalidManifest,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub code: Code,
    pub message: String,
}

fn refuse(code: Code, message: impl std::fmt::Display) -> Refusal {
    Refusal {
        code,
        message: message.to_string(),
    }
}

/// The request envelope.
#[derive(Deserialize, JsonSchema)]
pub struct Request {
    /// Contract version; only `1` exists.
    pub v: u32,
    #[serde(flatten)]
    pub operation: Operation,
}

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "op", content = "input")]
pub enum Operation {
    /// Split the frontmatter, then check `needs.requires`.
    #[serde(rename = "app.manifest.preflight")]
    AppManifestPreflight(ManifestPreflightInput),
    /// Evaluate `needs.requires` against an explicit target profile.
    #[serde(rename = "app.requirements.evaluate")]
    AppRequirementsEvaluate(RequirementsInput),
    /// Check one screen declaration against host-computed asset facts
    /// (CAD-2008).
    #[serde(rename = "app.screen.integrity")]
    AppScreenIntegrity(ScreenIntegrityInput),
    /// Check the same declaration, facts and `screen_count` with the host
    /// owning the `operations` vocabulary (CAD-2118/AOS-479). Shared
    /// structure and byte facts only; the caller still decides operation
    /// membership and CALL/SLOT grants.
    #[serde(rename = "app.screen.asset-integrity")]
    AppScreenAssetIntegrity(ScreenIntegrityInput),
    /// Check an issue id, project key, tags, status and priority.
    #[serde(rename = "issue.validate")]
    IssueValidate(ValidateInput),
    /// Whether an issue is ready or blocked, given its blockers' statuses.
    #[serde(rename = "issue.readiness")]
    IssueReadiness(ReadinessInput),
    /// Validate a Works draft's kind, title, tags and closed content payload.
    #[serde(rename = "works.draft.validate")]
    WorksDraftValidate(DraftInput),
    /// Whether a Works review may be recorded for a revision.
    #[serde(rename = "works.review.check")]
    WorksReviewCheck(ReviewInput),
    /// Whether a Works revision is approved material a host may export.
    #[serde(rename = "works.export.check")]
    WorksExportCheck(ExportInput),
    /// Classify one delivery and answer what it needs to merge (CAD-1946).
    ///
    /// The evidence is the caller's own reads: the project's `delivery:`
    /// section, its recorded approval, the diff rows and the trusted-base list
    /// texts. Nothing here reads a file or a program, and no input carries a
    /// class.
    #[serde(rename = "delivery.requirements.evaluate")]
    DeliveryRequirementsEvaluate(DeliveryRequirementsInput),
    /// Check one agent form (an A2UI `createSurface` envelope) against the
    /// pilot catalog the native daemon enforces (CAD-2331). A form the pilot
    /// refuses is a `valid: false` value, not an envelope refusal.
    #[serde(rename = "agent.form.check")]
    AgentFormCheck(FormCheckInput),
    /// Compile an agent's flat field list into the A2UI envelope and check it
    /// (CAD-2345). The same answer shape as `agent.form.check`, plus `form`.
    #[serde(rename = "agent.form.compile")]
    AgentFormCompile(FormCompileInput),
    /// Check one agent surface (`BASIC_CATALOG` or `CHAT_V2_CATALOG`) against
    /// the surface gate the native daemon enforces (CAD-2970).
    #[serde(rename = "agent.surface.check")]
    AgentSurfaceCheck(FormCheckInput),
    /// Compile a flat surface spec (`form`, `metrics`, `breakdown`, `table`,
    /// `compare`) into an A2UI envelope and check it (CAD-2970).
    #[serde(rename = "agent.surface.compile")]
    AgentSurfaceCompile(FormCompileInput),
}

/// Input of `agent.form.compile`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FormCompileInput {
    /// The agent's `FormSpec`: optional `id`, `title`, `intro` and `submit`,
    /// and 1-12 `fields`. Unknown keys are refused.
    pub spec: Value,
}

/// Success value of `agent.form.compile`. When `valid`, `form`, `fallback`
/// and `digest` are set; otherwise `message` names the refused spec or form
/// path and rule.
#[derive(Serialize, JsonSchema)]
pub struct FormCompileValue {
    pub valid: bool,
    /// The compiled `{"version":"1.0","createSurface":{...}}` envelope.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub form: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

fn form_compile(input: &FormCompileInput) -> FormCompileValue {
    match crate::agent_form::compile(&input.spec) {
        Ok(form) => FormCompileValue {
            valid: true,
            form: Some(form.envelope),
            fallback: Some(form.fallback),
            digest: Some(form.digest),
            message: None,
        },
        Err(error) => FormCompileValue {
            valid: false,
            form: None,
            fallback: None,
            digest: None,
            message: Some(error.to_string()),
        },
    }
}

/// Input of `agent.form.check`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FormCheckInput {
    /// The `{"version":"1.0","createSurface":{...}}` envelope.
    pub form: Value,
}

/// Success value of `agent.form.check`. When `valid`, `fallback` and
/// `digest` are set; otherwise `message` names the refused path and rule,
/// exactly as the native daemon words it.
#[derive(Serialize, JsonSchema)]
pub struct FormCheckValue {
    pub valid: bool,
    /// The text every surface that does not render the form shows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
    /// Lowercase sha256 hex of the envelope's compact JSON; a replay of the
    /// same form compares equal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

fn form_check(input: &FormCheckInput) -> FormCheckValue {
    match crate::agent_form::check(&input.form) {
        Ok(form) => FormCheckValue {
            valid: true,
            fallback: Some(form.fallback),
            digest: Some(form.digest),
            message: None,
        },
        Err(error) => FormCheckValue {
            valid: false,
            fallback: None,
            digest: None,
            message: Some(error.to_string()),
        },
    }
}

fn surface_compile(input: &FormCompileInput) -> FormCompileValue {
    match crate::agent_surface::compile(&input.spec) {
        Ok(form) => FormCompileValue {
            valid: true,
            form: Some(form.envelope),
            fallback: Some(form.fallback),
            digest: Some(form.digest),
            message: None,
        },
        Err(error) => FormCompileValue {
            valid: false,
            form: None,
            fallback: None,
            digest: None,
            message: Some(error.to_string()),
        },
    }
}

fn surface_check(input: &FormCheckInput) -> FormCheckValue {
    match crate::agent_surface::check(&input.form) {
        Ok(form) => FormCheckValue {
            valid: true,
            fallback: Some(form.fallback),
            digest: Some(form.digest),
            message: None,
        },
        Err(error) => FormCheckValue {
            valid: false,
            fallback: None,
            digest: None,
            message: Some(error.to_string()),
        },
    }
}

/// Input of `delivery.requirements.evaluate`.
///
/// Every field is evidence the caller retrieved itself: the project's
/// `delivery:` section, its recorded approval, the diff rows and the
/// trusted-base list texts. No field carries a class, and nothing here reads a
/// file, a program or a network answer.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryRequirementsInput {
    /// The exact `delivery:` section text, or absent when the project has none.
    pub policy: Option<String>,
    /// CAD-2715: a stored `delivery:` section as a hosted owner saved it —
    /// its YAML value or the section with its `delivery:` key — which the
    /// core wraps with `delivery::section_front`, the wrapper the CLI uses,
    /// so a host keeps no wrapper of its own. Refused together with `policy`.
    pub policy_section: Option<String>,
    /// The project's recorded work approval, when one exists.
    pub approval: Option<DeliveryApprovalInput>,
    /// `git diff --raw -z --no-renames <merge-base> <head>` rows.
    pub changes: Vec<crate::delivery_requirements::Change>,
    /// `git diff --numstat` total changed lines.
    pub lines: u64,
    /// The trusted base's `docs/roles/risk-paths.toml` text.
    pub risk_paths: Option<String>,
    /// The trusted base's `docs/roles/one-review-paths.toml` text.
    pub one_review_paths: Option<String>,
    /// CAD-2386: the caller proved both list files are absent at the anchor
    /// (a definite "not found", never a failed read), so the product default
    /// applies. Absent or `false` keeps today's reading: a missing text is
    /// unreadable and fails closed. `true` with either text present refuses.
    #[serde(default)]
    pub lists_absent: bool,
    /// CAD-2417: the host vouches that `policy` (or `policy_section`) is
    /// owner-approved as sent (on hosted Cadence only a live owner can save a
    /// project's delivery policy).
    /// A policy that parses is then resolved as approved at its own digest,
    /// exactly as an `approval` of it would be; an absent or malformed text
    /// changes nothing. Absent or `false` keeps today's answers; `true` with an
    /// `approval` refuses as contradictory. Set it only for an owner-written
    /// host record, never for text read from a repository or a PR head.
    #[serde(default)]
    pub policy_owner_approved: bool,
    /// Trusted hosted adapter's CI-only evidence. Never accept this from an
    /// agent, CLI argument, PR or other untrusted caller.
    pub hosted_ci_only: Option<HostedCiOnlyInput>,
}

/// Host attestation accompanying the existing policy, diff and list facts.
/// Presence asserts a selected project repository, an open non-draft exact
/// head against the actual protected default branch at its live anchor, and a
/// complete merge-base-to-head diff with real modes and valid line counts.
/// The list texts were read at that anchor. This is not authorization to write.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HostedCiOnlyInput {
    pub selected_repo: String,
    /// True only when both role lists are definitively absent, not unreadable.
    pub both_role_lists_absent: bool,
}

/// The delivery half of a project work approval: the digest it recorded and
/// the policy it approved.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryApprovalInput {
    pub digest: String,
    pub policy: Option<crate::delivery::DeliveryPolicy>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ManifestPreflightInput {
    /// The exact `app.md` text.
    pub manifest: String,
}

/// Input of `app.requirements.evaluate`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RequirementsInput {
    /// The exact `app.md` text.
    pub manifest: String,
    /// The host being asked. Required: there is no native, hosted or other
    /// default profile, and a missing one is refused, never assumed.
    pub target: TargetProfile,
}

/// Input of `app.screen.integrity` and `app.screen.asset-integrity`.
///
/// The declaration is the exact `screens.json` text of one `screens/<tag>/`
/// package, and `assets` carries host-computed *facts* for the bytes that host
/// installed — never bodies. `screen_count` is the app-level package count the
/// same host verified, bounded by the one [`MAX_SCREENS`] the native bundle
/// scan enforces. The whole envelope is bounded by [`MAX_INPUT_BYTES`] before
/// any JSON work, and the declaration by the screen contract's own 32 KiB and
/// 32-asset limits, so no multi-megabyte asset can be encoded through the ABI.
///
/// Both operations take exactly this shape and run the same checks. They
/// differ only in who owns the declaration's `operations` vocabulary:
/// `app.screen.integrity` resolves each name against the native set and
/// requires its `records.call`/`records.slot` grant, while
/// `app.screen.asset-integrity` checks the token bound only and leaves
/// membership and CALL/SLOT classification to the caller.
///
/// **Authority**: the facts and the count are the caller's report. A caller
/// must compute `size`/`sha256` over the exact installed bytes and count the
/// `screens/<tag>/` packages it actually installed; the op proves the
/// declaration agrees with what it was told, and nothing here installs,
/// mounts, executes or grants effect — or operation — authority.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScreenIntegrityInput {
    /// The exact screen declaration (`screens.json`) text.
    pub manifest: String,
    /// Flat asset name → the facts the host computed for that installed body.
    pub assets: BTreeMap<String, ScreenAssetFact>,
    /// How many `screens/<tag>/` packages the app declares, 1 to
    /// [`MAX_SCREENS`]. Fixed-width so the same JSON is accepted or refused
    /// identically on every target: a `usize` field would overflow on a 32-bit
    /// host and turn one refusal into another. Checked before any declaration
    /// work, so the hosted answer refuses an over-count app exactly as the
    /// native bundle scan does.
    pub screen_count: u64,
}

/// A host's own capability profile, supplied by the caller. This crate never
/// substitutes the native registry ([`crate::app_compat::SUPPORTED_CONTRACTS`])
/// for it: native deliberately provides a different contract set (for example
/// it does not serve `app-storage`), so copying it would answer for the wrong
/// host. Contract names are host-owned data here, not entries in this build's
/// registry — a target that really serves a contract may name it.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetProfile {
    /// The running *host's* version: an exact semantic version. This is the
    /// platform the package would run on, never the rules-core/wasm release
    /// that computes the answer — those are different versions, and a caller
    /// that cannot prove the host's own version must refuse rather than send
    /// the rules version.
    pub core: String,
    /// Every host contract the target provides. An explicit empty map is a
    /// host that provides none; omitting the field is an absent profile and
    /// refuses.
    pub contracts: BTreeMap<String, TargetContract>,
}

/// One contract a target provides, with the stage it is actually at.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetContract {
    /// The contract majors this target serves, 1 to 8 values in 1..=99.
    pub majors: Vec<u64>,
    /// What the target actually does with the contract — never more.
    pub stage: TargetStage,
}

/// The stage a target declares for a contract. Closed set: an unknown stage
/// is a profile this core cannot evaluate and refuses.
#[derive(Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TargetStage {
    /// A strict validator exists; nothing executes the declaration.
    Validator,
    /// A consumer renders or runs the descriptor in a sandbox.
    Sandboxed,
}

impl From<TargetStage> for ContractStage {
    fn from(stage: TargetStage) -> Self {
        match stage {
            TargetStage::Validator => ContractStage::Validator,
            TargetStage::Sandboxed => ContractStage::Sandboxed,
        }
    }
}

/// Success value of `app.requirements.evaluate`: the native compatibility
/// receipt, typed. It is the value [`Compat::report`] produced for the
/// supplied target, so native and non-native hosts quote one receipt shape.
///
/// This type is the *published shape* of the receipt (the op emits the
/// receipt itself); `receipt_matches_the_published_shape` pins it.
///
/// **Authority**: the profile is caller data, not authenticated by this
/// function. `compatible: true` means "every declared requirement is met by
/// the exact profile supplied", never "this tenant is authorized to install".
/// A consumer that admits must first establish that the profile it sends is
/// its own current, authentic host profile, and must bind the answer to the
/// exact manifest bytes and profile it supplied.
///
/// `ok` here is the receipt's compatibility verdict (as in the native
/// receipt), not the envelope's `ok`, which only says the op ran.
#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RequirementsValue {
    /// Receipt schema; `1` is the only version.
    #[schemars(extend("const" = 1))]
    pub schema: u32,
    /// Compatibility verdict, always equal to `compatible`.
    pub ok: bool,
    /// Whether every declared requirement is met by the target.
    pub compatible: bool,
    /// The first unmet requirement in the native wording; `null` when
    /// compatible. The full set is in `checks`.
    pub unmet: Option<String>,
    /// Whether the manifest declared any `needs.requires` at all.
    pub declared: bool,
    /// The declared `requires.core` range text; `null` when absent.
    pub core: Option<String>,
    /// The declared contract requirements, name → sorted majors.
    pub contracts: BTreeMap<String, Vec<u64>>,
    /// The target that was evaluated.
    pub host: RequirementsHost,
    /// One entry per checked requirement, in declaration order (core first,
    /// then contracts by name).
    pub checks: Vec<RequirementCheck>,
}

/// The version and contracts of the target that produced a receipt.
#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RequirementsHost {
    /// The target's version, as it participated in precedence.
    pub core: String,
    /// The target's declared contracts, name → sorted majors.
    pub contracts: BTreeMap<String, Vec<u64>>,
}

/// One requirement and whether the target met it.
#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RequirementCheck {
    /// The manifest's `requires.core` range against the target's version.
    Core {
        /// The declared range text.
        required: Option<String>,
        /// The target's version.
        host: String,
        /// Whether the target's version falls inside the range.
        ok: bool,
    },
    /// One declared contract major list against the target's profile.
    Contract {
        /// The contract the manifest requires.
        contract: String,
        /// The majors the manifest requires.
        required: Vec<u64>,
        /// The majors the target declares for `contract`; empty when the
        /// target does not provide it.
        supported: Vec<u64>,
        /// The target's stage for `contract`; `null` when it does not
        /// provide it.
        stage: Option<TargetStage>,
        /// Whether every required major is supported.
        ok: bool,
    },
}

/// Success value of `app.screen.integrity` and
/// `app.screen.asset-integrity`: the declared app tag of the one declaration
/// that passed.
///
/// `ok: true` on the envelope only says the check ran; this value says the
/// declaration and the supplied facts agreed under the shared screen
/// contract. It is integrity evidence, not install, mount, execution or
/// effect authority, and it covers the facts the caller supplied — the caller
/// must have hashed the exact bytes it installed. Under
/// `app.screen.asset-integrity` it likewise says nothing about operation
/// membership or CALL/SLOT permission: the caller checks those itself.
#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScreenIntegrityValue {
    /// The declared app tag (`valid_tag` grammar).
    pub app: String,
}

/// Success value of `delivery.requirements.evaluate`: the requirements the
/// evaluator produced, beside the policy they were computed under. The value is
/// emitted as produced; this type publishes its shape.
#[derive(Serialize, JsonSchema)]
pub struct DeliveryRequirementsValue {
    pub policy: crate::delivery::DeliveryPolicy,
    /// `default`, `file` or `approved`.
    pub policy_source: String,
    pub policy_digest: String,
    /// `delivery_unapproved:`/`delivery_error:` when the file's section is not
    /// the one in force.
    pub policy_note: Option<String>,
    pub requirements: crate::delivery_requirements::Requirements,
    /// Present and true only for the trusted hosted CI-only lane.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ci_only: Option<bool>,
}

/// Success value of `app.manifest.preflight`.
#[derive(Serialize, JsonSchema)]
pub struct ManifestPreflightValue {}

/// One optional draft field. Absent and JSON `null` are different to the
/// native create: an absent `content` refuses as missing while an explicit
/// `null` refuses as "not an object". `Option<Value>` collapses both into
/// `None`, so presence is tracked explicitly and no dependency is added.
#[derive(Clone, Debug, Default)]
pub enum Field {
    #[default]
    Absent,
    Present(Value),
}

impl<'de> Deserialize<'de> for Field {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Value::deserialize(deserializer).map(Field::Present)
    }
}

/// Input of `works.draft.validate`: the fields a Works create parses. They
/// stay untyped so a wrong type reaches the same refusal a native caller gets
/// instead of failing envelope decoding.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DraftInput {
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub kind: Field,
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub title: Field,
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub content: Field,
    /// Optional; an absent or null value means no tags.
    #[serde(default)]
    #[schemars(with = "Option<Value>")]
    pub tags: Field,
}

impl DraftInput {
    /// The create parameters the shared grammar parses, with absent fields
    /// still absent and an explicit `null` still present.
    fn params(&self) -> Value {
        let mut params = serde_json::Map::new();
        for (key, field) in [
            ("kind", &self.kind),
            ("title", &self.title),
            ("content", &self.content),
            ("tags", &self.tags),
        ] {
            if let Field::Present(value) = field {
                params.insert(key.to_string(), value.clone());
            }
        }
        Value::Object(params)
    }
}

/// One refused Works domain step, in the native wire shape.
#[derive(Serialize, JsonSchema)]
pub struct WorksRefusal {
    /// `rejected` or `conflict`.
    pub kind: String,
    /// `invalid` | `conflict` | `forbidden` | `not_found` | `needs_review`.
    pub code: String,
    pub message: String,
}

impl From<Violation> for WorksRefusal {
    fn from(violation: Violation) -> Self {
        Self {
            kind: violation.kind.into(),
            code: violation.code.into(),
            message: violation.message,
        }
    }
}

/// Success value of `works.draft.validate`. The two material fields are the
/// exact bytes a host hashes: a revision's `contentDigest` is `sha256:` plus
/// the hex SHA-256 of the UTF-8 `content_material` bytes, and
/// `payload_material` also covers tags.
#[derive(Serialize, JsonSchema)]
pub struct DraftValue {
    pub valid: bool,
    /// The normalized kind, present only when the draft is valid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The trimmed title, present only when the draft is valid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Tags after trimming and de-duplication, present only when valid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_material: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload_material: Option<String>,
    pub refusals: Vec<WorksRefusal>,
}

/// The stored state a Works operation must judge; the host proves it.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReviewInput {
    /// The item's current revision.
    pub current: i64,
    /// The revision under review.
    pub revision: i64,
    /// `none` | `pending` | `approved` | `changes_requested`.
    pub review_status: String,
    /// The revision a pending review was requested for.
    pub pending: Option<i64>,
    /// Whether the record is trashed. Trash state does not clear a pending
    /// review, so a review of a trashed record must refuse as missing — the
    /// host proves this value, it is not a caller claim.
    pub trashed: bool,
    /// The stored author of the revision.
    pub author: String,
    /// The verified human presenting the decision.
    pub reviewer: String,
    /// `approve` or `changes`.
    pub decision: String,
    pub note: Option<String>,
}

/// Success value of `works.review.check`: the state the host must write.
#[derive(Serialize, JsonSchema)]
pub struct ReviewValue {
    pub allowed: bool,
    /// `approved` or `changes_requested`; absent when refused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_status: Option<String>,
    /// The revision an approval records; absent when refused, or for
    /// `changes`, which leaves the stored reviewed revision unchanged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewed_revision: Option<i64>,
    pub refusals: Vec<WorksRefusal>,
}

/// Input of `works.export.check`: the stored state plus the requested format.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportInput {
    pub current: i64,
    pub revision: i64,
    pub review_status: String,
    /// The revision the last approval covered; `0` before any approval.
    pub reviewed: i64,
    pub trashed: bool,
    /// The host's export format, required, non-blank and bounded.
    pub format: String,
}

/// Success value of `works.export.check`.
#[derive(Serialize, JsonSchema)]
pub struct ExportValue {
    pub allowed: bool,
    /// `draft` | `edited` | `reviewed`.
    pub review_state: String,
    /// `ready` | `blocked`.
    pub export_state: String,
    /// The card's export explanation for this state.
    pub reason: String,
    pub refusals: Vec<WorksRefusal>,
}

pub fn draft_validate(input: &DraftInput) -> DraftValue {
    match Draft::parse(&input.params()) {
        Ok(draft) => DraftValue {
            valid: true,
            content_material: Some(draft.content_material()),
            payload_material: Some(draft.payload_material()),
            kind: Some(draft.kind),
            title: Some(draft.title),
            tags: Some(draft.tags),
            refusals: Vec::new(),
        },
        Err(violation) => DraftValue {
            valid: false,
            kind: None,
            title: None,
            tags: None,
            content_material: None,
            payload_material: None,
            refusals: vec![violation.into()],
        },
    }
}

pub fn review_check(input: &ReviewInput) -> ReviewValue {
    // The review gate reads current, review_status, pending and trash state;
    // `reviewed` is not part of it.
    let state = State {
        current: input.current,
        reviewed: 0,
        review_status: &input.review_status,
        pending: input.pending,
        trashed: input.trashed,
    };
    let admitted = works::review_decision(&input.decision, input.note.as_deref())
        .and_then(|decision| works::review(&state, input.revision).map(|()| decision))
        .and_then(|decision| works::reviewer(&input.author, &input.reviewer).map(|()| decision));
    match admitted {
        Ok(Decision::Approve) => ReviewValue {
            allowed: true,
            review_status: Some(Decision::Approve.status().into()),
            reviewed_revision: Some(input.revision),
            refusals: Vec::new(),
        },
        Ok(Decision::Changes) => ReviewValue {
            allowed: true,
            review_status: Some(Decision::Changes.status().into()),
            reviewed_revision: None,
            refusals: Vec::new(),
        },
        Err(violation) => ReviewValue {
            allowed: false,
            review_status: None,
            reviewed_revision: None,
            refusals: vec![violation.into()],
        },
    }
}

pub fn export_check(input: &ExportInput) -> ExportValue {
    let state = State {
        current: input.current,
        reviewed: input.reviewed,
        review_status: &input.review_status,
        pending: None,
        trashed: input.trashed,
    };
    let admitted =
        works::check_format(&input.format).and_then(|()| works::export(&state, input.revision));
    ExportValue {
        allowed: admitted.is_ok(),
        review_state: works::review_state(&state).into(),
        export_state: if works::export_state(&state) {
            "ready".into()
        } else {
            "blocked".into()
        },
        reason: works::export_reason(&state).into(),
        refusals: admitted.err().map(|v| vec![v.into()]).unwrap_or_default(),
    }
}

/// The success value of whichever operation ran, keyed by the echoed `op`.
#[derive(Serialize, JsonSchema)]
#[serde(tag = "op", content = "value")]
pub enum OpValue {
    #[serde(rename = "app.manifest.preflight")]
    Preflight(ManifestPreflightValue),
    /// The native receipt [`Compat::report`] produced; its published shape is
    /// [`RequirementsValue`], and the value is emitted as produced rather than
    /// re-decoded, so a shape drift is a test failure, never a runtime trap.
    #[serde(rename = "app.requirements.evaluate")]
    #[schemars(with = "RequirementsValue")]
    Requirements(Value),
    /// The declared app tag of a screen declaration whose assets matched the
    /// supplied facts (CAD-2008).
    #[serde(rename = "app.screen.integrity")]
    ScreenIntegrity(ScreenIntegrityValue),
    /// The same app tag under the host-owned operation admission
    /// (CAD-2118/AOS-479); no operation membership is implied.
    #[serde(rename = "app.screen.asset-integrity")]
    ScreenAssetIntegrity(ScreenIntegrityValue),
    #[serde(rename = "issue.validate")]
    Validate(ValidateValue),
    #[serde(rename = "issue.readiness")]
    Readiness(ReadinessValue),
    #[serde(rename = "works.draft.validate")]
    Draft(DraftValue),
    #[serde(rename = "works.review.check")]
    Review(ReviewValue),
    #[serde(rename = "works.export.check")]
    Export(ExportValue),
    /// The delivery-requirements document: the class, the reviews it needs and
    /// the policy it was decided under (CAD-1946).
    #[serde(rename = "delivery.requirements.evaluate")]
    #[schemars(with = "DeliveryRequirementsValue")]
    DeliveryRequirements(Value),
    #[serde(rename = "agent.form.check")]
    FormCheck(FormCheckValue),
    #[serde(rename = "agent.form.compile")]
    FormCompile(FormCompileValue),
    #[serde(rename = "agent.surface.check")]
    SurfaceCheck(FormCheckValue),
    #[serde(rename = "agent.surface.compile")]
    SurfaceCompile(FormCompileValue),
}

/// Success response.
#[derive(Serialize, JsonSchema)]
pub struct Success {
    #[schemars(extend("const" = true))]
    pub ok: bool,
    #[serde(flatten)]
    pub result: OpValue,
}

/// Refusal response.
#[derive(Serialize, JsonSchema)]
pub struct Refused {
    #[schemars(extend("const" = false))]
    pub ok: bool,
    pub code: Code,
    /// Human-readable refusal reason.
    pub message: String,
}

/// Structural preflight only: admit a well-formed `needs.requires` block and
/// refuse a malformed one. Host compatibility is never inferred here.
pub fn manifest_preflight(manifest: &str) -> Result<(), Refusal> {
    manifest_compat(manifest).map(|_| ())
}

/// Parse the exact manifest into the same [`Compat`] the native installer
/// uses: bounded bytes, one frontmatter split, the native `parse_requires`.
/// A manifest that declares nothing is the legacy shape (`Compat::default`).
fn manifest_compat(manifest: &str) -> Result<Compat, Refusal> {
    if manifest.len() > MAX_MANIFEST_BYTES {
        return Err(refuse(
            Code::InvalidCommand,
            "manifest exceeds its byte limit",
        ));
    }
    let (yaml, _) = split_front(manifest).map_err(|error| refuse(Code::InvalidManifest, error))?;
    // `serde_yaml::Value` is also the native representation: duplicate
    // mapping keys refuse, and scalar typing survives.
    let Yaml::Mapping(frontmatter) =
        serde_yaml::from_str::<Yaml>(yaml).map_err(|error| refuse(Code::InvalidManifest, error))?
    else {
        return Err(refuse(
            Code::InvalidManifest,
            "frontmatter must be a mapping",
        ));
    };
    let needs = match frontmatter.get("needs") {
        // No declaration is a legacy package, exactly as natively parsed.
        None => None,
        // An explicit non-mapping `needs` (including null) is malformed.
        Some(Yaml::Mapping(needs)) => Some(needs),
        Some(_) => return Err(refuse(Code::InvalidManifest, "needs must be a mapping")),
    };
    parse_requires(needs).map_err(|error| refuse(Code::InvalidManifest, error))
}

/// A target profile after validation: an owned, canonical form that
/// [`HostContracts`] can borrow.
struct CheckedTarget {
    core: SemVer,
    /// Name → sorted majors → stage, ordered by name.
    contracts: Vec<(String, Vec<u64>, ContractStage)>,
}

/// Validate a caller-supplied profile strictly and fail closed. This is the
/// only place a compatibility answer's host side enters, so a missing,
/// unknown or inconsistent profile refuses instead of degrading to a default.
fn check_target(target: &TargetProfile) -> Result<CheckedTarget, Refusal> {
    // `SemVer::parse` trims; a profile must carry the version exactly, so
    // `" 0.3.0"` is malformed rather than silently accepted.
    if target.core.is_empty() || target.core.trim() != target.core {
        return Err(refuse(
            Code::InvalidCommand,
            "target.core is one exact semantic version, without surrounding whitespace",
        ));
    }
    let core = SemVer::parse(&target.core)
        .map_err(|error| refuse(Code::InvalidCommand, format!("target.core: {error}")))?;
    if target.contracts.len() > MAX_TARGET_CONTRACTS {
        return Err(refuse(
            Code::InvalidCommand,
            format!("target.contracts — at most {MAX_TARGET_CONTRACTS} contracts"),
        ));
    }
    let mut contracts = Vec::with_capacity(target.contracts.len());
    // `BTreeMap` iteration is name-ordered, so the receipt is deterministic.
    for (name, entry) in &target.contracts {
        if !valid_contract_name(name) {
            return Err(refuse(
                Code::InvalidCommand,
                format!(
                    "target.contracts — '{name}' is not a contract name \
                     ([a-z0-9-], ≤{CONTRACT_NAME_CAP})"
                ),
            ));
        }
        if entry.majors.is_empty() || entry.majors.len() > MAX_TARGET_MAJORS {
            return Err(refuse(
                Code::InvalidCommand,
                format!("target.contracts.{name}.majors — 1 to {MAX_TARGET_MAJORS} majors"),
            ));
        }
        let mut majors = Vec::with_capacity(entry.majors.len());
        for &major in &entry.majors {
            if major == 0 || major > CONTRACT_MAJOR_MAX {
                return Err(refuse(
                    Code::InvalidCommand,
                    format!(
                        "target.contracts.{name}.majors — {major} is not a contract \
                         major (1..{CONTRACT_MAJOR_MAX})"
                    ),
                ));
            }
            if majors.contains(&major) {
                return Err(refuse(
                    Code::InvalidCommand,
                    format!("target.contracts.{name}.majors repeats {major}"),
                ));
            }
            majors.push(major);
        }
        majors.sort_unstable();
        contracts.push((name.clone(), majors, entry.stage.into()));
    }
    Ok(CheckedTarget { core, contracts })
}

/// The contract-name grammar of the manifest's `requires.contracts`: lowercase
/// ASCII letters, digits and `-`, no leading or trailing `-`, bounded. Kept in
/// lockstep with `app_compat`'s parser by
/// `target_names_match_the_manifest_contract_grammar`.
fn valid_contract_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= CONTRACT_NAME_CAP
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// One delivery classification from the evidence the caller gathered.
///
/// The policy, its approval, the diff rows and the trusted lists decide; a
/// malformed anything is a refusal, never a weaker requirement. The answer
/// names the resolved policy beside the requirements so a reader can see which
/// policy produced the class.
fn delivery_requirements_value(input: &DeliveryRequirementsInput) -> Result<Value, Refusal> {
    use crate::delivery::{Approved, effective, parse, section_front};

    let text = match (&input.policy, &input.policy_section) {
        (Some(_), Some(_)) => {
            return Err(refuse(
                Code::InvalidCommand,
                "policy contradicts a supplied policy_section".to_string(),
            ));
        }
        (Some(text), None) => Some(text.clone()),
        (None, Some(section)) => Some(section_front(section)),
        (None, None) => None,
    };
    let file = match text.as_deref() {
        None => Ok(None),
        Some(text) => parse(text).map_err(|error| error.to_string()),
    };
    if input.policy_owner_approved && input.approval.is_some() {
        return Err(refuse(
            Code::InvalidCommand,
            "policy_owner_approved contradicts a supplied approval".to_string(),
        ));
    }
    let approved = if input.policy_owner_approved {
        // CAD-2417: the policy text itself is the owner's approval.
        match &file {
            Ok(Some(policy)) => Some(Approved {
                digest: crate::delivery::digest(policy),
                policy: Some(policy.clone()),
            }),
            _ => None,
        }
    } else {
        input.approval.as_ref().map(|approval| Approved {
            digest: approval.digest.clone(),
            policy: approval.policy.clone(),
        })
    };
    let resolved = effective("project", file, approved.as_ref());
    if input.lists_absent && (input.risk_paths.is_some() || input.one_review_paths.is_some()) {
        return Err(refuse(
            Code::InvalidCommand,
            "lists_absent contradicts a supplied list text".to_string(),
        ));
    }
    let lists = crate::delivery_requirements::TrustedLists {
        risk_paths: input.risk_paths.as_deref(),
        one_review: input.one_review_paths.as_deref(),
    };
    let eligible = input
        .hosted_ci_only
        .as_ref()
        .filter(|_| input.policy_owner_approved)
        .and_then(|proof| {
            crate::delivery_requirements::hosted_ci_only(
                &resolved,
                &input.changes,
                input.lines,
                &lists,
                &proof.selected_repo,
                proof.both_role_lists_absent,
            )
        });
    let ci_only = eligible.is_some().then_some(true);
    let requirements = eligible.unwrap_or_else(|| {
        if input.lists_absent {
            crate::delivery_requirements::classify_without_lists(
                &resolved,
                &input.changes,
                input.lines,
            )
        } else {
            crate::delivery_requirements::classify(&resolved, &input.changes, input.lines, &lists)
        }
    });
    serde_json::to_value(DeliveryRequirementsValue {
        policy: resolved.policy,
        policy_source: resolved.source.to_string(),
        policy_digest: resolved.digest,
        policy_note: resolved.note,
        requirements,
        ci_only,
    })
    .map_err(|error| refuse(Code::InvalidCommand, error.to_string()))
}

/// The shared half of both screen operations: the app-level package count
/// bound first, then the one screen validator the operation selects. The two
/// operations differ only in that selector — the strict fact admission or the
/// host-owned asset-integrity admission — and in the checked value each
/// yields.
fn screen_integrity_check<T>(
    input: &ScreenIntegrityInput,
    validate: fn(&str, &BTreeMap<String, ScreenAssetFact>) -> crate::error::Result<T>,
) -> Result<T, Refusal> {
    // The app-level package count is checked first, against the same
    // bound the native bundle scan applies, so an over-count app
    // refuses before any declaration work on either host. The shared
    // bound widens to the input's fixed width and the input is never
    // narrowed, so the answer is identical on 32- and 64-bit hosts.
    if !(1..=MAX_SCREENS as u64).contains(&input.screen_count) {
        return Err(refuse(
            Code::InvalidManifest,
            format!(
                "screen_count {} — an app declares 1 to {MAX_SCREENS} screen packages",
                input.screen_count
            ),
        ));
    }
    // The one shared screen validator: the declaration's grammar and
    // bounds, then the declared↔supplied size/sha256 comparison. A
    // refusal is a package-bytes refusal, not a command-shape one.
    validate(&input.manifest, &input.assets).map_err(|error| refuse(Code::InvalidManifest, error))
}

fn dispatch(input: &[u8]) -> Result<OpValue, Refusal> {
    if input.len() > MAX_INPUT_BYTES {
        return Err(refuse(
            Code::InvalidCommand,
            "command exceeds its byte limit",
        ));
    }
    // Duplicate envelope fields refuse here; `serde_json::Value` would
    // silently collapse them.
    serde_json::from_slice::<Yaml>(input)
        .map_err(|_| refuse(Code::InvalidCommand, "command must be unambiguous JSON"))?;
    let value: Value = serde_json::from_slice(input)
        .map_err(|_| refuse(Code::InvalidCommand, "command must be valid JSON"))?;
    let Some(object) = value.as_object() else {
        return Err(refuse(Code::InvalidCommand, "command must be an object"));
    };
    if object
        .keys()
        .any(|key| !matches!(key.as_str(), "v" | "op" | "input"))
    {
        return Err(refuse(Code::InvalidCommand, "unknown command field"));
    }
    if object.get("v").and_then(Value::as_u64) != Some(CONTRACT_VERSION.into()) {
        return Err(refuse(Code::InvalidCommand, "unsupported contract version"));
    }
    let request: Request = serde_json::from_value(value)
        .map_err(|error| refuse(Code::InvalidCommand, error.to_string()))?;
    match request.operation {
        Operation::AppManifestPreflight(input) => {
            manifest_preflight(&input.manifest)?;
            Ok(OpValue::Preflight(ManifestPreflightValue {}))
        }
        Operation::AppRequirementsEvaluate(input) => {
            // After the envelope decodes, the manifest is parsed before the
            // profile's semantic checks: a malformed package with a decodable
            // profile stays `invalid_manifest`.
            let compat = manifest_compat(&input.manifest)?;
            let target = check_target(&input.target)?;
            let supported: Vec<(&str, &[u64], ContractStage)> = target
                .contracts
                .iter()
                .map(|(name, majors, stage)| (name.as_str(), majors.as_slice(), *stage))
                .collect();
            let host = HostContracts {
                core: target.core,
                supported: &supported,
            };
            // One receipt source: the native evaluation, not a second copy.
            // Emitted as produced: `RequirementsValue` publishes the shape.
            Ok(OpValue::Requirements(compat.report(&host)))
        }
        Operation::AppScreenIntegrity(input) => {
            let checked = screen_integrity_check(&input, validate_facts)?;
            Ok(OpValue::ScreenIntegrity(ScreenIntegrityValue {
                app: checked.into_app(),
            }))
        }
        Operation::AppScreenAssetIntegrity(input) => {
            // Identical input, bounds and declaration pipeline; the operation
            // tokens are the caller's vocabulary here, so the caller must
            // still apply its closed operation set and its CALL/SLOT grants.
            let checked = screen_integrity_check(&input, validate_facts_asset_integrity)?;
            Ok(OpValue::ScreenAssetIntegrity(ScreenIntegrityValue {
                app: checked.into_app(),
            }))
        }
        Operation::DeliveryRequirementsEvaluate(input) => Ok(OpValue::DeliveryRequirements(
            delivery_requirements_value(&input)?,
        )),
        Operation::IssueValidate(input) => Ok(OpValue::Validate(issue::validate(&input))),
        Operation::IssueReadiness(input) => Ok(OpValue::Readiness(issue::readiness(&input))),
        Operation::WorksDraftValidate(input) => Ok(OpValue::Draft(draft_validate(&input))),
        Operation::WorksReviewCheck(input) => Ok(OpValue::Review(review_check(&input))),
        Operation::WorksExportCheck(input) => Ok(OpValue::Export(export_check(&input))),
        Operation::AgentFormCheck(input) => Ok(OpValue::FormCheck(form_check(&input))),
        Operation::AgentFormCompile(input) => Ok(OpValue::FormCompile(form_compile(&input))),
        Operation::AgentSurfaceCheck(input) => Ok(OpValue::SurfaceCheck(surface_check(&input))),
        Operation::AgentSurfaceCompile(input) => {
            Ok(OpValue::SurfaceCompile(surface_compile(&input)))
        }
    }
}

/// Encode a refusal exactly as [`evaluate`] does.
pub fn refusal_bytes(code: Code, message: &str) -> Vec<u8> {
    encode(&Refused {
        ok: false,
        code,
        message: message.into(),
    })
}

fn encode(value: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec(value).expect("bounded JSON result")
}

pub fn evaluate(input: &[u8]) -> Vec<u8> {
    match dispatch(input) {
        Ok(value) => encode(&Success {
            ok: true,
            result: value,
        }),
        Err(Refusal { code, message }) => refusal_bytes(code, &message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// One `app.requirements.evaluate` envelope.
    fn request(manifest: &str, target: Value) -> Vec<u8> {
        let mut input = serde_json::json!({ "manifest": manifest });
        if !target.is_null() {
            input["target"] = target;
        }
        serde_json::to_vec(&serde_json::json!({
            "v": CONTRACT_VERSION,
            "op": "app.requirements.evaluate",
            "input": input,
        }))
        .unwrap()
    }

    /// A target profile JSON with `(name, majors, stage)` entries.
    fn profile(core: &str, contracts: &[(&str, &[u64], &str)]) -> Value {
        let mut table = serde_json::Map::new();
        for (name, majors, stage) in contracts {
            table.insert(
                (*name).to_string(),
                serde_json::json!({ "majors": majors, "stage": stage }),
            );
        }
        serde_json::json!({ "core": core, "contracts": table })
    }

    fn call(manifest: &str, target: Value) -> Value {
        serde_json::from_slice(&evaluate(&request(manifest, target))).unwrap()
    }

    fn refusal(manifest: &str, target: Value) -> (String, String) {
        let response = call(manifest, target);
        assert_eq!(response["ok"], false, "{response}");
        (
            response["code"].as_str().unwrap().to_string(),
            response["message"].as_str().unwrap().to_string(),
        )
    }

    const REQUIRES_STORAGE: &str = "---\nname: demo\nneeds:\n  requires:\n    \
        contracts: {app-storage: [1]}\n---\nbody\n";

    /// The delivery op must answer exactly what the native evaluator answers
    /// for the same evidence — one implementation, two callers.
    #[test]
    fn delivery_requirements_op_matches_the_native_evaluator() {
        use crate::delivery::{default_policy, effective};
        use crate::delivery_requirements::{TrustedLists, classify};

        let request = |input: Value| {
            serde_json::to_vec(&serde_json::json!({
                "v": CONTRACT_VERSION,
                "op": "delivery.requirements.evaluate",
                "input": input,
            }))
            .unwrap()
        };
        let lists = TrustedLists {
            risk_paths: Some(""),
            one_review: Some(""),
        };
        let native = classify(
            &effective("project", Ok(None), None),
            &[],
            0,
            &TrustedLists {
                risk_paths: Some(""),
                one_review: Some(""),
            },
        );
        let response: Value = serde_json::from_slice(&evaluate(&request(serde_json::json!({
            "policy": null,
            "approval": null,
            "changes": [],
            "lines": 0,
            "risk_paths": "",
            "one_review_paths": "",
        }))))
        .unwrap();
        assert_eq!(response["ok"], true, "{response}");
        assert_eq!(
            response["value"]["requirements"],
            serde_json::to_value(&native).unwrap(),
            "the op and the native evaluator disagree"
        );
        assert_eq!(
            response["value"]["policy"],
            serde_json::to_value(default_policy()).unwrap()
        );
        let _ = lists;

        // A malformed section is the default policy plus its note, and the
        // strict requirements that note implies — never the file's weaker
        // reading, and never a silent default.
        let bad: Value = serde_json::from_slice(&evaluate(&request(serde_json::json!({
            "policy": "---\ndelivery: {bogus: 1}\n---\n",
            "approval": null,
            "changes": [],
            "lines": 0,
            "risk_paths": null,
            "one_review_paths": null,
        }))))
        .unwrap();
        assert_eq!(bad["ok"], true, "{bad}");
        assert_eq!(bad["value"]["policy_source"], "default");
        assert!(
            bad["value"]["policy_note"]
                .as_str()
                .is_some_and(|note| note.starts_with("delivery_error:")),
            "{bad}"
        );
        assert_eq!(bad["value"]["requirements"]["class"], "strict", "{bad}");
        assert_eq!(
            bad["value"]["requirements"]["operator_approval"], true,
            "{bad}"
        );
    }

    #[test]
    fn hosted_profile_is_the_only_host_authority() {
        // `app-storage` is not in this build's native registry: only the
        // caller's profile may say a host serves it.
        let compatible = call(
            REQUIRES_STORAGE,
            profile("0.3.0", &[("app-storage", &[1], "sandboxed")]),
        );
        assert_eq!(compatible["value"]["compatible"], true, "{compatible}");
        assert_eq!(compatible["value"]["checks"][0]["ok"], true);

        // The same package on a host that does not declare it is refused by
        // the evaluation, never admitted by a native fallback.
        let incompatible = call(
            REQUIRES_STORAGE,
            profile("0.3.0", &[("app-chat", &[1], "sandboxed")]),
        );
        assert_eq!(incompatible["value"]["compatible"], false);
        assert_eq!(incompatible["value"]["checks"][0]["supported"], json!([]));
        assert_eq!(incompatible["value"]["checks"][0]["stage"], Value::Null);

        // A contract native ships is not compatible on a target that omits it.
        let native_only = call(
            "---\nneeds:\n  requires:\n    contracts: {crm-campaign-work: [1]}\n---\n",
            profile("0.3.0", &[("app-chat", &[1], "sandboxed")]),
        );
        assert_eq!(native_only["value"]["compatible"], false, "{native_only}");
    }

    #[test]
    fn receipt_is_the_native_report() {
        let manifest = "---\nneeds:\n  requires:\n    core: \">=0.2.0 <2.0.0\"\n    \
            contracts: {app-chat: [1]}\n---\n";
        let response = call(
            manifest,
            profile("0.3.0", &[("app-chat", &[1], "sandboxed")]),
        );
        let compat = manifest_compat(manifest).expect("the manifest parses");
        let host = HostContracts {
            core: SemVer::parse("0.3.0").unwrap(),
            supported: &[("app-chat", &[1], ContractStage::Sandboxed)],
        };
        assert_eq!(
            response["value"],
            compat.report(&host),
            "the op must quote the native receipt, not a second evaluation"
        );
    }

    #[test]
    fn receipt_matches_the_published_shape() {
        // The emitted receipt must decode into the type the success schema is
        // generated from, with no field left over or missing. This is the
        // compile-time-checked substitute for decoding at runtime.
        for (manifest, target) in [
            (
                "---\nneeds:\n  requires:\n    core: \">=0.2.0\"\n    \
                 contracts: {app-chat: [1], app-storage: [1]}\n---\n",
                profile("0.3.0", &[("app-chat", &[1], "sandboxed")]),
            ),
            ("---\nname: demo\n---\n", profile("0.3.0", &[])),
            (
                "---\nneeds:\n  requires:\n    core: \">=0.4.0\"\n---\n",
                profile("0.3.0", &[]),
            ),
        ] {
            let response = call(manifest, target);
            let typed: RequirementsValue =
                serde_json::from_value(response["value"].clone()).expect("published shape");
            assert_eq!(
                serde_json::to_value(&typed).expect("typed receipt serializes"),
                response["value"]
            );
        }
    }

    /// The screen op quotes the one shared validator: matching facts return the
    /// declared app tag, a wrong digest refuses as a package-bytes problem, an
    /// app-level count outside the native bound refuses before declaration work,
    /// and an asset body cannot ride the ABI at all.
    #[test]
    fn screen_integrity_op_quotes_the_shared_validator() {
        use sha2::{Digest, Sha256};

        let body = "console.log(1);\n";
        let digest = format!("sha256:{:x}", Sha256::digest(body.as_bytes()));
        let manifest = serde_json::json!({
            "contract": "app-screens/v1",
            "app": "demo",
            "entry": "client.js",
            "assets": [{
                "name": "client.js",
                "media_type": "text/javascript",
                "sha256": digest,
                "size": body.len(),
            }],
            "provenance": {
                "source_digest": digest,
                "sdk_digest": digest,
                "toolchain_digest": digest,
            },
        })
        .to_string();
        let call = |screen_count: u64, assets: Value| -> Value {
            let request = serde_json::json!({
                "v": CONTRACT_VERSION,
                "op": "app.screen.integrity",
                "input": {
                    "manifest": manifest,
                    "assets": assets,
                    "screen_count": screen_count,
                },
            });
            serde_json::from_slice(&evaluate(&serde_json::to_vec(&request).unwrap())).unwrap()
        };

        let response = call(
            1,
            json!({ "client.js": { "size": body.len(), "sha256": digest } }),
        );
        assert_eq!(response["ok"], true, "{response}");
        assert_eq!(response["op"], "app.screen.integrity");
        assert_eq!(response["value"], json!({ "app": "demo" }));

        // A wrong digest (same length) is a declaration/facts disagreement.
        let response = call(
            1,
            json!({
                "client.js": { "size": body.len(), "sha256": format!("sha256:{}", "0".repeat(64)) },
            }),
        );
        assert_eq!(response["ok"], false, "{response}");
        assert_eq!(response["code"], "invalid_manifest");

        // The app-level count is bounded by the one native `MAX_SCREENS`.
        for screen_count in [0, MAX_SCREENS as u64 + 1] {
            let response = call(
                screen_count,
                json!({ "client.js": { "size": body.len(), "sha256": digest } }),
            );
            assert_eq!(response["ok"], false, "{response}");
            assert_eq!(response["code"], "invalid_manifest", "{screen_count}");
        }

        // Facts carry no bytes: an extra body field refuses the command.
        let response = call(
            1,
            json!({ "client.js": { "size": body.len(), "sha256": digest, "body": body } }),
        );
        assert_eq!(response["ok"], false, "{response}");
        assert_eq!(response["code"], "invalid_command");
    }

    /// CAD-2118/AOS-479: the asset-integrity operation admits a host-only
    /// operation name while the strict op keeps refusing it. Both return the
    /// same `app` value shape; neither grants operation permission, and every
    /// other declaration/byte/count refusal still applies.
    #[test]
    fn asset_integrity_op_admits_host_operation_names_only() {
        use sha2::{Digest, Sha256};

        let body = "console.log(1);\n";
        let digest = format!("sha256:{:x}", Sha256::digest(body.as_bytes()));
        let manifest = serde_json::json!({
            "contract": "app-screens/v2",
            "app": "demo",
            "entry": "client.js",
            "assets": [{
                "name": "client.js",
                "media_type": "text/javascript",
                "sha256": digest,
                "size": body.len(),
            }],
            "provenance": {
                "source_digest": digest,
                "sdk_digest": digest,
                "toolchain_digest": digest,
            },
            "host_contract": "screen-records.v1",
            "may": ["records.call"],
            "operations": ["sends.cancel"],
        })
        .to_string();
        let call = |op: &str, screen_count: u64, assets: Value, manifest: &str| -> Value {
            let request = serde_json::json!({
                "v": CONTRACT_VERSION,
                "op": op,
                "input": {
                    "manifest": manifest,
                    "assets": assets,
                    "screen_count": screen_count,
                },
            });
            serde_json::from_slice(&evaluate(&serde_json::to_vec(&request).unwrap())).unwrap()
        };
        let assets = json!({ "client.js": { "size": body.len(), "sha256": digest } });
        const ASSET_INTEGRITY: &str = "app.screen.asset-integrity";

        let strict = call("app.screen.integrity", 1, assets.clone(), &manifest);
        assert_eq!(strict["ok"], false, "{strict}");
        assert_eq!(strict["code"], "invalid_manifest", "{strict}");

        let admitted = call(ASSET_INTEGRITY, 1, assets.clone(), &manifest);
        assert_eq!(admitted["ok"], true, "{admitted}");
        assert_eq!(admitted["op"], ASSET_INTEGRITY);
        assert_eq!(admitted["value"], json!({ "app": "demo" }));

        // Wrong bytes, a repeated operation entry and the app-level count
        // bound keep their existing refusals.
        let wrong = json!({
            "client.js": { "size": body.len(), "sha256": format!("sha256:{}", "0".repeat(64)) },
        });
        let refused = call(ASSET_INTEGRITY, 1, wrong, &manifest);
        assert_eq!(refused["ok"], false, "{refused}");
        assert_eq!(refused["code"], "invalid_manifest");

        let duplicate = manifest.replace("\"sends.cancel\"", "\"sends.cancel\",\"sends.cancel\"");
        let refused = call(ASSET_INTEGRITY, 1, assets.clone(), &duplicate);
        assert_eq!(refused["ok"], false, "{refused}");
        assert_eq!(refused["code"], "invalid_manifest");

        for screen_count in [0, MAX_SCREENS as u64 + 1] {
            let refused = call(ASSET_INTEGRITY, screen_count, assets.clone(), &manifest);
            assert_eq!(refused["ok"], false, "{refused}");
            assert_eq!(refused["code"], "invalid_manifest", "{screen_count}");
        }

        // Facts still carry no bytes.
        let with_body =
            json!({ "client.js": { "size": body.len(), "sha256": digest, "body": body } });
        let refused = call(ASSET_INTEGRITY, 1, with_body, &manifest);
        assert_eq!(refused["ok"], false, "{refused}");
        assert_eq!(refused["code"], "invalid_command");

        // A native operation still passes both: the new operation adds an
        // admission mode, it does not replace the strict one.
        let native = manifest.replace("\"sends.cancel\"", "\"records.list\"");
        assert_eq!(
            call("app.screen.integrity", 1, assets.clone(), &native)["ok"],
            true
        );
        assert_eq!(call(ASSET_INTEGRITY, 1, assets, &native)["ok"], true);
    }

    #[test]
    fn legacy_manifest_needs_nothing() {
        // No `requires:` is the legacy shape natively: nothing declared,
        // nothing to check, compatible even against an empty profile.
        let response = call("---\nname: demo\n---\nbody\n", profile("0.3.0", &[]));
        let value = &response["value"];
        assert_eq!(response["ok"], true);
        assert_eq!(value["declared"], false);
        assert_eq!(value["compatible"], true);
        assert_eq!(value["unmet"], Value::Null);
        assert_eq!(value["core"], Value::Null);
        assert_eq!(value["checks"], json!([]));
        assert_eq!(value["host"]["contracts"], json!({}));
    }

    #[test]
    fn empty_profile_never_admits_a_requirement() {
        let response = call(REQUIRES_STORAGE, profile("0.3.0", &[]));
        assert_eq!(response["value"]["compatible"], false, "{response}");
        assert_eq!(response["value"]["checks"][0]["ok"], false);
    }

    #[test]
    fn absent_or_malformed_profiles_refuse() {
        let manifest = "---\nname: demo\n---\n";

        // Absent: no default profile, not even the native registry.
        let (code, message) = refusal(manifest, Value::Null);
        assert_eq!(code, "invalid_command");
        assert!(message.contains("target"), "{message}");

        // Unknown field inside the profile.
        let (code, message) = refusal(
            manifest,
            json!({ "core": "0.3.0", "contracts": {}, "native": true }),
        );
        assert_eq!(code, "invalid_command");
        assert!(message.contains("native"), "{message}");

        // Unknown stage — a capability this core cannot evaluate.
        let (code, message) = refusal(manifest, profile("0.3.0", &[("app-chat", &[1], "native")]));
        assert_eq!(code, "invalid_command");
        assert!(message.contains("sandboxed"), "{message}");

        // Malformed version, and a version carrying surrounding whitespace.
        for core in ["0.3", "", " 0.3.0", "0.3.0 "] {
            let (code, message) = refusal(manifest, profile(core, &[]));
            assert_eq!(code, "invalid_command", "{core}: {message}");
            assert!(message.contains("target.core"), "{core}: {message}");
        }

        // Malformed contract entries.
        for target in [
            profile("0.3.0", &[("App-Chat", &[1], "sandboxed")]),
            profile("0.3.0", &[("app_chat", &[1], "sandboxed")]),
            profile("0.3.0", &[("-app-chat", &[1], "sandboxed")]),
            profile("0.3.0", &[("app-chat", &[], "sandboxed")]),
            profile("0.3.0", &[("app-chat", &[0], "sandboxed")]),
            profile("0.3.0", &[("app-chat", &[100], "sandboxed")]),
            profile("0.3.0", &[("app-chat", &[1, 1], "sandboxed")]),
            profile(
                "0.3.0",
                &[("app-chat", &[1, 2, 3, 4, 5, 6, 7, 8, 9], "sandboxed")],
            ),
        ] {
            let (code, _) = refusal(manifest, target);
            assert_eq!(code, "invalid_command");
        }

        // Too many contracts for a profile.
        let many: Vec<(String, Vec<u64>, &str)> = (0..=MAX_TARGET_CONTRACTS)
            .map(|i| (format!("app-c{i}"), vec![1], "validator"))
            .collect();
        let table: serde_json::Map<String, Value> = many
            .iter()
            .map(|(name, majors, stage)| {
                (name.clone(), json!({ "majors": majors, "stage": stage }))
            })
            .collect();
        let (code, _) = refusal(manifest, json!({ "core": "0.3.0", "contracts": table }));
        assert_eq!(code, "invalid_command");
    }

    #[test]
    fn malformed_manifest_stays_invalid_manifest() {
        // The manifest is parsed before the profile's semantic checks, so a
        // broken package with a decodable profile is `invalid_manifest`, not
        // a profile complaint.
        let (code, message) = refusal(
            "---\nneeds:\n  requires:\n    core: 2\n---\n",
            profile("0.3.0", &[]),
        );
        assert_eq!(code, "invalid_manifest");
        assert!(message.contains("needs.requires.core"), "{message}");
    }

    #[test]
    fn target_names_match_the_manifest_contract_grammar() {
        // The profile grammar must not drift from the manifest's. Both sides
        // run on the same candidates: `parse_requires` through a real manifest
        // and `valid_contract_name` directly.
        let long = "a".repeat(CONTRACT_NAME_CAP + 1);
        let candidates = [
            "app-chat",
            "app1",
            "app--chat",
            "a",
            "app_chat",
            "App-Chat",
            "-app",
            "app-",
            "",
            long.as_str(),
        ];
        for name in candidates {
            let mut contracts = serde_yaml::Mapping::new();
            contracts.insert(
                Yaml::String(name.to_string()),
                Yaml::Sequence(vec![Yaml::Number(1_u64.into())]),
            );
            let mut requires = serde_yaml::Mapping::new();
            requires.insert(Yaml::String("contracts".into()), Yaml::Mapping(contracts));
            let mut needs = serde_yaml::Mapping::new();
            needs.insert(Yaml::String("requires".into()), Yaml::Mapping(requires));
            let mut front = serde_yaml::Mapping::new();
            front.insert(Yaml::String("needs".into()), Yaml::Mapping(needs));
            let manifest = format!("---\n{}---\n", serde_yaml::to_string(&front).unwrap());
            assert_eq!(
                manifest_preflight(&manifest).is_ok(),
                valid_contract_name(name),
                "contract name {name:?}"
            );
        }
    }
}
