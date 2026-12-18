//! CAD-1946: the merge gate's reads and the operator approval against a
//! hosted org, with no local daemon.
//!
//! `cadence delivery requirements` runs the daemon's own classifier
//! ([`crate::daemon::delivery_classifier::classify_from`]) in this process. Only its inputs
//! move: the ticket's project comes from the hosted `issue_show`, the
//! PROJECT.md text, recorded delivery approval and declared remotes from
//! the hosted `delivery_policy`, and the PR from the caller's `gh` exactly
//! as the daemon read it. `audit approve|approval|scope` are hosted verbs;
//! their answers are checked here against the exact request and printed in
//! the local command's shape, so `scripts/enqueue-reviewed` reads them as
//! before. `issue project delivery` records the project's repos and
//! `delivery:` section through `delivery_policy_set`.
//!
//! CAD-2001: the review evidence is project-scoped. Every gate read and the
//! operator's approval carry the exact [`GateBinding`] — project, issue,
//! repo, PR and full head — through `audit_verdicts_project`,
//! `audit_approval_project` and `audit_approve_project`, so an answer can
//! only ever be that project's evidence for that issue. The project is never
//! inferred from a repo or the cwd: a caller that cannot name it is refused
//! before a request exists. The older repo-scoped verbs stay served by the
//! tenant for old clients only; this build never sends them and never falls
//! back to them. The release order is the tenant server first, then this
//! client: an older tenant refuses the project verbs, and
//! [`crate::remote_cli::PROJECT_SCOPED_GATE_VERBS`] reports that as the
//! release-order problem it is.
//!
//! Every answer is checked strictly. A missing, malformed or foreign *read*
//! answer is a refusal, never an approval, a pass or a default. A write's 2xx
//! receipt that does not echo the request proves nothing about the write it
//! answered — the call already ran, so that outcome is unknown and the caller
//! re-reads the same evidence before repeating the write (see
//! [`check_receipt`]).

use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

use crate::daemon::delivery_classifier::{classify_from, GhRead, RequirementInputs};
use crate::error::{Error, Result};
use crate::issue::delivery_policy;
use crate::remote_cli::{RemoteAnswer, RemoteTarget};

pub(super) fn refuse(why: impl std::fmt::Display) -> Error {
    Error::rejected(format!("hosted merge gate: {why}"))
}

/// Run one write's post-dispatch receipt checks. The 2xx answer already
/// arrived, so a receipt that does not echo the request proves nothing about
/// the write: it may have committed, and the outcome is unknown. `why` keeps
/// the specific mismatch and `verb` names the read that reconciles it, so the
/// caller re-reads that evidence before repeating the write — never a
/// rejection that reads as "nothing was written".
///
/// Only receipt validation uses this. A refusal decided before the request
/// exists keeps [`refuse`]: it proves no effect.
pub(super) fn check_receipt(verb: &str, check: impl FnOnce() -> Result<Value>) -> Result<Value> {
    check().map_err(|why| {
        let reconcile = crate::remote_cli::mutation_reconcile(verb).unwrap_or(
            "the write may or may not have been applied — read the same evidence back \
             before repeating it",
        );
        Error::unknown(format!("{why} — {reconcile}. Nothing was retried"))
    })
}

/// One hosted verb. A checked conflict is a refusal here: none of these
/// calls has a "not written, resync" answer the caller could act on.
pub(super) fn call(
    target: &RemoteTarget,
    wake_timeout: u64,
    verb: &str,
    args: Map<String, Value>,
) -> Result<Value> {
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(wake_timeout))
        .ok_or_else(|| refuse("invalid wake timeout"))?;
    match crate::remote_cli::call_verb(
        target,
        verb,
        args,
        deadline,
        wake_timeout,
        crate::output::eprint_line,
    )? {
        RemoteAnswer::Ok(body) => Ok(body),
        RemoteAnswer::Conflict(body) => Err(refuse(format!(
            "`{verb}` answered a conflict: {}",
            short(&body)
        ))),
    }
}

pub(super) fn short(body: &Value) -> String {
    let text = body.to_string();
    text.chars().take(300).map(printable_char).collect()
}

/// [`short`] for a verdict row, without its review text: a refusal names what
/// is wrong with the row, and the text is the reviewer's, not evidence of that.
fn short_row(row: &Value) -> String {
    let mut row = row.clone();
    if let Some(fields) = row.as_object_mut() {
        fields.remove("body");
    }
    short(&row)
}

pub(super) fn args(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), v.clone()))
        .collect()
}

pub(super) fn text<'a>(body: &'a Value, key: &str, verb: &str) -> Result<&'a str> {
    body.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| refuse(format!("`{verb}` answer has no {key}")))
}

/// The same check for one row of an answer's list, so a refusal names the row
/// field rather than the whole answer.
pub(super) fn row_text<'a>(row: &'a Value, key: &str, verb: &str) -> Result<&'a str> {
    row.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| refuse(format!("`{verb}` row has no {key}")))
}

// ---- delivery requirements ------------------------------------------------

/// What `delivery_policy` answered for one project: the stored
/// `delivery:` section text (`None` = absent, the native "no section"),
/// the approval of it in `approved_from`'s payload shape (or `None`) and
/// the declared repos as `github.com/<owner>/<name>` remotes.
#[derive(Debug, PartialEq)]
pub(crate) struct ProjectPolicy {
    pub delivery: Option<String>,
    pub approval: Option<Value>,
    pub remotes: Vec<String>,
}

/// A declared repo: `owner/name`, each part 1-100 of `[A-Za-z0-9._-]`.
pub fn valid_repo(repo: &str) -> bool {
    let part = |p: &str| {
        (1..=100).contains(&p.len())
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    repo.split_once('/')
        .is_some_and(|(owner, name)| part(owner) && part(name))
}

/// GitHub's login grammar, as the attestation writer validates it: 1-39
/// characters of ASCII alphanumerics and single hyphens, never starting or
/// ending with a hyphen and never doubled. A hosted row's login is compared
/// against the PR author, so a value that is not a login must refuse the read
/// rather than be compared as a name.
pub fn valid_login(login: &str) -> bool {
    (1..=39).contains(&login.len())
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !login.starts_with('-')
        && !login.ends_with('-')
        && !login.contains("--")
}

/// The tenant's `{state: …}` marker, if `value` is one.
fn marker_state(value: Option<&Value>) -> Option<&str> {
    value?.get("state")?.as_str()
}

/// A policy slot name or slot key: the tenant's `^[A-Za-z0-9._:-]{1,200}$`.
fn policy_slot_key(value: &str) -> bool {
    (1..=200).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}

fn policy_nonblank(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max
}

/// `assigned_reviews` in a hosted policy answer: `{overridable_slots: [slot…],
/// default_profile?}` or null. The client does not consume the setting — the
/// tenant's dispatch does — but a shape the tenant could not have stored is
/// refused rather than ignored.
fn assigned_reviews_answer(value: &Value) -> Result<()> {
    if value.is_null() {
        return Ok(());
    }
    let fields = value
        .as_object()
        .ok_or_else(|| refuse("`delivery_policy` assigned_reviews is not an object or null"))?;
    if fields
        .keys()
        .any(|k| k != "overridable_slots" && k != "default_profile")
    {
        return Err(refuse(
            "`delivery_policy` assigned_reviews has an unknown key",
        ));
    }
    let slots = fields
        .get("overridable_slots")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            refuse("`delivery_policy` assigned_reviews has no overridable_slots list")
        })?;
    if slots
        .iter()
        .any(|slot| !slot.as_str().is_some_and(policy_slot_key))
    {
        return Err(refuse(
            "`delivery_policy` assigned_reviews lists a value that is not a slot key",
        ));
    }
    if let Some(default) = fields.get("default_profile") {
        if !default
            .as_str()
            .is_some_and(|profile| policy_nonblank(profile, 200))
        {
            return Err(refuse(
                "`delivery_policy` assigned_reviews default_profile is malformed",
            ));
        }
    }
    Ok(())
}

