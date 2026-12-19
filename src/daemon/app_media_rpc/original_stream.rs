use super::super::app_bindings_rpc::strict_fields;
use super::super::app_tools_rpc::{ToolContext, TOOL_CTX_TTL};
use super::super::{required_str, Shared};
use super::*;

impl Shared {
    /// `app_media_original {action_token, token, key, origin, asset_id}`
    /// — the CLOSED original transfer for one live `screen-media.v1`
    /// mount declaring `media.read`. Identical fresh authority chain to
    /// `app_media_read` — operator connection, closed fields, real
    /// session + public-operator floor, the SAME session's consumed
    /// mount, live install digest, approved status, re-extracted
    /// package, active owned context — then the ASSET's private
    /// provenance re-proof: private origin → verified capability
    /// receipt → approved run snapshot → frozen slot binding → CURRENT
    /// binding/connection/revision/credential at the PRODUCING install
    /// (store-wide catalog — never the caller's mount install, never
    /// creator), and only then the adapter's bounded read-only artifact
    /// GET. `deliver` runs only AFTER the runtime snapshot, custody and
    /// release guards are dropped. Each socket send re-proves the whole
    /// original authority under those guards before its nonblocking
    /// write (`OriginalDelivery::with_current`), so a revoke, rotation or
    /// approval change landing mid-stream refuses the next chunk. No
    /// guard is held across a socket wait.
    /// `platform_custody_lock` is taken inside the runtime snapshot
    /// before `app_release_lock` — the funded capability path's own
    /// pm → custody → release ordering — and is never nested.
    pub(in crate::daemon) fn rpc_app_media_original_stream(
        &self,
        params: &Value,
        peer_pid: u32,
        deliver: impl FnOnce(&Value, &[u8], &OriginalDelivery<'_>) -> Result<()>,
    ) -> Result<()> {
        let verb = "media original";
        self.operator_connection(verb, params, peer_pid)?;
        strict_fields(
            params,
            &["action_token", "token", "key", "origin", "asset_id"],
        )?;
        let action_token = required_str(params, "action_token")?;
        let token = required_str(params, "token")?;
        // `key` may be absent (public surface) or a string — never a
        // null or non-string selector.
        let key = match params.get("key") {
            None => "",
            Some(Value::String(s)) => s.as_str(),
            Some(_) => {
                return Err(Error::rejected(format!(
                    "{verb} key must be a session key string",
                )))
            }
        };
        let origin = match params.get("origin").and_then(Value::as_str) {
            Some("loopback") => Origin::Loopback,
            Some("tailnet") => Origin::Tailnet,
            Some("public") => Origin::Public,
            _ => {
                return Err(Error::rejected(format!(
                    "{verb} needs a classified session origin",
                )))
            }
        };
        let asset_id = required_str(params, "asset_id")?;
        if !crate::store::app_media::valid_id(asset_id) {
            return Err(Error::rejected(format!(
                "{verb} asset_id is not a catalog asset id",
            )));
        }
        let (session, view) = self.tool_session(token, key, origin).ok_or_else(|| {
            Error::rejected(format!(
                "{verb} needs a live operator session — sign in again"
            ))
        })?;
        if origin == Origin::Public {
            let operator = view
                .user
                .as_ref()
                .is_some_and(crate::operator_auth::BoardUser::is_operator);
            if !operator {
                return Err(Error::rejected(format!(
                    "{verb} needs an operator-role public session",
                )));
            }
        }
        let ctx = self.tool_context_proven(action_token, &session)?;
        if ctx.context_id.is_none() {
            return Err(Error::rejected(format!(
                "{verb} needs a mounted active context"
            )));
        }
        // CAD-1962: imported bytes live in THIS workspace's custody, so
        // there is no producing run to re-prove. They are served under the
        // caller's own mount authority plus the stored digest, and they
        // outlive the installation that imported them.
        if let Some(imported) = self.store.app_media_imported_image(asset_id)? {
            return self.imported_original_stream(
                &ctx,
                &imported,
                OriginalRequest {
                    token,
                    key,
                    origin,
                    action_token,
                },
                deliver,
            );
        }
        // The asset's private provenance — a pure store read, resolved
        // before the runtime snapshot so the producing install is known.
        // Store-wide catalog: the producing install is provenance, never
        // a partition by the caller's mount install or creator.
        let proven = self.store.app_media_original(asset_id)?;
        let pm_dir = self.pm_dir()?;
        let pm = self.pm_at(&pm_dir)?;
        let mut account_source = None;
        let mut account_fetch = None;
        let mut public_body = None;
        let prepared = workspace::with_runtime_snapshot_pair(
            &pm,
            &ctx.install_id,
            proven.install_id(),
            |(bundle, files), producer| {
                let _custody = self
                    .platform_custody_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let _release = self
                    .app_screen
                    .app_release_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                self.original_runtime_current(&ctx, &proven, (bundle, files), producer)?;
                let config = &proven.proof().config;
                let provider = required_str(config, "provider")?;
                let adapter = self
                    .platforms
                    .get(provider)
                    .ok_or_else(|| Error::rejected("media origin adapter unavailable"))?;
                let credential = self.app_capability_credential(config)?;
                let descriptor = json!({
                    "ref": proven.reference(),
                    "sha256": proven.sha256(),
                    "bytes": proven.bytes(),
                    "media_type": proven.media_type(),
                });
                if provider == crate::platform::account_media::PLATFORM {
                    // Freeze the FULL source, not just the durable account handle.
                    // The broker checks this exact lineage before renewal/GET.
                    let (frozen, identity) =
                        crate::platform::agenticos_external::AgenticosExternalAdapter::checked_account_image(config)?;
                    account_source = Some(identity);
                    account_fetch = Some((frozen, credential, descriptor));
                    return Ok(None);
                }
                let (media_type, bytes) = adapter
                    .read_app_media_original(&credential, config, &descriptor)
                    .map_err(Error::rejected)?;
                // Live public authority cannot be checked under these guards.
                // Refresh it after they drop, then pin the exact result.
                if self.live_public_original(origin) {
                    public_body = Some((media_type, bytes, credential, descriptor));
                    return Ok(None);
                }
                // The session+mount proven above is re-proven AFTER the
                // provider fetch and BEFORE any success header: an expiry
                // or revoke that landed during the bounded GET refuses the
                // delivery instead of riding the earlier proof.
                self.original_mount_current(token, key, origin, action_token, &ctx)?;
                crate::platform::refuse_leak(
                    "media original",
                    &descriptor.to_string(),
                    &credential,
                )?;
                let header = json!({
                    "transfer": "app-media-original/1",
                    "asset_id": asset_id,
                    "media_type": media_type,
                    "bytes": bytes.len() as u64,
                    "sha256": format!("sha256:{:x}", Sha256::digest(&bytes)),
                });
                Ok(Some((header, bytes)))
            },
        )?;
        let (header, bytes) = if let Some((adapter, credential, descriptor)) = account_fetch {
            // No PM, custody or release guard survives the preparation callback.
            let (media_type, bytes) = crate::platform::PlatformAdapter::read_app_media_original(
                &adapter,
                &credential,
                &proven.proof().config,
                &descriptor,
            )
            .map_err(Error::rejected)?;
            // Central public membership, when this daemon is native, is
            // refreshed after the GET and before the guards return.
            let proof = self.original_public_proof(token, origin, action_token, &ctx)?;
            self.original_bytes_current(
                &pm,
                &ctx,
                &proven,
                OriginalSession {
                    token,
                    key,
                    origin,
                    action_token,
                    proof: proof.as_ref(),
                },
                OriginalFetched {
                    asset_id,
                    media_type,
                    bytes,
                    credential: &credential,
                    descriptor: &descriptor,
                    account_source: account_source.as_ref(),
                },
            )?
        } else if let Some((media_type, bytes, credential, descriptor)) = public_body {
            let proof = self.original_public_proof(token, origin, action_token, &ctx)?;
            self.original_bytes_current(
                &pm,
                &ctx,
                &proven,
                OriginalSession {
                    token,
                    key,
                    origin,
                    action_token,
                    proof: proof.as_ref(),
                },
                OriginalFetched {
                    asset_id,
                    media_type,
                    bytes,
                    credential: &credential,
                    descriptor: &descriptor,
                    account_source: None,
                },
            )?
        } else {
            prepared.ok_or_else(|| Error::internal("media original preparation is absent"))?
        };
        let delivery = OriginalDelivery {
            shared: self,
            pm: &pm,
            action_token,
            token,
            key,
            origin,
            authority: OriginalAuthority::Provider(&proven),
            account_source,
            expected: ctx,
        };
        deliver(&header, &bytes, &delivery)
    }

    /// The runtime half of the original authority, run under the held
    /// runtime snapshot, `platform_custody_lock` and `app_release_lock`:
    /// the producing install's CURRENT binding/connection/revision against
    /// the run-frozen proof, the mount's live digest, approval at the
    /// mounting and producing installs, the re-extracted media package and
    /// the active context. Runs before the provider GET and again before
    /// every socket send.
    /// CAD-1962: the imported-custody retrieval door. The bytes are this
    /// store's own, already digest- and size-verified on read; the
    /// authority is the caller's live mount — approved digest, media.read,
    /// active owned context — re-proven under the runtime snapshot before
    /// the header and again before every send by `OriginalDelivery`. No
    /// producing run exists, so no run binding is invented.
    fn imported_original_stream(
        &self,
        ctx: &ToolContext,
        imported: &crate::store::app_media::ImportedImage,
        request: OriginalRequest<'_>,
        deliver: impl FnOnce(&Value, &[u8], &OriginalDelivery<'_>) -> Result<()>,
    ) -> Result<()> {
        let OriginalRequest {
            token,
            key,
            origin,
            action_token,
        } = request;
        let verb = "media original";
        // Live public authority is refreshed OUTSIDE the runtime and
        // release guards, exactly as the provider path does, and the
        // pinned proof is then re-checked inside them.
        let proof = self.original_public_proof(token, origin, action_token, ctx)?;
        let pm_dir = self.pm_dir()?;
        let pm = self.pm_at(&pm_dir)?;
        workspace::with_runtime_snapshot(&pm, &ctx.install_id, |bundle, files| {
            let _custody = self
                .platform_custody_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let _release = self
                .app_screen
                .app_release_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.caller_runtime_current(ctx, verb, (bundle, files))?;
            // The session and mount proven above are re-proven AFTER the
            // bytes were read and BEFORE any success header: an expiry or
            // revoke that landed during the read refuses the delivery.
            self.original_authority_under_guards(
                token,
                key,
                origin,
                action_token,
                ctx,
                proof.as_ref(),
            )?;
            Ok(())
        })?;
        let header = json!({
            "transfer": "app-media-original/1",
            "asset_id": imported.asset.id,
            "media_type": imported.media_type,
            "bytes": imported.bytes.len() as u64,
            // `artifact_digest` already yields `sha256:<hex>`.
            "sha256": imported.sha256.clone(),
        });
        let delivery = OriginalDelivery {
            shared: self,
            pm: &pm,
            action_token,
            token,
            key,
            origin,
            authority: OriginalAuthority::Imported,
            account_source: None,
            expected: ctx.clone(),
        };
        deliver(&header, &imported.bytes, &delivery)
    }

    fn original_runtime_current(
        &self,
        ctx: &ToolContext,
        proven: &crate::store::app_media::MediaOriginalProof,
        caller: (&Value, &BTreeMap<String, String>),
        producer: (&Value, &BTreeMap<String, String>),
    ) -> Result<()> {
        // The CURRENT binding/connection/revision at the PRODUCING install
        // must still match the run-frozen proof — drift, replacement,
        // rotation or revocation refuses before any provider access.
        let (pbundle, pfiles) = producer;
        self.app_binding_receipt_current(
            proven.install_id(),
            proven.context_id(),
            proven.slot(),
            proven.proof(),
            pbundle,
            pfiles,
        )?;
        self.caller_runtime_current(ctx, "media original", caller)?;
        // The producing run's approval must still be current: a revoked or
        // expired install approval at the producing install refuses the
        // original read, exactly as a mount's own approval proof does.
        if self
            .store
            .app_capability_status(proven.install_id(), required_str(pbundle, "digest")?)?["state"]
            .as_str()
            != Some("approved")
        {
            return Err(Error::rejected(
                "producing installation is not approved at its current digest",
            ));
        }
        Ok(())
    }

    /// The caller side of the media authority, shared by the provider
    /// original and the imported-custody retrieval door: the mount's live
    /// digest, approval at that digest, the re-extracted media package and
    /// the active owned context. Runs under the held runtime snapshot and
    /// release lock, before any byte is read and again before every send.
    fn caller_runtime_current(
        &self,
        ctx: &ToolContext,
        verb: &str,
        (bundle, files): (&Value, &BTreeMap<String, String>),
    ) -> Result<()> {
        let context_id = ctx
            .context_id
            .as_deref()
            .ok_or_else(|| Error::rejected(format!("{verb} needs a mounted active context")))?;
        let live_digest = required_str(bundle, "digest")?;
        if live_digest != ctx.digest {
            return Err(Error::rejected(format!(
                "installation digest changed since mount — {verb} refused",
            )));
        }
        let status = self
            .store
            .app_capability_status(&ctx.install_id, live_digest)?;
        if status["state"].as_str() != Some("approved") {
            return Err(Error::rejected(
                "installation is not approved at its current digest",
            ));
        }
        let pkg = app_screen_pkg::extract(files, &ctx.tag)?;
        if !pkg.may.iter().any(|m| m == app_screen_decl::MAY_MEDIA_READ) {
            return Err(Error::rejected(
                "screen does not declare media.read — the media surface \
                 is refused to this mount",
            ));
        }
        if pkg.host_contract.as_deref() != Some(app_screen_decl::HOST_CONTRACT_MEDIA) {
            return Err(Error::rejected(format!(
                "{verb} requires the screen-media.v1 host contract",
            )));
        }
        let (_, proof) = self.store.app_context_proof(&ctx.install_id, context_id)?;
        if proof.install_id != ctx.install_id {
            return Err(Error::rejected(format!(
                "{verb} context belongs to another installation",
            )));
        }
        Ok(())
    }

    /// The caller side of the original authority for sessions whose proof is
    /// local. Live public authority HTTP is refused here so it cannot run
    /// under the caller's PM, custody or release guards.
    fn original_mount_current(
        &self,
        token: &str,
        key: &str,
        origin: Origin,
        action_token: &str,
        expected: &ToolContext,
    ) -> Result<()> {
        if self.live_public_original(origin) {
            return Err(Error::internal(
                "media original public authority must be refreshed outside runtime guards",
            ));
        }
        let verb = "media original";
        let (session, view) = self.tool_session(token, key, origin).ok_or_else(|| {
            Error::rejected(format!(
                "{verb} session ended during retrieval \u{2014} sign in again"
            ))
        })?;
        if origin == Origin::Public {
            let operator = view
                .user
                .as_ref()
                .is_some_and(crate::operator_auth::BoardUser::is_operator);
            if !operator {
                return Err(Error::rejected(format!(
                    "{verb} needs an operator-role public session",
                )));
            }
        }
        let ctx = self.tool_context_proven(action_token, &session)?;
        self.original_mount_matches(&ctx, expected)
    }

    fn live_public_original(&self, origin: Origin) -> bool {
        origin == Origin::Public
            && matches!(
                self.auth.membership_mode,
                crate::daemon::public_membership::MembershipMode::Native(_)
                    | crate::daemon::public_membership::MembershipMode::Dedicated(_)
            )
    }

    /// `None` unless this is a public session backed by live platform authority.
    /// The lookup finishes before the caller takes guards.
    fn original_public_proof(
        &self,
        token: &str,
        origin: Origin,
        action_token: &str,
        expected: &ToolContext,
    ) -> Result<Option<OriginalPublicProof>> {
        if !self.live_public_original(origin) {
            return Ok(None);
        }
        self.original_public_fresh(token, action_token, expected)
            .map(Some)
    }

    fn original_public_fresh(
        &self,
        token: &str,
        action_token: &str,
        expected: &ToolContext,
    ) -> Result<OriginalPublicProof> {
        let verb = "media original";
        let crate::daemon::public_membership::Authority::Granted {
            sub,
            role,
            hash,
            realm,
            view,
            ..
        } = self.current_public_session(token)?
        else {
            return Err(Error::rejected(format!(
                "{verb} session ended during retrieval \u{2014} sign in again"
            )));
        };
        if !role.is_operator()
            || !view
                .user
                .as_ref()
                .is_some_and(crate::operator_auth::BoardUser::is_operator)
        {
            return Err(Error::rejected(format!(
                "{verb} needs an operator-role public session",
            )));
        }
        let ctx = self.tool_context_proven(action_token, &hash)?;
        self.original_mount_matches(&ctx, expected)?;
        Ok(OriginalPublicProof {
            hash,
            sub,
            realm,
            operator: true,
            ctx,
        })
    }

    /// Re-check the exact fresh platform decision under guards already held.
    /// Local row, realm, mount and approval only. No second membership lookup.
    fn original_public_pinned(
        &self,
        proof: &OriginalPublicProof,
        token: &str,
        action_token: &str,
        expected: &ToolContext,
    ) -> Result<()> {
        let verb = "media original";
        if !self.public_session_still(
            token,
            &proof.hash,
            &proof.sub,
            &proof.realm,
            proof.operator,
        )? {
            return Err(Error::rejected(format!(
                "{verb} session ended during retrieval \u{2014} sign in again"
            )));
        }
        let ctx = self.original_context_local(action_token, &proof.hash)?;
        if ctx.session != proof.ctx.session
            || ctx.install_id != proof.ctx.install_id
            || ctx.context_id != proof.ctx.context_id
            || ctx.digest != proof.ctx.digest
            || ctx.tag != proof.ctx.tag
            || ctx.generation != proof.ctx.generation
            || ctx.mount != proof.ctx.mount
            || ctx.approval_epoch != proof.ctx.approval_epoch
        {
            return Err(Error::rejected(format!(
                "{verb} mount moved during retrieval \u{2014} refused",
            )));
        }
        self.original_mount_matches(&ctx, expected)
    }

    fn original_authority_under_guards(
        &self,
        token: &str,
        key: &str,
        origin: Origin,
        action_token: &str,
        expected: &ToolContext,
        proof: Option<&OriginalPublicProof>,
    ) -> Result<()> {
        if let Some(proof) = proof {
            self.original_public_pinned(proof, token, action_token, expected)
        } else {
            self.original_mount_current(token, key, origin, action_token, expected)
        }
    }

    fn original_mount_matches(&self, ctx: &ToolContext, expected: &ToolContext) -> Result<()> {
        let verb = "media original";
        let context_id = ctx
            .context_id
            .as_deref()
            .ok_or_else(|| Error::rejected(format!("{verb} needs a mounted active context")))?;
        if ctx.install_id != expected.install_id
            || ctx.digest != expected.digest
            || ctx.tag != expected.tag
            || ctx.context_id != expected.context_id
        {
            return Err(Error::rejected(format!(
                "{verb} mount moved during retrieval \u{2014} refused",
            )));
        }
        let (_, proof) = self.store.app_context_proof(&ctx.install_id, context_id)?;
        if proof.install_id != ctx.install_id {
            return Err(Error::rejected(format!(
                "{verb} context belongs to another installation",
            )));
        }
        Ok(())
    }

    /// The local half of `tool_context_proven`. Central `public_row_hash`
    /// membership stays in the unlocked fresh proof.
    fn original_context_local(&self, token: &str, session_hash: &str) -> Result<ToolContext> {
        if token.len() != 64
            || !token
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(Error::rejected("invalid tool action context"));
        }
        let ctx = {
            let map = self
                .app_screen
                .tool_contexts
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            map.get(token)
                .cloned()
                .ok_or_else(|| Error::rejected("tool action context is stale or unknown"))?
        };
        if Instant::now().duration_since(ctx.issued) >= TOOL_CTX_TTL {
            let mut map = self
                .app_screen
                .tool_contexts
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            map.remove(token);
            return Err(Error::rejected("tool action context expired"));
        }
        if ctx.session != session_hash {
            return Err(Error::rejected(
                "tool action context does not belong to this session",
            ));
        }
        if ctx.mount.is_none() {
            return Err(Error::rejected(
                "tool action context has no live mount \u{2014} the screen is not consumed",
            ));
        }
        let status = self
            .store
            .app_capability_status(&ctx.install_id, &ctx.digest)?;
        if status["state"].as_str() != Some("approved") {
            return Err(Error::rejected(
                "installation is not approved at its current digest",
            ));
        }
        if status["epoch"].as_i64() != Some(ctx.approval_epoch) {
            return Err(Error::rejected(
                "installation was re-approved or revoked since mount \u{2014} tool call refused",
            ));
        }
        Ok(ctx)
    }

    fn original_bytes_current(
        &self,
        pm: &crate::issue::Pm,
        ctx: &ToolContext,
        proven: &crate::store::app_media::MediaOriginalProof,
        session: OriginalSession<'_>,
        fetched: OriginalFetched<'_>,
    ) -> Result<(Value, Vec<u8>)> {
        workspace::with_runtime_snapshot_pair(
            pm,
            &ctx.install_id,
            proven.install_id(),
            |caller, producer| {
                let _custody = self
                    .platform_custody_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let _release = self
                    .app_screen
                    .app_release_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                self.original_runtime_current(ctx, proven, caller, producer)?;
                self.original_authority_under_guards(
                    session.token,
                    session.key,
                    session.origin,
                    session.action_token,
                    ctx,
                    session.proof,
                )?;
                if let Some(expected) = fetched.account_source {
                    let current =
                        crate::platform::account_media::current_identity(&proven.proof().config)
                            .map_err(Error::rejected)?;
                    if expected != &current {
                        return Err(Error::rejected(
                            "media original account source changed during retrieval",
                        ));
                    }
                }
                crate::platform::refuse_leak(
                    "media original",
                    &fetched.descriptor.to_string(),
                    fetched.credential,
                )?;
                Ok((
                    json!({
                        "transfer": "app-media-original/1", "asset_id": fetched.asset_id,
                        "media_type": fetched.media_type, "bytes": fetched.bytes.len() as u64,
                        "sha256": format!("sha256:{:x}", Sha256::digest(&fetched.bytes)),
                    }),
                    fetched.bytes,
                ))
            },
        )
    }
}

struct OriginalSession<'a> {
    token: &'a str,
    key: &'a str,
    origin: Origin,
    action_token: &'a str,
    proof: Option<&'a OriginalPublicProof>,
}

