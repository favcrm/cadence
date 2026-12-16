//! Apps (CAD-547): an app is a folder that bundles the workflows for
//! one kind of work — `app.md` (frontmatter `app`, `title`, `version`,
//! `needs.connections: [<slot>…]`; the body is the guide agents read),
//! `workflows/*.md` (the same plan templates CAD-487 ships), optional
//! flat `rubrics/` and `templates/` dirs, and — CAD-864 — an optional
//! `views/app-views-v1.json` data-only view descriptor declared by
//! `needs.views.contract`. `records`, `actions`, `ui`, `settings` stay
//! gated for later stages.
//!
//! `cadence app install <path|git-url> --project <key>` copies a
//! verified bundle to `<pm>/<project>/apps/<name>/` and writes the
//! install record beside it at `apps/<name>.yaml` — source (a git
//! install pins the commit SHA), when, by whom, and each slot's
//! binding. An installed app lands **unapproved**: nothing in it runs
//! until the operator's `cadence app approve` records its structural
//! digest, the same gate-and-digest model `workflow approve` uses.
//!
//! The digest covers what the operator reviewed: the app name, the
//! declared slots, each slot's effective binding (an `app set` rebind
//! is a structural change — it re-gates), the `app.md` guide body, each
//! workflow's CAD-487 gate digest (its wording stays wording-free,
//! exactly like a stored workflow), and a content hash of every
//! rubric/template file. A wording-only workflow edit keeps approval;
//! a slot, binding, guide, rubric or template change does not —
//! `plan propose --workflow <app>/<wf>` refuses `app_unapproved` until
//! the operator re-approves.
//!
//! Slots: `needs.connections` declares names; each binds to a
//! connection name (`cadence app set <app> <slot>=<connection>`),
//! defaulting to the built-in `local` (CAD-546's connector — the name
//! is the contract, not its implementation). A workflow step names the
//! slot in `uses:` — never a service directly — and install refuses a
//! `uses:` the app did not declare.
//!
//! Install is safe on hostile input: the bundle is never executed, no
//! symlinks are followed (any link refuses), only the known top-level
//! entries are read, every file is bounded UTF-8 text, and a git
//! source is cloned into a temp dir and pinned to its HEAD SHA before
//! any byte is looked at.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
#[cfg(test)]
use serde_json::json;
#[cfg(test)]
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::issue::model;
use crate::issue::parse;
#[cfg(test)]
use crate::issue::Pm;
use crate::issue::{app_view, workflow};

use cadence_core::app_compat::{self, Compat};

mod approval;
mod grammar;
mod inspect;
mod lifecycle;
mod skill;
mod validate;

pub use validate::validate_storage_members;
pub(crate) use validate::{inspect_texts, validate, validate_texts, Validated};

pub use approval::{
    approval_binds, approval_key, approved, current_install_id, digest, ensure_install_id,
    fetch_approvals, read_workflow, split_ref,
};
pub(in crate::issue) use approval::{approval_state, digest_over};
use approval::{sha256_hex, write_verified};

pub(crate) use lifecycle::resolve_source;
pub use lifecycle::{
    derive_grants, install, remove, set, set_team, team_roles, update, DerivedGrant,
};

#[doc(hidden)]
pub use grammar::{bundle_path_ok, file_cap, root_member, skill_subdir_ok, MAX_APP_BYTES};
// Preserve existing crate-internal re-exports from `issue::app` verbatim.
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use grammar::{bundle_grammar_json, GRAMMAR_VERSION};
pub use grammar::{
    skill_member_ok, SKILL_DIR, SKILL_ENTRY, SKILL_FILES_MAX, SKILL_FILE_BYTES, SKILL_MANIFEST,
    SKILL_MANIFEST_BYTES, SKILL_PACKAGE_BYTES,
};
use grammar::{
    skill_nested_ext, MAX_FILES, SKILL_ALL_EXTS, SKILL_REFERENCES_EXTS, SKILL_ROOT_EXTS,
    SKILL_SCRIPTS_EXTS,
};
#[allow(unused_imports)]
pub(crate) use grammar::{DirRule, DIR_RULES, MAX_SCREEN_ASSET_BYTES, ROOT_MEMBERS};

pub use inspect::{
    board_rows, check_installed, doctor, lint_dir, ls, plan_text, read_manifest, show,
};
pub use skill::{
    parse_skill_manifest, skill_package, skill_packages, SkillFile, SkillManifest, SkillPackage,
};

/// `<pm>/<project>/apps/` — beside PROJECT.md and `workflows/`.
pub const DIR: &str = "apps";

/// `app.md` — the one required file of an app folder.
pub const MANIFEST: &str = "app.md";

/// The built-in connection a slot binds when nothing else is recorded —
/// CAD-546's local connector. The name is the contract; whether the
/// connector is registered yet is a `doctor` finding, not an install
/// refusal.
pub const LOCAL_CONNECTION: &str = "local";

/// `app.md` frontmatter keys v0 knows. Anything else refuses — the same
/// fail-loud rule the workflow and plan parsers apply.
const MANIFEST_KEYS: &[&str] = &[
    "app", "title", "version", "needs", "summary", "listing", "i18n",
];

