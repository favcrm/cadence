//! Bounded HTTP requests and deadline handling shared by the hosted transports.

use std::io::Read;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::protocol::MAX_BODY;
use super::reject;
use crate::error::{Error, Result};

/// One bounded POST to `{endpoint}{path}` with the `hct_` bearer. Redirects
/// are never followed (a 3xx is a verdict, not a hint: contract refusal
/// cases). Returns `(status, retry_after_seconds, body)`; `body` is `None`
/// when the answer is not JSON.
pub(super) fn post(
    endpoint: &str,
    path: &str,
    bearer: &str,
    body: &Value,
    timeout: Duration,
) -> Result<(u16, Option<u64>, Option<Value>)> {
    let builder = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None);
    let response = crate::issuer_transport::agent(builder)
        .post(format!("{endpoint}{path}"))
        .header("Authorization", format!("Bearer {bearer}"))
        .send_json(body)
        .map_err(|_| reject("remote request failed"))?;
    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    let mut bytes = Vec::new();
    response
        .into_body()
        .as_reader()
        .take(MAX_BODY + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BODY {
        return Err(reject("remote response too large"));
    }
    let value = serde_json::from_slice(&bytes).ok();
    Ok((status, retry_after, value))
}

pub(super) fn request_timeout(deadline: Instant, cap: Duration) -> Result<Duration> {
    let exhausted = || {
        Error::busy_coded(
            "waking",
            "remote wake budget exhausted — retry or increase --wake-timeout",
        )
    };
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or_else(exhausted)?;
    if remaining.is_zero() {
        return Err(exhausted());
    }
    Ok(remaining.min(cap))
}
