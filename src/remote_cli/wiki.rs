//! Hosted wiki request shapes, transfer receipts, and file uploads.

use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::call::{authorize, call_verb_until};
use super::http::request_timeout;
use super::protocol::{Surface, AUTH_TIMEOUT, CALL_TIMEOUT, MAX_BODY, WIKI_VERSION};
use super::reply::{
    classify, explicit_mutation_uncertainty, is_object_body, post_forward_failure, refusal_error,
    Verdict,
};
use super::session::{renewed_credential, Credential};
use super::{reject, RemoteAnswer, RemoteTarget};
use crate::error::{Error, Result};
use crate::remote_auth::auth_dir;

/// Wiki servers return NFC paths even when a caller supplied decomposed text.
fn wiki_path_matches(requested: &str, received: Option<&str>) -> bool {
    use unicode_normalization::UnicodeNormalization;
    !requested.is_empty() && received.is_some_and(|path| requested.nfc().eq(path.chars()))
}

/// A text `wiki write` receipt names the page it wrote: the tenant answers
/// `{kind:"text", path, rev, size}` and the daemon's `wiki_write` answers the
/// committed record (`committed: true` and its `rev`). A reply that does not
/// echo the written path proves nothing. A transfer `write` op has its own
/// `{job_id,…}`/`{outcome,…}` receipts and is not checked here.
pub(super) fn wiki_write_receipt_correlates(reply: &Value, arguments: &Map<String, Value>) -> bool {
    let path = arguments.get("path").and_then(Value::as_str);
    let echoes = path.is_some_and(|path| wiki_path_matches(path, reply["path"].as_str()));
    let committed = reply
        .get("rev")
        .and_then(Value::as_str)
        .is_some_and(|rev| !rev.is_empty())
        || reply.get("committed").and_then(Value::as_bool) == Some(true);
    echoes && committed
}

/// Does a lowercase/uppercase hex digest string name exactly `digest`? Compared
/// pairwise, so the check allocates nothing.
fn hex_digest_matches(hex: &str, digest: &[u8]) -> bool {
    hex.len() == digest.len() * 2
        && hex
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .zip(digest)
            .all(|(pair, byte)| {
                let hi = (pair[0] as char).to_digit(16);
                let lo = (pair[1] as char).to_digit(16);
                matches!((hi, lo), (Some(hi), Some(lo)) if (hi * 16 + lo) as u8 == *byte)
            })
}

/// A `write_blob` upload receipt must name the bytes and the path this call
/// sent. Four legitimate success shapes are proven by the two surfaces:
///
/// - tenant text source (`worker/wiki-routes.ts`): `{path, kind:"text", rev,
///   size}` — no digest, but `size` is the decoded text's byte length;
/// - tenant blob: `{path, kind:"blob", sha256, size, mime, rev, status}`;
/// - native text source (`src/ui/wiki.rs` relays `wiki_write`): `{rev,
///   committed:true}`;
/// - native blob (`wiki_put_blob`): `{rev, sha256}`.
///
/// A path the reply states must be the sent path. A digest it states is
/// authoritative: a present but malformed or different digest, and a present
/// `size` that is not an integer equal to the sent byte length, are
/// contradictory evidence — unknown even when another success marker also
/// matches. Truly absent optional fields stay absent (the tenant text variant
/// has no digest; a native reply has no size). Absent a digest, one of the
/// remaining bindings (text size+rev, native committed write) must match.
/// Every proven upload reply names the written path, so a pathless or
/// foreign-path receipt proves nothing.
pub(super) fn upload_receipt_correlates(
    reply: &Value,
    logical_path: &str,
    expected_sha256: &[u8],
    expected_size: u64,
) -> bool {
    if !wiki_path_matches(logical_path, reply["path"].as_str()) {
        return false;
    }
    // A field the reply carries is authoritative: a present but malformed or
    // mismatched `sha256`/`size` is contradictory evidence, never "absent", so
    // no other success marker may override it. Truly absent optional fields
    // stay absent (the tenant text variant has no digest; a native reply has no
    // size).
    let digest = match reply.get("sha256") {
        Some(value) => match value.as_str() {
            Some(stated) if hex_digest_matches(stated, expected_sha256) => true,
            _ => return false,
        },
        None => false,
    };
    if let Some(size) = reply.get("size") {
        if size.as_u64() != Some(expected_size) {
            return false;
        }
    }
    let text = reply.get("kind").and_then(Value::as_str) == Some("text")
        && reply.get("size").is_some()
        && reply
            .get("rev")
            .and_then(Value::as_str)
            .is_some_and(|rev| !rev.is_empty());
    let committed = reply.get("committed").and_then(Value::as_bool) == Some(true)
        && reply
            .get("rev")
            .and_then(Value::as_str)
            .is_some_and(|rev| !rev.is_empty());
    digest || text || committed
}

