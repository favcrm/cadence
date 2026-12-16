//! Operator-owned workspace installation transport. Execution is deliberately absent.
use super::catalogue::{authorize, resolve_provenance, Provenance};
pub(crate) use super::catalogue::{CatalogueClaim, CatalogueDirectory};
use super::*;
use crate::issue::{app, app_view, workflow, write};
use cadence_core::app_compat;
use serde_json::{json, Value};
use std::cell::Cell;

mod check;
mod runtime_guard;
mod upgrade_ops;

pub use check::{check_offline, inspect_offline, install_check};
#[cfg(test)]
use check::{CHECK_CONTENT, CHECK_INVENTORY, CHECK_SOURCE, CHECK_TRANSPORT};
use upgrade_ops::apply;
pub use upgrade_ops::{recover, upgrade, upgrade_check, upgrade_recover, upgrade_with_outcome};

use runtime_guard::builtin_bundle;
#[cfg(test)]
use runtime_guard::read_seam;
pub use runtime_guard::{
    install_builtin_guarded, remove_guarded, remove_preview, restore_guarded, update_check,
    with_completed_bundle_snapshot, with_runtime_read, with_runtime_snapshot,
    with_runtime_snapshot_pair,
};

/// Only this source-owned marker proves a request failed before its first
/// authoritative mutation. A transport status or an error string cannot do so.
#[doc(hidden)]
pub fn hosted_mutation_outcome(
    result: Result<Value>,
    mutation_started: bool,
    operation_id: Option<&str>,
    operation: &str,
) -> Result<Value> {
    match (result, operation_id) {
        (Err(_), Some(id)) if !mutation_started => Ok(json!({
            "version": "hosted-app-mutation.v1",
            "operation_id": id,
            "operation": operation,
            "outcome": "refused",
            "mutation": "not_started",
            "code": "native_precondition_refused"
        })),
        (result, _) => result,
    }
}

/// CAD-1194: the install-check source form that names a host built-in.
const BUILTIN_SOURCE_PREFIX: &str = "builtin:";
const INSTALL_PENDING: &str = ".apps/install-pending.yaml";
const UPGRADE_PENDING: &str = ".apps/upgrade-pending.yaml";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[doc(hidden)]
pub struct UpgradeJournal {
    schema: u32,
    id: InstallationId,
    request_id: String,
    source: String,
    expected_digest: String,
    expected_generation: String,
    expected_new_digest: String,
    before_catalog: String,
    after_catalog: String,
    before_record: String,
    after_record: String,
    files: BTreeMap<String, String>,
    /// CAD-1140: for every configured binding whose slot declaration is
    /// byte-identical between the old and new bundles, the exact receipt
    /// (`binding id -> config`) the preflight read, each pinned to the
    /// replaced bundle digest. Apply re-verifies that pin and the delivery
    /// callback rewrites only `bundle_digest`, under CAS, in the upgrade's
    /// one store transaction. `default` so a retained journal staged before
    /// this field existed still decodes — it carries nothing.
    #[serde(default)]
    pub(crate) bindings: BTreeMap<String, Value>,
    /// Catalogue locator written into the new record. Absence with
    /// `catalogue_manual` false is a non-catalogue upgrade. Absence with
    /// `catalogue_manual` true is an explicit clear.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    catalogue: Option<app::CatalogueOrigin>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    catalogue_manual: bool,
    diff: Value,
    compatibility: Value,
}

impl UpgradeJournal {
    /// The digest the upgrade published — the target every journaled
    /// carry receipt is re-pinned to. Accessor: the journal is opaque
    /// outside this module.
    pub fn new_digest(&self) -> &str {
        &self.expected_new_digest
    }

    /// Carry receipts staged by this upgrade, rechecked by the delivery CAS.
    pub fn bindings(&self) -> &BTreeMap<String, Value> {
        &self.bindings
    }
}

fn journal_catalogue_matches(journal: &UpgradeJournal, claim: &CatalogueClaim) -> bool {
    match claim {
        CatalogueClaim::Absent => journal.catalogue.is_none() && !journal.catalogue_manual,
        CatalogueClaim::Manual => journal.catalogue.is_none() && journal.catalogue_manual,
        CatalogueClaim::Locator(locator) => {
            journal.catalogue.as_ref() == Some(locator) && !journal.catalogue_manual
        }
    }
}

fn catalogue_decision(
    existing: Option<&app::CatalogueOrigin>,
    claim: &CatalogueClaim,
    updating: bool,
    old_version: Option<&str>,
    new_manifest: &app::Manifest,
    new_digest: &str,
    directory: CatalogueDirectory<'_>,
) -> Result<Provenance> {
    let decision = resolve_provenance(
        existing,
        claim,
        updating,
        old_version,
        &new_manifest.version,
        new_digest,
    )?;
    if let Some(origin) = &decision.origin {
        authorize(
            directory,
            origin,
            &new_manifest.app,
            &new_manifest.version,
            new_digest,
        )?;
    }
    Ok(decision)
}

fn upgrade_journal_path(id: &InstallationId, request: &str) -> PathBuf {
    Path::new(".apps/upgrade-journals")
        .join(&**id)
        .join(format!("{request}.yaml"))
}

/// CAD-1140: every journaled carry receipt is an object still pinned to
/// the bundle the upgrade replaces. The daemon preflight already proved
/// the slot declarations identical; this check is the journal's own
/// invariant so a forged or tampered journal cannot smuggle a receipt
/// bound to anything but the old digest. The store-side carry then
/// re-proves each row under CAS and rewrites only `bundle_digest`.
fn upgrade_bindings_valid(bindings: &BTreeMap<String, Value>, old_digest: &str) -> bool {
    bindings
        .values()
        .all(|config| config["bundle_digest"].as_str() == Some(old_digest))
}

/// The journaled carry set is consistent: each receipt is an object whose
/// `install_id` and `context.install_id` (when scoped) name this
/// installation, and whose `workspace_id` is the workspace the new record
/// keeps. Called from both the fresh-upgrade path and recovery so a
/// tampered journal fails the same way.
fn deliverable_bindings(journal: &UpgradeJournal, install: &InstallationId) -> bool {
    journal.bindings.values().all(|config| {
        config.is_object()
            && config["install_id"].as_str() == Some(&**install)
            && config
                .get("context")
                .is_none_or(|c| c.is_null() || c["install_id"].as_str() == Some(&**install))
    })
}

