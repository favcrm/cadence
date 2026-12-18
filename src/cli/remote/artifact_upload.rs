use super::super::*;
use super::unavailable;
use cadence_agent::wiki::cli::WikiAction;

/// `cadence wiki …` → the contract action (CAD-1401). `ls` and `search` are
/// `enumerate` (search carries `q`, ls does not), `cat` is `read`, a text
/// `put` is `write`. The argument names are the local CLI's own. Blob upload,
/// index, mkdir/mv/rm and history have no remote mapping and refuse here.
pub(super) fn wiki_for(
    action: &WikiAction,
    command_path: Option<&str>,
) -> Result<(&'static str, serde_json::Map<String, Value>)> {
    let mut args = serde_json::Map::new();
    let verb = match action {
        WikiAction::Upload { .. } => {
            return Err(Error::rejected("wiki upload is sent by its own path"));
        }
        WikiAction::Cp { .. } => {
            return Err(Error::rejected("wiki cp is sent by its own path"));
        }
        WikiAction::Ls { path } => {
            args.insert("path".into(), json!(path.clone().unwrap_or_default()));
            "enumerate"
        }
        WikiAction::Search { q, path, .. } => {
            args.insert("q".into(), json!(q.join(" ")));
            args.insert("path".into(), json!(path.clone().unwrap_or_default()));
            "enumerate"
        }
        WikiAction::Cat {
            path,
            offset,
            bytes,
            rev,
            ..
        } => {
            args.insert("path".into(), json!(path));
            if let Some(offset) = offset {
                args.insert("offset".into(), json!(offset));
            }
            if let Some(bytes) = bytes {
                args.insert("bytes".into(), json!(bytes));
            }
            if let Some(rev) = rev {
                args.insert("rev".into(), json!(rev));
            }
            "read"
        }
        WikiAction::Put {
            path,
            text,
            file,
            blob,
            if_rev,
        } => {
            if *blob {
                return Err(Error::rejected(
                    "remote `wiki put --blob` is not available in this build — blob upload \
                     is out of scope; nothing was sent",
                ));
            }
            // The text is read client-side, as `issue new --file` does: a
            // remote caller has no master confinement, and `-` is stdin.
            let body = match (text, file) {
                (Some(t), _) => t.clone(),
                (None, Some(f)) if f.as_os_str() == "-" => {
                    std::io::read_to_string(std::io::stdin())?
                }
                (None, Some(f)) => std::fs::read_to_string(f).map_err(|e| {
                    Error::rejected(format!(
                        "wiki put --file {}: cannot read it locally: {e}",
                        f.display()
                    ))
                })?,
                (None, None) => std::io::read_to_string(std::io::stdin())?,
            };
            args.insert("path".into(), json!(path));
            args.insert("text".into(), json!(body));
            if let Some(rev) = if_rev {
                args.insert("if_rev".into(), json!(rev));
            }
            "write"
        }
        _ => return Err(unavailable(command_path)),
    };
    Ok((verb, args))
}

/// CAD-913: `wiki upload <file> <path>` on a remote org. Every local check
/// runs before a request: the logical path, the regular-file and symlink
/// refusal, and the 15 MiB cap. A refused file sends nothing. The reply is
/// the remote's JSON body.
pub(super) fn upload(
    target: &cadence_agent::remote_cli::RemoteTarget,
    file: &std::path::Path,
    path: &str,
    overwrite: bool,
    wake_timeout: u64,
) -> Result<i32> {
    use cadence_agent::wiki::upload::{
        logical_upload_path, part_file_name, read_local_file, UPLOAD_CAP_BYTES,
    };
    let logical = logical_upload_path(path)?;
    let bytes = read_local_file(file, UPLOAD_CAP_BYTES)?;
    let name = part_file_name(logical.rsplit('/').next().unwrap_or("upload"));
    let out = cadence_agent::remote_cli::upload_file(
        target,
        &logical,
        &name,
        &bytes,
        overwrite,
        wake_timeout,
        eprint_line,
    )
    .inspect_err(|error| {
        if error.kind() == "busy" && error.code() == Some("waking") {
            eprint_line(&json!({"kind": "busy", "state": "waking"}).to_string());
        }
    })?;
    print_json(&out);
    Ok(0)
}