/// The wiki actions this build sends over `/__platform/wiki/call` (CAD-1401,
/// CAD-914): `enumerate` is `wiki ls` or `wiki search`, `read` is `wiki cat`,
/// `write` is a text `wiki put` or a `wiki cp` transfer (`begin`/`chunk`/
/// `apply`/`finish`), and `job_status` is transfer `status`/`export`.
/// Any other verb is refused locally, before a request.
pub const WIKI_ACTIONS: &[&str] = &["enumerate", "read", "write", "job_status"];

/// The argument keys each wiki action may send (CAD-1401). Any other key —
/// an authority-shaped one such as `actor` or `as` included — is refused
/// locally, before a request. Unknown actions get no keys (fail closed).
pub(super) fn wiki_argument_keys(action: &str) -> &'static [&'static str] {
    match action {
        "enumerate" => &["path", "q"],
        "read" => &["path", "offset", "bytes", "rev"],
        "write" => &["path", "text", "if_rev", "transfer"],
        "job_status" => &["path", "transfer"],
        _ => &[],
    }
}

/// `write` is either the existing text put or a transfer object, never both.
/// `job_status` carries only status/export. Transfer keys are the native
/// adapter allowlist. The outer `path` is the op target: manifest root,
/// `root`, or export `path`. A client cannot supply `_transfer_binding`.
pub(super) fn wiki_transfer_shape(action: &str, arguments: &Map<String, Value>) -> Result<()> {
    const KEYS: &[&str] = &[
        "op",
        "manifest",
        "job_id",
        "root",
        "entry_id",
        "offset",
        "data_base64",
        "limit",
        "path",
        "bytes",
        "rev",
    ];
    let Some(transfer) = arguments.get("transfer") else {
        if action == "job_status" {
            return Err(reject(
                "wiki job_status requires a transfer object — never sent",
            ));
        }
        return Ok(());
    };
    if action == "write" && (arguments.contains_key("text") || arguments.contains_key("if_rev")) {
        return Err(reject(
            "wiki write transfer cannot be combined with text — never sent",
        ));
    }
    let object = transfer
        .as_object()
        .ok_or_else(|| reject("wiki transfer must be an object — never sent"))?;
    if let Some(key) = object.keys().find(|key| !KEYS.contains(&key.as_str())) {
        return Err(reject(format!(
            "wiki {action} transfer field '{key}' is not allowed — never sent"
        )));
    }
    let op = object.get("op").and_then(Value::as_str).unwrap_or("");
    let allowed: &[&str] = match action {
        "write" => &["begin", "chunk", "apply", "finish"],
        "job_status" => &["status", "export"],
        _ => &[],
    };
    if !allowed.contains(&op) {
        return Err(reject(format!(
            "wiki {action} transfer op '{op}' is not allowed — never sent"
        )));
    }
    let path = arguments.get("path").and_then(Value::as_str).unwrap_or("");
    if crate::wiki::normalize(path).ok().as_deref() != Some(path) || path.is_empty() {
        return Err(reject(
            "wiki transfer path must be a canonical nonempty wiki path — never sent",
        ));
    }
    match op {
        "begin" => {
            let root = object
                .get("manifest")
                .and_then(|manifest| manifest.get("root"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if root != path {
                return Err(reject(
                    "wiki transfer manifest root must match path — never sent",
                ));
            }
            let entries = object
                .get("manifest")
                .and_then(|manifest| manifest.get("entries"))
                .and_then(Value::as_array);
            let Some(entries) = entries else {
                return Err(reject("wiki transfer begin requires entries — never sent"));
            };
            for entry in entries {
                let relative = entry.get("path").and_then(Value::as_str).unwrap_or("");
                if relative.is_empty()
                    || relative.starts_with('/')
                    || crate::wiki::normalize(relative).ok().as_deref() != Some(relative)
                {
                    return Err(reject(
                        "wiki transfer entry path must be canonical and relative — never sent",
                    ));
                }
            }
        }
        "chunk" | "apply" | "finish" | "status" => {
            if object.get("root").and_then(Value::as_str) != Some(path) {
                return Err(reject("wiki transfer root must match path — never sent"));
            }
        }
        "export" if object.get("path").and_then(Value::as_str) != Some(path) => {
            return Err(reject(
                "wiki export path must match the outer path — never sent",
            ));
        }
        _ => {}
    }
    Ok(())
}

const RECONCILE_WIKI_UPLOAD: &str = "the upload may or may not have been recorded — list the parent path with `cadence wiki ls` before uploading it again";

/// A wiki upload whose request was sent but whose answer was lost, oversized
/// or unreadable: the blob may already be stored, so the outcome is unknown
/// and the caller lists the parent path before uploading again.
fn upload_outcome_unknown(detail: &str) -> Error {
    Error::unknown(format!(
        "{detail} — {RECONCILE_WIKI_UPLOAD}. Nothing was retried"
    ))
}

/// CAD-913: one `POST /__platform/wiki/upload` multipart request — the same
/// bearer and a fresh `wiki.write` envelope as `call_once`. The envelope rides
/// in the `X-Cadence-Wiki-Envelope` header (never logged); the body carries
/// `version`, `action=write_blob` and `path` as form fields and the bytes in
/// one `file` part. Returns `(status, retry_after, body)` like `post`, so the
/// caller applies the same `classify` verdicts (wake, conflict, refusal). The
/// refusal path never surfaces the raw body.
fn upload_once(
    target: &RemoteTarget,
    cred: &Credential,
    logical_path: &str,
    file_name: &str,
    bytes: &[u8],
    deadline: Instant,
) -> Result<(u16, Option<u64>, Option<Value>)> {
    let envelope = authorize(
        target,
        cred,
        Surface::Wiki,
        "",
        &["wiki.write"],
        request_timeout(deadline, AUTH_TIMEOUT)?,
    )?;
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| reject("unable to create upload boundary"))?;
    let boundary = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random);
    let fields = [
        ("version", WIKI_VERSION),
        ("action", "write_blob"),
        ("path", logical_path),
    ];
    let body = crate::wiki::upload::build_multipart(&boundary, &fields, file_name, bytes);
    let timeout = request_timeout(deadline, CALL_TIMEOUT)?;
    let builder = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None);
    let response = crate::issuer_transport::agent(builder)
        .post(format!("{}/__platform/wiki/upload", target.endpoint))
        .header("Authorization", format!("Bearer {}", cred.access_token))
        .header("X-Cadence-Wiki-Envelope", envelope.as_str())
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .send(&body[..])
        .map_err(|_| upload_outcome_unknown("remote request failed"))?;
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
        .read_to_end(&mut bytes)
        .map_err(|_| upload_outcome_unknown("the upload answer could not be read"))?;
    if bytes.len() as u64 > MAX_BODY {
        return Err(upload_outcome_unknown("remote response too large"));
    }
    Ok((status, retry_after, serde_json::from_slice(&bytes).ok()))
}

