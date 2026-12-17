use super::*;

pub fn register_with_deployment_pin(
    opts: &mut impl super::super::PlatformRegistry,
    base: &str,
    deployment_pin: Option<&str>,
) -> Result<()> {
    opts.platforms_mut().insert(
        PLATFORM.into(),
        std::sync::Arc::new(AgenticosExternalAdapter::with_deployment_pin(
            base,
            deployment_pin,
        )?),
    );
    Ok(())
}

/// Trusted hosted metadata alone admits the credentialless media door.
/// Otherwise external access remains opt-in per daemon. Caller URL settings
/// and conflicting pre-registration cannot replace a hosted transport.
pub fn attach(opts: &mut impl super::super::PlatformComposition) -> Result<()> {
    let opts = &mut opts.attach_view();
    super::super::account_media::attach(opts)?;
    if opts.provider_deployments.is_none() {
        *opts.provider_deployments = super::super::deployments::load()?;
    }
    // Cache the validated metadata so all composition readers share it.
    if let Some(admission) = opts
        .provider_deployments
        .as_ref()
        .and_then(|value| value.hosted_media())
    {
        if std::env::var_os("CADENCE_AGENTICOS_EXTERNAL_URL").is_some() {
            return Err(Error::rejected(
                "hosted media conflicts with external URL composition",
            ));
        }
        let adapter = AgenticosExternalAdapter::hosted_media(admission)?;
        if let Some(existing) = opts.platforms.get(PLATFORM) {
            if existing.connection_registration() != adapter.connection_registration() {
                return Err(Error::rejected(
                    "hosted media conflicts with registered provider transport",
                ));
            }
        } else {
            opts.platforms
                .insert(PLATFORM.into(), std::sync::Arc::new(adapter));
        }
        return Ok(());
    }
    if opts.platforms.contains_key(PLATFORM) {
        return Ok(());
    }
    let Ok(base) = std::env::var("CADENCE_AGENTICOS_EXTERNAL_URL") else {
        return Ok(());
    };
    let base = valid_base(&base)?;
    let pin = opts
        .provider_deployments
        .as_ref()
        .and_then(|value| value.pin(PLATFORM, &base));
    register_with_deployment_pin(opts.platforms, &base, pin)
}

impl PlatformAdapter for AgenticosExternalAdapter {
    /// `execute` refuses: every tool here needs a scoped app-run
    /// capability, never a plain `platform_call`.
    fn direct_call(&self, _tool: &str) -> bool {
        false
    }

    fn quote_reference_app_capability(
        &self,
        credential: &[u8],
        binding: &Value,
    ) -> std::result::Result<AppCapabilityQuote, String> {
        if binding["config"]["mapping"]["capability"] == "media.generate" {
            return self.quote_reference_image(credential, binding);
        }
        self.quote_app_capability(credential, binding)
    }

    fn quote_app_capability(
        &self,
        credential: &[u8],
        binding: &Value,
    ) -> std::result::Result<AppCapabilityQuote, String> {
        if binding["config"]["mapping"]["capability"] == "media.generate" {
            return self.quote_image(credential, binding);
        }
        let (total, revision) = self.quote_fixed(credential, binding)?;
        Ok(AppCapabilityQuote {
            schema: 1,
            currency: "USD".into(),
            unit_price_micros: total,
            units: 1,
            total_price_micros: total,
            price_revision: revision,
        })
    }

    fn execute_app_capability(
        &self,
        credential: &[u8],
        authority: &Value,
        input: &Value,
        idempotency_key: &str,
    ) -> std::result::Result<AppCapabilityOutput, String> {
        self.execute_app_capability_outcome(credential, authority, input, idempotency_key)
            .map_err(|error| error.to_string())
    }

