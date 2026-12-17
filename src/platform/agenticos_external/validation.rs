use super::*;

/// Test-seam builds only: an integration test shortens the media timings
/// through the environment (the daemon builds its own adapter).
#[cfg(feature = "test-seam")]
pub(super) fn test_env_ms(name: &str) -> Option<Duration> {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .map(Duration::from_millis)
}

/// The hosted lease door takes no bearer; the external door always has one.
pub(super) fn authorized<B>(
    request: ureq::RequestBuilder<B>,
    token: Option<&str>,
) -> ureq::RequestBuilder<B> {
    match token {
        Some(token) => request.header("authorization", &format!("Bearer {token}")),
        None => request,
    }
}

pub(super) fn bearer_token(credential: &[u8]) -> std::result::Result<&str, String> {
    let token = std::str::from_utf8(credential)
        .map_err(|_| "AgenticOS provider credential is invalid UTF-8")?;
    if token.is_empty() || token.len() > 8192 || token.chars().any(char::is_whitespace) {
        return Err("AgenticOS provider credential has an invalid shape".into());
    }
    Ok(token)
}

pub(super) fn refused_code(envelope: &Value) -> String {
    envelope["error"]["code"]
        .as_str()
        .filter(|code| {
            code.len() <= 64
                && code
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        })
        .unwrap_or("unavailable")
        .to_owned()
}