/// CAD-913 `wiki upload`: send one local file (already read and size-checked
/// by `wiki::upload::read_local_file`) to the remote wiki at `logical_path`.
/// Without `overwrite`, the parent is listed first and an existing name is
/// refused before any upload. The wake loop and verdicts match `call_verb`.
/// The bearer and the envelope are never printed.
///
/// The overwrite check is advisory, not atomic: a file created between the
/// listing and the upload is replaced. Closing that needs a server-side
/// create-only precondition, which the upload route does not send yet.
pub fn upload_file(
    target: &RemoteTarget,
    logical_path: &str,
    file_name: &str,
    bytes: &[u8],
    overwrite: bool,
    wake_timeout: u64,
    note: impl Fn(&str),
) -> Result<Value> {
    let dir = auth_dir(None).map_err(|_| {
        reject("remote credential directory is unavailable — set HOME or XDG_CONFIG_HOME")
    })?;
    upload_file_in(
        &dir,
        target,
        logical_path,
        file_name,
        bytes,
        overwrite,
        wake_timeout,
        note,
    )
}

/// CAD-913: does the parent listing show `name`? Fails closed on an allowlist:
/// the listing is complete only when it is an object whose keys are exactly
/// `path` and `entries`, with `entries` an array. Any other key (a paging or
/// truncation field such as `next_token`, which a denylist would miss), a
/// missing `entries`, or a non-object body means the listing may be partial,
/// so a name absent from it proves nothing. The error never includes the
/// listing contents.
pub(super) fn listing_taken(body: &Value, name: &str) -> std::result::Result<bool, &'static str> {
    const KNOWN: &[&str] = &["path", "entries"];
    const INCOMPLETE: &str = "the listing may be incomplete";
    let object = body.as_object().ok_or(INCOMPLETE)?;
    if object.len() != KNOWN.len() || object.keys().any(|k| !KNOWN.contains(&k.as_str())) {
        return Err(INCOMPLETE);
    }
    let items = object["entries"].as_array().ok_or(INCOMPLETE)?;
    Ok(items.iter().any(|e| e["name"].as_str() == Some(name)))
}