/// A version's size on a hosted org; the server refuses more.
const ARTIFACT_MAX_BYTES: u64 = 10 * 1024 * 1024;

/// AOS-346: `cadence artifact` on a hosted org. The server decides who may see
/// what from the credential; nothing here names an actor or a scope.
pub(super) fn artifact(
    target: &cadence_agent::remote_cli::RemoteTarget,
    action: &super::artifact::ArtifactAction,
    wake_timeout: u64,
) -> Result<i32> {
    use super::artifact::ArtifactAction;
    use cadence_agent::remote_cli::{call_verb, upload_artifact, ArtifactUpload, RemoteAnswer};
    let deadline = std::time::Instant::now()
        .checked_add(std::time::Duration::from_secs(wake_timeout))
        .ok_or_else(|| Error::usage("invalid wake timeout"))?;
    let read = |verb: &str, args: serde_json::Map<String, Value>| -> Result<Value> {
        match call_verb(target, verb, args, deadline, wake_timeout, eprint_line)? {
            RemoteAnswer::Ok(body) => Ok(body),
            RemoteAnswer::Conflict(_) => Err(Error::rejected("remote read answered a conflict")),
        }
    };
    match action {
        ArtifactAction::Put {
            kind,
            title,
            file,
            id,
            issue,
            label,
            customer,
        } => {
            if cadence_agent::master::caller_is_master() {
                return Err(Error::rejected(
                    "the master puts artifacts on its own board; nothing was sent",
                ));
            }
            let bytes = cadence_agent::wiki::upload::read_local_file(file, ARTIFACT_MAX_BYTES)?;
            let name = file
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "artifact".into());
            let title = title.join(" ");
            let out = upload_artifact(
                target,
                &ArtifactUpload {
                    kind,
                    title: &title,
                    id: id.as_deref(),
                    issue: issue.as_deref(),
                    label: label.as_deref(),
                    customer: customer.as_deref(),
                    file_name: &cadence_agent::wiki::upload::part_file_name(&name),
                    bytes: &bytes,
                },
                wake_timeout,
                eprint_line,
            )?;
            print_json(&out);
            Ok(0)
        }
        ArtifactAction::Find {
            q,
            label,
            customer,
            kind,
            limit,
        } => {
            let mut args = serde_json::Map::new();
            for (key, value) in [
                ("q", q),
                ("label", label),
                ("customer", customer),
                ("kind", kind),
            ] {
                if let Some(value) = value {
                    args.insert(key.into(), json!(value));
                }
            }
            if let Some(limit) = limit {
                args.insert("limit".into(), json!(limit));
            }
            let out = read("artifact_find", args)?;
            print_json(&out);
            Ok(0)
        }
        // CAD-2286: the type list is also the probe that decides whether the
        // document lifecycle is available here.
        ArtifactAction::Types => {
            print_json(&read("document_types", serde_json::Map::new())?);
            Ok(0)
        }
        // The probe, the submit and the probe-then-submit race are in
        // `remote_cli::submit_document`.
        ArtifactAction::Submit { id } => {
            print_json(&cadence_agent::remote_cli::submit_document(
                target,
                id,
                deadline,
                wake_timeout,
                eprint_line,
            )?);
            Ok(0)
        }
        ArtifactAction::Show { id, version, out } => {
            let Some(path) = out else {
                if version.is_some() {
                    return Err(Error::usage(
                        "--version selects the bytes to write; pass --out <new file>",
                    ));
                }
                let mut args = serde_json::Map::new();
                args.insert("id".into(), json!(id));
                let found = read("artifact_show", args)?;
                print_json(&found);
                return Ok(0);
            };
            fn malformed_page() -> Error {
                Error::rejected(
                    "remote answered a malformed or inconsistent artifact page; nothing was written",
                )
            }
            let mut bytes = Vec::new();
            let mut pinned = version.map(u64::from);
            let mut pinned_total: Option<usize> = None;
            let mut pinned_digest: Option<[u8; 64]> = None;
            let file = loop {
                let mut args = serde_json::Map::new();
                args.insert("id".into(), json!(id));
                args.insert("offset".into(), json!(bytes.len()));
                if let Some(version) = pinned {
                    args.insert("version".into(), json!(version));
                }
                let mut body = read("artifact_read", args)?;
                let metadata = body
                    .get("file")
                    .and_then(Value::as_object)
                    .ok_or_else(malformed_page)?;
                if metadata.get("id").and_then(Value::as_str) != Some(id.as_str()) {
                    return Err(malformed_page());
                }
                let page_version = metadata
                    .get("version")
                    .and_then(Value::as_u64)
                    .filter(|v| *v > 0 && *v <= 9_007_199_254_740_991)
                    .ok_or_else(malformed_page)?;
                if pinned.is_some_and(|version| version != page_version) {
                    return Err(malformed_page());
                }
                pinned = Some(page_version);
                let total = body
                    .get("total")
                    .and_then(Value::as_u64)
                    .filter(|total| *total <= ARTIFACT_MAX_BYTES)
                    .and_then(|total| usize::try_from(total).ok())
                    .ok_or_else(malformed_page)?;
                if pinned_total.is_some_and(|expected| expected != total)
                    || body.get("offset").and_then(Value::as_u64) != Some(bytes.len() as u64)
                    || metadata
                        .get("bytes")
                        .is_some_and(|size| size.as_u64() != Some(total as u64))
                {
                    return Err(malformed_page());
                }
                pinned_total = Some(total);
                let digest = metadata
                    .get("digest")
                    .and_then(Value::as_str)
                    .filter(|digest| {
                        digest.len() == 64
                            && digest
                                .bytes()
                                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                    })
                    .ok_or_else(malformed_page)?;
                if let Some(expected) = &pinned_digest {
                    if expected.as_slice() != digest.as_bytes() {
                        return Err(malformed_page());
                    }
                } else {
                    let mut expected = [0; 64];
                    expected.copy_from_slice(digest.as_bytes());
                    pinned_digest = Some(expected);
                }
                let encoded = body
                    .get("content_base64")
                    .and_then(Value::as_str)
                    .ok_or_else(malformed_page)?;
                let remaining = total.checked_sub(bytes.len()).ok_or_else(malformed_page)?;
                if encoded.len() > remaining.div_ceil(3) * 4 {
                    return Err(malformed_page());
                }
                let previous_len = bytes.len();
                use base64::Engine;
                base64::engine::general_purpose::STANDARD
                    .decode_vec(encoded, &mut bytes)
                    .map_err(|_| malformed_page())?;
                if bytes.len() > total || (bytes.len() == previous_len && bytes.len() < total) {
                    return Err(malformed_page());
                }
                if bytes.len() == total {
                    break body["file"].take();
                }
            };
            use sha2::{Digest, Sha256};
            const HEX: &[u8; 16] = b"0123456789abcdef";
            let actual = Sha256::digest(&bytes);
            let expected = pinned_digest.expect("a completed page has a digest");
            if !actual
                .iter()
                .zip(expected.as_chunks::<2>().0.iter())
                .all(|(byte, pair)| {
                    pair[0] == HEX[(byte >> 4) as usize] && pair[1] == HEX[(byte & 0xf) as usize]
                })
            {
                return Err(Error::rejected(
                    "the artifact's bytes do not match its digest. Nothing was written",
                ));
            }
            use std::io::Write;
            #[cfg(unix)]
            use std::os::unix::fs::OpenOptionsExt;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            options.mode(0o600); // An artifact may be private to its creator.
            let mut target_file = options
                .open(path)
                .map_err(|e| Error::rejected(format!("cannot create {}: {e}", path.display())))?;
            if let Err(error) = target_file.write_all(&bytes) {
                let _ = std::fs::remove_file(path);
                return Err(Error::rejected(format!(
                    "cannot write {}: {error}",
                    path.display()
                )));
            }
            print_json(&json!({
                "file": file,
                "written": path.display().to_string(),
            }));
            Ok(0)
        }
    }
}