struct OriginalFetched<'a> {
    asset_id: &'a str,
    media_type: String,
    bytes: Vec<u8>,
    credential: &'a [u8],
    descriptor: &'a Value,
    account_source: Option<&'a crate::remote_cli::AccountImageIdentity>,
}

struct OriginalPublicProof {
    hash: String,
    sub: String,
    realm: crate::operator_auth::PublicRealm,
    operator: bool,
    ctx: ToolContext,
}

/// The original transfer's write-time authority. Each nonblocking send
/// runs under `with_current`, which re-proves the original authority
/// under the held guards before the write: runtime snapshot,
/// `platform_custody_lock` and `app_release_lock` (pm → custody → release),
/// the producing binding, approvals and active context, then the caller's
/// live session and consumed mount. Live public authority is
/// refreshed before those guards and pinned locally inside them. The write
/// itself is one nonblocking send inside the guards. No guard is held
/// across a `WouldBlock` wait, so a revoke serializes with a single send.
/// What backs the bytes one original delivery is sending: a provider
/// original with its run-frozen proof, or imported workspace custody with
/// no producing run.
/// The relayed session material one original request carries. Grouped so
/// the delivery paths stay readable and inside the argument bound.
pub(in crate::daemon) struct OriginalRequest<'a> {
    pub token: &'a str,
    pub key: &'a str,
    pub origin: Origin,
    pub action_token: &'a str,
}

