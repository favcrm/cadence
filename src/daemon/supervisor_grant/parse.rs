use super::*;

/// `launch.request.identity` — the executor admission identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutorIdentity {
    pub company: String,
    pub instance: String,
    /// Must be `"native"` for the protected lane.
    pub backend: String,
    pub tier: String,
    /// The launch generation — JS-safe non-negative integer.
    pub generation: u64,
    /// Optional image lane (defaults `"baseline"` when absent on the wire).
    pub image_lane: Option<String>,
}

/// `launch.request` — the launch obligation identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchRequest {
    pub identity: ExecutorIdentity,
    /// `"fresh_start" | "reconstruct"`.
    pub purpose: String,
    /// The fresh external challenge — a UUID.
    pub challenge: String,
    /// The OCI image reference `<ref>@sha256:<64-hex>`.
    pub image: String,
}

/// `launch` — the request plus the global epoch it binds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchBinding {
    pub request: LaunchRequest,
    /// The current global epoch (JS-safe non-negative integer).
    pub epoch: u64,
}

/// `recipient` — the *live supervisor instance* the grant is bound to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recipient {
    /// pid 1..=4194304 (kernel pid_max bound).
    pub pid: u32,
    /// `/proc/<pid>` starttime as a decimal string, `^[1-9][0-9]{0,19}$`.
    pub starttime: String,
    /// The supervisor's enrolled generation — 32 lowercase-hex chars.
    pub generation: String,
    /// The challenge nonce — a UUID.
    pub nonce: String,
}

/// `pins` — the pinned artifact digests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pins {
    /// Source commit — 40-hex SHA1.
    pub source: String,
    /// OCI image — must equal `launch.request.image`.
    pub image: String,
    pub helper: String,
    pub node: String,
    /// The Pi JS *graph* digest (named `piGraph`, not `pi_digest`).
    pub pi_graph: String,
    pub policy: String,
}

/// `lineage` — the restore-lineage the grant binds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lineage {
    /// `^[A-Za-z0-9_-]{1,128}$`.
    pub reference: String,
    /// JS-safe non-negative integer.
    pub database_epoch: u64,
}

/// The canonical `SupervisorChallenge` — the exact platform shape.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SupervisorChallenge {
    pub launch: LaunchBinding,
    pub recipient: Recipient,
    pub pins: Pins,
    pub lineage: Lineage,
}

/// The signed claims = the canonical challenge + a bounded expiry wrapper.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GrantClaims {
    pub challenge: SupervisorChallenge,
    /// Bounded monotonic validity window `nbf..=exp` (≤300 s).
    pub nbf: u64,
    pub exp: u64,
}

// ── strict field validators (deny unknown/duplicate/coercible) ─────────────

fn is_lower_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn is_uuid(s: &str) -> bool {
    // ^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$ — case-insensitive hex
    let b = s.as_bytes();
    if b.len() != 36 {
        return false;
    }
    for (i, &c) in b.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if c != b'-' {
                return false;
            }
        } else if !c.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}
fn is_oci_image(s: &str) -> bool {
    // ^[^\s@]+@sha256:[a-f0-9]{64}$, ≤512 chars
    if s.len() > 512 {
        return false;
    }
    match s.split_once('@') {
        Some((ref_, d)) => {
            !ref_.is_empty()
                && !ref_.bytes().any(|b| b.is_ascii_whitespace())
                && d.strip_prefix("sha256:")
                    .map(|h| is_lower_hex(h, 64))
                    .unwrap_or(false)
        }
        None => false,
    }
}
fn is_decimal(s: &str) -> bool {
    // ^[1-9][0-9]{0,19}$ — a nonzero-prefixed decimal, ≤20 digits
    !s.is_empty()
        && s.len() <= 20
        && s.starts_with(|c: char| c.is_ascii_digit() && c != '0')
        && s.bytes().all(|b| b.is_ascii_digit())
}
fn is_lineage_ref(s: &str) -> bool {
    // ^[A-Za-z0-9_-]{1,128}$
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// A fixed-charset bounded token (`[A-Za-z0-9._:-]`, 1..=`max`) — used for the
/// JWS `kid`.
fn token_ok(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':'))
}

