//! CAD-1827: the host half of the CRM `crm-campaign-work/v1` contract.
//!
//! Pure types, constants, value grammar, and write application live in
//! [`crate::store::campaign_work_contract`] and are re-exported here;
//! readiness evaluation and caller-facing read projection live in `read`.

#[cfg(test)]
use serde_json::{json, Value};

mod read;

pub(super) use crate::store::campaign_work_contract::UNRECORDED;
pub use crate::store::campaign_work_contract::{
    apply, check_assignee, check_blocked_reason, check_campaign_id, check_due_at,
    check_work_status, instant, is_instant, ContentFacts, WorkAttribution, WorkPatch, WorkRecord,
    WorkStatus, ASSIGNEE_MAX, BLOCKED_REASON_MAX, CAMPAIGN_ID_MAX, CONTRACT, CONTRACT_MAJOR,
    CONTRACT_NAME,
};
pub use read::{
    facts_json, identity, link, next_decision, read, Access, ReadInput, ReadinessFacts,
};

#[cfg(test)]
mod tests;