/// `review_workflow` in a hosted policy answer, in the tenant's strict shape:
/// action `enqueue_pr|accept_artifact`, stages of `{slots}` holding unique slot
/// keys, and evidence only where that action allows it. Null means none.
fn review_workflow_answer(value: &Value) -> Result<()> {
    if value.is_null() {
        return Ok(());
    }
    let fields = value
        .as_object()
        .ok_or_else(|| refuse("`delivery_policy` review_workflow is not an object or null"))?;
    if fields.keys().any(|k| k != "stages" && k != "action") {
        return Err(refuse(
            "`delivery_policy` review_workflow has an unknown key",
        ));
    }
    let action = fields
        .get("action")
        .and_then(Value::as_str)
        .filter(|action| matches!(*action, "enqueue_pr" | "accept_artifact"))
        .ok_or_else(|| refuse("`delivery_policy` review_workflow has no known action"))?;
    let stages = fields
        .get("stages")
        .and_then(Value::as_array)
        .ok_or_else(|| refuse("`delivery_policy` review_workflow has no stages list"))?;
    if stages.len() > 256 {
        return Err(refuse(
            "`delivery_policy` review_workflow has too many stages",
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for stage in stages {
        let stage = stage
            .as_object()
            .filter(|stage| stage.len() == 1 && stage.contains_key("slots"))
            .ok_or_else(|| refuse("`delivery_policy` review_workflow stage is not {slots}"))?;
        let slots = stage["slots"]
            .as_array()
            .ok_or_else(|| refuse("`delivery_policy` review_workflow stage has no slots list"))?;
        if slots.is_empty() || slots.len() > 256 {
            return Err(refuse(
                "`delivery_policy` review_workflow stage has an invalid slot count",
            ));
        }
        for slot in slots {
            let slot = slot
                .as_object()
                .ok_or_else(|| refuse("`delivery_policy` review_workflow slot is not an object"))?;
            if slot
                .keys()
                .any(|k| !matches!(k.as_str(), "key" | "profile" | "brief" | "evidence_kind"))
            {
                return Err(refuse(
                    "`delivery_policy` review_workflow slot has an unknown key",
                ));
            }
            let key = slot
                .get("key")
                .and_then(Value::as_str)
                .filter(|key| policy_slot_key(key))
                .ok_or_else(|| refuse("`delivery_policy` review_workflow slot has no valid key"))?;
            if !seen.insert(key) {
                return Err(refuse(
                    "`delivery_policy` review_workflow repeats a slot key",
                ));
            }
            for (name, max) in [("profile", 200), ("brief", 16 * 1024)] {
                if !slot
                    .get(name)
                    .and_then(Value::as_str)
                    .is_some_and(|text| policy_nonblank(text, max))
                {
                    return Err(refuse(format!(
                        "`delivery_policy` review_workflow slot has a malformed {name}"
                    )));
                }
            }
            if action == "enqueue_pr" {
                let kind = slot.get("evidence_kind").and_then(Value::as_str);
                if !matches!(kind, Some("standards" | "spec-security" | "general")) {
                    return Err(refuse(
                        "`delivery_policy` review_workflow PR slot must name standards, \
                         spec-security or general evidence",
                    ));
                }
            } else if slot.contains_key("evidence_kind") {
                return Err(refuse(
                    "`delivery_policy` review_workflow artifact slot cannot declare evidence_kind",
                ));
            }
        }
    }
    Ok(())
}

/// `{project, revision, repos, delivery, delivery_approval}`, echoing
/// `project`:
/// - `repos` `{state:"set", repos:[owner/name…]}` (non-empty); `not_stored`
///   refuses, because nothing then proves the PR's repository belongs to
///   the project.
/// - `delivery` `{state:"set", text}` is the section; `{state:"absent"}` is
///   the native "no section" (the default lean policy); anything else
///   refuses.
/// - `delivery_approval` `{state:"approved", digest, recorded_via:
///   "hosted-owner-login"}` is offered to the native `approved_from` as the
///   approval of the parsed section, so it counts only when `digest` is the
///   native policy digest; any other state is no approval (strict, as an
///   unapproved custom section is natively).
///
/// `assigned_reviews` and `review_workflow` are optional: a tenant that stores
/// them answers them, and this client does not consume either (the tenant's
/// own dispatch and gate do). They are still validated strictly, never
/// ignored. Any other key or shape refuses, so no policy input is ever
/// silently accepted.
pub(crate) fn delivery_policy_answer(body: &Value, project: &str) -> Result<ProjectPolicy> {
    let fields = body
        .as_object()
        .ok_or_else(|| refuse("`delivery_policy` answer is not an object"))?;
    const REQUIRED: [&str; 5] = [
        "project",
        "revision",
        "repos",
        "delivery",
        "delivery_approval",
    ];
    const OPTIONAL: [&str; 2] = ["assigned_reviews", "review_workflow"];
    if !REQUIRED.iter().all(|k| fields.contains_key(*k))
        || fields
            .keys()
            .any(|k| !REQUIRED.contains(&k.as_str()) && !OPTIONAL.contains(&k.as_str()))
    {
        return Err(refuse(
            "`delivery_policy` answer must be {project, revision, repos, delivery, delivery_approval} \
             with optional {assigned_reviews, review_workflow}",
        ));
    }
    if let Some(settings) = fields.get("assigned_reviews") {
        assigned_reviews_answer(settings)?;
    }
    if let Some(workflow) = fields.get("review_workflow") {
        review_workflow_answer(workflow)?;
    }
    if fields["project"].as_str() != Some(project) {
        return Err(refuse(format!(
            "`delivery_policy` answered for another project than {project}"
        )));
    }
    if !(fields["revision"].is_null() || fields["revision"].is_u64()) {
        return Err(refuse("`delivery_policy` revision is malformed"));
    }
    let repos = match marker_state(fields.get("repos")) {
        Some("set") => fields["repos"]["repos"]
            .as_array()
            .ok_or_else(|| refuse("`delivery_policy` repos has no list"))?,
        Some("not_stored") => {
            return Err(refuse(format!(
                "the hosted org stores no repos for project {project}; nothing proves the \
                 PR's repository belongs to it — the owner records them with \
                 `cadence issue project delivery {project} --repo owner/name`"
            )))
        }
        _ => return Err(refuse("`delivery_policy` repos is malformed")),
    };
    let remotes = repos
        .iter()
        .map(|r| {
            r.as_str()
                .filter(|r| valid_repo(r))
                .map(|r| format!("github.com/{r}"))
                .ok_or_else(|| {
                    refuse("`delivery_policy` repos holds an entry that is not owner/name")
                })
        })
        .collect::<Result<Vec<_>>>()?;
    if remotes.is_empty() {
        return Err(refuse(format!(
            "`delivery_policy` declares no repos for project {project}"
        )));
    }
    let delivery = match marker_state(fields.get("delivery")) {
        Some("set") => Some(
            fields["delivery"]["text"]
                .as_str()
                .filter(|t| !t.trim().is_empty())
                .ok_or_else(|| refuse("`delivery_policy` delivery has no text"))?
                .to_string(),
        ),
        Some("absent") => None,
        _ => {
            return Err(refuse(format!(
                "`delivery_policy` delivery for project {project} is not stored or malformed"
            )))
        }
    };
    let approval = match marker_state(fields.get("delivery_approval")) {
        Some("approved") => {
            let record = &fields["delivery_approval"];
            if record["recorded_via"].as_str() != Some("hosted-owner-login") {
                return Err(refuse(
                    "`delivery_policy` approval was not recorded by the hosted owner",
                ));
            }
            let digest = record["digest"]
                .as_str()
                .ok_or_else(|| refuse("`delivery_policy` approval has no digest"))?;
            // The native approval payload: the recorded digest plus the
            // policy it approves. `approved_from` keeps it only when the
            // digest is the native digest of exactly that policy.
            let policy = delivery
                .as_deref()
                .map(|text| delivery_policy::parse(&delivery_policy::section_front(text)))
                .transpose()
                .ok()
                .flatten()
                .flatten();
            policy.map(|p| json!({"delivery_digest": digest, "delivery": p}))
        }
        Some(_) => None,
        None => return Err(refuse("`delivery_policy` delivery_approval is malformed")),
    };
    Ok(ProjectPolicy {
        delivery,
        approval,
        remotes,
    })
}

/// The hosted half of [`RequirementInputs`]. Each method is a fresh read,
/// so the classifier's drift re-read compares two hosted answers.
struct HostedInputs<'a> {
    target: &'a RemoteTarget,
    wake_timeout: u64,
}

impl HostedInputs<'_> {
    fn delivery_policy(&self, project: &str) -> Result<ProjectPolicy> {
        let body = call(
            self.target,
            self.wake_timeout,
            "delivery_policy",
            args(&[("project", json!(project))]),
        )?;
        delivery_policy_answer(&body, project)
    }
}

impl GhRead for HostedInputs<'_> {
    fn gh_read(&self, args: &[&str]) -> Result<String> {
        crate::delivery::gh(crate::delivery::GH, args)
    }
}