fn structural_diff(old: &BTreeMap<String, String>, new: &BTreeMap<String, String>) -> Value {
    let added: Vec<_> = new.keys().filter(|name| !old.contains_key(*name)).collect();
    let removed: Vec<_> = old.keys().filter(|name| !new.contains_key(*name)).collect();
    let changed: Vec<_> = new
        .iter()
        .filter_map(|(name, text)| old.get(name).filter(|before| *before != text).map(|_| name))
        .collect();
    json!({"added":added,"removed":removed,"changed":changed})
}

/// Compare declarations, never configured connections or credentials.
fn declared_access_changes(old: Option<&app::Manifest>, new: &app::Manifest) -> Value {
    let old_connections = old.map_or(&[][..], |manifest| manifest.connections.as_slice());
    let mut capabilities = serde_json::Map::new();
    for (slot, declaration) in &new.capabilities {
        let before = old.and_then(|manifest| manifest.capabilities.get(slot));
        if before != Some(declaration) {
            capabilities.insert(
                slot.clone(),
                json!({"before": before, "after": declaration}),
            );
        }
    }
    if let Some(old) = old {
        for (slot, declaration) in &old.capabilities {
            if !new.capabilities.contains_key(slot) {
                capabilities.insert(slot.clone(), json!({"before": declaration, "after": null}));
            }
        }
    }
    let added = new
        .connections
        .iter()
        .filter(|slot| !old_connections.contains(slot))
        .map(|slot| Value::String(slot.clone()))
        .collect();
    let removed = old_connections
        .iter()
        .filter(|slot| !new.connections.contains(slot))
        .map(|slot| Value::String(slot.clone()))
        .collect();
    let connections = serde_json::Map::from_iter([
        ("added".into(), Value::Array(added)),
        ("removed".into(), Value::Array(removed)),
    ]);
    Value::Object(serde_json::Map::from_iter([
        ("connections".into(), Value::Object(connections)),
        ("capabilities".into(), Value::Object(capabilities)),
    ]))
}

#[doc(hidden)]
pub struct UpgradeRequest<'a> {
    pub id: &'a str,
    pub source: &'a str,
    pub expected_digest: &'a str,
    pub expected_generation: &'a str,
    pub expected_new_digest: &'a str,
    pub request_id: &'a str,
    pub catalogue: &'a CatalogueClaim,
    pub directory: CatalogueDirectory<'a>,
}

