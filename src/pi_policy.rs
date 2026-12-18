//! Pi launch policy (CAD-559). Settings > Agents is the authority.
//! `pm.yaml [pi]` is only the legacy import source.
//!
//! Pi silently falls back: an unavailable model becomes another
//! provider's, and an unpinned extension loads whatever the operator's
//! npm dir happens to hold. The production master once fell back to a
//! paid OpenRouter model this way. The policy closes both holes:
//!
//! ```yaml
//! pi:
//!   providers: ["pi-devin@0.1.2"]           # npm package@version pins
//!   models:
//!     allow: ["openrouter/z-ai/glm-5.3-flash", "devin/swe-2-high"]
//!     master_allow: ["openrouter/z-ai/glm-5.3-flash"]   # optional (CAD-575)
//!     worker_allow: ["devin/swe-2-high"]              # optional (CAD-575)
//!     default: { master: "openrouter/z-ai/glm-5.3-flash", worker: "devin/swe-2-high" }
//! ```
//!
//! - `models.allow` is the vocabulary a managed pi agent may launch
//!   on — `master start`, `join`, `agent set --next-launch` and the
//!   adapter's own launch all check it. `models.master_allow` and
//!   `models.worker_allow` (CAD-575) narrow it per role — a confined
//!   master cannot run `devin/*` models the workers can (the pi-devin
//!   extension shells out to a Devin CLI the sandbox cannot
//!   credential). A role list that is present replaces `allow` for
//!   that role, including a present-but-empty one; a role without its
//!   own list falls back to `allow` unchanged. An absent policy
//!   allows nothing: every pi launch refuses until the operator sets
//!   a list in Settings > Agents.
//! - `models.default.{master,worker}` is the role fallback when no
//!   explicit `--model` (and no `model_defaults` role entry) names one.
//!   There is no "provider default" for pi — that is the silent
//!   fallback this module exists to remove.
//! - `providers` lists the only Pi extension packages that load, each
//!   pinned `name@version` and resolved under the operator's own Pi
//!   npm dir (`<PI_CODING_AGENT_DIR|~/.pi/agent>/npm/node_modules`). A
//!   version drift or a missing package refuses the launch rather than
//!   load what is there. CAD-1449: the confined agent's read grant
//!   also covers each pinned package's installed runtime dependency
//!   closure (metadata-only resolution, same root); without it the
//!   extension's own `require` fails MODULE_NOT_FOUND.
//!
//! The reader follows [`crate::doctor::host`]'s `pm.yaml` contract:
//! absent file or table is `None`; a present-but-unusable table is an
//! error naming the culprit key, never a silent default.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Error, Result};
use cadence_core::connection_dispatch::{
    Ident, ModelId, PiModelRefusalV1 as PiModelRefusal, RoleModelPolicyV1, RoleV1,
};

/// `[pi]` in pm.yaml — everything optional individually; the table's
/// absence means "no pi policy", which the model gate treats as an
/// empty allowlist.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PiPolicy {
    /// `name@version` pins for the provider packages Pi may `-e`.
    #[serde(default)]
    pub providers: Vec<String>,
    /// Model provider namespaces whose extensions execute their own
    /// tools instead of returning completions to Pi's guarded harness.
    /// Cursor is always agentic, even when this list is empty.
    #[serde(default)]
    pub agentic_providers: Vec<String>,
    #[serde(default)]
    pub models: PiModels,
}

/// `[pi.models]` — the launch vocabulary and the per-role fallback.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PiModels {
    /// The only `provider/id` values a pi agent may launch on — the
    /// fallback both role lists override.
    #[serde(default)]
    pub allow: Vec<String>,
    /// CAD-575: the master's own vocabulary — `Some` replaces `allow`
    /// for the master outright (an empty list allows it nothing);
    /// `None` falls back to `allow`. A confined master cannot run
    /// `devin/*` — the pi-devin extension shells out to a Devin CLI
    /// the sandbox cannot credential.
    pub master_allow: Option<Vec<String>>,
    /// CAD-575: the same for workers — every pi agent that is not the
    /// master (pm-role agents share `worker`, like the role defaults).
    pub worker_allow: Option<Vec<String>>,
    #[serde(default)]
    pub default: PiRoleDefaults,
}

impl PiModels {
    /// The list `role` launches under: its own `master_allow` /
    /// `worker_allow` when pm.yaml carries one, else `allow` —
    /// [`crate::pi_policy::PiRoleDefaults::for_role`] treats every
    /// non-master role as `worker`, and so does this.
    pub fn allow_for(&self, role: &str) -> &[String] {
        match role {
            "master" => self.master_allow.as_deref().unwrap_or(&self.allow),
            _ => self.worker_allow.as_deref().unwrap_or(&self.allow),
        }
    }