impl RequirementInputs for HostedInputs<'_> {
    fn issue_project(&self, issue: &str) -> Result<String> {
        let body = call(
            self.target,
            self.wake_timeout,
            "issue_show",
            args(&[("id", json!(issue))]),
        )?;
        issue_project_answer(&body, issue)
    }

    fn pr_refusal(&self, project: &str, pr_url: &str) -> Result<Option<String>> {
        crate::delivery::pr_refusal_for_remotes(project, pr_url, || {
            Ok(self.delivery_policy(project)?.remotes)
        })
    }

    fn policy(
        &self,
        project: &str,
    ) -> Result<(delivery_policy::Resolved, Option<delivery_policy::Approved>)> {
        let answer = self.delivery_policy(project)?;
        Ok(resolve(project, &answer))
    }
}

/// The daemon's `policy_snapshot` over a hosted answer: the same
/// `approved_from`, `parse_project` and `effective`.
fn resolve(
    project: &str,
    answer: &ProjectPolicy,
) -> (delivery_policy::Resolved, Option<delivery_policy::Approved>) {
    let approved = answer
        .approval
        .as_ref()
        .and_then(delivery_policy::approved_from);
    let resolved = delivery_policy::effective(
        project,
        delivery_policy::parse_project(
            project,
            answer
                .delivery
                .as_deref()
                .map(delivery_policy::section_front)
                .as_deref(),
        )
        .map_err(|e| e.to_string()),
        approved.as_ref(),
    );
    (resolved, approved)
}

pub(crate) fn issue_project_answer(body: &Value, issue: &str) -> Result<String> {
    if body.get("id").and_then(Value::as_str) != Some(issue) {
        return Err(refuse(format!(
            "`issue_show` answered for another issue than {issue}"
        )));
    }
    Ok(text(body, "project", "issue_show")?.to_string())
}

/// A PR reference as the classifier expects it: a URL when the project's one
/// remote can name it, unchanged when the caller already passed one.
///
/// `--pr 1462` is the documented form, and the classifier parses a URL later
/// (to read the PR through `gh`), so the number has to become a URL here —
/// before anything downstream sees it. Several remotes cannot name it: the
/// caller is asked for the URL rather than a repo being guessed.
pub fn pr_url_from(remotes: &[String], pr: &str) -> Result<String> {
    let bare = pr.trim().trim_start_matches('#');
    if bare.is_empty() || !bare.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(pr.to_string());
    }
    match remotes {
        [only] => {
            let slug = only
                .trim()
                .trim_start_matches("github.com/")
                .trim_end_matches('/');
            Ok(format!("https://github.com/{slug}/pull/{bare}"))
        }
        [] => Err(refuse(format!(
            "`pr: {pr}` names no repo, and the project lists no remote to match it against"
        ))),
        _ => Err(refuse(format!(
            "`pr: {pr}` names no repo, and the project has several remotes — pass the full pull request URL"
        ))),
    }
}

/// `cadence delivery requirements` for a hosted org: the daemon's answer
/// shape, with `readiness` null — routine readiness reads the local
/// delivery record, which a hosted org does not have here.
pub fn requirements(
    target: &RemoteTarget,
    wake_timeout: u64,
    issue: &str,
    pr: &str,
    head: &str,
) -> Result<Value> {
    let inputs = HostedInputs {
        target,
        wake_timeout,
    };
    // The classifier parses the PR as a URL, so a bare number is resolved
    // against the project's remote first — never guessed past that.
    let pr = if pr
        .trim()
        .trim_start_matches('#')
        .bytes()
        .all(|b| b.is_ascii_digit())
    {
        let project = inputs.issue_project(issue)?;
        pr_url_from(&inputs.delivery_policy(&project)?.remotes, pr)?
    } else {
        pr.to_string()
    };
    let (mut answer, _) = classify_from(&inputs, &json!({"issue": issue, "pr": pr, "head": head}))?;
    answer["readiness"] = Value::Null;
    // CAD-2001: the marker the merge gate reads to know which evidence scope
    // its later calls must carry. The daemon's own answer has no `origin`, so
    // a gate that sees it knows the org is local; a hosted answer says so, and
    // `scripts/enqueue-reviewed` then passes the project to every
    // project-scoped read. It is the origin of this answer, never a claim
    // about the local record.
    answer["origin"] = json!("hosted");
    Ok(answer)
}