fn committed_upgrade_repeat(
    pm: &Pm,
    root: &Root,
    catalog: &Catalog,
    id: &InstallationId,
    request: &UpgradeRequest<'_>,
    new_digest: Option<&str>,
) -> Result<Option<Value>> {
    let Some(text) = root.read(&upgrade_journal_path(id, request.request_id), JOURNAL_CAP)? else {
        return Ok(None);
    };
    let journal: UpgradeJournal = decode(&text)?;
    if &journal.id != id
        || request.id != &**id
        || journal.request_id != request.request_id
        || journal.source != request.source
        || journal.expected_digest != request.expected_digest
        || journal.expected_generation != request.expected_generation
        || journal.expected_new_digest != request.expected_new_digest
        || bundle_digest(&journal.files) != request.expected_new_digest
        || new_digest.is_some_and(|digest| bundle_digest(&journal.files) != digest)
        || !journal_catalogue_matches(&journal, request.catalogue)
    {
        return Err(Error::rejected(
            "upgrade request ID was reused for different material",
        ));
    }
    // The worktree can contain the after-catalog when Git delivery failed.
    // Only a journal present at HEAD proves that this request committed.
    let committed_journal = crate::reaper::output(
        std::process::Command::new("git")
            .arg("-C")
            .arg(&pm.dir)
            .arg("show")
            .arg(format!(
                "HEAD:{}",
                upgrade_journal_path(id, request.request_id).display()
            )),
    )?;
    if !committed_journal.status.success() || committed_journal.stdout != text.as_bytes() {
        return Err(Error::rejected("workspace upgrade is staged; use app catalog upgrade-recover with its installation ID and request ID"));
    }
    let before: Catalog = decode(&journal.before_catalog)?;
    let after: Catalog = decode(&journal.after_catalog)?;
    before.validate()?;
    after.validate()?;
    let old_entry = before
        .installations
        .get(id)
        .ok_or_else(|| Error::rejected("retained upgrade journal lacks the old installation"))?;
    let new_entry = after
        .installations
        .get(id)
        .ok_or_else(|| Error::rejected("retained upgrade journal lacks the new installation"))?;
    let old_record = record(&journal.before_record, &old_entry.app)?;
    let new_record = record(&journal.after_record, &new_entry.app)?;
    if journal.schema != 1
        || journal.files.is_empty()
        || journal.files.len() > 128
        || old_record.install_id != **id
        || new_record.install_id != **id
        || old_record.bindings != new_record.bindings
        || old_record.team != new_record.team
        || old_record.installed_at != new_record.installed_at
        || old_record.installed_by != new_record.installed_by
        || !upgrade_bindings_valid(&journal.bindings, &journal.expected_digest)
        || !journal
            .bindings
            .keys()
            .all(|id| crate::proto::identifier(id, "binding id").is_ok())
    {
        return Err(Error::rejected(
            "retained upgrade journal changes installation authority",
        ));
    }
    let mut changed = before.clone();
    changed.installations.insert(id.clone(), new_entry.clone());
    if changed != after
        || hash(&yaml(&before)?) != journal.expected_generation
        || old_entry.app != new_entry.app
        || old_entry.storage != Storage::Workspace
        || new_entry.storage != Storage::Workspace
        || old_entry.project.is_some()
        || new_entry.project.is_some()
        || new_entry.bundle_revision.as_deref()
            != Some(journal.expected_new_digest.trim_start_matches("sha256:"))
    {
        return Err(Error::rejected(
            "retained upgrade journal changes installation authority",
        ));
    }
    if catalog.installations.get(id) != Some(new_entry) {
        if required(root, Path::new(CATALOG), CATALOG_CAP)? == journal.before_catalog {
            return Err(Error::rejected("workspace upgrade is staged; use app catalog upgrade-recover with its installation ID and request ID"));
        }
        return Err(Error::rejected(
            "retained upgrade journal diverges from the published installation",
        ));
    }
    let (bundle, _) = new_entry.paths(id);
    if bundle_digest(&snapshot(root, &bundle, false)?) != journal.expected_new_digest {
        return Err(Error::rejected(
            "retained upgrade bundle differs from the committed digest",
        ));
    }
    let mut row = describe(root, catalog, id)?;
    row["committed"] = json!(true);
    row["idempotent"] = json!(true);
    row["structural_diff"] = journal.diff;
    row["compatibility"] = journal.compatibility;
    Ok(Some(row))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InstallJournal {
    schema: u32,
    id: InstallationId,
    before_catalog: Option<String>,
    after_catalog: String,
    record: String,
    files: BTreeMap<String, String>,
}

fn journal_path(id: &InstallationId) -> PathBuf {
    Path::new(".apps/install-journals").join(format!("{}.yaml", &**id))
}
/// CAD-1129: the bundle digest the explorer's catalog check and
/// update-check compute — `pub(crate)` so the daemon's explorer RPC
/// shares it.
#[doc(hidden)]
pub fn bundle_digest(files: &BTreeMap<String, String>) -> String {
    let mut digest = Sha256::new();
    for (name, body) in files {
        digest.update((name.len() as u64).to_be_bytes());
        digest.update(name.as_bytes());
        digest.update((body.len() as u64).to_be_bytes());
        digest.update(body.as_bytes());
    }
    format!("sha256:{:x}", digest.finalize())
}

/// Create `dir`'s parent chain under `root`, one validated prefix at a
/// time — `Root::mkdir` is descriptor-relative `mkdirat` and only makes a
/// leaf, so a nested member like `screens/<tag>/<leaf>` needs `screens/`
/// then `screens/<tag>/` created first. Each intermediate is itself
/// created through `Root::mkdir` (O_NOFOLLOW descriptor-relative), never
/// `create_dir_all` — a symlinked or non-dir prefix refuses at `dir()`.
fn mkdir_parents(root: &Root, dir: &Path) -> Result<()> {
    let mut cur = PathBuf::new();
    for part in dir.components() {
        let std::path::Component::Normal(_) = part else {
            continue;
        };
        cur.push(part);
        root.mkdir(&cur)?;
    }
    Ok(())
}

/// The shared lexical grammar is checked before path normalization can fold
/// distinct journaled member names onto the same filesystem entry.
fn member_path_ok(name: &str) -> bool {
    crate::issue::app::bundle_path_ok(name)
}

fn validate_source_transport(source: &str) -> Result<()> {
    if Path::new(source).is_absolute() {
        return Ok(());
    }
    let remote = source.contains("://") || source.starts_with("git@");
    let credential = source.contains('?')
        || source.contains('#')
        || source.contains('\n')
        || source.contains('\r');
    let userinfo = source
        .split_once("://")
        .and_then(|(_, rest)| rest.split('/').next())
        .and_then(|authority| authority.rsplit_once('@').map(|(user, _)| user));
    if remote
        && (credential
            || userinfo.is_some_and(|user| {
                source.starts_with("https://")
                    || source.starts_with("http://")
                    || user.contains(':')
            }))
    {
        return Err(Error::rejected("credential-bearing source URLs are refused; use a trusted credential-free repository URL or local checkout"));
    }
    if !source.starts_with("https://")
        && !source.starts_with("ssh://")
        && !source.starts_with("git@")
    {
        return Err(Error::rejected(
            "workspace Git sources admit plain HTTPS or SSH repository URLs",
        ));
    }
    Ok(())
}

fn upgrade_bundle(
    pm: &Pm,
    source: &str,
) -> Result<(BTreeMap<String, String>, app::Validated, app::Source)> {
    match source.strip_prefix(BUILTIN_SOURCE_PREFIX) {
        Some(catalog_id) => builtin_bundle(pm, catalog_id),
        None => resolved_bundle(pm, source),
    }
}

fn resolved_bundle(
    pm: &Pm,
    source: &str,
) -> Result<(BTreeMap<String, String>, app::Validated, app::Source)> {
    if !Path::new(source).is_absolute() && !source.contains("://") && !source.starts_with("git@") {
        return Err(Error::rejected(
            "workspace local source must be an absolute path",
        ));
    }
    validate_source_transport(source)?;
    let (source_dir, provenance, _temporary) = app::resolve_source(source)?;
    if source_dir.starts_with(pm.dir.canonicalize()?) {
        return Err(Error::rejected(
            "the tracker cannot be its own installation source",
        ));
    }
    let (agents, agent_sources) = workflow::known_agents(&pm.dir, None, &[]);
    let source_root = Root::open(&source_dir)?;
    let files = snapshot(&source_root, Path::new(""), true)?;
    let validated = app::validate_texts(
        files
            .iter()
            .map(|(name, text)| (name.clone(), text.clone()))
            .collect(),
        &agents,
        &agent_sources,
    )?;
    Ok((files, validated, provenance))
}

/// One immutable descriptor-relative snapshot for offline static previews.
/// Integrity-only previews still validate all known content, but observe rather
/// than enforce Native requirements. They grant no execution or admission.
pub(crate) fn snapshot_validated_local(
    source: &Path,
    integrity_only: bool,
) -> Result<(BTreeMap<String, String>, app::Validated)> {
    if source
        .symlink_metadata()
        .is_ok_and(|metadata| metadata.file_type().is_symlink())
    {
        return Err(Error::rejected(
            "app source is a symlink — an app is a real folder",
        ));
    }
    if !source.is_dir() {
        return Err(Error::rejected("app source must be a local directory"));
    }
    let dir = source
        .canonicalize()
        .map_err(|error| Error::rejected(format!("cannot resolve app source: {error}")))?;
    let root = Root::open(&dir)?;
    let files = snapshot(&root, Path::new(""), true)?;
    let texts = files
        .iter()
        .map(|(name, text)| (name.clone(), text.clone()))
        .collect();
    let validated = if integrity_only {
        app::inspect_texts(texts, &Default::default(), &[])?
    } else {
        app::validate_texts(texts, &Default::default(), &[])?
    };
    Ok((files, validated))
}

fn snapshot(root: &Root, base: &Path, source: bool) -> Result<BTreeMap<String, String>> {
    let mut budget = MAX_INVENTORY_ENTRIES;
    let mut files = BTreeMap::new();
    let mut bytes = 0usize;
    let mut add = |name: String, path: PathBuf| -> Result<()> {
        if files.len() >= 128 {
            return Err(Error::rejected("app bundle exceeds its file limit"));
        }
        let text = required(root, &path, app::file_cap(&name))?;
        bytes += text.len();
        if bytes > app::MAX_APP_BYTES as usize {
            return Err(Error::rejected(format!(
                "app bundle exceeds its {}-byte aggregate limit",
                app::MAX_APP_BYTES
            )));
        }
        files.insert(name, text);
        Ok(())
    };
    for name in root.list(base, &mut budget)? {
        let path = base.join(&name);
        if source && name == ".git" {
            continue;
        }
        match root.kind(&path)? {
            // CAD-1006: screens/<tag>/<leaf> — the one nested level. The
            // `<tag>` is a tag-named package dir; each leaf is `screens.json`
            // or a `<stem>.<js|css|svg|json>` file per the package grammar.
            Some(libc::S_IFDIR) if name.as_str() == "screens" => {
                for tag in root.list(&path, &mut budget)? {
                    if tag.starts_with('.') || !model::valid_tag(&tag) {
                        return Err(Error::rejected(
                            "a screen package is a tag-named screens/<tag>/ directory",
                        ));
                    }
                    let tagdir = path.join(&tag);
                    if root.kind(&tagdir)? != Some(libc::S_IFDIR) {
                        return Err(Error::rejected("screens/<tag> must be a directory"));
                    }
                    for leaf in root.list(&tagdir, &mut budget)? {
                        if leaf.starts_with('.') || !crate::issue::app_screen_pkg::leaf_ok(&leaf) {
                            return Err(Error::rejected(
                                "a screen asset is <stem>.<js|css|svg|json>, or screens.json",
                            ));
                        }
                        add(format!("screens/{tag}/{leaf}"), tagdir.join(leaf))?;
                    }
                }
            }
            // CAD-1867: skills/<tag>/<member> — the package manifest, flat
            // root text leaves, and scripts/ and references/ subdirectories.
            // `Root::read` opens O_NOFOLLOW and refuses hard links, so a
            // package member is always the file the digest covered.
            Some(libc::S_IFDIR) if name.as_str() == "skills" => {
                for tag in root.list(&path, &mut budget)? {
                    if tag.starts_with('.') || !model::valid_tag(&tag) {
                        return Err(Error::rejected(
                            "a skill package is a tag-named skills/<tag>/ directory",
                        ));
                    }
                    let tagdir = path.join(&tag);
                    if root.kind(&tagdir)? != Some(libc::S_IFDIR) {
                        return Err(Error::rejected("skills/<tag> must be a directory"));
                    }
                    for leaf in root.list(&tagdir, &mut budget)? {
                        if leaf.starts_with('.') {
                            return Err(Error::rejected(
                                "skills/<tag>/ dotfiles are not app content",
                            ));
                        }
                        match root.kind(&tagdir.join(&leaf))? {
                            Some(libc::S_IFDIR) => {
                                if !app::skill_subdir_ok(&leaf) {
                                    return Err(Error::rejected(
                                        "a skill package nests only scripts/ or references/",
                                    ));
                                }
                                let memberdir = tagdir.join(&leaf);
                                for member in root.list(&memberdir, &mut budget)? {
                                    if member.starts_with('.')
                                        || !app::skill_member_ok(&format!("{leaf}/{member}"))
                                    {
                                        return Err(Error::rejected(
                                            "a scripts/ member is <stem>.<py|sh|js|mjs> and a references/ member is <stem>.<md|txt>",
                                        ));
                                    }
                                    add(
                                        format!("skills/{tag}/{leaf}/{member}"),
                                        memberdir.join(member),
                                    )?;
                                }
                            }
                            Some(libc::S_IFREG) => {
                                if !app::skill_member_ok(&leaf) {
                                    return Err(Error::rejected(
                                        "a skill package leaf is <stem>.(md|txt|json|yaml|yml|csv|css|svg)",
                                    ));
                                }
                                add(format!("skills/{tag}/{leaf}"), tagdir.join(leaf))?;
                            }
                            _ => {
                                return Err(Error::rejected(
                                    "unsupported or unsafe app bundle entry",
                                ))
                            }
                        }
                    }
                }
            }
            Some(libc::S_IFDIR)
                if matches!(
                    name.as_str(),
                    "workflows" | "rubrics" | "templates" | "views" | "assets" | "storage"
                ) =>
            {
                for leaf in root.list(&path, &mut budget)? {
                    let relative = format!("{name}/{leaf}");
                    if leaf.starts_with('.')
                        || (name == "workflows"
                            && (!leaf.ends_with(".md")
                                || !model::valid_tag(leaf.trim_end_matches(".md"))))
                        // views/ holds exactly one file — the filename
                        // pins the descriptor contract version.
                        || (name == "views" && leaf != app_view::FILE)
                        || (name == "assets" && (!leaf.ends_with(".svg") || leaf.len() > 128))
                        || (name == "storage" && !app::bundle_path_ok(&relative))
                    {
                        return Err(Error::rejected(
                            "workflows must be named Markdown files, views/ holds exactly app-views-v1.json, assets flat *.svg, and all bundle entries must be visible flat text files",
                        ));
                    }
                    add(relative, path.join(leaf))?;
                }
            }
            Some(libc::S_IFREG) if crate::issue::app::root_member(&name) => add(name, path)?,
            _ => return Err(Error::rejected("unsupported or unsafe app bundle entry")),
        }
    }
    Ok(files)
}

fn current(root: &Root) -> Result<(Catalog, Option<String>)> {
    no_pending(root)?;
    let text = root.read(Path::new(CATALOG), CATALOG_CAP)?;
    let catalog: Catalog = text.as_deref().map(decode).transpose()?.unwrap_or_default();
    catalog.validate()?;
    if text.is_none() {
        let legacy = legacy_records(root)?;
        if !legacy.is_empty() {
            return Err(legacy_unmigrated(&legacy));
        }
    }
    for id in catalog.installations.keys() {
        catalog.require_current(root)?;
        catalog.installation(root, id)?;
    }
    Ok((catalog, text))
}

/// CAD-1186 legacy rule: while the workspace catalog does not exist, ANY
/// unmigrated `<project>/apps/<name>` installation blocks every workspace
/// install (not only a same-named one), because a first workspace install
/// would create a catalog that does not account for them. Once `migrate` has
/// catalogued them they carry their own install IDs and never block a
/// workspace install of the same name. The message names this rule and the
/// next command.
fn legacy_unmigrated(legacy: &[(String, String, String)]) -> Error {
    let mut names: Vec<String> = legacy.iter().map(|(p, n, _)| format!("{p}/{n}")).collect();
    names.sort();
    names.dedup();
    let shown = names.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
    let more = names.len().saturating_sub(5);
    let more = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    Error::rejected(format!("unmigrated legacy project installation(s) ({shown}{more}) block every workspace install until they are catalogued; run `cadence app catalog migrate` first, then repeat this command. After migration a legacy install never blocks a workspace install of the same name"))
}

fn same_name_workspace(catalog: &Catalog, app: &str) -> Result<()> {
    for (id, entry) in &catalog.installations {
        if entry.storage == Storage::Workspace && entry.app == app {
            return Err(Error::rejected(format!("app '{}' already has workspace installation {}; replacement/upgrade must explicitly target that ID and is not supported in this increment", entry.app, &**id)));
        }
    }
    Ok(())
}

/// The one digest gate shared by install and the board relay. A malformed pin
/// is refused as such; a well-formed pin must equal the resolved bytes.
fn check_expected_digest(expected: &str, actual: &str) -> Result<()> {
    let hex = expected.strip_prefix("sha256:").unwrap_or("");
    if hex.len() != 64 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(Error::rejected(
            "expected digest must be 'sha256:' followed by 64 lowercase hex digits, as returned by `cadence app catalog install-check`",
        ));
    }
    if expected != actual {
        return Err(Error::rejected(format!("bundle digest {actual} differs from the expected digest {expected}; the source changed since `cadence app catalog install-check`. Nothing was installed; re-run install-check and confirm the new digest")));
    }
    Ok(())
}

