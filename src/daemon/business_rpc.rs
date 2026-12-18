//! CAD-2940 (CAD-2941..CAD-2944): Daemon RPCs for business project metadata,
//! milestone authoring, structured deliverable submission/sign-off, project
//! schema discovery, and Project Financials + scoped external share links.
//!
//! Security boundary:
//! - Read/propose/draft RPCs allow attributable agent callers (`resolve_actor`).
//! - Approval, award, budget-mutation, milestone/project-edit, and share-link
//!   RPCs strictly require `operator_connection` and reject forged identity
//!   fields (`reject_identity_fields` + `reject_operator_fields`).

use serde_json::{json, Value};

use super::*;
use crate::error::{Error, Result};
use crate::issue::work::milestones_write::{upsert_milestone, UpsertMilestoneInput};
use crate::issue::work::MilestoneStatus;
use crate::issue::write::{decide_deliverable, patch_project, submit_deliverable, ProjectPatch};

fn optional_i64(params: &Value, key: &str) -> Result<Option<i64>> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_i64()
            .map(Some)
            .ok_or_else(|| Error::rejected(format!("'{key}' must be an integer"))),
    }
}

fn required_i64(params: &Value, key: &str) -> Result<i64> {
    optional_i64(params, key)?
        .ok_or_else(|| Error::rejected(format!("missing required integer '{key}'")))
}

fn reject_forged_business_fields(params: &Value, verb: &str) -> Result<()> {
    reject_identity_fields(params, verb)?;
    reject_operator_fields(verb, params)?;
    if let Some(obj) = params.as_object() {
        for field in [
            "approved_by",
            "decided_by",
            "submitted_by",
            "created_by",
            "as_operator",
            "operator",
        ] {
            if obj.contains_key(field) {
                return Err(Error::rejected(format!(
                    "{verb}: forged field '{field}' is refused — server derives attribution"
                )));
            }
        }
    }
    Ok(())
}

impl Shared {
    fn resolve_business_actor(&self, params: &Value, peer_pid: u32) -> Result<String> {
        reject_forged_business_fields(params, "business rpc")?;
        self.policy_actor(peer_pid, "business rpc")
    }

    /// Operator-only: update project display name, goal, preset, client, target_date, financials_enabled.
    pub(super) fn rpc_project_patch(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        reject_forged_business_fields(params, "project patch")?;
        self.operator_connection("project patch", params, peer_pid)?;
        let key = required_str(params, "key")?;
        let patch = ProjectPatch {
            name: optional_str(params, "name").map(str::to_string),
            goal: optional_str(params, "goal").map(str::to_string),
            preset: optional_str(params, "preset").map(str::to_string),
            client: optional_str(params, "client").map(str::to_string),
            target_date: optional_str(params, "target_date").map(str::to_string),
            financials_enabled: params.get("financials_enabled").and_then(Value::as_bool),
        };
        let pm = self.pm()?;
        let out = patch_project(&pm, key, &patch, "operator")?;
        self.wake();
        Ok(out)
    }

    /// Operator-only: insert or update a project milestone in PROJECT.md.
    pub(super) fn rpc_milestone_upsert(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        reject_forged_business_fields(params, "milestone upsert")?;
        self.operator_connection("milestone upsert", params, peer_pid)?;
        let project = required_str(params, "project")?;
        let id = required_str(params, "id")?.to_string();
        let title = required_str(params, "title")?.to_string();
        let status = match optional_str(params, "status") {
            None | Some("") | Some("planned") => Some(MilestoneStatus::Planned),
            Some("active") => Some(MilestoneStatus::Active),
            Some("achieved") => Some(MilestoneStatus::Achieved),
            Some("cancelled") => Some(MilestoneStatus::Cancelled),
            Some(other) => {
                return Err(Error::rejected(format!(
                    "Invalid milestone status '{other}'"
                )))
            }
        };
        let pm = self.pm()?;
        let out = upsert_milestone(
            &pm,
            project,
            UpsertMilestoneInput {
                id,
                title,
                exit: optional_str(params, "exit").map(str::to_string),
                description: optional_str(params, "description").map(str::to_string),
                owner: optional_str(params, "owner").map(str::to_string),
                start_date: optional_str(params, "start_date").map(str::to_string),
                target_date: optional_str(params, "target_date").map(str::to_string),
                status,
            },
            "operator",
        )?;
        self.wake();
        Ok(out)
    }