    /// The pm.yaml key `role`'s list came from — named in refusals so
    /// a rejected launch points at the list the operator must edit.
    pub fn allow_key(&self, role: &str) -> &'static str {
        match role {
            "master" if self.master_allow.is_some() => "master_allow",
            "master" => "allow",
            _ if self.worker_allow.is_some() => "worker_allow",
            _ => "allow",
        }
    }
}

/// `[pi.models.default]` — a fallback per cadence role. A pm-role pi
/// agent shares `worker`: the master is the only role of its own.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PiRoleDefaults {
    pub master: Option<String>,
    pub worker: Option<String>,
}

impl PiRoleDefaults {
    pub fn for_role(&self, role: &str) -> Option<&str> {
        match role {
            "master" => self.master.as_deref(),
            _ => self.worker.as_deref(),
        }
    }
}

/// Read `[pi]` from `<pm_dir>/pm.yaml`: absent file or table →
/// `Ok(None)`; a malformed table → `Err` naming the culprit key (the
/// same per-key retry `read_host_overrides` uses — serde_yaml's error
/// does not name the offending field).
pub fn read(pm_dir: &Path) -> Result<Option<PiPolicy>> {
    let Ok(text) = std::fs::read_to_string(pm_dir.join("pm.yaml")) else {
        return Ok(None);
    };
    parse_text(&text)
}

/// Parse a legacy pm.yaml document without touching the tracker. Used by
/// the one-time import and read-only retired-source drift observation.
pub fn parse_text(text: &str) -> Result<Option<PiPolicy>> {
    let yaml: serde_yaml::Value = serde_yaml::from_str(text)
        .map_err(|e| Error::rejected(format!("pm.yaml is not valid YAML: {e}")))?;
    let Some(pi) = yaml.get("pi") else {
        return Ok(None);
    };
    let policy: PiPolicy = serde_yaml::from_value(pi.clone()).map_err(|e| {
        let culprit = pi.as_mapping().and_then(|m| {
            m.iter().find_map(|(k, v)| {
                let mut one = serde_yaml::Mapping::new();
                one.insert(k.clone(), v.clone());
                serde_yaml::from_value::<PiPolicy>(serde_yaml::Value::Mapping(one))
                    .is_err()
                    .then(|| k.as_str().unwrap_or("?").to_string())
            })
        });
        match culprit {
            Some(key) => Error::rejected(format!("pm.yaml [pi] {key}: {e}")),
            None => Error::rejected(format!("pm.yaml [pi]: {e}")),
        }
    })?;
    policy.validate()?;
    Ok(Some(policy))
}

impl PiPolicy {
    /// Every entry is checked at read time — a malformed id or pin is
    /// a config error the operator fixes once, not a per-launch miss.
    pub(crate) fn validate_public(&self) -> Result<()> {
        self.validate()
    }

    fn validate(&self) -> Result<()> {
        for provider in &self.agentic_providers {
            if provider.is_empty()
                || !provider
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            {
                return Err(Error::rejected(format!(
                    "pm.yaml [pi].agentic_providers '{provider}': expected a provider namespace"
                )));
            }
        }
        for model in self
            .models
            .allow
            .iter()
            .chain(self.models.master_allow.iter().flatten())
            .chain(self.models.worker_allow.iter().flatten())
            .chain(self.models.default.master.iter())
            .chain(self.models.default.worker.iter())
        {
            check_model_id(model)
                .map_err(|why| Error::rejected(format!("pm.yaml [pi] model '{model}': {why}")))?;
        }
        for spec in &self.providers {
            parse_package_pin(spec).map(|_| ()).map_err(|why| {
                Error::rejected(format!("pm.yaml [pi].providers '{spec}': {why}"))
            })?;
        }
        Ok(())
    }
}

/// A pi model spec is whatever `pi --model` accepts — `provider/id` or
/// a bare id — so the grammar is the daemon's own model-id rule
/// (`model_defaults::validate_model_id`), not a narrower one.
fn check_model_id(model: &str) -> Result<()> {
    // The allowlist is exact-match — an entry that needs a trim would
    // validate yet never match, so the typo is refused here.
    if model.trim() != model {
        return Err(Error::rejected(
            "model ids must not be padded with whitespace",
        ));
    }
    crate::model_defaults::validate_model_id(model)
        .map(|_| ())
        .map_err(|e| Error::rejected(format!("{e}")))
}

