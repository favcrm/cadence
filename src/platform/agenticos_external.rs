//! The AgenticOS external provider door, separate from its hosted publisher.
//! Only app-run capability authority may execute these fixed, reviewed tools.
//! External tokens stay in custody; the upstream door derives their company.
//! Trusted hosted media and source reads (CAD-868, CAD-1060) instead use the
//! fixed lease-owned door with no bearer; the Worker derives the company.
mod adapter_impl;
#[doc(hidden)]
pub mod image;
pub mod media_import;
pub mod publish;
pub mod publish_sender;
mod source;
mod validation;
pub use adapter_impl::{attach, register_with_deployment_pin};
pub(crate) use validation::valid_base;
use validation::*;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::contract_fixture::{ToolTable, Verified};
use crate::error::{Error, Result};
use crate::platform::adapter::PlatformAdapter;
use crate::platform::connections::{
    BoundActionMapping, CapabilityDescriptor, CapabilitySemantics, ProviderDescriptor,
};
use crate::platform::{
    AppCapabilityAsset, AppCapabilityError, AppCapabilityOutput, AppCapabilityQuote,
};
use crate::platform::{ImageFailure, ImageReason};
use image::{fit_to_custody, image_checked, image_prompt, ImageFault, ASSET_LIMIT, FETCH_LIMIT};

pub use crate::store::platform_contract::AGENTICOS_EXTERNAL_PLATFORM as PLATFORM;
pub const MANIFEST_PIN: &str = "agenticos-external-provider-tools@3";
pub(crate) const TEXT_MANIFEST_PIN: &str = "agenticos-external-provider-tools@4";
/// CAD-1096: the generic workspace-visible source tool (AOS-140). The raw
/// provider slug stays hidden from workspaces (AOS-103).
const POSTS_TOOL: &str = "read_instagram_posts";
/// Matches the contract default and the Library page; the contract maximum is 24.
const POSTS_COUNT: u32 = 12;
const IMAGE_TOOL: &str = "generate_image";
const TEXT_TOOL: &str = "generate_text";
/// The only model the image slot may run; the price read and every job must
/// echo it back.
const IMAGE_MODEL: &str = "openai/gpt-image-2.5";
/// The reviewed image model a native price card may name. It is the same
/// constant the price read and every submit must echo.
pub fn reviewed_image_model() -> &'static str {
    IMAGE_MODEL
}
const CALL_PATH: &str = "/v1/runtime/tools/call";
const MEDIA_PRICE_PATH: &str = "/v1/runtime/media/price/image";
const MEDIA_SUBMIT_PATH: &str = "/v1/runtime/media/image";
const MEDIA_JOBS_PATH: &str = "/v1/runtime/media/jobs/";
const MEDIA_ARTIFACTS_PATH: &str = "/v1/runtime/media/artifacts/";
const RESPONSE_CAP: u64 = 1024 * 1024;
/// Media job/price envelopes stay JSON-small.
const MEDIA_BODY_CAP: u64 = 64 * 1024;
/// The AgenticOS job read's own poll floor.
const MEDIA_POLL_INTERVAL: Duration = Duration::from_secs(10);
/// Bounded well inside the 700s worker→daemon RPC frame timeout
/// (`client::rpc`), so a stuck job answers the caller instead of hanging it.
const MEDIA_POLL_DEADLINE: Duration = Duration::from_secs(120);
/// The artifact download may be up to 10 MiB; the JSON calls keep 15 s.
const ARTIFACT_TIMEOUT: Duration = Duration::from_secs(60);
const MEDIA_UNCERTAIN_SUBMIT: &str = "AgenticOS image submit outcome is uncertain";

/// The exact prompt an image job submits; frozen on the job at admission.
pub fn frozen_image_prompt(
    authority: &Value,
    input: &Value,
) -> std::result::Result<String, String> {
    match authority["binding"]["config"]["provider"].as_str() {
        Some(PLATFORM) => image_prompt(authority, input),
        Some(super::account_media::PLATFORM) => {
            image::image_prompt_for(authority, input, super::account_media::PLATFORM)
        }
        _ => Err("frozen image binding names an unreviewed provider".into()),
    }
}

pub fn image_plan_preflight(
    inputs: &BTreeMap<String, String>,
    manual: bool,
) -> std::result::Result<(), String> {
    image::image_plan_preflight(inputs, manual)
}

const TABLE_JSON: &str = r#"{
    "platform":"agenticos_external",
    "manifest_version":"agenticos-external-provider-tools@3",
    "tools":[
        {"tool":"read_instagram_posts","effect":"read","scopes":["provider.read"],"label":"Read public Instagram profile posts"},
        {"tool":"generate_image","effect":"draft","scopes":["provider.draft"],"label":"Generate an image draft"}
    ]
}"#;
const TABLE_JSON_V4: &str = r#"{
    "platform":"agenticos_external",
    "manifest_version":"agenticos-external-provider-tools@4",
    "tools":[
        {"tool":"read_instagram_posts","effect":"read","scopes":["provider.read"],"label":"Read public Instagram profile posts"},
        {"tool":"generate_image","effect":"draft","scopes":["provider.draft"],"label":"Generate an image draft"},
        {"tool":"generate_text","effect":"draft","scopes":["provider.draft"],"label":"Generate a text draft"}
    ]
}"#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Transport {
    ExternalBearer,
    HostedMediaLease,
    AccountImage,
}

pub struct AgenticosExternalAdapter {
    table: ToolTable,
    transport: Transport,
    account_identity: Option<crate::remote_cli::AccountImageIdentity>,
    #[cfg(all(debug_assertions, feature = "test-seam"))]
    #[doc(hidden)]
    pub base: String,
    #[cfg(not(all(debug_assertions, feature = "test-seam")))]
    base: String,
    deployment_pin: Option<String>,
    http: ureq::Agent,
    #[cfg(feature = "test-seam")]
    test_poll_interval: Option<Duration>,
    #[cfg(feature = "test-seam")]
    test_poll_deadline: Option<Duration>,
}

impl AgenticosExternalAdapter {
    /// The pin is an image-owner assertion about this exact deployed origin,
    /// never a claim made by an app, connection credential or HTTP response.
    pub fn with_deployment_pin(base: &str, deployment_pin: Option<&str>) -> Result<Self> {
        Self::new(valid_base(base)?, deployment_pin, Transport::ExternalBearer)
    }

