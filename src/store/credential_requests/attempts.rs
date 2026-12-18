use super::super::{Store, StoreConn};
use super::{
    current_revision_matches, identifier_shape, load_request, now_i64, AttemptOutcome,
    ClaimedCredentialAttempt, CredentialRequest, ManagementAttempt, NONCE_TTL_MS, STATE_CANCELLED,
    STATE_DONE, STATE_EXPIRED, STATE_PENDING, STATE_SUBMITTING, STATE_UNKNOWN, STATUS_CANCELLED,
    STATUS_EXPIRED, STATUS_REFUSED, STATUS_SAVED, STATUS_SUBMITTING, STATUS_UNKNOWN,
    STATUS_VERIFIED,
};
use crate::error::{Error, Result};
use rusqlite::params;

impl Store {
    /// Claim one nonce and open its attempt in the same transaction —
    /// before the daemon forwards anything. Every failure is a fixed code;
    /// a lost claim can never be retried into a second mutation.
    #[doc(hidden)]
    pub fn claim_credential_attempt(
        &self,
        request_id: &str,
        nonce: &str,
        session_binding: &str,
        custody_epoch: i64,
        context_digest: &str,
        now_ms: i64,
    ) -> Result<ClaimedCredentialAttempt> {
        let now_ms = now_i64(now_ms)?;
        if nonce.is_empty() || nonce.len() > 128 {
            return Err(Error::invalid(
                "nonce_expired",
                "the form expired; reload it to continue",
            ));
        }
        if session_binding.is_empty() || session_binding.len() > 128 {
            return Err(Error::invalid(
                "entry_session_required",
                "entry session is unavailable",
            ));
        }
        let digest = crate::operator_auth::digest(nonce);
        let request_id = request_id.to_owned();
        let session_binding = session_binding.to_owned();
        let context_digest = context_digest.to_owned();
        self.write_tx(move |tx| {
            let request = load_request(tx, &request_id)?.ok_or_else(|| {
                Error::invalid("request_changed", "credential request is unavailable")
            })?;
            if request.effective_state(now_ms) == STATE_EXPIRED {
                tx.execute(
                    "UPDATE credential_requests SET state='expired', status=?1, updated_at_ms=?2 \
                     WHERE request_id=?3 AND state='pending'",
                    params![STATUS_EXPIRED, now_ms, request.request_id],
                )?;
                return Err(Error::invalid(
                    "nonce_expired",
                    "the form expired; start a new request",
                ));
            }
            if request.state != STATE_PENDING {
                return if request.state == STATE_SUBMITTING || request.state == STATE_DONE {
                    Err(Error::invalid(
                        "already_submitted",
                        "this form was already submitted",
                    ))
                } else {
                    Err(Error::invalid(
                        "request_changed",
                        "credential request is no longer open",
                    ))
                };
            }
            let nonce_row = tx
                .query_opt(
                    "SELECT request_id, session_binding, request_revision, provider, verb, \
                            connection_id, target_id, expected_credential_revision, \
                            expected_authorization_revision, custody_epoch, context_digest, \
                            expires_at_ms, claimed_at_ms, attempt_id \
                     FROM credential_request_nonces WHERE nonce_digest=?",
                    [&digest],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, i64>(2)?,
                            row.get::<_, String>(3)?,
                            row.get::<_, String>(4)?,
                            row.get::<_, Option<String>>(5)?,
                            row.get::<_, String>(6)?,
                            row.get::<_, Option<i64>>(7)?,
                            row.get::<_, Option<i64>>(8)?,
                            row.get::<_, i64>(9)?,
                            row.get::<_, String>(10)?,
                            row.get::<_, i64>(11)?,
                            row.get::<_, Option<i64>>(12)?,
                            row.get::<_, String>(13)?,
                        ))
                    },
                )
                .map_err(Error::from)?;
            let Some((
                nonce_request,
                nonce_session,
                nonce_revision,
                nonce_provider,
                nonce_verb,
                nonce_connection,
                nonce_target,
                nonce_credential,
                nonce_authorization,
                nonce_epoch,
                nonce_context,
                nonce_expires,
                claimed,
                attempt_id,
            )) = nonce_row
            else {
                return Err(Error::invalid(
                    "nonce_expired",
                    "the form expired; reload it to continue",
                ));
            };
            if nonce_request != request.request_id || nonce_session != session_binding {
                return Err(Error::invalid(
                    "request_changed",
                    "the form does not belong to this request",
                ));
            }
            if claimed.is_some() {
                return Err(Error::invalid(
                    "already_submitted",
                    "this form was already submitted",
                ));
            }
            if now_ms >= nonce_expires {
                return Err(Error::invalid(
                    "nonce_expired",
                    "the form expired; reload it to continue",
                ));
            }
            if nonce_revision != request.request_revision
                || nonce_provider != request.provider
                || nonce_verb != request.verb
                || nonce_connection != request.connection_id
                || nonce_target != request.target_id
                || nonce_credential != request.expected_credential_revision
                || nonce_authorization != request.expected_authorization_revision
                || nonce_epoch != request.custody_epoch
                || nonce_context != request.context_digest
                || request.custody_epoch != custody_epoch
                || request.context_digest != context_digest
            {
                return Err(Error::invalid(
                    "request_changed",
                    "the form does not match this request",
                ));
            }
            if !current_revision_matches(&request, tx)? {
                return Err(Error::invalid(
                    "request_changed",
                    "the connection changed; start a new request",
                ));
            }
            let claimed_rows = tx.execute(
                "UPDATE credential_request_nonces SET claimed_at_ms=?1 \
                 WHERE nonce_digest=?2 AND claimed_at_ms IS NULL AND expires_at_ms>?1",
                params![now_ms, digest],
            )?;
            if claimed_rows != 1 {
                return Err(Error::invalid(
                    "already_submitted",
                    "this form was already submitted",
                ));
            }
            let opened = tx.execute(
                "UPDATE credential_requests SET state='submitting', status=?1, updated_at_ms=?2 \
                 WHERE request_id=?3 AND state='pending'",
                params![STATUS_SUBMITTING, now_ms, request.request_id],
            )?;
            if opened != 1 {
                return Err(Error::invalid(
                    "request_changed",
                    "credential request is no longer open",
                ));
            }
            tx.execute(
                "INSERT INTO credential_request_attempts(
                   attempt_id, request_id, nonce_digest, session_binding, verb, state,
                   result_code, claimed_at_ms, finished_at_ms)
                 VALUES(?1,?2,?3,?4,?5,'claimed',NULL,?6,NULL)",
                params![
                    attempt_id,
                    request.request_id,
                    digest,
                    session_binding,
                    request.verb,
                    now_ms
                ],
            )?;
            Ok(ClaimedCredentialAttempt {
                request,
                attempt_id,
            })
        })
    }

    /// Close a claimed attempt. The request returns to `pending` after a
    /// definite refusal so the human may try a new form; a lost or
    /// ambiguous outcome stays `unknown` and is never retried.
    #[doc(hidden)]
    pub fn finish_credential_attempt(
        &self,
        request_id: &str,
        attempt_id: &str,
        outcome: AttemptOutcome,
        code: Option<&str>,
        applied_connection_id: Option<&str>,
        now_ms: i64,
    ) -> Result<()> {
        let now_ms = now_i64(now_ms)?;
        let request_id = request_id.to_owned();
        let attempt_id = attempt_id.to_owned();
        let code = code.map(str::to_owned);
        let applied_connection_id = if outcome == AttemptOutcome::Applied {
            applied_connection_id.map(str::to_owned)
        } else {
            None
        };
        self.write_tx(move |tx| {
            let (attempt_state, attempt_code) = match outcome {
                AttemptOutcome::Applied => ("applied", None),
                AttemptOutcome::Refused => ("refused", code.clone()),
                AttemptOutcome::Unknown => ("unknown", code.clone()),
            };
            tx.execute(
                "UPDATE credential_request_attempts SET state=?1, result_code=?2, finished_at_ms=?3 \
                 WHERE attempt_id=?4 AND state='claimed'",
                params![attempt_state, attempt_code, now_ms, attempt_id],
            )?;
            let status = match outcome {
                AttemptOutcome::Applied => {
                    let verb: String = tx
                        .query_row(
                            "SELECT verb FROM credential_requests WHERE request_id=?",
                            [&request_id],
                            |row| row.get(0),
                        )
                        .map_err(Error::from)?;
                    if verb == "verify" {
                        STATUS_VERIFIED
                    } else {
                        STATUS_SAVED
                    }
                }
                AttemptOutcome::Refused => STATUS_REFUSED,
                AttemptOutcome::Unknown => STATUS_UNKNOWN,
            };
            let (state, result_code) = match outcome {
                AttemptOutcome::Applied => (STATE_DONE, None),
                AttemptOutcome::Refused => (STATE_PENDING, code.clone()),
                AttemptOutcome::Unknown => (STATE_UNKNOWN, code.clone()),
            };
            // A definite refusal reopens the request only from the exact
            // `submitting` state this attempt opened; a concurrent cancel
            // or expiry is never overwritten.
            let changed = tx.execute(
                "UPDATE credential_requests SET state=?1, status=?2, result_code=?3, updated_at_ms=?4, \
                 result_connection_id=COALESCE(result_connection_id,?5) \
                 WHERE request_id=?6 AND state='submitting'",
                params![state, status, result_code, now_ms, applied_connection_id, request_id],
            )?;
            if changed == 0 && outcome != AttemptOutcome::Unknown {
                return Err(Error::invalid(
                    "request_changed",
                    "credential request closed before the attempt finished",
                ));
            }
            Ok(())
        })
    }

    /// Cancel an open request. A claimed attempt may be in flight and is
    /// never promised undone.
    #[doc(hidden)]
    pub fn cancel_credential_request(
        &self,
        request_id: &str,
        now_ms: i64,
    ) -> Result<CredentialRequest> {
        let now_ms = now_i64(now_ms)?;
        let request_id = request_id.to_owned();
        self.write_tx(move |tx| {
            let request = load_request(tx, &request_id)?.ok_or_else(|| {
                Error::invalid("request_changed", "credential request is unavailable")
            })?;
            match request.state.as_str() {
                STATE_PENDING => {
                    tx.execute(
                        "UPDATE credential_requests SET state='cancelled', status=?1, updated_at_ms=?2 \
                         WHERE request_id=?3 AND state='pending'",
                        params![STATUS_CANCELLED, now_ms, request.request_id],
                    )?;
                    tx.execute(
                        "UPDATE credential_request_nonces SET expires_at_ms=?1 \
                         WHERE request_id=?2 AND claimed_at_ms IS NULL",
                        params![now_ms, request.request_id],
                    )?;
                }
                STATE_CANCELLED => {}
                STATE_SUBMITTING | STATE_DONE => {
                    return Err(Error::invalid(
                        "already_submitted",
                        "this request was already submitted",
                    ))
                }
                _ => {
                    return Err(Error::invalid(
                        "request_changed",
                        "credential request is no longer open",
                    ))
                }
            }
            load_request(tx, &request_id)?
                .ok_or_else(|| Error::internal("credential request did not persist"))
        })
    }

    // -- protected management attempts -------------------------------------

    /// Issue ONE 60s one-use nonce for a typed management action, bound to the
    /// live authenticated owner session, the action and the exact canonical
    /// parameters digest. No GET mints state and no nonce is reusable.
    #[doc(hidden)]
    pub fn issue_management_nonce(
        &self,
        action: &str,
        params_digest: &str,
        session_binding: &str,
        custody_epoch: i64,
        now_ms: i64,
    ) -> Result<(String, String, i64)> {
        let now_ms = now_i64(now_ms)?;
        if !identifier_shape(action)
            || params_digest.len() < 16
            || params_digest.len() > 128
            || session_binding.is_empty()
            || session_binding.len() > 128
            || custody_epoch <= 0
        {
            return Err(Error::invalid(
                "invalid_request",
                "the management attempt is malformed",
            ));
        }
        let mut nonce_bytes = [0u8; 32];
        getrandom::fill(&mut nonce_bytes)
            .map_err(|_| Error::internal("entropy for a management nonce is unavailable"))?;
        let nonce: String = nonce_bytes.iter().map(|b| format!("{b:02x}")).collect();
        let digest = crate::operator_auth::digest(&nonce);
        let attempt_id = uuid::Uuid::new_v4().to_string();
        let action = action.to_owned();
        let params_digest = params_digest.to_owned();
        let session_binding = session_binding.to_owned();
        let expires = now_ms + NONCE_TTL_MS;
        let (attempt, base) = (attempt_id.clone(), nonce.clone());
        self.write_tx(move |tx| {
            // A fresh issue supersedes the earlier outstanding attempt for the
            // same session/action so a late submit is `nonce_expired`.
            tx.execute(
                "UPDATE protected_management_attempts SET expires_at_ms=?1 \
                 WHERE session_binding=?2 AND action=?3 AND claimed_at_ms IS NULL",
                params![now_ms, session_binding, action],
            )?;
            tx.execute(
                "INSERT INTO protected_management_attempts(
                   nonce_digest,attempt_id,action,params_digest,session_binding,custody_epoch,
                   issued_at_ms,expires_at_ms,claimed_at_ms,state,result_code,finished_at_ms)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,NULL,'issued',NULL,NULL)",
                params![
                    digest,
                    attempt,
                    action,
                    params_digest,
                    session_binding,
                    custody_epoch,
                    now_ms,
                    expires
                ],
            )?;
            Ok(())
        })?;
        Ok((base, attempt_id, expires))
    }

    /// Claim the exact nonce once before the mutation. Every binding is
    /// re-checked; a replayed, expired or changed attempt refuses.
    #[allow(clippy::too_many_arguments, clippy::type_complexity)] // the attempt row mirrors the table
    #[doc(hidden)]
    pub fn claim_management_attempt(
        &self,
        nonce: &str,
        expected_attempt_id: &str,
        action: &str,
        params_digest: &str,
        session_binding: &str,
        custody_epoch: i64,
        now_ms: i64,
    ) -> Result<String> {
        let now_ms = now_i64(now_ms)?;
        let digest = crate::operator_auth::digest(nonce);
        let expected_attempt_id = expected_attempt_id.to_owned();
        let action = action.to_owned();
        let params_digest = params_digest.to_owned();
        let session_binding = session_binding.to_owned();
        self.write_tx(move |tx| {
            let row: Option<(String, String, String, String, i64, i64, Option<i64>)> = tx
                .query_opt(
                    "SELECT attempt_id,action,params_digest,session_binding,custody_epoch,\
                     expires_at_ms,claimed_at_ms FROM protected_management_attempts \
                     WHERE nonce_digest=?1",
                    params![digest],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                            row.get(5)?,
                            row.get(6)?,
                        ))
                    },
                )?;
            let Some((
                attempt_id,
                stored_action,
                stored_digest,
                stored_session,
                stored_epoch,
                expires,
                claimed,
            )) = row
            else {
                return Err(Error::invalid(
                    "entry_session_required",
                    "management attempt is unavailable",
                ));
            };
            if attempt_id != expected_attempt_id
                || stored_action != action
                || stored_digest != params_digest
                || stored_session != session_binding
                || stored_epoch != custody_epoch
            {
                return Err(Error::invalid(
                    "request_changed",
                    "the management attempt changed",
                ));
            }
            if claimed.is_some() {
                return Err(Error::invalid(
                    "already_submitted",
                    "this management attempt was already used",
                ));
            }
            if now_ms >= expires {
                return Err(Error::invalid(
                    "nonce_expired",
                    "the management attempt expired",
                ));
            }
            let updated = tx.execute_raw(
                "UPDATE protected_management_attempts SET claimed_at_ms=?1,state='claimed' \
                 WHERE nonce_digest=?2 AND claimed_at_ms IS NULL",
                params![now_ms, digest],
            )?;
            if updated != 1 {
                return Err(Error::invalid(
                    "already_submitted",
                    "this management attempt was already used",
                ));
            }
            Ok(attempt_id)
        })
    }

    /// Record the terminal attempt status. `applied` means the mutation AND
    /// its external checkpoint succeeded; unknown is never success.
    #[doc(hidden)]
    pub fn finish_management_attempt(
        &self,
        attempt_id: &str,
        applied: bool,
        unknown: bool,
        code: Option<&str>,
        now_ms: i64,
    ) -> Result<()> {
        let now_ms = now_i64(now_ms)?;
        let attempt_id = attempt_id.to_owned();
        let state = if applied {
            "applied"
        } else if unknown {
            "unknown"
        } else {
            "refused"
        };
        let code = code.map(str::to_owned);
        self.write_tx(move |tx| {
            let changed = tx.execute(
                "UPDATE protected_management_attempts SET state=?1,result_code=?2,finished_at_ms=?3 \
                 WHERE attempt_id=?4 AND state='claimed' AND finished_at_ms IS NULL",
                params![state, code, now_ms, attempt_id],
            )?;
            if changed != 1 {
                return Err(Error::invalid(
                    "request_changed",
                    "the management attempt is not the claimed action",
                ));
            }
            Ok(())
        })
    }

    #[doc(hidden)]
    pub fn management_attempt(&self, attempt_id: &str) -> Result<Option<ManagementAttempt>> {
        let conn = self.conn();
        Ok(conn.query_opt(
            "SELECT attempt_id,action,state,result_code,expires_at_ms \
                 FROM protected_management_attempts WHERE attempt_id=?1",
            [attempt_id],
            |row| {
                Ok(ManagementAttempt {
                    attempt_id: row.get(0)?,
                    action: row.get(1)?,
                    state: row.get(2)?,
                    result_code: row.get(3)?,
                    expires_at_ms: row.get(4)?,
                })
            },
        )?)
    }
}