/// Frontmatter keys the later stages reserve — refused with their own
/// message so a bundle carrying one names the stage, not "unknown key".
const GATED_KEYS: &[&str] = &["records", "actions", "ui", "settings", "actors"];

/// The only directories an app folder may carry at top level. CAD-1006:
/// `screens/` joins them — it holds one `<tag>/` subdir per screen
/// package, each carrying a `screens.json` declaration plus flat
/// `<stem>.<js|css|svg|json>` asset leaves. `views/` (CAD-864) holds
/// exactly one file — `views/app-views-v1.json`, the app-views/v1
/// descriptor — and only when `app.md` declares `needs.views.contract`.
/// CAD-1129: `assets/` is the catalog's icon and screenshots — flat
/// `*.svg` files only. CAD-1867: `skills/` holds one `<tag>/` package per
/// installed skill — its `skill.json` manifest, flat root text leaves, and
/// `scripts/` and `references/` subdirectories.
const TOP_DIRS: &[&str] = &[
    "workflows",
    "rubrics",
    "templates",
    "screens",
    "views",
    "assets",
    "storage",
    "skills",
];

/// The `app.md` definition: the frontmatter fields plus the body, the
/// guide agents read. `needs.connections` declares the slots the app's
/// workflows may name in their `uses:` lines; `summary` is the optional
/// one-line purpose the board shows people (wording — the guide's bytes
/// are what the digest covers, so adding one never re-gates an app).
#[derive(Clone, Debug)]
pub struct Manifest {
    pub app: String,
    pub title: String,
    pub version: String,
    pub connections: Vec<String>,
    pub capabilities: BTreeMap<String, CapabilityNeed>,
    pub summary: Option<String>,
    /// CAD-864: `needs.views.contract` — the one descriptor contract
    /// this bundle's `views/app-views-v1.json` declares. `Some` only
    /// when the manifest declared it; the file and declaration pair up
    /// at `validate`/`validate_texts` (either alone refuses).
    pub view_contract: Option<String>,
    /// Host requirements declared under `needs.requires`. Absent means
    /// a legacy package; malformed declarations fail manifest parsing.
    pub requires: Compat,
    /// CAD-1129 §3: the display-only catalog block (`listing:`), plain
    /// JSON already host-validated — it can declare no capability.
    pub listing: Option<crate::issue::app_listing::Listing>,
    /// Optional top-level display translations (`{ <locale>: { title?, summary?, tagline? } }`).
    pub i18n: Option<serde_json::Value>,
    pub guide: String,
}

impl Manifest {
    /// The installation's reserved `file.upload` declaration, if any
    /// (CAD-1168/CAD-1114 subset). A declaration is not a grant: the
    /// chat upload service re-proves the current exact-digest consent and
    /// this declaration at every upload, reference and read, never from a
    /// browser projection.
    pub fn file_upload(&self) -> Option<&CapabilityNeed> {
        self.capabilities
            .values()
            .find(|need| need.is_file_upload())
    }

    /// Merged display translations `{ <locale>: { title?, summary?, tagline? } }`
    /// from `listing.i18n` overlaid with top-level `i18n` (top-level wins per field).
    pub fn display_i18n(&self) -> serde_json::Value {
        use serde_json::{Map, Value};
        fn overlay(src: Option<&Value>, out: &mut Map<String, Value>, top: bool) {
            let Some(Value::Object(locales)) = src else {
                return;
            };
            for (locale, entry) in locales {
                let Value::Object(fields) = entry else {
                    continue;
                };
                let prev_key = out.keys().find(|k| k.eq_ignore_ascii_case(locale)).cloned();
                if prev_key.is_none()
                    && out.len() >= cadence_core::app_screen_decl::MAX_I18N_LOCALES
                {
                    continue;
                }
                let mut merged = prev_key
                    .as_deref()
                    .and_then(|k| out.get(k))
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                for k in ["title", "summary", "tagline"] {
                    if let Some(v @ Value::String(_)) = fields.get(k) {
                        merged.insert(k.to_string(), v.clone());
                    }
                }
                if !merged.is_empty() {
                    let key = if top {
                        if let Some(p) = prev_key.filter(|p| p != locale) {
                            out.remove(&p);
                        }
                        locale.clone()
                    } else {
                        prev_key.unwrap_or_else(|| locale.clone())
                    };
                    out.insert(key, Value::Object(merged));
                }
            }
        }
        let mut merged = Map::new();
        overlay(
            self.listing.as_ref().and_then(|l| l.value.get("i18n")),
            &mut merged,
            false,
        );
        overlay(self.i18n.as_ref(), &mut merged, true);
        if merged.is_empty() {
            Value::Null
        } else {
            Value::Object(merged)
        }
    }
}

/// The app names the result it needs. Reviewed providers own exact tools,
/// scopes and preparation; none of those are selected by bundle bytes.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CapabilityNeed {
    pub schema: u32,
    pub capability: String,
    pub version: u32,
    pub action: String,
    pub resource_kind: String,
    pub effect: String,
}
impl CapabilityNeed {
    /// The reserved `file.upload` capability name (CAD-1168/CAD-1114
    /// subset): the host may stage a source for that approved
    /// installation's chat. It grants no provider connection, import,
    /// release, publish, send or worker dispatch action, and host custody
    /// is local draft material, not external-send authority. There is
    /// exactly one accepted tuple for this name — see `is_file_upload`.
    pub const FILE_UPLOAD: &'static str = "file.upload";