#[doc(hidden)]
pub fn install(
    pm: &Pm,
    state: &Path,
    source: &str,
    expected_digest: Option<&str>,
    catalogue: &CatalogueClaim,
) -> Result<Value> {
    install_from(
        pm,
        state,
        source,
        expected_digest,
        catalogue,
        CatalogueDirectory::Configured,
    )
}

pub fn install_with_outcome(
    pm: &Pm,
    state: &Path,
    source: &str,
    expected_digest: Option<&str>,
    catalogue: &CatalogueClaim,
    operation_id: Option<&str>,
) -> Result<Value> {
    if operation_id.is_none() {
        return install(pm, state, source, expected_digest, catalogue);
    }
    let started = Cell::new(false);
    let result = install_from_guarded(
        pm,
        state,
        source,
        expected_digest,
        catalogue,
        CatalogueDirectory::Configured,
        &|| {
            started.set(true);
            Ok(())
        },
    );
    hosted_mutation_outcome(result, started.get(), operation_id, "install")
}

pub(super) fn install_from(
    pm: &Pm,
    state: &Path,
    source: &str,
    expected_digest: Option<&str>,
    catalogue: &CatalogueClaim,
    directory: CatalogueDirectory<'_>,
) -> Result<Value> {
    install_from_guarded(
        pm,
        state,
        source,
        expected_digest,
        catalogue,
        directory,
        &|| Ok(()),
    )
}

