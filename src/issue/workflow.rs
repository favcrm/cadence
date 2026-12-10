//! Workflows (CAD-487): a workflow is a reusable plan file with
//! inputs, kept in the tracker next to PROJECT.md as
//! `<pm>/<project>/workflows/<name>.md`. The CLI is the only writer —
//! `workflow add`/`edit` land as one tracker commit each with `Actor:`
//! recorded, and `workflow check`/`ls`/`show` read.
//!
//! The format is the plan format ([`crate::issue::plan`]) plus an
//! `inputs:` frontmatter map — `name: { ask, optional, kind, example, context_default, default }`
//! — and `{{name}}` placeholders anywhere in the file. `plan propose
//! --workflow` renders the file: placeholders take the `--input`
//! values, `inputs:` drops out of the frontmatter, and the result goes
//! through the unchanged propose → approve → gate path (the plan
//! parser denies unknown fields, so it never sees `inputs`). A `{{`
//! that is not a well-formed `{{name}}` is a template error, never
//! literal text — the same fail-loud convention as the plan parser's
//! `deny_unknown_fields`.
//!
//! An input may declare a shape (`kind: slug`, CAD-571): render refuses
//! a value that does not match it — `bad_shape` — for every caller, so
//! a folder name like `../x` never reaches the plan prose. The shape is
//! approval-affecting (it decides what is accepted), so it is part of
//! the gate keys; `ask` and `example` are wording and are not.
//!
//! The file is gated like PROJECT.md's work keys (CAD-405): the
//! operator's `workflow approve` records a digest of its *gate keys* —
//! the parts that decide who does the work and in what order: the
//! ticket count and each ticket's metadata lines (`size`, `agent`,
//! `depends_on`, plus `reviewer`, `tries`, `uses`, which the plan
//! parser does not consume yet but a workflow may already carry for
//! the check and the gate). Wording — the title, goal, descriptions,
//! acceptance text, `inputs`' asks and examples — is not gated. A
//! structural edit, CLI or hand, changes the digest, so `propose`
//! refuses `workflow_unapproved` until the operator approves the new
//! keys; a rendered plan still needs `plan approve` before any ticket
//! dispatches. The gate is a process guard, not a security boundary —
//! same as the plan gate.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::issue::model;
use crate::issue::parse::{self};
use crate::issue::{plan, project, write, Pm};

mod check;
mod front;
mod render;

pub(crate) use check::check_installed_text;
pub use check::check_text;
use check::daemon_aliases;
pub use check::{
    approval_key, approved, check, fetch_approvals, gate_digest, gate_keys, known_agents,
};
use front::{parse_front, placeholders};
pub use front::{refuse_skill_directive, skill_tags};
pub(crate) use front::{ticket_meta, TicketMetas};
pub(crate) use render::{bounded_content, visible_source_facts};
use render::{canonical, normalize_deps, split_sections};
pub use render::{check_context_defaults, render, source_input_line};
#[cfg(test)]
use render::{check_rendered, render_values};

/// `<pm>/<project>/workflows/` — beside PROJECT.md.
pub const DIR: &str = "workflows";

/// Frontmatter keys a workflow file may carry: the plan's own three,
/// plus `inputs` and `distinct` (inputs whose values must differ at
/// render — `distinct: [worker, reviewer]` keeps a reviewer from being
/// the worker) and `label` (the human name the board's primary action
/// uses — "New post"; wording, like the title). Anything else refuses
/// at parse — the same fail-loud rule the plan parser applies with
/// `deny_unknown_fields`.
pub(super) const META_KEYS: &[&str] = &[
    "title",
    "goal",
    "non_goals",
    "inputs",
    "distinct",
    "label",
    "publication_slot",
    "capability_slots",
    "required_asset_slot",
    "execution",
];

/// Workflow-only frontmatter keys: pulled out at parse and removed
/// before rendering, because the plan parser denies unknown fields.
pub(super) const WORKFLOW_ONLY_KEYS: &[&str] = &[
    "inputs",
    "distinct",
    "label",
    "publication_slot",
    "capability_slots",
    "required_asset_slot",
    "execution",
];

/// Ticket metadata lines a workflow recognises: the plan's own plus
/// the approval-affecting fields later stages add (a `reviewer:` line
/// is checked, and `tries:`/`uses:` gate the file, even though the v0
/// plan parser leaves them in the issue body). CAD-1867: `skill:`
/// names the installed bundle's skill package for that step — a static
/// tag, resolved only by an installed app run.
pub(super) const TICKET_META_KEYS: &[&str] = &[
    "size",
    "agent",
    "depends_on",
    "reviewer",
    "tries",
    "uses",
    "action",
    "skill",
];

