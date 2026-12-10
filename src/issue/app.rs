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
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::issue::model;
use crate::issue::parse;
use crate::issue::{app_view, board, project, workflow, write, Pm};

use cadence_core::app_compat::{self, Compat};

mod grammar;
mod inspect;
mod skill;
mod validate;

pub use validate::validate_storage_members;
pub(crate) use validate::{inspect_texts, validate, validate_texts, Validated};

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
use inspect::{daemon_aliases, known_connections};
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

/// `mkdir` that never follows a link: `create_dir` is EEXIST on any
/// existing entry — a planted symlink included — and an existing entry
/// is accepted only when it is a real directory (N5).
fn mkdir_verified(dir: &Path) -> Result<()> {
    match std::fs::create_dir(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => match dir.symlink_metadata() {
            Ok(m) if m.is_symlink() => Err(Error::rejected(format!(
                "{} is a symlink — the tracker never follows links",
                dir.display()
            ))),
            Ok(m) if m.is_dir() => Ok(()),
            Ok(_) => Err(Error::rejected(format!(
                "{} exists and is not a directory",
                dir.display()
            ))),
            Err(e) => Err(e.into()),
        },
        Err(e) => Err(e.into()),
    }
}

/// Write `text` to `file` without ever following a planted link —
/// `O_NOFOLLOW` makes the open refuse one outright (N5).
fn write_verified(file: &Path, text: &str) -> Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let mut f = opts.open(file)?;
    std::io::Write::write_all(&mut f, text.as_bytes())?;
    Ok(f)
}

/// Copy a verified bundle into `target`, 0644 files — no mode bits,
/// exec or otherwise, travel with app content.
fn copy_verified(files: &[(String, String)], target: &Path) -> Result<()> {
    // The install/update target is itself part of the checked tree. Do not
    // assume it is safe merely because its caller validated the bundle.
    mkdir_verified(target)?;
    for (rel, text) in files {
        let relative = Path::new(rel);
        let components: Vec<_> = relative.components().collect();
        if components.is_empty()
            || components
                .iter()
                .any(|component| !matches!(component, std::path::Component::Normal(_)))
        {
            return Err(Error::rejected(format!(
                "{} is not a normalized relative bundle path",
                rel
            )));
        }

        let mut to = target.to_path_buf();
        for component in &components[..components.len() - 1] {
            to.push(component.as_os_str());
            mkdir_verified(&to)?;
        }
        to.push(components[components.len() - 1].as_os_str());
        let f = write_verified(&to, text)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o644))?;
        }
    }
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The structural digest `app approve` records and `plan propose
/// --workflow <app>/<wf>` matches: app name, declared slots, each
/// slot's effective binding, the guide body, every workflow's CAD-487
/// gate digest, and a content hash of each rubric/template file — the
/// whole envelope the operator reviewed, computed over the INSTALLED
/// dir (never a source it claims to match). Any structural change —
/// install or hand edit — changes it, which is what re-gates the app.
pub fn digest(pm_dir: &Path, project: &str, name: &str) -> Result<String> {
    digest_over(pm_dir, project, name, &[])
}

/// `digest` with caller-held workflow texts: for each `(rel, text)` in
/// `over`, the entry `wf.<x>=` hashes `text` instead of re-reading the
/// file — a caller that renders a buffer it already read proves the
/// approval covered THOSE bytes, never a second read a co-host writer
/// could have flipped (N2: plan_text renders what it digests).
pub(super) fn digest_over(
    pm_dir: &Path,
    project: &str,
    name: &str,
    over: &[(&str, &str)],
) -> Result<String> {
    let dir = app_dir(pm_dir, project, name)?;
    let record = read_record(pm_dir, project, name)?;
    let text = std::fs::read_to_string(dir.join(MANIFEST)).map_err(|e| {
        Error::rejected(format!("cannot read {}: {e}", dir.join(MANIFEST).display()))
    })?;
    let manifest = parse_manifest(&text)
        .map_err(|e| Error::rejected(format!("installed {}: {e}", dir.join(MANIFEST).display())))?;
    // The installed layout is walked with the same strict rules as a
    // source — a symlink planted post-install makes the app undigestable
    // rather than silently outside the digest.
    let files = bundle_files(&dir)?;
    let mut keys = format!("app={}\n", manifest.app);
    keys.push_str(&format!("slots={}\n", manifest.connections.join(",")));
    if !manifest.capabilities.is_empty() {
        keys.push_str(&format!(
            "capabilities={}\n",
            serde_json::to_string(&manifest.capabilities)?
        ));
    }
    keys.push_str(&manifest.requires.digest_line());
    for slot in &manifest.connections {
        keys.push_str(&format!(
            "bind.{slot}={}\n",
            record.binding(slot).unwrap_or("~")
        ));
    }
    keys.push_str(&format!(
        "guide={}\n",
        sha256_hex(manifest.guide.as_bytes())
    ));
    for (rel, path) in &files {
        if rel == MANIFEST {
            continue;
        }
        if let Some(wf) = rel
            .strip_prefix("workflows/")
            .and_then(|n| n.strip_suffix(".md"))
        {
            let text: std::borrow::Cow<'_, str> = match over.iter().find(|(r, _)| r == rel) {
                Some((_, t)) => std::borrow::Cow::Borrowed(*t),
                None => std::borrow::Cow::Owned(
                    std::fs::read_to_string(path)
                        .map_err(|e| Error::rejected(format!("cannot read {rel}: {e}")))?,
                ),
            };
            keys.push_str(&format!("wf.{wf}={}\n", workflow::gate_digest(&text)?));
        } else {
            let bytes = std::fs::read(path)
                .map_err(|e| Error::rejected(format!("cannot read {rel}: {e}")))?;
            keys.push_str(&format!("file.{rel}={}\n", sha256_hex(&bytes)));
        }
    }
    Ok(format!("sha256:{}", sha256_hex(keys.as_bytes())))
}