    #[cfg(all(debug_assertions, feature = "test-seam"))]
    #[doc(hidden)]
    pub fn hosted_media(admission: super::deployments::HostedMediaAdmission) -> Result<Self> {
        Self::new(
            "http://api.internal".into(),
            Some(admission.pin()),
            Transport::HostedMediaLease,
        )
    }

    #[cfg(not(all(debug_assertions, feature = "test-seam")))]
    pub(crate) fn hosted_media(
        admission: super::deployments::HostedMediaAdmission,
    ) -> Result<Self> {
        Self::new(
            "http://api.internal".into(),
            Some(admission.pin()),
            Transport::HostedMediaLease,
        )
    }

    fn new(base: String, deployment_pin: Option<&str>, transport: Transport) -> Result<Self> {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .http_status_as_error(false)
            .max_redirects(0)
            .build();
        let table_json = if deployment_pin == Some(TEXT_MANIFEST_PIN) {
            TABLE_JSON_V4
        } else {
            TABLE_JSON
        };
        let table = ToolTable::from_json(&serde_json::from_str(table_json).expect("table JSON"))
            .expect("reviewed tool table");
        let adapter = Self {
            table,
            transport,
            account_identity: None,
            base,
            deployment_pin: deployment_pin.map(str::to_owned),
            http: ureq::Agent::new_with_config(config),
            #[cfg(feature = "test-seam")]
            test_poll_interval: None,
            #[cfg(feature = "test-seam")]
            test_poll_deadline: None,
        };
        adapter
            .connection_descriptor()
            .expect("descriptor")
            .validate(&adapter.table)?;
        Ok(adapter)
    }

    /// Resolve the currently enrolled account before freezing its image
    /// transport and lineage together.
    pub fn checked_account_image(
        config: &Value,
    ) -> Result<(Self, crate::remote_cli::AccountImageIdentity)> {
        if config["provider"].as_str() != Some(super::account_media::PLATFORM) {
            return Err(Error::rejected("account image provider is absent"));
        }
        let identity = super::account_media::current_identity(config).map_err(Error::rejected)?;
        let adapter = Self::account_image(identity.clone())?;
        Ok((adapter, identity))
    }

    /// The normal-login adapter reuses only the reviewed image protocol.
    pub(crate) fn account_image(identity: crate::remote_cli::AccountImageIdentity) -> Result<Self> {
        let mut adapter = Self::new(identity.audience.clone(), None, Transport::ExternalBearer)?;
        adapter.transport = Transport::AccountImage;
        adapter.account_identity = Some(identity);
        Ok(adapter)
    }

    fn image_provider(&self) -> &str {
        if self.transport == Transport::AccountImage {
            super::account_media::PLATFORM
        } else {
            PLATFORM
        }
    }

    fn image_approved(&self) -> bool {
        self.transport == Transport::AccountImage
            || matches!(
                self.deployment_pin.as_deref(),
                Some(MANIFEST_PIN | TEXT_MANIFEST_PIN)
            )
    }

    fn image_json(
        &self,
        token: Option<&str>,
        operation: crate::remote_cli::AccountImageOperation,
    ) -> std::result::Result<(u16, Value), String> {
        use crate::remote_cli::AccountImageOperation as Op;
        if let Some(identity) = &self.account_identity {
            let response = crate::remote_cli::account_image_request(identity, operation, 20)
                .map_err(|_| {
                    "saved account image operation refused or could not be confirmed".to_owned()
                })?;
            return Ok((
                response.status,
                response.body.ok_or("account image response was not JSON")?,
            ));
        }
        match operation {
            Op::Quote => self.get_media(
                &format!("{}{MEDIA_PRICE_PATH}", self.base),
                token,
                MEDIA_BODY_CAP,
                "AgenticOS media price read could not reach the service",
            ),
            Op::QuoteReference => self.get_media(
                &format!("{}{MEDIA_PRICE_PATH}?variant=image-to-image", self.base),
                token,
                MEDIA_BODY_CAP,
                "AgenticOS media price read could not reach the service",
            ),
            Op::Job { job_id } => self.get_media(
                &format!("{}{MEDIA_JOBS_PATH}{job_id}", self.base),
                token,
                MEDIA_BODY_CAP,
                "AgenticOS image job read failed",
            ),
            Op::Submit {
                input,
                idempotency_key,
            } => {
                let mut response = authorized(
                    self.http.post(format!("{}{MEDIA_SUBMIT_PATH}", self.base)),
                    token,
                )
                .header("idempotency-key", &idempotency_key)
                .send_json(input)
                .map_err(|_| MEDIA_UNCERTAIN_SUBMIT.to_owned())?;
                let status = response.status().as_u16();
                let bytes = response
                    .body_mut()
                    .with_config()
                    .limit(RESPONSE_CAP)
                    .read_to_vec()
                    .map_err(|_| MEDIA_UNCERTAIN_SUBMIT.to_owned())?;
                let envelope = serde_json::from_slice(&bytes)
                    .map_err(|_| MEDIA_UNCERTAIN_SUBMIT.to_owned())?;
                Ok((status, envelope))
            }
            _ => Err("not a JSON image operation".into()),
        }
    }

    fn poll_interval(&self) -> Duration {
        #[cfg(feature = "test-seam")]
        if let Some(interval) = self
            .test_poll_interval
            .or_else(|| test_env_ms("CADENCE_TEST_MEDIA_POLL_MS"))
        {
            return interval;
        }
        MEDIA_POLL_INTERVAL
    }

    fn poll_deadline(&self) -> Duration {
        #[cfg(feature = "test-seam")]
        if let Some(deadline) = self
            .test_poll_deadline
            .or_else(|| test_env_ms("CADENCE_TEST_MEDIA_DEADLINE_MS"))
        {
            return deadline;
        }
        MEDIA_POLL_DEADLINE
    }