/// The AgenticOS caller-key rule; daemon call ids already satisfy it and a
/// foreign key is refused verbatim, never rewritten.
pub(super) fn valid_caller_key(key: &str) -> bool {
    (8..=128).contains(&key.len())
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

pub(super) fn valid_media_job_id(id: &str) -> bool {
    id.len() >= 4
        && id.len() <= 84
        && id.starts_with("med_")
        && id[4..]
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

pub(super) fn valid_media_ref(reference: &str) -> bool {
    let Some((job, digest)) = reference.split_once('.') else {
        return false;
    };
    valid_media_job_id(job)
        && digest.len() == 64
        && digest
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}
pub(super) fn library_reference_prompt(
    authority: &Value,
) -> std::result::Result<Option<String>, String> {
    let inputs = &authority["inputs"];
    let keys = [
        "library_asset_id",
        "library_revision",
        "library_sha256",
        "instructions",
    ];
    if keys.iter().all(|key| inputs.get(*key).is_none()) {
        return Ok(None);
    }
    if keys.iter().any(|key| inputs.get(*key).is_none())
        || inputs.get("subject").is_some()
        || inputs.get("source").is_some()
    {
        return Err("reference edit inputs must be the four frozen library strings".into());
    }
    let asset_id = inputs["library_asset_id"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or("library asset id is not a string")?;
    let revision = inputs["library_revision"]
        .as_str()
        .filter(|value| {
            !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) && *value != "0"
        })
        .ok_or("library revision is not a decimal pin")?;
    let sha256 = inputs["library_sha256"]
        .as_str()
        .filter(|value| {
            value.len() == 71
                && value.starts_with("sha256:")
                && value[7..]
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        })
        .ok_or("library digest is not canonical")?;
    let instructions = inputs["instructions"]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .ok_or("reference instructions are blank")?;
    let edit = authority
        .get("reference_edit")
        .filter(|value| value.is_object())
        .ok_or("reference edit has no verified artifact reference")?;
    let reference = edit["ref"]
        .as_str()
        .filter(|reference| valid_media_ref(reference))
        .ok_or("producer reference is not the retained original artifact")?;
    if !reference.ends_with(&format!(".{}", &sha256[7..]))
        || edit["asset_id"] != asset_id
        || edit["sha256"] != sha256
    {
        return Err("producer reference does not match the frozen source pin".into());
    }
    if let Some(frozen) = authority["frozen_prompt"].as_str() {
        if frozen != instructions {
            return Err("frozen reference instructions do not match the library input".into());
        }
    }
    let _ = revision;
    Ok(Some(instructions.to_owned()))
}

/// Strict job validation, identical on submit and on every poll; a poll
/// must echo the job the submit returned.
pub(super) fn checked_media_job(
    job: &Value,
    expected_id: Option<&str>,
    reference_edit: bool,
) -> std::result::Result<(), String> {
    let id = job["id"]
        .as_str()
        .ok_or("AgenticOS media job is malformed")?;
    if !valid_media_job_id(id) || expected_id.is_some_and(|expected| expected != id) {
        return Err("AgenticOS media job identity is invalid".into());
    }
    if job["kind"] != "image" || job["model"] != IMAGE_MODEL {
        return Err("AgenticOS media job drifted from the reviewed image tool".into());
    }
    let price = &job["price"];
    let expected_slug = if reference_edit {
        "generate_image.image-to-image"
    } else {
        IMAGE_TOOL
    };
    if price["slug"] != expected_slug
        || price["currency"] != "USD"
        || !price["chargeMinor"].is_u64()
        || price["version"]
            .as_str()
            .is_none_or(|version| version.is_empty() || version.len() > 40)
    {
        return Err("AgenticOS media job price receipt is malformed".into());
    }
    if !job["status"].is_string() || !job["repeated"].is_boolean() || !job["artifacts"].is_array() {
        return Err("AgenticOS media job is malformed".into());
    }
    Ok(())
}

pub(super) fn money_micros(value: &Value) -> Option<u64> {
    if value["currency"] != "USD" || value["scale"] != 6 {
        return None;
    }
    let amount = value["amount"].as_str()?;
    let (whole, fractional) = amount.split_once('.')?;
    if whole.is_empty()
        || whole.len() > 6
        || fractional.len() != 6
        || !whole
            .bytes()
            .chain(fractional.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    whole
        .parse::<u64>()
        .ok()?
        .checked_mul(1_000_000)?
        .checked_add(fractional.parse::<u64>().ok()?)
}

pub(super) fn validate_text_input(input: &Value) -> std::result::Result<Value, String> {
    let fields = input
        .as_object()
        .ok_or("text generation input must be an object")?;
    if fields
        .keys()
        .any(|k| !matches!(k.as_str(), "model" | "messages" | "maxOutputTokens"))
    {
        return Err("text generation input has unsupported fields".into());
    }
    let model = fields
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("z-ai/glm-5.3-flash");
    if model != "z-ai/glm-5.3-flash" {
        return Err("text generation model is not reviewed".into());
    }
    let messages = fields
        .get("messages")
        .and_then(Value::as_array)
        .ok_or("text generation messages must be an array")?;
    if messages.is_empty() || messages.len() > 100 {
        return Err("text generation messages exceed their supported bound".into());
    }
    let mut clean = Vec::with_capacity(messages.len());
    for message in messages {
        let m = message
            .as_object()
            .ok_or("text generation message must be an object")?;
        if m.len() != 2 || m.keys().any(|k| !matches!(k.as_str(), "role" | "content")) {
            return Err("text generation message has unsupported fields".into());
        }
        let role = m
            .get("role")
            .and_then(Value::as_str)
            .ok_or("text generation message role is missing")?;
        let content = m
            .get("content")
            .and_then(Value::as_str)
            .ok_or("text generation message content is missing")?;
        if !matches!(role, "system" | "user")
            || content.chars().count() > 64_000
            || content.contains('\0')
        {
            return Err("text generation message role or content is invalid".into());
        }
        clean.push(json!({"role":role,"content":content}));
    }
    let tokens = fields
        .get("maxOutputTokens")
        .and_then(Value::as_u64)
        .unwrap_or(4096);
    if !(1..=8192).contains(&tokens) {
        return Err("text generation output token limit is invalid".into());
    }
    Ok(json!({"model":model,"messages":clean,"maxOutputTokens":tokens}))
}

pub(super) fn validate_text_result(result: &Value) -> std::result::Result<Value, String> {
    let fields = result
        .as_object()
        .ok_or("AgenticOS text result is malformed")?;
    if fields.len() != 3
        || fields
            .keys()
            .any(|k| !matches!(k.as_str(), "text" | "finishReason" | "usage"))
    {
        return Err("AgenticOS text result has unsupported fields".into());
    }
    let text = result["text"]
        .as_str()
        .ok_or("AgenticOS text result is missing text")?;
    if text.is_empty() || text.len() > 65_536 || text.contains('\0') {
        return Err("AgenticOS text result exceeds its supported bound".into());
    }
    if !matches!(result["finishReason"].as_str(), Some("stop" | "length")) {
        return Err("AgenticOS text result finish reason is invalid".into());
    }
    let usage = result
        .get("usage")
        .ok_or("AgenticOS text result is missing usage")?;
    if !usage.is_null() {
        let u = usage
            .as_object()
            .ok_or("AgenticOS text result usage is malformed")?;
        const KEYS: &[&str] = &[
            "inputTokens",
            "outputTokens",
            "totalTokens",
            "cachedInputTokens",
            "reasoningOutputTokens",
        ];
        if u.keys().any(|k| !KEYS.contains(&k.as_str())) {
            return Err("AgenticOS text result usage has unsupported fields".into());
        }
        for key in KEYS {
            if let Some(value) = u.get(*key) {
                if !value.is_null() && value.as_u64().is_none() {
                    return Err("AgenticOS text result usage is malformed".into());
                }
            }
        }
    }
    Ok(json!({"text":text,"finishReason":result["finishReason"],"usage":usage}))
}

pub(super) fn quote_view(
    tool: &str,
    effect: &str,
    view: &Value,
) -> std::result::Result<(u64, String), String> {
    // Older deployments accepted a paid POST without enforcing an approved
    // ceiling. Never quote or call them, even if trusted metadata pins their
    // tool manifest.
    if view["chargePrecondition"] != "max_charge_minor@1" {
        return Err("AgenticOS provider does not enforce the approved charge ceiling".into());
    }
    if view["slug"] != tool || view["effect"] != effect {
        return Err("AgenticOS provider quote changed tool or effect".into());
    }
    let per_call = money_micros(&view["price"])
        .ok_or("AgenticOS provider quote has invalid per-call price")?;
    let per_unit = if view["unitPrice"].is_null() {
        0
    } else {
        money_micros(&view["unitPrice"])
            .ok_or("AgenticOS provider quote has invalid per-unit price")?
    };
    let total = per_call
        .checked_add(per_unit)
        .filter(|value| (1..=1_000_000_000).contains(value))
        .ok_or("AgenticOS provider quote exceeds the supported price bound")?;
    let reviewed =
        json!({"slug":tool,"effect":effect,"price":view["price"],"unitPrice":view["unitPrice"]});
    let bytes = serde_json::to_vec(&reviewed)
        .map_err(|_| "AgenticOS provider quote cannot be serialized")?;
    let revision = format!("sha256:{:x}", Sha256::digest(&bytes));
    Ok((total, revision))
}

pub(super) fn frozen_charge_ceiling(authority: &Value) -> std::result::Result<u64, String> {
    let quote = &authority["quote"];
    let amount = quote["total_price_micros"]
        .as_u64()
        .filter(|value| (1..=1_000_000_000).contains(value))
        .ok_or("run has no approved provider charge ceiling")?;
    if quote["schema"] != 1
        || quote["currency"] != "USD"
        || quote["units"] != 1
        || quote["unit_price_micros"].as_u64() != Some(amount)
        || quote["price_revision"].as_str().is_none_or(str::is_empty)
    {
        return Err("run has an invalid frozen provider quote".into());
    }
    Ok(amount)
}

pub(crate) fn valid_base(base: &str) -> Result<String> {
    let base = base.trim_end_matches('/');
    let uri: ureq::http::Uri = base
        .parse()
        .map_err(|_| Error::rejected("external provider origin is invalid"))?;
    if !matches!(uri.scheme_str(), Some("https") | Some("http"))
        || uri.authority().is_none()
        || uri
            .authority()
            .is_some_and(|authority| authority.as_str().contains('@'))
        || !matches!(uri.path(), "" | "/")
        || uri.query().is_some()
    {
        return Err(Error::rejected(
            "external provider origin must be an HTTP(S) authority without credentials or path",
        ));
    }
    let host = uri
        .host()
        .ok_or_else(|| Error::rejected("external provider origin has no host"))?;
    if uri.scheme_str() == Some("http")
        && host != "127.0.0.1"
        && host != "localhost"
        && host != "[::1]"
    {
        return Err(Error::rejected(
            "external provider origin must use HTTPS outside local tests",
        ));
    }
    Ok(base.to_owned())
}

pub(super) fn validate_text_authority(authority: &Value) -> std::result::Result<(), String> {
    let config = &authority["binding"]["config"];
    let mapping = &config["mapping"];
    if authority["schema"] != 1
        || config["provider"] != PLATFORM
        || config["install_id"] != authority["install_id"]
        || config["connection_id"].as_str().is_none_or(str::is_empty)
        || config["account"].as_str().is_none_or(str::is_empty)
        || mapping["capability"] != "text.generate"
        || mapping["version"] != 1
        || mapping["action"] != "generate_text"
        || mapping["resource_kind"] != "connection_account"
        || mapping["tool"] != TEXT_TOOL
        || mapping["effect"] != "draft"
    {
        return Err("frozen text binding does not authorize this provider action".into());
    }
    Ok(())
}

pub(super) fn validate_source_authority<'a>(
    authority: &'a Value,
    input: &Value,
) -> std::result::Result<&'a str, String> {
    let config = &authority["binding"]["config"];
    let mapping = &config["mapping"];
    if authority["schema"] != 1
        || config["provider"] != PLATFORM
        || config["install_id"] != authority["install_id"]
        || config["connection_id"].as_str().is_none()
        || config["account"].as_str().is_none()
        || mapping["capability"] != "social.read"
        || mapping["version"] != 1
        || mapping["action"] != "list_posts"
        || mapping["resource_kind"] != "connection_account"
        || mapping["tool"] != POSTS_TOOL
        || mapping["effect"] != "read"
    {
        return Err("frozen source binding does not authorize this provider action".into());
    }
    let handle = authority["inputs"]["profile_handle"]
        .as_str()
        .filter(|handle| source::valid_handle(handle))
        .ok_or("frozen source profile handle is invalid")?;
    let fields = input.as_object().ok_or("source input must be an object")?;
    if !fields.is_empty()
        && (fields.len() != 1 || fields.get("handle").and_then(Value::as_str) != Some(handle))
    {
        return Err("source input attempts to change the frozen profile handle".into());
    }
    Ok(handle)
}