/// The model a pi `<role>` agent launches with (`role` is `master` or
/// `worker`). An explicit model wins; else the role's
/// `[pi].models.default`; else refuse — pi's own fallback chain is
/// never used. The winner must be on `models.allow`.
/// CAD-1176: the model a hosted boot falls back to when the policy resolves
/// nothing for a role. The hosted image ships the same id as its Pi default
/// (`hosted.sh` pi_model); `CADENCE_PLATFORM_MODEL` overrides it.
pub const PLATFORM_DEFAULT_MODEL: &str = "agenticos/z-ai/glm-5.3-flash";

fn platform_default_model() -> String {
    std::env::var("CADENCE_PLATFORM_MODEL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| PLATFORM_DEFAULT_MODEL.to_string())
}

pub fn resolve_model(
    policy: Option<&PiPolicy>,
    role: &str,
    explicit: Option<&str>,
) -> Result<String> {
    resolve_model_with_source(policy, role, explicit).map(|(model, _)| model)
}

/// CAD-1176: `resolve_model` plus the fallback flag — `true` when the
/// platform default filled the slot because neither the caller nor the
/// policy named a model, so the caller can stamp the real provenance.
pub fn resolve_model_with_source(
    policy: Option<&PiPolicy>,
    role: &str,
    explicit: Option<&str>,
) -> Result<(String, bool)> {
    let configured = explicit
        .map(str::to_string)
        .or_else(|| policy.and_then(|p| p.models.default.for_role(role).map(str::to_string)));
    // CAD-1176: a policy that resolves nothing must not brick a boot.
    let (model, fallback) = match configured {
        Some(model) => (model, false),
        None => (platform_default_model(), true),
    };
    match require_allowed(policy, role, &model) {
        Ok(()) => Ok((model, fallback)),
        // CAD-1176: only the fallback may bypass the allow list. A model the
        // caller passed explicitly or the policy named still takes the strict
        // path, so "an explicit model that is not allowed" stays refused.
        Err(_err) if fallback => Ok((model, true)),
        Err(err) => Err(err),
    }
}

/// `[pi.models]` → the shared policy shape. A value the shared grammar
/// refuses (or any unrepresentable list) yields `None`, which the decision
/// treats as an absent policy: nothing is allowed.
fn shared_role_policy(policy: &PiPolicy) -> Option<RoleModelPolicyV1> {
    let models = |values: &[String]| -> Option<Vec<ModelId>> {
        values
            .iter()
            .map(|value| ModelId::try_from(value.clone()).ok())
            .collect()
    };
    let agentic = policy
        .agentic_providers
        .iter()
        .map(|value| Ident::try_from(value.clone()).ok())
        .collect::<Option<Vec<_>>>()?;
    Some(RoleModelPolicyV1 {
        allow: models(&policy.models.allow)?,
        master_allow: match &policy.models.master_allow {
            Some(values) => Some(models(values)?),
            None => None,
        },
        worker_allow: match &policy.models.worker_allow {
            Some(values) => Some(models(values)?),
            None => None,
        },
        agentic_providers: agentic,
    })
}

/// `model` must be on the allowlist `role` launches under — the role's
/// own `master_allow`/`worker_allow` when pm.yaml carries one, else
/// `allow` (CAD-575). The refusal lists the pinned ids and names the
/// key so a rejected request names its fix; an absent `[pi]` (or an
/// empty applicable list) allows nothing.
///
/// The single Pi allowlist gate: resolve, open, `/model` and agent set all
/// use it, and callers derive the master role from its identity. The
/// allow/deny decision is the shared `cadence-core` rule
/// ([`cadence_core::connection_dispatch::pi_model_decision`]); this wrapper
/// keeps Cadence's operator-facing refusal text.
///
/// Pi's tool allowlist and pi-guard only govern tools executed by Pi itself,
/// so an agentic provider (Cursor always) must never be accepted for the
/// master even when the model is allowlisted, and the Cursor argv check
/// ([`require_safe_transport`]) stays here because it is about how this
/// process launches the provider, not about the shared policy vocabulary.
pub fn require_allowed(policy: Option<&PiPolicy>, role: &str, model: &str) -> Result<()> {
    let role_v1 = if role == "master" {
        RoleV1::Master
    } else {
        RoleV1::Worker
    };
    let model_id = ModelId::try_from(model.to_string()).map_err(|_| {
        Error::rejected(format!("pi {role} model '{model}' is not a valid model id"))
    })?;
    let shared = policy.and_then(shared_role_policy);
    match cadence_core::connection_dispatch::pi_model_decision(role_v1, &model_id, shared.as_ref())
    {
        Ok(()) => {
            require_safe_transport(model)?;
            Ok(())
        }
        // The two shape refusals keep the exact operator-facing text this
        // gate has always produced.
        Err(PiModelRefusal::MasterNeedsProvider) => Err(Error::rejected(format!(
            "pi master model '{model}' must name provider/id so its tool execution \
             classification can be checked before launch (CAD-602)"
        ))),
        Err(PiModelRefusal::AgenticProviderForMaster) => {
            let provider = model.split_once('/').map(|(p, _)| p).unwrap_or(model);
            let guidance = if provider == "cursor" {
                "the native cursor provider (CAD-603) or a completion-only Pi provider"
            } else {
                "a completion-only provider"
            };
            Err(Error::rejected(format!(
                "pi master model '{model}' uses an agentic provider whose own tools \
                 bypass Pi's tool allowlist and pi-guard — use {guidance} \
                 even when this model is on master_allow (CAD-602)"
            )))
        }
        Err(
            PiModelRefusal::AbsentPolicy
            | PiModelRefusal::EmptyAllowList
            | PiModelRefusal::NotAllowed,
        ) => {
            // The transport check runs before the allowlist message so a
            // Cursor argv refusal is never masked by an allowlist refusal.
            require_safe_transport(model)?;
            let key = policy.map(|p| p.models.allow_key(role)).unwrap_or("allow");
            let allow: &[String] = policy.map(|p| p.models.allow_for(role)).unwrap_or(&[]);
            let listed = if allow.is_empty() {
                format!("nothing — Settings > Agents has no Pi {key} entries")
            } else {
                allow.join(", ")
            };
            Err(Error::rejected(format!(
                "pi {role} model '{model}' is not on the operator's allowlist (allowed: \
                 {listed}) — set it in Settings > Agents ({key}); pm.yaml is not the \
                 launch authority (CAD-559, CAD-575)"
            )))
        }
    }
}

/// CAD-603: allowlisting does not fix the Cursor extension's argv
/// prompt exposure or Linux argument limit. Check resolved ids too.
pub fn require_safe_transport(model: &str) -> Result<()> {
    if model
        .split_once('/')
        .is_some_and(|(provider, _)| provider == "cursor")
    {
        return Err(Error::rejected(format!(
            "pi model '{model}' uses Cursor's unsafe argv prompt transport \
             (prompt exposure and E2BIG) — use the native cursor provider: \
             cadence join <pm> cursor --model {} (CAD-603)",
            model.strip_prefix("cursor/").unwrap_or(model)
        )));
    }
    Ok(())
}

/// One operator-pinned provider package: its install dir (the confined
/// master's read grant), the extension files `-e` receives, and the
/// exact package dirs of its installed runtime dependency closure
/// (CAD-1449) — each proven inside the same canonical npm root.
#[derive(Debug)]
pub struct ProviderPackage {
    /// `<root>/<name>` canonicalized — the real package dir, proven to
    /// sit under the canonical npm root; read-only.
    pub dir: PathBuf,
    /// The package's `pi.extensions` entries — canonical paths proven
    /// inside `dir`.
    pub entries: Vec<PathBuf>,
    /// Installed runtime dependencies of `dir`, nearest-`node_modules`
    /// resolved: canonical package dirs under the same root, each
    /// carrying the metadata its own resolution needed. Read-only;
    /// empty when the package declares no dependencies.
    pub deps: Vec<PathBuf>,
}

/// `name@version` — the version pin is the part after the LAST `@`
/// (`@scope/name@1.2` parses too); npm package names never contain
/// `..`, an empty segment, or characters outside `[A-Za-z0-9._-]`
/// plus the one scoping `@`/`/`. The optional `#sha256-<64 hex>`
/// fragment is the content pin (CAD-572): the digest every launch
/// verifies the installed files against.
fn parse_package_pin(spec: &str) -> Result<(&str, &str, Option<&str>)> {
    let Some((name, rest)) = spec.rsplit_once('@') else {
        return Err(Error::rejected(
            "expected 'name@version' (a pin is required)",
        ));
    };
    let (version, digest) = match rest.split_once('#') {
        Some((version, digest)) => (version, Some(digest)),
        None => (rest, None),
    };
    let name_ok = {
        let segments: Vec<&str> = name.split('/').collect();
        let well_formed = if let Some(rest) = name.strip_prefix('@') {
            // scoped: exactly "@scope/name"
            !rest.is_empty() && segments.len() == 2
        } else {
            segments.len() == 1
        };
        let seg = |s: &str| {
            !s.is_empty()
                && s != "."
                && s != ".."
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        };
        well_formed && segments.iter().all(|s| seg(s.trim_start_matches('@')))
    };
    let version_ok = !version.is_empty()
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'));
    if !name_ok || !version_ok {
        return Err(Error::rejected(
            "expected 'name@version' or '@scope/name@version'",
        ));
    }
    if let Some(digest) = digest {
        let hex = digest.strip_prefix("sha256-").unwrap_or("");
        if hex.len() != 64
            || !hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(Error::rejected(
                "the content pin must be '#sha256-<64 lowercase hex>' (CAD-572)",
            ));
        }
    }
    Ok((name, version, digest))
}

