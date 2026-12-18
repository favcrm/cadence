use super::*;

impl Shared {
    /// Patch + save: load the live config and token, require the
    /// caller's observed revision, run `patch` on the config object,
    /// verify a declared `payload_sha256` when the caller pinned one,
    /// then commit through the UI's own transaction.
    pub(super) fn settings_patch(
        self: &Arc<Self>,
        expected: Option<&str>,
        payload: &Value,
        patch: impl FnOnce(&mut Value, &Value) -> Result<()>,
    ) -> Result<Value> {
        let (token, mut config) = current_config(self)?;
        expect_revision(expected, &token)?;
        patch(&mut config, payload)?;
        self.verify_declared_digest(payload)?;
        self.settings_apply_unchecked(&token, config)
    }

    /// `apply` — the full document, byte-bound when the caller declared
    /// a digest.
    pub(super) fn settings_apply(
        self: &Arc<Self>,
        expected: Option<&str>,
        config: Value,
        payload: &Value,
    ) -> Result<Value> {
        let (token, _) = current_config(self)?;
        expect_revision(expected, &token)?;
        self.verify_declared_digest(payload)?;
        self.settings_apply_unchecked(&token, config)
    }

    /// A `payload_sha256` the caller pinned must match the digest the
    /// daemon computes over the payload minus its envelope fields —
    /// the flag in approved argv binds the same bytes the grant binds.
    pub(super) fn verify_declared_digest(&self, payload: &Value) -> Result<()> {
        let Some(declared) = payload.get("payload_sha256").and_then(Value::as_str) else {
            return Ok(());
        };
        let mut body = payload.clone();
        if let Some(object) = body.as_object_mut() {
            object.remove("payload_sha256");
            object.remove("grant_id");
        }
        let actual = payload_digest(&body);
        if declared != actual {
            return Err(Error::rejected(format!(
                "payload digest mismatch: the sent payload does not match \
                 payload_sha256 {declared} — a replaced file or edited field is \
                 refused before any mutation"
            )));
        }
        Ok(())
    }

    /// Commit a patched config through the exact UI save path.
    pub(super) fn settings_apply_unchecked(
        self: &Arc<Self>,
        token: &str,
        config: Value,
    ) -> Result<Value> {
        let agents = self.store.agents()?;
        let pm = self.pm()?;
        crate::agent_settings::save(&pm, &self.state_dir, &self.store, &agents, token, &config)
    }