fn install_from_guarded(
    pm: &Pm,
    state: &Path,
    source: &str,
    expected_digest: Option<&str>,
    catalogue: &CatalogueClaim,
    directory: CatalogueDirectory<'_>,
    guard: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    let _ = state; // Caller must pass the daemon's connection-bound operator gate.
    let (files, validated, provenance) = resolved_bundle(pm, source)?;
    let digest = bundle_digest(&files);
    if let (Some(expected), CatalogueClaim::Locator(locator)) = (expected_digest, catalogue) {
        if expected != locator.digest {
            return Err(Error::rejected(
                "catalogue digest does not match the expected digest",
            ));
        }
    }
    let decision = catalogue_decision(
        None,
        catalogue,
        false,
        None,
        &validated.manifest,
        &digest,
        directory,
    )?;
    install_resolved(
        pm,
        files,
        validated,
        provenance,
        expected_digest,
        decision.origin,
        guard,
    )
}

/// The one journaled install apply, shared by a source install and a
/// built-in install: the digest gate runs first (before the lock, the
/// catalog read or any write), then the same-name refusal, the journal
/// and the apply.
fn install_resolved(
    pm: &Pm,
    files: BTreeMap<String, String>,
    validated: app::Validated,
    provenance: app::Source,
    expected_digest: Option<&str>,
    catalogue: Option<app::CatalogueOrigin>,
    guard: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    // Refuse a changed bundle before the lock, the catalog read or any write.
    if let Some(expected) = expected_digest {
        check_expected_digest(expected, &bundle_digest(&files))?;
    }
    let _lock = pm.lock()?;
    let root = Root::open(&pm.dir)?;
    let (mut catalog, before_catalog) = current(&root)?;
    same_name_workspace(&catalog, &validated.manifest.app)?;
    let id = InstallationId::parse(&uuid::Uuid::new_v4().simple().to_string())?;
    let record = Record {
        schema: 1,
        app: validated.manifest.app.clone(),
        install_id: id.to_string(),
        source: provenance,
        bindings: BTreeMap::new(),
        team: BTreeMap::new(),
        installed_at: crate::issue::time::iso(crate::issue::time::now_epoch()),
        installed_by: "operator".into(),
        updated_at: None,
        removed: None,
        restore_after: None,
        purge_after: None,
        catalogue,
    };
    catalog.installations.insert(
        id.clone(),
        Entry {
            app: record.app.clone(),
            project: None,
            storage: Storage::Workspace,
            bundle_revision: None,
        },
    );
    catalog.validate()?;
    let journal = InstallJournal {
        schema: 1,
        id: id.clone(),
        before_catalog,
        after_catalog: yaml(&catalog)?,
        record: yaml(&record)?,
        files,
    };
    let text = yaml(&journal)?;
    if text.len() as u64 > JOURNAL_CAP {
        return Err(Error::rejected(
            "workspace install journal exceeds its limit",
        ));
    }
    // CAD-1374: the fresh authority is re-proved under the PM lock, before
    // the first mutation. A refusal here leaves no bytes or journal behind.
    guard()?;
    root.mkdir(Path::new(".apps"))?;
    root.mkdir(Path::new(".apps/install-journals"))?;
    root.put(&journal_path(&id), &text)?;
    root.put(Path::new(INSTALL_PENDING), &id)?;
    let foreign = apply(pm, &root, &journal).map_err(|error| {
        Error::internal(format!("workspace app publication or git delivery incomplete ({}); retained installation {}; explicitly run `cadence app catalog recover {}`", error.kind(), &*id, &*id))
    })?;
    let mut row = describe(&root, &catalog, &id)?;
    row["committed"] = json!(true);
    row["foreign_files"] = json!(foreign);
    row["notes"] = json!(validated.notes);
    row["secret_warnings"] = crate::secret::warnings_json(&validated.secret_warnings);
    Ok(row)
}