/// Metadata fields that must be static so `workflow check` can verify
/// them — a placeholder here is refused.
pub(super) const STATIC_META_KEYS: &[&str] = &["size", "depends_on", "action", "skill"];

/// One `inputs:` entry: what the proposer is asked, whether the run may
/// leave it blank, the shape its value must match at render (CAD-571),
/// and an example the run form shows in the empty field.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InputSpec {
    pub ask: Option<String>,
    pub optional: bool,
    pub kind: Option<InputKind>,
    pub example: Option<String>,
    /// Explicit content-only permission for installation context defaults.
    pub context_default: bool,
    /// App-authored, content-only fallback frozen into a new run. A context
    /// default and then a nonempty run input may override it.
    pub default: Option<String>,
}

/// A declared input shape: the value must match it at render, for every
/// caller. `slug` is the v0 kind — a folder name, safe as one path
/// segment (the app pages' `posts/<slug>/` prose, a drawer's live check).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputKind {
    Slug,
}

impl InputKind {
    /// The declared spelling (`kind: slug`).
    pub fn as_str(self) -> &'static str {
        match self {
            InputKind::Slug => "slug",
        }
    }

    pub(super) fn parse(s: &str) -> Option<InputKind> {
        match s {
            "slug" => Some(InputKind::Slug),
            _ => None,
        }
    }
}

/// The longest folder name a `slug` input may carry — the same cap the
/// board's drawer applies (`slugProblem` in ui/.../apps.ts).
const SLUG_MAX: usize = 60;

/// Why `value` is not shaped as `kind`, or `None` when it is. The rule
/// is one place: render's refusal and the `example:` check both read it.
pub(super) fn shape_problem(kind: InputKind, value: &str) -> Option<&'static str> {
    match kind {
        InputKind::Slug => {
            if value.is_empty() || value.len() > SLUG_MAX {
                Some("1-60 characters")
            } else if value.split('-').any(str::is_empty) {
                Some("no leading, trailing or doubled hyphen")
            } else if !value
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            {
                Some("lowercase letters, digits and hyphens only")
            } else {
                None
            }
        }
    }
}

/// The shape refusal for `name`'s value, or `Ok(())`.
pub(super) fn check_shape(kind: InputKind, name: &str, value: &str) -> Result<()> {
    if let Some(why) = shape_problem(kind, value) {
        return Err(Error::invalid(
            "bad_shape",
            format!(
                "input '{name}' must be a folder name (`kind: {}`) — {why}; got '{value}'",
                kind.as_str()
            ),
        ));
    }
    Ok(())
}

/// A parsed workflow template: the declared inputs, the `distinct:`
/// group — inputs whose rendered values must pairwise differ — and the
/// optional human `label:`. `input_order` is the file's own order (the
/// run form shows the inputs as the author wrote them; the map is
/// sorted). The plan structure itself is checked by rendering and
/// running [`plan::parse_plan`].
/// CAD-1171: who executes a run of this workflow. `Agent` (the default)
/// routes every step through its assigned worker; `Host` executes the
/// declared capability slots in-process for the operator's own click —
/// no worker, no owner PM — and is refused for any workflow that would
/// produce text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Execution {
    Agent,
    Host,
}