/// `cadence issue project delivery` for a hosted org: record the project's
/// repos and optional `delivery:` section through `delivery_policy_set`.
/// Each repo must be `owner/name` and the section must parse with the
/// native parser before anything is sent; the receipt must echo exactly
/// the project and repos recorded, or the outcome is unknown and the caller
/// reads the project's delivery policy again before repeating it.
pub fn set_delivery(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: &str,
    repos: &[String],
    delivery: Option<&str>,
    fence: Option<(u64, &str)>,
) -> Result<Value> {
    let repos = checked_delivery_inputs(repos, delivery, fence.is_some())?;
    let mut call_args = args(&[("project", json!(project)), ("repos", json!(repos))]);
    if let Some(section) = delivery {
        call_args.insert("delivery".into(), json!(section));
    }
    if let Some((revision, digest)) = fence {
        if !policy_preview_digest(digest) {
            return Err(refuse(
                "--preview-digest must be sha256 followed by 64 lowercase hex digits",
            ));
        }
        call_args.insert(
            "expected_revision".into(),
            json!((revision > 0).then_some(revision)),
        );
        call_args.insert("preview_digest".into(), json!(digest));
    }
    let body = call(target, wake_timeout, "delivery_policy_set", call_args)?;
    set_delivery_answer(&body, project, &repos, delivery)
}

fn policy_preview_digest(digest: &str) -> bool {
    digest.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

pub fn show_delivery(target: &RemoteTarget, wake_timeout: u64, project: &str) -> Result<Value> {
    let body = call(
        target,
        wake_timeout,
        "delivery_policy",
        args(&[("project", json!(project))]),
    )?;
    if body["project"].as_str() != Some(project) || body.get("revision").is_none() {
        return Err(refuse(
            "`delivery_policy` returned no record for the requested project",
        ));
    }
    Ok(body)
}

pub fn preview_delivery(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: &str,
    repos: &[String],
    delivery: Option<&str>,
) -> Result<Value> {
    let repos = checked_delivery_inputs(repos, delivery, true)?;
    let repos: Vec<_> = repos.iter().map(|repo| repo.to_ascii_lowercase()).collect();
    let mut proposal = json!({"repos": repos});
    if let Some(section) = delivery {
        proposal["delivery"] = json!(section);
    }
    let body = call(
        target,
        wake_timeout,
        "delivery_policy",
        args(&[("project", json!(project)), ("proposal", proposal)]),
    )?;
    preview_delivery_answer(body, project, &repos, delivery)
}

fn preview_delivery_answer(
    body: Value,
    project: &str,
    repos: &[String],
    delivery: Option<&str>,
) -> Result<Value> {
    if body["state"].as_str() != Some("preview")
        || body["project"].as_str() != Some(project)
        || !body
            .get("expected_revision")
            .is_some_and(|rev| rev.is_null() || rev.as_u64().is_some_and(|value| value > 0))
        || body["proposal"] != json!({"repos": repos, "delivery": delivery})
        || !body["preview_digest"]
            .as_str()
            .is_some_and(policy_preview_digest)
    {
        return Err(refuse(
            "the board did not preview these exact delivery policy inputs",
        ));
    }
    Ok(body)
}

fn checked_delivery_inputs(
    repos: &[String],
    delivery: Option<&str>,
    allow_profile: bool,
) -> Result<Vec<String>> {
    let repos = set_delivery_repos(repos)?;
    if let Some(section) = delivery {
        let policy = delivery_policy::parse(&delivery_policy::section_front(section))?
            .ok_or_else(|| refuse("the delivery file holds no delivery section"))?;
        if !allow_profile
            && policy.reviews.values().any(|review| {
                matches!(
                    review,
                    delivery_policy::Review::Agent {
                        profile: Some(_),
                        ..
                    }
                )
            })
        {
            return Err(refuse(
                "profile-backed delivery policy requires --expect-rev and --preview-digest from --preview",
            ));
        }
    }
    Ok(repos)
}

fn set_delivery_repos(repos: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for repo in repos {
        let repo = repo.trim();
        if !valid_repo(repo) {
            return Err(refuse(format!("--repo {repo:?} is not owner/name")));
        }
        if !out.iter().any(|r| r.eq_ignore_ascii_case(repo)) {
            out.push(repo.to_string());
        }
    }
    if out.is_empty() {
        return Err(refuse("at least one --repo is required"));
    }
    Ok(out)
}

/// The receipt `{state:"recorded", project, repos, delivery, revision}`
/// must echo exactly what was sent; anything less is an unknown outcome, not
/// a recorded policy.
pub(crate) fn set_delivery_answer(
    body: &Value,
    project: &str,
    repos: &[String],
    delivery: Option<&str>,
) -> Result<Value> {
    check_receipt("delivery_policy_set", || {
        let echoed = body["repos"].as_array().map(|list| {
            list.iter()
                .map(|r| r.as_str().unwrap_or_default().to_ascii_lowercase())
                .collect::<Vec<_>>()
        });
        let asked: Vec<String> = repos.iter().map(|r| r.to_ascii_lowercase()).collect();
        if body["state"].as_str() != Some("recorded")
            || body["project"].as_str() != Some(project)
            || echoed.as_ref() != Some(&asked)
            || body["delivery"].as_str() != delivery
            || (delivery.is_none() && !body["delivery"].is_null())
            || !body["revision"].is_u64()
        {
            return Err(refuse(format!(
                "`delivery_policy_set` receipt does not name exactly project {project} and its repos: {}",
                short(body)
            )));
        }
        Ok(body.clone())
    })
}

// ---- audit approval / scope / approve ---------------------------------------

/// The exact binding every project-scoped gate call carries: the live project
/// scope plus the issue, the PR's repository, its number and the full head.
///
/// CAD-2001: each field is required and travels on every call. The tenant
/// answers only that project's evidence and re-checks the live
/// issue→project relation and the project's declared repo, so a caller that
/// cannot name the project is refused *here* — never answered from a repo's
/// first project, and never from the cwd checkout's origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateBinding {
    pub project: String,
    pub repo: String,
    pub issue: String,
    pub pr: u64,
    pub head: String,
}