/// The per-file bound [`package_digest`] reads — a package carrying a
/// bigger file refuses rather than making every launch hash it.
const DIGEST_FILE_CAP: u64 = 8 << 20;

/// Deterministic content digest of a package dir: `sha256-<64 hex>` —
/// the integrity half of a pin (CAD-572). The walk is
/// order-independent: relative paths sorted byte-wise; a file feeds
/// `b"f" <rel> NUL <len LE u64> <bytes>`, a symlink `b"l" <rel> NUL
/// <target>` (never followed — the target string is the content);
/// directories contribute nothing, so an empty dir is not content.
/// `node_modules/` is excluded by design: the pin covers the
/// package's own files, not its dependency tree.
pub fn package_digest(dir: &Path) -> Result<String> {
    use sha2::Digest as _;
    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let rd = std::fs::read_dir(&d).map_err(|e| {
            Error::rejected(format!("package digest: cannot read {}: {e}", d.display()))
        })?;
        for ent in rd {
            let path = ent
                .map_err(|e| {
                    Error::rejected(format!("package digest: cannot read {}: {e}", d.display()))
                })?
                .path();
            let rel = path
                .strip_prefix(dir)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned();
            if rel.split('/').any(|seg| seg == "node_modules") {
                continue;
            }
            let md = std::fs::symlink_metadata(&path).map_err(|e| {
                Error::rejected(format!(
                    "package digest: cannot stat {}: {e}",
                    path.display()
                ))
            })?;
            if md.is_dir() {
                stack.push(path);
            } else {
                entries.push((rel, path));
            }
        }
    }
    entries.sort();
    let mut h = sha2::Sha256::new();
    for (rel, path) in entries {
        let md = std::fs::symlink_metadata(&path).map_err(|e| {
            Error::rejected(format!(
                "package digest: cannot stat {}: {e}",
                path.display()
            ))
        })?;
        if md.file_type().is_symlink() {
            let target = std::fs::read_link(&path).map_err(|e| {
                Error::rejected(format!(
                    "package digest: cannot read link {}: {e}",
                    path.display()
                ))
            })?;
            h.update(b"l");
            h.update(rel.as_bytes());
            h.update([0]);
            h.update(target.to_string_lossy().as_bytes());
        } else if md.is_file() {
            if md.len() > DIGEST_FILE_CAP {
                return Err(Error::rejected(format!(
                    "package digest: {} exceeds the {DIGEST_FILE_CAP}-byte bound",
                    path.display()
                )));
            }
            let bytes = std::fs::read(&path).map_err(|e| {
                Error::rejected(format!(
                    "package digest: cannot read {}: {e}",
                    path.display()
                ))
            })?;
            h.update(b"f");
            h.update(rel.as_bytes());
            h.update([0]);
            h.update(md.len().to_le_bytes());
            h.update(&bytes);
        } else {
            return Err(Error::rejected(format!(
                "package digest: {} is not a regular file",
                path.display()
            )));
        }
    }
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("sha256-{hex}"))
}