/// CAD-1129: re-export `describe` so the explorer's `app_home` reads
/// one install's row under the catalog, the same shape `show` returns.
/// The daemon opens its own PM descriptor — `Root` stays catalog-
/// private.
pub fn describe_id(pm: &Pm, catalog: &Catalog, id: &InstallationId) -> Result<Value> {
    let root = Root::open(&pm.dir)?;
    describe(&root, catalog, id)
}

fn describe(root: &Root, catalog: &Catalog, id: &InstallationId) -> Result<Value> {
    describe_with(root, catalog, id, false)
}

/// `with_views` adds the declared `views` (CAD-2710) for the single-installation read only;
/// list rows and every other caller leave the key out.
fn describe_with(
    root: &Root,
    catalog: &Catalog,
    id: &InstallationId,
    with_views: bool,
) -> Result<Value> {
    catalog.require_current(root)?;
    catalog.installation(root, id)?;
    let entry = &catalog.installations[id];
    let (bundle, path) = entry.paths(id);
    let record = record(&required(root, &path, RECORD_CAP)?, &entry.app)?;
    let files = snapshot(root, &bundle, false)?;
    let manifest = app::parse_manifest(
        files
            .get("app.md")
            .ok_or_else(|| Error::rejected("installed bundle has no manifest"))?,
    )?;
    if manifest.app != entry.app || manifest.app != record.app {
        return Err(Error::rejected(
            "installed manifest identity differs from catalog and record",
        ));
    }
    catalog.require_current(root)?;
    let compatibility = match app_compat::host(env!("CARGO_PKG_VERSION")) {
        Ok(host) => manifest.requires.report(&host),
        Err(error) => manifest.requires.unknown_report(&error.to_string()),
    };
    let reread: Record = decode(&required(root, &path, RECORD_CAP)?)?;
    if serde_yaml::to_value(&reread).map_err(|e| Error::internal(e.to_string()))?
        != serde_yaml::to_value(&record).map_err(|e| Error::internal(e.to_string()))?
    {
        return Err(Error::invalid(
            super::RECORD_CHANGED,
            "installation record changed during inspection",
        ));
    }
    // CAD-864: the installed descriptor rides the receipt as validated
    // data — re-parsed from the bundle snapshot every read, so a
    // hand-edited installed file that no longer meets the contract
    // surfaces as this read's refusal rather than stale served bytes.
    // The read re-proves the pairing too: a descriptor file whose
    // manifest no longer declares `needs.views`, or one naming another
    // app, is a tampered install — refuse rather than serve it.
    let (view_descriptor, view_descriptor_digest) = match files.get(app_view::REL_PATH) {
        Some(text) => {
            if manifest.view_contract.as_deref() != Some(app_view::CONTRACT) {
                return Err(Error::rejected(format!(
                    "installed bundle carries {} that its manifest does not declare",
                    app_view::REL_PATH
                )));
            }
            let descriptor = app_view::parse_descriptor(text)
                .map_err(|e| Error::rejected(format!("installed {}: {e}", app_view::REL_PATH)))?;
            if descriptor.app != manifest.app {
                return Err(Error::rejected(format!(
                    "installed {} names app '{}' — this installation is '{}'",
                    app_view::REL_PATH,
                    descriptor.app,
                    manifest.app
                )));
            }
            (descriptor.raw, json!(format!("sha256:{}", hash(text))))
        }
        None => {
            if manifest.view_contract.is_some() {
                return Err(Error::rejected(format!(
                    "installed manifest declares `needs.views` but {} is absent",
                    app_view::REL_PATH
                )));
            }
            (Value::Null, Value::Null)
        }
    };
    let workflows = files
        .iter()
        .filter_map(|(path, text)| {
            path.strip_prefix("workflows/")
                .and_then(|name| name.strip_suffix(".md"))
                .map(|name| (name, text))
        })
        .map(|(name, text)| {
            let template = workflow::parse_template(text).ok();
            let inputs = template.as_ref().map(workflow::inputs_json);
            // CAD-1123 HP2/HP3: what a host-drawn approval slot needs, all
            // from the installed bundle: the workflow's own label and the
            // capability slots a run of it freezes quotes for.
            let label = template.as_ref().and_then(|t| t.label.clone());
            let distinct = template
                .as_ref()
                .map(|t| t.distinct.clone())
                .unwrap_or_default();
            let capability_slots = template
                .as_ref()
                .map(|t| t.capability_slots.clone())
                .unwrap_or_default();
            // CAD-1123: the digest a run snapshot records as its
            // workflow `source_digest`, so a reader can name the run's
            // workflow without the snapshot carrying the file name.
            let source_digest =
                cadence_core::connection_dispatch::exact_byte_digest(text.as_bytes());
            // CAD-1171: the run form reads `execution` — a host workflow
            // runs in-process for the operator's click (no PM/worker).
            let execution = template
                .as_ref()
                .map(|t| t.execution.as_str())
                .unwrap_or("agent");
            json!({"name":name,"inputs":inputs,"source_digest":source_digest,"label":label,"capability_slots":capability_slots,"distinct":distinct,"execution":execution})
        })
        .collect::<Vec<_>>();
    let (navigation, views) =
        crate::issue::app_screen_pkg::single_screen_navigation_and_views(&files, &manifest.app);
    let mut row = json!({"schema":1,"workspace":"default","catalog_generation":hash(&yaml(catalog)?),"install_id":&**id,"name":manifest.app,"title":manifest.title,"version":manifest.version,"summary":manifest.summary,"project":entry.project,"project_link":entry.project,"storage_kind":if entry.storage==Storage::Workspace {"workspace"} else {"legacy"},"digest":bundle_digest(&files),"view_descriptor":view_descriptor,"view_descriptor_digest":view_descriptor_digest,"compatibility":compatibility,"source":record.source,"catalogue":record.catalogue,"installed_at":record.installed_at,"removed":record.removed,"restore_after":record.restore_after,"purge_after":record.purge_after,"approval":{"state":if entry.storage==Storage::Workspace {"unapproved"} else {"unknown"}},"approved":if entry.storage==Storage::Workspace {json!(false)} else {Value::Null},"executable":false,"execution_note":"catalog execution is unavailable; existing legacy execution paths are unchanged","guide":manifest.guide,"capabilities":serde_json::to_value(&manifest.capabilities).map_err(|e| Error::internal(format!("installed slot contract is not serializable: {e}")))?,"connection_slots":manifest.connections,"smtp_custody":crate::issue::app_screen_pkg::declares_smtp_custody(&files, &manifest.app),"whatsapp_door":crate::issue::app_screen_pkg::declares_whatsapp_door(&files, &manifest.app),"navigation":navigation,"i18n":manifest.display_i18n(),"listing":manifest.listing.as_ref().map(|l| l.value.clone()),"record":record,"files":files.keys().collect::<Vec<_>>(),"workflows":workflows });
    if with_views {
        row["views"] = views;
    }
    Ok(row)
}
/// CAD-1189: catalog reads take no lock. Every writer journals first
/// (`*-pending.yaml`) and publishes `catalog.yaml` atomically, so a read
/// that races one fails a freshness check; it is retried a few times and
/// then answers `busy` (retryable), never a mix of old and new state.
const READ_ATTEMPTS: u32 = 3;