/// A JSON object must contain EXACTLY `names` — deny unknown and duplicate
/// fields. (serde_json collapses duplicate keys into the last value, so a
/// duplicated key already reduces `m.len()` below `names.len()` and refuses.)
fn obj_exact<'a>(
    v: &'a serde_json::Value,
    names: &[&str],
) -> Result<&'a serde_json::Map<String, serde_json::Value>> {
    let m = v
        .as_object()
        .ok_or_else(|| Error::rejected("expected a JSON object"))?;
    if m.len() != names.len()
        || !m.keys().all(|k| names.contains(&k.as_str()))
        || !names.iter().all(|k| m.contains_key(*k))
    {
        return Err(Error::rejected(format!(
            "object must contain exactly {:?} (got {:?})",
            names,
            m.keys().collect::<Vec<_>>()
        )));
    }
    Ok(m)
}

pub(super) fn sget<'a>(
    m: &'a serde_json::Map<String, serde_json::Value>,
    k: &str,
) -> Result<&'a str> {
    m.get(k)
        .and_then(|x| x.as_str())
        .ok_or_else(|| Error::rejected(format!("claim '{k}' missing/not a string")))
}
pub(super) fn uget(m: &serde_json::Map<String, serde_json::Value>, k: &str) -> Result<u64> {
    // JS-safe non-negative integer: a u64 within 2^53.
    match m.get(k).and_then(|x| x.as_u64()) {
        Some(n) if n <= 9007199254740991 => Ok(n),
        _ => Err(Error::rejected(format!(
            "claim '{k}' missing/not a safe uint"
        ))),
    }
}

fn parse_identity(v: &serde_json::Value) -> Result<ExecutorIdentity> {
    // `identity` may carry imageLane optionally — 5 required + at most one
    // optional key; deny anything else.
    let m = v
        .as_object()
        .ok_or_else(|| Error::rejected("identity is not an object"))?;
    let want = ["company", "instance", "backend", "tier", "generation"];
    let optional = "imageLane";
    if m.len() < want.len()
        || m.len() > want.len() + 1
        || !want.iter().all(|k| m.contains_key(*k))
        || m.keys()
            .any(|k| !want.contains(&k.as_str()) && k != optional)
    {
        return Err(Error::rejected(
            "identity has unknown/duplicate/missing fields",
        ));
    }
    let company = sget(m, "company")?;
    let instance = sget(m, "instance")?;
    let backend = sget(m, "backend")?;
    let tier = sget(m, "tier")?;
    // company/instance: 1..=200 chars, no ':'
    for (name, s) in [("company", company), ("instance", instance)] {
        if s.is_empty() || s.len() > 200 || s.contains(':') {
            return Err(Error::rejected(format!("identity.{name} is invalid")));
        }
    }
    if backend != "native" {
        return Err(Error::rejected("identity.backend must be \"native\""));
    }
    if tier != "basic" && tier != "standard-1" {
        return Err(Error::rejected("identity.tier is not a known tier"));
    }
    let generation = uget(m, "generation")?;
    let image_lane = match m.get("imageLane") {
        Some(x) => Some(
            x.as_str()
                .ok_or_else(|| Error::rejected("identity.imageLane is not a string"))?
                .to_string(),
        ),
        None => None,
    };
    Ok(ExecutorIdentity {
        company: company.to_string(),
        instance: instance.to_string(),
        backend: backend.to_string(),
        tier: tier.to_string(),
        generation,
        image_lane,
    })
}

pub fn parse_request(v: &serde_json::Value) -> Result<LaunchRequest> {
    let m = obj_exact(v, &["challenge", "identity", "image", "purpose"])?;
    let identity = parse_identity(m.get("identity").unwrap())?;
    let purpose = sget(m, "purpose")?;
    if purpose != "fresh_start" && purpose != "reconstruct" {
        return Err(Error::rejected(
            "launch.request.purpose is not fresh_start|reconstruct",
        ));
    }
    let challenge = sget(m, "challenge")?;
    if !is_uuid(challenge) {
        return Err(Error::rejected("launch.request.challenge is not a UUID"));
    }
    let image = sget(m, "image")?;
    if !is_oci_image(image) {
        return Err(Error::rejected(
            "launch.request.image is not an OCI@sha256 ref",
        ));
    }
    Ok(LaunchRequest {
        identity,
        purpose: purpose.to_string(),
        challenge: challenge.to_string(),
        image: image.to_string(),
    })
}

fn parse_launch(v: &serde_json::Value) -> Result<LaunchBinding> {
    let m = obj_exact(v, &["epoch", "request"])?;
    Ok(LaunchBinding {
        request: parse_request(m.get("request").unwrap())?,
        epoch: uget(m, "epoch")?,
    })
}