/// `upload_file` with the credential dir injectable, so the test points it at
/// a fixture and never touches the real config dir.
#[allow(clippy::too_many_arguments)]
pub(super) fn upload_file_in(
    dir: &Path,
    target: &RemoteTarget,
    logical_path: &str,
    file_name: &str,
    bytes: &[u8],
    overwrite: bool,
    wake_timeout: u64,
    note: impl Fn(&str),
) -> Result<Value> {
    if super::agent_credential::bound_session().is_some_and(|s| s.require_agent) {
        return Err(Error::invalid(
            "reviewer_read_only",
            "A managed review session cannot upload wiki files using the member login.",
        ));
    }
    // The sent bytes are fixed for the whole command. The digest is computed
    // lazily, once: a preflight, capability or deadline refusal before the
    // first dispatched upload never hashes them, and a wake retry reuses it.
    let mut expected = None;
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(wake_timeout))
        .ok_or_else(|| reject("invalid wake timeout"))?;
    if wake_timeout == 0 {
        return Err(Error::busy_coded(
            "waking",
            format!(
                "org '{}' is still waking after {}s — retry, or pass a \
                 larger --wake-timeout",
                target.org, wake_timeout
            ),
        ));
    }
    if !overwrite {
        let (parent, name) = crate::wiki::upload::split_logical(logical_path);
        let mut args = Map::new();
        args.insert("path".into(), json!(parent));
        let listing = call_verb_until(
            target,
            "enumerate",
            args,
            deadline,
            wake_timeout,
            dir,
            &note,
            std::thread::sleep,
        )?;
        let RemoteAnswer::Ok(body) = listing else {
            return Err(reject("remote listing answered a conflict"));
        };
        let taken = listing_taken(&body, &name).map_err(|why| {
            reject(format!(
                "wiki upload refused: cannot prove '{logical_path}' is free ({why}); \
                 pass --overwrite to replace it. Nothing was sent"
            ))
        })?;
        if taken {
            return Err(reject(format!(
                "wiki upload refused: '{logical_path}' already exists; pass --overwrite \
                 to replace it. Nothing was sent"
            )));
        }
    }
    loop {
        request_timeout(deadline, AUTH_TIMEOUT)?;
        let cred = renewed_credential(dir, target, deadline)?;
        if !cred.capabilities.is_empty() && !cred.capabilities.iter().any(|c| c == "wiki.write") {
            return Err(reject(
                "wiki upload needs the wiki.write capability, which this remote login \
                 lacks — nothing was sent",
            ));
        }
        if Instant::now() >= deadline {
            return Err(Error::busy_coded(
                "timeout",
                "remote command deadline elapsed during session renewal",
            ));
        }
        // Digest the bytes immediately before the first dispatched upload —
        // every refusal above returns without hashing — and reuse it on a wake
        // retry.
        let (expected_sha256, expected_size) =
            expected.get_or_insert_with(|| (Sha256::digest(bytes), bytes.len() as u64));
        let (status, retry_after, body) =
            upload_once(target, &cred, logical_path, file_name, bytes, deadline)?;
        if let Some(code) = explicit_mutation_uncertainty(body.as_ref()) {
            return Err(upload_outcome_unknown(&format!(
                "the relay reported {code}"
            )));
        }
        // A refusal names the status and the contract's error code only: the
        // raw body could carry anything, so it is never echoed.
        let conflict = status == 409 && body.as_ref().is_some_and(|b| b.get("conflict").is_some());
        // The upload is a mutation: a 5xx with no pre-forward proof, or a 2xx
        // without an object receipt, may follow a stored blob. Its outcome is
        // unknown — the caller lists the parent path before uploading again.
        let after_forward = post_forward_failure(status, body.as_ref(), false);
        let unusable_success = (200..300).contains(&status) && !is_object_body(body.as_ref());
        if !(200..300).contains(&status) && status != 503 && !conflict {
            // CAD-1434: the gateway envelope is `{ok:false,error:{code}}`; the
            // decoder reads it (the old top-level read always fell through).
            if after_forward {
                return Err(upload_outcome_unknown(&format!(
                    "the relay answered HTTP {status}"
                )));
            }
            return Err(refusal_error(status, body.as_ref()));
        }
        if unusable_success {
            return Err(upload_outcome_unknown(
                "remote answer was not a usable receipt",
            ));
        }
        // The receipt must name the bytes and path this call sent: the digest
        // of the exact bytes, the tenant text variant's size plus rev, or the
        // native committed write. A 2xx without one proves nothing.
        if (200..300).contains(&status)
            && !body.as_ref().is_some_and(|reply| {
                upload_receipt_correlates(reply, logical_path, &expected_sha256[..], *expected_size)
            })
        {
            return Err(upload_outcome_unknown(
                "remote answer carried no receipt for the bytes and path sent",
            ));
        }
        match classify(status, retry_after, body) {
            Verdict::Done(Err(error)) if after_forward => {
                return Err(upload_outcome_unknown(&error.to_string()));
            }
            Verdict::Done(Err(error)) => return Err(error),
            Verdict::Done(result) => return result,
            Verdict::Conflict(_) => return Err(reject("remote upload conflicted")),
            Verdict::Waking(wait) => {
                let remaining = deadline
                    .checked_duration_since(Instant::now())
                    .filter(|remaining| !remaining.is_zero())
                    .ok_or_else(|| {
                        Error::busy_coded(
                            "waking",
                            format!(
                                "org '{}' is still waking after {}s — retry, or pass a \
                                 larger --wake-timeout",
                                target.org, wake_timeout
                            ),
                        )
                    })?;
                if wait >= remaining {
                    return Err(Error::busy_coded(
                        "waking",
                        format!(
                            "org '{}' is still waking after {}s — retry, or pass a \
                             larger --wake-timeout",
                            target.org, wake_timeout
                        ),
                    ));
                }
                note(&format!("waking {}… ({}s)", target.org, wait.as_secs()));
                std::thread::sleep(wait);
            }
        }
    }
}

