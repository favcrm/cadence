//! Issuer-verified hosted enrollment. A selected outbox destination is never authority.
//!
//! One private directory owns one short-lived child. A service enrollment can
//! explicitly renew; a browser enrollment requires fresh owner consent.
//! Server-side revocation is enforced by the hosted gateway at receipt, because
//! AOS-75 exposes no local revocation introspection endpoint.

mod continuity;
mod issuer;
mod login;
mod migration;
mod storage;

pub use continuity::{bind_browser, bound_browser, require_bound_enrollment, ContinuityInfo};
#[cfg(test)]
pub(crate) use issuer::correlation_from_header_values;
pub(crate) use issuer::{
    account_image_send, cli_session_post_detailed, validate_account_image_destination,
    AccessIngress, IssuerAnswer, IssuerCorrelation,
};
pub use issuer::{cli_session_post, validate_cli_session_pin, web_issuer_request, WebRequest};
pub use login::{
    enroll_browser, login_browser, login_portal, login_portal_assistant, login_portal_first_run,
    login_portal_scoped, register_portal, register_portal_first_run, CliSession, LoginGrant,
};
pub(crate) use login::{human_workspace_role, CLOUD_AGENT_LOGIN_SCOPES};
pub use migration::{portable_migration_request, PortableMigrationRequest};
pub use storage::{current, enroll, remove, renew, with_current};

#[cfg(test)]
use continuity::{
    continuity_refusal, continuity_unknown, post_continuity, read_continuity_locked,
    ContinuityRefusal, ContinuityState,
};
#[cfg(test)]
use issuer::{
    cli_session_post_with, confirm_access_ingress, missing_pin_remedy, read_access_ingress,
    require_trusted_issuer, web_management_path, web_request_deadline, web_response_limit,
};
#[cfg(test)]
use login::{
    browser_grant, device_code, enroll_browser_with, login_browser_with, login_device_flow,
    login_device_flow_with, login_grant, post_public, post_public_with_access,
    register_portal_with, registration_url, LoginRuntime, LoginScope, CLOUD_SUFFIX,
};
#[cfg(test)]
use migration::{portable_migration_path, portable_migration_shape_admitted, MigrationBody};
#[cfg(test)]
use storage::{checksum, post_with_access, save, Sealed};

use crate::remote_result_outbox::DestinationPin;
use crate::{Error, Result};
#[cfg(test)]
#[allow(unused_imports)]
use base64::Engine;
#[cfg(test)]
#[allow(unused_imports)]
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde::{Deserialize, Serialize};
#[cfg(test)]
#[allow(unused_imports)]
use serde_json::{json, Value};
#[cfg(test)]
#[allow(unused_imports)]
use sha2::{Digest, Sha256};
#[cfg(test)]
#[allow(unused_imports)]
use std::collections::BTreeSet;
#[cfg(test)]
#[allow(unused_imports)]
use std::fs::{self, File, OpenOptions};
#[cfg(test)]
#[allow(unused_imports)]
use std::io::{Read, Write};
#[cfg(test)]
#[allow(unused_imports)]
use std::os::fd::AsRawFd;
#[cfg(test)]
#[allow(unused_imports)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
#[cfg(test)]
#[allow(unused_imports)]
use std::path::Path;
#[cfg(test)]
#[allow(unused_imports)]
use std::time::{Duration, Instant};
use std::time::{SystemTime, UNIX_EPOCH};

const VERSION: &str = "hosted-cadence-auth.v1";
const MAX_RESPONSE: u64 = 64 * 1024;
/// A submissions page is the one management response that can legitimately
/// exceed the default bound: the endpoint admits up to 100 entries with 16 KiB
/// field bodies, so the read allowance mirrors the published page limits plus
/// envelope overhead. Every other route keeps [`MAX_RESPONSE`].
const MAX_SUBMISSIONS_RESPONSE: u64 = 4 * 1024 * 1024;
const MAX_SERVICE_TOKEN: usize = 128;
const RECORD: &str = "enrollment.json";
const TRUSTED_ISSUER: &str = "trusted-issuer";
const ACCESS_INGRESS: &str = "access-issuer.json";
const DEVICE_VERSION: &str = "hosted-cadence-device.v1";
const CONTINUITY_VERSION: &str = "hosted-cadence-continuity.v1";
const CONTINUITY_RECORD: &str = "continuity.json";
pub const HOSTED_LOGIN_ISSUER: &str = "https://api-v2.agenticos.hk";

#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum EnrollmentSource {
    #[default]
    Service,
    Browser,
}
#[derive(Clone, Copy)]
enum ChildSource<'a> {
    Service(&'a str),
    Browser(Option<&'a AccessIngress>),
}
fn is_service_source(source: &EnrollmentSource) -> bool {
    *source == EnrollmentSource::Service
}

fn reject(message: &str) -> Error {
    Error::rejected(message)
}
fn now() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| reject("Invalid system clock"))?
        .as_secs())
}
// Shared AgenticOS hosted id contract: ASCII letters/digits/'_'/'-', 1..=200
// (packages/contracts/src/hosted-ids.ts). The old 128 cap rejected issued ids.
const MAX_ID: usize = 200;
fn id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_ID
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}
const ALLOW_TEST_HTTP: bool = cfg!(any(test, feature = "test-seam"));

