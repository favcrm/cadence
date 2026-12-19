use super::*;

/// Refuse any field the delivery RPC does not name. A caller-chosen endpoint,
/// recipient or key is never authority.
pub(in crate::daemon) fn strict_fields(params: &Value, allowed: &[&str]) -> Result<()> {
    let obj = params.as_object().ok_or_else(|| {
        Error::invalid("invalid_request", "the delivery request must be an object")
    })?;
    if obj.keys().all(|k| allowed.contains(&k.as_str())) {
        Ok(())
    } else {
        Err(Error::invalid(
            "invalid_request",
            "a delivery request field is not allowed",
        ))
    }
}

/// A bounded opaque reference (device id or lease id).
pub(in crate::daemon) fn bounded_ref<'a>(params: &'a Value, field: &str) -> Result<&'a str> {
    let v = required_str(params, field)
        .map_err(|_| Error::invalid("invalid_request", format!("{field} is not valid")))?;
    if v.is_empty() || v.len() > 128 {
        return Err(Error::invalid(
            "invalid_request",
            format!("{field} is not valid"),
        ));
    }
    Ok(v)
}

/// The intent reference: a positive safe integer.
fn intent_ref(params: &Value) -> Result<i64> {
    params
        .get("intent_id")
        .and_then(Value::as_i64)
        .filter(|n| (1..=9_007_199_254_740_991).contains(n))
        .ok_or_else(|| {
            Error::invalid(
                "invalid_request",
                "intent_id must be a positive safe integer",
            )
        })
}

/// The platform-service proof for one delivery RPC. The trusted company and
/// instance come from native membership config only; the method and path are
/// fixed by the handler. Verified before any business check or store access.
/// Returns the verified claims; the prepare lease is the proof's `jti`.
fn verify_service_proof(
    shared: &Shared,
    params: &Value,
    path: &str,
    intent_id: i64,
    device_id: &str,
    lease_id: Option<&str>,
    outcome: Option<&str>,
) -> Result<crate::notify_bridge::Claims> {
    let crate::daemon::public_membership::MembershipMode::Native(native) =
        &shared.auth.membership_mode
    else {
        return Err(Error::invalid(
            "capability_unavailable",
            "notification delivery is unavailable on this daemon",
        ));
    };
    let proof = required_str(params, "proof")?;
    let now = crate::notify_bridge::now_unix()?;
    let expected = crate::notify_bridge::Expected {
        company: &native.company,
        instance: &native.instance,
        method: "POST",
        path,
        intent_id,
        device_id,
        lease_id,
        outcome,
    };
    crate::notify_bridge::verify(proof, &expected, &shared.auth.board_jwks, now)
}