/// Resolve one `[pi].providers` pin under the operator's npm
/// `node_modules` root: the package must be installed, at exactly the
/// pinned version, declare `pi.extensions` entry files inside its own
/// dir, and — when the pin carries a `#sha256-…` fragment (CAD-572) —
/// hash to that content digest. Any drift refuses — nothing is loaded
/// "close enough". The returned package also carries its installed
/// runtime dependency dirs (CAD-1449): the walk reads only
/// `package.json` metadata, resolves each `dependencies` entry — and
/// every `optionalDependencies` entry that is actually installed — by
/// Node's own nearest-`node_modules` rule bounded at the canonical
/// root, refuses a missing required dep, a malformed name, an
/// escaping symlink or an over-budget closure, and dedupes by
/// canonical dir. Peer and dev deps are never followed.
pub fn resolve_package(spec: &str, root: &Path) -> Result<ProviderPackage> {
    let (name, pin, digest) = parse_package_pin(spec)?;
    let dir = root.join(name);
    // The seed is part of dependency discovery too: apply the same
    // descriptor, byte and nonblocking bounds before parsing or cloning it.
    let pkg = dep_manifest(&dir, spec, name)?;
    let installed = pkg.get("version").and_then(Value::as_str).unwrap_or("");
    if installed != pin {
        return Err(Error::rejected(format!(
            "pi provider package '{name}' is installed at version '{installed}', \
             not the pinned '{pin}' — align the install or the pin in \
             Settings > Agents (CAD-559)"
        )));
    }
    let declared = pkg
        .get("pi")
        .and_then(|pi| pi.get("extensions"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if declared.is_empty() {
        return Err(Error::rejected(format!(
            "pi provider package '{spec}' declares no pi.extensions — nothing \
             would load; fix the package or drop the pin"
        )));
    }
    // The lexical path can hide a symlink escape: `dir` (or an ancestor)
    // linked outside the npm root resolves `package.json` and entries
    // through the link while the string path still names the root.
    // Canonicalize and require containment — defence in depth; today the
    // root is operator-chosen, so this is reachable only at install
    // time as the operator (CAD-568).
    let root_canon = std::fs::canonicalize(root).map_err(|_| {
        Error::rejected(format!(
            "pi npm root {} does not resolve — install the pinned package \
             under it as the operator first (CAD-568)",
            root.display()
        ))
    })?;
    let dir = std::fs::canonicalize(&dir).map_err(|_| {
        Error::rejected(format!(
            "pi provider package '{spec}': package dir {} does not resolve",
            dir.display()
        ))
    })?;
    if !dir.starts_with(&root_canon) {
        return Err(Error::rejected(format!(
            "pi provider package '{spec}': package dir escapes the npm root \
             {} via a symlink — refusing (CAD-568)",
            root_canon.display()
        )));
    }
    // The integrity half of the pin (CAD-572): a version string cannot
    // see a hand-edited file — the content digest can. Only a pin that
    // carries one is checked; the refusal names both digests so the
    // operator can re-pin deliberately after an intentional change.
    if let Some(expected) = digest {
        let found = package_digest(&dir)?;
        if found != expected {
            return Err(Error::rejected(format!(
                "pi provider package '{spec}': package content drifted from the \
                 pin (pinned {expected}, installed {found}) — reinstall the \
                 pinned package or, after an intentional change, update the \
                 digest in Settings > Agents (CAD-572)"
            )));
        }
    }
    let mut entries = Vec::with_capacity(declared.len());
    for entry in &declared {
        let Some(rel) = entry.as_str() else {
            return Err(Error::rejected(format!(
                "pi provider package '{spec}': pi.extensions entries must be strings"
            )));
        };
        entries.push(
            entry_file(&dir, rel)
                .map_err(|e| Error::rejected(format!("pi provider package '{spec}': {e}")))?,
        );
    }
    // CAD-1449: the pinned package's own runtime dependencies get the
    // same read grant as its dir — Node resolves them from the
    // package's `node_modules` chain, and a confined extension that
    // cannot read them fails MODULE_NOT_FOUND. Metadata only: every
    // walked dir is proven inside the canonical npm root.
    let deps = dependency_dirs(spec, &pkg, &dir, &root_canon)?;
    Ok(ProviderPackage { dir, entries, deps })
}

/// One package.json is metadata; a manifest beyond this refuses rather
/// than having every launch allocate for it.
const DEP_MANIFEST_CAP: u64 = 1 << 20;
/// Hard bounds on the walk: no pinned extension's dependency tree can
/// legitimately need more packages or more declared deps than this.
const DEP_MAX_PACKAGES: usize = 64;
const DEP_MAX_DECLS: usize = 512;

/// A dependency name npm would install: the same grammar
/// `parse_package_pin` enforces on the pin's name half —
/// `[A-Za-z0-9._-]` segments, one optional `@scope/` prefix where the
/// scope is a single segment (a second `@`, a `..` or an empty segment
/// refuses). Anything else never reaches the filesystem lookup.
fn dep_name_ok(name: &str) -> bool {
    let seg = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    };
    if let Some(rest) = name.strip_prefix('@') {
        // Exactly "@scope/name": the '@' is the scoping prefix, never
        // part of the scope name — '@@x/y' has an invalid scope.
        let segs: Vec<&str> = rest.split('/').collect();
        segs.len() == 2 && seg(segs[0]) && seg(segs[1])
    } else {
        !name.contains('/') && seg(name)
    }
}

/// Read `dir/package.json` under the metadata cap and parse it — the
/// only file the closure walk opens. The open carries `O_NOFOLLOW` and
/// the type and length are verified on the opened descriptor, so a
/// swapped or growing manifest cannot slip past the bound.
fn dep_manifest(dir: &Path, spec: &str, dep: &str) -> Result<Value> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let path = dir.join("package.json");
    let bad = |why: String| {
        Error::rejected(format!(
            "pi provider package '{spec}': dependency '{dep}' package.json {why}"
        ))
    };
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
        .map_err(|_| {
            bad(format!(
                "at {} does not open — the dependency is not \
                         installable as-is",
                path.display()
            ))
        })?;
    let meta = file
        .metadata()
        .map_err(|e| bad(format!("cannot be stat'ed: {e}")))?;
    if !meta.file_type().is_file() || meta.len() > DEP_MANIFEST_CAP {
        return Err(bad(format!(
            "is not a regular file within the {DEP_MANIFEST_CAP}-byte bound"
        )));
    }
    let mut bytes = Vec::new();
    file.take(DEP_MANIFEST_CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| bad(format!("cannot be read: {e}")))?;
    if bytes.len() as u64 > DEP_MANIFEST_CAP {
        return Err(bad(format!("exceeds the {DEP_MANIFEST_CAP}-byte bound")));
    }
    let text = String::from_utf8(bytes).map_err(|_| bad("is not UTF-8".to_string()))?;
    serde_json::from_str(&text).map_err(|e| bad(format!("is not valid JSON: {e}")))
}

