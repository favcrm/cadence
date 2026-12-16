use super::{args, call, check_receipt, refuse, row_text, short, text, GateBinding};
use crate::error::Result;
use crate::remote_cli::RemoteTarget;
use serde_json::{json, Value};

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
) -> Result<Value> {
    let mut call_args = binding.arguments();
    call_args.insert("source".into(), json!(source));
    let body = call(target, wake_timeout, "audit_approve_project", call_args)?;
    approve_answer(&body, binding, source)
}

pub(crate) fn approve_answer(body: &Value, binding: &GateBinding, source: &str) -> Result<Value> {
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
        text(body, "approval_id", verb)?;
        text(body, "recorded_via", verb)?;
        if !body["duplicate"].is_boolean() {
            return Err(refuse(format!("`{verb}` receipt has no duplicate flag")));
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