impl GateBinding {
    /// Refuse an incomplete binding before a request exists. `head` must
    /// already be the full 40-hex SHA (the CLI's `full_head`), because a
    /// shorter one would let a read bind to another revision.
    pub fn new(project: &str, repo: &str, issue: &str, pr: u64, head: &str) -> Result<Self> {
        let field = |value: &str, name: &str| -> Result<String> {
            let value = value.trim();
            if value.is_empty() || value.chars().any(char::is_control) {
                return Err(refuse(format!(
                    "the hosted gate needs an explicit nonempty {name}: nothing is inferred \
                     from a repo or the cwd — nothing was sent"
                )));
            }
            Ok(value.to_string())
        };
        let project = field(project, "--project")?;
        if !valid_project_key(&project) {
            return Err(refuse(format!(
                "--project {project:?} is not a project key (lowercase letters, digits and \
                 hyphens, starting with a letter or digit) — nothing was sent"
            )));
        }
        let issue = field(issue, "--issue")?;
        let repo = field(repo, "--repo")?;
        if !valid_repo(&repo) {
            return Err(refuse(format!("--repo {repo:?} is not owner/name")));
        }
        let head = head.trim().to_ascii_lowercase();
        if head.len() != 40 || !head.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(refuse("--head must be the full 40-hex SHA"));
        }
        if pr == 0 {
            return Err(refuse("--pr must be a PR number"));
        }
        Ok(Self {
            project,
            repo,
            issue,
            pr,
            head,
        })
    }

    /// The `{project, repo, issue, pr, head}` tuple every project-scoped verb
    /// takes, and nothing else — no authority-shaped field ever rides here.
    fn arguments(&self) -> Map<String, Value> {
        args(&[
            ("project", json!(self.project)),
            ("repo", json!(self.repo)),
            ("issue", json!(self.issue)),
            ("pr", json!(self.pr)),
            ("head", json!(self.head)),
        ])
    }

    /// Refuse an answer that names another project, issue, repo, PR or head.
    /// The project is always required — it is the scope. With `require_all`,
    /// every binding field is required (the answers the tenant documents echo
    /// all five); otherwise a field the answer does not carry is left to the
    /// caller's own checks.
    fn echoes(&self, body: &Value, verb: &str, require_all: bool) -> Result<()> {
        let same = |key: &str, want: &str, required: bool, fold: bool| -> Result<()> {
            let equal = |got: &str| {
                if fold {
                    got.eq_ignore_ascii_case(want)
                } else {
                    got == want
                }
            };
            match body.get(key).and_then(Value::as_str) {
                Some(got) if equal(got) => Ok(()),
                Some(got) => Err(refuse(format!(
                    "`{verb}` answered {key} {got:?}, not {want:?}"
                ))),
                None if required => Err(refuse(format!("`{verb}` answer names no {key}"))),
                None => Ok(()),
            }
        };
        // A project key is an exact scope, never a case-folded match.
        same("project", &self.project, true, false)?;
        same("repo", &self.repo, require_all, true)?;
        same("issue", &self.issue, require_all, true)?;
        same("head", &self.head, require_all, true)?;
        if let Some(pr) = body.get("pr") {
            if pr.as_u64() != Some(self.pr) {
                return Err(refuse(format!(
                    "`{verb}` answered for another PR than {}",
                    self.pr
                )));
            }
        }
        Ok(())
    }

    /// A refusal carries no evidence, so it need not name the project — but a
    /// refusal that names *another* project is not this call's answer.
    fn refusal_scope(&self, body: &Value, verb: &str) -> Result<()> {
        match body.get("project").and_then(Value::as_str) {
            Some(got) if got == self.project => Ok(()),
            Some(got) => Err(refuse(format!(
                "`{verb}` answered for another project than {}: {got:?}",
                self.project
            ))),
            None => Ok(()),
        }
    }
}

/// An exact-head author attestation is never an approval or a queue request.
pub fn review_producer(
    target: &RemoteTarget,
    wake_timeout: u64,
    binding: &GateBinding,
    source: Option<&str>,
    human_only: bool,
    profiles: &[String],
) -> Result<Value> {
    let mut arguments = binding.arguments();
    let mut profiles = profiles.to_vec();
    profiles.sort_unstable();
    let kind = if human_only {
        "human-only"
    } else {
        "profile-assisted"
    };
    let verb = if let Some(source) = source {
        let trimmed = source.trim();
        if trimmed.is_empty()
            || source.len() > 200
            || source.chars().any(char::is_control)
            || trimmed.eq_ignore_ascii_case("user")
            || trimmed.eq_ignore_ascii_case("daemon")
        {
            return Err(refuse(
                "--source must give the owner's producer evidence (1–200 UTF-8 bytes)",
            ));
        }
        if !valid_producer_profiles(kind, profiles.iter().map(|id| Some(id.as_str()))) {
            return Err(refuse(
                "attest with --source and either --human-only or distinct --producer-profile ids",
            ));
        }
        arguments.insert("source".into(), json!(source));
        arguments.insert("kind".into(), json!(kind));
        arguments.insert("profile_ids".into(), json!(profiles));
        "review_producer_attest"
    } else {
        "review_producer"
    };
    let body = call(target, wake_timeout, verb, arguments)?;
    if let Some(source) = source {
        check_receipt(verb, || {
            review_producer_answer(&body, binding, verb)?;
            let producer = &body["producer"];
            if producer["source"].as_str() != Some(source)
                || producer["kind"].as_str() != Some(kind)
                || producer["profile_ids"] != json!(profiles)
                || body["duplicate"].as_bool().is_none()
            {
                return Err(refuse(
                    "producer attestation did not echo the requested evidence",
                ));
            }
            Ok(body)
        })
    } else {
        review_producer_answer(&body, binding, verb)?;
        Ok(body)
    }
}

fn valid_producer_profiles<'a>(
    kind: &str,
    profiles: impl ExactSizeIterator<Item = Option<&'a str>>,
) -> bool {
    const MAX_PRODUCERS: usize = 16;
    match kind {
        "human-only" => return profiles.len() == 0,
        "profile-assisted" if (1..=MAX_PRODUCERS).contains(&profiles.len()) => {}
        _ => return false,
    }
    let mut seen = [""; MAX_PRODUCERS];
    for (index, profile) in profiles.enumerate() {
        let Some(id) = profile.filter(|id| delivery_policy::valid_workspace_profile_id(id)) else {
            return false;
        };
        if seen[..index].contains(&id) {
            return false;
        }
        seen[index] = id;
    }
    true
}

fn review_producer_answer(body: &Value, binding: &GateBinding, verb: &str) -> Result<()> {
    let producer = &body["producer"];
    let tuple = match body["state"].as_str() {
        Some("recorded")
            if producer["kind"]
                .as_str()
                .zip(producer["profile_ids"].as_array())
                .is_some_and(|(kind, ids)| {
                    valid_producer_profiles(kind, ids.iter().map(Value::as_str))
                }) =>
        {
            producer
        }
        Some("not_recorded") if verb == "review_producer" => body,
        _ => {
            return Err(refuse(format!(
                "`{verb}` returned no usable producer state"
            )))
        }
    };
    if tuple["pr"].as_u64() != Some(binding.pr) {
        return Err(refuse(format!("`{verb}` answered for another PR")));
    }
    binding.echoes(tuple, verb, true)
}

/// `cadence audit approval` for a hosted org: `(document, exit code)` in the
/// local command's shape (see [`approval_answer`]). `audit_approval_project`
/// binds the project and the issue the approval authorizes, so an approval
/// recorded for another issue or project can never answer this read.
pub fn approval(
    target: &RemoteTarget,
    wake_timeout: u64,
    binding: &GateBinding,
) -> Result<(Value, i32)> {
    let body = call(
        target,
        wake_timeout,
        "audit_approval_project",
        binding.arguments(),
    )?;
    approval_answer(&body, binding)
}

