//! Connection policy, staged routine proposal, and credential resolution store methods.

use rusqlite::params;
use serde_json::{json, Value};
use uuid::Uuid;

use super::{
    get_routine_in, row_connection_policy, row_routine_run, ConnectionPolicy,
    ConnectionPolicyInput, CredentialRequestResolution, Routine, RoutineRun, StagedRoutineProposal,
};
use crate::error::{Error, Result};
use crate::store::{now, Store, StoreConn};

impl Store {
    pub fn connection_policy_get(
        &self,
        connection_id: &str,
        fallback_provider: &str,
    ) -> Result<ConnectionPolicy> {
        self.connection_policy_resolve(connection_id, fallback_provider, "")
    }

    pub fn connection_policy_resolve(
        &self,
        connection_id: &str,
        fallback_provider: &str,
        account: &str,
    ) -> Result<ConnectionPolicy> {
        let conn = self.conn();
        if let Some(found) = conn.query_opt(
            "SELECT * FROM connection_policies WHERE connection_id = ?1",
            params![connection_id],
            row_connection_policy,
        )? {
            return Ok(found);
        }
        if !fallback_provider.is_empty() && !account.is_empty() {
            let acct_key = format!("acct:{fallback_provider}:{account}");
            if let Some(mut inherited) = conn.query_opt(
                "SELECT * FROM connection_policies WHERE connection_id = ?1",
                params![acct_key],
                row_connection_policy,
            )? {
                inherited.connection_id = connection_id.to_string();
                return Ok(inherited);
            }
        }
        Ok(ConnectionPolicy::default_for(
            connection_id,
            fallback_provider,
        ))
    }

    pub fn connection_policies_all(&self) -> Result<Vec<ConnectionPolicy>> {
        let conn = self.conn();
        Ok(conn.query_vec(
            "SELECT * FROM connection_policies ORDER BY connection_id ASC",
            [],
            row_connection_policy,
        )?)
    }

    pub fn connection_policy_set(&self, input: ConnectionPolicyInput) -> Result<ConnectionPolicy> {
        if !matches!(input.visibility.as_str(), "personal" | "shared") {
            return Err(Error::rejected(
                "connection policy 'visibility' must be 'personal' or 'shared'",
            ));
        }
        if !matches!(input.write_mode.as_str(), "ask_approval" | "read_only") {
            return Err(Error::rejected(
                "connection policy 'write_mode' must be 'ask_approval' or 'read_only'",
            ));
        }
        for alias in &input.allowed_agents {
            crate::proto::identifier(alias, "Allowed agent alias")?;
        }

        self.write_tx(move |tx| {
            let existing = tx.query_opt(
                "SELECT * FROM connection_policies WHERE connection_id = ?1",
                params![input.connection_id],
                row_connection_policy,
            )?;
            if let Some(expected_rev) = input.expected_policy_revision {
                let current_rev = existing.as_ref().map_or(0, |p| p.policy_revision);
                if expected_rev != current_rev {
                    return Err(Error::invalid(
                        "stale_revision",
                        "connection policy revision changed before save",
                    ));
                }
            }
            let provider = if !input.provider.is_empty() {
                input.provider.clone()
            } else {
                existing
                    .as_ref()
                    .map(|e| e.provider.clone())
                    .unwrap_or_default()
            };
            let is_default = input.visibility == "personal" && input.is_default;
            let allow_external =
                if input.visibility == "shared" { input.allow_external_triggers } else { false };
            if is_default && !provider.is_empty() {
                tx.execute(
                    "UPDATE connection_policies SET is_default = 0 WHERE provider = ?1 AND visibility = 'personal' AND connection_id != ?2",
                    params![provider, input.connection_id],
                )?;
            }
            let next_rev = existing.as_ref().map_or(1, |e| e.policy_revision + 1);
            let agents_json = serde_json::to_string(&input.allowed_agents)?;
            let ts = now();
            tx.execute(
                "INSERT INTO connection_policies (
                    connection_id, provider, visibility, owner_user_id, is_default,
                    write_mode, allow_external_triggers, allowed_agents_json,
                    policy_revision, updated
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                ON CONFLICT(connection_id) DO UPDATE SET
                    provider = excluded.provider,
                    visibility = excluded.visibility,
                    owner_user_id = excluded.owner_user_id,
                    is_default = excluded.is_default,
                    write_mode = excluded.write_mode,
                    allow_external_triggers = excluded.allow_external_triggers,
                    allowed_agents_json = excluded.allowed_agents_json,
                    policy_revision = excluded.policy_revision,
                    updated = excluded.updated",
                params![
                    input.connection_id,
                    provider,
                    input.visibility,
                    input.owner_user_id,
                    i64::from(is_default),
                    input.write_mode,
                    i64::from(allow_external),
                    agents_json,
                    next_rev,
                    ts,
                ],
            )?;
            tx.query_opt(
                "SELECT * FROM connection_policies WHERE connection_id = ?1",
                params![input.connection_id],
                row_connection_policy,
            )?
            .ok_or_else(|| Error::internal("missing saved connection policy"))
        })
    }