    /// `catalog.import` — the daemon recomputes the provider catalog in
    /// this call (a stale client copy can never import), then adds the
    /// selected/new rows in the same settings transaction. Gated
    /// provider models land scope `off`; discovery never authorizes.
    pub(super) fn settings_catalog_import(
        self: &Arc<Self>,
        expected: Option<&str>,
        payload: &Value,
        provider: &str,
        selection: CatalogSelection,
    ) -> Result<Value> {
        let (token, mut config) = current_config(self)?;
        expect_revision(expected, &token)?;
        let pm = self.pm()?;
        let catalog = crate::agent_settings::catalog(&pm.dir, provider)?;
        if let Some(error) = catalog.get("error").and_then(Value::as_str) {
            return Err(Error::rejected(format!(
                "catalog for provider '{provider}' is unavailable: {error}"
            )));
        }
        let rows = catalog
            .get("models")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let kind = config
            .get("providers")
            .and_then(Value::as_array)
            .and_then(|providers| {
                providers
                    .iter()
                    .find(|row| row.get("id").and_then(Value::as_str) == Some(provider))
                    .and_then(|row| row.get("kind").and_then(Value::as_str))
                    .map(str::to_string)
            })
            .ok_or_else(|| {
                Error::invalid("invalid_request", format!("unknown provider '{provider}'"))
            })?;
        let models = config
            .get_mut("models")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| Error::invalid("invalid_config", "config.models is missing"))?;
        let mut imported = Vec::new();
        let mut gated = Vec::new();
        for row in rows {
            let Some(id) = row.get("id").and_then(Value::as_str) else {
                continue;
            };
            let already = models
                .iter()
                .any(|m| m.get("id").and_then(Value::as_str) == Some(id));
            let wanted = match &selection {
                CatalogSelection::AllNew => !already,
                CatalogSelection::Ids(ids) => ids.iter().any(|want| want == id),
            };
            if !wanted || already {
                continue;
            }
            models.push(json!({
                "id": id,
                "provider": provider,
                "ctx": row.get("ctx").and_then(Value::as_str).unwrap_or(""),
                "out": row.get("out").and_then(Value::as_str).unwrap_or(""),
                "thinking": row.get("thinking").cloned().unwrap_or(Value::Null),
                "images": row.get("images").cloned().unwrap_or(Value::Null),
            }));
            imported.push(id.to_string());
            // Discovery never authorizes: gated models import off.
            if kind == "Pi extension" {
                gated.push(id.to_string());
            }
        }
        if !gated.is_empty() {
            let scope = config
                .get_mut("scope")
                .and_then(Value::as_object_mut)
                .ok_or_else(|| Error::invalid("invalid_config", "config.scope is missing"))?;
            for id in gated {
                scope.insert(id, json!("off"));
            }
        }
        self.verify_declared_digest(payload)?;
        let snapshot = self.settings_apply_unchecked(&token, config)?;
        Ok(json!({"snapshot": snapshot, "imported": imported}))
    }

    // ---------- reads ----------

    /// List `config[key]` rows with that table's observations — one
    /// snapshot, so the rows and the observation map share a revision.
    /// Tables with no observation map (providers, pins) answer `{}`.
    pub(super) fn read_list(self: &Arc<Self>, key: &str) -> Result<Value> {
        let (token, config, observations) = current_view(self)?;
        let rows = config.get(key).cloned().unwrap_or(json!([]));
        Ok(json!({
            key: rows,
            "observations": observations.get(key).cloned().unwrap_or(json!({})),
            "revision": token,
        }))
    }

    pub(super) fn read_show(
        self: &Arc<Self>,
        key: &str,
        name: &str,
        payload: &Value,
    ) -> Result<Value> {
        check_payload(payload, &["id"], "show")?;
        let id = need_str(payload, "id", "show")?;
        let (token, config, observations) = current_view(self)?;
        let rows = config
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let row = rows
            .iter()
            .find(|row| row.get("id").and_then(Value::as_str) == Some(id))
            .cloned()
            .ok_or_else(|| Error::invalid("invalid_request", format!("unknown {name} '{id}'")))?;
        let obs = observations.get(key).cloned().unwrap_or(json!({}));
        Ok(json!({
            name: row,
            "observation": obs[id].clone(),
            "revision": token,
        }))
    }

    /// `model.list` — the config rows plus scope, live observations and
    /// the effective runtime-role gate: `pi_gated` marks a Pi
    /// extension provider's models; `allowed_roles` names the
    /// `master`/`worker` runtime roles the stored pi policy allows the
    /// model to — native CLI providers are never Pi-gated. Rows and
    /// observations come from one snapshot; the allowlists are the same
    /// saved policy a launch checks.
    pub(super) fn read_models(self: &Arc<Self>) -> Result<Value> {
        let (token, config, observations) = current_view(self)?;
        let scope = config
            .get("scope")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let roles = config
            .get("roleDefaults")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let obs = observations.get("models").cloned().unwrap_or(json!({}));
        let pi = self.store.settings()?.doc.pi;
        let master_allow: Vec<String> = pi
            .as_ref()
            .map(|p| p.models.allow_for("master").to_vec())
            .unwrap_or_default();
        let worker_allow: Vec<String> = pi
            .as_ref()
            .map(|p| p.models.allow_for("worker").to_vec())
            .unwrap_or_default();
        let models = config
            .get("models")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|row| {
                let id = row.get("id").and_then(Value::as_str).unwrap_or("");
                let used: Vec<&String> = roles
                    .iter()
                    .filter(|(_, model)| model.as_str() == Some(id))
                    .map(|(role, _)| role)
                    .collect();
                let launch_scope = scope.get(id).cloned().unwrap_or(Value::Null);
                let live = obs[id]["live"].clone();
                // A Pi extension provider's models are gated by the
                // stored policy's runtime-role allowlists; a native
                // provider's never are (no list applies).
                let gated = provider_kind_of(
                    &config,
                    row.get("provider").and_then(Value::as_str).unwrap_or(""),
                ) == Some("Pi extension");
                let allowed_roles: Vec<&str> = if gated {
                    ["master", "worker"]
                        .into_iter()
                        .filter(|role| {
                            let list = if *role == "master" {
                                &master_allow
                            } else {
                                &worker_allow
                            };
                            list.iter().any(|m| m == id)
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                let mut row = row;
                row["scope"] = launch_scope;
                row["live"] = live;
                row["roleDefaults"] = json!(used);
                row["pi_gated"] = json!(gated);
                row["allowed_roles"] = json!(allowed_roles);
                row
            })
            .collect::<Vec<_>>();
        Ok(json!({
            "models": models,
            "pi_allowlists": {
                "master": master_allow,
                "worker": worker_allow,
            },
            "revision": token,
        }))
    }

    pub(super) fn read_model_show(self: &Arc<Self>, payload: &Value) -> Result<Value> {
        check_payload(payload, &["id"], "model.show")?;
        let id = need_str(payload, "id", "model.show")?;
        let listed = self.read_models()?;
        let row = listed["models"]
            .as_array()
            .and_then(|rows| {
                rows.iter()
                    .find(|row| row.get("id").and_then(Value::as_str) == Some(id))
                    .cloned()
            })
            .ok_or_else(|| Error::invalid("invalid_request", format!("unknown model '{id}'")))?;
        Ok(json!({"model": row, "revision": listed["revision"].clone()}))
    }

    /// `role.list` — the stored claims plus what each role actually
    /// resolves to. A `roleDefaults` value is a claim, not the answer:
    /// an empty one inherits and a stale one survives `save`'s keep
    /// only while the provider role still records it. The effective
    /// rows are resolved against the saved model-defaults document
    /// (the selector map `resolve` consults at launch) and the pi
    /// policy's worker default — never the raw string echoed back.
    pub(super) fn read_roles(self: &Arc<Self>) -> Result<Value> {
        let (token, config) = current_config(self)?;
        // One stored-settings read supplies the selector map and the pi
        // policy — the same saved document a launch resolves against;
        // pm.yaml on disk can drift and a read error surfaces, never
        // falls back.
        let saved = self.store.settings()?;
        let defaults = &saved.doc.model_defaults;
        let pi = &saved.doc.pi;
        let requested = config
            .get("roleDefaults")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut effective = serde_json::Map::new();
        for (role, _) in crate::model_defaults::TEAM_ROLES {
            let claim = requested.get(*role).and_then(Value::as_str).unwrap_or("");
            effective.insert(
                (*role).to_string(),
                role_resolution(&config, defaults, pi.as_ref(), role, claim)?,
            );
        }
        Ok(json!({
            "roleDefaults": Value::Object(requested),
            "effective": Value::Object(effective),
            "revision": token,
        }))
    }

    pub(super) fn read_profiles(self: &Arc<Self>) -> Result<Value> {
        let (token, config, observations) = current_view(self)?;
        let obs = observations.get("profiles").cloned().unwrap_or(json!({}));
        let profiles = config
            .get("profiles")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|row| {
                let id = row.get("id").and_then(Value::as_str).unwrap_or("");
                let observation = obs[id].clone();
                let mut row = row;
                row["observation"] = observation;
                row
            })
            .collect::<Vec<_>>();
        Ok(json!({"profiles": profiles, "revision": token}))
    }

    pub(super) fn read_profile_show(self: &Arc<Self>, payload: &Value) -> Result<Value> {
        check_payload(payload, &["id"], "profile.show")?;
        let id = need_str(payload, "id", "profile.show")?;
        let listed = self.read_profiles()?;
        let row = listed["profiles"]
            .as_array()
            .and_then(|rows| {
                rows.iter()
                    .find(|row| row.get("id").and_then(Value::as_str) == Some(id))
                    .cloned()
            })
            .ok_or_else(|| Error::invalid("invalid_request", format!("unknown profile '{id}'")))?;
        Ok(json!({"profile": row, "revision": listed["revision"].clone()}))
    }

    // ---------- grants ----------

    /// `grant.request` — an agent records the exact operation + payload
    /// it wants to run. Identity is bound from the connection; a
    /// request is never authority. Operators have no reason to file
    /// one, and `grant_exec`/unproven callers were refused
    /// before dispatch.
    pub(super) fn settings_grant_request(
        &self,
        caller: &SettingsCaller,
        payload: &Value,
    ) -> Result<Value> {
        check_payload(
            payload,
            &["operation", "expected_revision", "payload", "reason"],
            "grant.request",
        )?;
        let (subject, org) = match caller {
            SettingsCaller::Agent(subject) => (
                GrantSubject::Agent {
                    alias: subject.alias.clone(),
                    generation: subject.generation.clone(),
                    uid: subject.uid,
                },
                LOCAL_ORG.to_string(),
            ),
            SettingsCaller::RemoteAgent { actor, sub, org } => (
                GrantSubject::CliAgent {
                    actor: actor.clone(),
                    sub: sub.clone(),
                },
                org.clone(),
            ),
            _ => {
                return Err(Error::rejected(
                    "grant request refused: only an agent connection or a hosted \
                     agent principal files a settings request — the operator \
                     already holds the authority",
                ))
            }
        };
        let operation = need_str(payload, "operation", "grant.request")?.to_string();
        // Requestable ops are every resource op — grant.* are the only
        // non-requestable names (a settings grant can never confer grant
        // administration; designation stays operator-owned).
        if !known_op(&operation) || operation.starts_with("grant.") {
            return Err(Error::invalid(
                "invalid_request",
                format!("operation '{operation}' cannot be requested"),
            ));
        }
        // Identity/digest fields inside the intended payload are
        // refused the same as on the real command — a grant minted for
        // a forged body would carry the forgery into authority.
        let intended = payload.get("payload").cloned().unwrap_or(Value::Null);
        if let Some(object) = intended.as_object() {
            for field in ["agent", "grant_id", "payload_sha256", "cli_envelope"] {
                if object.contains_key(field) {
                    return Err(Error::rejected(format!(
                        "grant request refused: the intended payload may not \
                         carry '{field}'"
                    )));
                }
            }
        }
        for field in IDENTITY_FIELDS {
            if intended.get(*field).is_some() {
                return Err(Error::rejected(format!(
                    "grant request refused: the intended payload may not carry \
                     identity field '{field}'"
                )));
            }
        }
        let reason = need_str(payload, "reason", "grant.request")?.to_string();
        if reason.len() > 500 {
            return Err(Error::rejected("grant request reason is too long"));
        }
        let expected_revision = payload
            .get("expected_revision")
            .and_then(Value::as_str)
            .map(str::to_string);
        if revision_bound(&operation) && expected_revision.is_none() {
            return Err(Error::invalid(
                "invalid_request",
                format!("operation '{operation}' needs expected_revision in the request"),
            ));
        }
        let now = now_epoch();
        let lock = grants_lock(&self.state_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut doc = grants_load(&self.state_dir)?;
        expire_requests(&mut doc, now);
        let request = SettingsRequest {
            id: format!("sr-{}", uuid::Uuid::new_v4().simple()),
            subject: subject.clone(),
            org,
            operation,
            expected_revision,
            payload: intended.clone(),
            payload_sha256: payload_digest(&intended),
            reason,
            created: now,
            expires_at: now + GRANT_TTL_SECS,
            status: "pending".to_string(),
            decision_at: None,
            grant_id: None,
        };
        let id = request.id.clone();
        doc.requests.push(request);
        grants_save(&self.state_dir, &doc)?;
        Ok(json!({"request_id": id}))
    }

    /// `grant.list` — the operator reads all; an agent reads only its
    /// own petitions and grants.
    pub(super) fn settings_grant_list(&self, caller: &SettingsCaller) -> Result<Value> {
        let now = now_epoch();
        let lock = grants_lock(&self.state_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut doc = grants_load(&self.state_dir)?;
        expire_requests(&mut doc, now);
        let own_request = |r: &&SettingsRequest| match caller {
            SettingsCaller::Agent(subject) => matches!(
                &r.subject,
                GrantSubject::Agent { alias, .. } if alias == &subject.alias
            ),
            SettingsCaller::RemoteAgent { actor, sub, .. } => matches!(
                &r.subject,
                GrantSubject::CliAgent { actor: a, sub: s } if a == actor && s == sub
            ),
            _ => false,
        };
        let own_grant = |g: &&SettingsGrant| match caller {
            SettingsCaller::Agent(subject) => matches!(
                &g.subject,
                GrantSubject::Agent { alias, .. } if alias == &subject.alias
            ),
            SettingsCaller::RemoteAgent { actor, sub, .. } => matches!(
                &g.subject,
                GrantSubject::CliAgent { actor: a, sub: s } if a == actor && s == sub
            ),
            _ => false,
        };
        match caller {
            SettingsCaller::Operator | SettingsCaller::RemoteOwner => Ok(json!({
                "requests": doc.requests.iter().map(request_json).collect::<Vec<_>>(),
                "grants": doc.grants.iter().map(grant_json).collect::<Vec<_>>(),
            })),
            SettingsCaller::Agent(_) | SettingsCaller::RemoteAgent { .. } => Ok(json!({
                "requests": doc.requests.iter().filter(own_request).map(request_json).collect::<Vec<_>>(),
                "grants": doc.grants.iter().filter(own_grant).map(grant_json).collect::<Vec<_>>(),
            })),
            _ => Err(Error::rejected("grant list refused for this caller")),
        }
    }

    /// `grant.allow` — proven operator only (grant_exec was refused
    /// before dispatch). Approves the request's stored payload as-is:
    /// the grant binds what the agent asked, the revision it named and
    /// the connection identity that asked.
    pub(super) fn settings_grant_allow(&self, payload: &Value, issuer: &str) -> Result<Value> {
        check_payload(payload, &["request_id"], "grant.allow")?;
        let request_id = need_str(payload, "request_id", "grant.allow")?;
        let now = now_epoch();
        let lock = grants_lock(&self.state_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut doc = grants_load(&self.state_dir)?;
        expire_requests(&mut doc, now);
        let request = doc
            .requests
            .iter_mut()
            .find(|r| r.id == request_id)
            .ok_or_else(|| {
                Error::invalid("invalid_request", format!("unknown request '{request_id}'"))
            })?;
        if request.status != "pending" {
            return Err(Error::rejected(format!(
                "request '{request_id}' is {} — only a pending request can be allowed",
                request.status
            )));
        }
        // A locally-bound requester must still hold the registration it
        // asked under — a re-registered alias ends the request it
        // filed. A hosted subject's liveness is the envelope's own
        // per-call live re-check, not a local row.
        if let GrantSubject::Agent {
            alias, generation, ..
        } = &request.subject
        {
            let still = self
                .store
                .agent_opt(alias)?
                .map(|agent| agent_registration_generation(&agent) == *generation)
                .unwrap_or(false);
            if !still {
                return Err(Error::rejected(format!(
                    "request '{request_id}' names an agent registration that no \
                    longer holds — the agent must request again under its \
                    current identity"
                )));
            }
        }
        let grant = SettingsGrant {
            id: format!("sg-{}", uuid::Uuid::new_v4().simple()),
            request_id: request.id.clone(),
            subject: request.subject.clone(),
            operation: request.operation.clone(),
            expected_revision: request.expected_revision.clone(),
            payload: request.payload.clone(),
            payload_sha256: request.payload_sha256.clone(),
            org: request.org.clone(),
            issued_at: now,
            expires_at: now + GRANT_TTL_SECS,
            revoked: false,
            used_at: None,
            issuer: issuer.to_string(),
        };
        request.status = "allowed".to_string();
        request.decision_at = Some(now);
        request.grant_id = Some(grant.id.clone());
        let bound = json!({
            "operation": grant.operation,
            "payload_sha256": grant.payload_sha256,
            "expected_revision": grant.expected_revision,
            "subject": grant.subject,
            "org": grant.org,
        });
        let answer = json!({
            "grant_id": grant.id,
            "expires_at": grant.expires_at,
            "bound": bound,
        });
        doc.grants.push(grant);
        grants_save(&self.state_dir, &doc)?;
        Ok(answer)
    }

    pub(super) fn settings_grant_reject(&self, payload: &Value) -> Result<Value> {
        check_payload(payload, &["request_id"], "grant.reject")?;
        let request_id = need_str(payload, "request_id", "grant.reject")?;
        let now = now_epoch();
        let lock = grants_lock(&self.state_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut doc = grants_load(&self.state_dir)?;
        expire_requests(&mut doc, now);
        let request = doc
            .requests
            .iter_mut()
            .find(|r| r.id == request_id)
            .ok_or_else(|| {
                Error::invalid("invalid_request", format!("unknown request '{request_id}'"))
            })?;
        if request.status != "pending" {
            return Err(Error::rejected(format!(
                "request '{request_id}' is {} — only a pending request can be rejected",
                request.status
            )));
        }
        request.status = "rejected".to_string();
        request.decision_at = Some(now);
        grants_save(&self.state_dir, &doc)?;
        Ok(json!({"request_id": request_id, "status": "rejected"}))
    }

    pub(super) fn settings_grant_revoke(&self, payload: &Value) -> Result<Value> {
        check_payload(payload, &["grant_id"], "grant.revoke")?;
        let grant_id = need_str(payload, "grant_id", "grant.revoke")?;
        let lock = grants_lock(&self.state_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut doc = grants_load(&self.state_dir)?;
        let grant = doc
            .grants
            .iter_mut()
            .find(|g| g.id == grant_id)
            .ok_or_else(|| {
                Error::invalid("invalid_request", format!("unknown grant '{grant_id}'"))
            })?;
        if grant.used_at.is_some() {
            return Err(Error::rejected(format!(
                "grant '{grant_id}' is already consumed — revocation is moot"
            )));
        }
        grant.revoked = true;
        grants_save(&self.state_dir, &doc)?;
        Ok(json!({"grant_id": grant_id, "status": "revoked"}))
    }

    /// The agent-side grant check for a non-ask op: the payload must
    /// carry `grant_id` naming a live grant bound to this exact
    /// subject, operation, canonical payload bytes and expected
    /// revision. The grant is consumed at authorize time — before the
    /// op runs — so a replay can never reach the mutation.
    pub(super) fn settings_use_grant(
        &self,
        bound: &GrantSubject,
        who: &str,
        org: &str,
        op: &str,
        expected: Option<&str>,
        payload: &Value,
    ) -> Result<()> {
        let grant_id = payload
            .get("grant_id")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                Error::rejected(format!(
                    "settings command '{op}' refused for '{who}': no settings \
                 grant — file `grant request` for the exact change and have the \
                 operator approve it (`cadence settings agents grant`)"
                ))
            })?;
        let mut bound_body = payload.clone();
        if let Some(object) = bound_body.as_object_mut() {
            // Both envelope fields are excluded from the approved digest
            // (`grant.request` hashes the intended payload alone).
            object.remove("grant_id");
            object.remove("payload_sha256");
        }
        let now = now_epoch();
        let lock = grants_lock(&self.state_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut doc = grants_load(&self.state_dir)?;
        let index = doc
            .grants
            .iter()
            .position(|g| g.id == grant_id)
            .ok_or_else(|| Error::rejected(format!("settings grant '{grant_id}' is unknown")))?;
        let grant = &doc.grants[index];
        let fail = |why: &str| -> Error {
            Error::rejected(format!("settings grant '{grant_id}' refused: {why}"))
        };
        if grant.revoked {
            return Err(fail("it was revoked"));
        }
        if grant.used_at.is_some() {
            return Err(fail("it was already consumed — a grant is single-use"));
        }
        if now >= grant.expires_at {
            return Err(fail("it expired"));
        }
        if grant.org != org {
            return Err(fail("it was minted for a different org"));
        }
        if grant.subject != *bound {
            return Err(fail(
                "this connection is not the grant's bound agent identity",
            ));
        }
        if grant.operation != op {
            return Err(fail(&format!(
                "it authorizes '{}', not '{op}'",
                grant.operation
            )));
        }
        // The received payload must equal the approved one byte for
        // byte (canonical) — a replaced --file or any edited field is
        // a different command.
        if payload_digest(&bound_body) != grant.payload_sha256 {
            return Err(fail(
                "the payload does not match the approved command — the grant \
                 binds the exact change, not just the operation",
            ));
        }
        if grant.expected_revision.as_deref() != expected {
            return Err(fail("the observed revision differs from the approved one"));
        }
        doc.grants[index].used_at = Some(now);
        grants_save(&self.state_dir, &doc)?;
        Ok(())
    }
}

/// A pending request past its decidable window flips to `expired` in
/// place; allowed/rejected rows keep their verdict.
fn expire_requests(doc: &mut GrantDoc, now: i64) {
    for request in &mut doc.requests {
        if request.status == "pending" && now >= request.expires_at {
            request.status = "expired".to_string();
            request.decision_at = Some(now);
        }
    }
}

/// How `catalog.import` picks rows from the recomputed catalog.
pub(super) enum CatalogSelection {
    AllNew,
    Ids(Vec<String>),
}

/// Remove the `{id: <id>}` row from `config[key]`; absent is an
/// unknown-resource refusal, not a silent no-op.
pub(super) fn remove_row(config: &mut Value, key: &str, id: &str) -> Result<()> {
    let rows = config
        .get_mut(key)
        .and_then(Value::as_array_mut)
        .ok_or_else(|| Error::invalid("invalid_config", format!("config.{key} is missing")))?;
    let before = rows.len();
    rows.retain(|row| row.get("id").and_then(Value::as_str) != Some(id));
    if rows.len() == before {
        return Err(Error::invalid(
            "invalid_request",
            format!("unknown {key} id '{id}'"),
        ));
    }
    Ok(())
}
