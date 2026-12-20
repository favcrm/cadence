//! Re-export shim for readiness evaluation and caller-facing read projection.
//!
//! The implementation lives in [`crate::store::campaign_work_contract::read`].

pub use crate::store::campaign_work_contract::read::{
    facts_json, identity, link, next_decision, read, Access, ReadInput, ReadinessFacts,
};