/// Every recorded app approval: `"<project>/<app>"` → payload. Read
/// straight from the store, read-only — like the workflow approvals —
/// so `ls`/`show`/`check` work with the daemon down; `None` means absent
/// or unreadable, and readers show approval as unknown, never granted.
pub fn fetch_approvals(state_dir: &Path) -> Option<Map<String, Value>> {
    let path = state_dir.join("cadence.sqlite3");
    if !path.exists() {
        return None;
    }
    let conn = crate::store::open_read_only(&path).ok()?;
    let mut stmt = conn
        .prepare("SELECT payload FROM events WHERE alias=? AND kind=? ORDER BY seq")
        .ok()?;
    let rows = stmt
        .query_map(
            rusqlite::params![
                crate::store::APPROVAL_STREAM,
                crate::store::APP_APPROVED_EVENT
            ],
            |r| r.get::<_, String>(0),
        )
        .ok()?;
    let mut out = Map::new();
    for raw in rows.flatten() {
        let Ok(payload) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if let (Some(p), Some(n)) = (payload["project"].as_str(), payload["name"].as_str()) {
            out.insert(approval_key(p, n), payload);
        }
    }
    Some(out)
}

/// The key an approval is stored under — `"<project>/<app>"`.
pub fn approval_key(project: &str, name: &str) -> String {
    format!("{project}/{name}")
}

/// A fresh id for one install. `app update` keeps whatever install
/// already wrote; remove deletes the record, so the next install mints
/// another.
fn mint_install_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// The install id on the record, or empty when the record has none
/// (a pre-install-id yaml) or cannot be read.
pub fn current_install_id(pm_dir: &Path, project: &str, name: &str) -> String {
    read_record(pm_dir, project, name)
        .map(|r| r.install_id)
        .unwrap_or_default()
}

/// Give a legacy record an install id and commit it. The caller already
/// holds `pm`'s write lock. A record that already has an id is unchanged.
pub fn ensure_install_id(pm: &Pm, project: &str, name: &str, actor: &str) -> Result<String> {
    let mut record = read_record(&pm.dir, project, name)?;
    if !record.install_id.is_empty() {
        return Ok(record.install_id);
    }
    record.install_id = mint_install_id();
    let path = record_file(&pm.dir, project, name)?;
    let _legacy = pm.begin_legacy_write()?;
    write_record(&path, &record)?;
    write::commit(
        pm,
        &[path],
        &format!("{project}/{DIR}/{name}: install id assigned"),
        &[],
        actor,
    )?;
    Ok(record.install_id)
}

/// An approval covers this install: not withdrawn, the digest is the
/// one just computed, and `install_id` is the current record's id.
/// A missing or empty id never matches — an approval from before
/// install ids, or from a previous install of the same bytes, does not
/// carry over.
pub fn approval_binds(payload: &Value, digest: &str, install_id: &str) -> bool {
    if install_id.is_empty() {
        return false;
    }
    if payload.get("revoked").and_then(Value::as_bool) == Some(true) {
        return false;
    }
    payload.get("digest").and_then(Value::as_str) == Some(digest)
        && payload.get("install_id").and_then(Value::as_str) == Some(install_id)
}

/// The Apps board's approval word (CAD-557) — why `approved` is false:
/// `approved`, `changed` (this install's record exists but the digest
/// moved — any bundle or binding edit re-gates the app), `unapproved`
/// (no record, or the record belongs to another install), or `unknown`
/// (the approval store did not read — never shown granted).
pub(super) fn approval_state(
    approvals: Option<&Map<String, Value>>,
    key: &str,
    digest: &str,
    install_id: &str,
) -> &'static str {
    let Some(approvals) = approvals else {
        return "unknown";
    };
    match approvals.get(key) {
        Some(p) if approval_binds(p, digest, install_id) => "approved",
        Some(p)
            if !install_id.is_empty()
                && p.get("revoked").and_then(Value::as_bool) != Some(true)
                && p.get("install_id").and_then(Value::as_str) == Some(install_id) =>
        {
            "changed"
        }
        Some(_) => "unapproved",
        None => "unapproved",
    }
}

/// Is `digest` the approved digest for this install of `project/app`?
/// An unreachable daemon is no approval — fail closed, like `plan
/// propose` refusing. A missing install id is not a match.
pub fn approved(
    project: &str,
    name: &str,
    digest: &str,
    install_id: &str,
    approvals: Option<&Map<String, Value>>,
) -> bool {
    approvals
        .and_then(|a| a.get(&approval_key(project, name)))
        .is_some_and(|p| approval_binds(p, digest, install_id))
}

/// `<app>/<workflow>` → both parts, tag-shaped; `None` for a bare name
/// or a malformed ref (a second `/`, an empty half).
pub fn split_ref(name: &str) -> Option<(&str, &str)> {
    let (app, wf) = name.split_once('/')?;
    if model::valid_tag(app) && model::valid_tag(wf) && !wf.contains('/') {
        Some((app, wf))
    } else {
        None
    }
}

/// The installed `apps/<app>/workflows/<wf>.md` — real file only.
pub fn read_workflow(pm_dir: &Path, project: &str, app: &str, wf: &str) -> Result<String> {
    check_name(wf, "workflow name")?;
    let file = app_dir(pm_dir, project, app)?
        .join("workflows")
        .join(format!("{wf}.md"));
    if file.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
        return Err(Error::rejected(format!(
            "{} is a symlink — the tracker never follows links",
            file.display()
        )));
    }
    std::fs::read_to_string(&file).map_err(|_| {
        Error::rejected(format!(
            "no workflow '{wf}' in app '{app}' ({project}) — `cadence app show {app} \
             --project {project}` lists its workflows"
        ))
    })
}