impl Shared {
    /// `human_notification_delivery_prepare {proof, intent_id, device_id}`.
    /// Platform-only. The proof is verified first. Eligibility and the device's
    /// own presence are checked before the claim, so an ineligible intent never
    /// holds a lease. A live lease is `lease_active`. An ineligible, missing or
    /// already-delivered device is `suppressed` with no private data.
    pub(in crate::daemon) fn rpc_human_notification_delivery_prepare(
        &self,
        params: &Value,
        _peer_pid: u32,
    ) -> Result<Value> {
        strict_fields(params, &["proof", "intent_id", "device_id"])?;
        let intent_id = intent_ref(params)?;
        let device_id = bounded_ref(params, "device_id")?;
        let claims = verify_service_proof(
            self,
            params,
            crate::notify_bridge::PREPARE_PATH,
            intent_id,
            device_id,
            None,
            None,
        )?;
        let suppressed = || json!({"state": "suppressed"});
        let Some(intent) = self.store.push_intent_for_prepare(intent_id)? else {
            return Ok(suppressed());
        };
        if self.store.push_device_owner(device_id)?.as_deref() != Some(intent.recipient.as_str()) {
            return Ok(suppressed());
        }
        // The proof's audience is the verified company (checked against native
        // config). A suppressed device gets a terminal row so the initiator
        // stops re-selecting it and no later burst can send.
        let settle_suppressed = || -> Result<Value> {
            self.store
                .push_suppress_device(intent_id, device_id, &claims.aud)?;
            Ok(suppressed())
        };
        if !self.store.push_recipient_eligible(&intent)? {
            return settle_suppressed();
        }
        if self
            .store
            .push_device_visible(device_id, &intent.recipient, &intent.room)?
        {
            return settle_suppressed();
        }
        let prefs = self.store.notification_prefs_for(&intent.recipient)?;
        // Preview text is opt-in, bounded, and redacted by the existing cleaner.
        let preview = match prefs.preview {
            true => self
                .store
                .topic_post_by_id(&intent.post)?
                .map(|p| crate::store::conversations::body(&p.body))
                .map(|t| t.chars().take(140).collect::<String>()),
            false => None,
        };
        let payload = json!({
            "title": "New message",
            "tag": format!("room-{}", intent.room),
            "url": format!("/threads?h={}", intent.room),
            "silent": !prefs.sound,
            "body": preview,
        })
        .to_string();
        if payload.len() > 2048 {
            return Err(Error::invalid(
                "invalid_request",
                "the delivery payload is too large",
            ));
        }
        // The lease is the prepare proof's jti: one proof, one lease.
        let lease = claims.jti;
        let Some(device) = self.store.push_delivery_claim(
            intent_id,
            device_id,
            &lease,
            crate::store::human_threads::LEASE_SECS_F64,
        )?
        else {
            if self.store.push_delivery_lease_live(intent_id, device_id)? {
                return Err(Error::gate_coded(
                    "lease_active",
                    "this delivery already has a live lease",
                ));
            }
            return Ok(suppressed());
        };
        Ok(json!({
            "lease_id": lease,
            "issuer": device.issuer,
            "organization_id": device.org,
            "subject_id": device.subject,
            "endpoint": device.endpoint,
            "keys": {"p256dh": device.p256dh, "auth": device.auth},
            "payload": payload,
        }))
    }

    /// `human_notification_delivery_finish {proof, intent_id, device_id, lease_id, outcome}`.
    /// Platform-only. The proof binds every field. Only the live lease can
    /// finish; a stale or wrong lease is `stale_lease` and changes nothing.
    pub(in crate::daemon) fn rpc_human_notification_delivery_finish(
        &self,
        params: &Value,
        _peer_pid: u32,
    ) -> Result<Value> {
        strict_fields(
            params,
            &["proof", "intent_id", "device_id", "lease_id", "outcome"],
        )?;
        let intent_id = intent_ref(params)?;
        let device_id = bounded_ref(params, "device_id")?;
        let lease_id = bounded_ref(params, "lease_id")?;
        let outcome = required_str(params, "outcome")?;
        if !matches!(outcome, "accepted" | "gone" | "retry" | "suppressed") {
            return Err(Error::invalid(
                "invalid_request",
                "outcome is not recognized",
            ));
        }
        verify_service_proof(
            self,
            params,
            crate::notify_bridge::FINISH_PATH,
            intent_id,
            device_id,
            Some(lease_id),
            Some(outcome),
        )?;
        if !self
            .store
            .push_delivery_finish(intent_id, device_id, lease_id, outcome)?
        {
            return Err(Error::gate_coded(
                "stale_lease",
                "the delivery lease is no longer live",
            ));
        }
        Ok(json!({"ok": true}))
    }

    /// `human_push_presence {token, device_id, tab_id, room}`. Each owned
    /// device tab reports independently; presence expires in 30 seconds.
    pub(in crate::daemon) fn rpc_human_push_presence(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        let current = self.human_current_actor(required_str(params, "token")?, params, peer_pid)?;
        let device = bounded_ref(params, "device_id")?;
        let tab = bounded_ref(params, "tab_id")?;
        let room = match params.get("room") {
            None | Some(Value::Null) => None,
            Some(Value::String(r)) if !r.is_empty() && r.len() <= 96 => Some(r.as_str()),
            Some(_) => return Err(Error::invalid("invalid_request", "room is not valid")),
        };
        let accepted = self
            .store
            .push_presence_set(&current.actor, device, tab, room)?;
        Ok(json!({"accepted": accepted}))
    }
}