impl Execution {
    pub fn as_str(self) -> &'static str {
        match self {
            Execution::Agent => "agent",
            Execution::Host => "host",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Template {
    pub inputs: BTreeMap<String, InputSpec>,
    /// The `inputs:` names in declared order.
    pub input_order: Vec<String>,
    pub distinct: Vec<String>,
    pub label: Option<String>,
    pub publication_slot: Option<String>,
    pub capability_slots: Vec<String>,
    pub required_asset_slot: Option<String>,
    pub execution: Execution,
}

/// The declared inputs as the board renders them — file order, each
/// with its ask, optionality, declared shape and example.
pub fn inputs_json(tpl: &Template) -> Vec<Value> {
    let mut names = tpl.input_order.clone();
    for name in tpl.inputs.keys() {
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    names
        .iter()
        .filter_map(|name| {
            tpl.inputs.get(name).map(|spec| {
                json!({
                    "name": name, "ask": spec.ask, "optional": spec.optional,
                    "kind": spec.kind.map(InputKind::as_str),
                    "example": spec.example,
                    "context_default": spec.context_default,
                    "default": spec.default,
                })
            })
        })
        .collect()
}

/// `{{name}}` — the input name is a bare word, like an alias but with
/// an optional leading `_`.
pub(super) fn valid_input_name(name: &str) -> bool {
    name.len() <= 64
        && !name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The whole value is exactly `{{name}}` — returns the input name.
/// Only a bare placeholder renders exactly its input, which is what
/// makes `distinct:` meaningful; `x-{{a}}` mixes literal text in. The
/// name trims the way `placeholders` and `substitute` already trim,
/// so `{{ worker }}` names `worker`'s position for the distinct check.
pub(super) fn bare_placeholder(v: &str) -> Option<&str> {
    v.strip_prefix("{{")?
        .strip_suffix("}}")
        .map(str::trim)
        .filter(|n| valid_input_name(n))
}

/// `workflows/<name>.md` — the name is a tag-shaped slug.
fn check_name(name: &str) -> Result<()> {
    if !model::valid_tag(name) {
        return Err(Error::rejected(format!(
            "workflow name '{name}' — 1-32 lowercase letters, digits or hyphens"
        )));
    }
    Ok(())
}

/// `<pm>/<project>/workflows/<name>.md` — the dir must be real.
/// `project` is a key, never a path fragment: `..`, `/` and absolute
/// paths refuse here so no caller reads outside the tracker.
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

/// The workflow file, refusing a symlinked dir or file (the tracker
/// never follows links).
pub(super) fn file_of(pm_dir: &Path, project: &str, name: &str) -> Result<PathBuf> {
    check_name(name)?;
    let file = dir_of(pm_dir, project)?.join(format!("{name}.md"));
    Ok(file)
}

/// Read a stored workflow: real file only, a missing one names itself.
pub fn read_for(pm_dir: &Path, project: &str, name: &str) -> Result<String> {
    let file = file_of(pm_dir, project, name)?;
    if !crate::issue::board::is_real_file(&file) {
        return Err(Error::rejected(format!(
            "{} is not a regular file — unknown workflow '{name}' in {project}, \
             or it is a symlink; `cadence workflow ls --project {project}` lists them",
            file.display()
        )));
    }
    std::fs::read_to_string(&file)
        .map_err(|e| Error::rejected(format!("cannot read {}: {e}", file.display())))
}

/// `parse_template` — the format contract: frontmatter is a mapping of
/// [`META_KEYS`], `inputs:` is a well-formed spec map, every `{{name}}`
/// is declared, and no `size`/`depends_on` metadata takes a
/// placeholder. The ticket bodies are *not* parsed here — `check` and
/// `propose` run the rendered text through [`plan::parse_plan`].
pub fn parse_template(text: &str) -> Result<Template> {
    let (yaml, body) = parse::split_front(text).map_err(|e| {
        Error::rejected(format!(
            "{e} — a workflow is a plan file: frontmatter title, goal, non_goals, inputs"
        ))
    })?;
    let front = parse_front(yaml)?;
    placeholders(text, &front.inputs)?;
    let metadata = ticket_meta(body)?;
    for (name, spec) in &front.inputs {
        if !spec.context_default {
            continue;
        }
        if front.distinct.contains(name)
            || metadata.iter().flatten().any(|(_, value)| {
                let mut rest = value.as_str();
                while let Some(start) = rest.find("{{") {
                    let inner = &rest[start + 2..];
                    let Some(end) = inner.find("}}") else {
                        break;
                    };
                    if inner[..end].trim() == name {
                        return true;
                    }
                    rest = &inner[end + 2..];
                }
                false
            })
        {
            return Err(Error::rejected(
                "context defaults cannot reference structural workflow inputs",
            ));
        }
    }
    Ok(Template {
        inputs: front.inputs,
        input_order: front.input_order,
        distinct: front.distinct,
        label: front.label,
        publication_slot: front.publication_slot,
        capability_slots: front.capability_slots,
        required_asset_slot: front.required_asset_slot,
        execution: front.execution,
    })
}

/// `workflow add|edit` — validate, then write the file in one tracker
/// commit with the actor recorded. `add` refuses an existing file;
/// `edit` requires it. The check runs first: a workflow that cannot be
/// proposed is not stored.
pub fn write_file(
    pm: &Pm,
    project_key: &str,
    name: &str,
    text: &str,
    add: bool,
    state_dir: &Path,
    actor: &str,
) -> Result<Value> {
    check_name(name)?;
    if text.len() > plan::MAX_PLAN_BYTES {
        return Err(Error::rejected(format!(
            "Workflow is {} bytes — it renders to a plan, so the {}-byte cap applies; \
             split it",
            text.len(),
            plan::MAX_PLAN_BYTES
        )));
    }
    if !project::list(&pm.dir)?.iter().any(|p| p.key == project_key) {
        return Err(project::unknown_project(project_key, &pm.dir));
    }
    let file = file_of(&pm.dir, project_key, name)?;
    if file.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
        return Err(Error::rejected(format!(
            "{} is a symlink — the tracker never follows links",
            file.display()
        )));
    }
    let verb = if add { "add" } else { "edit" };
    let daemon_agents = daemon_aliases(state_dir);
    let (agents, sources) = known_agents(&pm.dir, Some(project_key), &daemon_agents);
    let (errors, notes, _) = check_text(text, &agents, &sources);
    if !errors.is_empty() {
        return Err(Error::rejected(format!(
            "workflow {verb} refused — the file fails `workflow check`: {}",
            errors.join("; ")
        )));
    }
    let warnings = crate::secret::guard(&format!("workflow {name}"), text)?;
    let _lock = pm.lock()?;
    // The exists check runs under the lock — two concurrent `add`s must
    // not both pass it.
    match (add, file.exists()) {
        (true, true) => {
            return Err(Error::rejected(format!(
                "workflow '{name}' already exists in {project_key} — `cadence workflow \
                 edit {name} --project {project_key}`"
            )))
        }
        (false, false) => {
            return Err(Error::rejected(format!(
                "no workflow '{name}' in {project_key} — `cadence workflow add`"
            )))
        }
        _ => {}
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let old = if file.exists() {
        Some(std::fs::read_to_string(&file)?)
    } else {
        None
    };
    std::fs::write(&file, text)?;
    let foreign = match write::commit(
        pm,
        std::slice::from_ref(&file),
        &format!("{project_key}/{DIR}/{name}.md {verb}ed"),
        &[],
        actor,
    ) {
        Ok(f) => f,
        Err(e) => {
            if let Some(old) = &old {
                let _ = std::fs::write(&file, old);
            } else {
                let _ = std::fs::remove_file(&file);
            }
            return Err(e);
        }
    };
    let digest = gate_digest(text)?;
    let approvals = fetch_approvals(state_dir);
    let mut out = json!({
        "project": project_key,
        "name": name,
        "path": file,
        "committed": true,
        "digest": digest,
        "approved": approvals
            .as_ref()
            .map(|a| approved(project_key, name, &digest, Some(a)))
            .unwrap_or(false),
        "notes": notes,
    });
    // An edit that changes the gate keys silently loses approval —
    // name it.
    if let Some(old) = &old {
        let changed =
            gate_digest(old).ok().as_deref() != Some(out["digest"].as_str().unwrap_or_default());
        out["gate_changed"] = json!(changed);
        if changed
            && approvals
                .as_ref()
                .is_some_and(|a| a.get(&approval_key(project_key, name)).is_some())
        {
            out["unapproved"] = json!(format!(
                "gate keys changed — `cadence workflow approve {name} --project \
                 {project_key}` before `plan propose`"
            ));
        }
    }
    if !warnings.is_empty() {
        out["secret_warnings"] = crate::secret::warnings_json(&warnings);
    }
    write::attach_foreign(&mut out, &foreign);
    Ok(out)
}

/// `workflow ls` — one row per `<pm>/<project>/workflows/*.md`.
pub fn ls(pm: &Pm, project_key: Option<&str>, state_dir: &Path) -> Result<Value> {
    let projects = project::list(&pm.dir)?;
    let projects: Vec<&project::Project> = match project_key {
        Some(key) => {
            let found: Vec<&project::Project> = projects.iter().filter(|p| p.key == key).collect();
            if found.is_empty() {
                return Err(project::unknown_project(key, &pm.dir));
            }
            found
        }
        None => projects.iter().collect(),
    };
    let approvals = fetch_approvals(state_dir);
    let mut rows = Vec::new();
    for p in projects {
        let dir = pm.dir.join(&p.key).join(DIR);
        // A symlinked workflows/ dir is never followed — name it in the
        // listing rather than silently walking outside the tracker.
        if dir.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
            rows.push(json!({
                "project": p.key, "name": null,
                "error": "workflows/ is a symlink — the tracker never follows links",
            }));
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let path = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if e.file_type().map(|t| t.is_symlink()).unwrap_or(false) {
                rows.push(json!({
                    "project": p.key, "name": name,
                    "error": "symlink — the tracker never follows links",
                }));
                continue;
            }
            let Some(name) = name.strip_suffix(".md").map(str::to_string) else {
                continue;
            };
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let mut row = json!({"project": p.key, "name": name, "path": path});
            match parse_template(&text) {
                Ok(tpl) => {
                    row["inputs"] = json!(tpl.inputs.keys().collect::<Vec<_>>());
                    match gate_digest(&text) {
                        Ok(digest) => {
                            row["digest"] = json!(digest);
                            row["approved"] = match &approvals {
                                Some(a) => {
                                    json!(approved(&p.key, &name, &digest, Some(a)))
                                }
                                None => json!("unknown — daemon unreachable"),
                            };
                        }
                        Err(e) => row["error"] = json!(e.to_string()),
                    }
                }
                Err(e) => row["error"] = json!(e.to_string()),
            }
            rows.push(row);
        }
    }
    rows.sort_by(|a, b| {
        (
            a["project"].as_str().unwrap_or(""),
            a["name"].as_str().unwrap_or(""),
        )
            .cmp(&(
                b["project"].as_str().unwrap_or(""),
                b["name"].as_str().unwrap_or(""),
            ))
    });
    Ok(json!({"workflows": rows, "count": rows.len()}))
}

/// `workflow show <name>` — the stored file's summary and approval
/// state.
pub fn show(pm: &Pm, project_key: &str, name: &str, state_dir: &Path) -> Result<Value> {
    if !project::list(&pm.dir)?.iter().any(|p| p.key == project_key) {
        return Err(project::unknown_project(project_key, &pm.dir));
    }
    let text = read_for(&pm.dir, project_key, name)?;
    let daemon_agents = daemon_aliases(state_dir);
    let (agents, sources) = known_agents(&pm.dir, Some(project_key), &daemon_agents);
    let (errors, notes, doc) = check_text(&text, &agents, &sources);
    let tpl = parse_template(&text).ok();
    let approvals = fetch_approvals(state_dir);
    let digest = gate_digest(&text).unwrap_or_default();
    Ok(json!({
        "project": project_key,
        "name": name,
        "path": file_of(&pm.dir, project_key, name)?,
        "ok": errors.is_empty(),
        "errors": errors,
        "notes": notes,
        "digest": digest,
        "approved": approvals
            .as_ref()
            .map(|a| approved(project_key, name, &digest, Some(a)))
            .map(|b| json!(b))
            .unwrap_or_else(|| json!("unknown — daemon unreachable")),
        "title": doc.as_ref().map(|d| d.title.clone()),
        "goal": doc.as_ref().map(|d| d.goal.clone()),
        "tickets": doc.map(|d| d.tickets.iter().enumerate().map(|(i, t)| json!({
            "n": i + 1,
            "title": t.title,
            "size": t.size,
            "agent": t.agent,
            "depends_on": t.depends_on.iter().map(|d| match d {
                plan::Dep::Ticket(k) => json!(k + 1),
                plan::Dep::Issue(i) => json!(i),
            }).collect::<Vec<_>>(),
            "acceptance": t.acceptance.len(),
        })).collect::<Vec<_>>()),
        "inputs": tpl.as_ref().map(inputs_json),
    }))
}

/// `issue lint`'s view of `<pm>/<key>/workflows/` — each `.md` must be
/// a real file that parses as a template. Reported like the memory
/// dir's own lint.
pub fn lint_dir(
    dir: &Path,
    project_key: &str,
    err: &mut dyn FnMut(String),
    warn: &mut dyn FnMut(String),
) {
    if dir.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
        err(format!(
            "{project_key}/{DIR}: symlink — the board never follows links"
        ));
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if e.file_type().map(|t| t.is_symlink()).unwrap_or(false) {
            err(format!(
                "{project_key}/{DIR}/{name}: symlink — the board never follows links"
            ));
            continue;
        }
        if !name.ends_with(".md") {
            warn(format!(
                "{project_key}/{DIR}/{name}: not a workflow — workflow files end in .md"
            ));
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Err(e) = parse_template(&text) {
            err(format!("{project_key}/{DIR}/{name}: {e}"));
        }
    }
}

#[cfg(test)]
mod tests;