    fn execute_app_capability_outcome(
        &self,
        credential: &[u8],
        authority: &Value,
        input: &Value,
        idempotency_key: &str,
    ) -> std::result::Result<AppCapabilityOutput, AppCapabilityError> {
        // The slot name is the app's own choice (Social Content calls its
        // text slot `writer`); the frozen binding's capability is what the
        // operator bound and what each adapter re-validates.
        match authority["binding"]["config"]["mapping"]["capability"].as_str() {
            Some("social.read") => Ok(AppCapabilityOutput {
                result: self.call_source(credential, authority, input, idempotency_key)?,
                asset: None,
            }),
            Some("media.generate") => {
                self.call_image(credential, authority, input, idempotency_key)
            }
            Some("text.generate") => self.call_text(credential, authority, input, idempotency_key),
            _ => Err(AppCapabilityError::Refused(
                "AgenticOS capability slot has no reviewed execution adapter".into(),
            )),
        }
    }

    fn execute_app_image(
        &self,
        credential: &[u8],
        authority: &Value,
        input: &Value,
        idempotency_key: &str,
    ) -> std::result::Result<AppCapabilityOutput, ImageFailure> {
        if authority["binding"]["config"]["mapping"]["capability"] != "media.generate" {
            return Err(ImageFailure::refused(
                ImageReason::NotApproved,
                "AgenticOS capability slot has no reviewed image adapter",
            ));
        }
        self.call_image_coded(credential, authority, input, idempotency_key)
    }

    /// CAD-1365: read-only retrieval of the verified retained original
    /// behind a stored `original_artifact` receipt. The frozen binding
    /// config must still authorize the reviewed image action on the
    /// recorded account; the fetch is the shared bounded artifact GET —
    /// never a submit, poll, billing, claim, enrollment or signed URL —
    /// and the returned bytes are re-proven byte-for-byte, digest and
    /// image safety against the stored descriptor.
    fn read_app_media_original(
        &self,
        credential: &[u8],
        config: &Value,
        descriptor: &Value,
    ) -> std::result::Result<(String, Vec<u8>), String> {
        if !self.image_approved() {
            return Err("original media retrieval has not been approved by this deployment".into());
        }
        let mapping = &config["mapping"];
        if config["provider"] != self.image_provider()
            || config["account"].as_str().is_none_or(str::is_empty)
            || config["connection_id"].as_str().is_none_or(str::is_empty)
            || mapping["capability"] != "media.generate"
            || mapping["version"] != 1
            || mapping["action"] != "generate_image"
            || mapping["resource_kind"] != "connection_account"
            || mapping["effect"] != "draft"
            || mapping["tool"] != IMAGE_TOOL
        {
            return Err("frozen binding does not authorize original media retrieval".into());
        }
        let (reference, sha256, bytes, media_type) = Self::checked_original_descriptor(descriptor)?;
        let token = self.lease_token(credential, config)?;
        let (served_type, original) = self
            .fetch_media_artifact(token, &reference, &sha256, Some(bytes))
            .map_err(|failure| {
                format!(
                    "AgenticOS original artifact retrieval failed ({})",
                    failure.reason.code()
                )
            })?;
        if served_type != media_type {
            return Err("AgenticOS original artifact media type differs from its receipt".into());
        }
        Ok((served_type.to_string(), original))
    }

    fn table(&self) -> &ToolTable {
        &self.table
    }