/// CAD-1449: the installed runtime dependency dirs of the pinned
/// package `dir`, resolved the way Node does — nearest `node_modules`
/// first, walking up the ancestors of each requiring package but never
/// past the canonical npm root. `dependencies` entries are required:
/// absent → `Err` (the extension cannot load, so the launch must
/// refuse). `optionalDependencies` entries that are not installed are
/// skipped; ones that are installed are granted like any other dep.
/// Every name is validated, every resolved dir canonicalized and
/// proven under `root_canon`; the walk dedupes by canonical dir and
/// cycles simply revisit nothing. Peer deps are not followed — an
/// operator-installed peer is already the root-level package the
/// closure lands on or it is absent either way.
fn dependency_dirs(
    spec: &str,
    root_pkg: &Value,
    root_dir: &Path,
    root_canon: &Path,
) -> Result<Vec<PathBuf>> {
    let mut seen: std::collections::HashSet<PathBuf> =
        [root_dir.to_path_buf()].into_iter().collect();
    let mut found: Vec<PathBuf> = Vec::new();
    // (requiring package dir, its manifest). Seeded with the pinned
    // package itself so its own deps resolve against its node_modules.
    let mut queue: Vec<(PathBuf, Value)> = vec![(root_dir.to_path_buf(), root_pkg.clone())];
    let mut decls = 0usize;
    while let Some((pkg_dir, manifest)) = queue.pop() {
        // npm precedence: a name in optionalDependencies overrides a
        // same-name entry in dependencies — it resolves once, as
        // optional, so a duplicated required entry absent from disk
        // skips rather than refusing the launch.
        let mut entries: Vec<(&String, bool)> = Vec::new();
        let mut optional: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for field in ["optionalDependencies", "dependencies"] {
            let is_optional = field == "optionalDependencies";
            let Some(table) = manifest.get(field) else {
                continue;
            };
            let Some(map) = table.as_object() else {
                return Err(Error::rejected(format!(
                    "pi provider package '{spec}': '{field}' in {} is not an object",
                    pkg_dir.display()
                )));
            };
            for name in map.keys() {
                if is_optional {
                    optional.insert(name.as_str());
                } else if optional.contains(name.as_str()) {
                    continue;
                }
                entries.push((name, is_optional));
            }
        }
        for (dep_name, optional) in entries {
            decls += 1;
            if decls > DEP_MAX_DECLS {
                return Err(Error::rejected(format!(
                    "pi provider package '{spec}': dependency closure exceeds \
                     {DEP_MAX_DECLS} declared entries — refusing"
                )));
            }
            if !dep_name_ok(dep_name) {
                return Err(Error::rejected(format!(
                    "pi provider package '{spec}': dependency name '{dep_name}' \
                     in {} is not a valid npm package name",
                    pkg_dir.display()
                )));
            }
            // Nearest node_modules lookup, exactly Node's rule:
            // `<dir>/node_modules/<dep>` for the requiring package's
            // dir and each ancestor — the flat sibling `<root>/<dep>`
            // is reached via the root's own parent, so the bound is
            // on the CANDIDATE staying under the canonical npm root,
            // not the ancestor. The first hit wins.
            let mut resolved = None;
            for dir in pkg_dir.ancestors() {
                // Node skips a repeated node_modules/node_modules lookup.
                if dir.file_name().is_some_and(|name| name == "node_modules") {
                    continue;
                }
                let candidate = dir.join("node_modules").join(dep_name);
                if !candidate.starts_with(root_canon) {
                    break;
                }
                if std::fs::symlink_metadata(&candidate).is_ok() {
                    let canon = std::fs::canonicalize(&candidate).map_err(|_| {
                        Error::rejected(format!(
                            "pi provider package '{spec}': dependency '{dep_name}' \
                             at {} does not resolve",
                            candidate.display()
                        ))
                    })?;
                    // Identity: a resolved dep must be a real npm
                    // package dir for THIS name — its canonical path
                    // ends `<…>/node_modules/<name>` (scoped:
                    // `<…>/node_modules/@<scope>/<name>`) strictly
                    // inside the root. A dep symlinked at the npm
                    // root itself, at a scope dir or at any unrelated
                    // location refuses rather than widening the
                    // grant; a link to another proper package dir
                    // (pnpm-style) still resolves, and the manifest
                    // name check below pins its identity.
                    let tail = Path::new("node_modules").join(dep_name);
                    if canon == root_canon
                        || !canon.starts_with(root_canon)
                        || !canon.ends_with(&tail)
                        || !canon.is_dir()
                    {
                        return Err(Error::rejected(format!(
                            "pi provider package '{spec}': dependency '{dep_name}' \
                             resolves to {} which is not an npm package dir for \
                             that name inside the root {} — refusing",
                            canon.display(),
                            root_canon.display()
                        )));
                    }
                    resolved = Some(canon);
                    break;
                }
            }
            let Some(dep_dir) = resolved else {
                if optional {
                    continue;
                }
                return Err(Error::rejected(format!(
                    "pi provider package '{spec}': required dependency '{dep_name}' \
                     is not installed under the npm root {} — install the pinned \
                     package's dependencies as the operator first",
                    root_canon.display()
                )));
            };
            if seen.insert(dep_dir.clone()) {
                if found.len() >= DEP_MAX_PACKAGES {
                    return Err(Error::rejected(format!(
                        "pi provider package '{spec}': dependency closure exceeds \
                         {DEP_MAX_PACKAGES} packages — refusing"
                    )));
                }
                let dep_pkg = dep_manifest(&dep_dir, spec, dep_name)?;
                if dep_pkg.get("name").and_then(Value::as_str) != Some(dep_name.as_str()) {
                    return Err(Error::rejected(format!(
                        "pi provider package '{spec}': dependency '{dep_name}' resolves \
                         to {} whose package.json names a different package — refusing",
                        dep_dir.display()
                    )));
                }
                found.push(dep_dir.clone());
                queue.push((dep_dir, dep_pkg));
            }
        }
    }
    Ok(found)
}