    /// Agent or operator: submit a structured deliverable on a task (auto-moves to `review`).
    pub(super) fn rpc_issue_deliverable_submit(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        let actor = self.resolve_business_actor(params, peer_pid)?;
        let id = required_str(params, "id")?;
        self.admit_issue(peer_pid, "issue_deliverable_submit", id)?;
        let summary = required_str(params, "summary")?;
        let artifact = optional_str(params, "artifact");
        let pm = self.pm()?;
        let out = submit_deliverable(&pm, id, summary, artifact, &actor)?;
        self.wake();
        Ok(out)
    }

    /// Operator-only: approve or request changes on a version-pinned deliverable.
    pub(super) fn rpc_issue_deliverable_decide(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_forged_business_fields(params, "deliverable decide")?;
        self.operator_connection("deliverable decide", params, peer_pid)?;
        let id = required_str(params, "id")?;
        let decision = required_str(params, "decision")?;
        let version = required_i64(params, "version")?;
        let version = u32::try_from(version)
            .map_err(|_| Error::rejected("version must be a positive integer"))?;
        let source = optional_str(params, "source").unwrap_or("operator");
        let note = optional_str(params, "note");
        let pm = self.pm()?;
        let out = decide_deliverable(&pm, id, decision, version, source, note, "operator")?;
        self.wake();
        Ok(out)
    }

    /// Read-only (agent or operator): inspect project preset, stages, and milestones.
    pub(super) fn rpc_project_schema(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        let _actor = self.resolve_business_actor(params, peer_pid)?;
        let key = required_str(params, "project")?;
        self.admit_project(peer_pid, "project_schema", key, false)?;
        let pm = self.pm()?;
        let proj = crate::issue::project::get(&pm.dir, key)?
            .ok_or_else(|| Error::rejected(format!("unknown project '{key}'")))?;
        let (cfg, _) = crate::issue::work::load_config_or_default(&pm.dir, key);
        Ok(json!({
            "project": proj.key,
            "name": proj.name,
            "goal": proj.goal,
            "preset": proj.preset,
            "client": proj.client,
            "target_date": proj.target_date,
            "financials_enabled": proj.financials_enabled.unwrap_or(false),
            "stages": cfg.stages,
            "milestones": cfg.milestones,
            "custom_fields": cadence_core::issue::preset_custom_fields(proj.preset.as_deref()),
        }))
    }

    /// Agent or operator: update curated business fields (`custom_fields`,
    /// `due_date`, `start_date`, `work_type`) on an admitted issue.
    pub(super) fn rpc_issue_set_fields(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        let actor = self.resolve_business_actor(params, peer_pid)?;
        let id = required_str(params, "id")?;
        self.admit_issue(peer_pid, "issue_set_fields", id)?;
        let due_date = optional_str(params, "due_date").map(str::to_string);
        let start_date = optional_str(params, "start_date").map(str::to_string);
        let work_type = optional_str(params, "work_type").map(str::to_string);
        let custom_updates = match params.get("custom_fields") {
            None | Some(Value::Null) => None,
            Some(Value::Object(map)) => {
                let mut updates = std::collections::BTreeMap::new();
                for (k, v) in map {
                    if !crate::issue::model::valid_custom_key(k) {
                        return Err(Error::rejected(format!("Invalid custom field key '{k}'")));
                    }
                    let Some(s) = v.as_str() else {
                        return Err(Error::rejected(format!(
                            "Custom field '{k}' value must be a string"
                        )));
                    };
                    updates.insert(k.clone(), s.to_string());
                }
                Some(updates)
            }
            Some(_) => {
                return Err(Error::rejected(
                    "custom_fields must be a JSON object of string values",
                ))
            }
        };
        if custom_updates.is_none()
            && due_date.is_none()
            && start_date.is_none()
            && work_type.is_none()
        {
            return Err(Error::rejected(
                "issue_set_fields requires at least one of custom_fields, due_date, start_date, work_type",
            ));
        }
        let pm = self.pm()?;
        let merged_custom = if let Some(updates) = custom_updates {
            let (_proj, dir) = crate::issue::write::issue_dir(&pm, id)?;
            let (front, _body) = crate::issue::write::load_front(&dir)?;
            let mut merged = front.custom_fields;
            for (k, v) in updates {
                if v.trim().is_empty() {
                    merged.remove(&k);
                } else {
                    merged.insert(k, v.trim().to_string());
                }
            }
            Some(crate::issue::model::normalize_custom_fields(&merged)?)
        } else {
            None
        };
        let patch = crate::issue::write::IssuePatch {
            custom_fields: merged_custom,
            due_date,
            start_date,
            work_type,
            ..Default::default()
        };
        let out =
            crate::issue::write::patch_issue(&pm, id, &patch, None, &actor, Some(&self.state_dir))?;
        self.wake();
        Ok(out)
    }