    pub fn staged_proposal_create(
        &self,
        kind: &str,
        proposed_by: &str,
        title: &str,
        payload: &Value,
    ) -> Result<StagedRoutineProposal> {
        if !matches!(kind, "wiki_propose" | "routine_propose") {
            return Err(Error::rejected(
                "proposal kind must be 'wiki_propose' or 'routine_propose'",
            ));
        }
        let title = title.trim().to_string();
        if title.is_empty() || title.len() > 200 {
            return Err(Error::rejected("proposal title must be 1..=200 characters"));
        }
        let id = format!("rprop_{}", Uuid::new_v4().simple());
        let kind = kind.to_string();
        let proposed_by = proposed_by.to_string();
        let payload_json = serde_json::to_string(payload)?;
        let payload_clone = payload.clone();
        self.write_tx(move |tx| {
            let ts = now();
            tx.execute(
                "INSERT INTO staged_routine_proposals (
                    id, kind, proposed_by, state, title, payload_json, created, updated
                ) VALUES (?1, ?2, ?3, 'pending', ?4, ?5, ?6, ?6)",
                params![id, kind, proposed_by, title, payload_json, ts],
            )?;
            Ok(StagedRoutineProposal {
                id,
                kind,
                proposed_by,
                state: "pending".to_string(),
                title,
                payload: payload_clone,
                created: ts,
                updated: ts,
            })
        })
    }

    pub fn staged_proposals_pending(&self) -> Result<Vec<StagedRoutineProposal>> {
        let conn = self.conn();
        Ok(conn.query_vec(
            "SELECT * FROM staged_routine_proposals WHERE state = 'pending' ORDER BY created DESC, id DESC",
            [],
            |row| {
                let raw: String = row.get("payload_json")?;
                Ok(StagedRoutineProposal {
                    id: row.get("id")?,
                    kind: row.get("kind")?,
                    proposed_by: row.get("proposed_by")?,
                    state: row.get("state")?,
                    title: row.get("title")?,
                    payload: serde_json::from_str(&raw).unwrap_or_else(|_| json!({})),
                    created: row.get("created")?,
                    updated: row.get("updated")?,
                })
            },
        )?)
    }

    pub fn staged_proposal_get(&self, proposal_id: &str) -> Result<StagedRoutineProposal> {
        let conn = self.conn();
        conn.query_opt(
            "SELECT * FROM staged_routine_proposals WHERE id = ?1",
            params![proposal_id],
            |row| {
                let raw: String = row.get("payload_json")?;
                Ok(StagedRoutineProposal {
                    id: row.get("id")?,
                    kind: row.get("kind")?,
                    proposed_by: row.get("proposed_by")?,
                    state: row.get("state")?,
                    title: row.get("title")?,
                    payload: serde_json::from_str(&raw).unwrap_or_else(|_| json!({})),
                    created: row.get("created")?,
                    updated: row.get("updated")?,
                })
            },
        )?
        .ok_or_else(|| Error::rejected(format!("staged proposal '{proposal_id}' not found")))
    }

    pub fn staged_proposal_decide(
        &self,
        proposal_id: &str,
        decision: &str,
    ) -> Result<StagedRoutineProposal> {
        let next_state = match decision {
            "approve" | "approved" => "approved",
            "dismiss" | "dismissed" | "reject" | "rejected" => "dismissed",
            _ => {
                return Err(Error::rejected(
                    "proposal decision must be 'approve' or 'dismiss'",
                ))
            }
        };
        let id = proposal_id.to_string();
        let next_state = next_state.to_string();
        self.write_tx(move |tx| {
            let existing = tx
                .query_opt(
                    "SELECT * FROM staged_routine_proposals WHERE id = ?1",
                    params![id],
                    |row| {
                        let raw: String = row.get("payload_json")?;
                        Ok(StagedRoutineProposal {
                            id: row.get("id")?,
                            kind: row.get("kind")?,
                            proposed_by: row.get("proposed_by")?,
                            state: row.get("state")?,
                            title: row.get("title")?,
                            payload: serde_json::from_str(&raw).unwrap_or_else(|_| json!({})),
                            created: row.get("created")?,
                            updated: row.get("updated")?,
                        })
                    },
                )?
                .ok_or_else(|| Error::rejected(format!("staged proposal '{id}' not found")))?;
            if existing.state != "pending" {
                return Err(Error::rejected(format!(
                    "staged proposal '{id}' is already '{}'",
                    existing.state
                )));
            }
            let ts = now();
            tx.execute(
                "UPDATE staged_routine_proposals SET state = ?2, updated = ?3 WHERE id = ?1",
                params![id, next_state, ts],
            )?;
            Ok(StagedRoutineProposal {
                state: next_state,
                updated: ts,
                ..existing
            })
        })
    }

    pub fn routine_mark_repoint_required(&self, id: &str) -> Result<()> {
        let id = id.to_string();
        self.write_tx(move |tx| {
            tx.execute(
                "UPDATE routines SET status = 'repoint_required', pause_reason = 'destination_thread_missing', updated = ?2 WHERE id = ?1 AND status = 'on'",
                params![id, now()],
            )?;
            Ok(())
        })
    }

    pub fn routine_mark_approval_drift(&self, id: &str) -> Result<()> {
        let id = id.to_string();
        self.write_tx(move |tx| {
            tx.execute(
                "UPDATE routines SET status = 'waiting_approval', pause_reason = 'approval_drift', updated = ?2 WHERE id = ?1 AND status = 'on'",
                params![id, now()],
            )?;
            Ok(())
        })
    }

    pub fn routine_run_get(&self, run_id: &str) -> Result<RoutineRun> {
        let conn = self.conn();
        conn.query_opt(
            "SELECT * FROM routine_runs WHERE id = ?1",
            params![run_id],
            row_routine_run,
        )?
        .ok_or_else(|| Error::rejected(format!("routine run '{run_id}' not found")))
    }

    pub fn routine_runs_waiting_approval(&self) -> Result<Vec<(Routine, RoutineRun)>> {
        let conn = self.conn();
        let runs = conn.query_vec(
            "SELECT * FROM routine_runs WHERE state = 'waiting_approval' ORDER BY started_at DESC, id DESC",
            [],
            row_routine_run,
        )?;
        let mut out = Vec::with_capacity(runs.len());
        for run in runs {
            if let Ok(routine) = get_routine_in(&*conn, &run.routine_id) {
                out.push((routine, run));
            }
        }
        Ok(out)
    }

    pub fn routine_run_decide(
        &self,
        run_id: &str,
        decision: &str,
        follow_up_message_id: Option<&str>,
    ) -> Result<RoutineRun> {
        let approve = match decision {
            "approve" | "approved" => true,
            "dismiss" | "dismissed" | "reject" | "rejected" => false,
            _ => {
                return Err(Error::rejected(
                    "routine run decision must be 'approve' or 'dismiss'",
                ))
            }
        };
        let run_id = run_id.to_string();
        let follow_up_msg = follow_up_message_id.map(str::to_string);
        self.write_tx(move |tx| {
            let mut run = tx
                .query_opt(
                    "SELECT * FROM routine_runs WHERE id = ?1",
                    params![run_id],
                    row_routine_run,
                )?
                .ok_or_else(|| Error::rejected(format!("routine run '{run_id}' not found")))?;
            if run.state != "waiting_approval" {
                return Err(Error::rejected(format!(
                    "routine run '{run_id}' is '{}' and is not waiting for approval",
                    run.state
                )));
            }
            for step in &mut run.checklist_state {
                if step.state == "waiting_approval" || step.requires_approval {
                    step.state = if approve {
                        "approved".to_string()
                    } else {
                        "dismissed".to_string()
                    };
                }
            }
            let final_state = if approve { "completed" } else { "dismissed" };
            let checklist_json = serde_json::to_string(&run.checklist_state)?;
            let message_id = follow_up_msg.or(run.message_id);
            let ts = now();
            tx.execute(
                "UPDATE routine_runs SET state = ?2, checklist_state_json = ?3, message_id = ?4, finished_at = ?5 WHERE id = ?1",
                params![run_id, final_state, checklist_json, message_id, ts],
            )?;
            tx.execute(
                "UPDATE routines SET last_run_state = ?2, updated = ?3 WHERE id = ?1",
                params![run.routine_id, final_state, ts],
            )?;
            tx.query_opt(
                "SELECT * FROM routine_runs WHERE id = ?1",
                params![run_id],
                row_routine_run,
            )?
            .ok_or_else(|| Error::internal("missing updated routine run"))
        })
    }

    pub fn credential_request_resolution(
        &self,
        request_id: &str,
    ) -> Result<Option<CredentialRequestResolution>> {
        let conn = self.conn();
        Ok(conn.query_opt(
            "SELECT * FROM credential_request_resolutions WHERE request_id = ?1",
            params![request_id],
            |row| {
                Ok(CredentialRequestResolution {
                    request_id: row.get("request_id")?,
                    connection_id: row.get("connection_id")?,
                    message_id: row.get("message_id")?,
                    conversation_id: row.get("conversation_id")?,
                    resumed_at: row.get("resumed_at")?,
                })
            },
        )?)
    }

    pub fn record_credential_request_resolution(
        &self,
        request_id: &str,
        connection_id: &str,
        message_id: &str,
        conversation_id: Option<&str>,
    ) -> Result<CredentialRequestResolution> {
        let req_id = request_id.to_string();
        let conn_id = connection_id.to_string();
        let msg_id = message_id.to_string();
        let conv_id = conversation_id.map(str::to_string);
        self.write_tx(move |tx| {
            let existing: i64 = tx.query_row(
                "SELECT COUNT(*) FROM credential_request_resolutions WHERE request_id = ?1",
                params![req_id],
                |r| r.get(0),
            )?;
            if existing > 0 {
                return Err(Error::rejected(
                    "credential_request_already_resumed: paused reply was already continued",
                ));
            }
            let ts = now();
            tx.execute(
                "INSERT INTO credential_request_resolutions (
                    request_id, connection_id, message_id, conversation_id, resumed_at
                ) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![req_id, conn_id, msg_id, conv_id, ts],
            )?;
            Ok(CredentialRequestResolution {
                request_id: req_id,
                connection_id: conn_id,
                message_id: msg_id,
                conversation_id: conv_id,
                resumed_at: ts,
            })
        })
    }
}