fn parse_recipient(v: &serde_json::Value) -> Result<Recipient> {
    let m = obj_exact(v, &["generation", "nonce", "pid", "starttime"])?;
    let pid = uget(m, "pid")?;
    if pid == 0 || pid > 4194304 {
        return Err(Error::rejected("recipient.pid out of range"));
    }
    let starttime = sget(m, "starttime")?;
    if !is_decimal(starttime) {
        return Err(Error::rejected(
            "recipient.starttime is not a decimal string",
        ));
    }
    let generation = sget(m, "generation")?;
    if !is_lower_hex(generation, 32) {
        return Err(Error::rejected("recipient.generation is not 32-lowerhex"));
    }
    let nonce = sget(m, "nonce")?;
    if !is_uuid(nonce) {
        return Err(Error::rejected("recipient.nonce is not a UUID"));
    }
    Ok(Recipient {
        pid: pid as u32,
        starttime: starttime.to_string(),
        generation: generation.to_string(),
        nonce: nonce.to_string(),
    })
}

fn parse_pins(v: &serde_json::Value) -> Result<Pins> {
    let m = obj_exact(
        v,
        &["helper", "image", "node", "piGraph", "policy", "source"],
    )?;
    let source = sget(m, "source")?;
    if !is_lower_hex(source, 40) {
        return Err(Error::rejected("pins.source is not a 40-hex SHA1"));
    }
    let image = sget(m, "image")?;
    if !is_oci_image(image) {
        return Err(Error::rejected("pins.image is not an OCI@sha256 ref"));
    }
    let sha = |k: &str| -> Result<String> {
        let s = sget(m, k)?;
        if !is_lower_hex(s, 64) {
            return Err(Error::rejected(format!("pins.{k} is not a 64-hex sha256")));
        }
        Ok(s.to_string())
    };
    Ok(Pins {
        source: source.to_string(),
        image: image.to_string(),
        helper: sha("helper")?,
        node: sha("node")?,
        pi_graph: sha("piGraph")?,
        policy: sha("policy")?,
    })
}

fn parse_lineage(v: &serde_json::Value) -> Result<Lineage> {
    let m = obj_exact(v, &["databaseEpoch", "reference"])?;
    let reference = sget(m, "reference")?;
    if !is_lineage_ref(reference) {
        return Err(Error::rejected("lineage.reference is not a bounded ref"));
    }
    Ok(Lineage {
        reference: reference.to_string(),
        database_epoch: uget(m, "databaseEpoch")?,
    })
}

/// Parse the canonical `SupervisorChallenge` — exact platform field names and
/// types, deny unknown/duplicate/coercible fields. `pins.image` must equal
/// `launch.request.image`.
pub(super) fn parse_supervisor_challenge(v: &serde_json::Value) -> Result<SupervisorChallenge> {
    let m = obj_exact(v, &["launch", "lineage", "pins", "recipient"])?;
    let launch = parse_launch(m.get("launch").unwrap())?;
    let recipient = parse_recipient(m.get("recipient").unwrap())?;
    let pins = parse_pins(m.get("pins").unwrap())?;
    let lineage = parse_lineage(m.get("lineage").unwrap())?;
    if pins.image != launch.request.image {
        return Err(Error::rejected("pins.image != launch.request.image"));
    }
    Ok(SupervisorChallenge {
        launch,
        recipient,
        pins,
        lineage,
    })
}

/// Re-emit the canonical `SupervisorChallenge` bytes: the exact platform field
/// names, sorted object keys and no whitespace. This is the single owner-side
/// canonical form the runtime owner stores/digests and the installer signs; it
/// adds no second challenge grammar (it is derived from the same struct).
pub(crate) fn canonical_challenge_value(sc: &SupervisorChallenge) -> serde_json::Value {
    let mut identity = serde_json::json!({
        "company": sc.launch.request.identity.company,
        "instance": sc.launch.request.identity.instance,
        "backend": sc.launch.request.identity.backend,
        "tier": sc.launch.request.identity.tier,
        "generation": sc.launch.request.identity.generation,
    });
    if let Some(lane) = &sc.launch.request.identity.image_lane {
        identity["imageLane"] = serde_json::Value::String(lane.clone());
    }
    serde_json::json!({
        "launch": {
            "epoch": sc.launch.epoch,
            "request": {
                "challenge": sc.launch.request.challenge,
                "identity": identity,
                "image": sc.launch.request.image,
                "purpose": sc.launch.request.purpose,
            }
        },
        "lineage": {
            "databaseEpoch": sc.lineage.database_epoch,
            "reference": sc.lineage.reference,
        },
        "pins": {
            "helper": sc.pins.helper,
            "image": sc.pins.image,
            "node": sc.pins.node,
            "piGraph": sc.pins.pi_graph,
            "policy": sc.pins.policy,
            "source": sc.pins.source,
        },
        "recipient": {
            "generation": sc.recipient.generation,
            "nonce": sc.recipient.nonce,
            "pid": sc.recipient.pid,
            "starttime": sc.recipient.starttime,
        },
    })
}