    /// Read-only (agent or operator): Project Financials rollup.
    pub(super) fn rpc_project_financials_summary(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        let _actor = self.resolve_business_actor(params, peer_pid)?;
        let key = required_str(params, "project")?;
        self.admit_project(peer_pid, "project_financials_summary", key, false)?;
        self.store.project_financials_summary(key)
    }

    /// Operator-only: upsert a project cost-code budget line.
    pub(super) fn rpc_project_budget_upsert(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        reject_forged_business_fields(params, "project budget")?;
        self.operator_connection("project budget", params, peer_pid)?;
        let key = required_str(params, "project")?;
        self.admit_project(peer_pid, "project_budget_upsert", key, true)?;
        let code = required_str(params, "code")?;
        let category = required_str(params, "category")?;
        let budget_minor = required_i64(params, "budget_minor")?;
        let vendor = optional_str(params, "vendor_name").unwrap_or("");
        let currency = optional_str(params, "currency").unwrap_or("HK$");
        let out =
            self.store
                .upsert_budget_line(key, code, category, budget_minor, vendor, currency)?;
        self.wake();
        Ok(out)
    }

    /// Agent or operator: propose a change-order variation (always starts `pending`).
    pub(super) fn rpc_project_variation_propose(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        let _actor = self.resolve_business_actor(params, peer_pid)?;
        let key = required_str(params, "project")?;
        self.admit_project(peer_pid, "project_variation_propose", key, true)?;
        let title = required_str(params, "title")?;
        let cost_code = required_str(params, "cost_code")?;
        let rev = optional_i64(params, "revenue_delta_minor")?.unwrap_or(0);
        let cost = optional_i64(params, "cost_delta_minor")?.unwrap_or(0);
        let task_id = optional_str(params, "task_id");
        let out = self
            .store
            .propose_variation(key, title, cost_code, rev, cost, task_id)?;
        self.wake();
        Ok(out)
    }

    /// Operator-only: approve a pending variation and update contract/budget.
    pub(super) fn rpc_project_variation_approve(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_forged_business_fields(params, "variation approve")?;
        self.operator_connection("variation approve", params, peer_pid)?;
        let key = required_str(params, "project")?;
        self.admit_project(peer_pid, "project_variation_approve", key, true)?;
        let id = required_str(params, "id")?;
        let source = optional_str(params, "source").unwrap_or("operator");
        let out = self.store.approve_variation(key, id, "operator", source)?;
        self.wake();
        Ok(out)
    }

    /// Agent or operator: draft a client or vendor quotation (never approves/awards).
    pub(super) fn rpc_project_quotation_draft(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        let _actor = self.resolve_business_actor(params, peer_pid)?;
        let key = required_str(params, "project")?;
        self.admit_project(peer_pid, "project_quotation_draft", key, true)?;
        let direction = required_str(params, "direction")?;
        let title = required_str(params, "title")?;
        let vendor = optional_str(params, "vendor_name").unwrap_or("");
        let trade = optional_str(params, "trade").unwrap_or("");
        let cost_code = optional_str(params, "cost_code").unwrap_or("");
        let template = optional_str(params, "template_name").unwrap_or("");
        let amount = required_i64(params, "amount_minor")?;
        let note = optional_str(params, "note").unwrap_or("");
        let task_id = optional_str(params, "task_id");
        let out = self.store.create_quotation(
            key, direction, title, vendor, trade, cost_code, template, amount, note, task_id,
        )?;
        self.wake();
        Ok(out)
    }