fn is_pending(error: &Error) -> bool {
    matches!(
        error.code(),
        Some(super::PENDING_UPGRADE | super::PENDING_INSTALL | super::PENDING_PUBLICATION)
    )
}

fn changed_underneath(error: &Error) -> bool {
    matches!(
        error.code(),
        Some(
            super::CATALOG_NOT_CURRENT
                | super::RECORD_CHANGED
                | super::ADMISSION_CHANGED
                | super::LEGACY_CHANGED
        )
    )
}

fn optimistic<T>(pm: &Pm, mut read: impl FnMut() -> Result<T>) -> Result<T> {
    let mut attempt = 1;
    loop {
        match read() {
            // A pending journal is transient only while a live writer holds
            // the PM write flock. With no holder it is a crashed leftover:
            // one more read (the writer may just have finished), then the
            // original recovery refusal, never `busy`.
            Err(error) if is_pending(&error) && !pm.write_lock_held() => return read(),
            Err(error) if is_pending(&error) || changed_underneath(&error) => {
                if attempt >= READ_ATTEMPTS {
                    return Err(Error::busy(format!(
                        "app catalog kept changing while it was read; retry ({error})"
                    )));
                }
                let jitter = (uuid::Uuid::new_v4().as_u128() % 20) as u64;
                std::thread::sleep(std::time::Duration::from_millis(
                    20 * attempt as u64 + jitter,
                ));
                attempt += 1;
            }
            other => return other,
        }
    }
}

/// Legacy entries (`<project>/apps/<name>`) are rewritten in place by the
/// `app` writers under the PM lock, with no journal and an unchanged
/// catalog, so no catalog freshness check can see a torn read. Those
/// writers bump a seqlock counter (`Pm::begin_legacy_write`): odd while
/// they rewrite, the next even value after. A read accepts its result only
/// when the counter was even before it and unchanged after it. An odd
/// counter with no live writer is a crash leftover: that one attempt reads
/// under the PM lock (the old behaviour) instead of reporting busy forever.
/// A read of workspace entries only is unaffected by the counter apart from
/// a spurious retry.
fn read_catalog<T>(pm: &Pm, mut read: impl FnMut() -> Result<T>) -> Result<T> {
    optimistic(pm, || {
        let before = match pm.legacy_generation() {
            Some(g) if g % 2 == 0 => g,
            _ if !pm.write_lock_held() => {
                let _lock = pm.lock()?;
                return read();
            }
            _ => {
                return Err(Error::invalid(
                    super::LEGACY_CHANGED,
                    "legacy app files changed during read",
                ))
            }
        };
        let result = read();
        if pm.legacy_generation() != Some(before) {
            return Err(Error::invalid(
                super::LEGACY_CHANGED,
                "legacy app files changed during read",
            ));
        }
        result
    })
}