pub(crate) fn canonical_challenge_bytes(sc: &SupervisorChallenge) -> Result<Vec<u8>> {
    serde_json::to_vec(&canonical_challenge_value(sc))
        .map_err(|_| Error::internal("canonical challenge cannot be encoded"))
}

/// Parse exact challenge bytes through the strict duplicate/depth parser and
/// the existing canonical challenge validator — no second grammar.
pub(crate) fn parse_challenge_bytes(bytes: &[u8]) -> Result<SupervisorChallenge> {
    let value = crate::protected_runtime::strict::parse(bytes)?;
    parse_supervisor_challenge(&value)
}

/// Parse the signed claims — the domain-separated wrapper `{challenge, nbf,
/// exp}` over the canonical `SupervisorChallenge`, bounded expiry checked
/// against `now`.
fn parse_claims(v: &serde_json::Value, now: u64) -> Result<GrantClaims> {
    let m = obj_exact(v, &["challenge", "exp", "nbf"])?;
    let challenge = parse_supervisor_challenge(m.get("challenge").unwrap())?;
    let nbf = uget(m, "nbf")?;
    let exp = uget(m, "exp")?;
    if exp <= nbf {
        return Err(Error::rejected("grant exp must exceed nbf"));
    }
    if exp - nbf > MAX_GRANT_WINDOW_SECS {
        return Err(Error::rejected(format!(
            "grant validity window exceeds {MAX_GRANT_WINDOW_SECS}s"
        )));
    }
    if now < nbf || now > exp {
        return Err(Error::rejected("grant is not currently valid"));
    }
    Ok(GrantClaims {
        challenge,
        nbf,
        exp,
    })
}

/// Decode a base64url (no padding) segment.
fn b64url(s: &str) -> Result<Vec<u8>> {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    URL_SAFE_NO_PAD
        .decode(s)
        .map_err(|_| Error::rejected("grant envelope segment is not base64url"))
}

/// A parsed compact JWS: `header.payload.signature`. `signed` is the exact
/// `GRANT_DOMAIN \0 header.payload` bytes the signature must cover.
pub(super) struct ParsedEnvelope {
    pub(super) signed: String,
    pub(super) signature: Vec<u8>,
    pub(super) kid: String,
    pub(super) claims: GrantClaims,
}

/// Parse a compact Ed25519 grant envelope: exactly three segments, header
/// `alg=EdDSA` + `kid`, claims matching the closed schema. The signature is
/// domain-separated: `GRANT_DOMAIN || NUL || header.payload` is what the key
/// signs — so a grant is never interchangeable with another Ed25519 doc.
pub(super) fn parse_envelope(compact: &str, now: u64) -> Result<ParsedEnvelope> {
    if compact.len() > MAX_ENVELOPE_BYTES {
        return Err(Error::rejected("grant envelope exceeds the size bound"));
    }
    let mut parts = compact.split('.');
    let (h, p, s) = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(h), Some(p), Some(s), None) => (h, p, s),
        _ => {
            return Err(Error::rejected(
                "grant envelope must be a compact three-part JWS",
            ))
        }
    };
    // The signed body is domain-separated: sign over the domain tag + the
    // literal header.payload bytes.
    let signed = format!("{GRANT_DOMAIN}\u{0}{h}.{p}");
    let header: serde_json::Value = serde_json::from_slice(&b64url(h)?)
        .map_err(|_| Error::rejected("grant header is not JSON"))?;
    if header.get("alg").and_then(|a| a.as_str()) != Some("EdDSA") {
        return Err(Error::rejected("grant envelope signature is not Ed25519"));
    }
    let kid = header
        .get("kid")
        .and_then(|k| k.as_str())
        .ok_or_else(|| Error::rejected("grant envelope has no kid"))?;
    if !token_ok(kid, 64) {
        return Err(Error::rejected("grant kid is malformed"));
    }
    let claims_v: serde_json::Value = serde_json::from_slice(&b64url(p)?)
        .map_err(|_| Error::rejected("grant payload is not JSON"))?;
    let claims = parse_claims(&claims_v, now)?;
    let signature = b64url(s)?;
    if signature.len() != 64 {
        return Err(Error::rejected("grant signature is not 64 bytes"));
    }
    Ok(ParsedEnvelope {
        signed,
        signature,
        kid: kid.to_string(),
        claims,
    })
}