    /// Operator-only: award a vendor quote and commit its amount to budget + vendor.
    pub(super) fn rpc_project_vendor_quote_award(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_forged_business_fields(params, "vendor quote award")?;
        self.operator_connection("vendor quote award", params, peer_pid)?;
        let key = required_str(params, "project")?;
        self.admit_project(peer_pid, "project_vendor_quote_award", key, true)?;
        let id = required_str(params, "id")?;
        let out = self.store.award_vendor_quote(key, id, "operator")?;
        self.wake();
        Ok(out)
    }

    /// Operator-only: advance a client quotation (`draft` -> `sent` -> `accepted`).
    pub(super) fn rpc_project_client_quote_advance(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_forged_business_fields(params, "client quote advance")?;
        self.operator_connection("client quote advance", params, peer_pid)?;
        let key = required_str(params, "project")?;
        self.admit_project(peer_pid, "project_client_quote_advance", key, true)?;
        let id = required_str(params, "id")?;
        let out = self.store.advance_client_quote(key, id, "operator")?;
        self.wake();
        Ok(out)
    }

    /// Agent or operator: record a client milestone invoice item or 3-way matched vendor bill.
    pub(super) fn rpc_project_bill_submit(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        let _actor = self.resolve_business_actor(params, peer_pid)?;
        let key = required_str(params, "project")?;
        self.admit_project(peer_pid, "project_bill_submit", key, true)?;
        let direction = optional_str(params, "direction").unwrap_or("vendor_bill");
        let title = required_str(params, "title")?;
        let vendor = optional_str(params, "vendor_name").unwrap_or("");
        let cost_code = optional_str(params, "cost_code").unwrap_or("");
        let milestone_id = optional_str(params, "milestone_id");
        let amount = required_i64(params, "amount_minor")?;
        let due_date = optional_str(params, "due_date").unwrap_or("");
        let po_match = params
            .get("po_match")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let verified_match = params
            .get("verified_match")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let flag_note = optional_str(params, "flag_note").unwrap_or("");
        let task_id = optional_str(params, "task_id");
        let out = self.store.create_invoice_or_bill(
            key,
            direction,
            title,
            vendor,
            cost_code,
            milestone_id,
            amount,
            due_date,
            po_match,
            verified_match,
            flag_note,
            task_id,
        )?;
        self.wake();
        Ok(out)
    }

    /// Operator-only: stage a draft client invoice in Accounting Sales.
    pub(super) fn rpc_project_client_invoice_draft(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_forged_business_fields(params, "client invoice draft")?;
        self.operator_connection("client invoice draft", params, peer_pid)?;
        let key = required_str(params, "project")?;
        self.admit_project(peer_pid, "project_client_invoice_draft", key, true)?;
        let id = required_str(params, "id")?;
        let out = self.store.draft_client_invoice(key, id, "operator")?;
        self.wake();
        Ok(out)
    }

    /// Operator-only: approve a matched vendor bill and update actual spend.
    pub(super) fn rpc_project_vendor_bill_approve(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_forged_business_fields(params, "vendor bill approve")?;
        self.operator_connection("vendor bill approve", params, peer_pid)?;
        let key = required_str(params, "project")?;
        self.admit_project(peer_pid, "project_vendor_bill_approve", key, true)?;
        let id = required_str(params, "id")?;
        let out = self.store.approve_vendor_bill(key, id, "operator")?;
        self.wake();
        Ok(out)
    }

    /// Operator-only: assign a vendor contact to a project roster.
    pub(super) fn rpc_project_vendor_assign(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        reject_forged_business_fields(params, "vendor assign")?;
        self.operator_connection("vendor assign", params, peer_pid)?;
        let key = required_str(params, "project")?;
        self.admit_project(peer_pid, "project_vendor_assign", key, true)?;
        let name = required_str(params, "name")?;
        let trade = optional_str(params, "trade").unwrap_or("");
        let contact = optional_str(params, "contact_name").unwrap_or("");
        let terms = optional_str(params, "payment_terms").unwrap_or("Net 30");
        let contact_ref = optional_str(params, "accounting_contact_ref").unwrap_or("");
        let out = self
            .store
            .assign_vendor(key, name, trade, contact, terms, contact_ref)?;
        self.wake();
        Ok(out)
    }

