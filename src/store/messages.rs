//! Durable message queue: enqueue, supersede and per-alias reads.

mod claim;
mod enqueue;
mod query;
#[cfg(test)]
mod tests;
mod types;

#[cfg(any(test, all(debug_assertions, feature = "test-seam")))]
#[cfg_attr(not(test), doc(hidden))]
pub use types::take_decoded_messages;
#[cfg(test)]
pub(super) use types::MessageIndexPage;
pub(super) use types::{
    project_filter_json, row_message, FENCING_UNKNOWN_SQL, INDEX_PROJECT_FILTER,
};
pub use types::{
    report_timeout_secs, ActorTake, IssueSelection, Message, MessageIndex, MessageIndexQuery,
    NativeTurnClaim, Priority, PtyReportState, Steer, DEFAULT_REPORT_TIMEOUT_SECS, ENQUEUE_BYTES,
    NUDGE_SOURCE, PTY_REPORT_VIA,
};