    /// Exactly the reserved `file.upload` declaration: schema 1, version 1,
    /// action `attach`, resource_kind `installation`, effect `draft`. The
    /// name alone is not the declaration — a variant tuple of the same name
    /// is refused by `validate` and is not this predicate. Later runtime
    /// reference checks must re-prove this declaration against the exact
    /// consented digest; this predicate is not itself an authority.
    pub fn is_file_upload(&self) -> bool {
        self.schema == 1
            && self.capability == Self::FILE_UPLOAD
            && self.version == 1
            && self.action == "attach"
            && self.resource_kind == "installation"
            && self.effect == "draft"
    }

    pub fn validate(&self) -> Result<()> {
        // The reserved `file.upload` name is exact-tuple-only: it never
        // falls through to the generic read/draft `connection_account`
        // broker slot, so a wrong effect/resource/action/schema/version
        // refuses instead of being accepted as a different capability.
        let file_upload = self.is_file_upload();
        let publication = self.capability == "text.publish"
            && self.version == 1
            && self.action == "publish"
            && self.effect == "send"
            && self.resource_kind == "connection_account";
        let bounded_read_or_draft = self.capability != "text.publish"
            && self.capability != Self::FILE_UPLOAD
            && matches!(self.effect.as_str(), "read" | "draft")
            && self.version == 1
            && self.capability.len() <= 64
            && self.capability.split('.').count() == 2
            && self.capability.split('.').all(model::valid_tag)
            && !self.action.is_empty()
            && self.action.len() <= 32
            && self
                .action
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            && self.resource_kind == "connection_account";
        if self.schema != 1 || !(file_upload || publication || bounded_read_or_draft) {
            return Err(Error::rejected("unsupported app capability contract"));
        }
        Ok(())
    }
}

/// `apps/<name>.yaml` — the install record beside the content folder:
/// where the bundle came from (a git install pins the commit SHA), when
/// and by whom, and each slot's binding. In `bindings`, `null` is an
/// explicit unbind and an absent slot is the `local` default. `team`
/// (CAD-577) is the app's default team — one agent alias per workflow
/// input role — an operator-only write that is NOT part of the gate
/// digest (a team change never re-requires approval). `install_id`
/// (CAD-577) is minted fresh on every install and kept across `app
/// update`. Approvals and derived grants bind to it: a missing id, or
/// one from a previous install of the same bytes, is not a match.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub schema: u32,
    pub app: String,
    /// This install's id. Empty on a record written before install ids
    /// existed — that never matches an approval, so the operator
    /// re-approves once.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub install_id: String,
    pub source: Source,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bindings: BTreeMap<String, Option<String>>,
    /// The app's default team (CAD-577): input role name → agent alias.
    /// Stored with the install record, never in the digest.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub team: BTreeMap<String, String>,
    pub installed_at: String,
    pub installed_by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    /// CAD-1129 H5: the epoch this install was soft-removed. A set
    /// value hides it from Open, the home and `app_workspace_list`,
    /// and refuses run creation. Restore clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<i64>,
    /// The last epoch a restore is admitted; after it, `restore`
    /// refuses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore_after: Option<i64>,
    /// The epoch the soft-removed bytes may be purged — kept for
    /// CAD-1130's flag-gated purge; `remove` never writes it before
    /// then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purge_after: Option<i64>,
    /// Catalogue release this installation was checked against. Absence
    /// is a path, Git or other non-catalogue install — never a guessed
    /// label. The locator is provenance, not a grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalogue: Option<CatalogueOrigin>,
}

/// A published catalogue release named by id, version and digest.
/// Matching bytes do not make the caller trusted.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogueOrigin {
    pub id: String,
    pub version: String,
    pub digest: String,
}

/// Where an installed bundle came from. `git` records the exact commit
/// the clone pinned — a branch or tag name is never trusted later.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Source {
    Path {
        path: String,
    },
    Git {
        url: String,
        sha: String,
        /// CAD-1129: the bundle subdirectory inside the repo, when the
        /// install came through the Explorer's Git check.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<String>,
    },
    /// CAD-1129: installed from the host's embedded built-in catalog —
    /// the catalog entry id and the bundle digest it shipped.
    Builtin {
        id: String,
        digest: String,
    },
}

impl Record {
    /// The connection a slot runs against: the recorded binding, an
    /// explicit unbind (`None`), or the `local` default.
    pub fn binding(&self, slot: &str) -> Option<&str> {
        match self.bindings.get(slot) {
            Some(Some(conn)) => Some(conn),
            Some(None) => None,
            None => Some(LOCAL_CONNECTION),
        }
    }
}

/// An app or workflow name — tag-shaped, like the workflow names beside
/// it (`apps/<app>/workflows/<wf>.md` addresses a run as `<app>/<wf>`).
fn check_name(name: &str, what: &str) -> Result<()> {
    if !model::valid_tag(name) {
        return Err(Error::rejected(format!(
            "{what} '{name}' — 1-32 lowercase letters, digits or hyphens"
        )));
    }
    Ok(())
}