/// The contract answer is `{state:"in-force", project, issue, approval_id,
/// source, action, recorded_via}` or `{state:"missing", project, reason}`.
/// The verb binds the exact `{project, issue, repo, pr, head}` it was asked;
/// an answer that also names them must name exactly those.
///
/// Keys outside the contract are ignored, not refused: a newer service may add
/// an informational field (CAD-1987: `note` on a recorded answer), and the
/// gate's meaning comes only from the fields checked here. Nothing an extra key
/// says is echoed — the printed `verified` and `note` are this client's.
pub(crate) fn approval_answer(body: &Value, binding: &GateBinding) -> Result<(Value, i32)> {
    let verb = "audit_approval_project";
    body.as_object()
        .ok_or_else(|| refuse(format!("`{verb}` answer is not an object")))?;
    binding.echoes(body, verb, false)?;
    if body
        .get("action")
        .is_some_and(|a| a.as_str() != Some("merge"))
    {
        return Err(refuse(format!("`{verb}` answer is not a merge approval")));
    }
    let state = text(body, "state", verb)?;
    if state == "in-force" {
        if body.get("reason").is_some() {
            return Err(refuse(format!("`{verb}` in-force answer carries a reason")));
        }
        // The issue is part of the approval's identity: an in-force answer
        // that does not name it cannot prove which ticket it authorizes.
        if body.get("issue").and_then(Value::as_str) != Some(binding.issue.as_str()) {
            return Err(refuse(format!(
                "`{verb}` in-force answer does not name issue {}",
                binding.issue
            )));
        }
        if body.get("action").and_then(Value::as_str) != Some("merge") {
            return Err(refuse(format!(
                "`{verb}` in-force answer names no merge action"
            )));
        }
        let id = text(body, "approval_id", verb)?;
        let source = text(body, "source", verb)?;
        let via = text(body, "recorded_via", verb)?;
        let mut doc = json!({"state": "in-force", "approval_id": id, "source": source,
                             "action": "merge", "recorded_via": via, "verified": false,
                             "note": crate::delivery::APPROVAL_UNVERIFIED});
        // CAD-2209: the board's head-pinned revise acceptance rides the same
        // answer; dropping it here is what kept the gate's lift unreachable.
        if let Some(accepts) = body.get("accepts_revise").filter(|v| v.is_object()) {
            doc["accepts_revise"] = accepts.clone();
        }
        return Ok((doc, 0));
    }
    if body.get("approval_id").is_some() {
        return Err(refuse(format!(
            "`{verb}` answer is {state:?} but names an approval"
        )));
    }
    let reason = text(body, "reason", verb)?;
    let mut doc = json!({"state": state, "reason": reason});
    if let Some(accepts) = body.get("accepts_revise").filter(|v| v.is_object()) {
        doc["accepts_revise"] = accepts.clone();
    }
    Ok((doc, 1))
}

/// `cadence audit scope` for a hosted org: `(document, exit code)` in the
/// local command's shape. Exit 0 only for an `ok` answer about this issue.
pub fn scope(target: &RemoteTarget, wake_timeout: u64, issue: &str) -> Result<(Value, i32)> {
    let body = call(
        target,
        wake_timeout,
        "audit_scope",
        args(&[("issue", json!(issue))]),
    )?;
    scope_answer(&body, issue)
}

/// `cadence audit verdict` (CAD-1542, AOS-473, CAD-2001) for a hosted org:
/// record one reviewer's verdict for exactly this project, repo, issue, PR and
/// head. The board takes the reviewer from the authenticated caller, never
/// from an argument, and binds the row to the owner's project eligibility and
/// workspace identity attestation for that caller (AOS-473: a repeat of the
/// same kind, head and findings returns the latest row with
/// `duplicate: true`; a changed one appends a correction).
#[allow(clippy::too_many_arguments)]
pub fn verdict(
    target: &RemoteTarget,
    wake_timeout: u64,
    binding: &GateBinding,
    kind: &str,
    outcome: &str,
    title_outcome: &str,
    section_outcome: &str,
    risk: &str,
    body: &str,
) -> Result<Value> {
    let mut call_args = binding.arguments();
    call_args.insert("kind".into(), json!(kind));
    call_args.insert("outcome".into(), json!(outcome));
    call_args.insert("title_outcome".into(), json!(title_outcome));
    call_args.insert("section_outcome".into(), json!(section_outcome));
    call_args.insert("risk".into(), json!(risk));
    call_args.insert("body".into(), json!(body));
    let answer = call(target, wake_timeout, "audit_verdict_project", call_args)?;
    verdict_answer(
        &answer,
        binding,
        kind,
        outcome,
        title_outcome,
        section_outcome,
    )
}

/// The receipt `{state:"recorded", duplicate, project, repo, issue, pr, head,
/// reviewer_id, github_login, identity_source, verdict}` must name exactly the
/// binding and verdict that was sent. A receipt that does not is not evidence
/// this verdict landed: the outcome is unknown, so the caller re-reads the
/// verdicts for the same head instead of printing a success or repeating it.
fn verdict_answer(
    body: &Value,
    binding: &GateBinding,
    kind: &str,
    outcome: &str,
    title_outcome: &str,
    section_outcome: &str,
) -> Result<Value> {
    let verb = "audit_verdict_project";
    check_receipt(verb, || {
        if body["state"].as_str() != Some("recorded") {
            return Err(refuse(format!(
                "`{verb}` did not record the verdict: {}",
                short(body)
            )));
        }
        binding.echoes(body, verb, true)?;
        if !body["duplicate"].is_boolean() {
            return Err(refuse(format!("`{verb}` receipt has no duplicate flag")));
        }
        // AOS-727: an agent reviewer profile files with no GitHub login; an
        // owner-attested identity must name a valid one. Any other source is
        // not evidence this reader knows how to check.
        match body["identity_source"].as_str() {
            Some("owner-attested") => {
                let login = text(body, "github_login", verb)?;
                if !valid_login(login) {
                    return Err(refuse(format!(
                        "`{verb}` receipt names github_login {login:?}, which is not a GitHub login"
                    )));
                }
            }
            Some("agent-profile") => {
                if body.get("github_login").is_some_and(|v| !v.is_null()) {
                    return Err(refuse(format!(
                        "`{verb}` agent-profile receipt names a github_login: {}",
                        short(body)
                    )));
                }
            }
            _ => {
                return Err(refuse(format!(
                    "`{verb}` receipt does not name an owner-attested or agent-profile identity"
                )))
            }
        }
        let reviewer = text(body, "reviewer_id", verb)?;
        let note = body
            .get("verdict")
            .filter(|note| note.is_object())
            .ok_or_else(|| refuse(format!("`{verb}` receipt has no verdict row")))?;
        // The note row is the tenant's verdict entry: it carries the project and
        // repo, not the issue/PR/head tuple (those are on the receipt), so only
        // the fields it does carry are checked.
        binding.echoes(note, verb, false)?;
        if note["kind"].as_str() != Some(kind)
            || note["outcome"].as_str() != Some(outcome)
            || note["title_outcome"].as_str() != Some(title_outcome)
            || note["section_outcome"].as_str() != Some(section_outcome)
            || note["reviewer_id"].as_str() != Some(reviewer)
        {
            return Err(refuse(format!(
                "`{verb}` receipt does not echo the verdict sent: {}",
                short(note)
            )));
        }
        Ok(body.clone())
    })
}