    /// Hosted custody is empty and the bound account is actually builtin.
    /// This runs before every quote, call, price and submit request,
    /// independent of the broker.
    fn lease_token<'a>(
        &self,
        credential: &'a [u8],
        config: &Value,
    ) -> std::result::Result<Option<&'a str>, String> {
        match self.transport {
            Transport::ExternalBearer => bearer_token(credential).map(Some),
            Transport::AccountImage => {
                let identity = self
                    .account_identity
                    .as_ref()
                    .ok_or("account image identity unavailable")?;
                if !credential.is_empty()
                    || config["provider"] != super::account_media::PLATFORM
                    || config["connection_kind"] != "builtin"
                    || config["account"] != super::account_media::account_handle(identity)
                {
                    return Err(
                        "account image requires its exact credentialless saved-login identity"
                            .into(),
                    );
                }
                Ok(None)
            }
            Transport::HostedMediaLease => {
                if !credential.is_empty()
                    || config["account"] != "hosted"
                    || config["connection_kind"] != "builtin"
                {
                    return Err(
                        "hosted lease requires the credentialless builtin hosted account".into(),
                    );
                }
                Ok(None)
            }
        }
    }

    /// Media GET with the response capped and no
    /// redirects. Transport, oversize and non-JSON failures all map to `err`.
    fn get_media(
        &self,
        url: &str,
        token: Option<&str>,
        cap: u64,
        err: &'static str,
    ) -> std::result::Result<(u16, Value), String> {
        let mut response = authorized(self.http.get(url), token)
            .call()
            .map_err(|_| err.to_owned())?;
        let status = response.status().as_u16();
        let bytes = response
            .body_mut()
            .with_config()
            .limit(cap)
            .read_to_vec()
            .map_err(|_| err.to_owned())?;
        let envelope: Value = serde_json::from_slice(&bytes).map_err(|_| err.to_owned())?;
        Ok((status, envelope))
    }

    fn quote_fixed(
        &self,
        credential: &[u8],
        binding: &Value,
    ) -> std::result::Result<(u64, String), String> {
        let config = &binding["config"];
        let mapping = &config["mapping"];
        if config["provider"] != PLATFORM
            || config["account"].as_str().is_none_or(str::is_empty)
            || config["connection_id"].as_str().is_none_or(str::is_empty)
            || mapping["resource_kind"] != "connection_account"
        {
            return Err("frozen provider binding is invalid".into());
        }
        let tool = match (
            mapping["capability"].as_str(),
            mapping["version"].as_u64(),
            mapping["action"].as_str(),
            mapping["effect"].as_str(),
            mapping["tool"].as_str(),
        ) {
            (Some("social.read"), Some(1), Some("list_posts"), Some("read"), Some(POSTS_TOOL)) => {
                POSTS_TOOL
            }
            (
                Some("text.generate"),
                Some(1),
                Some("generate_text"),
                Some("draft"),
                Some(TEXT_TOOL),
            ) if self.deployment_pin.as_deref() == Some(TEXT_MANIFEST_PIN) => TEXT_TOOL,
            _ => return Err("provider quote names an unreviewed action".into()),
        };
        let token = self.lease_token(credential, config)?;
        let url = format!("{}/v1/runtime/tools/{tool}", self.base);
        let mut response = authorized(self.http.get(&url), token)
            .call()
            .map_err(|_| "AgenticOS provider quote could not reach the provider")?;
        let status = response.status().as_u16();
        let bytes = response
            .body_mut()
            .with_config()
            .limit(64 * 1024)
            .read_to_vec()
            .map_err(|_| "AgenticOS provider quote exceeds the supported bound")?;
        let envelope: Value =
            serde_json::from_slice(&bytes).map_err(|_| "AgenticOS provider quote is not JSON")?;
        if status != 200 || envelope["ok"] != true {
            let code = envelope["error"]["code"]
                .as_str()
                .filter(|code| {
                    code.len() <= 64
                        && code
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                })
                .unwrap_or("unavailable");
            return Err(format!("AgenticOS provider quote refused: {code}"));
        }
        quote_view(
            tool,
            mapping["effect"].as_str().unwrap_or(""),
            &envelope["data"],
        )
    }

    fn call_source(
        &self,
        credential: &[u8],
        authority: &Value,
        input: &Value,
        idempotency_key: &str,
    ) -> std::result::Result<Value, AppCapabilityError> {
        let handle =
            validate_source_authority(authority, input).map_err(AppCapabilityError::Refused)?;
        let token = self
            .lease_token(credential, &authority["binding"]["config"])
            .map_err(AppCapabilityError::Refused)?;
        if idempotency_key.len() < 8
            || idempotency_key.len() > 200
            || !idempotency_key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
        {
            return Err(AppCapabilityError::Refused(
                "provider idempotency key is invalid".into(),
            ));
        }
        let url = format!("{}{CALL_PATH}", self.base);
        let ceiling = frozen_charge_ceiling(authority).map_err(AppCapabilityError::Refused)?;
        let mut response = authorized(self.http.post(&url), token)
            .header("idempotency-key", idempotency_key)
            .send_json(json!({
                "slug": POSTS_TOOL,
                "query": {"handle": handle, "count": POSTS_COUNT},
                "max_charge_minor": ceiling,
            }))
            .map_err(|_| {
                AppCapabilityError::Uncertain(
                    "AgenticOS source request outcome is uncertain; retry requires the same key"
                        .into(),
                )
            })?;
        let status = response.status().as_u16();
        let bytes = response
            .body_mut()
            .with_config()
            .limit(RESPONSE_CAP)
            .read_to_vec()
            .map_err(|_| {
                AppCapabilityError::Uncertain(
                    "AgenticOS source response exceeds the supported bound; outcome is uncertain and no automatic retry was made"
                        .into(),
                )
            })?;
        let envelope: Value = serde_json::from_slice(&bytes).map_err(|_| {
            AppCapabilityError::Uncertain(
                "AgenticOS source response could not be confirmed; no automatic retry was made"
                    .into(),
            )
        })?;
        if envelope["ok"] != true || status != 200 {
            let code = refused_code(&envelope);
            let definite_refusal = envelope["ok"] == false
                && (400..500).contains(&status)
                && !matches!(status, 408 | 409 | 425 | 429);
            return Err(
                if status == 402 && definite_refusal && code == "insufficient_funds" {
                    AppCapabilityError::InsufficientFunds(format!(
                        "AgenticOS source read refused: {code}"
                    ))
                } else if definite_refusal {
                    AppCapabilityError::Refused(format!("AgenticOS source read refused: {code}"))
                } else {
                    AppCapabilityError::Uncertain(format!(
                        "AgenticOS source read outcome is uncertain: {code}"
                    ))
                },
            );
        }
        let data = envelope.get("data").ok_or_else(|| {
            AppCapabilityError::Uncertain(
                "AgenticOS source response did not contain a confirmable receipt".into(),
            )
        })?;
        if data["slug"] != POSTS_TOOL {
            return Err(AppCapabilityError::Uncertain(
                "AgenticOS source tool identity changed; the outcome is uncertain".into(),
            ));
        }
        let charged = money_micros(&data["price"]).ok_or_else(|| {
            AppCapabilityError::Uncertain(
                "AgenticOS settled source receipt has an invalid charge".into(),
            )
        })?;
        if charged > ceiling || !data["repeated"].is_boolean() {
            return Err(AppCapabilityError::Uncertain(
                "AgenticOS settled source receipt exceeds the approved charge or is malformed"
                    .into(),
            ));
        }
        let upstream = data.get("result").ok_or_else(|| {
            AppCapabilityError::Uncertain(
                "AgenticOS source response did not contain a confirmable result".into(),
            )
        })?;
        let mut normalized = source::normalize_posts(handle, upstream).map_err(|reason| {
            AppCapabilityError::Uncertain(format!(
                "AgenticOS source result could not be safely retained: {reason}"
            ))
        })?;
        // The quoted admin charge is provider-owned provenance, never a
        // caller-controlled cost decision or permission to make another call.
        normalized["charge"] = data["price"].clone();
        normalized["repeated"] = data["repeated"].clone();
        if serde_json::to_vec(&normalized)
            .map_err(|_| {
                AppCapabilityError::Uncertain(
                    "AgenticOS source receipt could not be safely retained".into(),
                )
            })?
            .len()
            > 256 * 1024
        {
            return Err(AppCapabilityError::Uncertain(
                "AgenticOS source receipt exceeds the durable result bound".into(),
            ));
        }
        Ok(normalized)
    }

    /// CAD-816: the image rate is the AgenticOS media price read, not the
    /// provider-tool catalog. The quote carries the current rate; the
    /// daemon re-quotes at execution and refuses a changed rate, so a price
    /// move can never silently bill under an old approval.
    pub(crate) fn quote_image(
        &self,
        credential: &[u8],
        binding: &Value,
    ) -> std::result::Result<AppCapabilityQuote, String> {
        self.quote_image_kind(credential, binding, false)
    }

    /// Reference-edit rate. Text-to-image quoting stays on [`Self::quote_image`].
    pub(crate) fn quote_reference_image(
        &self,
        credential: &[u8],
        binding: &Value,
    ) -> std::result::Result<AppCapabilityQuote, String> {
        self.quote_image_kind(credential, binding, true)
    }

    fn quote_image_kind(
        &self,
        credential: &[u8],
        binding: &Value,
        reference_edit: bool,
    ) -> std::result::Result<AppCapabilityQuote, String> {
        if !self.image_approved() {
            return Err("image generation has not been approved by this deployment".into());
        }
        let config = &binding["config"];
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
            return Err("provider quote names an unreviewed action".into());
        }
        let token = self.lease_token(credential, config)?;
        let operation = if reference_edit {
            crate::remote_cli::AccountImageOperation::QuoteReference
        } else {
            crate::remote_cli::AccountImageOperation::Quote
        };
        let (status, envelope) = self.image_json(token, operation)?;
        match status {
            200 if envelope["ok"] == true => {}
            404 => return Err("AgenticOS media serving is not enabled for this deployment".into()),
            403 if refused_code(&envelope) == "insufficient_scope" => {
                return Err("AgenticOS connection credential lacks the runtime draft scope".into());
            }
            409 => {
                return Err("AgenticOS image tool is unpriced or disabled".into());
            }
            _ => {
                return Err(format!(
                    "AgenticOS media price read refused: {}",
                    refused_code(&envelope)
                ));
            }
        }
        let data = &envelope["data"];
        let price = &data["price"];
        if price["chargeMinor"].as_u64() == Some(0) {
            return Err("AgenticOS image tool is unpriced or disabled".into());
        }
        let charge = price["chargeMinor"]
            .as_u64()
            .filter(|value| (1..=1_000_000_000).contains(value));
        let version = price["version"]
            .as_str()
            .filter(|version| !version.is_empty() && version.len() <= 40);
        let (charge, version) = match (charge, version) {
            (Some(charge), Some(version)) => (charge, version),
            _ => {
                return Err(
                    "AgenticOS media price view is malformed or outside the supported bound".into(),
                );
            }
        };
        let expected_slug = if reference_edit {
            "generate_image.image-to-image"
        } else {
            IMAGE_TOOL
        };
        if data["kind"] != "image"
            || data["model"] != IMAGE_MODEL
            || price["slug"] != expected_slug
            || price["currency"] != "USD"
        {
            return Err("AgenticOS media price view drifted from the reviewed image tool".into());
        }
        let canonical = json!({"kind":"image","model":IMAGE_MODEL,"price":{"slug":expected_slug,"chargeMinor":charge,"currency":"USD","version":version}});
        let bytes = serde_json::to_vec(&canonical)
            .map_err(|_| "AgenticOS media price view cannot be serialized")?;
        Ok(AppCapabilityQuote {
            schema: 1,
            currency: "USD".into(),
            unit_price_micros: charge,
            units: 1,
            total_price_micros: charge,
            price_revision: match &self.account_identity {
                Some(identity) => format!(
                    "{}{:x}",
                    super::account_media::source_digest(identity),
                    Sha256::digest(&bytes)
                ),
                None => format!("media:sha256:{:x}", Sha256::digest(&bytes)),
            },
        })
    }

    /// CAD-816 execution: submit → poll → artifact read over the funded
    /// AgenticOS media door. The call_id is the idempotency key; it is never
    /// transformed, and a second POST is never sent inside one call — a
    /// retry under the same key replays the same upstream job. No price
    /// ceiling is enforced here (pass-through pricing); the receipt records
    /// the actual chargeMinor beside the approved rate.
    fn call_text(
        &self,
        credential: &[u8],
        authority: &Value,
        input: &Value,
        idempotency_key: &str,
    ) -> std::result::Result<AppCapabilityOutput, AppCapabilityError> {
        const UNCERTAIN: &str =
            "AgenticOS text generation outcome is uncertain; retry reuses the same key";
        if self.deployment_pin.as_deref() != Some(TEXT_MANIFEST_PIN) {
            return Err(AppCapabilityError::Refused("AgenticOS text generation is unavailable without the reviewed manifest v4 deployment".into()));
        }
        validate_text_authority(authority).map_err(AppCapabilityError::Refused)?;
        let body = validate_text_input(input).map_err(AppCapabilityError::Refused)?;
        let token = self
            .lease_token(credential, &authority["binding"]["config"])
            .map_err(AppCapabilityError::Refused)?;
        if !valid_caller_key(idempotency_key) {
            return Err(AppCapabilityError::Refused(
                "provider idempotency key is invalid".into(),
            ));
        }
        let ceiling = frozen_charge_ceiling(authority).map_err(AppCapabilityError::Refused)?;
        let mut response = authorized(self.http.post(format!("{}{CALL_PATH}", self.base)), token)
            .header("idempotency-key", idempotency_key)
            .send_json(json!({"slug":TEXT_TOOL,"body":body,"max_charge_minor":ceiling}))
            .map_err(|_| AppCapabilityError::Uncertain(UNCERTAIN.to_owned()))?;
        let status = response.status().as_u16();
        let bytes = response
            .body_mut()
            .with_config()
            .limit(RESPONSE_CAP)
            .read_to_vec()
            .map_err(|_| AppCapabilityError::Uncertain(UNCERTAIN.to_owned()))?;
        let envelope: Value = serde_json::from_slice(&bytes)
            .map_err(|_| AppCapabilityError::Uncertain(UNCERTAIN.to_owned()))?;
        if status != 200 || envelope["ok"] != true {
            let code = refused_code(&envelope);
            // A conflict or throttle never proves the provider did not run:
            // the same idempotency key must be retried or reconciled, so
            // none of these is a free refusal (the image path agrees).
            if matches!(status, 408 | 409 | 425 | 429) {
                return Err(AppCapabilityError::Uncertain(format!(
                    "AgenticOS text generation outcome is uncertain: {code}"
                )));
            }
            if status >= 500 || status == 0 {
                return Err(AppCapabilityError::Uncertain(UNCERTAIN.into()));
            }
            if status == 402 && envelope["ok"] == false && code == "insufficient_funds" {
                return Err(AppCapabilityError::InsufficientFunds(format!(
                    "AgenticOS text generation refused: {code}"
                )));
            }
            return Err(AppCapabilityError::Refused(format!(
                "AgenticOS text generation refused: {code}"
            )));
        }
        // A 200 with a malformed result may already have been charged:
        // a missing acknowledgment is uncertain, never free.
        let result = validate_text_result(&envelope["data"]["result"])
            .map_err(AppCapabilityError::Uncertain)?;
        Ok(AppCapabilityOutput {
            result,
            asset: None,
        })
    }

    /// The pre-CAD-1315 entry (run-bound images): the typed failure folded
    /// back into the generic refused/uncertain outcome.
    fn call_image(
        &self,
        credential: &[u8],
        authority: &Value,
        input: &Value,
        idempotency_key: &str,
    ) -> std::result::Result<AppCapabilityOutput, AppCapabilityError> {
        self.call_image_coded(credential, authority, input, idempotency_key)
            .map_err(Into::into)
    }

    /// Submit (idempotent on `idempotency_key`: AgenticOS replays the same job
    /// for the same key and body, never a second reserve), poll, fetch. Every
    /// failure carries an allow-listed [`ImageReason`], classified here by
    /// type and never from provider text.
    pub(crate) fn call_image_coded(
        &self,
        credential: &[u8],
        authority: &Value,
        input: &Value,
        idempotency_key: &str,
    ) -> std::result::Result<AppCapabilityOutput, ImageFailure> {
        use ImageReason as R;
        let uncertain_submit = || ImageFailure::uncertain(R::SubmitError, MEDIA_UNCERTAIN_SUBMIT);
        if !self.image_approved() {
            return Err(ImageFailure::refused(
                R::NotApproved,
                "image generation has not been approved by this deployment",
            ));
        }
        if self.transport == Transport::AccountImage {
            let identity = self.account_identity.as_ref().ok_or_else(|| {
                ImageFailure::refused(R::NotAuthorized, "account image identity unavailable")
            })?;
            super::account_media::validate_quote_source(
                identity,
                authority["quote"]["price_revision"].as_str().unwrap_or(""),
            )
            .map_err(|detail| ImageFailure::refused(R::NotAuthorized, detail))?;
        }
        // Library reference edits submit the frozen instructions and the
        // verified original ref. They never fall through to subject/source.
        let prompt = match library_reference_prompt(authority) {
            Ok(Some(prompt)) => prompt,
            Ok(None) => match authority["frozen_prompt"].as_str() {
                Some(frozen) => frozen.to_owned(),
                None => image::image_prompt_for(authority, input, self.image_provider())
                    .map_err(|detail| ImageFailure::refused(R::PlanInvalid, detail))?,
            },
            Err(detail) => return Err(ImageFailure::refused(R::PlanInvalid, detail)),
        };
        // The frozen approval maximum uses the same micro-USD units as
        // AgenticOS chargeMinor; submit it for enforcement before reservation.
        let quoted = frozen_charge_ceiling(authority)
            .map_err(|detail| ImageFailure::refused(R::PlanInvalid, detail))?;
        let token = self
            .lease_token(credential, &authority["binding"]["config"])
            .map_err(|detail| ImageFailure::refused(R::NotApproved, detail))?;
        if !valid_caller_key(idempotency_key) {
            return Err(ImageFailure::refused(
                R::PlanInvalid,
                "provider idempotency key is invalid",
            ));
        }
        let reference = authority["reference_edit"]["ref"]
            .as_str()
            .filter(|reference| valid_media_ref(reference))
            .map(str::to_string);
        if authority
            .get("reference_edit")
            .is_some_and(|value| !value.is_null())
            && reference.is_none()
        {
            return Err(ImageFailure::refused(
                R::PlanInvalid,
                "reference edit has no verified artifact reference",
            ));
        }
        let mut submit_input = json!({"model":IMAGE_MODEL,"prompt":prompt,"aspectRatio":"1:1","max_charge_minor":quoted});
        if let Some(reference) = &reference {
            submit_input["references"] = json!([reference]);
        }
        let (status, envelope) = self
            .image_json(
                token,
                crate::remote_cli::AccountImageOperation::Submit {
                    input: submit_input,
                    idempotency_key: idempotency_key.to_owned(),
                },
            )
            .map_err(|_| uncertain_submit())?;
        match status {
            200 | 201 if envelope["ok"] == true => {}
            404 if envelope["ok"] == false => {
                return Err(ImageFailure::refused(
                    R::MediaDisabled,
                    "AgenticOS media serving is not enabled for this deployment",
                ));
            }
            403 if envelope["ok"] == false => {
                return Err(ImageFailure::refused(
                    R::NotAuthorized,
                    match refused_code(&envelope).as_str() {
                        "insufficient_scope" => {
                            "AgenticOS connection credential lacks the runtime draft scope".into()
                        }
                        "credential_revoked" => {
                            "AgenticOS connection credential is no longer authorized".into()
                        }
                        code => format!("AgenticOS image submit refused: {code}"),
                    },
                ));
            }
            402 if envelope["ok"] == false && refused_code(&envelope) == "insufficient_funds" => {
                return Err(ImageFailure::refused(
                    R::InsufficientFunds,
                    "AgenticOS workspace has insufficient credit",
                ));
            }
            409 if envelope["ok"] == false
                && matches!(refused_code(&envelope).as_str(), "disabled" | "unpriced") =>
            {
                return Err(ImageFailure::refused(
                    R::SubmitRefused,
                    format!(
                        "AgenticOS image submit refused: {}",
                        refused_code(&envelope)
                    ),
                ));
            }
            409 | 408 | 425 | 429 => {
                let code = refused_code(&envelope);
                let reason = match (status, code.as_str()) {
                    (409, "price_changed") => R::PriceChanged,
                    (409, "uncertain" | "key_conflict") => R::ProviderUncertain,
                    _ => R::ProviderBusy,
                };
                return Err(ImageFailure::uncertain(
                    reason,
                    format!("AgenticOS image submit outcome is uncertain: {code}"),
                ));
            }
            s if s >= 500 => return Err(uncertain_submit()),
            s if (400..500).contains(&s) && envelope["ok"] == false => {
                return Err(ImageFailure::refused(
                    R::SubmitRefused,
                    format!(
                        "AgenticOS image submit refused: {}",
                        refused_code(&envelope)
                    ),
                ));
            }
            _ => return Err(uncertain_submit()),
        }
        let mut job = envelope["data"]["job"].clone();
        checked_media_job(&job, None, reference.is_some())
            .map_err(|detail| ImageFailure::uncertain(R::JobMalformed, detail))?;
        let deadline = Instant::now() + self.poll_deadline();
        loop {
            let id = job["id"].as_str().unwrap_or_default().to_owned();
            match job["status"].as_str().unwrap_or("") {
                "succeeded" => break,
                "failed" | "released" => {
                    return Err(ImageFailure::uncertain(
                        R::JobFailed,
                        format!("AgenticOS image job {id} ended without a retained image"),
                    ));
                }
                "uncertain" => {
                    return Err(ImageFailure::uncertain(
                        R::ProviderUncertain,
                        format!("AgenticOS image job {id} needs reconciliation"),
                    ));
                }
                "admitting" | "submitted" | "queued" | "running" => {}
                _ => {
                    return Err(ImageFailure::uncertain(
                        R::JobMalformed,
                        "AgenticOS media job status is unknown",
                    ));
                }
            }
            if Instant::now() >= deadline {
                return Err(ImageFailure::uncertain(
                    R::PollTimeout,
                    format!("AgenticOS image job {id} is still running"),
                ));
            }
            std::thread::sleep(self.poll_interval());
            let (status, envelope) = match self.image_json(
                token,
                crate::remote_cli::AccountImageOperation::Job { job_id: id.clone() },
            ) {
                Ok(pair) => pair,
                // A transient read failure keeps polling until the deadline.
                Err(_) => continue,
            };
            if status != 200 || envelope["ok"] != true {
                if status >= 500 {
                    continue;
                }
                return Err(ImageFailure::uncertain(
                    if matches!(status, 408 | 425 | 429) {
                        R::ProviderBusy
                    } else {
                        R::ProviderUncertain
                    },
                    format!(
                        "AgenticOS image job status could not be confirmed: {}",
                        refused_code(&envelope)
                    ),
                ));
            }
            job = envelope["data"]["job"].clone();
            checked_media_job(&job, Some(&id), reference.is_some())
                .map_err(|detail| ImageFailure::uncertain(R::JobMalformed, detail))?;
        }
        let id = job["id"].as_str().unwrap_or_default().to_owned();
        let artifacts = job["artifacts"].as_array().cloned().unwrap_or_default();
        if artifacts.is_empty() {
            return Err(ImageFailure::uncertain(
                R::ArtifactUnavailable,
                format!("AgenticOS image job {id} succeeded without a retained artifact"),
            ));
        }
        let artifact = &artifacts[0];
        let artifact_ref = artifact["ref"].as_str().unwrap_or_default();
        let artifact_digest = artifact["digest"].as_str().unwrap_or_default();
        let artifact_bytes = artifact["bytes"].as_u64();
        if !valid_media_ref(artifact_ref)
            || artifact_ref
                .split_once('.')
                .map(|(job_id, digest)| job_id != id || digest != artifact_digest)
                .unwrap_or(true)
            || artifact_bytes.is_none()
        {
            return Err(ImageFailure::uncertain(
                R::ArtifactMismatch,
                "AgenticOS media artifact descriptor is malformed",
            ));
        }
        // The verified original is fetched by the same bounded,
        // integrity-checked artifact GET the read-only retrieval uses.
        let (original_mime, asset_bytes) =
            self.fetch_media_artifact(token, artifact_ref, artifact_digest, artifact_bytes)?;
        let fault = |(fault, detail): (ImageFault, &str)| {
            ImageFailure::uncertain(
                match fault {
                    ImageFault::Unsupported => R::UnsupportedImage,
                    ImageFault::NotSquare => R::NotSquare,
                    ImageFault::Decode => R::DecodeFailed,
                    // Upload-only faults never arise from the generated-image
                    // path; if one ever did it is an invalid image.
                    ImageFault::Aspect | ImageFault::TooSmall => R::DecodeFailed,
                    ImageFault::TooLarge => R::ArtifactTooLarge,
                },
                detail,
            )
        };
        // The verified original rides the result as a provenance receipt;
        // every field comes from the descriptor and bytes proven above,
        // captured before the custody re-encode shadows them.
        let original_artifact = json!({
            "schema":1,
            "ref":artifact_ref,
            "sha256":format!("sha256:{artifact_digest}"),
            "bytes":artifact_bytes.unwrap_or_default(),
            "media_type":original_mime,
        });
        // The original is proven against the AgenticOS descriptor above; what
        // is retained must fit custody, so a larger one is re-encoded.
        // The fetch already byte-sniffed the original; the retained
        // derivative is re-checked only after a custody re-encode.
        let (media_type, asset_bytes) = if asset_bytes.len() > ASSET_LIMIT {
            let jpeg = fit_to_custody(&asset_bytes).map_err(fault)?;
            (image_checked(&jpeg, "image/jpeg").map_err(fault)?, jpeg)
        } else {
            (original_mime, asset_bytes)
        };
        let digest = format!("sha256:{:x}", Sha256::digest(&asset_bytes));
        let charge_minor = job["price"]["chargeMinor"].as_u64().unwrap_or_default();
        let result = json!({
            "schema":1,"kind":"media.generated.image","provider":self.image_provider(),
            "source_receipt_id":authority["source"]["receipt_id"],
            "source_post_id":authority["source"]["post"]["id"],
            "model":IMAGE_MODEL,"aspect_ratio":"1:1","n":1,
            "job_id":id,
            "charge":{"currency":"USD","scale":6,"amount":format!("{}.{:06}", charge_minor / 1_000_000, charge_minor % 1_000_000)},
            "price_version":job["price"]["version"],
            "quoted_micros":quoted,
            "repeated":job["repeated"],
            "asset_sha256":digest,"asset_media_type":media_type,
            "original_artifact":original_artifact,
        });
        let mut result = result;
        if let Some(edit) = authority
            .get("reference_edit")
            .filter(|value| value.is_object())
        {
            result["source_asset"] = json!({
                "asset_id": edit["asset_id"],
                "sha256": edit["sha256"],
                "ref": edit["ref"],
            });
        }
        Ok(AppCapabilityOutput {
            result,
            asset: Some(AppCapabilityAsset {
                media_type: media_type.into(),
                bytes: asset_bytes,
            }),
        })
    }

    /// CAD-1365: the authenticated artifact GET half of `call_image_coded`,
    /// shared with the read-only original retrieval. Fetches exactly
    /// `artifact_ref` — no submit, poll, billing, claim or enrollment — and
    /// proves the bytes against the descriptor: status, size cap, byte
    /// count, digest and image safety/MIME. Returns the verified
    /// `(media_type, bytes)`; every failure is a typed [`ImageFailure`].
    fn fetch_media_artifact(
        &self,
        token: Option<&str>,
        artifact_ref: &str,
        artifact_digest: &str,
        artifact_bytes: Option<u64>,
    ) -> std::result::Result<(&'static str, Vec<u8>), ImageFailure> {
        use ImageReason as R;
        let unconfirmed = || {
            ImageFailure::uncertain(
                R::ArtifactUnavailable,
                "AgenticOS media artifact could not be confirmed",
            )
        };
        let (header, asset_bytes) = if let Some(identity) = &self.account_identity {
            let response = crate::remote_cli::account_image_request(
                identity,
                crate::remote_cli::AccountImageOperation::Artifact {
                    reference: artifact_ref.to_owned(),
                },
                60,
            )
            .map_err(|error| {
                if error.code() == Some("account_image_response_too_large") {
                    ImageFailure::uncertain(
                        R::ArtifactTooLarge,
                        "account image artifact exceeds the import bound",
                    )
                } else {
                    unconfirmed()
                }
            })?;
            if response.status != 200 {
                return Err(unconfirmed());
            }
            (response.content_type.unwrap_or_default(), response.bytes)
        } else {
            let request = self
                .http
                .get(format!("{}{MEDIA_ARTIFACTS_PATH}{artifact_ref}", self.base));
            let mut response = authorized(request, token)
                .config()
                .timeout_global(Some(ARTIFACT_TIMEOUT))
                .build()
                .call()
                .map_err(|_| unconfirmed())?;
            if response.status().as_u16() != 200 {
                return Err(unconfirmed());
            }
            let header = response
                .headers()
                .get("content-type")
                .and_then(|value| value.to_str().ok())
                .unwrap_or("")
                .to_owned();
            let asset_bytes = response
                .body_mut()
                .with_config()
                .limit(FETCH_LIMIT as u64 + 1)
                .read_to_vec()
                .map_err(|error| match error {
                    // Only the size cap is "too large"; a timeout, reset or
                    // truncated body is retried under the same key.
                    ureq::Error::BodyExceedsLimit(_) => ImageFailure::uncertain(
                        R::ArtifactTooLarge,
                        "AgenticOS media artifact exceeds the AgenticOS import bound",
                    ),
                    _ => ImageFailure::uncertain(
                        R::ArtifactUnavailable,
                        "AgenticOS media artifact download did not complete",
                    ),
                })?;
            (header, asset_bytes)
        };
        if asset_bytes.len() as u64 != artifact_bytes.unwrap_or_default() {
            return Err(ImageFailure::uncertain(
                R::ArtifactMismatch,
                "AgenticOS media artifact byte count differs from its receipt",
            ));
        }
        if format!("{:x}", Sha256::digest(&asset_bytes)) != artifact_digest {
            return Err(ImageFailure::uncertain(
                R::ArtifactMismatch,
                "AgenticOS media artifact digest differs from its receipt",
            ));
        }
        let media_type = image_checked(&asset_bytes, &header).map_err(|(fault, detail)| {
            ImageFailure::uncertain(
                match fault {
                    ImageFault::Unsupported => R::UnsupportedImage,
                    ImageFault::NotSquare => R::NotSquare,
                    ImageFault::Decode => R::DecodeFailed,
                    // Upload-only faults never arise from the generated-image
                    // path; if one ever did it is an invalid image.
                    ImageFault::Aspect | ImageFault::TooSmall => R::DecodeFailed,
                    ImageFault::TooLarge => R::ArtifactTooLarge,
                },
                detail,
            )
        })?;
        Ok((media_type, asset_bytes))
    }

    /// CAD-1365: the descriptor a stored `original_artifact` receipt
    /// carries, re-checked before any fetch — canonical ref grammar, the
    /// digest agreeing with `sha256`, a bounded positive size and an
    /// allowlisted image MIME. A malformed stored receipt refuses
    /// without provider traffic.
    fn checked_original_descriptor(
        descriptor: &Value,
    ) -> std::result::Result<(String, String, u64, String), String> {
        let reference = descriptor["ref"]
            .as_str()
            .filter(|r| valid_media_ref(r))
            .ok_or("stored original artifact ref is malformed")?;
        let sha256 = descriptor["sha256"]
            .as_str()
            .and_then(|s| s.strip_prefix("sha256:"))
            .filter(|hex| {
                hex.len() == 64
                    && hex
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
            .ok_or("stored original artifact digest is malformed")?;
        if reference
            .split_once('.')
            .map(|(_, digest)| digest != sha256)
            .unwrap_or(true)
        {
            return Err("stored original artifact ref does not carry its digest".into());
        }
        let bytes = descriptor["bytes"]
            .as_u64()
            .filter(|n| *n > 0 && *n <= FETCH_LIMIT as u64)
            .ok_or("stored original artifact size is outside the fetch bound")?;
        let media_type = descriptor["media_type"]
            .as_str()
            .filter(|m| matches!(*m, "image/png" | "image/jpeg" | "image/webp"))
            .ok_or("stored original artifact media type is not a retained image")?;
        Ok((
            reference.to_string(),
            sha256.to_string(),
            bytes,
            media_type.to_string(),
        ))
    }
}

#[cfg(any(test, all(debug_assertions, feature = "test-seam")))]
#[doc(hidden)]
pub mod board_fixture {
    use super::*;
    pub const CALL_PATH: &str = super::CALL_PATH;
    pub const MEDIA_PRICE_PATH: &str = super::MEDIA_PRICE_PATH;
    pub const TEXT_MANIFEST_PIN: &str = super::TEXT_MANIFEST_PIN;
    pub const IMAGE_TOOL: &str = super::IMAGE_TOOL;

    pub fn media_quote() -> Value {
        json!({"schema":1,"currency":"USD","unit_price_micros":31500,"units":1,"total_price_micros":31500,"price_revision":"media:sha256:test-quote"})
    }

    #[derive(Clone, Debug)]
    pub struct DoorRequest {
        pub method: String,
        pub url: String,
        pub auth: Option<String>,
        pub idem: Option<String>,
        pub body: Value,
    }

    pub fn json_response(
        status: u16,
        payload: Value,
    ) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
        tiny_http::Response::from_string(payload.to_string()).with_status_code(status)
    }

    /// Loopback AgenticOS media door. It answers exactly `expected` requests
    /// and the test joins the worker, so a call that issues one extra
    /// request (a forbidden re-POST) fails instead of passing silently.
    pub fn media_door(
        answer: impl Fn(&DoorRequest) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> + Send + 'static,
    ) -> (
        String,
        std::sync::Arc<std::sync::Mutex<Vec<DoorRequest>>>,
        std::thread::JoinHandle<()>,
    ) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let base = format!("http://{}", server.server_addr().to_ip().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_worker = seen.clone();
        let worker = std::thread::spawn(move || {
            let mut first = true;
            loop {
                // The first request gets a generous window; afterwards the
                // door closes shortly after the caller goes quiet, so a test
                // finishes fast instead of idling for the full timeout.
                let window = if first {
                    Duration::from_secs(10)
                } else {
                    Duration::from_millis(500)
                };
                first = false;
                let mut request = match server.recv_timeout(window).unwrap() {
                    Some(request) => request,
                    None => break,
                };
                let mut text = String::new();
                request.as_reader().read_to_string(&mut text).unwrap();
                let record = DoorRequest {
                    method: request.method().to_string(),
                    url: request.url().to_string(),
                    auth: request
                        .headers()
                        .iter()
                        .find(|header| header.field.equiv("authorization"))
                        .map(|header| header.value.as_str().to_owned()),
                    idem: request
                        .headers()
                        .iter()
                        .find(|header| header.field.equiv("idempotency-key"))
                        .map(|header| header.value.as_str().to_owned()),
                    body: serde_json::from_str(&text).unwrap_or(Value::Null),
                };
                let reply = answer(&record);
                seen_worker.lock().unwrap().push(record);
                request.respond(reply).unwrap();
            }
        });
        (base, seen, worker)
    }
    pub fn price_view(charge_minor: u64, version: &str) -> Value {
        json!({"ok":true,"data":{"kind":"image","model":IMAGE_MODEL,"price":{"slug":IMAGE_TOOL,"chargeMinor":charge_minor,"currency":"USD","version":version}}})
    }
    pub fn hosted_adapter() -> AgenticosExternalAdapter {
        let metadata = super::super::deployments::DeploymentMetadata::parse(br#"{"schema":1,"providers":[{"provider":"agenticos_external","origin":"http://api.internal","manifest_pin":"agenticos-external-provider-tools@3","transport":"hosted-media-lease@1"}]}"#).unwrap();
        AgenticosExternalAdapter::hosted_media(metadata.hosted_media().unwrap()).unwrap()
    }

    pub fn hosted_with_pin(pin: &str) -> Result<AgenticosExternalAdapter> {
        let metadata = super::super::deployments::DeploymentMetadata::parse(
            format!(r#"{{"schema":1,"providers":[{{"provider":"agenticos_external","origin":"http://api.internal","manifest_pin":"{pin}","transport":"hosted-media-lease@1"}}]}}"#).as_bytes(),
        )?;
        AgenticosExternalAdapter::hosted_media(metadata.hosted_media().unwrap())
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod text_contract_tests;