/// CAD-2260: a hosted tenant board serves the wiki's text `write`, `read` and
/// `enumerate`, but not the `wiki cp` transfer operations (CAD-914). It answers
/// `job_status` with `501 not_implemented`, and refuses a `write` that carries
/// `transfer` at its argument check with `400 invalid_request`. Neither is an
/// outage or a mistake in the command, so say the board does not serve the
/// copy and name the verbs it does serve.
///
/// Matched by operation, and only the ones a copy opens with: `begin` (an
/// import), an `export` that carries no `rev` (planning; the per-entry byte
/// reads always pin one), and `status` (what `--resume` reads first). A board
/// that serves transfers also answers 400 to a bad chunk or receipt, and a
/// refusal after part of a copy moved is not proof that nothing did, so
/// `chunk`, `apply`, `finish` and a pinned `export` keep the decoded refusal.
/// A 400 counts on `begin` alone, whose manifest this client checked before
/// sending it. `status` is also read after `begin` and by `--wait-index`, so
/// it claims only that nothing was read.
pub(super) fn wiki_copy_unserved(
    verb: &str,
    status: u16,
    code: Option<&str>,
    arguments: &Map<String, Value>,
) -> Option<Error> {
    let transfer = arguments.get("transfer")?;
    let op = transfer.get("op").and_then(Value::as_str)?;
    let outcome = match (verb, op, status, code) {
        ("write", "begin", 400, Some("invalid_request")) | ("write", "begin", 501, _) => "copied",
        ("job_status", "export", 501, _) if transfer.get("rev").is_none() => "copied",
        ("job_status", "status", 501, _) => "read",
        _ => return None,
    };
    // Echo only a code this client names itself, never other board text.
    let shown = match code {
        Some(known @ ("invalid_request" | "not_implemented")) => format!(", {known}"),
        _ => String::new(),
    };
    Some(Error::invalid(
        "not_implemented",
        format!(
            "this workspace's board does not serve `wiki cp` (HTTP {status}{shown}): it predates \
             transfer support, so the board has to be updated first. Until then copy one page at \
             a time: `wiki put <path> --file <file>` writes a text page, `wiki upload` sends a \
             binary file and `wiki cat` reads a page. Nothing was {outcome}"
        ),
    ))
}