/// `cadence audit verdicts` (CAD-1946, AOS-473, CAD-2001) for a hosted org:
/// the org's own read of this project's verdicts naming this issue, repo, PR
/// and full head. The tenant re-checks the live issue→project relation and the
/// project's declared repo, so a moved or removed issue answers a refusal, not
/// countable evidence. A refused or unreadable answer is exit 1 — never the
/// notes folder on this machine, which would answer an empty list and read as
/// "nothing was filed".
///
/// `include_body` (CAD-2150) is the operator's `--body`: it also asks for each
/// note's review text. The merge gate never sets it, so its request and the
/// document it parses are exactly what they were. A board that predates the
/// field refuses it with [`VERDICT_BODY_UNSUPPORTED`]; the read is then repeated
/// without it, so the rows still print and `bodies` says the text is not shown.
pub fn verdicts(
    target: &RemoteTarget,
    wake_timeout: u64,
    binding: &GateBinding,
    include_body: bool,
) -> Result<(Value, i32)> {
    verdicts_with(
        &mut |asked| call(target, wake_timeout, "audit_verdicts_project", asked),
        binding,
        include_body,
    )
}

/// One `audit_verdicts_project` read: the arguments in, the board's body out.
type VerdictRead<'a> = &'a mut dyn FnMut(Map<String, Value>) -> Result<Value>;

/// [`verdicts`] over an injectable read, so a test can stand in for the board.
/// At most four reads: agent+body, body, agent, plain.
fn verdicts_with(
    read: VerdictRead<'_>,
    binding: &GateBinding,
    include_body: bool,
) -> Result<(Value, i32)> {
    if !include_body {
        let body = call_verdicts(read, binding.arguments())?;
        return verdicts_answer(&body, binding);
    }
    let mut asked = binding.arguments();
    asked.insert("include_body".to_string(), json!(true));
    match call_verdicts(read, asked) {
        Ok(body) => verdicts_answer_with_bodies(&body, binding),
        Err(Error::Structured(s)) if s.code == crate::remote_cli::VERDICT_BODY_UNSUPPORTED => {
            crate::output::eprint_line(
                "audit verdicts: this board predates review text, so the findings are not \
                 shown; the rows below are unchanged",
            );
            let body = call_verdicts(read, binding.arguments())?;
            let (mut doc, code) = verdicts_answer(&body, binding)?;
            doc["bodies"] = json!("unavailable: the board predates review text");
            Ok((doc, code))
        }
        Err(other) => Err(other),
    }
}

/// The verdict read, asking for agent reviewers' verdicts too (AOS-727). A
/// board that predates `include_agent_reviews` refuses the field as an invalid
/// request; the read is then repeated without it, so such a board answers
/// exactly what it did before and no agent row can appear.
fn call_verdicts(read: VerdictRead<'_>, mut asked: Map<String, Value>) -> Result<Value> {
    let plain = asked.clone();
    asked.insert("include_agent_reviews".to_string(), json!(true));
    match read(asked) {
        Err(Error::Structured(s))
            if s.code == crate::remote_cli::VERDICT_AGENT_REVIEWS_UNSUPPORTED =>
        {
            read(plain)
        }
        other => other,
    }
}

/// Most of one note's review text printed (the board already bounds it; this
/// is the client's own limit on untrusted input).
const VERDICT_BODY_PRINT_MAX: usize = 16 * 1024;

/// Text a person does not see but an agent reading the same output does:
/// Unicode's format characters (category Cf), its default-ignorable code points
/// (which include the variation selectors that can spell out a whole message)
/// and the two line separators. Listed here because the standard library has no
/// lookup for either; `hides_text` in `scripts/enqueue-reviewed` refuses Cf in a
/// ticket body.
fn hides_text(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{115F}'..='\u{1160}'
            | '\u{17B4}'..='\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E0FFF}'
    )
}

/// One board-supplied character as it may be printed.
fn printable_char(c: char) -> char {
    if (c.is_control() && c != '\n' && c != '\t') || hides_text(c) {
        '\u{FFFD}'
    } else {
        c
    }
}

/// Board-supplied review text for a terminal or an agent: anything
/// [`printable_char`] refuses becomes U+FFFD, which also marks joiners and soft
/// hyphens in ordinary text; the length is bounded at a character boundary.
fn printable_body(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().map(printable_char) {
        if out.len() + c.len_utf8() > VERDICT_BODY_PRINT_MAX {
            break;
        }
        out.push(c);
    }
    out
}

/// The validated answer plus each row's review text. The gate's
/// [`verdict_entry`] builds the row and ignores `body`, so the text can neither
/// change what a row says nor make a refused row pass; it is attached here, by
/// position, only for the operator's print. A row without a usable `body` (a
/// board that ignored the field) simply has none, and `bodies` says so.
pub(crate) fn verdicts_answer_with_bodies(
    body: &Value,
    binding: &GateBinding,
) -> Result<(Value, i32)> {
    let (mut doc, code) = verdicts_answer(body, binding)?;
    if code != 0 {
        return Ok((doc, code));
    }
    let raw = body["verdicts"].as_array().cloned().unwrap_or_default();
    let mut missing = false;
    if let Some(rows) = doc["verdicts"].as_array_mut() {
        for (entry, row) in rows.iter_mut().zip(raw.iter()) {
            match row.get("body") {
                Some(Value::String(text)) => {
                    let shown = printable_body(text);
                    entry["body_truncated"] = json!(
                        row["body_truncated"] == json!(true)
                            || shown.chars().count() < text.chars().count()
                    );
                    entry["body"] = json!(shown);
                }
                Some(Value::Null) => entry["body"] = Value::Null,
                _ => missing = true,
            }
        }
    }
    doc["bodies"] = json!(if missing {
        "unavailable: the board sent no review text"
    } else {
        "included"
    });
    Ok((doc, code))
}

/// The kinds a hosted row may name. `spec` is retired by AOS-473 but a row
/// stored before it keeps its kind on read-back; the gate counts only the
/// recognised kinds.
const VERDICT_KINDS: [&str; 6] = [
    "standards",
    "spec-security",
    "spec",
    "combined",
    "browser-qa",
    "other",
];

