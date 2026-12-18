//! Pure platform contracts, constants, projections, and shape validators
//! shared between [`crate::store`] and platform adapters without creating a
//! store -> platform dependency edge.

use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

// ---------- account_media ----------

pub const ACCOUNT_MEDIA_PLATFORM: &str = "account-images";

/// Durable account identity, independent of the current login session.
/// Deserialization is not authority; resolve it against current custody.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountSource {
    pub org: String,
    pub organization_id: String,
    pub audience: String,
    pub issuer: String,
    pub subject_id: String,
}

impl AccountSource {
    pub fn handle(&self) -> String {
        format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(self).expect("account source serialization"))
        )
    }
}

// ---------- app capability quote ----------

/// Exact operator-visible price of one frozen provider capability call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppCapabilityQuote {
    pub schema: u32,
    pub currency: String,
    pub unit_price_micros: u64,
    pub units: u32,
    pub total_price_micros: u64,
    pub price_revision: String,
}

impl AppCapabilityQuote {
    pub fn valid(&self) -> bool {
        self.schema == 1
            && self.currency == "USD"
            && (1..=100).contains(&self.units)
            && self.unit_price_micros > 0
            && self.total_price_micros == self.unit_price_micros.saturating_mul(self.units as u64)
            && self.total_price_micros <= 1_000_000_000
            && !self.price_revision.is_empty()
            && self.price_revision.len() <= 128
    }
}

// ---------- agenticos_external::publish ----------

/// Caption bound: max Unicode scalar values.
pub const DEVICE_PUBLISH_MAX_CAPTION_SCALARS: usize = 8000;

/// Meta destinations a device send may target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toolkit {
    Instagram,
    Facebook,
}

impl Toolkit {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Instagram => "instagram",
            Self::Facebook => "facebook",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "instagram" => Some(Self::Instagram),
            "facebook" => Some(Self::Facebook),
            _ => None,
        }
    }
}

pub fn valid_connection_id(raw: &str) -> bool {
    (1..=80).contains(&raw.len())
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// Lowercase 64-hex, exactly like the landed `sha256Schema`: uppercase
/// never verifies backend-side, so the gate refuses it here too.
pub fn valid_digest(raw: &str) -> bool {
    raw.len() == 64
        && raw
            .bytes()
            .all(|b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn valid_media_key(raw: &str) -> bool {
    (1..=200).contains(&raw.len())
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'-'))
}

pub fn valid_grant_id(raw: &str) -> bool {
    let body = raw.strip_prefix("dpq_").unwrap_or("");
    (8..=64).contains(&body.len())
        && body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// CAD-979 v9: bind a key to its resolved remote AOS `connectionId` +
/// image digest prefix only — NOT the workspace. The key's `parts[1]` is
/// the send credential's upstream workspace, which Cadence never knows
/// locally (no local workspace authority); that binding is enforced
/// upstream at mint/grant (`SendGrant.authorize` `cross_workspace`), not
/// by a local compare. Freeze-time authorization binds connection+digest.
pub fn media_key_authorizes_connection(media_key: &str, connection: &str, digest: &str) -> bool {
    let parts: Vec<&str> = media_key.split('.').collect();
    if parts.len() != 4 || parts[0] != "dp1" {
        return false;
    }
    if parts[2] != connection {
        return false;
    }
    let prefix = parts[3];
    prefix.len() == 32
        && prefix
            .bytes()
            .all(|b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && digest.len() == 64
        && digest.starts_with(prefix)
}

// ---------- agenticos_provider ----------

pub const AGENTICOS_PROVIDER_PLATFORM: &str = "agenticos-provider";
pub const SCOPE_DEDICATED_READ: &str = "provider.read.dedicated";

// ---------- connections ----------

pub const AGENTICOS_EXTERNAL_PLATFORM: &str = "agenticos_external";

/// Connection custody admits the one reviewed provider whose registered name
/// predates the hyphen-only platform identifier grammar. This is an exact
/// allowlist, not permission for caller-chosen underscore names.
pub fn provider_identifier(value: &str, what: &str) -> Result<String> {
    if value == AGENTICOS_EXTERNAL_PLATFORM {
        Ok(value.to_owned())
    } else {
        crate::proto::identifier(value, what)
    }
}

/// A hosted-board account is a bare DNS hostname plus an optional
/// `:port` — the same `host` field `board_identity::Config::host`
/// carries and `member_authority_live` trims (`trim_end_matches('/')`).
/// Lowercase ASCII labels only (`a-z`, `0-9`, `-`, `.` separators),
/// `localhost` allowed, an optional nonzero u16 port, total ≤255 bytes.
/// No scheme, userinfo, slash, query, fragment, whitespace, traversal
/// or empty label is admitted — the account names a host, never a URL.
fn hosted_board_host_account(value: &str) -> Result<String> {
    let refuse = || {
        Error::rejected(
            "hosted-board account must be a DNS hostname with an optional :port \
             (lowercase ASCII labels, no scheme, path, userinfo, query or fragment)",
        )
    };
    if value.is_empty()
        || value.len() > 255
        || !value.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.' | b':')
        })
    {
        return Err(refuse());
    }
    let (host, port) = match value.split_once(':') {
        Some((h, p)) => {
            let port: u16 = p.parse().map_err(|_| refuse())?;
            if port == 0 || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) {
                return Err(refuse());
            }
            (h, Some(port))
        }
        None => (value, None),
    };
    // A second colon (IPv6 or junk) was already refused by the byte
    // grammar; the host itself must be nonempty dotted labels.
    if host.is_empty() {
        return Err(refuse());
    }
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 || label.starts_with('-') || label.ends_with('-') {
            return Err(refuse());
        }
    }
    let _ = port;
    Ok(value.to_string())
}