    /// Operator-only: create a scoped external sign-off or vendor upload link.
    pub(super) fn rpc_project_share_link_create(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_forged_business_fields(params, "share link create")?;
        self.operator_connection("share link create", params, peer_pid)?;
        let key = required_str(params, "project")?;
        self.admit_project(peer_pid, "project_share_link_create", key, true)?;
        let task_id = required_str(params, "task_id")?;
        let kind = required_str(params, "kind")?;
        let version = optional_i64(params, "version")?.unwrap_or(1);
        let out = self
            .store
            .create_share_link(key, task_id, kind, version, "operator")?;
        self.wake();
        Ok(out)
    }

    /// Operator-only: revoke an active external share link.
    pub(super) fn rpc_project_share_link_revoke(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_forged_business_fields(params, "share link revoke")?;
        self.operator_connection("share link revoke", params, peer_pid)?;
        let key = required_str(params, "project")?;
        let id = required_str(params, "id")?;
        let out = self.store.revoke_share_link(key, id)?;
        self.wake();
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operator_only_business_rpcs_reject_forged_identity_and_operator_fields() {
        for bad in [
            json!({ "actor": "operator" }),
            json!({ "approved_by": "operator" }),
            json!({ "decided_by": "operator" }),
            json!({ "as_operator": true }),
            json!({ "operator": true }),
        ] {
            assert!(
                reject_forged_business_fields(&bad, "test").is_err(),
                "forged payload {bad} must be rejected by daemon identity/operator guards"
            );
        }
        for method in [
            "project_patch",
            "milestone_upsert",
            "issue_deliverable_decide",
            "project_budget_upsert",
            "project_variation_approve",
            "project_vendor_quote_award",
            "project_client_quote_advance",
            "project_client_invoice_draft",
            "project_vendor_bill_approve",
            "project_vendor_assign",
            "project_share_link_create",
            "project_share_link_revoke",
        ] {
            assert!(
                matches!(
                    caller_rule::rule_of(method),
                    Some(caller_rule::Rule::Handler(_))
                ),
                "RPC '{method}' must enforce operator_connection via Rule::Handler in caller_rule"
            );
        }
        // Agent MCP must never advertise operator-only approval/award/budget tools.
        for forbidden in [
            "issue_deliverable_decide",
            "project_variation_approve",
            "project_vendor_quote_award",
            "project_vendor_bill_approve",
            "project_budget_upsert",
            "project_share_link_create",
        ] {
            assert!(
                !cadence_agent::mcp_tool_names::STATIC_TOOL_NAMES.contains(&forbidden),
                "operator-only tool '{forbidden}' must not be in agent STATIC_TOOL_NAMES"
            );
        }
    }

    #[test]
    fn preset_custom_fields_and_issue_set_fields_are_wired() {
        assert!(cadence_core::issue::preset_custom_fields(Some("software")).is_empty());
        assert!(cadence_core::issue::preset_custom_fields(None).is_empty());
        let construction = cadence_core::issue::preset_custom_fields(Some("construction"));
        let keys: Vec<&str> = construction.iter().map(|f| f.key).collect();
        assert_eq!(keys, vec!["zone", "trade", "cost_code"]);
        let marketing = cadence_core::issue::preset_custom_fields(Some("marketing"));
        assert_eq!(
            marketing.iter().map(|f| f.key).collect::<Vec<_>>(),
            vec!["channel", "campaign"]
        );
        assert!(matches!(
            caller_rule::rule_of("issue_set_fields"),
            Some(caller_rule::Rule::Handler(_))
        ));
        assert!(cadence_agent::mcp_tool_names::STATIC_TOOL_NAMES.contains(&"issue_set_fields"));
        assert!(cadence_agent::mcp_tool_names::STATIC_TOOL_NAMES.contains(&"project_schema"));
    }
}