/// One hosted verdict row in the contract's entry shape, so the gate reads
/// one document shape from both origins. The binding is part of the evidence:
/// a row whose repo is not the requested one, whose `reviewer_id` or
/// `github_login` is empty, or whose login is not a GitHub login, proves
/// nothing and refuses the whole answer. A `workflow-oidc` row (CAD-2081) is
/// the one shape with no login; it carries its run fields instead. Whether its
/// principal may count is the gate's allowlist, not this reader's.
fn verdict_entry(row: &Value, repo: &str, verb: &str) -> Result<Value> {
    let kind = row_text(row, "kind", verb)?;
    if !VERDICT_KINDS.contains(&kind) {
        return Err(refuse(format!("`{verb}` row names kind {kind:?}")));
    }
    if !row["repo"]
        .as_str()
        .is_some_and(|r| r.eq_ignore_ascii_case(repo))
    {
        return Err(refuse(format!(
            "`{verb}` row names another repo than {repo}: {}",
            short_row(row)
        )));
    }
    // CAD-2081: where the reviewer identity came from. The row contract is the
    // tenant's `projectVerdictEntry`; this is its one reader. A row without the
    // field is an owner-attested one, as before.
    let identity_source = match row.get("identity_source") {
        None | Some(Value::Null) => "owner-attested",
        Some(Value::String(s))
            if s == "owner-attested"
                || s == "workflow-oidc"
                || s == "agent-profile"
                || s == "assigned-review" =>
        {
            s.as_str()
        }
        Some(other) => {
            return Err(refuse(format!(
                "`{verb}` row names identity_source {}",
                short(other)
            )))
        }
    };
    let workflow = identity_source == "workflow-oidc";
    let assigned = identity_source == "assigned-review";
    let login = if workflow || identity_source == "agent-profile" || assigned {
        // A workflow principal, an agent reviewer profile (AOS-727, where
        // `reviewer` is the `agent_ap_<id>` subject), or a policy-assigned
        // review (`assigned-review`) is not a person: it has no login, and a
        // row that names one is contradicting itself.
        if row.get("github_login").is_some_and(|v| !v.is_null()) {
            return Err(refuse(format!(
                "`{verb}` {identity_source} row names a github_login: {}",
                short_row(row)
            )));
        }
        None
    } else {
        let login = row_text(row, "github_login", verb)?;
        if !valid_login(login) {
            return Err(refuse(format!(
                "`{verb}` row names github_login {login:?}, which is not a GitHub login"
            )));
        }
        Some(login)
    };
    let risk = row["risk"]
        .as_str()
        .ok_or_else(|| refuse(format!("`{verb}` row has no risk: {}", short_row(row))))?;
    let mut entry = json!({
        "name": row_text(row, "name", verb)?,
        "stamp": row_text(row, "stamp", verb)?,
        "reviewer": row_text(row, "reviewer", verb)?,
        "reviewer_id": row_text(row, "reviewer_id", verb)?,
        "repo": repo,
        "kind": kind,
        "outcome": row_text(row, "outcome", verb)?,
        "title_outcome": row_text(row, "title_outcome", verb)?,
        "section_outcome": row_text(row, "section_outcome", verb)?,
        "risk": risk,
        "identity_source": identity_source,
    });
    if let Some(login) = login {
        entry["github_login"] = json!(login);
    }
    const WORKFLOW_FIELDS: [&str; 5] = ["run_id", "run_attempt", "workflow_sha", "jti", "base_sha"];
    let has_workflow = if workflow {
        true
    } else if assigned {
        WORKFLOW_FIELDS
            .iter()
            .any(|field| row.get(*field).is_some_and(|v| !v.is_null()))
    } else {
        false
    };
    if has_workflow {
        // The run that filed it, so the evidence names a job, not just a name.
        // `base_sha` is the base commit the tenant read when it filed; the
        // tenant refuses to file for any base but main.
        for field in WORKFLOW_FIELDS {
            entry[field] = json!(row_text(row, field, verb)?);
        }
    }
    if assigned {
        let has_assignment = ["assignment_id", "assignment_slot", "assignment_generation"]
            .iter()
            .any(|field| row.get(*field).is_some_and(|v| !v.is_null()));
        if has_assignment {
            entry["assignment_id"] = json!(row_text(row, "assignment_id", verb)?);
            entry["assignment_slot"] = json!(row_text(row, "assignment_slot", verb)?);
            let generation = row
                .get("assignment_generation")
                .and_then(|v| v.as_i64())
                .filter(|&n| n >= 1)
                .ok_or_else(|| {
                    refuse(format!(
                        "`{verb}` assigned-review row has invalid assignment_generation: {}",
                        short_row(row)
                    ))
                })?;
            entry["assignment_generation"] = json!(generation);
        }
    }
    Ok(entry)
}

/// The answer must be a hosted document about exactly this project, issue,
/// repo, PR and head. `origin` is what makes the gate apply the attested rule:
/// an answer without it, or one claiming another origin, is refused here
/// rather than passed on as local notes. The tenant echoes all five binding
/// fields, so all five are required here.
pub(crate) fn verdicts_answer(body: &Value, binding: &GateBinding) -> Result<(Value, i32)> {
    let verb = "audit_verdicts_project";
    let state = text(body, "state", verb)?;
    if state != "ok" {
        // A refusal carries no evidence; it must still never be another
        // project's answer.
        binding.refusal_scope(body, verb)?;
        let reason = body["reason"].as_str().unwrap_or(state);
        return Ok((json!({"state": state, "reason": reason}), 1));
    }
    match body["origin"].as_str() {
        Some("hosted") => {}
        Some(origin) => {
            return Err(refuse(format!(
                "`{verb}` answered origin {origin:?}, not \"hosted\""
            )))
        }
        None => return Err(refuse(format!("`{verb}` answer has no origin marker"))),
    }
    binding.echoes(body, verb, true)?;
    let verdicts = body["verdicts"]
        .as_array()
        .ok_or_else(|| refuse(format!("`{verb}` answer has no verdicts list")))?
        .iter()
        .map(|row| verdict_entry(row, &binding.repo, verb))
        .collect::<Result<Vec<_>>>()?;
    let skipped = body["skipped"]
        .as_array()
        .ok_or_else(|| refuse(format!("`{verb}` answer has no skipped list")))?
        .clone();
    Ok((
        json!({
            "state": "ok",
            "origin": "hosted",
            "project": binding.project,
            "repo": binding.repo,
            "issue": binding.issue,
            "pr": binding.pr,
            "head": binding.head,
            "verdicts": verdicts,
            "skipped": skipped,
        }),
        0,
    ))
}

mod approval_requests;
mod decisions;
mod projects;
mod reviewers;

#[allow(unused_imports)]
pub(crate) use approval_requests::approval_request_decide_answer;
#[allow(unused_imports)]
pub use approval_requests::{
    approval_request_create, approval_request_create_answer, approval_request_decide,
    approval_request_list, approval_request_read, truncate_utf8_bytes, valid_approval_id,
    valid_approval_short_code, valid_delivery_text,
};
#[allow(unused_imports)]
pub use decisions::{accept_revise, approve, delivery_check, delivery_enqueue, findings};
#[allow(unused_imports)]
pub(crate) use decisions::{
    accept_revise_answer, approve_answer, delivery_check_answer, delivery_enqueue_answer,
    findings_answer, scope_answer,
};
#[allow(unused_imports)]
pub use projects::{
    approve_delegated_project, approve_scope_project, designate_project, designations_project,
    digest_project, revoke_project, scope_project,
};
#[allow(unused_imports)]
pub(crate) use projects::{
    approve_delegated_project_answer, approve_scope_project_answer, designate_project_answer,
    designations_project_answer, digest_project_answer, revoke_project_answer,
    scope_project_answer,
};
#[allow(unused_imports)]
pub use reviewers::{identities, reviewers, set_identities, set_reviewers, valid_project_key};
#[allow(unused_imports)]
pub(crate) use reviewers::{
    identities_answer, reviewers_answer, set_identities_answer, set_reviewers_answer,
};

#[cfg(test)]
mod tests;