/// Verify the envelope signature against `keyring`. Production callers pass
/// the private compiled [`SUPERVISOR_KEYRING`]; `keyring` is a parameter so
/// `#[cfg(test)]` can inject synthetic keys — it is never a caller/JWKS/env
/// source. Empty keyring / unknown `kid` / bad signature refuse.
pub(super) fn verify_signature_with(parsed: &ParsedEnvelope, keyring: &[&[u8]]) -> Result<()> {
    if keyring.is_empty() {
        return Err(Error::rejected(
            "no supervisor grant keyring is pinned — no envelope can verify",
        ));
    }
    for entry in keyring {
        let Ok(entry) = std::str::from_utf8(entry) else {
            continue;
        };
        let Some((ek, xb64)) = entry.rsplit_once(':') else {
            continue;
        };
        if ek == parsed.kid {
            let x = b64url(xb64)?;
            if x.len() != 32 {
                return Err(Error::rejected("keyring key is not a 32-byte Ed25519 x"));
            }
            use ring::signature::{UnparsedPublicKey, ED25519};
            return match UnparsedPublicKey::new(&ED25519, &x)
                .verify(parsed.signed.as_bytes(), &parsed.signature)
            {
                Ok(()) => Ok(()),
                Err(_) => Err(Error::rejected(
                    "grant signature does not verify against the pinned key",
                )),
            };
        }
    }
    Err(Error::rejected(format!(
        "grant kid '{}' is not in the pinned supervisor keyring",
        parsed.kid
    )))
}

// ──────────────────── typed grant issuance encoding ──────────────────────

/// Build the exact compact-JWS header/payload material the installer signs.
/// This is typed encoding only: the domain and claim shape are fixed and no
/// generic signer is exposed.
pub(crate) fn grant_signing_material(
    challenge: &SupervisorChallenge,
    nbf: u64,
    exp: u64,
    kid: &str,
) -> Result<(String, String, Vec<u8>)> {
    if !token_ok(kid, 64) {
        return Err(Error::rejected("grant issuer kid is malformed"));
    }
    if nbf == 0
        || exp <= nbf
        || exp > crate::protected_runtime::MAX_SAFE_INT
        || exp - nbf > MAX_GRANT_WINDOW_SECS
    {
        return Err(Error::rejected(
            "grant validity window is outside the bound",
        ));
    }
    let header_value = serde_json::json!({"alg": "EdDSA", "kid": kid});
    let payload_value = serde_json::json!({
        "challenge": canonical_challenge_value(challenge),
        "exp": exp,
        "nbf": nbf,
    });
    let header = crate::protected_runtime::keys::b64(
        &crate::protected_runtime::registry::canonical(&header_value)?,
    );
    let payload = crate::protected_runtime::keys::b64(
        &crate::protected_runtime::registry::canonical(&payload_value)?,
    );
    let mut material =
        Vec::with_capacity(GRANT_DOMAIN.len() + 1 + header.len() + 1 + payload.len());
    material.extend_from_slice(GRANT_DOMAIN.as_bytes());
    material.push(0);
    material.extend_from_slice(header.as_bytes());
    material.push(b'.');
    material.extend_from_slice(payload.as_bytes());
    Ok((header, payload, material))
}

/// Assemble the exact three-segment compact envelope. `header`/`payload` must
/// already be the bounded base64url strings from `grant_signing_material`.
pub(crate) fn encode_grant_envelope(
    header: &str,
    payload: &str,
    signature: &[u8],
) -> Result<String> {
    if signature.len() != 64 {
        return Err(Error::rejected("grant signature is not 64 bytes"));
    }
    let token = |value: &str| {
        !value.is_empty()
            && value.len() <= 16 * 1024
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    };
    if !token(header) || !token(payload) {
        return Err(Error::rejected("grant envelope segment is malformed"));
    }
    Ok(format!(
        "{header}.{payload}.{}",
        crate::protected_runtime::keys::b64(signature)
    ))
}

// ──────────────────── one-time consume + durable obligation ───────────────
