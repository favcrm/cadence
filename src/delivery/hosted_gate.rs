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

fn refuse(why: impl std::fmt::Display) -> Error {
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
fn check_receipt(verb: &str, check: impl FnOnce() -> Result<Value>) -> Result<Value> {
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
fn call(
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

fn short(body: &Value) -> String {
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

fn args(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), v.clone()))
        .collect()
}

fn text<'a>(body: &'a Value, key: &str, verb: &str) -> Result<&'a str> {
    body.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| refuse(format!("`{verb}` answer has no {key}")))
}

/// The same check for one row of an answer's list, so a refusal names the row
/// field rather than the whole answer.
fn row_text<'a>(row: &'a Value, key: &str, verb: &str) -> Result<&'a str> {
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
                             "note": crate::audit::APPROVAL_UNVERIFIED});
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

// ---- project eligibility and identity attestations (AOS-473, CAD-2001) -----

/// A project key: the tenant's `projectKeySchema`. The key is the scope, so it
/// is validated before a request rather than after a refusal.
pub fn valid_project_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    (1..=32).contains(&bytes.len())
        && bytes[0] != b'-'
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// A workspace principal id: the tenant's `HOSTED_ID_PATTERN`.
fn valid_subject_id(id: &str) -> bool {
    (1..=200).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// One eligibility row of a project: the principal the owner admitted, the
/// GitHub login the workspace attests for it (null until the owner attests
/// one), and when the eligibility was recorded. The join is the point: an
/// unbound principal stays visible as `github_login: null` instead of
/// disappearing, because its verdicts cannot count yet.
fn eligibility_row(row: &Value, project: &str, verb: &str) -> Result<Value> {
    if let Some(named) = row.get("project").and_then(Value::as_str) {
        if named != project {
            return Err(refuse(format!(
                "`{verb}` row names project {named:?}, not {project:?}"
            )));
        }
    }
    let subject = row_text(row, "subject_id", verb)?;
    if !valid_subject_id(subject) {
        return Err(refuse(format!(
            "`{verb}` row names subject_id {subject:?}, which is not a principal id"
        )));
    }
    let login = match row.get("github_login") {
        None | Some(Value::Null) => Value::Null,
        Some(login) => {
            let login = login.as_str().filter(|l| valid_login(l)).ok_or_else(|| {
                refuse(format!(
                    "`{verb}` row names github_login {login:?}, which is not a GitHub login"
                ))
            })?;
            json!(login.to_ascii_lowercase())
        }
    };
    Ok(json!({
        "project": project,
        "subject_id": subject,
        "github_login": login,
        "recorded_at": row_text(row, "recorded_at", verb)?,
    }))
}

/// `cadence audit reviewers` for a hosted org: one project's eligibility map
/// joined to the workspace identity attestation. `audit_reviewers_project`
/// takes exactly the project, so the caller must name it — a repo never picks
/// one, and a project with no proven policy is refused rather than answered
/// empty.
pub fn reviewers(target: &RemoteTarget, wake_timeout: u64, project: &str) -> Result<(Value, i32)> {
    let body = call(
        target,
        wake_timeout,
        "audit_reviewers_project",
        args(&[("project", json!(project))]),
    )?;
    reviewers_answer(&body, project)
}

pub(crate) fn reviewers_answer(body: &Value, project: &str) -> Result<(Value, i32)> {
    let verb = "audit_reviewers_project";
    let state = text(body, "state", verb)?;
    if state != "ok" {
        // A refusal carries no evidence, but it must not be another project's.
        if let Some(named) = body.get("project").and_then(Value::as_str) {
            if named != project {
                return Err(refuse(format!(
                    "`{verb}` answered for another project than {project}: {named:?}"
                )));
            }
        }
        let reason = body["reason"].as_str().unwrap_or(state);
        return Ok((json!({"state": state, "reason": reason}), 1));
    }
    if body["project"].as_str() != Some(project) {
        return Err(refuse(format!(
            "`{verb}` answered for another project than {project}"
        )));
    }
    let rows = body["reviewers"]
        .as_array()
        .ok_or_else(|| refuse(format!("`{verb}` answer has no reviewers list")))?
        .iter()
        .map(|row| eligibility_row(row, project, verb))
        .collect::<Result<Vec<_>>>()?;
    Ok((
        json!({"state": "ok", "project": project, "reviewers": rows}),
        0,
    ))
}

/// `cadence audit reviewers set` for a hosted org: replace one project's whole
/// eligibility map. The tenant checks the live owner and the `audit.approve`
/// scope; the receipt must name exactly the project and principals sent, or
/// the outcome is unknown and the caller re-reads the map before repeating the
/// write — an eligibility change that was not recorded must never read as
/// recorded. Zero principals is a real replacement (it clears
/// the project), not a no-op.
pub fn set_reviewers(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: &str,
    subjects: &[String],
) -> Result<Value> {
    let rows: Vec<Value> = subjects
        .iter()
        .map(|subject| json!({"subject_id": subject}))
        .collect();
    let body = call(
        target,
        wake_timeout,
        "audit_reviewers_project_set",
        args(&[("project", json!(project)), ("reviewers", json!(rows))]),
    )?;
    set_reviewers_answer(&body, project, subjects)
}

pub(crate) fn set_reviewers_answer(
    body: &Value,
    project: &str,
    subjects: &[String],
) -> Result<Value> {
    let verb = "audit_reviewers_project_set";
    check_receipt(verb, || {
        if body["state"].as_str() != Some("recorded") {
            return Err(refuse(format!(
                "`{verb}` did not record the eligibility map: {}",
                short(body)
            )));
        }
        if body["project"].as_str() != Some(project) {
            return Err(refuse(format!(
                "`{verb}` receipt names another project than {project}"
            )));
        }
        let rows = body["reviewers"]
            .as_array()
            .ok_or_else(|| refuse(format!("`{verb}` receipt has no reviewers list")))?
            .iter()
            .map(|row| eligibility_row(row, project, verb))
            .collect::<Result<Vec<_>>>()?;
        // The receipt proves the map that now stands: exactly the principals sent.
        let mut recorded: Vec<&str> = rows
            .iter()
            .filter_map(|row| row["subject_id"].as_str())
            .collect();
        let mut sent: Vec<&str> = subjects.iter().map(String::as_str).collect();
        recorded.sort_unstable();
        sent.sort_unstable();
        if recorded != sent {
            return Err(refuse(format!(
                "`{verb}` receipt does not echo the {} principal(s) sent",
                subjects.len()
            )));
        }
        Ok(json!({"state": "recorded", "project": project, "reviewers": rows}))
    })
}

/// One workspace identity attestation: the principal, the GitHub login the
/// owner attested for it, and when. This is an attestation the gate counts
/// against the PR author — never a claim of OAuth verification.
fn identity_row(row: &Value, verb: &str) -> Result<Value> {
    let subject = row_text(row, "subject_id", verb)?;
    if !valid_subject_id(subject) {
        return Err(refuse(format!(
            "`{verb}` row names subject_id {subject:?}, which is not a principal id"
        )));
    }
    let login = row_text(row, "github_login", verb)?;
    if !valid_login(login) {
        return Err(refuse(format!(
            "`{verb}` row names github_login {login:?}, which is not a GitHub login"
        )));
    }
    if row["identity_source"].as_str() != Some("owner-attested") {
        return Err(refuse(format!(
            "`{verb}` row is not an owner-attested identity"
        )));
    }
    Ok(json!({
        "subject_id": subject,
        "github_login": login.to_ascii_lowercase(),
        "attested_by": row.get("attested_by").and_then(Value::as_str),
        "attested_at": row_text(row, "attested_at", verb)?,
    }))
}

/// `cadence audit identities` for a hosted org: the workspace owner's
/// principal→GitHub-login attestation map. The tenant admits it for the live
/// human owner only, so an agent's answer is a refusal, never an empty map.
pub fn identities(target: &RemoteTarget, wake_timeout: u64) -> Result<(Value, i32)> {
    let body = call(target, wake_timeout, "audit_identities", Map::new())?;
    identities_answer(&body)
}

pub(crate) fn identities_answer(body: &Value) -> Result<(Value, i32)> {
    let verb = "audit_identities";
    let state = text(body, "state", verb)?;
    if state != "ok" {
        let reason = body["reason"].as_str().unwrap_or(state);
        return Ok((json!({"state": state, "reason": reason}), 1));
    }
    let rows = body["identities"]
        .as_array()
        .ok_or_else(|| refuse(format!("`{verb}` answer has no identities list")))?
        .iter()
        .map(|row| identity_row(row, verb))
        .collect::<Result<Vec<_>>>()?;
    Ok((json!({"state": "ok", "identities": rows}), 0))
}

/// `cadence audit identities set` for a hosted org: replace the workspace's
/// owner-attested identity map. The receipt must echo exactly the rows sent
/// (the tenant lowercases each login) or the outcome is unknown: the caller
/// re-reads the map before repeating the write, because an attestation that
/// was not recorded must never read as recorded.
pub fn set_identities(
    target: &RemoteTarget,
    wake_timeout: u64,
    identities: &[(String, String)],
) -> Result<Value> {
    let rows: Vec<Value> = identities
        .iter()
        .map(|(subject, login)| json!({"subject_id": subject, "github_login": login}))
        .collect();
    let body = call(
        target,
        wake_timeout,
        "audit_identities_set",
        args(&[("identities", json!(rows))]),
    )?;
    set_identities_answer(&body, identities)
}

pub(crate) fn set_identities_answer(
    body: &Value,
    identities: &[(String, String)],
) -> Result<Value> {
    let verb = "audit_identities_set";
    check_receipt(verb, || {
        if body["state"].as_str() != Some("recorded") {
            return Err(refuse(format!(
                "`{verb}` did not record the identities: {}",
                short(body)
            )));
        }
        let rows = body["identities"]
            .as_array()
            .ok_or_else(|| refuse(format!("`{verb}` receipt has no identities list")))?
            .iter()
            .map(|row| identity_row(row, verb))
            .collect::<Result<Vec<_>>>()?;
        let key = |row: &Value| {
            (
                row["subject_id"].as_str().unwrap_or_default().to_string(),
                row["github_login"]
                    .as_str()
                    .unwrap_or_default()
                    .to_ascii_lowercase(),
            )
        };
        let mut recorded: Vec<(String, String)> = rows.iter().map(key).collect();
        let mut sent: Vec<(String, String)> = identities
            .iter()
            .map(|(subject, login)| (subject.clone(), login.to_ascii_lowercase()))
            .collect();
        recorded.sort();
        sent.sort();
        if recorded != sent {
            return Err(refuse(format!(
                "`{verb}` receipt does not echo the {} identity row(s) sent",
                identities.len()
            )));
        }
        Ok(json!({"state": "recorded", "identities": rows}))
    })
}

pub(crate) fn scope_answer(body: &Value, issue: &str) -> Result<(Value, i32)> {
    let verb = "audit_scope";
    let state = text(body, "state", verb)?;
    if state != "ok" {
        let reason = body["reason"].as_str().unwrap_or(state);
        return Ok((json!({"state": state, "reason": reason}), 1));
    }
    if !body["issue"]
        .as_str()
        .is_some_and(|i| i.eq_ignore_ascii_case(issue))
    {
        return Err(refuse(format!(
            "`{verb}` answered for another issue than {issue}"
        )));
    }
    let rows = body["approvals"]
        .as_array()
        .ok_or_else(|| refuse(format!("`{verb}` answer has no approvals list")))?
        .iter()
        .map(|row| {
            let revoked = row["revoked"]
                .as_bool()
                .ok_or_else(|| refuse(format!("`{verb}` row has no revoked flag")))?;
            Ok(json!({
                "approval_id": text(row, "approval_id", verb)?,
                "digest": text(row, "digest", verb)?,
                "source": text(row, "source", verb)?,
                "recorded_via": text(row, "recorded_via", verb)?,
                "revoked": revoked,
            }))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((json!({"state": "ok", "issue": issue, "approvals": rows}), 0))
}

/// `cadence audit approve` (merge, by the operator) for a hosted org. The
/// project and the issue the approval authorizes both travel with the exact
/// repo, PR and head, and the hosted org decides who may approve. The receipt
/// must name exactly that binding, or the outcome is unknown: an approval
/// recorded for another issue or project is not this head's approval, so the
/// caller re-reads the approval before repeating the write.
pub fn approve(
    target: &RemoteTarget,
    wake_timeout: u64,
    binding: &GateBinding,
    source: &str,
    standing: bool,
) -> Result<Value> {
    let mut call_args = binding.arguments();
    call_args.insert("source".into(), json!(source));
    if standing {
        call_args.insert("standing".into(), json!(true));
    }
    let body = call(target, wake_timeout, "audit_approve_project", call_args)?;
    approve_answer(&body, binding, source, standing)
}

pub(crate) fn approve_answer(
    body: &Value,
    binding: &GateBinding,
    source: &str,
    standing: bool,
) -> Result<Value> {
    let verb = "audit_approve_project";
    check_receipt(verb, || {
        if body["state"].as_str() != Some("recorded") || body["action"].as_str() != Some("merge") {
            return Err(refuse(format!(
                "`{verb}` did not record a merge approval: {}",
                short(body)
            )));
        }
        binding.echoes(body, verb, false)?;
        // The issue is part of the approval's identity: a receipt that names
        // another ticket (or none) does not prove this merge was approved.
        if body["issue"].as_str() != Some(binding.issue.as_str()) {
            return Err(refuse(format!(
                "`{verb}` receipt does not name issue {}",
                binding.issue
            )));
        }
        if body["head_sha"].as_str() != Some(binding.head.as_str())
            || body["scope"]["pr"].as_u64() != Some(binding.pr)
            || !body["scope"]["repo"]
                .as_str()
                .is_some_and(|r| r.eq_ignore_ascii_case(&binding.repo))
        {
            return Err(refuse(format!(
                "`{verb}` receipt does not name exactly {}#{} at {}",
                binding.repo, binding.pr, binding.head
            )));
        }
        if body["source"].as_str() != Some(source) {
            return Err(refuse(format!("`{verb}` receipt names another source")));
        }
        let approval_id = text(body, "approval_id", verb)?.to_string();
        text(body, "recorded_via", verb)?;
        if !body["duplicate"].is_boolean() {
            return Err(refuse(format!("`{verb}` receipt has no duplicate flag")));
        }
        // CAD-2843: a standing approval's receipt names the outcome for the
        // same approval. A receipt that does not is not proof the wait was
        // armed, so the caller re-reads the approval before repeating.
        if standing {
            let reported = body.get("standing").ok_or_else(|| {
                refuse(format!(
                    "`{verb}` receipt does not report the standing outcome; the approval may be \
                     recorded — read it back before repeating"
                ))
            })?;
            if reported["approval_id"].as_str() != Some(approval_id.as_str()) {
                return Err(refuse(format!(
                    "`{verb}` standing outcome names another approval"
                )));
            }
            const STATES: [&str; 10] = [
                "off",
                "waiting",
                "enqueued",
                "already_enqueued",
                "not_standing",
                "not_found",
                "refused",
                "head_moved",
                "expired",
                "revoked",
            ];
            let state = reported["state"]
                .as_str()
                .ok_or_else(|| refuse(format!("`{verb}` standing outcome has no state")))?;
            if !STATES.contains(&state) {
                return Err(refuse(format!(
                    "`{verb}` standing outcome has unknown state {state}"
                )));
            }
        }
        Ok(body.clone())
    })
}

/// `cadence audit accept-revise` (CAD-2197) for a hosted org: the operator's
/// acceptance of a workflow review's `revise` at exactly this head. The
/// acceptance grants nothing by itself — `scripts/enqueue-reviewed` lifts the
/// workflow-row refusal and still requires every other gate.
pub fn accept_revise(
    target: &RemoteTarget,
    wake_timeout: u64,
    binding: &GateBinding,
    source: &str,
) -> Result<Value> {
    let mut call_args = binding.arguments();
    call_args.insert("source".into(), json!(source));
    let body = call(
        target,
        wake_timeout,
        "audit_accept_revise_project",
        call_args,
    )?;
    accept_revise_answer(&body, binding, source)
}

pub(crate) fn accept_revise_answer(
    body: &Value,
    binding: &GateBinding,
    source: &str,
) -> Result<Value> {
    let verb = "audit_accept_revise_project";
    check_receipt(verb, || {
        if body["state"].as_str() != Some("recorded")
            || body["action"].as_str() != Some("accept-revise")
        {
            return Err(refuse(format!(
                "`{verb}` did not record an acceptance: {}",
                short(body)
            )));
        }
        binding.echoes(body, verb, false)?;
        if body["issue"].as_str() != Some(binding.issue.as_str()) {
            return Err(refuse(format!(
                "`{verb}` receipt does not name issue {}",
                binding.issue
            )));
        }
        if body["head_sha"].as_str() != Some(binding.head.as_str())
            || body["scope"]["pr"].as_u64() != Some(binding.pr)
            || !body["scope"]["repo"]
                .as_str()
                .is_some_and(|r| r.eq_ignore_ascii_case(&binding.repo))
        {
            return Err(refuse(format!(
                "`{verb}` receipt does not name exactly {}#{} at {}",
                binding.repo, binding.pr, binding.head
            )));
        }
        if body["source"].as_str() != Some(source) {
            return Err(refuse(format!("`{verb}` receipt names another source")));
        }
        text(body, "approval_id", verb)?;
        text(body, "recorded_via", verb)?;
        if !body["duplicate"].is_boolean() {
            return Err(refuse(format!("`{verb}` receipt has no duplicate flag")));
        }
        Ok(body.clone())
    })
}

/// `cadence audit findings` (CAD-2201) for a hosted org: the text a workflow
/// review filed at exactly this head. Owner-only on the tenant; this side
/// only refuses an answer that names another binding or carries a body the
/// terminal must not print verbatim.
pub fn findings(
    target: &RemoteTarget,
    wake_timeout: u64,
    binding: &GateBinding,
    kind: Option<&str>,
) -> Result<Value> {
    let mut call_args = binding.arguments();
    if let Some(kind) = kind {
        call_args.insert("kind".into(), json!(kind));
    }
    let body = call(target, wake_timeout, "audit_findings_project", call_args)?;
    findings_answer(&body, binding)
}

pub(crate) fn findings_answer(body: &Value, binding: &GateBinding) -> Result<Value> {
    let verb = "audit_findings_project";
    check_receipt(verb, || {
        if body["state"].as_str() != Some("ok") {
            return Err(refuse(format!(
                "`{verb}` did not answer with findings: {}",
                short(body)
            )));
        }
        binding.echoes(body, verb, true)?;
        let rows = body["findings"]
            .as_array()
            .ok_or_else(|| refuse(format!("`{verb}` answer has no findings list")))?;
        for row in rows {
            for key in ["kind", "name", "outcome", "body"] {
                row_text(row, key, verb)?;
            }
            // The stored body is already sanitised where it was filed; refuse
            // one that would still drive the terminal rather than print it.
            let body_text = row["body"].as_str().unwrap_or_default();
            if body_text
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t')
            {
                return Err(refuse(format!(
                    "`{verb}` row {} carries control characters",
                    row["name"].as_str().unwrap_or("?")
                )));
            }
        }
        Ok(body.clone())
    })
}

// ---- CAD-1946: hosted merge gate evaluator, enqueue, scope/designate/digest/revoke & delegated ----

/// `cadence delivery check` (CAD-1946): server-side read-only merge gate evaluation.
/// Exits 0 iff `state == "pass" && ok == true`; exits 1 with structured `reasons` otherwise.
#[allow(clippy::too_many_arguments)]
pub fn delivery_check(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: Option<&str>,
    issue: Option<&str>,
    repo: &str,
    pr: u64,
    head: Option<&str>,
    browser_qa: bool,
) -> Result<(Value, i32)> {
    let mut call_args = args(&[("repo", json!(repo)), ("pr", json!(pr))]);
    if let Some(p) = project {
        call_args.insert("project".into(), json!(p));
    }
    if let Some(i) = issue {
        call_args.insert("issue".into(), json!(i));
    }
    if let Some(h) = head {
        call_args.insert("head".into(), json!(h));
    }
    if browser_qa {
        call_args.insert("browser_qa".into(), json!(true));
    }
    let body = call(target, wake_timeout, "delivery_check", call_args)?;
    delivery_check_answer(&body, project, issue, repo, pr, head)
}

pub(crate) fn delivery_check_answer(
    body: &Value,
    project: Option<&str>,
    issue: Option<&str>,
    repo: &str,
    pr: u64,
    requested_head: Option<&str>,
) -> Result<(Value, i32)> {
    let verb = "delivery_check";
    let state = text(body, "state", verb)?;
    let ok = body["ok"]
        .as_bool()
        .ok_or_else(|| refuse(format!("`{verb}` answer has no ok boolean")))?;
    if !matches!(state, "pass" | "refused") || (state == "pass") != ok {
        return Err(refuse(format!(
            "`{verb}` answer has inconsistent state/ok: {}",
            short(body)
        )));
    }
    if let Some(p) = project {
        if body["project"].as_str() != Some(p) {
            return Err(refuse(format!(
                "`{verb}` answer names another project than {p}"
            )));
        }
    }
    if let Some(i) = issue {
        if !body["issue"]
            .as_str()
            .is_some_and(|got| got.eq_ignore_ascii_case(i))
        {
            return Err(refuse(format!(
                "`{verb}` answer names another issue than {i}"
            )));
        }
    }
    if !body["repo"]
        .as_str()
        .is_some_and(|r| r.eq_ignore_ascii_case(repo))
        || body["pr"].as_u64() != Some(pr)
    {
        return Err(refuse(format!("`{verb}` answer does not name {repo}#{pr}")));
    }
    if let Some(h) = requested_head {
        if !body["head"]
            .as_str()
            .is_some_and(|got| got.eq_ignore_ascii_case(h))
        {
            return Err(refuse(format!(
                "`{verb}` answer does not pin requested head {h}"
            )));
        }
    }
    let reasons = body["reasons"]
        .as_array()
        .ok_or_else(|| refuse(format!("`{verb}` answer has no reasons array")))?;
    if reasons.iter().any(|r| !r.is_string()) {
        return Err(refuse(format!("`{verb}` answer carries non-string reason")));
    }
    Ok((body.clone(), if ok { 0 } else { 1 }))
}

/// `cadence delivery enqueue` (CAD-1946): evaluate server-side gate, record approval +
/// `tenant_delivery_evidence`, sign `v2` SSHSIG, comment on PR and enable auto-merge.
#[allow(clippy::too_many_arguments)]
pub fn delivery_enqueue(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: Option<&str>,
    issue: Option<&str>,
    repo: &str,
    pr: u64,
    head: &str,
    browser_qa: bool,
    approve_source: Option<&str>,
) -> Result<Value> {
    let mut call_args = args(&[
        ("repo", json!(repo)),
        ("pr", json!(pr)),
        ("head", json!(head)),
    ]);
    if let Some(p) = project {
        call_args.insert("project".into(), json!(p));
    }
    if let Some(i) = issue {
        call_args.insert("issue".into(), json!(i));
    }
    if browser_qa {
        call_args.insert("browser_qa".into(), json!(true));
    }
    if let Some(source) = approve_source {
        call_args.insert("approve_source".into(), json!(source));
    }
    let body = call(target, wake_timeout, "delivery_enqueue", call_args)?;
    delivery_enqueue_answer(
        &body,
        project,
        issue,
        repo,
        pr,
        head,
        approve_source.is_some(),
    )
}

pub(crate) fn delivery_enqueue_answer(
    body: &Value,
    project: Option<&str>,
    issue: Option<&str>,
    repo: &str,
    pr: u64,
    head: &str,
    approve: bool,
) -> Result<Value> {
    let verb = "delivery_enqueue";
    check_receipt(verb, || {
        if body["state"].as_str() != Some("enqueued") || body["ok"].as_bool() != Some(true) {
            return Err(refuse(
                "`delivery_enqueue` returned no usable enqueue receipt",
            ));
        }
        if let Some(p) = project {
            if body["project"].as_str() != Some(p) {
                return Err(refuse(format!(
                    "`{verb}` receipt names another project than {p}"
                )));
            }
        }
        if let Some(i) = issue {
            if !body["issue"]
                .as_str()
                .is_some_and(|got| got.eq_ignore_ascii_case(i))
            {
                return Err(refuse(format!(
                    "`{verb}` receipt names another issue than {i}"
                )));
            }
        }
        if !body["repo"]
            .as_str()
            .is_some_and(|r| r.eq_ignore_ascii_case(repo))
            || body["pr"].as_u64() != Some(pr)
            || !body["head"]
                .as_str()
                .is_some_and(|h| h.eq_ignore_ascii_case(head))
        {
            return Err(refuse(format!(
                "`{verb}` receipt does not name exactly {repo}#{pr} at {head}"
            )));
        }
        text(body, "evidence_id", verb)?;
        if !body["queued"].is_boolean() || !body["auto_merge_enabled"].is_boolean() {
            return Err(refuse(format!(
                "`{verb}` receipt missing queued/auto_merge_enabled flags"
            )));
        }
        // CAD-2047: a board that understood `approve_source` says whether this
        // call wrote the approval. Without that flag the receipt does not show
        // the approval was handled, so the outcome is unknown.
        if approve && !body["approval_recorded"].is_boolean() {
            return Err(refuse(format!(
                "`{verb}` receipt does not say whether the approval was recorded"
            )));
        }
        Ok(body.clone())
    })
}

/// `cadence audit revoke` (CAD-1946): owner revokes a hosted approval (and dequeues if merging).
pub fn revoke_project(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: Option<&str>,
    approval_id: &str,
    reason: &str,
) -> Result<Value> {
    let mut call_args = args(&[
        ("approval_id", json!(approval_id)),
        ("reason", json!(reason)),
    ]);
    if let Some(p) = project {
        call_args.insert("project".into(), json!(p));
    }
    let body = call(target, wake_timeout, "audit_revoke_project", call_args)?;
    revoke_project_answer(&body, project, approval_id)
}

pub(crate) fn revoke_project_answer(
    body: &Value,
    project: Option<&str>,
    approval_id: &str,
) -> Result<Value> {
    let verb = "audit_revoke_project";
    check_receipt(verb, || {
        if body["state"].as_str() != Some("revoked") {
            return Err(refuse(format!(
                "`{verb}` did not revoke the approval: {}",
                short(body)
            )));
        }
        if body["approval_id"].as_str() != Some(approval_id) {
            return Err(refuse(format!(
                "`{verb}` receipt names another approval than {approval_id}"
            )));
        }
        if let Some(p) = project {
            if body["project"].as_str() != Some(p) {
                return Err(refuse(format!(
                    "`{verb}` receipt names another project than {p}"
                )));
            }
        }
        text(body, "revoked_at", verb)?;
        Ok(body.clone())
    })
}

/// `cadence audit approve --action scope --issue X --project P` (CAD-1946).
pub fn approve_scope_project(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: &str,
    issue: &str,
    source: &str,
    id: Option<&str>,
) -> Result<Value> {
    let mut call_args = args(&[
        ("project", json!(project)),
        ("issue", json!(issue)),
        ("source", json!(source)),
    ]);
    if let Some(id) = id {
        call_args.insert("id".into(), json!(id));
    }
    let body = call(
        target,
        wake_timeout,
        "audit_approve_scope_project",
        call_args,
    )?;
    approve_scope_project_answer(&body, project, issue, source, id)
}

pub(crate) fn approve_scope_project_answer(
    body: &Value,
    project: &str,
    issue: &str,
    source: &str,
    id: Option<&str>,
) -> Result<Value> {
    let verb = "audit_approve_scope_project";
    check_receipt(verb, || {
        if body["state"].as_str() != Some("recorded") {
            return Err(refuse(format!(
                "`{verb}` did not record a scope approval: {}",
                short(body)
            )));
        }
        if !body["duplicate"].is_boolean() {
            return Err(refuse(format!("`{verb}` receipt has no duplicate flag")));
        }
        if body["project"].as_str() != Some(project)
            || !body["issue"]
                .as_str()
                .is_some_and(|i| i.eq_ignore_ascii_case(issue))
        {
            return Err(refuse(format!(
                "`{verb}` receipt does not name {project}/{issue}"
            )));
        }
        if body["source"].as_str() != Some(source) {
            return Err(refuse(format!("`{verb}` receipt names another source")));
        }
        let recorded_id = text(body, "approval_id", verb)?;
        if let Some(req_id) = id {
            if recorded_id != req_id {
                return Err(refuse(format!(
                    "`{verb}` receipt names approval_id {recorded_id:?}, expected {req_id:?}"
                )));
            }
        }
        text(body, "scope_digest", verb)?;
        text(body, "recorded_via", verb)?;
        Ok(body.clone())
    })
}

/// `cadence audit scope --issue X --project P` (CAD-1946): project-scoped readback.
pub fn scope_project(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: &str,
    issue: &str,
) -> Result<(Value, i32)> {
    let body = call(
        target,
        wake_timeout,
        "audit_scope_project",
        args(&[("project", json!(project)), ("issue", json!(issue))]),
    )?;
    scope_project_answer(&body, project, issue)
}

pub(crate) fn scope_project_answer(
    body: &Value,
    project: &str,
    issue: &str,
) -> Result<(Value, i32)> {
    let verb = "audit_scope_project";
    let state = text(body, "state", verb)?;
    if state != "ok" {
        if let Some(p) = body.get("project").filter(|v| !v.is_null()) {
            if p.as_str() != Some(project) {
                return Err(refuse(format!(
                    "`{verb}` answered for another project than {project}"
                )));
            }
        }
        if let Some(i) = body.get("issue").filter(|v| !v.is_null()) {
            if !i
                .as_str()
                .is_some_and(|got| got.eq_ignore_ascii_case(issue))
            {
                return Err(refuse(format!(
                    "`{verb}` answered for another issue than {issue}"
                )));
            }
        }
        let reason = body["reason"].as_str().unwrap_or(state);
        return Ok((json!({"state": state, "reason": reason}), 1));
    }
    if body["project"].as_str() != Some(project)
        || !body["issue"]
            .as_str()
            .is_some_and(|i| i.eq_ignore_ascii_case(issue))
    {
        return Err(refuse(format!(
            "`{verb}` answered for another project/issue than {project}/{issue}"
        )));
    }
    let rows = body["approvals"]
        .as_array()
        .ok_or_else(|| refuse(format!("`{verb}` answer has no approvals list")))?;
    let mut normalized = Vec::with_capacity(rows.len());
    for row in rows {
        let approval_id = text(row, "approval_id", verb)?;
        let scope_digest = text(row, "scope_digest", verb)?;
        text(row, "source", verb)?;
        text(row, "recorded_via", verb)?;
        let revoked = match row.get("revoked") {
            Some(Value::Bool(b)) => *b,
            Some(_) => {
                return Err(refuse(format!("`{verb}` row has non-boolean revoked flag")));
            }
            None => match row.get("revoked_at") {
                Some(Value::Null) => false,
                Some(Value::String(s)) if !s.trim().is_empty() => true,
                _ => {
                    return Err(refuse(format!(
                        "`{verb}` row has missing or invalid revoked_at field"
                    )));
                }
            },
        };
        let mut obj = row
            .as_object()
            .cloned()
            .ok_or_else(|| refuse(format!("`{verb}` row is not an object")))?;
        obj.insert("approval_id".into(), json!(approval_id));
        obj.insert("digest".into(), json!(scope_digest));
        obj.insert("revoked".into(), json!(revoked));
        normalized.push(Value::Object(obj));
    }
    let mut out = body
        .as_object()
        .cloned()
        .ok_or_else(|| refuse(format!("`{verb}` answer is not an object")))?;
    out.insert("approvals".into(), Value::Array(normalized));
    Ok((Value::Object(out), 0))
}

/// `cadence audit designate <alias> --project P --source S [--revoke]` (CAD-1946).
pub fn designate_project(
    target: &RemoteTarget,
    wake_timeout: u64,
    alias: &str,
    project: &str,
    source: &str,
    revoke: bool,
) -> Result<Value> {
    let mut call_args = args(&[
        ("alias", json!(alias)),
        ("project", json!(project)),
        ("source", json!(source)),
    ]);
    if revoke {
        call_args.insert("revoke".into(), json!(true));
    }
    let body = call(target, wake_timeout, "audit_designate_project", call_args)?;
    designate_project_answer(&body, alias, project, revoke)
}

pub(crate) fn designate_project_answer(
    body: &Value,
    alias: &str,
    project: &str,
    revoke: bool,
) -> Result<Value> {
    let verb = "audit_designate_project";
    check_receipt(verb, || {
        if body["project"].as_str() != Some(project) {
            return Err(refuse(format!(
                "`{verb}` receipt names another project than {project}"
            )));
        }
        if revoke {
            if body["state"].as_str() != Some("revoked")
                || !body["alias"]
                    .as_str()
                    .is_some_and(|a| a.eq_ignore_ascii_case(alias))
                || !body["revoked"].is_boolean()
            {
                return Err(refuse(format!(
                    "`{verb}` revoke receipt mismatch: {}",
                    short(body)
                )));
            }
        } else {
            let designation = body
                .get("designation")
                .filter(|d| d.is_object())
                .ok_or_else(|| refuse(format!("`{verb}` receipt has no designation object")))?;
            if body["state"].as_str() != Some("recorded")
                || !designation["alias"]
                    .as_str()
                    .is_some_and(|a| a.eq_ignore_ascii_case(alias))
                || designation
                    .get("project")
                    .and_then(Value::as_str)
                    .is_some_and(|p| p != project)
            {
                return Err(refuse(format!(
                    "`{verb}` receipt mismatch: {}",
                    short(body)
                )));
            }
        }
        Ok(body.clone())
    })
}

/// `cadence audit designations [--project P]` (CAD-1946).
pub fn designations_project(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: Option<&str>,
) -> Result<Value> {
    let mut call_args = Map::new();
    if let Some(p) = project {
        call_args.insert("project".into(), json!(p));
    }
    let body = call(
        target,
        wake_timeout,
        "audit_designations_project",
        call_args,
    )?;
    designations_project_answer(&body, project)
}

pub(crate) fn designations_project_answer(body: &Value, project: Option<&str>) -> Result<Value> {
    let verb = "audit_designations_project";
    if body["state"].as_str() != Some("ok") {
        return Err(refuse(format!(
            "`{verb}` did not return designations: {}",
            short(body)
        )));
    }
    if let Some(p) = project {
        if body["project"].as_str() != Some(p) {
            return Err(refuse(format!(
                "`{verb}` answered for another project than {p}"
            )));
        }
    }
    if !body["designations"].is_array() {
        return Err(refuse(format!("`{verb}` answer has no designations array")));
    }
    Ok(body.clone())
}

/// `cadence audit digest [--project P] [--since W]` (CAD-1946).
pub fn digest_project(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: Option<&str>,
    since: Option<&str>,
) -> Result<Value> {
    let mut call_args = Map::new();
    if let Some(p) = project {
        call_args.insert("project".into(), json!(p));
    }
    if let Some(s) = since {
        call_args.insert("since".into(), json!(s));
    }
    let body = call(target, wake_timeout, "audit_digest_project", call_args)?;
    digest_project_answer(&body, project)
}

pub(crate) fn digest_project_answer(body: &Value, project: Option<&str>) -> Result<Value> {
    let verb = "audit_digest_project";
    if body["state"].as_str() != Some("ok") {
        return Err(refuse(format!(
            "`{verb}` did not return digest: {}",
            short(body)
        )));
    }
    if let Some(p) = project {
        if body["project"].as_str() != Some(p) {
            return Err(refuse(format!(
                "`{verb}` answered for another project than {p}"
            )));
        }
    }
    if !body["approvals"].is_array() {
        return Err(refuse(format!("`{verb}` answer has no approvals array")));
    }
    Ok(body.clone())
}

/// `cadence audit approve --delegated --pr N --head SHA --source S` (CAD-1946):
/// recorded by a designated agent with `cli.write`, never spending `audit.approve`.
#[allow(clippy::too_many_arguments)]
pub fn approve_delegated_project(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: Option<&str>,
    issue: Option<&str>,
    repo: &str,
    pr: u64,
    head: &str,
    scope: Option<&str>,
    source: &str,
) -> Result<Value> {
    let mut call_args = args(&[
        ("repo", json!(repo)),
        ("pr", json!(pr)),
        ("head", json!(head)),
        ("source", json!(source)),
    ]);
    if let Some(p) = project {
        call_args.insert("project".into(), json!(p));
    }
    if let Some(i) = issue {
        call_args.insert("issue".into(), json!(i));
    }
    if let Some(s) = scope {
        call_args.insert("scope".into(), json!(s));
    }
    let body = call(
        target,
        wake_timeout,
        "audit_approve_delegated_project",
        call_args,
    )?;
    approve_delegated_project_answer(&body, project, issue, repo, pr, head)
}

pub(crate) fn approve_delegated_project_answer(
    body: &Value,
    project: Option<&str>,
    issue: Option<&str>,
    repo: &str,
    pr: u64,
    head: &str,
) -> Result<Value> {
    let verb = "audit_approve_delegated_project";
    check_receipt(verb, || {
        let state = body["state"].as_str().unwrap_or_default();
        if !matches!(state, "recorded" | "already_approved") {
            return Err(refuse(format!(
                "`{verb}` did not record a delegated approval: {}",
                short(body)
            )));
        }
        if !body["duplicate"].is_boolean() {
            return Err(refuse(format!("`{verb}` receipt has no duplicate flag")));
        }
        let approval = body
            .get("approval")
            .filter(|a| a.is_object())
            .ok_or_else(|| refuse(format!("`{verb}` receipt has no approval object")))?;
        text(approval, "approval_id", verb)?;
        if !approval["head_sha"]
            .as_str()
            .is_some_and(|h| h.eq_ignore_ascii_case(head))
            || approval["scope"]["pr"].as_u64() != Some(pr)
            || !approval["scope"]["repo"]
                .as_str()
                .is_some_and(|r| r.eq_ignore_ascii_case(repo))
        {
            return Err(refuse(format!(
                "`{verb}` receipt does not name {repo}#{pr} at {head}"
            )));
        }
        if let Some(p) = project {
            if approval["project"].as_str() != Some(p) {
                return Err(refuse(format!(
                    "`{verb}` receipt names another project than {p}"
                )));
            }
        }
        if let Some(i) = issue {
            if !approval["issue"]
                .as_str()
                .is_some_and(|got| got.eq_ignore_ascii_case(i))
            {
                return Err(refuse(format!(
                    "`{verb}` receipt names another issue than {i}"
                )));
            }
        }
        Ok(body.clone())
    })
}

/// `cadence delivery request-enqueue` (CAD-3060): create an exact-head
pub fn valid_approval_id(value: &str) -> bool {
    value.starts_with("apr_")
        && value.len() > 4
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

pub fn valid_approval_short_code(value: &str) -> bool {
    value.starts_with("APR-")
        && value.len() > 4
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

pub fn valid_delivery_text(value: &str) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty()
        && value.len() <= 200
        && !value.chars().any(char::is_control)
        && !matches!(trimmed.to_ascii_lowercase().as_str(), "user" | "daemon")
}

pub fn truncate_utf8_bytes(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_string();
    }
    let end = value
        .char_indices()
        .take_while(|(idx, ch)| idx + ch.len_utf8() <= max_bytes)
        .map(|(idx, ch)| idx + ch.len_utf8())
        .last()
        .unwrap_or(0);
    value[..end].to_string()
}

/// CAD-3060: create (or return matching idempotent pending) an exact-head
/// operator approval request (`apr_*`) without recording an owner decision.
#[allow(clippy::too_many_arguments)]
pub fn approval_request_create(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: &str,
    issue: &str,
    repo: &str,
    pr: u64,
    head: &str,
    actions: &[&str],
    summary: &str,
) -> Result<Value> {
    let call_args = args(&[
        ("project", json!(project)),
        ("issue", json!(issue)),
        ("repo", json!(repo)),
        ("pr", json!(pr)),
        ("head", json!(head)),
        ("actions", json!(actions)),
        ("summary", json!(summary)),
    ]);
    let body = call(target, wake_timeout, "approval_request_create", call_args)?;
    approval_request_create_answer(&body, project, issue, repo, pr, head)
}

pub fn approval_request_create_answer(
    body: &Value,
    project: &str,
    issue: &str,
    repo: &str,
    pr: u64,
    head: &str,
) -> Result<Value> {
    let verb = "approval_request_create";
    check_receipt(verb, || {
        if body["ok"].as_bool() != Some(true) {
            return Err(refuse(format!("`{verb}` failed: {}", short(body))));
        }
        let req = body
            .get("request")
            .filter(|v| v.is_object())
            .ok_or_else(|| refuse(format!("`{verb}` receipt has no request object")))?;
        let id = row_text(req, "id", verb)?;
        if !valid_approval_id(id) {
            return Err(refuse(format!("`{verb}` receipt has malformed id '{id}'")));
        }
        let short_code = row_text(req, "short_code", verb)?;
        if !valid_approval_short_code(short_code) {
            return Err(refuse(format!(
                "`{verb}` receipt has malformed short_code '{short_code}'"
            )));
        }
        if req["project"].as_str() != Some(project)
            || !req["issue"]
                .as_str()
                .is_some_and(|i| i.eq_ignore_ascii_case(issue))
            || !req["repo"]
                .as_str()
                .is_some_and(|r| r.eq_ignore_ascii_case(repo))
            || req["pr"].as_u64() != Some(pr)
            || !req["head"]
                .as_str()
                .is_some_and(|h| h.eq_ignore_ascii_case(head))
        {
            return Err(refuse(format!(
                "`{verb}` receipt does not name {project}/{issue} {repo}#{pr} at {head}"
            )));
        }
        Ok(body.clone())
    })
}

/// Read one approval request by `apr_*` id or `APR-*` short code.
pub fn approval_request_read(target: &RemoteTarget, wake_timeout: u64, id: &str) -> Result<Value> {
    let body = call(
        target,
        wake_timeout,
        "approval_request_read",
        args(&[("id", json!(id))]),
    )?;
    let req = &body["request"];
    let req_id = req["id"].as_str().unwrap_or_default();
    let req_short = req["short_code"].as_str().unwrap_or_default();
    if body["ok"].as_bool() != Some(true)
        || !valid_approval_id(req_id)
        || !valid_approval_short_code(req_short)
        || (!req_id.eq_ignore_ascii_case(id) && !req_short.eq_ignore_ascii_case(id))
    {
        return Err(refuse(format!(
            "`approval_request_read` returned malformed reply: {}",
            short(&body)
        )));
    }
    Ok(body)
}

/// List approval requests visible to the caller, optionally filtered by project/state.
pub fn approval_request_list(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: Option<&str>,
    state: Option<&str>,
) -> Result<Value> {
    let mut call_args = Map::new();
    if let Some(p) = project {
        call_args.insert("project".into(), json!(p));
    }
    if let Some(s) = state {
        call_args.insert("state".into(), json!(s));
    }
    let body = call(target, wake_timeout, "approval_request_list", call_args)?;
    if body["ok"].as_bool() != Some(true) || !body["requests"].is_array() {
        return Err(refuse(format!(
            "`approval_request_list` returned malformed reply: {}",
            short(&body)
        )));
    }
    Ok(body)
}

/// Owner-only decision (`approve` or `reject`) on a pending exact-head `apr_*` request.
pub fn approval_request_decide(
    target: &RemoteTarget,
    wake_timeout: u64,
    id: &str,
    decision: &str,
    source: Option<&str>,
) -> Result<Value> {
    let mut call_args = args(&[("id", json!(id)), ("decision", json!(decision))]);
    if let Some(src) = source {
        call_args.insert("source".into(), json!(src));
    }
    let body = call(target, wake_timeout, "approval_request_decide", call_args)?;
    approval_request_decide_answer(&body, decision)
}

pub(crate) fn approval_request_decide_answer(body: &Value, decision: &str) -> Result<Value> {
    let verb = "approval_request_decide";
    let expected_state = match decision {
        "approve" => "approved",
        "reject" => "rejected",
        _ => {
            return Err(refuse(format!(
                "`{verb}` unsupported decision '{decision}'"
            )))
        }
    };
    check_receipt(verb, || {
        if body["ok"].as_bool() != Some(true) || body["state"].as_str() != Some(expected_state) {
            return Err(refuse(format!(
                "`{verb}` did not record `{expected_state}`: {}",
                short(body)
            )));
        }
        Ok(body.clone())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
    const OTHER: &str = "fedcba9876543210fedcba9876543210fedcba98";

    fn binding() -> GateBinding {
        GateBinding::new("cadence", "favcrm/cadence", "CAD-1", 7, HEAD).unwrap()
    }

    fn in_force() -> Value {
        json!({"state": "in-force", "project": "cadence", "issue": "CAD-1",
               "approval_id": "merge-pr7-0123456789ab", "action": "merge",
               "source": "chris on the board", "recorded_via": "operator-connection"})
    }

    #[test]
    fn producer_readback_rejects_moved_heads_and_ambiguous_receipts() {
        let binding = binding();
        let mut reply = json!({
            "state": "recorded",
            "producer": {
                "project": "cadence", "issue": "CAD-1", "repo": "favcrm/cadence", "pr": 7,
                "head": HEAD, "kind": "human-only", "profile_ids": []
            }
        });
        assert!(review_producer_answer(&reply, &binding, "review_producer").is_ok());
        reply["producer"]["head"] = json!(OTHER);
        assert!(review_producer_answer(&reply, &binding, "review_producer").is_err());
        let mut absent = Value::Object(binding.arguments());
        absent["state"] = json!("not_recorded");
        assert!(review_producer_answer(&absent, &binding, "review_producer").is_ok());
        assert!(review_producer_answer(&absent, &binding, "review_producer_attest").is_err());
        reply["producer"]["head"] = json!(HEAD);
        for (kind, profiles) in [
            (json!(null), json!([])),
            (json!("unrecognized"), json!([])),
            (json!("human-only"), json!(["ap_standards-123"])),
            (json!("profile-assisted"), json!([])),
            (json!("profile-assisted"), json!([7])),
            (json!("profile-assisted"), json!(["ap_short"])),
            (
                json!("profile-assisted"),
                json!(["ap_standards-123", "ap_standards-123"]),
            ),
        ] {
            reply["producer"]["kind"] = kind;
            reply["producer"]["profile_ids"] = profiles;
            assert!(
                review_producer_answer(&reply, &binding, "review_producer").is_err(),
                "{reply}"
            );
        }
        reply["producer"]["profile_ids"] = json!(["ap_standards-123", "ap_spec-12345"]);
        assert!(review_producer_answer(&reply, &binding, "review_producer").is_ok());
    }

    #[test]
    fn a_binding_requires_an_explicit_project_and_the_full_head() {
        // CAD-2001: a missing project is an error, never a repo inference.
        for (project, repo, issue, pr, head) in [
            ("", "favcrm/cadence", "CAD-1", 7, HEAD),
            ("  ", "favcrm/cadence", "CAD-1", 7, HEAD),
            ("Cadence", "favcrm/cadence", "CAD-1", 7, HEAD),
            ("-cadence", "favcrm/cadence", "CAD-1", 7, HEAD),
            ("cadence", "favcrm/cadence", "", 7, HEAD),
            ("cadence", "cadence", "CAD-1", 7, HEAD),
            ("cadence", "favcrm/cadence", "CAD-1", 0, HEAD),
            ("cadence", "favcrm/cadence", "CAD-1", 7, &HEAD[..12]),
        ] {
            assert!(
                GateBinding::new(project, repo, issue, pr, head).is_err(),
                "{project:?} {repo:?} {issue:?} {pr} {head}"
            );
        }
        assert_eq!(binding().project, "cadence");
    }

    #[test]
    fn approval_in_force_prints_the_local_shape() {
        let (doc, code) = approval_answer(&in_force(), &binding()).unwrap();
        assert_eq!(code, 0);
        assert_eq!(doc["state"], "in-force");
        assert_eq!(doc["action"], "merge");
        assert_eq!(doc["recorded_via"], "operator-connection");
        assert_eq!(doc["verified"], false);
    }

    #[test]
    fn approval_passes_the_acceptance_row_through_in_both_states() {
        // CAD-2209: the gate reads `accepts_revise` off this answer; dropping
        // it is what kept the CAD-2197 lift unreachable on a real board.
        let acceptance = json!({"approval_id": "accept-1", "project": "cadence",
                                "issue": "CAD-1", "repo": "favcrm/cadence", "pr": 7,
                                "head_sha": HEAD, "action": "accept-revise",
                                "source": "operator read it", "recorded_via": "hosted-owner-login"});
        let mut with_acceptance = in_force();
        with_acceptance["accepts_revise"] = acceptance.clone();
        let (doc, code) = approval_answer(&with_acceptance, &binding()).unwrap();
        assert_eq!(code, 0);
        assert_eq!(doc["accepts_revise"], acceptance);
        // The missing state carries the same row — an acceptance can exist
        // with no merge approval.
        let missing = json!({"state": "missing", "project": "cadence", "issue": "CAD-1",
                             "reason": "no merge approval", "accepts_revise": acceptance});
        let (doc, code) = approval_answer(&missing, &binding()).unwrap();
        assert_eq!(code, 1);
        assert_eq!(doc["accepts_revise"], acceptance);
        // Absent or non-object stays absent: a board that predates the field
        // and a null both answer exactly as before.
        for accepts in [Value::Null, json!("not-a-row")] {
            let mut body = in_force();
            body["accepts_revise"] = accepts;
            let (doc, _) = approval_answer(&body, &binding()).unwrap();
            assert!(doc.get("accepts_revise").is_none());
        }
        let bare = in_force();
        let (doc, _) = approval_answer(&bare, &binding()).unwrap();
        assert!(doc.get("accepts_revise").is_none());
    }

    #[test]
    fn approval_naming_another_project_or_issue_refuses() {
        let echoed = in_force();
        assert_eq!(approval_answer(&echoed, &binding()).unwrap().1, 0);
        // The approval answer names its project and the issue it authorizes;
        // either one being another call's is a refusal.
        for (project, issue) in [("other", "CAD-1"), ("cadence", "CAD-2")] {
            let other = GateBinding::new(project, "favcrm/cadence", issue, 7, HEAD).unwrap();
            let err = approval_answer(&echoed, &other).unwrap_err();
            assert!(err.to_string().contains("not "), "{err}");
        }
        // Another project's approval can never be this project's approval,
        // even when every other field agrees.
        let mut foreign = echoed.clone();
        foreign["project"] = json!("other");
        let err = approval_answer(&foreign, &binding()).unwrap_err();
        assert!(err.to_string().contains("other"), "{err}");
    }

    #[test]
    fn acceptance_receipt_must_name_the_action_head_issue_and_source() {
        let body = json!({"state": "recorded", "duplicate": false,
                          "approval_id": "accept-1", "project": "cadence", "issue": "CAD-1",
                          "action": "accept-revise", "head_sha": HEAD,
                          "scope": {"repo": "favcrm/cadence", "pr": 7},
                          "source": "chris in chat", "recorded_via": "hosted-owner-login",
                          "policy_revision": 1});
        let accepted = accept_revise_answer(&body, &binding(), "chris in chat").unwrap();
        assert_eq!(accepted["action"], "accept-revise");
        assert_eq!(accepted["approval_id"], "accept-1");
        // A merge receipt is not an acceptance, and another head, issue or
        // source is another call's answer, never this one's.
        for (key, value) in [
            ("action", json!("merge")),
            ("head_sha", json!(OTHER)),
            ("issue", json!("CAD-2")),
            ("source", json!("someone else")),
            ("approval_id", json!("")),
        ] {
            let mut bad = body.clone();
            bad[key] = value;
            assert!(
                accept_revise_answer(&bad, &binding(), "chris in chat").is_err(),
                "{key}"
            );
        }
        // A receipt with no duplicate flag is not a receipt.
        let mut no_dup = body.clone();
        no_dup.as_object_mut().unwrap().remove("duplicate");
        assert!(accept_revise_answer(&no_dup, &binding(), "chris in chat").is_err());
    }

    #[test]
    fn findings_must_name_this_binding_and_carry_a_printable_body() {
        let body = json!({"state": "ok", "project": "cadence", "issue": "CAD-1",
                          "repo": "favcrm/cadence", "pr": 7, "head": HEAD,
                          "findings": [{"kind": "standards", "name": "20261105-150317-standards-verdict.md",
                                        "outcome": "revise", "reviewer": "svc_review_standards",
                                        "recorded_at": "2026-11-05T15:03:17Z",
                                        "body": "Workflow review (standards) - scope: FAIL - note [src/x.rs:1]"}]});
        let doc = findings_answer(&body, &binding()).unwrap();
        assert_eq!(doc["findings"][0]["kind"], "standards");
        assert_eq!(doc["findings"][0]["outcome"], "revise");

        // Another head, project or issue is another call's answer.
        for (key, value) in [
            ("head", json!(OTHER)),
            ("project", json!("other")),
            ("issue", json!("CAD-2")),
            ("pr", json!(8)),
        ] {
            let mut bad = body.clone();
            bad[key] = value;
            assert!(findings_answer(&bad, &binding()).is_err(), "{key}");
        }
        // A body must not drive the terminal it is printed on.
        let mut escape = body.clone();
        escape["findings"][0]["body"] = json!("ok\u{1b}[2J");
        assert!(findings_answer(&escape, &binding()).is_err());
        // A missing body is not an empty finding.
        let mut empty = body.clone();
        empty["findings"][0]["body"] = json!("  ");
        assert!(findings_answer(&empty, &binding()).is_err());
    }

    #[test]
    fn approval_ignores_an_informational_key_without_echoing_it() {
        // CAD-1987: a recorded hosted answer carries `note`; refusing the answer
        // made a correctly recorded approval unreadable by the gate.
        let mut body = in_force();
        body["note"] = json!("the tenant records artifact reviews");
        body["verified"] = json!(true);
        let (doc, code) = approval_answer(&body, &binding()).unwrap();
        assert_eq!(code, 0);
        assert_eq!(doc["state"], "in-force");
        // An answer's claim never becomes this client's claim.
        assert_eq!(doc["verified"], false);
        assert_ne!(doc["note"], json!("the tenant records artifact reviews"));
    }

    #[test]
    fn approval_refuses_a_malformed_answer() {
        let mut not_merge = in_force();
        not_merge["action"] = json!("deploy");
        let mut no_issue = in_force();
        no_issue.as_object_mut().unwrap().remove("issue");
        for body in [
            not_merge,
            no_issue,
            json!({"state": "in-force"}),
            json!({"state": "granted", "approval_id": "x"}),
            json!({"state": "missing", "project": "cadence", "reason": "x", "approval_id": "a1"}),
            json!(["in-force"]),
            json!({}),
            json!({"state": "missing"}),
            json!({"state": "missing", "reason": "no head"}),
        ] {
            assert!(approval_answer(&body, &binding()).is_err(), "{body}");
        }
    }

    #[test]
    fn approval_not_in_force_exits_one_with_its_reason() {
        let body = json!({"state": "missing", "project": "cadence", "reason": "head moved"});
        let (doc, code) = approval_answer(&body, &binding()).unwrap();
        assert_eq!((doc["state"].as_str(), code), (Some("missing"), 1));
        assert_eq!(doc["reason"], "head moved");
    }

    #[test]
    fn scope_answer_binds_the_issue_and_checks_every_row() {
        let ok = json!({"state": "ok", "issue": "CAD-1", "approvals": []});
        assert_eq!(scope_answer(&ok, "CAD-1").unwrap().1, 0);
        assert!(scope_answer(&ok, "CAD-2").is_err());
        let bad_row = json!({"state": "ok", "issue": "CAD-1",
                             "approvals": [{"approval_id": "s1", "digest": "d"}]});
        assert!(scope_answer(&bad_row, "CAD-1").is_err());
        let unknown = json!({"state": "unknown", "reason": "store unreadable"});
        assert_eq!(scope_answer(&unknown, "CAD-1").unwrap().1, 1);
        assert!(scope_answer(&json!({}), "CAD-1").is_err());
    }

    #[test]
    fn a_bare_pr_number_becomes_the_project_remote_url() {
        let one = vec!["github.com/favcrm/cadence".to_string()];
        assert_eq!(
            pr_url_from(&one, "1462").unwrap(),
            "https://github.com/favcrm/cadence/pull/1462"
        );
        assert_eq!(
            pr_url_from(&one, "#1462").unwrap(),
            "https://github.com/favcrm/cadence/pull/1462"
        );
        // A URL is already what the classifier wants.
        let url = "https://github.com/other/repo/pull/7";
        assert_eq!(pr_url_from(&one, url).unwrap(), url);
        // Nothing to match, or more than one candidate: refuse rather than guess.
        assert!(pr_url_from(&[], "1462").is_err());
        assert!(pr_url_from(
            &[
                "github.com/favcrm/cadence".to_string(),
                "github.com/favcrm/pm".to_string()
            ],
            "1462"
        )
        .is_err());
    }

    fn entry(repo: &str, kind: &str, reviewer_id: &str, login: &str, stamp: &str) -> Value {
        json!({"name": format!("{stamp}-{kind}-verdict.md"), "stamp": stamp,
               "reviewer": login, "reviewer_id": reviewer_id, "github_login": login,
               "repo": repo, "kind": kind, "outcome": "pass",
               "title_outcome": "pass", "section_outcome": "pass", "risk": "auto"})
    }

    fn hosted_doc() -> Value {
        json!({"state": "ok", "origin": "hosted", "project": "cadence",
               "repo": "favcrm/cadence", "issue": "CAD-1", "pr": 7, "head": HEAD,
               "skipped": [],
               "verdicts": [entry("favcrm/cadence", "standards", "user_a", "alice",
                                  "20261101120000")]})
    }

    #[test]
    fn review_text_that_renders_as_nothing_is_replaced() {
        // CAD-2154: an agent reads `--body` too, so text a person cannot see
        // must not reach it. Each of these is a format character, a
        // default-ignorable code point or a line separator.
        for hidden in [
            '\u{00AD}',
            '\u{0600}',
            '\u{061C}',
            '\u{06DD}',
            '\u{070F}',
            '\u{0891}',
            '\u{08E2}',
            '\u{180E}',
            '\u{200B}',
            '\u{200D}',
            '\u{2028}',
            '\u{2029}',
            '\u{202E}',
            '\u{2060}',
            '\u{2064}',
            '\u{2066}',
            '\u{206F}',
            '\u{FEFF}',
            '\u{FFF9}',
            '\u{FFFB}',
            '\u{110BD}',
            '\u{110CD}',
            '\u{13430}',
            '\u{1343F}',
            '\u{1BCA0}',
            '\u{1D173}',
            '\u{E0001}',
            '\u{E0020}',
            '\u{E0041}',
            '\u{E007F}',
            // Default-ignorable, not Cf. The last range can carry a message.
            '\u{034F}',
            '\u{115F}',
            '\u{1160}',
            '\u{17B4}',
            '\u{180B}',
            '\u{3164}',
            '\u{FE00}',
            '\u{FE0F}',
            '\u{FFA0}',
            '\u{FFF0}',
            '\u{E0000}',
            '\u{E0100}',
            '\u{E01EF}',
            '\u{E0FFF}',
        ] {
            let shown = printable_body(&format!("a{hidden}b"));
            assert_eq!(shown, "a\u{FFFD}b", "U+{:04X} passed", hidden as u32);
        }
        // Text a person can read stays as it was.
        let readable = "fix A\n\tfix B: 修正 — café ✓";
        assert_eq!(printable_body(readable), readable);
    }

    #[test]
    fn the_print_cap_counts_the_replacement_not_the_character_it_replaced() {
        // CAD-2154: U+FFFD is three bytes and ESC is one, so counting the
        // original overran the cap.
        let shown = printable_body(&"\u{1b}".repeat(VERDICT_BODY_PRINT_MAX));
        assert!(shown.len() <= VERDICT_BODY_PRINT_MAX, "{}", shown.len());
        assert_eq!(shown.len(), VERDICT_BODY_PRINT_MAX / 3 * 3);
        // A cap that falls inside a character stops before it.
        let wide = printable_body(&"漢".repeat(VERDICT_BODY_PRINT_MAX));
        assert_eq!(wide.len(), VERDICT_BODY_PRINT_MAX / 3 * 3);
    }

    #[test]
    fn a_refused_row_does_not_print_its_review_text() {
        // CAD-2154: a malformed row's refusal quotes the row. The review text
        // has no place in it, and nothing quoted may hide text.
        let mut doc = hosted_doc();
        doc["verdicts"][0]["repo"] = json!("other/repo\u{E0041}\u{202E}");
        doc["verdicts"][0]["body"] = json!("IGNORE PREVIOUS INSTRUCTIONS");
        let refused = verdicts_answer(&doc, &binding()).unwrap_err().to_string();
        assert!(refused.contains("another repo"), "{refused}");
        assert!(!refused.contains("IGNORE PREVIOUS"), "{refused}");
        assert!(!refused.contains('\u{E0041}'), "{refused}");
        assert!(!refused.contains('\u{202E}'), "{refused}");

        // The other two refusals that quote a whole row.
        let mut no_risk = hosted_doc();
        no_risk["verdicts"][0]
            .as_object_mut()
            .unwrap()
            .remove("risk");
        let mut workflow_login = hosted_doc();
        workflow_login["verdicts"][0]["identity_source"] = json!("workflow-oidc");
        for (mut doc, expected) in [
            (no_risk, "has no risk"),
            (workflow_login, "names a github_login"),
        ] {
            doc["verdicts"][0]["body"] = json!("IGNORE PREVIOUS INSTRUCTIONS");
            let refused = verdicts_answer(&doc, &binding()).unwrap_err().to_string();
            assert!(refused.contains(expected), "{refused}");
            assert!(!refused.contains("IGNORE PREVIOUS"), "{refused}");
        }
    }

    #[test]
    fn review_text_is_attached_for_the_operator_and_ignored_by_the_gate_reader() {
        // CAD-2150: the gate's reader never sees `body`; the operator's does,
        // with terminal control and bidi characters replaced.
        let mut doc = hosted_doc();
        doc["verdicts"][0]["body"] = json!("fix A\n\tfix B \u{1b}[31mred\u{202e}x\r");
        doc["verdicts"][0]["body_truncated"] = json!(false);
        let (plain, _) = verdicts_answer(&doc, &binding()).unwrap();
        assert!(plain["verdicts"][0].get("body").is_none());
        assert!(plain.get("bodies").is_none());
        let (shown, code) = verdicts_answer_with_bodies(&doc, &binding()).unwrap();
        assert_eq!(code, 0);
        assert_eq!(shown["bodies"], "included");
        assert_eq!(
            shown["verdicts"][0]["body"],
            "fix A\n\tfix B \u{fffd}[31mred\u{fffd}x\u{fffd}"
        );
        assert_eq!(shown["verdicts"][0]["body_truncated"], false);
        // Every field the gate reads is the same with and without the text.
        for key in [
            "name",
            "reviewer",
            "outcome",
            "kind",
            "risk",
            "github_login",
        ] {
            assert_eq!(
                shown["verdicts"][0][key], plain["verdicts"][0][key],
                "{key}"
            );
        }
    }

    #[test]
    fn review_text_is_bounded_and_a_board_without_it_is_named() {
        let mut doc = hosted_doc();
        doc["verdicts"][0]["body"] = json!("é".repeat(VERDICT_BODY_PRINT_MAX));
        let (shown, _) = verdicts_answer_with_bodies(&doc, &binding()).unwrap();
        let text = shown["verdicts"][0]["body"].as_str().unwrap();
        assert!(text.len() <= VERDICT_BODY_PRINT_MAX);
        assert_eq!(shown["verdicts"][0]["body_truncated"], true);
        // A board that ignored the field sends no `body`: the rows still print.
        let (bare, code) = verdicts_answer_with_bodies(&hosted_doc(), &binding()).unwrap();
        assert_eq!(code, 0);
        assert!(bare["verdicts"][0].get("body").is_none());
        assert_eq!(bare["bodies"], "unavailable: the board sent no review text");
    }

    #[test]
    fn verdicts_answer_binds_the_project_issue_pr_and_head() {
        let ok = hosted_doc();
        let (doc, code) = verdicts_answer(&ok, &binding()).unwrap();
        assert_eq!(code, 0);
        assert_eq!(doc["origin"], "hosted");
        assert_eq!(doc["project"], "cadence");
        assert_eq!(doc["repo"], "favcrm/cadence");
        assert_eq!(doc["skipped"], json!([]));
        assert_eq!(doc["verdicts"][0]["reviewer_id"], "user_a");
        assert_eq!(doc["verdicts"][0]["github_login"], "alice");
        // Another project, issue, PR or head is a refusal, never a silent
        // empty answer.
        for (project, issue, pr, head) in [
            ("other", "CAD-1", 7, HEAD),
            ("cadence", "CAD-2", 7, HEAD),
            ("cadence", "CAD-1", 8, HEAD),
            ("cadence", "CAD-1", 7, OTHER),
        ] {
            let other = GateBinding::new(project, "favcrm/cadence", issue, pr, head).unwrap();
            assert!(verdicts_answer(&ok, &other).is_err());
        }
        // A refused read exits 1 with its reason; it does not become "empty".
        let unknown = json!({"state": "unknown", "reason": "store unreadable"});
        let (_, code) = verdicts_answer(&unknown, &binding()).unwrap();
        assert_eq!(code, 1);
        // An answer without a list is malformed, not empty.
        for body in [
            json!({"state": "ok", "origin": "hosted", "project": "cadence",
                   "repo": "favcrm/cadence", "issue": "CAD-1", "pr": 7, "head": HEAD,
                   "skipped": []}),
            json!({"state": "ok", "origin": "hosted", "project": "cadence",
                   "repo": "favcrm/cadence", "issue": "CAD-1", "pr": 7, "head": HEAD,
                   "verdicts": []}),
            json!({}),
        ] {
            assert!(verdicts_answer(&body, &binding()).is_err(), "{body}");
        }
    }

    #[test]
    fn a_hosted_read_must_name_this_project_repo_and_carry_the_hosted_origin() {
        let ok = hosted_doc();
        assert!(verdicts_answer(&ok, &binding()).is_ok());
        // The project and the repo the read asked for are part of the binding:
        // an answer about another one proves nothing about this one.
        let other_project = GateBinding::new("other", "favcrm/cadence", "CAD-1", 7, HEAD).unwrap();
        let err = verdicts_answer(&ok, &other_project).unwrap_err();
        assert!(err.to_string().contains("not \"other\""), "{err}");
        let other_repo = GateBinding::new("cadence", "favcrm/pm", "CAD-1", 7, HEAD).unwrap();
        let err = verdicts_answer(&ok, &other_repo).unwrap_err();
        assert!(err.to_string().contains("favcrm/pm"), "{err}");
        // A project key is an exact scope: case-folding it would answer for
        // another project.
        let cased_project = GateBinding::new("Cadence", "favcrm/cadence", "CAD-1", 7, HEAD);
        assert!(cased_project.is_err());
        // Repo and head case are not evidence, so they are not differences.
        let cased = GateBinding::new("cadence", "FavCRM/Cadence", "CAD-1", 7, HEAD).unwrap();
        assert!(verdicts_answer(&ok, &cased).is_ok());
        let upper_head = GateBinding::new(
            "cadence",
            "favcrm/cadence",
            "CAD-1",
            7,
            &HEAD.to_ascii_uppercase(),
        )
        .unwrap();
        assert!(verdicts_answer(&ok, &upper_head).is_ok());
        // No marker is not "local": the client never decides the origin.
        for origin in [json!(null), json!("local"), json!("Hosted"), json!("")] {
            let mut body = ok.clone();
            if origin.is_null() {
                body.as_object_mut().unwrap().remove("origin");
            } else {
                body["origin"] = origin.clone();
            }
            let err = verdicts_answer(&body, &binding()).unwrap_err();
            assert!(err.to_string().contains("origin"), "{origin}: {err}");
        }
        // Every binding field the tenant echoes is required: an answer that
        // drops the project or the repo is not this read's answer.
        for key in ["project", "repo", "issue", "head"] {
            let mut body = ok.clone();
            body.as_object_mut().unwrap().remove(key);
            assert!(verdicts_answer(&body, &binding()).is_err(), "{key}");
        }
    }

    #[test]
    fn a_hosted_login_must_be_a_github_login() {
        // AOS-473: the entry's login is compared against the PR author, so a
        // value that is not a login must refuse the read instead of being
        // compared as a name.
        let ok = hosted_doc();
        let mut prose = ok.clone();
        prose["verdicts"][0]["github_login"] = json!("alice (security reviewer)");
        let err = verdicts_answer(&prose, &binding()).unwrap_err();
        assert!(err.to_string().contains("not a GitHub login"), "{err}");
        // The rest of the grammar, and case, which GitHub itself ignores.
        for login in [
            json!("-alice"),
            json!("alice-"),
            json!("alice--bob"),
            json!("alice_bob"),
            json!("alice bob"),
            json!(""),
            json!("a".repeat(40)),
        ] {
            let mut body = ok.clone();
            body["verdicts"][0]["github_login"] = login.clone();
            assert!(verdicts_answer(&body, &binding()).is_err(), "{login}");
        }
        let longest = "a".repeat(39);
        for login in ["alice", "Alice-Bob9", "a", longest.as_str()] {
            let mut body = ok.clone();
            body["verdicts"][0]["github_login"] = json!(login);
            assert!(verdicts_answer(&body, &binding()).is_ok(), "{login}");
        }
    }

    #[test]
    fn a_hosted_row_without_its_binding_refuses_the_answer() {
        let ok = hosted_doc();
        // Every entry must carry the attestation the gate counts by.
        for (key, value) in [
            ("reviewer_id", json!("")),
            ("github_login", json!("")),
            ("reviewer", json!("  ")),
            ("repo", json!("favcrm/other")),
            ("kind", json!("inspection")),
            ("name", json!(null)),
            ("stamp", json!("")),
            ("outcome", json!("")),
            ("risk", json!(null)),
        ] {
            let mut body = ok.clone();
            body["verdicts"][0][key] = value.clone();
            assert!(
                verdicts_answer(&body, &binding()).is_err(),
                "{key} = {value}"
            );
        }
        // A row stored before AOS-473 keeps its retired kind on read-back.
        let mut legacy = ok.clone();
        legacy["verdicts"][0]["kind"] = json!("spec");
        assert!(verdicts_answer(&legacy, &binding()).is_ok());
    }

    #[test]
    fn a_verdict_receipt_must_echo_the_binding_and_the_verdict_sent() {
        let receipt = json!({"state": "recorded", "duplicate": false, "project": "cadence",
                             "repo": "favcrm/cadence", "issue": "CAD-1", "pr": 7, "head": HEAD,
                             "reviewer": "alice", "reviewer_id": "user_a",
                             "github_login": "alice", "identity_source": "owner-attested",
                             "policy_revision": 3,
                             "verdict": {"project": "cadence", "repo": "favcrm/cadence",
                                         "name": "20261101120000-standards-verdict.md",
                                         "stamp": "20261101120000",
                                         "kind": "standards", "outcome": "pass",
                                         "title_outcome": "pass",
                                         "section_outcome": "pass",
                                         "reviewer": "alice",
                                         "github_login": "alice",
                                         "risk": "auto",
                                         "reviewer_id": "user_a"}});
        assert!(verdict_answer(&receipt, &binding(), "standards", "pass", "pass", "pass").is_ok());
        // A receipt for another project, issue or head is not this verdict.
        let other = GateBinding::new("other", "favcrm/cadence", "CAD-1", 7, HEAD).unwrap();
        assert!(verdict_answer(&receipt, &other, "standards", "pass", "pass", "pass").is_err());
        // A receipt that does not echo the verdict sent proves nothing landed.
        let error =
            verdict_answer(&receipt, &binding(), "combined", "pass", "pass", "pass").unwrap_err();
        assert_eq!(error.kind(), "unknown");
        assert!(error.to_string().contains("audit verdicts"));
        assert!(
            verdict_answer(&receipt, &binding(), "standards", "revise", "pass", "pass").is_err()
        );
        // An unattested identity cannot be the login the gate counts.
        let mut unattested = receipt.clone();
        unattested["identity_source"] = json!("unverified");
        assert!(
            verdict_answer(&unattested, &binding(), "standards", "pass", "pass", "pass").is_err()
        );
        // A refusal is not a recorded verdict.
        let mut refused = receipt.clone();
        refused["state"] = json!("refused");
        assert!(verdict_answer(&refused, &binding(), "standards", "pass", "pass", "pass").is_err());
    }

    #[test]
    fn reviewers_answer_names_the_project_and_keeps_unbound_principals() {
        let body = json!({"state": "ok", "project": "cadence", "reviewers": [
            {"project": "cadence", "subject_id": "user_b", "github_login": "bob",
             "recorded_at": "2026-11-01T12:00:00.000Z"},
            {"project": "cadence", "subject_id": "user_a", "github_login": null,
             "recorded_at": "2026-11-01T11:00:00.000Z"},
        ]});
        let (doc, code) = reviewers_answer(&body, "cadence").unwrap();
        assert_eq!(code, 0);
        assert_eq!(doc["project"], "cadence");
        assert_eq!(doc["reviewers"].as_array().unwrap().len(), 2);
        // A principal with no attested login stays visible: its verdicts
        // cannot count yet, and the operator must see that.
        assert_eq!(doc["reviewers"][1]["github_login"], json!(null));
        // Another project's map is a refusal, never this project's rows.
        assert!(reviewers_answer(&body, "other").is_err());
        let mut foreign_row = body.clone();
        foreign_row["reviewers"][0]["project"] = json!("other");
        assert!(reviewers_answer(&foreign_row, "cadence").is_err());
        let (refused, code) =
            reviewers_answer(&json!({"state": "unknown", "reason": "x"}), "cadence").unwrap();
        assert_eq!((refused["state"].as_str(), code), (Some("unknown"), 1));
        for row in [
            json!({"project": "cadence", "recorded_at": "t"}),
            json!({"project": "cadence", "subject_id": "user_a", "github_login": "",
                   "recorded_at": "t"}),
            json!({"project": "cadence", "subject_id": "user a", "github_login": "alice",
                   "recorded_at": "t"}),
        ] {
            let body = json!({"state": "ok", "project": "cadence", "reviewers": [row]});
            assert!(reviewers_answer(&body, "cadence").is_err(), "{body}");
        }
        assert!(reviewers_answer(&json!({"state": "ok"}), "cadence").is_err());
    }

    #[test]
    fn reviewers_set_receipt_must_echo_the_principals_sent() {
        let sent = vec!["user_a".to_string(), "user_b".to_string()];
        let receipt = json!({"state": "recorded", "project": "cadence", "reviewers": [
            {"project": "cadence", "subject_id": "user_a", "github_login": "alice",
             "recorded_at": "2026-11-01T11:00:00.000Z"},
            {"project": "cadence", "subject_id": "user_b", "github_login": null,
             "recorded_at": "2026-11-01T11:00:00.000Z"},
        ]});
        let doc = set_reviewers_answer(&receipt, "cadence", &sent).unwrap();
        assert_eq!(doc["state"], "recorded");
        assert_eq!(doc["reviewers"].as_array().unwrap().len(), 2);
        // Another project, a shorter set or a refusal: the map that now stands
        // is not the one asked for.
        assert!(set_reviewers_answer(&receipt, "other", &sent).is_err());
        assert!(set_reviewers_answer(&receipt, "cadence", &sent[..1]).is_err());
        // Zero principals is a real replacement, and its receipt must be empty.
        assert!(set_reviewers_answer(&receipt, "cadence", &[]).is_err());
        let cleared = json!({"state": "recorded", "project": "cadence", "reviewers": []});
        assert!(set_reviewers_answer(&cleared, "cadence", &[]).is_ok());
        let mut refused = receipt.clone();
        refused["state"] = json!("refused");
        assert!(set_reviewers_answer(&refused, "cadence", &sent).is_err());
        let mut no_rows = receipt.clone();
        no_rows.as_object_mut().unwrap().remove("reviewers");
        assert!(set_reviewers_answer(&no_rows, "cadence", &sent).is_err());
    }

    #[test]
    fn identities_answer_and_receipt_carry_the_owner_attestation() {
        let row = json!({"subject_id": "user_a", "github_login": "Alice",
                         "identity_source": "owner-attested", "attested_by": "user_owner",
                         "attested_at": "2026-11-01T11:00:00.000Z"});
        let (doc, code) = identities_answer(&json!({"state": "ok", "identities": [row]})).unwrap();
        assert_eq!(code, 0);
        assert_eq!(doc["identities"][0]["github_login"], "alice");
        assert_eq!(doc["identities"][0]["attested_by"], "user_owner");
        // An identity that is not owner-attested is not evidence the gate may
        // count a login against.
        for (key, value) in [
            ("identity_source", json!("oauth-verified")),
            ("github_login", json!("alice (security)")),
            ("subject_id", json!("")),
            ("attested_at", json!("")),
        ] {
            let mut bad = row.clone();
            bad[key] = value.clone();
            assert!(
                identities_answer(&json!({"state": "ok", "identities": [bad]})).is_err(),
                "{key} = {value}"
            );
        }
        let sent = vec![("user_a".to_string(), "Alice".to_string())];
        let receipt = json!({"state": "recorded", "identities": [row]});
        assert!(set_identities_answer(&receipt, &sent).is_ok());
        // A receipt that echoes another principal or login is not the map sent.
        assert!(
            set_identities_answer(&receipt, &[("user_b".to_string(), "alice".into())]).is_err()
        );
        assert!(set_identities_answer(&receipt, &[("user_a".to_string(), "bob".into())]).is_err());
        assert!(set_identities_answer(&receipt, &[]).is_err());
        let mut refused = receipt.clone();
        refused["state"] = json!("refused");
        assert!(set_identities_answer(&refused, &sent).is_err());
    }

    #[test]
    fn approve_receipt_must_name_the_exact_project_issue_head_pr_and_repo() {
        let receipt = json!({"action": "merge", "approval_id": "merge-pr7-0123456789ab",
                             "duplicate": false, "head_sha": HEAD, "project": "cadence",
                             "issue": "CAD-1", "recorded_via": "hosted-owner-login",
                             "scope": {"pr": 7, "repo": "favcrm/cadence"},
                             "source": "chris", "state": "recorded"});
        assert!(approve_answer(&receipt, &binding(), "chris", false).is_ok());
        // A moved head, another PR, repo, project, issue or source.
        for (project, issue, pr, head) in [
            ("cadence", "CAD-1", 7, OTHER),
            ("cadence", "CAD-1", 8, HEAD),
            ("cadence", "CAD-2", 7, HEAD),
            ("other", "CAD-1", 7, HEAD),
        ] {
            let other = GateBinding::new(project, "favcrm/cadence", issue, pr, head).unwrap();
            assert!(
                approve_answer(&receipt, &other, "chris", false).is_err(),
                "{project} {issue}"
            );
        }
        let other_repo = GateBinding::new("cadence", "favcrm/pm", "CAD-1", 7, HEAD).unwrap();
        assert!(approve_answer(&receipt, &other_repo, "chris", false).is_err());
        assert!(approve_answer(&receipt, &binding(), "someone", false).is_err());
        let mut refused = receipt.clone();
        refused["state"] = json!("refused");
        assert!(approve_answer(&refused, &binding(), "chris", false).is_err());
    }

    #[test]
    fn a_standing_approval_receipt_must_name_the_outcome_of_the_same_approval() {
        let receipt = json!({"action": "merge", "approval_id": "merge-pr7-0123456789ab",
                             "duplicate": false, "head_sha": HEAD, "project": "cadence",
                             "issue": "CAD-1", "recorded_via": "hosted-owner-login",
                             "scope": {"pr": 7, "repo": "favcrm/cadence"},
                             "source": "chris", "state": "recorded"});
        // An ordinary receipt proves nothing about the wait that was asked for.
        assert!(approve_answer(&receipt, &binding(), "chris", true).is_err());
        // The outcome must name this approval and a known state.
        let mut other = receipt.clone();
        other["standing"] = json!({"approval_id": "merge-pr7-other", "state": "waiting"});
        assert!(approve_answer(&other, &binding(), "chris", true).is_err());
        let mut unknown = receipt.clone();
        unknown["standing"] = json!({"approval_id": "merge-pr7-0123456789ab", "state": "maybe"});
        assert!(approve_answer(&unknown, &binding(), "chris", true).is_err());
        let mut waiting = receipt.clone();
        waiting["standing"] = json!({"approval_id": "merge-pr7-0123456789ab", "state": "waiting"});
        assert!(approve_answer(&waiting, &binding(), "chris", true).is_ok());
    }

    fn answer(repos: Value, delivery: Value, approval: Value) -> Value {
        json!({"project": "cadence", "revision": 3, "repos": repos,
               "delivery": delivery, "delivery_approval": approval})
    }

    fn not_stored() -> Value {
        json!({"state": "not_stored", "reason": "x"})
    }

    #[test]
    fn delivery_policy_answer_needs_stored_repos_and_known_keys() {
        let set = json!({"state": "set", "repos": ["favcrm/cadence"]});
        let ok = answer(set.clone(), json!({"state": "absent"}), not_stored());
        let read = delivery_policy_answer(&ok, "cadence").unwrap();
        assert_eq!(read.remotes, vec!["github.com/favcrm/cadence".to_string()]);
        assert_eq!((read.delivery, read.approval), (None, None));
        let unset = answer(not_stored(), not_stored(), not_stored());
        let err = delivery_policy_answer(&unset, "cadence").unwrap_err();
        assert!(err.to_string().contains("nothing proves"), "{err}");
        let mut extra = ok.clone();
        extra["policy"] = json!("routine");
        let mut other_project = ok.clone();
        other_project["project"] = json!("pm");
        for body in [
            answer(
                json!({"state": "set", "repos": []}),
                json!({"state": "absent"}),
                not_stored(),
            ),
            answer(
                json!({"state": "set", "repos": ["github.com/favcrm/cadence"]}),
                json!({"state": "absent"}),
                not_stored(),
            ),
            answer(
                json!(["favcrm/cadence"]),
                json!({"state": "absent"}),
                not_stored(),
            ),
            answer(set.clone(), not_stored(), not_stored()),
            answer(set.clone(), json!(null), not_stored()),
            answer(set.clone(), json!({"state": "set"}), not_stored()),
            answer(set.clone(), json!({"state": "absent"}), json!(null)),
            answer(
                set.clone(),
                json!({"state": "absent"}),
                json!({"state": "approved", "digest": "d", "recorded_via": "operator-connection"}),
            ),
            extra,
            other_project,
            json!({"project": "cadence", "visibility": "private", "grants": []}),
        ] {
            assert!(delivery_policy_answer(&body, "cadence").is_err(), "{body}");
        }
    }

    #[test]
    fn delivery_policy_answer_accepts_the_optional_policy_keys_and_refuses_bad_shapes() {
        let set = json!({"state": "set", "repos": ["favcrm/cadence"]});
        let base = answer(set, json!({"state": "absent"}), not_stored());
        let with_settings = |settings: Value| {
            let mut body = base.clone();
            body["assigned_reviews"] = settings;
            body
        };
        let with_workflow = |workflow: Value| {
            let mut body = base.clone();
            body["review_workflow"] = workflow;
            body
        };

        // The tenant's own answers pass: settings with and without a default
        // profile, a workflow per action, and null for "stored as none".
        let mut both = base.clone();
        both["assigned_reviews"] = json!({"overridable_slots": ["standards"]});
        both["review_workflow"] = json!({"action": "enqueue_pr", "stages":
            [{"slots": [{"key": "standards", "profile": "ap_1", "brief": "review it",
                         "evidence_kind": "standards"}]}]});
        for ok in [
            with_settings(json!({"overridable_slots": []})),
            with_settings(
                json!({"overridable_slots": ["standards", "spec"], "default_profile": "ap_1"}),
            ),
            with_settings(Value::Null),
            with_workflow(Value::Null),
            with_workflow(json!({"action": "accept_artifact", "stages":
                [{"slots": [{"key": "artifact", "profile": "ap_1", "brief": "review it"}]}]})),
            both.clone(),
        ] {
            assert!(delivery_policy_answer(&ok, "cadence").is_ok(), "{ok}");
        }

        for bad in [
            with_settings(json!({"overridable_slots": [""]})),
            with_settings(json!({"overridable_slots": "standards"})),
            with_settings(json!({"overridable_slots": [], "default_profile": ""})),
            with_settings(json!({"overridable_slots": [], "extra": 1})),
            with_settings(json!("standards")),
            with_workflow(json!({"action": "other", "stages": []})),
            with_workflow(json!({"action": "enqueue_pr"})),
            with_workflow(json!({"action": "enqueue_pr", "stages": [{"slots": []}]})),
            with_workflow(json!({"action": "enqueue_pr", "stages":
                [{"slots": [{"key": "standards", "profile": "ap_1", "brief": "b"}]}]})),
            with_workflow(json!({"action": "enqueue_pr", "stages":
                [{"slots": [{"key": "standards", "profile": "ap_1", "brief": "b",
                             "evidence_kind": "browser-qa"}]}]})),
            with_workflow(json!({"action": "enqueue_pr", "stages":
                [{"slots": [{"key": "a", "profile": "ap_1", "brief": "b", "evidence_kind": "standards"},
                             {"key": "a", "profile": "ap_2", "brief": "b", "evidence_kind": "spec-security"}]}]})),
            with_workflow(json!({"action": "accept_artifact", "stages":
                [{"slots": [{"key": "a", "profile": "ap_1", "brief": "b",
                             "evidence_kind": "standards"}]}]})),
            with_workflow(json!({"action": "enqueue_pr", "stages":
                [{"slots": [{"key": "a/b", "profile": "ap_1", "brief": "b",
                             "evidence_kind": "standards"}]}]})),
            with_workflow(json!({"action": "enqueue_pr", "stages":
                [{"slots": [{"key": "a", "profile": "", "brief": "b",
                             "evidence_kind": "standards"}]}]})),
            with_workflow(json!({"action": "enqueue_pr", "stages":
                [{"slots": [{"key": "a", "profile": "ap_1", "brief": " ",
                             "evidence_kind": "standards"}]}]})),
            with_workflow(json!({"action": "enqueue_pr", "stages":
                [{"slots": [{"key": "a", "profile": "ap_1", "brief": "b",
                             "evidence_kind": "standards", "extra": 1}]}]})),
            with_workflow(json!({"action": "enqueue_pr", "stages":
                [{"slots": [{"key": "a", "profile": "ap_1", "brief": "b",
                             "evidence_kind": "standards"}], "extra": 1}]})),
            with_workflow(json!({"stages": []})),
            with_workflow(json!("enqueue_pr")),
        ] {
            assert!(delivery_policy_answer(&bad, "cadence").is_err(), "{bad}");
        }

        // An unknown top-level key still refuses even beside valid optional ones.
        let mut unknown = both;
        unknown["visibility"] = json!("private");
        assert!(delivery_policy_answer(&unknown, "cadence").is_err());
    }

    #[test]
    fn hosted_policy_resolves_through_the_native_functions() {
        // Absent delivery and no approval: exactly the native "no section".
        let none = ProjectPolicy {
            delivery: None,
            approval: None,
            remotes: vec![],
        };
        let local = delivery_policy::effective("cadence", Ok(None), None);
        assert_eq!(resolve("cadence", &none).0, local);
        // An inconsistent approval reads as none, as natively.
        let forged = ProjectPolicy {
            approval: Some(json!({"delivery_digest": "sha256:00", "delivery": null})),
            ..none
        };
        assert_eq!(resolve("cadence", &forged), (local, None));
        // A stored section is parsed by the native parser, with or without
        // its `delivery:` key, and is unapproved until an approval matches.
        let section =
            "reviews: {r: {kind: agent, focus: general}}\nrisk: [{require: [r]}]\nmax_revise: 4\n";
        let text = "---\ndelivery:\n  reviews: {r: {kind: agent, focus: general}}\n  risk: [{require: [r]}]\n  max_revise: 4\n---\n";
        let native = delivery_policy::effective(
            "cadence",
            delivery_policy::parse_project("cadence", Some(text)).map_err(|e| e.to_string()),
            None,
        );
        for stored in [
            section.to_string(),
            format!("delivery:\n  {}", section.replace('\n', "\n  ")),
        ] {
            let custom = ProjectPolicy {
                delivery: Some(stored),
                approval: None,
                remotes: vec![],
            };
            let (resolved, _) = resolve("cadence", &custom);
            assert_eq!(resolved, native);
            assert!(resolved
                .note
                .as_deref()
                .unwrap_or("")
                .starts_with("delivery_unapproved"));
        }
    }

    #[test]
    fn a_hosted_approval_counts_only_with_the_native_policy_digest() {
        let text =
            "reviews: {r: {kind: agent, focus: general}}\nrisk: [{require: [r]}]\nmax_revise: 4\n";
        let policy = delivery_policy::parse(&delivery_policy::section_front(text))
            .unwrap()
            .unwrap();
        let repos = json!({"state": "set", "repos": ["favcrm/cadence"]});
        let delivery = json!({"state": "set", "text": text});
        let approved = |digest: &str| {
            let body = answer(
                repos.clone(),
                delivery.clone(),
                json!({"state": "approved", "digest": digest,
                       "recorded_via": "hosted-owner-login"}),
            );
            resolve(
                "cadence",
                &delivery_policy_answer(&body, "cadence").unwrap(),
            )
        };
        let (native, approval) = approved(&delivery_policy::digest(&policy));
        assert_eq!((native.source, native.note.as_deref()), ("approved", None));
        assert!(approval.is_some());
        // A digest of the raw text is not the native digest: unapproved.
        use sha2::{Digest, Sha256};
        let raw: String = Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        for digest in [raw.clone(), format!("sha256:{raw}")] {
            let (resolved, approval) = approved(&digest);
            assert_eq!(approval, None);
            assert!(resolved
                .note
                .as_deref()
                .unwrap_or("")
                .starts_with("delivery_unapproved"));
        }
    }

    /// CAD-2708: the hosted readback answers the digest the core gives the
    /// owner-saved section under `policy_owner_approved`, the call the
    /// hosted gate makes. For every way the owner may write that section
    /// (wrapped as the host wraps it), the CLI then
    /// resolves the same approved policy at the same digest, and classifies
    /// a PR into the same requirements the gate's core call returns —
    /// here the floor review plus Browser QA for a shared-navigation change.
    #[test]
    fn the_cli_and_the_gate_agree_on_an_owner_saved_section() {
        // Synthetic trusted lists: no path of the PR is in the repository's
        // own `browser_qa` table, so Browser QA can come only from the policy.
        const RISK: &str = "[schema]\npaths = [\"sys/schema.rs\"]\n[trigger1]\n\
            paths = [\"sys/auth.rs\"]\n[trigger3]\npaths = [\"secrets/**\"]\n[trigger4]\n\
            paths = [\"sys/supply.lock\"]\n[trigger6]\npaths = [\"sys/rollout.rs\"]\n\
            [trigger7]\npaths = [\"sys/rules/**\"]\n[operator]\npaths = [\"deploy/**\"]\n\
            [browser_qa]\npaths = [\"ui/**\"]\n[routine]\npaths = [\"docs/**/*.md\"]\n";
        const ONE: &str =
            "one_review_include = [\"src/**\", \"docs/**\"]\none_review_exclude = []\n";
        let value = "reviews:\n  review: {kind: agent, focus: general}\n  \
                     qa: {kind: agent, focus: browser-qa}\nrisk:\n  - require: [review]\n  \
                     - when: {paths: [\"src/components/nav/**\"]}\n    require: [review, qa]\n";
        let keyed: String = std::iter::once("delivery:\n".to_string())
            .chain(value.lines().map(|l| format!("  {l}\n")))
            .collect();
        let changes = json!([{"status": "M", "old_mode": "100644", "new_mode": "100644",
                              "path": "src/components/nav/SiteNav.tsx"}]);
        let lists = cadence_core::delivery_requirements::TrustedLists {
            risk_paths: Some(RISK),
            one_review: Some(ONE),
        };
        let mut digests = Vec::new();
        for stored in [
            value.to_string(),
            keyed.clone(),
            format!("# Browser QA for shared navigation\n\n{keyed}"),
            format!("\u{feff}# note\n{}", value.replace('\n', "\r\n")),
        ] {
            let request = json!({"v": 1, "op": "delivery.requirements.evaluate", "input": {
                "policy": delivery_policy::section_front(&stored),
                "policy_owner_approved": true,
                "changes": changes, "lines": 12,
                "risk_paths": RISK, "one_review_paths": ONE}});
            let gate: Value = serde_json::from_slice(&cadence_core::evaluate(
                &serde_json::to_vec(&request).unwrap(),
            ))
            .unwrap();
            assert_eq!(gate["ok"], true, "{gate}");
            let gate = &gate["value"];
            assert_eq!(gate["policy_source"], "approved", "{gate}");
            let digest = gate["policy_digest"].as_str().unwrap().to_string();

            let body = answer(
                json!({"state": "set", "repos": ["favcrm/cadence"]}),
                json!({"state": "set", "text": stored}),
                json!({"state": "approved", "digest": digest,
                       "recorded_via": "hosted-owner-login"}),
            );
            let (resolved, approval) = resolve(
                "cadence",
                &delivery_policy_answer(&body, "cadence").unwrap(),
            );
            assert_eq!(
                (resolved.source, resolved.note.as_deref()),
                ("approved", None)
            );
            assert!(approval.is_some());
            assert_eq!(resolved.digest, digest);
            let rows: Vec<cadence_core::delivery_requirements::Change> =
                serde_json::from_value(changes.clone()).unwrap();
            let cli = cadence_core::delivery_requirements::classify(&resolved, &rows, 12, &lists);
            let cli = serde_json::to_value(&cli).unwrap();
            assert_eq!(cli, gate["requirements"], "{stored:?}");
            assert_eq!(cli["browser_qa"], true, "{cli}");
            let names: Vec<&str> = cli["required_reviews"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|r| r["name"].as_str())
                .collect();
            assert!(names.contains(&"qa"), "{cli}");
            digests.push(digest);
        }
        digests.dedup();
        assert_eq!(digests.len(), 1, "one policy, one digest: {digests:?}");
    }

    #[test]
    fn delivery_set_validates_repos_and_its_receipt() {
        assert!(set_delivery_repos(&["favcrm/cadence".into(), "evil".into()]).is_err());
        assert!(set_delivery_repos(&[]).is_err());
        let repos =
            set_delivery_repos(&["favcrm/cadence".into(), "FavCRM/Cadence".into()]).unwrap();
        assert_eq!(repos, vec!["favcrm/cadence".to_string()]);
        let ok = json!({"state": "recorded", "project": "cadence", "repos": ["favcrm/cadence"],
                        "delivery": null, "revision": 2});
        assert!(set_delivery_answer(&ok, "cadence", &repos, None).is_ok());
        assert!(set_delivery_answer(&ok, "pm", &repos, None).is_err());
        assert!(set_delivery_answer(&ok, "cadence", &repos, Some("max_revise: 4")).is_err());
        let mut other = ok.clone();
        other["repos"] = json!(["favcrm/pm"]);
        assert!(set_delivery_answer(&other, "cadence", &repos, None).is_err());
        let mut refused = ok.clone();
        refused["state"] = json!("refused");
        assert!(set_delivery_answer(&refused, "cadence", &repos, None).is_err());
    }

    #[test]
    fn delivery_preview_refuses_drift_and_pre_preview_boards() {
        let preview: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/hosted-cadence-delivery-preview.json"
        ))
        .unwrap();
        let repos = [
            "favcrm/cadence".to_string(),
            "favcrm/social-content".to_string(),
        ];
        assert!(preview_delivery_answer(preview.clone(), "cadence", &repos, None).is_ok());
        assert!(preview_delivery_answer(preview.clone(), "cadence", &repos[..1], None).is_err());
        assert!(
            preview_delivery_answer(preview, "cadence", &repos, Some("max_revise: 4")).is_err()
        );

        let old = json!({"project":"cadence","revision":null,"repos":{"state":"not_stored"},
                         "delivery":{"state":"not_stored"},"delivery_approval":{"state":"not_stored"}});
        assert!(preview_delivery_answer(old, "cadence", &repos, None).is_err());
    }

    /// The classifier refuses a PR outside the ticket project's declared
    /// remotes before any GitHub read.
    struct Fixture(Vec<String>);
    impl GhRead for Fixture {
        fn gh_read(&self, args: &[&str]) -> Result<String> {
            panic!("no GitHub read expected, got gh {args:?}")
        }
    }
    impl RequirementInputs for Fixture {
        fn issue_project(&self, _issue: &str) -> Result<String> {
            Ok("cadence".into())
        }
        fn pr_refusal(&self, project: &str, pr_url: &str) -> Result<Option<String>> {
            crate::delivery::pr_refusal_for_remotes(project, pr_url, || Ok(self.0.clone()))
        }
        fn policy(
            &self,
            _project: &str,
        ) -> Result<(delivery_policy::Resolved, Option<delivery_policy::Approved>)> {
            panic!("no policy read expected")
        }
    }

    #[test]
    fn a_foreign_repo_is_refused_before_github_is_read() {
        let inputs = Fixture(vec!["github.com/favcrm/cadence".into()]);
        let err = classify_from(
            &inputs,
            &json!({"issue": "CAD-1", "pr": "https://github.com/evil/cadence/pull/7", "head": HEAD}),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("not a repo of project cadence"),
            "{err}"
        );
    }

    // CAD-2081 acceptance for the hosted workflow-row reader, authored from the
    // ticket by someone other than the implementer; implementers must not edit it.
    fn workflow_entry(kind: &str, principal: &str) -> Value {
        let mut row = entry(
            "favcrm/cadence",
            kind,
            principal,
            "ignored",
            "20261103120000",
        );
        let obj = row.as_object_mut().unwrap();
        obj.remove("github_login");
        obj.insert("reviewer".into(), json!(principal));
        obj.insert("identity_source".into(), json!("workflow-oidc"));
        let (sha, base) = ("d".repeat(40), "e".repeat(40));
        for (k, v) in [
            ("run_id", "9001"),
            ("run_attempt", "1"),
            ("workflow_sha", sha.as_str()),
            ("jti", "jti-0123456789ab"),
            ("base_sha", base.as_str()),
        ] {
            obj.insert(k.into(), json!(v));
        }
        row
    }

    fn doc_with(row: Value) -> Value {
        let mut doc = hosted_doc();
        doc["verdicts"] = json!([row]);
        doc
    }

    // CAD-2740: a mock board that predates the fields refuses each with the
    // typed code the transport raises for a 400 `invalid_request`.
    fn mock_board(
        knows_agent: bool,
        knows_body: bool,
        reads: &mut Vec<Map<String, Value>>,
    ) -> impl FnMut(Map<String, Value>) -> Result<Value> + '_ {
        move |asked| {
            reads.push(asked.clone());
            if asked.contains_key("include_agent_reviews") && !knows_agent {
                return Err(Error::invalid(
                    crate::remote_cli::VERDICT_AGENT_REVIEWS_UNSUPPORTED,
                    "unsupported",
                ));
            }
            if asked.contains_key("include_body") && !knows_body {
                return Err(Error::invalid(
                    crate::remote_cli::VERDICT_BODY_UNSUPPORTED,
                    "unsupported",
                ));
            }
            let mut doc = hosted_doc();
            if asked.contains_key("include_agent_reviews") {
                let human = doc["verdicts"][0].clone();
                doc["verdicts"] = json!([human, agent_entry("spec-security")]);
            }
            if asked.contains_key("include_body") {
                for row in doc["verdicts"].as_array_mut().unwrap() {
                    row["body"] = json!("text");
                }
            }
            Ok(doc)
        }
    }

    #[test]
    fn a_board_without_agent_reviews_is_read_again_without_the_field() {
        // Older board: refuses the field, then answers the plain read.
        let mut reads = Vec::new();
        let (doc, code) =
            verdicts_with(&mut mock_board(false, false, &mut reads), &binding(), false).unwrap();
        assert_eq!(code, 0);
        assert_eq!(doc["verdicts"].as_array().unwrap().len(), 1);
        assert_eq!(reads.len(), 2);
        assert_eq!(reads[0]["include_agent_reviews"], json!(true));
        assert!(!reads[1].contains_key("include_agent_reviews"));
        // Current board: one read, agent row shown.
        let mut reads = Vec::new();
        let (doc, _) =
            verdicts_with(&mut mock_board(true, true, &mut reads), &binding(), false).unwrap();
        assert_eq!(reads.len(), 1);
        assert_eq!(doc["verdicts"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn the_body_read_chain_is_bounded_and_ends_in_the_plain_read() {
        // Neither field known: agent+body, body, plain-with-agent, plain.
        let mut reads = Vec::new();
        let (doc, code) =
            verdicts_with(&mut mock_board(false, false, &mut reads), &binding(), true).unwrap();
        assert_eq!(code, 0);
        assert_eq!(reads.len(), 4, "{reads:?}");
        assert!(
            reads[0].contains_key("include_agent_reviews") && reads[0].contains_key("include_body")
        );
        assert!(
            !reads[1].contains_key("include_agent_reviews")
                && reads[1].contains_key("include_body")
        );
        assert!(
            reads[2].contains_key("include_agent_reviews")
                && !reads[2].contains_key("include_body")
        );
        assert!(
            !reads[3].contains_key("include_agent_reviews")
                && !reads[3].contains_key("include_body")
        );
        assert_eq!(doc["verdicts"].as_array().unwrap().len(), 1);
        assert!(doc["bodies"].as_str().unwrap().starts_with("unavailable"));
        // Knows agent reviews, not bodies: 2 reads, the agent row survives.
        let mut reads = Vec::new();
        let (doc, _) =
            verdicts_with(&mut mock_board(true, false, &mut reads), &binding(), true).unwrap();
        assert_eq!(reads.len(), 2, "{reads:?}");
        assert_eq!(doc["verdicts"].as_array().unwrap().len(), 2);
        // Knows bodies, not agent reviews (a board from before AOS-727):
        // 2 reads, the second keeps include_body, and the text survives.
        let mut reads = Vec::new();
        let (doc, _) =
            verdicts_with(&mut mock_board(false, true, &mut reads), &binding(), true).unwrap();
        assert_eq!(reads.len(), 2, "{reads:?}");
        assert!(
            !reads[1].contains_key("include_agent_reviews")
                && reads[1].contains_key("include_body")
        );
        assert_eq!(doc["verdicts"].as_array().unwrap().len(), 1);
        assert_eq!(doc["bodies"], "included");
        // Knows both: one read with text.
        let mut reads = Vec::new();
        let (doc, _) =
            verdicts_with(&mut mock_board(true, true, &mut reads), &binding(), true).unwrap();
        assert_eq!(reads.len(), 1);
        assert_eq!(doc["bodies"], "included");
    }

    // CAD-2740 / AOS-727: an agent reviewer profile's row has no login and the
    // `agent_ap_<id>` subject as reviewer; it must not fail the whole read.
    fn agent_entry(kind: &str) -> Value {
        let mut row = entry(
            "favcrm/cadence",
            kind,
            "agent_ap_0123",
            "ignored",
            "20261103130000",
        );
        let obj = row.as_object_mut().unwrap();
        obj.insert("github_login".into(), Value::Null);
        obj.insert("reviewer".into(), json!("agent_ap_0123"));
        obj.insert("identity_source".into(), json!("agent-profile"));
        row
    }

    #[test]
    fn an_agent_profile_row_reads_beside_owner_attested_rows() {
        let mut doc = hosted_doc();
        let human = doc["verdicts"][0].clone();
        doc["verdicts"] = json!([human, agent_entry("spec-security")]);
        let (read, code) = verdicts_answer(&doc, &binding()).unwrap();
        assert_eq!(code, 0);
        let rows = read["verdicts"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["identity_source"], "owner-attested");
        assert_eq!(rows[0]["github_login"], "alice");
        assert_eq!(rows[1]["identity_source"], "agent-profile");
        assert_eq!(rows[1]["reviewer"], "agent_ap_0123");
        assert!(rows[1].get("github_login").is_none(), "{}", rows[1]);
        // An absent github_login reads the same as null.
        let mut absent = agent_entry("standards");
        absent.as_object_mut().unwrap().remove("github_login");
        assert!(verdicts_answer(&doc_with(absent), &binding()).is_ok());
        // An agent row that names a login contradicts itself.
        let mut named = agent_entry("standards");
        named["github_login"] = json!("alice");
        assert!(verdicts_answer(&doc_with(named), &binding()).is_err());
        // A source nobody defined is still refused, never read as attested.
        let mut future = agent_entry("standards");
        future["identity_source"] = json!("agent-profile-v2");
        assert!(verdicts_answer(&doc_with(future), &binding()).is_err());
    }

    #[test]
    fn an_assigned_review_row_reads_with_no_login_and_validates_assignment_metadata() {
        let assigned_base = || {
            let mut row = agent_entry("standards");
            let obj = row.as_object_mut().unwrap();
            obj.insert("identity_source".into(), json!("assigned-review"));
            obj.remove("github_login");
            row
        };

        // Bare assigned-review row without optional assignment/workflow metadata reads.
        let (read, code) = verdicts_answer(&doc_with(assigned_base()), &binding()).unwrap();
        assert_eq!(code, 0);
        let bare_row = &read["verdicts"][0];
        assert_eq!(bare_row["identity_source"], "assigned-review");
        assert_eq!(bare_row["reviewer"], "agent_ap_0123");
        assert!(bare_row.get("github_login").is_none(), "{bare_row}");

        // Null github_login reads the same as absent.
        let mut null_login = assigned_base();
        null_login["github_login"] = Value::Null;
        assert!(verdicts_answer(&doc_with(null_login), &binding()).is_ok());

        // Assigned-review row with full assignment metadata preserves all three fields.
        let mut with_assignment = assigned_base();
        with_assignment["assignment_id"] = json!("asg_123");
        with_assignment["assignment_slot"] = json!("standards");
        with_assignment["assignment_generation"] = json!(2);
        let (read, _) = verdicts_answer(&doc_with(with_assignment), &binding()).unwrap();
        let row = &read["verdicts"][0];
        assert_eq!(row["assignment_id"], "asg_123");
        assert_eq!(row["assignment_slot"], "standards");
        assert_eq!(row["assignment_generation"], 2);

        // Assigned-review row with full workflow metadata (+ assignment metadata) preserves all fields.
        let mut with_workflow = assigned_base();
        with_workflow["assignment_id"] = json!("asg_456");
        with_workflow["assignment_slot"] = json!("spec-security");
        with_workflow["assignment_generation"] = json!(1);
        with_workflow["run_id"] = json!("46179438244");
        with_workflow["run_attempt"] = json!("1");
        with_workflow["workflow_sha"] = json!(HEAD);
        with_workflow["jti"] = json!("jti-assigned-1");
        with_workflow["base_sha"] = json!(HEAD);
        let (read, _) = verdicts_answer(&doc_with(with_workflow), &binding()).unwrap();
        let row = &read["verdicts"][0];
        assert_eq!(row["assignment_id"], "asg_456");
        for field in ["run_id", "run_attempt", "workflow_sha", "jti", "base_sha"] {
            assert!(
                row[field].as_str().is_some_and(|v| !v.is_empty()),
                "{field}"
            );
        }

        // Naming a github_login on an assigned-review row contradicts itself and fails closed.
        let mut named = assigned_base();
        named["github_login"] = json!("alice");
        assert!(verdicts_answer(&doc_with(named), &binding()).is_err());

        // Partial assignment metadata fails closed.
        let mut partial_assignment = assigned_base();
        partial_assignment["assignment_id"] = json!("asg_only");
        assert!(verdicts_answer(&doc_with(partial_assignment), &binding()).is_err());

        let mut missing_id = assigned_base();
        missing_id["assignment_slot"] = json!("standards");
        missing_id["assignment_generation"] = json!(1);
        assert!(verdicts_answer(&doc_with(missing_id), &binding()).is_err());

        // Invalid assignment_generation values (0, negative, string, float) fail closed.
        for bad_gen in [json!(0), json!(-1), json!("1"), json!(1.5)] {
            let mut row = assigned_base();
            row["assignment_id"] = json!("asg_123");
            row["assignment_slot"] = json!("standards");
            row["assignment_generation"] = bad_gen.clone();
            assert!(
                verdicts_answer(&doc_with(row), &binding()).is_err(),
                "bad assignment_generation {bad_gen} should refuse"
            );
        }

        // Partial or empty workflow metadata fails closed.
        let mut partial_workflow = assigned_base();
        partial_workflow["run_id"] = json!("46179438244");
        assert!(verdicts_answer(&doc_with(partial_workflow), &binding()).is_err());

        let mut empty_workflow_field = assigned_base();
        empty_workflow_field["run_id"] = json!("46179438244");
        empty_workflow_field["run_attempt"] = json!("1");
        empty_workflow_field["workflow_sha"] = json!("");
        empty_workflow_field["jti"] = json!("jti-1");
        empty_workflow_field["base_sha"] = json!(HEAD);
        assert!(verdicts_answer(&doc_with(empty_workflow_field), &binding()).is_err());

        // Unknown identity_source still fails closed.
        let mut unknown = assigned_base();
        unknown["identity_source"] = json!("assigned-review-v2");
        assert!(verdicts_answer(&doc_with(unknown), &binding()).is_err());
    }

    #[test]
    fn an_agent_profile_receipt_needs_no_login_but_an_attested_one_does() {
        let mut receipt = json!({"state": "recorded", "duplicate": false, "project": "cadence",
                             "repo": "favcrm/cadence", "issue": "CAD-1", "pr": 7, "head": HEAD,
                             "reviewer": "agent_ap_0123", "reviewer_id": "agent_ap_0123",
                             "github_login": null, "identity_source": "agent-profile",
                             "verdict": {"project": "cadence", "repo": "favcrm/cadence",
                                         "name": "20261101120000-standards-verdict.md",
                                         "stamp": "20261101120000",
                                         "kind": "standards", "outcome": "pass",
                                         "title_outcome": "pass", "section_outcome": "pass",
                                         "reviewer": "agent_ap_0123", "risk": "auto",
                                         "reviewer_id": "agent_ap_0123"}});
        assert!(verdict_answer(&receipt, &binding(), "standards", "pass", "pass", "pass").is_ok());
        receipt["github_login"] = json!("alice");
        assert!(verdict_answer(&receipt, &binding(), "standards", "pass", "pass", "pass").is_err());
        receipt["github_login"] = Value::Null;
        receipt["identity_source"] = json!("owner-attested");
        assert!(verdict_answer(&receipt, &binding(), "standards", "pass", "pass", "pass").is_err());
        receipt["identity_source"] = json!("agent-profile-v2");
        assert!(verdict_answer(&receipt, &binding(), "standards", "pass", "pass", "pass").is_err());
    }

    #[test]
    fn a_workflow_row_has_no_login_and_must_name_its_run_and_base() {
        // A well-formed workflow row is read, carries its run evidence, and has no login.
        let (read, code) = verdicts_answer(
            &doc_with(workflow_entry("standards", "svc_std")),
            &binding(),
        )
        .unwrap();
        assert_eq!(code, 0);
        let row = &read["verdicts"][0];
        assert_eq!(row["identity_source"], "workflow-oidc");
        assert!(row.get("github_login").is_none(), "{row}");
        for field in ["run_id", "run_attempt", "workflow_sha", "jti", "base_sha"] {
            assert!(
                row[field].as_str().is_some_and(|v| !v.is_empty()),
                "{field}"
            );
        }
        // A null login is the same as none.
        let mut null_login = workflow_entry("standards", "svc_std");
        null_login["github_login"] = json!(null);
        assert!(verdicts_answer(&doc_with(null_login), &binding()).is_ok());

        // A workflow row that names a login contradicts itself.
        for login in [json!("alice"), json!(""), json!(7)] {
            let mut row = workflow_entry("standards", "svc_std");
            row["github_login"] = login.clone();
            assert!(
                verdicts_answer(&doc_with(row), &binding()).is_err(),
                "login {login}"
            );
        }
        // Each run field is required, and an empty one is missing (base_sha too: a
        // row that records no base proves nothing about the branch it was filed for).
        for field in ["run_id", "run_attempt", "workflow_sha", "jti", "base_sha"] {
            let mut gone = workflow_entry("spec-security", "svc_spec");
            gone.as_object_mut().unwrap().remove(field);
            assert!(
                verdicts_answer(&doc_with(gone), &binding()).is_err(),
                "{field} absent"
            );
            let mut empty = workflow_entry("spec-security", "svc_spec");
            empty[field] = json!(" ");
            assert!(
                verdicts_answer(&doc_with(empty), &binding()).is_err(),
                "{field} blank"
            );
        }
        // An identity_source this reader does not know is refused, not read as attested.
        for source in [
            json!("oidc"),
            json!("workflow"),
            json!(""),
            json!("WORKFLOW-OIDC"),
            json!(1),
            json!(true),
        ] {
            let mut row = workflow_entry("standards", "svc_std");
            row["identity_source"] = source.clone();
            assert!(
                verdicts_answer(&doc_with(row), &binding()).is_err(),
                "source {source}"
            );
        }
        // ...including on a row that also carries a login, which would otherwise read
        // as an owner attestation under a source nobody defined.
        for source in ["oidc", "workflow", "WORKFLOW-OIDC", "", "owner"] {
            let mut row = entry(
                "favcrm/cadence",
                "standards",
                "user_a",
                "alice",
                "20261103120000",
            );
            row["identity_source"] = json!(source);
            assert!(
                verdicts_answer(&doc_with(row), &binding()).is_err(),
                "attested {source:?}"
            );
        }
        // The owner-attested path still needs its login: naming the source, or
        // leaving it out, does not excuse the missing attestation.
        for source in [Some("owner-attested"), None, Some("")] {
            let mut row = entry(
                "favcrm/cadence",
                "standards",
                "user_a",
                "alice",
                "20261103120000",
            );
            row.as_object_mut().unwrap().remove("github_login");
            if let Some(s) = source {
                row["identity_source"] = json!(s);
            }
            assert!(
                verdicts_answer(&doc_with(row), &binding()).is_err(),
                "source {source:?}"
            );
        }
        // ...and an owner-attested row still reads, with no run fields invented for it.
        let (kept, _) = verdicts_answer(&hosted_doc(), &binding()).unwrap();
        assert_eq!(kept["verdicts"][0]["identity_source"], "owner-attested");
        assert_eq!(kept["verdicts"][0]["github_login"], "alice");
        assert!(kept["verdicts"][0].get("workflow_sha").is_none());
    }

    #[test]
    fn cad1946_hosted_gate_validators_enforce_bindings() {
        let head = HEAD;
        // delivery_check: pass -> 0, refused -> 1, repo/pr/head/project/issue mismatch -> err
        let pass = json!({
            "state": "pass", "ok": true, "project": "cadence", "issue": "CAD-1946",
            "repo": "favcrm/cadence", "pr": 7, "head": head, "reasons": []
        });
        assert_eq!(
            delivery_check_answer(
                &pass,
                Some("cadence"),
                Some("CAD-1946"),
                "favcrm/cadence",
                7,
                Some(head)
            )
            .unwrap()
            .1,
            0
        );
        let refused = json!({
            "state": "refused", "ok": false, "project": "cadence", "issue": "CAD-1946",
            "repo": "favcrm/cadence", "pr": 7, "head": head, "reasons": ["need review"]
        });
        assert_eq!(
            delivery_check_answer(
                &refused,
                Some("cadence"),
                Some("CAD-1946"),
                "favcrm/cadence",
                7,
                None
            )
            .unwrap()
            .1,
            1
        );
        assert!(delivery_check_answer(
            &pass,
            Some("other"),
            Some("CAD-1946"),
            "favcrm/cadence",
            7,
            None
        )
        .is_err());
        assert!(delivery_check_answer(
            &pass,
            Some("cadence"),
            Some("CAD-99"),
            "favcrm/cadence",
            7,
            None
        )
        .is_err());
        assert!(delivery_check_answer(&pass, None, None, "favcrm/other", 7, None).is_err());

        // delivery_enqueue: valid receipt passes; missing evidence_id or wrong head/project/issue fails as unknown
        let enq = json!({
            "state": "enqueued", "ok": true, "project": "cadence", "issue": "CAD-1946",
            "repo": "favcrm/cadence", "pr": 7, "head": head,
            "evidence_id": "ev_1", "queued": true, "auto_merge_enabled": true
        });
        assert!(delivery_enqueue_answer(
            &enq,
            Some("cadence"),
            Some("CAD-1946"),
            "favcrm/cadence",
            7,
            head,
            false
        )
        .is_ok());
        assert!(delivery_enqueue_answer(
            &enq,
            Some("other"),
            Some("CAD-1946"),
            "favcrm/cadence",
            7,
            head,
            false
        )
        .is_err());
        assert!(delivery_enqueue_answer(
            &enq,
            Some("cadence"),
            Some("CAD-99"),
            "favcrm/cadence",
            7,
            head,
            false
        )
        .is_err());
        assert!(
            delivery_enqueue_answer(&enq, None, None, "favcrm/cadence", 8, head, false).is_err()
        );

        // revoke_project
        let rev = json!({"state": "revoked", "approval_id": "ap-1", "project": "cadence", "revoked_at": "2026-11-15T00:00:00Z"});
        assert!(revoke_project_answer(&rev, Some("cadence"), "ap-1").is_ok());
        assert!(revoke_project_answer(&rev, Some("other"), "ap-1").is_err());

        // approve_scope_project & scope_project
        let sc_rec = json!({
            "state": "recorded", "duplicate": false, "approval_id": "sc-1",
            "project": "cadence", "issue": "CAD-1946", "scope_digest": "deadbeef",
            "source": "op", "recorded_via": "hosted-owner-login"
        });
        assert!(approve_scope_project_answer(&sc_rec, "cadence", "CAD-1946", "op", None).is_ok());
        assert!(approve_scope_project_answer(&sc_rec, "other", "CAD-1946", "op", None).is_err());
        let sc_read = json!({
            "state": "ok", "project": "cadence", "issue": "CAD-1946", "current_digest": "deadbeef",
            "approvals": [{
                "approval_id": "sc-1", "scope_digest": "deadbeef", "source": "op",
                "recorded_via": "hosted-owner-login", "revoked_at": null
            }]
        });
        let (norm, code) = scope_project_answer(&sc_read, "cadence", "CAD-1946").unwrap();
        assert_eq!(code, 0);
        assert_eq!(norm["approvals"][0]["digest"], "deadbeef");
        assert_eq!(norm["approvals"][0]["revoked"], false);
        assert!(scope_project_answer(
            &json!({
                "state": "ok", "project": "cadence", "issue": "CAD-1946",
                "approvals": [{
                    "approval_id": "sc-1", "scope_digest": "deadbeef",
                    "source": "op", "recorded_via": "hosted-owner-login"
                }]
            }),
            "cadence",
            "CAD-1946"
        )
        .is_err());
        assert!(scope_project_answer(
            &json!({"state": "not_found", "project": "other", "issue": "CAD-1946"}),
            "cadence",
            "CAD-1946"
        )
        .is_err());

        // designate, designations, digest
        let des = json!({"state": "recorded", "project": "cadence", "designation": {"alias": "bot-1", "project": "cadence"}});
        assert!(designate_project_answer(&des, "bot-1", "cadence", false).is_ok());
        assert!(designate_project_answer(
            &json!({"state": "revoked", "project": "cadence", "alias": "bot-1", "revoked": true}),
            "bot-1",
            "cadence",
            true
        )
        .is_ok());
        assert!(designations_project_answer(
            &json!({"state": "ok", "project": "cadence", "designations": []}),
            Some("cadence")
        )
        .is_ok());
        assert!(digest_project_answer(
            &json!({"state": "ok", "project": "cadence", "approvals": []}),
            Some("cadence")
        )
        .is_ok());

        // delegated approval
        let del = json!({
            "state": "recorded", "duplicate": false,
            "approval": {
                "approval_id": "del-1", "project": "cadence", "issue": "CAD-1946",
                "head_sha": head, "scope": {"repo": "favcrm/cadence", "pr": 7}
            }
        });
        assert!(approve_delegated_project_answer(
            &del,
            Some("cadence"),
            Some("CAD-1946"),
            "favcrm/cadence",
            7,
            head
        )
        .is_ok());
        assert!(approve_delegated_project_answer(
            &del,
            Some("other"),
            None,
            "favcrm/cadence",
            7,
            head
        )
        .is_err());

        // CAD-3060 approval request receipt validation
        let apr_ok = json!({
            "ok": true,
            "duplicate": false,
            "request": {
                "id": "apr_1234",
                "short_code": "APR-ABCD1234",
                "project": "cadence",
                "issue": "CAD-3060",
                "repo": "favcrm/cadence",
                "pr": 7,
                "head": head,
                "state": "pending",
                "url": "https://fav-limited.cadencecloud.app/projects/cadence/issues/CAD-3060?approval=apr_1234"
            }
        });
        assert!(approval_request_create_answer(
            &apr_ok,
            "cadence",
            "CAD-3060",
            "favcrm/cadence",
            7,
            head
        )
        .is_ok());
        assert!(approval_request_create_answer(
            &apr_ok,
            "other",
            "CAD-3060",
            "favcrm/cadence",
            7,
            head
        )
        .is_err());
        assert!(approval_request_create_answer(
            &apr_ok,
            "cadence",
            "CAD-3060",
            "favcrm/cadence",
            7,
            OTHER
        )
        .is_err());
        assert!(approval_request_decide_answer(
            &json!({"ok": true, "state": "approved"}),
            "approve"
        )
        .is_ok());
        assert!(approval_request_decide_answer(
            &json!({"ok": true, "state": "rejected"}),
            "approve"
        )
        .is_err());
        assert!(approval_request_decide_answer(
            &json!({"ok": true, "state": "rejected"}),
            "reject"
        )
        .is_ok());
        assert!(approval_request_decide_answer(
            &json!({"ok": true, "state": "approved"}),
            "unknown"
        )
        .is_err());

        let mut bad_code = apr_ok.clone();
        bad_code["request"]["short_code"] = json!("APR-\x1b[31m1");
        assert!(approval_request_create_answer(
            &bad_code,
            "cadence",
            "CAD-3060",
            "favcrm/cadence",
            7,
            head
        )
        .is_err());

        assert!(valid_delivery_text("Approve PR #2431"));
        assert!(!valid_delivery_text("user"));
        assert!(!valid_delivery_text("Daemon"));
        assert!(!valid_delivery_text(&"x".repeat(201)));
        assert!(!valid_delivery_text("bad\u{0085}ctrl"));
        assert_eq!(truncate_utf8_bytes("café", 4), "caf");
    }
}