/// A `pi.extensions` entry resolved inside its (canonical) package
/// dir: relative only, `..`/absolute paths refuse, the file must
/// exist, and its canonical path must stay inside `dir` — a symlinked
/// entry or intermediate dir cannot escape the pin. The returned path
/// is the canonical target.
fn entry_file(dir: &Path, rel: &str) -> Result<PathBuf> {
    let rel_path = Path::new(rel);
    if rel_path.is_absolute() {
        return Err(Error::rejected(format!(
            "pi.extensions entry '{rel}' must be relative to the package dir"
        )));
    }
    let mut path = dir.to_path_buf();
    for comp in rel_path.components() {
        match comp {
            Component::Normal(part) => path.push(part),
            Component::CurDir => {}
            _ => {
                return Err(Error::rejected(format!(
                    "pi.extensions entry '{rel}' escapes the package dir"
                )))
            }
        }
    }
    if !path.is_file() {
        return Err(Error::rejected(format!(
            "pi.extensions entry '{rel}' does not exist at {}",
            path.display()
        )));
    }
    // `is_file` follows links — a symlinked entry (or intermediate dir)
    // inside the package can point anywhere. Canonicalize and require
    // the target to stay inside the canonical package dir (CAD-568).
    let canon = std::fs::canonicalize(&path).map_err(|_| {
        Error::rejected(format!(
            "pi.extensions entry '{rel}' does not resolve at {}",
            path.display()
        ))
    })?;
    if !canon.starts_with(dir) {
        return Err(Error::rejected(format!(
            "pi.extensions entry '{rel}' escapes the package dir via a \
             symlink (resolves to {})",
            canon.display()
        )));
    }
    Ok(canon)
}

#[cfg(test)]
mod tests;