fn origin(value: &str, allow_test_http: bool) -> Result<String> {
    let uri: ureq::http::Uri = value.parse().map_err(|_| reject("Invalid origin"))?;
    let authority = uri
        .authority()
        .ok_or_else(|| reject("Origin must have a host"))?;
    let https = uri.scheme_str() == Some("https");
    let loopback = allow_test_http
        && uri.scheme_str() == Some("http")
        && matches!(uri.host(), Some("127.0.0.1") | Some("localhost"));
    if (!https && !loopback)
        || authority.as_str().contains('@')
        || value != format!("{}://{authority}", uri.scheme_str().unwrap_or(""))
        || uri.host().is_none_or(|h| h.is_empty() || h.contains('*'))
        || value.contains(['#', '?'])
    {
        return Err(reject("Expected an exact HTTPS origin"));
    }
    Ok(value.to_owned())
}
fn token(value: &str, prefix: &str) -> bool {
    value.len() <= MAX_SERVICE_TOKEN
        && value.strip_prefix(prefix).is_some_and(|suffix| {
            suffix.len() == 43
                && suffix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        })
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Enrollment {
    version: String,
    issuer: String,
    organization_id: String,
    audience: String,
    subject_id: String,
    bridge_id: String,
    agent_id: String,
    client_agent_id: String,
    credential_id: String,
    role: String,
    capabilities: Vec<String>,
    expires_at: u64,
    child_token: String,
    #[serde(default, skip_serializing_if = "is_service_source")]
    source: EnrollmentSource,
    #[serde(default)]
    service_token: Option<String>,
}
impl std::fmt::Debug for Enrollment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Enrollment")
            .field("issuer", &self.issuer)
            .field("organization_id", &self.organization_id)
            .field("audience", &self.audience)
            .field("subject_id", &self.subject_id)
            .field("agent_id", &self.agent_id)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}
#[derive(Clone, Debug)]
pub struct EnrollmentInfo {
    organization_id: String,
    audience: String,
    subject_id: String,
    agent_id: String,
    expires_at: u64,
}
impl EnrollmentInfo {
    pub fn organization_id(&self) -> &str {
        &self.organization_id
    }
    pub fn audience(&self) -> &str {
        &self.audience
    }
    pub fn subject_id(&self) -> &str {
        &self.subject_id
    }
    pub fn agent_id(&self) -> &str {
        &self.agent_id
    }
    pub fn expires_at(&self) -> u64 {
        self.expires_at
    }
}
impl Enrollment {
    fn info(&self) -> EnrollmentInfo {
        EnrollmentInfo {
            organization_id: self.organization_id.clone(),
            audience: self.audience.clone(),
            subject_id: self.subject_id.clone(),
            agent_id: self.agent_id.clone(),
            expires_at: self.expires_at,
        }
    }

    fn valid(&self, at: u64) -> Result<()> {
        if self.version != VERSION
            || origin(&self.issuer, ALLOW_TEST_HTTP).is_err()
            || origin(&self.audience, ALLOW_TEST_HTTP).is_err()
            || ![
                &self.organization_id,
                &self.subject_id,
                &self.bridge_id,
                &self.agent_id,
                &self.client_agent_id,
                &self.credential_id,
            ]
            .into_iter()
            .all(|value| id(value))
            || self.role != "implementer"
            || self.capabilities.len() != 1
            || self.capabilities[0] != "results.submit"
            || self.agent_id == self.subject_id
            || self.agent_id == self.bridge_id
            || self.credential_id == self.bridge_id
            || !token(&self.child_token, "hct_")
            || match self.source {
                EnrollmentSource::Service => self
                    .service_token
                    .as_deref()
                    .is_none_or(|credential| !token(credential, "hcs_")),
                EnrollmentSource::Browser => self.service_token.is_some(),
            }
            || self.expires_at <= at
        {
            return Err(reject("Hosted enrollment invalid or expired; re-enroll"));
        }
        Ok(())
    }
    /// The callback runs only when issuer-bound identity exactly matches the immutable pin.
    /// A caller-controlled org, board or agent string cannot substitute for this check.
    fn with_pin<T>(&self, pin: &DestinationPin, send: impl FnOnce(&str) -> T) -> Result<T> {
        self.valid(now()?)?;
        if pin.organization_id() != self.organization_id
            || pin.audience() != self.audience
            || pin.subject_id() != self.subject_id
            || pin.agent_id() != self.agent_id
        {
            return Err(reject(
                "Hosted result destination differs from issuer enrollment",
            ));
        }
        Ok(send(&self.child_token))
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[cfg(test)]
mod portable_migration_gate_tests;
