//! The actor owns the before-image until the endpoint really completes its turn.

use std::path::Path;

use cadence_agent::turn_snapshot::{self, CapturedSnapshot};
use serde_json::json;

use crate::adapter::TurnResult;
use crate::error::{Error, Result};
use crate::store::{Agent, Message, PtyReportState, Store};

#[derive(Default)]
pub(in crate::daemon) struct TurnSnapshots {
    pending: Option<SubmittedSnapshot>,
}

struct SubmittedSnapshot {
    // Keep the checkout's exclusive capture lock until the turn settles,
    // just as a synchronous turn does. Undo cannot mutate it in between.
    before: CapturedSnapshot,
    alias: String,
    message_id: String,
    turn_id: String,
}

impl TurnSnapshots {
    pub(in crate::daemon) fn begin(
        &self,
        state_dir: &Path,
        agent: &Agent,
        message: &Message,
    ) -> Result<Option<CapturedSnapshot>> {
        if agent.role != "worker"
            || message.is_nudge()
            || (agent.endpoint_kind == "pty" && message.is_routed())
            || self.pending.is_some()
        {
            return Ok(None);
        }
        let Some(workdir) = agent
            .params
            .as_ref()
            .and_then(|params| params.get("workdir"))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .or_else(|| (!agent.cwd.trim().is_empty()).then_some(agent.cwd.as_str()))
        else {
            return Ok(None);
        };
        match turn_snapshot::capture_before(
            state_dir,
            Path::new(workdir),
            &message.alias,
            &message.id,
        ) {
            Ok(before) => Ok(Some(before)),
            Err(error @ Error::GateRefused(_)) => Err(error),
            Err(_) => Ok(None),
        }
    }

    pub(in crate::daemon) fn after_adapter(
        &mut self,
        store: &Store,
        agent: &Agent,
        message: &Message,
        outcome: &Result<TurnResult>,
        before: Option<CapturedSnapshot>,
    ) {
        let Some(before) = before else { return };
        if agent.endpoint_kind != "pty" {
            publish(store, before, &message.alias, &message.id);
        } else if let Some(result) = outcome.as_ref().ok().filter(|r| r.status == "submitted") {
            self.pending = Some(SubmittedSnapshot {
                before,
                alias: message.alias.clone(),
                message_id: message.id.clone(),
                turn_id: result.turn_id.clone(),
            });
        }
    }

    pub(in crate::daemon) fn observe(&mut self, store: &Store) {
        let Some(pending) = self.pending.as_ref() else {
            return;
        };
        let reported = match store.pty_report_state(&pending.message_id, &pending.turn_id) {
            Ok(PtyReportState::Awaiting) => return,
            Ok(PtyReportState::Accepted) => true,
            Ok(PtyReportState::Inactive) => false,
            Err(error) => {
                tracing::warn!(%error, message = %pending.message_id, "could not verify PTY snapshot settlement");
                false
            }
        };
        if let Some(pending) = self.pending.take().filter(|_| reported) {
            publish(store, pending.before, &pending.alias, &pending.message_id);
        }
    }
}

fn publish(store: &Store, before: CapturedSnapshot, alias: &str, message: &str) {
    if let Ok(record) = turn_snapshot::capture_after(before, alias, message) {
        let _ = store.event_public(
            alias,
            "cadence/turn_snapshot",
            json!({
                "message": message,
                "before_sha": record.before_sha,
                "after_sha": record.after_sha,
                "files_changed": record.files_changed,
            }),
        );
    }
}