/// The git source resolved and pinned: clone into a private temp dir
/// (never executed, never trusted past the SHA we record), answer the
/// clone root and the commit SHA `rev-parse HEAD` reads.
fn clone_git(url: &str, into: &Path) -> Result<String> {
    let out = crate::reaper::output(
        std::process::Command::new("timeout")
            .arg("120")
            .arg("git")
            .args(["clone", "--quiet", "--no-tags", "--depth", "1", "--"])
            .arg(url)
            .arg(into)
            .env("GIT_TERMINAL_PROMPT", "0")
            // `--` keeps a dash-led source a repository name, never a
            // switch; transports are pinned to https/ssh/file (a local
            // dir installs as a path, never through clone) — no `ext::`
            // or other transport ever runs (N3).
            .env("GIT_ALLOW_PROTOCOL", "https:ssh:file"),
    )
    .map_err(|e| Error::rejected(format!("git clone of '{url}' failed to run: {e}")))?;
    if !out.status.success() {
        return Err(Error::rejected(format!(
            "git clone of '{url}' failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let head = crate::reaper::output(
        std::process::Command::new("git")
            .arg("-C")
            .arg(into)
            .args(["rev-parse", "HEAD"]),
    )
    .map_err(|e| Error::rejected(format!("git rev-parse in the clone failed: {e}")))?;
    let sha = String::from_utf8_lossy(&head.stdout).trim().to_string();
    if !head.status.success()
        || sha.len() != 40
        || !sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Error::rejected(format!(
            "git clone of '{url}' gave no commit SHA — the install pins one; \
             the clone may be empty"
        )));
    }
    Ok(sha)
}

/// Resolve `<path|git-url>` to `(dir to scan, source record)`. An
/// existing directory is a path install; anything else is tried as a
/// git URL (a mistyped path fails the clone with a clear error). The
/// returned TempDir, when `Some`, owns the clone — keep it alive until
/// the copy has landed.
pub(crate) fn resolve_source(source: &str) -> Result<(PathBuf, Source, Option<tempfile::TempDir>)> {
    let path = Path::new(source);
    if path.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
        return Err(Error::rejected(format!(
            "app source {source} is a symlink — an app is a real folder"
        )));
    }
    if path.is_dir() {
        let canon = path
            .canonicalize()
            .map_err(|e| Error::rejected(format!("cannot resolve app source {source}: {e}")))?;
        return Ok((
            canon.clone(),
            Source::Path {
                path: canon.display().to_string(),
            },
            None,
        ));
    }
    if path.exists() {
        return Err(Error::rejected(format!(
            "app source {source} is a file — it names a folder or a git url"
        )));
    }
    let tmp = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let clone_dir = tmp.path().join("clone");
    let sha = clone_git(source, &clone_dir)?;
    Ok((
        clone_dir,
        Source::Git {
            url: source.to_string(),
            sha,
            dir: None,
        },
        Some(tmp),
    ))
}

/// `cadence app install <path|git-url> --project <key>`: verify the
/// bundle (every workflow through the same `workflow check`), copy it
/// to `<pm>/<key>/apps/<name>/`, write `apps/<name>.yaml`, and land it
/// UNAPPROVED — one tracker commit, `Actor:` recorded. Nothing in the
/// bundle executes; a git source pins its HEAD SHA into the record.
pub fn install(
    pm: &Pm,
    project_key: &str,
    source: &str,
    state_dir: &Path,
    actor: &str,
) -> Result<Value> {
    model::check_key(project_key)?;
    if !project::list(&pm.dir)?.iter().any(|p| p.key == project_key) {
        return Err(project::unknown_project(project_key, &pm.dir));
    }
    let (src_dir, src, _tmp) = resolve_source(source)?;
    // The tracker is never its own source — `apps/` inside it included.
    let canon_pm = pm.dir.canonicalize().unwrap_or_else(|_| pm.dir.clone());
    if src_dir.starts_with(&canon_pm) {
        return Err(Error::rejected(format!(
            "app source {source} is inside the tracker {} — install a copy \
             from outside it",
            pm.dir.display()
        )));
    }
    let daemon_agents = daemon_aliases(state_dir);
    let (agents, agent_sources) =
        workflow::known_agents(&pm.dir, Some(project_key), &daemon_agents);
    let Validated {
        manifest,
        files,
        secret_warnings,
        notes,
        ..
    } = validate(&src_dir, &agents, &agent_sources)?;
    let name = manifest.app.clone();
    let apps = dir_of(&pm.dir, project_key)?;
    let target = apps.join(&name);
    let record_path = apps.join(format!("{name}.yaml"));
    let _lock = pm.lock()?;
    let _legacy = pm.begin_legacy_write()?;
    for path in [&target, &record_path] {
        match path.symlink_metadata() {
            Ok(m) if m.is_symlink() => {
                return Err(Error::rejected(format!(
                    "{} is a symlink — the tracker never follows links",
                    path.display()
                )));
            }
            Ok(_) => {
                return Err(Error::rejected(format!(
                    "app '{name}' is already installed in {project_key} — `cadence \
                     app update {name} --project {project_key}` replaces it"
                )));
            }
            Err(_) => {}
        }
    }
    // mkdir, never create_dir_all: a leaf planted between the check and
    // here — a symlink included — is EEXIST, not a dir the copy writes
    // into; then what exists is verified a real directory (N5).
    mkdir_verified(&apps)?;
    mkdir_verified(&target)?;
    match target.symlink_metadata() {
        Ok(m) if m.is_dir() && !m.is_symlink() => {}
        _ => {
            let _ = std::fs::remove_dir_all(&target);
            return Err(Error::rejected(format!(
                "{} was moved or replaced during install — refusing",
                target.display()
            )));
        }
    }
    let rollback = |keep_record: bool| {
        let _ = std::fs::remove_dir_all(&target);
        if !keep_record {
            let _ = std::fs::remove_file(&record_path);
        }
    };
    if let Err(e) = copy_verified(&files, &target) {
        rollback(false);
        return Err(e);
    }
    let now = crate::issue::time::iso(crate::issue::time::now_epoch());
    let record = Record {
        schema: 1,
        app: name.clone(),
        install_id: mint_install_id(),
        source: src.clone(),
        bindings: BTreeMap::new(),
        team: BTreeMap::new(),
        installed_at: now,
        installed_by: write::actor_who(actor, None),
        updated_at: None,
        removed: None,
        restore_after: None,
        purge_after: None,
        catalogue: None,
    };
    if let Err(e) = write_record(&record_path, &record) {
        rollback(false);
        return Err(e);
    }
    let label = match &src {
        Source::Path { path } => format!("path {path}"),
        Source::Git { url, sha, .. } => format!("git {url} @ {}", &sha[..12]),
        Source::Builtin { id, .. } => format!("builtin {id}"),
    };
    let foreign = match write::commit(
        pm,
        &[target.clone(), record_path.clone()],
        &format!("{project_key}/{DIR}/{name}: app installed ({label})"),
        &[],
        actor,
    ) {
        Ok(foreign) => foreign,
        Err(e) => {
            rollback(false);
            return Err(e);
        }
    };
    let digest = digest(&pm.dir, project_key, &name)?;
    let mut out = json!({
        "project": project_key,
        "name": name,
        "path": target,
        "title": manifest.title,
        "version": manifest.version,
        "connections": manifest.connections,
        "workflows": files.iter().filter_map(|(rel, _)| rel
            .strip_prefix("workflows/").and_then(|n| n.strip_suffix(".md"))
            .map(str::to_string)).collect::<Vec<_>>(),
        "digest": digest,
        "install_id": record.install_id,
        "approved": false,
        "note": "unapproved — nothing in the app runs until the operator's \
                 `cadence app approve`",
        "source": serde_json::to_value(&src).unwrap_or(Value::Null),
        "committed": true,
        "notes": notes,
    });
    if !secret_warnings.is_empty() {
        out["secret_warnings"] = crate::secret::warnings_json(&secret_warnings);
    }
    write::attach_foreign(&mut out, &foreign);
    Ok(out)
}