/// One refusal a board that serves `wiki cp` (AOS-566) sends for a transfer
/// operation, and the sentence this client prints for it.
pub(super) struct WikiCopyRefusal {
    pub(super) status: u16,
    pub(super) code: &'static str,
    /// The transfer `op`s this row answers; empty answers every op.
    pub(super) ops: &'static [&'static str],
    pub(super) text: &'static str,
}

/// CAD-2261/CAD-2271: the one list of a hosted board's own transfer
/// refusals. [`wiki_copy_refusal`] prints from it and
/// [`is_wiki_copy_refusal`] trusts only its codes, so the two cannot drift.
///
/// CAD-2275: every row is a 4xx, a refusal the board gives before it acts.
/// [`wiki_copy_refusal`] runs before the after-forward 5xx classification,
/// so a 5xx row would be trusted as "nothing changed" when the write may
/// have landed. A test holds this.
pub(super) const WIKI_COPY_REFUSALS: &[WikiCopyRefusal] = &[
    WikiCopyRefusal {
        status: 409,
        code: "destination_changed",
        ops: &[],
        text: "a file this copy would write is already on the board with other content, changed \
               after it was read, or has a folder in its place, so the board refused this copy \
               and wrote nothing new. Copy again with `--update` to replace a changed file. \
               `--update` cannot replace a folder: to copy a file into a folder, name the file \
               inside it (`wiki:<folder>/<name>`)",
    },
    WikiCopyRefusal {
        status: 413,
        code: "payload_too_large",
        ops: &[],
        text: "a file in this copy, or the copy as a whole, is larger than this board accepts \
               through `wiki cp`, so it refused this copy and wrote nothing new. Send a large \
               binary file on its own with `wiki upload`, split a long page, or copy fewer files \
               at a time",
    },
    WikiCopyRefusal {
        status: 409,
        code: "job_conflict",
        ops: &[],
        text: "the board already holds this job id for a different copy (another source, \
               destination or member), so it refused the job and wrote nothing new. Copy again \
               without `--resume` to start a new job",
    },
    WikiCopyRefusal {
        status: 400,
        code: "manifest_invalid",
        ops: &[],
        text: "the board does not accept this copy's file list: a name, path, kind or size is \
               outside what it allows, for example a path longer than its limit. It wrote \
               nothing new; rename or leave out that file and copy again",
    },
    WikiCopyRefusal {
        status: 400,
        code: "transfer_invalid",
        ops: &[],
        text: "the board refused this request as malformed or out of range and changed nothing. \
               If it repeats, update this Cadence client; the board may need an update too",
    },
    WikiCopyRefusal {
        status: 404,
        code: "not_found",
        ops: &["export"],
        text: "the board has no readable page or folder at that path for this login",
    },
    WikiCopyRefusal {
        status: 404,
        code: "not_found",
        ops: &["status"],
        text: "the board has no such copy job for this login and destination: it may have been \
               removed after being left idle, started for another destination, or belong to \
               someone else. Copy again without `--resume`",
    },
    // Mid-job, the job wrapper adds the job id and what to try next.
    WikiCopyRefusal {
        status: 404,
        code: "not_found",
        ops: &["chunk", "apply", "finish"],
        text: "the board no longer has this copy job for this login",
    },
    WikiCopyRefusal {
        status: 409,
        code: "stage_incomplete",
        ops: &[],
        text: "the board has not received all of this file's bytes yet, so the rest still has \
               to be sent",
    },
    WikiCopyRefusal {
        status: 409,
        code: "entries_pending",
        ops: &[],
        text: "the board still has files in this job that were not applied",
    },
    WikiCopyRefusal {
        status: 409,
        code: "chunk_conflict",
        ops: &[],
        text: "the bytes sent for this file differ from what the board already holds for it, \
               usually because two runs of the same job overlapped or the local file changed",
    },
    WikiCopyRefusal {
        status: 409,
        code: "job_closed",
        ops: &[],
        text: "this copy job is already finished",
    },
    WikiCopyRefusal {
        status: 409,
        code: "entry_decided",
        ops: &[],
        text: "the board already settled this file in this job",
    },
    WikiCopyRefusal {
        status: 409,
        code: "revision_changed",
        ops: &[],
        text: "the file changed on the board while it was being copied out; copy it out again \
               with `--update` to replace what was already written",
    },
];