/// `<pm>/<project>/apps/` — `project` is a key, never a path fragment,
/// and a symlinked `apps/` is refused rather than followed.
fn dir_of(pm_dir: &Path, project: &str) -> Result<PathBuf> {
    model::check_key(project)?;
    let dir = pm_dir.join(project).join(DIR);
    if dir.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
        return Err(Error::rejected(format!(
            "{project}/{DIR}/ is a symlink — the tracker never follows links"
        )));
    }
    Ok(dir)
}

/// `apps/<name>/` — the content folder; must exist as a real directory.
pub(super) fn app_dir(pm_dir: &Path, project: &str, name: &str) -> Result<PathBuf> {
    check_name(name, "app name")?;
    let dir = dir_of(pm_dir, project)?.join(name);
    match dir.symlink_metadata() {
        Ok(m) if m.is_symlink() => Err(Error::rejected(format!(
            "{} is a symlink — the tracker never follows links",
            dir.display()
        ))),
        Ok(m) if m.is_dir() => Ok(dir),
        _ => Err(Error::rejected(format!(
            "no app '{name}' installed in {project} — `cadence app ls \
             --project {project}` lists them"
        ))),
    }
}

/// Whether `apps/<name>/` is a real directory. The grant sweep uses
/// this to tell a removed app from a digest that failed to read.
pub fn is_installed(pm_dir: &Path, project: &str, name: &str) -> bool {
    app_dir(pm_dir, project, name).is_ok()
}

/// `apps/<name>.yaml` — the install record.
fn record_file(pm_dir: &Path, project: &str, name: &str) -> Result<PathBuf> {
    check_name(name, "app name")?;
    Ok(dir_of(pm_dir, project)?.join(format!("{name}.yaml")))
}

/// Read the install record: real file only, schema-checked, and the
/// record must name the folder it claims.
pub fn read_record(pm_dir: &Path, project: &str, name: &str) -> Result<Record> {
    let file = record_file(pm_dir, project, name)?;
    if file.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
        return Err(Error::rejected(format!(
            "{} is a symlink — the tracker never follows links",
            file.display()
        )));
    }
    let text = std::fs::read_to_string(&file).map_err(|_| {
        Error::rejected(format!(
            "app '{name}' in {project} has no install record {} — it was not \
             installed by `cadence app install` (or was removed by hand)",
            file.display()
        ))
    })?;
    let record: Record = serde_yaml::from_str(&text).map_err(|e| {
        Error::rejected(format!(
            "{} is not a valid install record: {e}",
            file.display()
        ))
    })?;
    if record.schema != 1 {
        return Err(Error::rejected(format!(
            "{}: schema {} — this cadence reads schema 1",
            file.display(),
            record.schema
        )));
    }
    if record.app != name {
        return Err(Error::rejected(format!(
            "{} names app '{}' — the file is for '{name}'",
            file.display(),
            record.app
        )));
    }
    Ok(record)
}

/// Write the install record (deterministic YAML, 0644).
fn write_record(file: &Path, record: &Record) -> Result<()> {
    let text = serde_yaml::to_string(record)
        .map_err(|e| Error::internal(format!("install record: {e}")))?;
    write_verified(file, &text)?;
    Ok(())
}