/// The diff `app update` prints — `added`/`removed`/`changed` rel-paths
/// plus a unified `patch` (`git diff --no-index`, `<app>` as both roots)
/// capped at 64 KiB.
fn diff_report(name: &str, old_dir: &Path, new_files: &[(String, String)]) -> Result<Value> {
    let old: BTreeMap<String, String> = bundle_files(old_dir)?
        .into_iter()
        .filter_map(|(rel, path)| std::fs::read_to_string(&path).ok().map(|t| (rel, t)))
        .collect();
    let new: BTreeMap<String, String> = new_files.iter().cloned().collect();
    let added: Vec<&String> = new.keys().filter(|k| !old.contains_key(*k)).collect();
    let removed: Vec<&String> = old.keys().filter(|k| !new.contains_key(*k)).collect();
    let changed: Vec<&String> = new
        .iter()
        .filter(|(k, v)| old.get(*k).is_some_and(|o| o != *v))
        .map(|(k, _)| k)
        .collect();
    let tmp = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let (old_root, new_root) = (tmp.path().join("old"), tmp.path().join("new"));
    for (rel, text) in &old {
        let to = old_root.join(rel);
        std::fs::create_dir_all(to.parent().unwrap())?;
        std::fs::write(to, text)?;
    }
    for (rel, text) in &new {
        let to = new_root.join(rel);
        std::fs::create_dir_all(to.parent().unwrap())?;
        std::fs::write(to, text)?;
    }
    let out = crate::reaper::output(
        std::process::Command::new("git")
            .arg("-C")
            .arg(tmp.path())
            .args(["diff", "--no-index", "--", "old", "new"]),
    )?;
    // --no-index exits 1 on differences, 2+ on a real failure.
    if !matches!(out.status.code(), Some(0) | Some(1)) {
        return Err(Error::internal(format!(
            "git diff --no-index failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let mut patch = String::from_utf8_lossy(&out.stdout).to_string();
    patch = patch.replace("a/old/", &format!("a/{name}/"));
    patch = patch.replace("b/new/", &format!("b/{name}/"));
    const CAP: usize = 64 * 1024;
    if patch.len() > CAP {
        let mut cap = CAP;
        while !patch.is_char_boundary(cap) {
            cap -= 1;
        }
        patch.truncate(cap);
        patch.push_str("\n… patch truncated at 64 KiB");
    }
    Ok(json!({
        "added": added,
        "removed": removed,
        "changed": changed,
        "patch": patch,
    }))
}

/// `cadence app update <app> [path|git-url] --project <key>` — replace
/// the installed bundle from the recorded (or a given) source, after
/// the same verification install runs. Prints the diff; bindings that
/// still name declared slots survive, the rest are dropped (named in
/// the output). Any structural change — a slot, a binding carried over
/// or not, a workflow gate key, a guide/rubric/template byte — changes
/// the digest, which is what re-requires approval: nothing extra to
/// revoke.
pub fn update(
    pm: &Pm,
    project_key: &str,
    name: &str,
    source_arg: Option<&str>,
    state_dir: &Path,
    actor: &str,
) -> Result<Value> {
    model::check_key(project_key)?;
    check_name(name, "app name")?;
    let dir = app_dir(&pm.dir, project_key, name)?;
    let record = read_record(&pm.dir, project_key, name)?;
    let old_digest = digest(&pm.dir, project_key, name)?;
    let old_version = read_manifest(&pm.dir, project_key, name)
        .map(|m| m.version)
        .unwrap_or_default();
    let (src_dir, src, _tmp) = match source_arg {
        Some(arg) => resolve_source(arg)?,
        None => match &record.source {
            Source::Path { path } => resolve_source(path)?,
            Source::Git { url, .. } => resolve_source(url)?,
            Source::Builtin { .. } => {
                return Err(Error::rejected(
                    "a built-in app updates from the catalog's Check update, not a CLI path",
                ))
            }
        },
    };
    if src_dir.starts_with(pm.dir.canonicalize().unwrap_or_else(|_| pm.dir.clone())) {
        return Err(Error::rejected(format!(
            "app source {} is inside the tracker — update from outside it",
            src_dir.display()
        )));
    }
    let daemon_agents = daemon_aliases(state_dir);
    let (agents, agent_sources) =
        workflow::known_agents(&pm.dir, Some(project_key), &daemon_agents);
    let Validated {
        manifest,
        files,
        secret_warnings,
        notes,
        ..
    } = validate(&src_dir, &agents, &agent_sources)?;
    if manifest.app != name {
        return Err(Error::rejected(format!(
            "the bundle names app '{}' — `app update {name}` replaces '{name}' \
             only; install '{}' separately",
            manifest.app, manifest.app
        )));
    }
    let diff = diff_report(name, &dir, &files)?;
    // Slot bindings carry over only where the new manifest still
    // declares the slot; dropped ones are named, not silently kept.
    let mut bindings = record.bindings.clone();
    let dropped: Vec<String> = bindings
        .keys()
        .filter(|k| !manifest.connections.iter().any(|s| s == *k))
        .cloned()
        .collect();
    for slot in &dropped {
        bindings.remove(slot);
    }
    let _lock = pm.lock()?;
    let _legacy = pm.begin_legacy_write()?;
    // Replace: the dir is our own verified layout — remove the files
    // the diff says are gone, then write the new set. A failure mid-way
    // leaves a partially-updated dir that fails digest — unusable until
    // the operator re-runs update or remove, never silently approved.
    for rel in diff["removed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str())
    {
        let _ = std::fs::remove_file(dir.join(rel));
    }
    // A top dir the update emptied is removed too — an empty rubrics/
    // is lint-clean but dead weight.
    for top in TOP_DIRS {
        let sub = dir.join(top);
        if sub.is_dir()
            && std::fs::read_dir(&sub)
                .map(|mut e| e.next().is_none())
                .unwrap_or(false)
            && !files
                .iter()
                .any(|(rel, _)| rel.starts_with(&format!("{top}/")))
        {
            let _ = std::fs::remove_dir(&sub);
        }
    }
    copy_verified(&files, &dir)?;
    let mut record = record;
    record.source = src;
    record.bindings = bindings;
    // A legacy record has no id. Mint once here so later updates keep
    // it; an approval that predates install ids still does not match.
    if record.install_id.is_empty() {
        record.install_id = mint_install_id();
    }
    record.updated_at = Some(crate::issue::time::iso(crate::issue::time::now_epoch()));
    let record_path = record_file(&pm.dir, project_key, name)?;
    write_record(&record_path, &record)?;
    let label = match &record.source {
        Source::Path { path } => format!("path {path}"),
        Source::Git { url, sha, .. } => format!("git {url} @ {}", &sha[..12]),
        Source::Builtin { id, .. } => format!("builtin {id}"),
    };
    let foreign = write::commit(
        pm,
        &[dir.clone(), record_path],
        &format!("{project_key}/{DIR}/{name}: app updated ({label})"),
        &[],
        actor,
    )?;
    let digest = digest(&pm.dir, project_key, name)?;
    let approvals = fetch_approvals(state_dir);
    let approved = approved(
        project_key,
        name,
        &digest,
        &record.install_id,
        approvals.as_ref(),
    );
    let mut out = json!({
        "project": project_key,
        "name": name,
        "version": {"from": old_version, "to": manifest.version},
        "diff": diff,
        "dropped_bindings": dropped,
        "digest": digest,
        "approved": approved,
        "gate_changed": old_digest != digest,
        "committed": true,
        "notes": notes,
    });
    if old_digest != digest {
        out["unapproved"] = json!(
            "structural change — `cadence app approve {name} --project {project_key}` \
             before anything in the app runs"
        );
    }
    if !secret_warnings.is_empty() {
        out["secret_warnings"] = crate::secret::warnings_json(&secret_warnings);
    }
    write::attach_foreign(&mut out, &foreign);
    Ok(out)
}

/// Epic ids of plans a `plan propose --workflow <name>/…` created that
/// are still open — `state` not `rejected` and the epic not
/// done/dropped. The tracker provenance (`plan.workflow`) is the record;
/// the daemon's `plan_proposed` events are the fallback for epics whose
/// frontmatter lost the field to an older binary's rewrite.
fn open_plan_epics(pm_dir: &Path, project_key: &str, name: &str, state_dir: &Path) -> Vec<String> {
    let mut open: Vec<String> = Vec::new();
    let is_open = |front: &model::Front| -> bool {
        let Some(plan) = &front.plan else {
            return false;
        };
        plan.state != "rejected" && !matches!(front.status.as_str(), "done" | "dropped")
    };
    // `<app>/<wf>` only — a stored workflow that happens to share the
    // app's name (`plan.workflow = "studio"`, no slash) is not its plan.
    let from_app = |wf: &str| split_ref(wf).is_some_and(|(app, _)| app == name);
    if let Ok(issues) = board::load_all(pm_dir, Some(project_key)) {
        for issue in &issues {
            if let Some(wf) = issue
                .front
                .plan
                .as_ref()
                .and_then(|p| p.workflow.as_deref())
            {
                if from_app(wf) && is_open(&issue.front) {
                    open.push(issue.front.id.clone());
                }
            }
        }
    }
    // Fallback provenance: `plan_proposed` payloads carry `app`.
    let db = state_dir.join("cadence.sqlite3");
    if db.exists() {
        if let Ok(conn) = crate::store::open_read_only(&db) {
            if let Ok(mut stmt) =
                conn.prepare("SELECT payload FROM events WHERE alias=? AND kind=? ORDER BY seq")
            {
                if let Ok(rows) = stmt.query_map(
                    rusqlite::params![crate::store::Store::DAEMON_STREAM, "plan_proposed"],
                    |r| r.get::<_, String>(0),
                ) {
                    for raw in rows.flatten() {
                        let Ok(payload) = serde_json::from_str::<Value>(&raw) else {
                            continue;
                        };
                        if payload["app"].as_str() != Some(name)
                            || payload["project"].as_str() != Some(project_key)
                        {
                            continue;
                        }
                        let Some(epic) = payload["epic"].as_str() else {
                            continue;
                        };
                        if model::check_id(epic).is_err() || open.iter().any(|id| id == epic) {
                            continue;
                        }
                        // Only an epic that still exists and is still
                        // open blocks removal.
                        if let Ok((front, _)) = parse::parse_issue(
                            &std::fs::read_to_string(
                                pm_dir.join(project_key).join(epic).join("issue.md"),
                            )
                            .unwrap_or_default(),
                        ) {
                            if is_open(&front) {
                                open.push(epic.to_string());
                            }
                        }
                    }
                }
            }
        }
    }
    open.sort();
    open.dedup();
    open
}

/// The agents holding a grant this app's approval derived, read from
/// the daemon's store read-only (CAD-577). Empty when there is no
/// store yet — no daemon, no derived grant. A store that exists but
/// cannot be read refuses: "no holders" would let removal delete the
/// folder and leave the grant behind.
fn derived_grant_holders(project_key: &str, name: &str, state_dir: &Path) -> Result<Vec<String>> {
    let db = state_dir.join("cadence.sqlite3");
    if !db.exists() {
        return Ok(Vec::new());
    }
    let refuse = |why: String| {
        Error::rejected(format!(
            "app '{name}' cannot be removed — its derived grants could not be read \
             ({why}). Fix the store, or revoke first (`cadence app revoke {name} \
             --project {project_key}`)"
        ))
    };
    let conn = crate::store::open_read_only(&db).map_err(|e| refuse(e.to_string()))?;
    let mut stmt = conn
        .prepare("SELECT DISTINCT agent FROM app_grants WHERE app=? ORDER BY agent")
        .map_err(|e| refuse(e.to_string()))?;
    let key = approval_key(project_key, name);
    let rows = stmt
        .query_map(rusqlite::params![key], |r| r.get::<_, String>(0))
        .map_err(|e| refuse(e.to_string()))?;
    let mut holders = Vec::new();
    for row in rows {
        holders.push(row.map_err(|e| refuse(e.to_string()))?);
    }
    Ok(holders)
}

/// Withdraw the approval and its derived grants before the folder goes
/// (CAD-577). The caller holds the tracker write lock across this read,
/// the side write, and the folder delete — tracker lock, then sqlite,
/// the same order as approve. A missing store means there is nothing to
/// revoke. The withdrawal is by `install_id` and happens even when the
/// approval derived no grant rows — an empty holder list used to leave
/// the approval in place. If the store exists but cannot be read,
/// removal refuses.
fn revoke_derived_on_remove(
    project_key: &str,
    name: &str,
    install_id: &str,
    state_dir: &Path,
    actor: &str,
) -> Result<()> {
    let db = state_dir.join("cadence.sqlite3");
    if !db.exists() {
        return Ok(());
    }
    // Fail closed: a store that exists but cannot be read is not "no
    // holders". The read runs even when it returns an empty list.
    let holders = derived_grant_holders(project_key, name, state_dir)?;
    let refuse = |why: &str| {
        let what = if holders.is_empty() {
            "its approval".to_string()
        } else {
            format!("the grants its approval derived ({})", holders.join(", "))
        };
        Error::rejected(format!(
            "app '{name}' still holds {what} — revoke them first \
             (`cadence app revoke {name} --project {project_key}`): {why}"
        ))
    };
    let store = crate::store::Store::open_side(&db).map_err(|e| refuse(&e.to_string()))?;
    let by = if actor.is_empty() { "cli" } else { actor };
    let payload = json!({
        "project": project_key,
        "name": name,
        "install_id": install_id,
        "digest": Value::Null,
        "revoked": true,
        "by": by,
        "at": crate::issue::time::iso(crate::issue::time::now_epoch()),
        "reason": "removed",
    });
    store
        .app_revoke_with_record(payload, &approval_key(project_key, name), by)
        .map_err(|e| refuse(&e.to_string()))?;
    Ok(())
}

/// `cadence app remove <app> --project <key>` — delete the content
/// folder and its install record in one tracker commit. Refuses while a
/// plan proposed from the app is still open — an open plan's tickets
/// keep their provenance readable. Revokes the approval's derived
/// grants first (CAD-577): deleting the folder is a tracker write the
/// daemon does not see, so the grants are withdrawn here, on a side
/// connection that does not run restart recovery. The tracker write
/// lock is taken before that read and held through the folder delete,
/// so an approve already inside the lock cannot commit a grant afterwards.
pub fn remove(
    pm: &Pm,
    project_key: &str,
    name: &str,
    state_dir: &Path,
    actor: &str,
) -> Result<Value> {
    model::check_key(project_key)?;
    let dir = app_dir(&pm.dir, project_key, name)?;
    let record_path = record_file(&pm.dir, project_key, name)?;
    let open = open_plan_epics(&pm.dir, project_key, name, state_dir);
    if !open.is_empty() {
        return Err(Error::rejected(format!(
            "app '{name}' has open plans ({}) — decide or finish them first \
             (`cadence plan ls --project {project_key}`)",
            open.join(", ")
        )));
    }
    // Before the holder read, and held through the revoke and the
    // folder delete. Approve takes this lock and then writes sqlite;
    // reading holders first lets that approve commit into the gap.
    let _lock = pm.lock()?;
    let _legacy = pm.begin_legacy_write()?;
    let install_id = current_install_id(&pm.dir, project_key, name);
    revoke_derived_on_remove(project_key, name, &install_id, state_dir, actor)?;
    std::fs::remove_dir_all(&dir)?;
    if record_path.exists() {
        std::fs::remove_file(&record_path)?;
    }
    let foreign = write::commit(
        pm,
        &[dir, record_path],
        &format!("{project_key}/{DIR}/{name}: app removed"),
        &[],
        actor,
    )?;
    let mut out = json!({
        "project": project_key,
        "name": name,
        "removed": true,
        "committed": true,
    });
    write::attach_foreign(&mut out, &foreign);
    Ok(out)
}

/// `cadence app set <app> <slot>=<connection> […] --project <key>` —
/// record slot bindings in the install record; `<slot>=` unbinds
/// explicitly (neither bound nor defaulted — `doctor` reports it). A
/// slot the manifest does not declare refuses; a connection name the
/// daemon does not register lands with a warning (it may not exist yet
/// — `doctor` reports it as unknown). Because bindings are in the gate
/// digest, every `set` re-gates the app.
pub fn set(
    pm: &Pm,
    project_key: &str,
    name: &str,
    bindings: &[String],
    state_dir: &Path,
    actor: &str,
) -> Result<Value> {
    if bindings.is_empty() {
        return Err(Error::rejected(
            "app set needs <slot>=<connection> — `cadence app show` lists the slots",
        ));
    }
    model::check_key(project_key)?;
    let _ = app_dir(&pm.dir, project_key, name)?;
    let manifest = read_manifest(&pm.dir, project_key, name)?;
    let mut record = read_record(&pm.dir, project_key, name)?;
    let known = known_connections(state_dir);
    let mut warnings = Vec::new();
    for binding in bindings {
        let Some((slot, conn)) = binding.split_once('=') else {
            return Err(Error::rejected(format!(
                "app set takes <slot>=<connection> — got '{binding}'"
            )));
        };
        check_name(slot, "connection slot")?;
        if !manifest.connections.iter().any(|s| s == slot) {
            return Err(Error::rejected(format!(
                "app '{name}' declares no slot '{slot}' — `needs.connections` has: {}",
                if manifest.connections.is_empty() {
                    "none".to_string()
                } else {
                    manifest.connections.join(", ")
                }
            )));
        }
        if conn.is_empty() {
            record.bindings.insert(slot.to_string(), None);
            continue;
        }
        crate::proto::identifier(conn, "connection name")?;
        if let Some(known) = &known {
            if !known.contains(conn) {
                warnings.push(format!(
                    "connection '{conn}' is not registered — the daemon knows: {}; \
                     `cadence doctor` reports slots bound to connections that do \
                     not exist",
                    known.iter().cloned().collect::<Vec<_>>().join(", ")
                ));
            }
        }
        record
            .bindings
            .insert(slot.to_string(), Some(conn.to_string()));
    }
    let _lock = pm.lock()?;
    let _legacy = pm.begin_legacy_write()?;
    let record_path = record_file(&pm.dir, project_key, name)?;
    write_record(&record_path, &record)?;
    let foreign = write::commit(
        pm,
        &[record_path],
        &format!("{project_key}/{DIR}/{name}: connection bindings set"),
        &[],
        actor,
    )?;
    let digest = digest(&pm.dir, project_key, name)?;
    let approvals = fetch_approvals(state_dir);
    let effective: Map<String, Value> = manifest
        .connections
        .iter()
        .map(|slot| {
            (
                slot.clone(),
                record.binding(slot).map_or(Value::Null, |c| json!(c)),
            )
        })
        .collect();
    let mut out = json!({
        "project": project_key,
        "name": name,
        "bindings": effective,
        "digest": digest,
        "approved": approved(
            project_key,
            name,
            &digest,
            &record.install_id,
            approvals.as_ref(),
        ),
        "committed": true,
        "warnings": warnings,
    });
    write::attach_foreign(&mut out, &foreign);
    Ok(out)
}

/// `cadence app set-team <app> --role <input>=<agent> … --project <key>`
/// (CAD-577) — record the app's default team: one agent alias per
/// workflow input role. The team lives with the install record and is
/// NOT part of the gate digest, so setting it never re-requires
/// approval. Each role must be an input some workflow's step names as
/// its agent (the team inputs the drawer fills); each agent must be a
/// registered alias. An empty `--role <input>=` clears that role.
/// Operator-only at the daemon (the board relays it through
/// `operator_connection`); this function itself is the write.
pub fn set_team(
    pm: &Pm,
    project_key: &str,
    name: &str,
    roles: &[String],
    state_dir: &Path,
    actor: &str,
) -> Result<Value> {
    if roles.is_empty() {
        return Err(Error::rejected(
            "app set-team needs <input>=<agent> — `cadence app show` lists the roles",
        ));
    }
    model::check_key(project_key)?;
    let _ = app_dir(&pm.dir, project_key, name)?;
    let mut record = read_record(&pm.dir, project_key, name)?;
    let roles_declared = team_roles(&pm.dir, project_key, name)?;
    let known = daemon_aliases(state_dir);
    let known: Option<HashSet<String>> = if known.is_empty() {
        None
    } else {
        Some(known.into_iter().collect())
    };
    for role in roles {
        let Some((input, agent)) = role.split_once('=') else {
            return Err(Error::rejected(format!(
                "app set-team takes <input>=<agent> — got '{role}'"
            )));
        };
        if !roles_declared.iter().any(|r| r == input) {
            return Err(Error::rejected(format!(
                "app '{name}' has no team role '{input}' — its workflows name: {}",
                if roles_declared.is_empty() {
                    "none".to_string()
                } else {
                    roles_declared.join(", ")
                }
            )));
        }
        if agent.is_empty() {
            record.team.remove(input);
            continue;
        }
        crate::proto::identifier(agent, "agent alias")?;
        if let Some(known) = &known {
            if !known.contains(agent) {
                return Err(Error::rejected(format!(
                    "agent '{agent}' is not registered — `cadence agent list` lists them"
                )));
            }
        }
        record.team.insert(input.to_string(), agent.to_string());
    }
    let _lock = pm.lock()?;
    let _legacy = pm.begin_legacy_write()?;
    let record_path = record_file(&pm.dir, project_key, name)?;
    write_record(&record_path, &record)?;
    let foreign = write::commit(
        pm,
        &[record_path],
        &format!("{project_key}/{DIR}/{name}: default team set"),
        &[],
        actor,
    )?;
    let mut out = json!({
        "project": project_key,
        "name": name,
        "team": record.team,
        "committed": true,
    });
    write::attach_foreign(&mut out, &foreign);
    Ok(out)
}

/// The team roles an app's workflows declare: every input some step
/// names as its `agent:` (the same set the board's drawer fills by
/// role). Sorted, deterministic. Public so the daemon's "Add worker"
/// can check the role it is asked to fill (CAD-577).
pub fn team_roles(pm_dir: &Path, project_key: &str, name: &str) -> Result<Vec<String>> {
    let dir = app_dir(pm_dir, project_key, name)?;
    let mut roles: Vec<String> = Vec::new();
    for (rel, path) in bundle_files(&dir)? {
        let Some(_wf) = rel
            .strip_prefix("workflows/")
            .and_then(|n| n.strip_suffix(".md"))
        else {
            continue;
        };
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let Ok(tpl) = workflow::parse_template(&text) else {
            continue;
        };
        let declared: HashSet<&String> = tpl.inputs.keys().collect();
        let (_, body) = parse::split_front(&text).unwrap_or(("", ""));
        for meta in workflow::ticket_meta(body).unwrap_or_default() {
            for (key, value) in meta {
                if key != "agent" {
                    continue;
                }
                // The role is the input name whether the step names it
                // literally or as `{{role}}`.
                let role = value
                    .trim()
                    .strip_prefix("{{")
                    .and_then(|v| v.strip_suffix("}}"))
                    .map(str::trim)
                    .unwrap_or(value.trim());
                if declared.contains(&role.to_string()) && !roles.contains(&role.to_string()) {
                    roles.push(role.to_string());
                }
            }
        }
    }
    roles.sort();
    Ok(roles)
}

/// One derived grant the app's approval records: `agent` may call
/// `platform`/`account` at `scopes` (CAD-577). The scope is the slot
/// name — the local adapter's `publish` tool declares exactly that
/// scope — so a grant can never exceed what a step declared.
#[derive(Clone, Debug, PartialEq)]
pub struct DerivedGrant {
    pub agent: String,
    pub platform: String,
    pub account: String,
    pub scopes: Vec<String>,
}

/// The grants an app's approval derives (CAD-577): for every workflow
/// step that declares `uses: <slot>` and an `agent: {{role}}`, the
/// agent the app's default team assigns to that role gets the slot's
/// scope on the slot's bound connection. The operator sets the team
/// (an operator-only write), so an agent can never widen its own grant
/// by naming itself at propose. A slot with no effective binding, or a
/// role with no team entry, derives nothing — a grant never names a
/// connection the operator did not choose.
pub fn derive_grants(pm_dir: &Path, project_key: &str, name: &str) -> Result<Vec<DerivedGrant>> {
    let dir = app_dir(pm_dir, project_key, name)?;
    let record = read_record(pm_dir, project_key, name)?;
    let manifest = read_manifest(pm_dir, project_key, name)?;
    let mut out: Vec<DerivedGrant> = Vec::new();
    for (rel, path) in bundle_files(&dir)? {
        if rel
            .strip_prefix("workflows/")
            .and_then(|n| n.strip_suffix(".md"))
            .is_none()
        {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let Ok((_, body)) = parse::split_front(&text) else {
            continue;
        };
        let Ok(metas) = workflow::ticket_meta(body) else {
            continue;
        };
        for meta in metas {
            let mut role: Option<String> = None;
            let mut slots: Vec<String> = Vec::new();
            for (key, value) in meta {
                match key.as_str() {
                    "agent" => {
                        // The role placeholder `{{role}}` names an input;
                        // a literal alias is the app's own fixed choice.
                        let inner = value
                            .trim()
                            .strip_prefix("{{")
                            .and_then(|v| v.strip_suffix("}}"))
                            .map(str::trim)
                            .map(str::to_string);
                        role = inner.or(Some(value));
                    }
                    "uses" => {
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
                    _ => {}
                }
            }
            let Some(role) = role else { continue };
            // The agent the team assigns to this role — the operator's
            // choice, never a proposer input. A literal alias the
            // template hard-codes is used as-is (the app author's own
            // reviewed choice).
            let agent = if workflow::parse_template(&text)
                .ok()
                .is_some_and(|t| t.inputs.contains_key(&role))
            {
                match record.team.get(&role) {
                    Some(a) => a.clone(),
                    None => continue,
                }
            } else {
                role.clone()
            };
            for slot in &slots {
                if !manifest.connections.iter().any(|s| s == slot) {
                    continue;
                }
                let Some(conn) = record.binding(slot) else {
                    continue;
                };
                // CAD-577 derives grants for the built-in `local`
                // connection (account `local`). The generic
                // connection→account mapping lands with CAD-585; until
                // then a slot bound to any other connection derives no
                // grant rather than guessing an account.
                if conn != crate::platform::local::PLATFORM {
                    continue;
                }
                match out
                    .iter_mut()
                    .find(|g| g.agent == agent && g.platform == conn)
                {
                    Some(g) => {
                        if !g.scopes.contains(slot) {
                            g.scopes.push(slot.clone());
                        }
                    }
                    None => out.push(DerivedGrant {
                        agent: agent.clone(),
                        platform: conn.to_string(),
                        account: crate::platform::BUILTIN_LOCAL_ACCOUNT.to_string(),
                        scopes: vec![slot.clone()],
                    }),
                }
            }
        }
    }
    out.sort_by(|a, b| (&a.agent, &a.platform).cmp(&(&b.agent, &b.platform)));
    for g in &mut out {
        g.scopes.sort();
        g.scopes.dedup();
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