#[derive(Clone, Copy)]
pub(in crate::daemon) enum OriginalAuthority<'a> {
    Provider(&'a crate::store::app_media::MediaOriginalProof),
    /// Workspace custody: no producing run and no install binding, so
    /// nothing beyond the caller's own mount authority is re-proved.
    Imported,
}

pub(in crate::daemon) struct OriginalDelivery<'a> {
    pub(super) shared: &'a Shared,
    pub(super) pm: &'a crate::issue::Pm,
    pub(super) action_token: &'a str,
    pub(super) token: &'a str,
    pub(super) key: &'a str,
    pub(super) origin: Origin,
    pub(super) authority: OriginalAuthority<'a>,
    pub(super) account_source: Option<crate::remote_cli::AccountImageIdentity>,
    pub(super) expected: ToolContext,
}

impl OriginalDelivery<'_> {
    pub(in crate::daemon) fn with_current<T>(&self, send: impl FnOnce() -> T) -> Result<T> {
        let proof = self.shared.original_public_proof(
            self.token,
            self.origin,
            self.action_token,
            &self.expected,
        )?;
        match self.authority {
            OriginalAuthority::Provider(proven) => workspace::with_runtime_snapshot_pair(
                self.pm,
                &self.expected.install_id,
                proven.install_id(),
                |caller, producer| {
                    let _custody = self
                        .shared
                        .platform_custody_lock
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let _release = self
                        .shared
                        .app_screen
                        .app_release_lock
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    self.shared.original_runtime_current(
                        &self.expected,
                        proven,
                        caller,
                        producer,
                    )?;
                    self.finish(proof.as_ref(), Some(proven), send)
                },
            ),
            // Imported bytes: no producing run to re-prove, and the
            // importing installation's removal must not revoke workspace
            // custody — the caller's own mount is the whole authority.
            OriginalAuthority::Imported { .. } => workspace::with_runtime_snapshot(
                self.pm,
                &self.expected.install_id,
                |bundle, files| {
                    let _custody = self
                        .shared
                        .platform_custody_lock
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let _release = self
                        .shared
                        .app_screen
                        .app_release_lock
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    self.shared.caller_runtime_current(
                        &self.expected,
                        "media original",
                        (bundle, files),
                    )?;
                    self.finish(proof.as_ref(), None, send)
                },
            ),
        }
    }

    /// The checks both doors share once the runtime snapshot and the
    /// release/custody guards are held: the relayed mount proof, the live
    /// operator session, the pinned tool context and its lifetime.
    fn finish<T>(
        &self,
        proof: Option<&OriginalPublicProof>,
        proven: Option<&crate::store::app_media::MediaOriginalProof>,
        send: impl FnOnce() -> T,
    ) -> Result<T> {
        let refused = || Error::rejected("media original authority ended — delivery refused");
        self.shared.original_authority_under_guards(
            self.token,
            self.key,
            self.origin,
            self.action_token,
            &self.expected,
            proof,
        )?;
        if let Some(expected) = &self.account_source {
            let proven = proven.ok_or_else(refused)?;
            let current = crate::platform::account_media::current_identity(&proven.proof().config)
                .map_err(Error::rejected)?;
            if &current != expected {
                return Err(refused());
            }
        }
        let mut auth = self.shared.operator_auth();
        if !auth.live_hash(&self.expected.session, self.shared.operator_now())? {
            return Err(refused());
        }
        let map = self
            .shared
            .app_screen
            .tool_contexts
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let ctx = map.get(self.action_token).ok_or_else(refused)?;
        let e = &self.expected;
        let same_mount = ctx.session == e.session
            && ctx.install_id == e.install_id
            && ctx.context_id == e.context_id
            && ctx.digest == e.digest
            && ctx.tag == e.tag
            && ctx.generation == e.generation
            && ctx.mount.is_some()
            && ctx.mount == e.mount;
        if !same_mount || Instant::now().duration_since(ctx.issued) >= TOOL_CTX_TTL {
            return Err(refused());
        }
        Ok(send())
    }
}
