//! The write side — the only writer for issue folders. Every op takes
//! the PM lock, mutates files (`issue.md` via temp+rename; comments and
//! artifacts create-only), then makes one git commit. The HTTP API in
//! `ui.rs` calls these same functions with the derived board caller —
//! `actor = "operator (ui)"`, or a pane's alias (CAD-254).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::issue::model::{self, Front, Ref};
use crate::issue::{board, parse, project, time, Pm, PmLock};

mod deliverable;
mod done;
mod edit;
mod new;
mod plan;
mod projects;
mod rev;
mod stage;
mod ticket;

pub use deliverable::{decide_deliverable, submit_deliverable};

/// Append non-empty checklist items as a `## Acceptance` `- [ ]` block.
pub fn append_acceptance_checklist(body: Option<&str>, items: &[String]) -> Option<String> {
    let base = body.map(str::trim).filter(|b| !b.is_empty());
    let clean: Vec<&str> = items
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if clean.is_empty() {
        return base.map(str::to_string);
    }
    let mut block = String::from("## Acceptance\n");
    for item in clean {
        block.push_str(&format!("- [ ] {item}\n"));
    }
    Some(match base {
        Some(existing) => format!("{existing}\n\n{block}"),
        None => block,
    })
}

use done::check_done_evidence;
#[cfg(test)]
pub(crate) use done::mark_done_on_merge_waiting_with;
#[allow(unused_imports)] // CAD-1680: the original crate-visible path stays.
pub(crate) use done::Staged;
pub(crate) use done::{
    apply_pairs, commit_staged, commit_staged_scoped, lock_for_done_write,
    mark_done_on_merge_locked_if, stage, RealWait, WaitClock,
};
pub use done::{
    mark_done_on_merge, mark_done_on_merge_locked, mark_done_on_merge_waiting, DoneWriteFailure,
};
#[cfg(all(
    feature = "test-seam",
    any(test, all(debug_assertions, feature = "test-seam"))
))]
#[cfg_attr(not(test), doc(hidden))]
pub use edit::keyed_commit_seam::{arm_keyed_commit_after_success, KeyedCommitSeam};
pub use edit::{
    add_comment, add_comment_keyed, add_ref, add_report, attach, attach_bytes, close_ref, link,
    patch_issue, set_fields, set_fields_if_rev, tag_edit, IssuePatch,
};
pub(crate) use edit::{
    apply_link, check_set_gates, comment_author, commit_front_with_comment, new_ref, sets_done,
};
pub(crate) use new::next_id;
pub use new::{master_issue_new_limits, new_issue};
pub(crate) use plan::check_structure;
pub use plan::granted_semantics;
#[doc(hidden)]
pub use plan::{create_granted_plan, GrantedPreview};
pub use plan::{create_plan, decide_plan};
use projects::check_component;
pub use projects::load_front;
#[cfg(all(debug_assertions, feature = "test-seam"))]
#[doc(hidden)]
pub use projects::save_front;
#[cfg(not(all(debug_assertions, feature = "test-seam")))]
pub(crate) use projects::save_front;
pub use projects::{
    archive_project, patch_project, private_available, project_add, project_blockers,
    project_lifecycle_checked, read_project_policy, require_project_active, restore_project,
    set_acceptance, set_project_policy, set_project_remote, ProjectPatch, PRIVATE_UNAVAILABLE,
};
pub(crate) use projects::{check_tags, split_tags};
#[doc(hidden)]
pub use projects::{checked_project_dirs, issue_dir};
#[allow(unused_imports)] // CAD-1680: the original crate-visible path stays.
pub(crate) use rev::blocked_warnings;
use rev::check_rev;
pub use rev::commit_scoped;
pub use rev::issue_rev;
pub(crate) use rev::{
    actor_who, atomic_write, attach_foreign, attach_post_warnings, blocked_warnings_best_effort,
    commit, commit_who, commit_who_scoped, create_exclusive, file_preimage, post_commit_warning,
    restore_preimage, write_new,
};
pub use ticket::confirm_committed_selected_issue;
pub use ticket::materialize_app_run_ticket;
// The bind acceptance test is the only caller, and it compiles only with
// the test seam. A plain library build must not carry the re-export.
#[cfg(test)]
use new::lock_for_new_issue_rounds;

#[cfg(test)]
use rev::{write_new_seq, TEMP_ATTEMPTS};
pub use stage::move_stage;
use stage::{check_milestone, check_type_change};

#[cfg(test)]
mod tests;