/// CAD-1318: prove `.apps` is a never-initialized registry, called only
/// when no `catalog.yaml` was read. Absence of the catalog alone says
/// nothing — every retained artifact or coordination leftover refuses,
/// so a crashed install, a stranded journal, unexplained entries or a
/// torn generation never surface as an empty list. Writes nothing.
fn unpopulated(root: &Root, pm: &Pm) -> Result<()> {
    // The legacy seqlock must be steady before the inventories below
    // mean anything: an odd or unreadable generation is a crashed or
    // in-flight legacy rewrite, never an empty registry.
    match pm.legacy_generation() {
        Some(generation) if generation % 2 == 0 => {}
        _ => {
            return Err(Error::invalid(
                super::LEGACY_CHANGED,
                "legacy app files changed during read",
            ))
        }
    }
    let legacy = legacy_records(root)?;
    if !legacy.is_empty() {
        return Err(legacy_unmigrated(&legacy));
    }
    let mut budget = MAX_INVENTORY_ENTRIES;
    match root.kind(Path::new(".apps"))? {
        None => {}
        // The only scaffold a catalog-less registry may carry: a real
        // `.apps` dir holding nothing but an empty real `installations`
        // dir. A catalog or pending marker appearing mid-scan is sorted
        // by the ordered rechecks below, not refused here. Anything else
        // — journals, migrations, orphans, symlinks, wrong types — is
        // unexplained retained state and refuses.
        Some(libc::S_IFDIR) => {
            for name in root.list(Path::new(".apps"), &mut budget)? {
                let entry = Path::new(".apps").join(&name);
                if entry == Path::new(CATALOG)
                    || entry == Path::new(INSTALL_PENDING)
                    || entry == Path::new(UPGRADE_PENDING)
                    || entry == Path::new(PENDING)
                    || (name == "installations"
                        && root.kind(&entry)? == Some(libc::S_IFDIR)
                        && root.list(&entry, &mut budget)?.is_empty())
                {
                    continue;
                }
                return Err(Error::rejected(
                    "workspace app registry retains unexplained state without a catalog",
                ));
            }
        }
        _ => {
            return Err(Error::rejected(
                "workspace app registry retains unexplained state without a catalog",
            ))
        }
    }
    // Nothing may have queued or published while the inventory ran:
    // recheck pending, then prove the catalog still absent. Observing a
    // publication here is a torn read, never an empty list — the
    // existing freshness class retries the whole read.
    no_pending(root)?;
    if root.kind(Path::new(CATALOG))?.is_some() {
        return Err(Error::invalid(
            super::CATALOG_NOT_CURRENT,
            "workspace catalog published during inspection",
        ));
    }
    Ok(())
}

pub fn list(pm: &Pm) -> Result<Value> {
    read_catalog(pm, || {
        let root = Root::open(&pm.dir)?;
        no_pending(&root)?;
        match root.read(Path::new(CATALOG), CATALOG_CAP)? {
            // A published registry keeps the strict path `Catalog::load`
            // enforced: validate, describe every installation and prove
            // the generation is still current.
            Some(text) => {
                let catalog: Catalog = decode(&text)?;
                catalog.validate()?;
                let rows = catalog
                    .installations
                    .keys()
                    .map(|id| describe(&root, &catalog, id))
                    .collect::<Result<Vec<_>>>()?;
                catalog.require_current(&root)?;
                Ok(json!(rows))
            }
            // The registry is created lazily by the first install, so a
            // missing catalog can be a genuinely fresh workspace — once
            // `unpopulated` proves nothing was retained.
            None => {
                unpopulated(&root, pm)?;
                Ok(json!([]))
            }
        }
    })
}
pub fn show(pm: &Pm, id: &str) -> Result<Value> {
    let id = InstallationId::parse(id)?;
    read_catalog(pm, || {
        let catalog = Catalog::load(&pm.dir)?;
        let root = Root::open(&pm.dir)?;
        describe_with(&root, &catalog, &id, true)
    })
}

/// Delivery happens before pending is removed, under the same PM lock.
fn commit_migration(pm: &Pm, journal: &Journal) -> Result<Vec<String>> {
    let mut paths = vec![pm.dir.join(super::journal_path(&journal.id))];
    // A first publication whose Git delivery failed is not tracked. Its
    // rollback removes the file, so there is no catalog path to stage.
    // Existing tracked catalogs must still be included to commit deletion.
    if Root::open(&pm.dir)?.kind(Path::new(CATALOG))?.is_some()
        || !super::super::git(&pm.dir, &["ls-files", "--", CATALOG])?.is_empty()
    {
        paths.push(pm.dir.join(CATALOG));
    }
    paths.extend(
        journal
            .records
            .iter()
            .map(|record| pm.dir.join(record.path())),
    );
    Ok(write::commit(
        pm,
        &paths,
        &format!("workspace app catalog migration {}", journal.id),
        &[],
        "operator",
    )?
    .into_iter()
    .filter(|path| path != PENDING)
    .collect())
}
pub fn migrate(pm: &Pm) -> Result<Value> {
    let _lock = pm.lock()?;
    let mut foreign = None;
    let catalog = migrate_delivering(pm, |journal| {
        foreign = Some(commit_migration(pm, journal)?);
        Ok(())
    })?;
    let foreign = match foreign {
        Some(foreign) => foreign,
        None => write::commit(
            pm,
            &[pm.dir.join(CATALOG)],
            "workspace app catalog unchanged",
            &[],
            "operator",
        )?,
    };
    Ok(
        json!({"schema":1,"workspace":"default","catalog_generation":hash(&yaml(&catalog)?),"journal_id":catalog.last_migration,"installations":catalog.installations.len(),"committed":true,"foreign_files":foreign,"executable":false}),
    )
}
pub fn migration_recover(pm: &Pm, id: &str, rollback: bool) -> Result<Value> {
    let _lock = pm.lock()?;
    let mut foreign = Vec::new();
    recover_delivering(
        pm,
        id,
        if rollback {
            Recovery::Rollback
        } else {
            Recovery::Resume
        },
        |journal| {
            foreign = commit_migration(pm, journal)?;
            Ok(())
        },
    )?;
    Ok(
        json!({"schema":1,"workspace":"default","journal_id":id,"rollback":rollback,"committed":true,"foreign_files":foreign,"executable":false}),
    )
}

#[cfg(test)]
mod cad1270_parity;
#[cfg(test)]
mod tests;