/// CAD-2271: whether `code` is a hosted board's own transfer refusal, that
/// is, one with a row in [`WIKI_COPY_REFUSALS`]. On the hosted path only
/// [`wiki_copy_refusal`] gives a transfer error one of these codes, and the
/// board answered it before it changed anything.
pub(crate) fn is_wiki_copy_refusal(code: &str) -> bool {
    WIKI_COPY_REFUSALS.iter().any(|row| row.code == code)
}

/// Every code with a row in [`WIKI_COPY_REFUSALS`], for the copy client's
/// tests.
#[cfg(test)]
pub(crate) fn wiki_copy_refusal_codes() -> impl Iterator<Item = &'static str> {
    WIKI_COPY_REFUSALS.iter().map(|row| row.code)
}

/// CAD-2261: a board that serves `wiki cp` (AOS-566) refuses a transfer
/// operation with a code of its own. Say what happened and what to do, keep
/// the board's code as the error's code, and never show the board's text.
///
/// Only a request that carries `transfer` is mapped: a text `wiki put` shares
/// the `write` verb, and the board's request cap answers it with
/// `413 payload_too_large` too. A transfer-serving board never answers a
/// transfer operation with `invalid_request` or 501, so this never meets the
/// "does not serve" answers of [`wiki_copy_unserved`], which runs first. The
/// board's limits are its own: no number is named here.
pub(super) fn wiki_copy_refusal(
    verb: &str,
    status: u16,
    code: Option<&str>,
    arguments: &Map<String, Value>,
) -> Option<Error> {
    if !matches!(verb, "write" | "job_status") {
        return None;
    }
    let op = arguments
        .get("transfer")?
        .get("op")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let code = code?;
    let row = WIKI_COPY_REFUSALS.iter().find(|row| {
        row.status == status && row.code == code && (row.ops.is_empty() || row.ops.contains(&op))
    })?;
    Some(Error::invalid(
        row.code,
        format!("{} ({}, HTTP {status})", row.text, row.code),
    ))
}