/// Canonical AgenticOS workspace ID grammar: `ws_` followed by a canonical
/// lowercase hyphenated RFC 4122 UUID.
pub(crate) fn is_canonical_agenticos_workspace_id(value: &str) -> bool {
    value
        .strip_prefix("ws_")
        .and_then(|suffix| {
            uuid::Uuid::parse_str(suffix)
                .ok()
                .filter(|id| id.to_string() == suffix)
        })
        .is_some()
}

/// AgenticOS workspace records are minted as `ws_<UUID>`. The generic
/// issuer ID schema is broader, but this connection account is a workspace,
/// not an arbitrary hosted actor ID.
///
/// CAD-1420: `hosted-board` is the one platform whose `account` is a
/// board HOST, not an operator-chosen handle — the daemon's enrolled
/// `hosted-board` revalidation custody (`assist.revalidate`). The
/// generic `proto::identifier` grammar (`[a-z0-9-]`, ≤64) cannot spell
/// a DNS name with dots or a `localhost:port`, so `hosted-board` gets
/// its own narrow account parser shared by store re-validation and the
/// daemon's enroll/rotate/revoke path; every other platform keeps the
/// generic grammar unchanged.
pub fn provider_account_identifier(provider: &str, value: &str) -> Result<String> {
    if provider == "hosted-board" {
        return hosted_board_host_account(value);
    }
    if provider != AGENTICOS_EXTERNAL_PLATFORM {
        return crate::proto::identifier(value, "Account");
    }
    if !is_canonical_agenticos_workspace_id(value) {
        return Err(Error::rejected(
            "AgenticOS external account must be a canonical workspace ID",
        ));
    }
    Ok(value.to_owned())
}

// ---------- smtp ----------

/// Non-secret projection of enrolled material. Safe for operator
/// metadata, binding digests and receipts; the secret is never a
/// field here by construction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmtpProjection {
    pub host: String,
    pub port: u16,
    pub tls_mode: String,
    pub username: String,
    pub sender: String,
    pub sender_name: String,
}

impl SmtpProjection {
    pub fn to_json(&self) -> Value {
        json!({
            "host": self.host,
            "port": self.port,
            "tls_mode": self.tls_mode,
            "username": self.username,
            "sender": self.sender,
            "sender_name": self.sender_name,
        })
    }
}

// ---------- builtin accounts ----------

/// The built-in account the `local` platform always exposes — no
/// enrollment, no custody, no `--accept-same-uid-risk` (CAD-577). The
/// local outbox is always available, so a fresh app install is runnable
/// from the board with no CLI setup.
pub const BUILTIN_LOCAL_ACCOUNT: &str = "local";

/// The platform name `ServeOptions::platforms` registers this adapter
/// under — `platform_call {platform:"local", …}` reaches it.
pub const LOCAL_PLATFORM: &str = "local";

/// The platform name `ServeOptions::platforms` registers this adapter
/// under — `platform_call {platform:"agenticos", …}` reaches it.
pub const AGENTICOS_PLATFORM: &str = "agenticos";

/// The account a hosted container uses. No enrollment: the host binds
/// the company, so custody holds no bytes (the same shape as
/// `local`/`local`).
pub const AGENTICOS_HOSTED_ACCOUNT: &str = "hosted";

/// Provider-owned account metadata; composition reviews this exact allowlist.
/// This is credential selection, not capability matching or grant derivation.
pub struct BuiltinAccount {
    pub platform: &'static str,
    pub account: &'static str,
}

pub const LOCAL_BUILTIN_ACCOUNT: BuiltinAccount = BuiltinAccount {
    platform: LOCAL_PLATFORM,
    account: BUILTIN_LOCAL_ACCOUNT,
};

pub const AGENTICOS_BUILTIN_ACCOUNT: BuiltinAccount = BuiltinAccount {
    platform: AGENTICOS_PLATFORM,
    account: AGENTICOS_HOSTED_ACCOUNT,
};

const BUILTIN_ACCOUNTS: &[BuiltinAccount] = &[LOCAL_BUILTIN_ACCOUNT, AGENTICOS_BUILTIN_ACCOUNT];

/// Is `(platform, account)` a built-in account that needs no
/// enrollment? `local/local` (CAD-577) and hosted `agenticos/hosted`
/// (CAD-501): the gate treats them as connected, with no credential
/// bytes to load. Every other account still enrolls.
pub fn is_builtin(platform: &str, account: &str) -> bool {
    BUILTIN_ACCOUNTS
        .iter()
        .any(|known| known.platform == platform && known.account == account)
}