    fn connection_descriptor(&self) -> Option<ProviderDescriptor> {
        let mut descriptor = ProviderDescriptor {
            schema: 1,
            provider: PLATFORM.into(),
            revision: "agenticos-external-connections/1".into(),
            enrollment_shapes: vec!["token".into()],
            builtin_accounts: vec![],
            capabilities: vec![
                CapabilityDescriptor {
                    id: "social.read".into(),
                    version: 1,
                    tools: vec![POSTS_TOOL.into()],
                    scopes: vec!["provider.read".into()],
                    effect: "read".into(),
                    semantics: CapabilitySemantics::MetadataRead,
                },
                CapabilityDescriptor {
                    id: "media.generate".into(),
                    version: 1,
                    tools: vec![IMAGE_TOOL.into()],
                    scopes: vec!["provider.draft".into()],
                    effect: "draft".into(),
                    semantics: CapabilitySemantics::PreviewOnly,
                },
            ],
            action_mappings: vec![
                BoundActionMapping {
                    capability: "social.read".into(),
                    version: 1,
                    action: "list_posts".into(),
                    resource_kind: "connection_account".into(),
                    tool: POSTS_TOOL.into(),
                    scopes: vec!["provider.read".into()],
                    effect: "read".into(),
                    semantics: CapabilitySemantics::MetadataRead,
                    input_contract: "social.posts.query@1".into(),
                    output_contract: "social.posts.receipt@1".into(),
                },
                BoundActionMapping {
                    capability: "media.generate".into(),
                    version: 1,
                    action: "generate_image".into(),
                    resource_kind: "connection_account".into(),
                    tool: IMAGE_TOOL.into(),
                    scopes: vec!["provider.draft".into()],
                    effect: "draft".into(),
                    semantics: CapabilitySemantics::PreviewOnly,
                    input_contract: "media.image.prompt@1".into(),
                    output_contract: "media.image.asset@1".into(),
                },
            ],
        };
        if self.deployment_pin.as_deref() == Some(TEXT_MANIFEST_PIN) {
            descriptor.capabilities.push(CapabilityDescriptor {
                id: "text.generate".into(),
                version: 1,
                tools: vec![TEXT_TOOL.into()],
                scopes: vec!["provider.draft".into()],
                effect: "draft".into(),
                semantics: CapabilitySemantics::PreviewOnly,
            });
            descriptor.action_mappings.push(BoundActionMapping {
                capability: "text.generate".into(),
                version: 1,
                action: "generate_text".into(),
                resource_kind: "connection_account".into(),
                tool: TEXT_TOOL.into(),
                scopes: vec!["provider.draft".into()],
                effect: "draft".into(),
                semantics: CapabilitySemantics::PreviewOnly,
                input_contract: "text.generate.input@1".into(),
                output_contract: "text.generate.result@1".into(),
            });
        }
        if self.transport == Transport::HostedMediaLease {
            // CAD-1060: the same lease door also serves the source read, so
            // the revision moves and every media-only hosted binding stales.
            descriptor.revision = "agenticos-hosted-connections/2".into();
            descriptor.enrollment_shapes.clear();
            descriptor.builtin_accounts = vec!["hosted".into()];
        }
        Some(descriptor)
    }

    fn app_credentialless_account(&self, account: &str) -> bool {
        self.transport == Transport::HostedMediaLease && account == "hosted"
    }

    fn connection_registration(&self) -> Option<String> {
        if self.transport == Transport::HostedMediaLease {
            return Some(super::super::connections::registration_digest(&format!(
                "{PLATFORM}:hosted-media-lease@1:{}:{:?}:{}",
                self.base,
                self.deployment_pin,
                serde_json::to_string(&self.connection_descriptor()).expect("reviewed descriptor")
            )));
        }
        Some(super::super::connections::registration_digest(&format!(
            "{PLATFORM}:{}:{:?}",
            self.base, self.deployment_pin
        )))
    }

    fn reported_manifest_version(&self) -> Option<String> {
        self.deployment_pin.clone()
    }

    fn preview(&self, account: &str, tool: &str, _input: &Value) -> String {
        format!("AgenticOS external provider {tool} for bound account {account}")
    }

    fn execute(
        &self,
        _credential: &[u8],
        _tool: &str,
        _input: &Value,
        _idempotency_key: &str,
        _expected_hash: Option<&str>,
    ) -> std::result::Result<Value, String> {
        Err("AgenticOS external tools require a scoped app-run capability".into())
    }

    fn read_back(&self, _tool: &str, _input: &Value) -> Verified {
        Verified::Unknown
    }
    fn source_hash(&self, _agent: &str, _source: &str) -> Option<String> {
        None
    }
}