/// The `app.md` contract: frontmatter is a mapping of
/// [`MANIFEST_KEYS`] — `app` (the folder/install name, tag-shaped),
/// `title`, `version`, and `needs.connections` a distinct list of
/// tag-shaped slots. Later-stage keys refuse with their stage named.
pub fn parse_manifest(text: &str) -> Result<Manifest> {
    let (yaml, body) = parse::split_front(text).map_err(|e| {
        Error::rejected(format!(
            "{e} — app.md needs frontmatter: app, title, version, needs"
        ))
    })?;
    let meta: serde_yaml::Value = serde_yaml::from_str(yaml)
        .map_err(|e| Error::rejected(format!("app.md frontmatter: {e}")))?;
    let serde_yaml::Value::Mapping(map) = meta else {
        return Err(Error::rejected(
            "app.md frontmatter is not a mapping — app, title, version, needs",
        ));
    };
    for key in map.keys() {
        let k = key.as_str().unwrap_or_default();
        if GATED_KEYS.contains(&k) {
            return Err(Error::rejected(format!(
                "app.md frontmatter key '{k}' is a later stage (A2/A3) — v0 installs \
                 app.md + workflows/ + optional rubrics/, templates/, views/ only"
            )));
        }
        if !MANIFEST_KEYS.contains(&k) {
            return Err(Error::rejected(format!(
                "app.md frontmatter key '{k}' is unknown — v0 knows {}; anything else \
                 can never be installed",
                MANIFEST_KEYS.join(", ")
            )));
        }
    }
    // Decision 8: `cost`/`price`/`pricing` are refused anywhere in the
    // frontmatter, at any depth — the UI never shows a price.
    crate::issue::app_listing::refuse_price_keys(&serde_yaml::Value::Mapping(map.clone()))?;
    let get = |k: &str| map.get(serde_yaml::Value::String(k.to_string()));
    let need_str = |k: &str, what: &str| -> Result<String> {
        match get(k).and_then(|v| v.as_str()) {
            Some(s) if !s.trim().is_empty() => Ok(s.trim().to_string()),
            _ => Err(Error::rejected(format!("app.md needs `{k}:` — {what}"))),
        }
    };
    let app = need_str("app", "the app name — the folder it installs as")?;
    check_name(&app, "app name")?;
    // `/apps/explore` is the catalog route — an app named `explore`
    // would shadow it on the board (CAD-1129 H10).
    if app == "explore" {
        return Err(Error::rejected(
            "app name 'explore' is reserved for the app catalog route",
        ));
    }
    let title = need_str("title", "one line naming the app")?;
    let version = need_str("version", "a version string like 0.1.0")?;
    for (k, v, cap) in [("title", &title, 120), ("version", &version, 40)] {
        if v.encode_utf16().count() > cap
            || v.chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        {
            return Err(Error::rejected(format!(
                "app.md `{k}:` — ≤{cap} chars, no control characters"
            )));
        }
    }
    // `summary:` is optional wording — the board's one-line purpose.
    let summary = match get("summary") {
        None | Some(serde_yaml::Value::Null) => None,
        Some(serde_yaml::Value::String(s)) => {
            let s = s.trim();
            if s.is_empty() {
                None
            } else if s.encode_utf16().count() > 160
                || s.chars()
                    .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
            {
                return Err(Error::rejected(
                    "app.md `summary:` — ≤160 chars, no control characters",
                ));
            } else {
                Some(s.to_string())
            }
        }
        Some(_) => {
            return Err(Error::rejected(
                "app.md `summary:` is one line of text — what the app is for",
            ))
        }
    };
    let mut connections = Vec::new();
    let mut capabilities = BTreeMap::new();
    let mut view_contract: Option<String> = None;
    if let Some(needs) = get("needs") {
        let serde_yaml::Value::Mapping(needs) = needs else {
            return Err(Error::rejected(
                "app.md `needs:` is a mapping — v0 knows `needs.connections`",
            ));
        };
        for key in needs.keys() {
            let k = key.as_str().unwrap_or_default();
            if !matches!(k, "connections" | "capabilities" | "views" | "requires") {
                return Err(Error::rejected(format!(
                    "app.md `needs.{k}` is unknown — v0 knows `needs.connections`, \
                     `needs.capabilities`, `needs.views`, `needs.requires`"
                )));
            }
        }
        if let Some(value) = needs.get(serde_yaml::Value::String("views".into())) {
            let serde_yaml::Value::Mapping(views) = value else {
                return Err(Error::rejected(
                    "app.md `needs.views` is a mapping — `contract: app-views/v1`",
                ));
            };
            for key in views.keys() {
                if key.as_str() != Some("contract") {
                    return Err(Error::rejected(
                        "app.md `needs.views` knows only `contract`",
                    ));
                }
            }
            match views.get(serde_yaml::Value::String("contract".into())) {
                Some(serde_yaml::Value::String(c)) if c == app_view::CONTRACT => {
                    view_contract = Some(app_view::CONTRACT.to_string());
                }
                _ => {
                    return Err(Error::rejected(
                        "app.md `needs.views.contract` is exactly `app-views/v1` — \
                         the contract the bundle's `views/app-views-v1.json` declares",
                    ));
                }
            }
        }
        if let Some(value) = needs.get(serde_yaml::Value::String("capabilities".into())) {
            capabilities =
                serde_yaml::from_value::<BTreeMap<String, CapabilityNeed>>(value.clone())
                    .map_err(|e| Error::rejected(format!("app.md needs.capabilities: {e}")))?;
            if capabilities.len() > 8 {
                return Err(Error::rejected(
                    "an app supports at most eight capability slots",
                ));
            }
            if capabilities
                .values()
                .filter(|need| need.effect == "send")
                .count()
                > 1
            {
                return Err(Error::rejected(
                    "an app supports at most one publication capability slot",
                ));
            }
            for (slot, declaration) in &capabilities {
                check_name(slot, "publication slot")?;
                declaration.validate()?;
            }
        }
        if let Some(list) = needs.get(serde_yaml::Value::String("connections".to_string())) {
            let serde_yaml::Value::Sequence(list) = list else {
                return Err(Error::rejected(
                    "app.md `needs.connections` is a list of slot names — [publish, cms]",
                ));
            };
            for item in list {
                let Some(slot) = item.as_str() else {
                    return Err(Error::rejected(
                        "app.md `needs.connections` entries are slot names — [publish, cms]",
                    ));
                };
                check_name(slot, "connection slot")?;
                if connections.iter().any(|s| s == slot) {
                    return Err(Error::rejected(format!(
                        "connection slot '{slot}' is declared twice"
                    )));
                }
                connections.push(slot.to_string());
            }
        }
    }
    if capabilities.keys().any(|slot| connections.contains(slot)) {
        return Err(Error::rejected(
            "a publication slot cannot also be a legacy connection slot",
        ));
    }
    // `listing:` is display-only catalog copy (CAD-1129 §3). Slots it
    // names must be declared; the block itself grants nothing. Asset
    // references are collected on the `Listing` and `validate_contents`
    // proves each one is in the bundle's own inventory.
    let listing = match get("listing") {
        None | Some(serde_yaml::Value::Null) => None,
        Some(value) => {
            let yaml_len = serde_yaml::to_string(value)
                .map_err(|e| Error::rejected(format!("app.md listing: {e}")))?
                .len();
            let mut slots: Vec<String> = connections.clone();
            slots.extend(capabilities.keys().cloned());
            Some(crate::issue::app_listing::parse(value, yaml_len, &slots)?)
        }
    };
    let i18n = match get("i18n") {
        None | Some(serde_yaml::Value::Null) => None,
        Some(value) => Some(crate::issue::app_listing::parse_manifest_i18n(value)?),
    };
    let mut combined_locales = HashSet::new();
    for map in [
        listing.as_ref().and_then(|l| l.value.get("i18n")),
        i18n.as_ref(),
    ]
    .into_iter()
    .flatten()
    .filter_map(|v| v.as_object())
    {
        combined_locales.extend(map.keys().map(|k| k.to_ascii_lowercase()));
    }
    if combined_locales.len() > cadence_core::app_screen_decl::MAX_I18N_LOCALES {
        return Err(Error::rejected(format!(
            "app.md listing.i18n and i18n together cannot exceed {} distinct locales",
            cadence_core::app_screen_decl::MAX_I18N_LOCALES
        )));
    }
    let requires =
        app_compat::parse_requires(get("needs").and_then(serde_yaml::Value::as_mapping))?;
    Ok(Manifest {
        app,
        title,
        version,
        connections,
        capabilities,
        summary,
        view_contract,
        requires,
        listing,
        i18n,
        guide: body.to_string(),
    })
}

