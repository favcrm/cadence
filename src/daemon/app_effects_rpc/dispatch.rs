use super::super::app_bindings_rpc::strict_fields;
use super::super::social_effect_id::social_effect_install;
use super::super::*;
use crate::issue::app_catalog::workspace;

impl Shared {
    pub(in super::super) fn rpc_app_effect(
        self: &Arc<Self>,
        method: &str,
        params: &Value,
        pid: u32,
    ) -> Result<Value> {
        self.operator_connection("app artifact release", params, pid)?;
        strict_fields(
            params,
            match method {
                "app_effect_stage" => &[
                    "run_id",
                    "artifact_id",
                    "slot",
                    "request_id",
                    "title",
                    "proof",
                    "action_token",
                    "token",
                    "key",
                    "origin",
                    "tool_alias",
                    "destination_id",
                ],
                "app_social_effect_confirm" | "app_social_effect_cancel" => &[
                    "action_token",
                    "tool_alias",
                    "token",
                    "key",
                    "origin",
                    "effect_id",
                ],
                "app_social_effect_schedule" | "app_social_effect_reschedule" => &[
                    "action_token",
                    "tool_alias",
                    "token",
                    "key",
                    "origin",
                    "effect_id",
                    "due_epoch",
                ],
                "app_effect_show" => &["effect_id"],
                "app_effect_list" => &["install_id", "context_id", "state", "offset", "read_only"],
                "app_effect_decide" => &["effect_id", "digest", "decision", "execute"],
                "app_effect_publish_now" | "app_effect_confirm_publish" => &["effect_id", "digest"],
                "app_effect_schedule" => &["effect_id", "digest", "due_epoch"],
                "app_effect_reschedule" => {
                    &["effect_id", "digest", "expected_due_epoch", "due_epoch"]
                }
                "app_effect_cancel" => &["effect_id", "digest", "expected_due_epoch"],
                "app_effect_resolve" => &["effect_id", "digest", "resolution"],
                _ => return Err(Error::rejected("unknown app effect method")),
            },
        )?;
        for key in ["install_id", "context_id", "state"] {
            if params.get(key).is_some_and(|v| !v.is_string()) {
                return Err(Error::rejected(
                    "app effect filters must be strings when present",
                ));
            }
        }
        let offset = match params.get("offset") {
            Some(value) => usize::try_from(value.as_u64().ok_or_else(|| {
                Error::rejected("app effect offset must be a non-negative integer")
            })?)
            .map_err(|_| Error::rejected("app effect offset is too large"))?,
            None => 0,
        };
        for key in ["execute", "read_only"] {
            if params.get(key).is_some_and(|value| !value.is_boolean()) {
                return Err(Error::rejected(format!(
                    "app effect {key} must be a boolean when present"
                )));
            }
        }
        match method {
            "app_effect_show" => {
                let id = required_str(params, "effect_id")?;
                if let Some(install) = social_effect_install(id) {
                    crate::store::app_records::RecordStore::open(&self.state_dir, &install)?
                        .app_social_effect_show(id)
                } else {
                    self.store.app_effect_show(id)
                }
            }
            "app_effect_list" => {
                let install = optional_str(params, "install_id");
                let context = optional_str(params, "context_id");
                let state = optional_str(params, "state");
                let mut list = self
                    .store
                    .app_effect_list(install, context, state, offset)?;
                if let Some(install) = install {
                    let read_only = params
                        .get("read_only")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let records = if read_only {
                        let Some(records) = crate::store::app_records::RecordStore::open_readonly(
                            &self.state_dir,
                            install,
                        )?
                        else {
                            return Ok(list);
                        };
                        records
                    } else {
                        crate::store::app_records::RecordStore::open(&self.state_dir, install)?
                    };
                    let social = match (context, state) {
                        (Some(context), Some(state)) => {
                            records.app_social_effect_list_state(context, state, offset)?
                        }
                        (Some(context), None) => {
                            records.app_social_effect_list_page(context, offset)?
                        }
                        (None, Some(state)) => {
                            records.app_social_effect_list_install_state(state, offset)?
                        }
                        (None, None) => records.app_social_effect_list_install_page(offset)?,
                    };
                    if let (Some(all), Some(extra)) =
                        (list["effects"].as_array_mut(), social["effects"].as_array())
                    {
                        all.extend(extra.iter().cloned());
                    }
                }
                Ok(list)
            }
            "app_effect_stage" => {
                if params.get("proof").is_some() {
                    self.stage_social_draft_effect(params, pid)
                } else if params.get("destination_id").is_some() {
                    // CAD-1939: only a social draft stage names a destination.
                    Err(Error::rejected(
                        "app release payload has unsupported fields",
                    ))
                } else {
                    self.stage_app_artifact(params)
                }
            }
            "app_social_effect_confirm"
            | "app_social_effect_schedule"
            | "app_social_effect_reschedule"
            | "app_social_effect_cancel" => self.screen_social_effect(method, params, pid),
            "app_effect_publish_now" => self.publish_social_draft_now(
                required_str(params, "effect_id")?,
                required_str(params, "digest")?,
            ),
            "app_effect_confirm_publish" => self.confirm_social_publish(
                required_str(params, "effect_id")?,
                required_str(params, "digest")?,
            ),
            "app_effect_schedule" => self.schedule_social_draft(
                required_str(params, "effect_id")?,
                required_str(params, "digest")?,
                params
                    .get("due_epoch")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| Error::rejected("due_epoch must be an integer"))?,
            ),
            "app_effect_reschedule" => self.reschedule_social_draft(
                required_str(params, "effect_id")?,
                required_str(params, "digest")?,
                params
                    .get("expected_due_epoch")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| Error::rejected("expected_due_epoch must be an integer"))?,
                params
                    .get("due_epoch")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| Error::rejected("due_epoch must be an integer"))?,
            ),
            "app_effect_cancel" => self.cancel_social_draft(
                required_str(params, "effect_id")?,
                required_str(params, "digest")?,
                params
                    .get("expected_due_epoch")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| Error::rejected("expected_due_epoch must be an integer"))?,
            ),
            "app_effect_resolve" => {
                // Historical reconciliation deliberately needs neither a live
                // installation nor PM/custody locks. It never executes a send.
                let _release = self
                    .app_screen
                    .app_release_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let resolved = self.store.app_effect_resolve(
                    required_str(params, "effect_id")?,
                    required_str(params, "digest")?,
                    required_str(params, "resolution")?,
                )?;
                self.wake();
                Ok(resolved)
            }
            "app_effect_decide" => {
                let id = required_str(params, "effect_id")?;
                let digest = required_str(params, "digest")?;
                let accept = match required_str(params, "decision")? {
                    "accept" => true,
                    "decline" => false,
                    _ => {
                        return Err(Error::rejected(
                            "app effect decision must be accept or decline",
                        ));
                    }
                };
                let execute = params
                    .get("execute")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                if social_effect_install(id).is_some() {
                    return self.decide_social_effect(id, digest, accept);
                }
                let frozen = self.store.app_effect_show(id)?;
                if frozen["effect"]["digest"] != digest || frozen["effect"]["state"] != "waiting" {
                    return Err(Error::rejected(
                        "app release digest is stale or effect is no longer waiting",
                    ));
                }
                let authority = &frozen["effect"]["authority"];
                let pm = self.pm_at(&self.pm_dir()?)?;
                let decided = workspace::with_completed_bundle_snapshot(
                    &pm,
                    required_str(authority, "install_id")?,
                    required_str(authority, "bundle_digest")?,
                    |bundle, files| {
                        let _custody = self.custody_operation()?;
                        let _release = self
                            .app_screen
                            .app_release_lock
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if accept {
                            self.app_release_current(authority, bundle, files)?;
                        }
                        self.store.effect_decide(required_str(&frozen["effect"],"request")?,accept,
                        &json!({"by":{"member":"operator","role":"operator","rule":"exact-app-artifact-release"},"at":crate::issue::time::iso(crate::issue::time::now_epoch())}))?
                        .ok_or_else(||Error::rejected("app effect has already been decided"))
                    },
                )?;
                // The durable-decision fixture runs before the release locks.
                // A callback may legitimately change/revoke current authority.
                if !accept
                    || !execute
                    || self
                        .effect_execute_gate
                        .as_ref()
                        .is_some_and(|gate| !gate(&decided))
                {
                    return self.store.app_effect_show(id);
                }
                self.execute_app_artifact(id, digest)
            }
            _ => Err(Error::rejected("unknown app effect method")),
        }
    }
}