/// The verified file list of an app folder: `rel-path → source path`.
/// The folder is never followed past a symlink — every entry is checked
/// lstat-style — and only the known top-level entries are read at all.
/// `workflows/` holds flat `*.md` files (the stem a tag-shaped name);
/// `rubrics/` and `templates/` are flat text dirs. Everything else —
/// a nested dir, a fifo/socket/device, a dotfile, a name that is not
/// UTF-8, an oversize file — refuses.
pub(super) fn bundle_files(root: &Path) -> Result<Vec<(String, PathBuf)>> {
    let meta = root
        .symlink_metadata()
        .map_err(|e| Error::rejected(format!("cannot stat app source {}: {e}", root.display())))?;
    if meta.is_symlink() {
        return Err(Error::rejected(format!(
            "app source {} is a symlink — an app is a real folder",
            root.display()
        )));
    }
    if !meta.is_dir() {
        return Err(Error::rejected(format!(
            "app source {} is not a folder",
            root.display()
        )));
    }
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    let mut dirs: Vec<(String, PathBuf)> = Vec::new();
    let mut manifest = false;
    let entry_err = |name: &str, why: &str| -> Error {
        Error::rejected(format!("app source entry '{name}': {why}"))
    };
    for entry in std::fs::read_dir(root)?.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return Err(Error::rejected(
                "app source carries a file name that is not UTF-8",
            ));
        };
        if name.starts_with('.') {
            // A clone's `.git` is never app content; other dotfiles are
            // refused outright — nothing in an app is hidden.
            if name == ".git" {
                continue;
            }
            return Err(entry_err(name, "dotfiles are not app content"));
        }
        let ft = entry
            .file_type()
            .map_err(|e| Error::rejected(format!("cannot stat app source entry '{name}': {e}")))?;
        if ft.is_symlink() {
            return Err(entry_err(
                name,
                "a symlink — an app folder holds real files only",
            ));
        }
        if name == MANIFEST {
            if !ft.is_file() {
                return Err(entry_err(name, "app.md is a regular file"));
            }
            manifest = true;
            files.push((name.to_string(), entry.path()));
            continue;
        }
        // CAD-1110/CAD-1415: the data-only descriptors sit beside app.md —
        // one list with the source loader and the upload transport.
        if root_member(name) {
            if !ft.is_file() {
                return Err(entry_err(name, "app-chat.json is a regular file"));
            }
            files.push((name.to_string(), entry.path()));
            continue;
        }
        if TOP_DIRS.contains(&name) {
            if !ft.is_dir() {
                return Err(entry_err(name, "expected a directory"));
            }
            dirs.push((name.to_string(), entry.path()));
            continue;
        }
        return Err(Error::rejected(format!(
            "app source entry '{name}' — v0 knows app.md, app-chat.json, workflows/, \
             rubrics/, templates/, screens/, skills/, views/; everything else refuses"
        )));
    }
    if !manifest {
        return Err(Error::rejected(format!(
            "app source {} has no app.md — frontmatter `app`, `title`, `version` \
             and the agent guide are required",
            root.display()
        )));
    }
    // CAD-1177: an app bundles workflows and/or screens — a standalone
    // tools plugin ships only `screens/` (the v2 tool declarations are
    // its unit of work, checked later in `validate_texts`); a
    // workflow-driven app ships `workflows/`. One of the two must be
    // present or the bundle installs nothing usable.
    if !dirs.iter().any(|(d, _)| d == "workflows" || d == "screens") {
        return Err(Error::rejected(
            "an app needs workflows/ or screens/ — an app with neither installs \
             nothing runnable",
        ));
    }
    for (top, dir) in &dirs {
        for entry in std::fs::read_dir(dir)?.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                return Err(Error::rejected(format!(
                    "{top}/ carries a file name that is not UTF-8"
                )));
            };
            if name.starts_with('.') {
                return Err(entry_err(
                    &format!("{top}/{name}"),
                    "dotfiles are not app content",
                ));
            }
            let ft = entry
                .file_type()
                .map_err(|e| Error::rejected(format!("cannot stat '{top}/{name}': {e}")))?;
            if ft.is_symlink() {
                return Err(entry_err(
                    &format!("{top}/{name}"),
                    "a symlink — an app folder holds real files only",
                ));
            }
            if *top == "screens" {
                // A screens member is a <tag>/ directory handled by the
                // nested pass below — never a flat file.
                if !ft.is_dir() {
                    return Err(entry_err(
                        &format!("{top}/{name}"),
                        "a screen package is a <tag>/ directory",
                    ));
                }
                continue;
            }
            if *top == "skills" {
                // CAD-1867: a skills member is a <tag>/ directory handled
                // by the nested pass below — never a flat file.
                if !ft.is_dir() {
                    return Err(entry_err(
                        &format!("{top}/{name}"),
                        "a skill package is a <tag>/ directory",
                    ));
                }
                continue;
            }
            if ft.is_dir() {
                return Err(entry_err(
                    &format!("{top}/{name}"),
                    "v0 app dirs are flat — no nested folders",
                ));
            }
            if !ft.is_file() {
                return Err(entry_err(&format!("{top}/{name}"), "not a regular file"));
            }
            if top == "workflows" {
                let Some(stem) = name.strip_suffix(".md") else {
                    return Err(entry_err(
                        &format!("{top}/{name}"),
                        "workflows are plan-template files ending in .md",
                    ));
                };
                check_name(stem, "workflow name")?;
            }
            if top == "views" && name != app_view::FILE {
                // The filename pins the contract version — a bundle
                // cannot rename the descriptor or ship a second one.
                return Err(entry_err(
                    &format!("{top}/{name}"),
                    "views/ holds exactly app-views-v1.json",
                ));
            }
            let relative = format!("{top}/{name}");
            if top == "storage" && !bundle_path_ok(&relative) {
                return Err(entry_err(
                    &relative,
                    "storage migrations are flat <tag>.json files",
                ));
            }
            files.push((relative, entry.path()));
        }
        // screens/<tag>/<leaf> — the one nested level v1 allows: each
        // `<tag>` is a tag-named subdir holding the declaration and flat
        // asset leaves. Anything deeper, a non-dir member, or a bad leaf
        // extension refuses.
        if top == "screens" {
            for tag_entry in std::fs::read_dir(dir)?.flatten() {
                let tag = tag_entry.file_name();
                let Some(tag) = tag.to_str() else {
                    return Err(Error::rejected("screens/ carries a non-UTF-8 name"));
                };
                if tag.starts_with('.') {
                    return Err(entry_err(
                        &format!("screens/{tag}"),
                        "dotfiles are not app content",
                    ));
                }
                let ft = tag_entry
                    .file_type()
                    .map_err(|e| Error::rejected(format!("cannot stat 'screens/{tag}': {e}")))?;
                if ft.is_symlink() {
                    return Err(entry_err(
                        &format!("screens/{tag}"),
                        "a symlink — an app folder holds real files only",
                    ));
                }
                if !ft.is_dir() {
                    return Err(entry_err(
                        &format!("screens/{tag}"),
                        "a screen package is a <tag>/ directory",
                    ));
                }
                check_name(tag, "screen tag")?;
                for leaf in std::fs::read_dir(tag_entry.path())?.flatten() {
                    let leaf_name = leaf.file_name();
                    let Some(leaf_name) = leaf_name.to_str() else {
                        return Err(Error::rejected(
                            "screens/<tag>/ carries a non-UTF-8 leaf name",
                        ));
                    };
                    if leaf_name.starts_with('.') {
                        return Err(entry_err(
                            &format!("screens/{tag}/{leaf_name}"),
                            "dotfiles are not app content",
                        ));
                    }
                    let lft = leaf.file_type().map_err(|e| {
                        Error::rejected(format!("cannot stat 'screens/{tag}/{leaf_name}': {e}"))
                    })?;
                    if lft.is_symlink() {
                        return Err(entry_err(
                            &format!("screens/{tag}/{leaf_name}"),
                            "a symlink — an app folder holds real files only",
                        ));
                    }
                    if !lft.is_file() {
                        return Err(entry_err(
                            &format!("screens/{tag}/{leaf_name}"),
                            "screen assets are flat files — no nested folders",
                        ));
                    }
                    let rel = format!("screens/{tag}/{leaf_name}");
                    if !crate::issue::app_screen_pkg::leaf_ok(leaf_name) {
                        return Err(entry_err(
                            &rel,
                            "a screen asset is <stem>.<js|css|svg|json>, or screens.json",
                        ));
                    }
                    files.push((rel, leaf.path()));
                }
            }
            // screens/ holds subdirs only — the flat-member loop above
            // collected none for it; drop the loop's own (empty) result.
        }
        // CAD-1867: skills/<tag>/<member>, where `<member>` is a flat root
        // text leaf or a file in `scripts/` or `references/`. Exactly the
        // grammar `skill_member_ok` states — a directory is only ever
        // `scripts/` or `references/`, never a file, and nothing nests
        // deeper.
        if top == "skills" {
            for tag_entry in std::fs::read_dir(dir)?.flatten() {
                let tag = tag_entry.file_name();
                let Some(tag) = tag.to_str() else {
                    return Err(Error::rejected("skills/ carries a non-UTF-8 name"));
                };
                if tag.starts_with('.') {
                    return Err(entry_err(
                        &format!("skills/{tag}"),
                        "dotfiles are not app content",
                    ));
                }
                let ft = tag_entry
                    .file_type()
                    .map_err(|e| Error::rejected(format!("cannot stat 'skills/{tag}': {e}")))?;
                if ft.is_symlink() {
                    return Err(entry_err(
                        &format!("skills/{tag}"),
                        "a symlink — an app folder holds real files only",
                    ));
                }
                if !ft.is_dir() {
                    return Err(entry_err(
                        &format!("skills/{tag}"),
                        "a skill package is a <tag>/ directory",
                    ));
                }
                check_name(tag, "skill name")?;
                let tagdir = tag_entry.path();
                for leaf in std::fs::read_dir(&tagdir)?.flatten() {
                    let leaf_name = leaf.file_name();
                    let Some(leaf_name) = leaf_name.to_str() else {
                        return Err(Error::rejected(
                            "skills/<tag>/ carries a non-UTF-8 leaf name",
                        ));
                    };
                    let rel = format!("skills/{tag}/{leaf_name}");
                    if leaf_name.starts_with('.') {
                        return Err(entry_err(&rel, "dotfiles are not app content"));
                    }
                    let lft = leaf
                        .file_type()
                        .map_err(|e| Error::rejected(format!("cannot stat '{rel}': {e}")))?;
                    if lft.is_symlink() {
                        return Err(entry_err(
                            &rel,
                            "a symlink — an app folder holds real files only",
                        ));
                    }
                    if lft.is_dir() {
                        if !skill_subdir_ok(leaf_name) {
                            return Err(entry_err(
                                &rel,
                                "a skill package nests only scripts/ or references/",
                            ));
                        }
                        for member in std::fs::read_dir(leaf.path())?.flatten() {
                            let member_name = member.file_name();
                            let Some(member_name) = member_name.to_str() else {
                                return Err(Error::rejected(format!(
                                    "{rel}/ carries a non-UTF-8 name"
                                )));
                            };
                            let member_rel = format!("{rel}/{member_name}");
                            if member_name.starts_with('.') {
                                return Err(entry_err(&member_rel, "dotfiles are not app content"));
                            }
                            let mft = member.file_type().map_err(|e| {
                                Error::rejected(format!("cannot stat '{member_rel}': {e}"))
                            })?;
                            if mft.is_symlink() {
                                return Err(entry_err(
                                    &member_rel,
                                    "a symlink — an app folder holds real files only",
                                ));
                            }
                            if !mft.is_file() {
                                return Err(entry_err(
                                    &member_rel,
                                    "skill members are flat files — no deeper folders",
                                ));
                            }
                            let package_member = format!("{leaf_name}/{member_name}");
                            if !skill_member_ok(&package_member) {
                                return Err(entry_err(
                                    &member_rel,
                                    &format!(
                                        "a {leaf_name}/ member is <stem>.<{}>",
                                        skill_nested_ext(leaf_name).unwrap_or(&[]).join("|")
                                    ),
                                ));
                            }
                            files.push((member_rel, member.path()));
                        }
                        continue;
                    }
                    if !lft.is_file() {
                        return Err(entry_err(&rel, "not a regular file"));
                    }
                    if !skill_member_ok(leaf_name) {
                        return Err(entry_err(
                            &rel,
                            &format!(
                                "a package root leaf is <stem>.<{}>",
                                SKILL_ROOT_EXTS.join("|")
                            ),
                        ));
                    }
                    files.push((rel, leaf.path()));
                }
            }
        }
    }
    if files.len() > MAX_FILES {
        return Err(Error::rejected(format!(
            "app carries {} files — at most {MAX_FILES}",
            files.len()
        )));
    }
    let mut total = 0u64;
    for (rel, path) in &files {
        let len = path.symlink_metadata().map(|m| m.len()).unwrap_or(0);
        if len > file_cap(rel) {
            return Err(Error::rejected(format!(
                "{rel} is {len} bytes — a file is at most {}",
                file_cap(rel)
            )));
        }
        total += len;
        if total > MAX_APP_BYTES {
            return Err(Error::rejected(format!(
                "app is over {MAX_APP_BYTES} bytes of content — split it"
            )));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

/// The `uses:` slots a workflow names: each `uses:` metadata value is a
/// static slot list — `[a, b]` or `a, b` — never a placeholder (the
/// slot contract must be checkable at install).
pub(super) fn workflow_slots(text: &str) -> Result<Vec<String>> {
    let (_, body) = parse::split_front(text)?;
    let metas = workflow::ticket_meta(body)?;
    let mut slots = Vec::new();
    for meta in metas {
        for (key, value) in meta {
            if key != "uses" {
                continue;
            }
            if value.contains("{{") {
                return Err(Error::rejected(
                    "a `uses:` slot is static — never a `{{input}}` placeholder",
                ));
            }
            for tok in value
                .trim_start_matches('[')
                .trim_end_matches(']')
                .split(',')
                .map(str::trim)
                .filter(|t| !t.is_empty())
            {
                slots.push(tok.to_string());
            }
        }
    }
    Ok(slots)
}

#[cfg(test)]
mod tests;
