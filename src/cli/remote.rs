//! CAD-1019 slice 2: dispatch for a `Remote` org selection — maps the
//! allowlisted local commands to AOS-128 verbs and runs them through
//! [`cadence_agent::remote_cli`]. Anything outside the allowlist is refused
//! *here*, before a request is ever built. Operator-only daemon verbs never
//! map.
//! `issue project policy` is `project_policy_read` (bare) or `project_policy`
//! (with `--visibility`); `project new` is `project_new` and `issue project ls`
//! is `project_ls` on a hosted org, while `issue project add`/`set-remote` stay local.

mod agent;
mod app;
mod blob_cat;
mod connection;
mod delivery;
mod document_template;
mod issue;
pub(super) mod issue_query;
mod issue_text;
mod master;
mod media_artifact;
mod merge_gate;
mod message;
mod platform;
mod project;
mod review_assignments;
mod team;
mod utility;

use super::*;
#[cfg(test)]
use blob_cat::collect_remote_blob;
use blob_cat::remote_blob_cat;
use cadence_agent::remote_cli::RemoteTarget;
use cadence_agent::wiki::cli::WikiAction;
use cadence_ops::remote_migration::MigrationCommand;
use document_template::{remote_document, remote_template};
use media_artifact::remote_platform_artifact;
#[cfg(test)]
use media_artifact::{
    collect_platform_artifact, PLATFORM_MEDIA_ARTIFACT_MAX_BYTES, PLATFORM_VIDEO_ARTIFACT_MAX_BYTES,
};
use merge_gate::{merge_gate, refuse_managed};
use std::path::PathBuf;

/// The hosted request a family builder produces.
pub(super) type Built = (&'static str, serde_json::Map<String, Value>);

/// Inputs a family builder needs from the dispatcher.
pub(super) struct Ctx<'a> {
    pub command_path: Option<&'a str>,
}

fn unsupported(verb: &str, flag: &str, why: &str) -> Error {
    Error::rejected(format!("remote `{verb}` cannot {flag} — {why}"))
}

/// `cadence <verb>` → AOS-128 `(verb, arguments)`. Every returned verb is
/// in `remote_cli::REMOTE_VERBS` or `remote_cli::WIKI_ACTIONS`; every argument value is a primitive the
/// server's `arguments` object accepts. A command outside the set — or a
/// flag that cannot cross the wire faithfully — refuses locally; nothing
/// is sent (contract I2: an allowlist, not a tunnel).
fn verb_for(command: &Commands, command_path: Option<&str>) -> Result<Built> {
    let ctx = Ctx { command_path };
    match command {
        Commands::Agent { action } => agent::build(action, &ctx),
        Commands::App { action } => app::build(action, &ctx),
        Commands::Channel { action } => message::channel(action),
        Commands::Connection { action } => connection::build(action, &ctx),
        Commands::Delivery { action } => delivery::build(action, &ctx),
        Commands::Issue { action } => issue::build(action, &ctx),
        Commands::Master { action } => master::build(action, &ctx),
        Commands::Message { action } => message::build(action, &ctx),
        Commands::MyWork => Ok(("my_work", serde_json::Map::new())),
        Commands::Platform { action } => platform::build(action, &ctx),
        Commands::Project { action } => project::build(action),
        Commands::Routine { action } => utility::routine(action, &ctx),
        Commands::Status {
            group, all, watch, ..
        } => utility::status(group.as_deref(), *all, *watch),
        Commands::Team { action } => team::build(action),
        Commands::Wiki { action } => wiki_for(action, command_path),
        Commands::WorkspaceSkill { action } => super::workspace_skill::request(action),
        Commands::Send {
            alias,
            to,
            text,
            file,
            message,
            reply_to,
            task,
            ready,
            force,
            nudge,
            steer,
            wait,
        } => message::send(message::SendArgs {
            alias,
            to,
            text,
            file,
            message,
            reply_to,
            task,
            ready,
            force,
            nudge,
            steer,
            wait,
        }),
        Commands::Inbox {
            alias,
            action,
            peek,
            after,
            wait,
            follow,
            reader,
            exec,
            exec_retry_ms,
            exec_timeout_ms,
            exec_max_failures,
        } => message::inbox(message::InboxArgs {
            alias,
            action,
            peek,
            after,
            wait,
            follow,
            reader,
            exec,
            exec_retry_ms,
            exec_timeout_ms,
            exec_max_failures,
        }),
        _ => Err(unavailable(command_path)),
    }
}

/// The hosted reply-token grammar (`[A-Za-z0-9_.:-]{1,128}`), checked here so
/// a bad `--request` never reaches a paid call.
fn valid_platform_handle(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b':' | b'-'))
}

fn whatsapp_connection_stderr_hint(
    action: &super::connection::WhatsappAction,
    body: &Value,
) -> Option<String> {
    use super::connection::{WhatsappAction, WhatsappProviderArg};
    let url = body
        .pointer("/data/url")
        .and_then(Value::as_str)
        .filter(|url| url.starts_with("https://"))?;
    match action {
        WhatsappAction::Connect {
            provider: WhatsappProviderArg::Linked,
        } => {
            if body
                .pointer("/data/alreadyConnected")
                .and_then(Value::as_bool)
                == Some(true)
            {
                Some(format!(
                    "Linked WhatsApp is already connected. Open Cadence WhatsApp Settings to manage or pause ($0/mo):\n  {url}"
                ))
            } else {
                Some(format!(
                    "Open Cadence WhatsApp Settings in your browser to scan the pairing QR code (no browser was opened here and no QR secret is printed):\n  {url}"
                ))
            }
        }
        _ => None,
    }
}

fn platform_request_key(
    tool: &str,
    query: Option<&Value>,
    body: Option<&Value>,
    connection: Option<&str>,
    request: Option<&str>,
) -> Result<String> {
    match request {
        Some(request) if valid_platform_handle(request) => Ok(request.to_owned()),
        Some(_) => Err(Error::invalid(
            "platform_call",
            "request must be 1-128 of A-Z a-z 0-9 _ . : -",
        )),
        None => Ok(platform_replay_key(tool, query, body, connection)),
    }
}

fn valid_media_job_id(value: &str) -> bool {
    value.strip_prefix("med_").is_some_and(|rest| {
        !rest.is_empty()
            && rest.len() <= 80
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    })
}

fn valid_media_artifact_ref(value: &str) -> bool {
    let Some((job_id, digest)) = value.split_once('.') else {
        return false;
    };
    valid_media_job_id(job_id)
        && digest.len() == 64
        && digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_platform_tool_slug(value: &str) -> bool {
    let mut bytes = value.bytes();
    value.len() <= 128
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && bytes.all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-')
        })
}

/// CAD-1678: the reply key a hosted tool call replays under. The relay body
/// has no header channel, so the token rides in the arguments; deriving it
/// from the tool and its input means a resubmitted identical call reads the
/// door's recorded outcome instead of charging a second time, while a
/// different input is a different call.
fn platform_replay_key(
    tool: &str,
    query: Option<&Value>,
    body: Option<&Value>,
    connection: Option<&str>,
) -> String {
    use sha2::{Digest, Sha256};
    #[derive(serde::Serialize)]
    struct Material<'a> {
        // The field order preserves the existing BTreeMap serialization.
        body: Option<&'a Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        connection: Option<&'a str>,
        query: Option<&'a Value>,
        tool: &'a str,
    }
    struct HashWriter(Sha256);
    impl std::io::Write for HashWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = HashWriter(Sha256::new());
    serde_json::to_writer(
        &mut writer,
        &Material {
            body,
            connection,
            query,
            tool,
        },
    )
    .expect("JSON values serialize to the hash writer");
    format!("pcli_{:x}", writer.0.finalize())
}

/// The tenant's own cap on a ticket message, so an oversized one stays off the wire.
const TICKET_MESSAGE_BYTES: usize = 16_000;

/// A role on a ticket: a free label, in the tenant's grammar.
/// One link request, validated where the answer is already known: the four
/// kinds are fixed, an id must satisfy the shared grammar, and a self-link is
/// always refused. All three cost a round trip otherwise, and each says
/// nothing was sent. Nothing is trimmed: a value the board would refuse must
/// be refused here rather than quietly repaired into a different write.
fn link_args(
    args: &mut serde_json::Map<String, Value>,
    id: &str,
    kind: &str,
    target: &str,
    action: &str,
) -> Result<()> {
    if !matches!(kind, "blocked_by" | "relates" | "parent" | "duplicate_of") {
        return Err(Error::rejected(format!(
            "unknown link kind '{kind}' — use blocked_by, relates, parent or \
             duplicate_of; nothing was sent"
        )));
    }
    for (label, value) in [("issue", id), ("target", target)] {
        if !cadence_core::issue::valid_id(value) {
            return Err(Error::rejected(format!(
                "invalid {label} id '{value}' — expected <PREFIX>-<n> like CAD-16; \
                 nothing was sent"
            )));
        }
    }
    if id == target {
        return Err(Error::rejected(format!(
            "a ticket cannot {action} itself ({id}); nothing was sent"
        )));
    }
    args.insert("id".into(), json!(id));
    args.insert("kind".into(), json!(kind));
    args.insert("target".into(), json!(target));
    Ok(())
}

fn ticket_role<'a>(value: &'a str, flag: &str) -> Result<&'a str> {
    let mut chars = value.chars();
    let shaped = chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && value.len() <= 32;
    if shaped {
        Ok(value)
    } else {
        Err(Error::rejected(format!(
            "{flag} must be a role of 1-32 lowercase letters, digits or hyphens, starting \
             with a letter — nothing was sent"
        )))
    }
}

/// A ticket message's stable id, in the tenant's grammar.
fn ticket_message_id(value: &str) -> Result<&str> {
    let mut chars = value.chars();
    let shaped = chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && value.len() <= 64
        && !value.starts_with(cadence_agent::proto::DAEMON_MESSAGE_PREFIX);
    if shaped {
        Ok(value)
    } else {
        Err(Error::rejected(
            "--message must be 1-64 lowercase letters, digits or hyphens, not starting with \
             '-', never `sys-*` — nothing was sent",
        ))
    }
}

/// A `seq` the tenant can compare exactly: it is a JavaScript safe integer there.
fn ticket_seq(value: u64, flag: &str) -> Result<u64> {
    if value < (1 << 53) {
        Ok(value)
    } else {
        Err(Error::rejected(format!(
            "{flag} is too large to be a message seq — nothing was sent"
        )))
    }
}

/// Explain a refusal that a narrowed consent caused (CAD-2213): the credential
/// is valid, it simply never asked for `scope`. Only the uncertain 401 is
/// enriched — an authorization, availability or mutation-uncertain refusal
/// already says something true and is left alone.
fn scope_hint(error: Error, capabilities: &[String], scope: &str, hint: &str) -> Error {
    if capabilities.iter().any(|c| c == scope)
        || !error
            .to_string()
            .contains("did not confirm why it refused the credential")
    {
        return error;
    }
    let carried = if capabilities.is_empty() {
        "none recorded".to_string()
    } else {
        capabilities.join(", ")
    };
    // Replace, never append: a scope gap is a known cause, so leaving the
    // "uncertain 401" text in front would still read as an auth outage.
    Error::rejected(format!(
        "the remote refused this action because this login does not carry `{scope}` \
         (it has: {carried}); run `{hint}` once, then repeat the command. Nothing was sent"
    ))
}
/// `cadence wiki …` → the contract action (CAD-1401). `ls` and `search` are
/// `enumerate` (search carries `q`, ls does not), `cat` is `read`, a text
/// `put` is `write`. The argument names are the local CLI's own. Blob upload,
/// index, mkdir/mv/rm and history have no remote mapping and refuse here.
fn wiki_for(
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
fn upload(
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
fn artifact(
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

/// `wiki ls|cat|search` answers print as the host prints them. The `--json`,
/// `--meta` and `put` forms keep the JSON body. Returns whether it printed.
/// A directory is refused for `cat` (with or without `--meta`), as the local
/// `wiki cat` refuses it.
fn wiki_text(command: &Commands, body: &Value) -> Result<bool> {
    let Commands::Wiki { action } = command else {
        return Ok(false);
    };
    Ok(match action {
        WikiAction::Ls { .. } => {
            cadence_agent::wiki::cli::entries(body);
            true
        }
        WikiAction::Cat { path, .. } if body["kind"] == "dir" => {
            return Err(Error::rejected(format!(
                "wiki cat '{path}' refused: a directory — use `wiki ls`"
            )));
        }
        WikiAction::Cat {
            offset, bytes, rev, ..
        } if offset.is_some() || bytes.is_some() || rev.is_some() => {
            // The daemon already bounded this compact line. Pretty-printing
            // it could push one line over the native tool bound, so this is
            // a deliberate exception to the stdout JSON policy.
            print_line(&serde_json::to_string(body).unwrap_or_default());
            true
        }
        WikiAction::Cat { meta: false, .. } if body["kind"] == "text" => {
            // Raw text: verbatim bytes, no policy, no added newline.
            print_text(body["text"].as_str().unwrap_or(""));
            true
        }
        WikiAction::Search { json: false, .. } => {
            for m in body["matches"].as_array().cloned().unwrap_or_default() {
                print_line(&format!(
                    "{}:{}: {}",
                    m["path"].as_str().unwrap_or(""),
                    m["line"].as_u64().unwrap_or(0),
                    m["text"].as_str().unwrap_or("")
                ));
            }
            true
        }
        _ => false,
    })
}

fn unavailable(command_path: Option<&str>) -> Error {
    let path = command_path.unwrap_or("<command>");
    let listed = "`cadence commands --all` lists every verb this client offers.";
    Error::rejected(format!(
        "`cadence {path}` is not available on a remote org in this build; nothing was sent. {listed}"
    ))
}

/// stdin → the body string for `--file -` on a remote verb — bounded by
/// the same 32 KB cap the hosted route enforces, so an oversized body
/// is refused before a byte crosses.
fn read_stdin_remote(flag: &str) -> Result<String> {
    use std::io::Read;
    let mut buf = Vec::new();
    let cap = cadence_agent::issue::report::BODY_MAX as u64 + 1;
    std::io::stdin()
        .take(cap)
        .read_to_end(&mut buf)
        .map_err(|e| Error::rejected(format!("{flag}: cannot read stdin: {e}")))?;
    if buf.len() as u64 > cap - 1 {
        return Err(Error::rejected(format!(
            "{flag}: body exceeds the 32 KB cap — trim it"
        )));
    }
    String::from_utf8(buf).map_err(|_| Error::rejected(format!("{flag}: body is not UTF-8")))
}

fn atty_remote_stdin() -> bool {
    unsafe { libc::isatty(libc::STDIN_FILENO) == 1 }
}

/// A stable command name for authorization refusals — never a trust decision.
fn name(command: &Commands) -> &'static str {
    match command {
        Commands::Issue { .. } => "issue <verb>",
        Commands::Agent { .. } => "agent <verb>",
        Commands::Message { .. } => "message <verb>",
        Commands::Send { .. } => "send",
        Commands::Inbox { .. } => "inbox",
        Commands::Status { .. } => "status",
        Commands::Team { .. } => "team <verb>",
        Commands::Channel { .. } => "channel <verb>",
        Commands::Settings { .. } => "settings agents <verb>",
        Commands::Master { .. } => "master <verb>",
        _ => "<command>",
    }
}

/// The placement filter a remote read carries, if any.
fn placement_of(command: &Commands) -> Option<registry::Placement> {
    match command {
        Commands::Status { placement, .. } => placement.map(PlacementArg::placement),
        Commands::Agent {
            action: AgentAction::List { placement, .. },
        } => placement.map(PlacementArg::placement),
        _ => None,
    }
}

fn print_issue_artifact(command: &Commands, body: &Value) -> Result<bool> {
    use base64::Engine;
    use sha2::{Digest, Sha256};

    let Commands::Issue {
        action: cadence_agent::issue::cli::IssueAction::Artifact { id, name },
    } = command
    else {
        return Ok(false);
    };
    let bad = || Error::rejected("hosted artifact response does not match the requested bytes");
    let artifact = body
        .get("artifact")
        .and_then(Value::as_object)
        .ok_or_else(bad)?;
    if !artifact
        .get("ticketId")
        .and_then(Value::as_str)
        .is_some_and(|value| value.eq_ignore_ascii_case(id))
        || artifact.get("name").and_then(Value::as_str) != Some(name.as_str())
    {
        return Err(bad());
    }
    let data = artifact
        .get("data")
        .and_then(Value::as_str)
        .ok_or_else(bad)?;
    if data.len() > 1_398_104 {
        return Err(bad());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|_| bad())?;
    let digest = format!("{:x}", Sha256::digest(&bytes));
    if bytes.len() > 1_048_576
        || artifact.get("size").and_then(Value::as_u64) != Some(bytes.len() as u64)
        || artifact.get("sha256").and_then(Value::as_str) != Some(digest.as_str())
    {
        return Err(bad());
    }
    // Raw artifact bytes: no JSON policy, no re-encoding. A reader that
    // stopped early already has what it asked for, so it is not a failed
    // download; any other stdout fault still fails the command.
    write_stdout(&bytes)?;
    Ok(true)
}

fn print_issue_bundle(command: &Commands, org: &str, body: &Value) -> Result<bool> {
    let Commands::Issue {
        action: cadence_agent::issue::cli::IssueAction::Bundle { json: false, .. },
    } = command
    else {
        return Ok(false);
    };
    let md = cadence_ops::local_assignment::delivery::render_pull_task_bundle_markdown(body, org);
    write_stdout(md.as_bytes())?;
    Ok(true)
}

fn support_receipt(value: &Value) -> bool {
    let id = value.get("id").and_then(Value::as_str).unwrap_or("");
    id.len() == 20
        && id.starts_with("SUP-")
        && id[4..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
        && value.get("subject").and_then(Value::as_str).is_some()
        && matches!(
            value.get("impact").and_then(Value::as_str),
            Some("blocked" | "degraded" | "question")
        )
        && matches!(
            value.get("status").and_then(Value::as_str),
            Some("open" | "in_progress" | "resolved")
        )
        && matches!(
            value.get("source").and_then(Value::as_str),
            Some("board" | "cli" | "mcp")
        )
        && value.get("createdAt").and_then(Value::as_i64).is_some()
        && value.get("updatedAt").and_then(Value::as_i64).is_some()
}

fn support(
    target: RemoteTarget,
    action: &super::commands::SupportAction,
    timeout: u64,
) -> Result<i32> {
    use super::commands::SupportAction;
    use std::io::Read;
    // This transport spends the stored member login, not an agent credential.
    if target.identity.is_some()
        || std::env::var_os("CADENCE_ALIAS").is_some()
        || std::env::var_os("CADENCE_GRANT_TOKEN").is_some()
    {
        return Err(Error::rejected(
            "remote `support` refused for a managed caller: use the Board or CLI from an authorized human session. Nothing was sent",
        ));
    }
    cadence_agent::remote_cli::refuse_non_human_actor(Some(&target), "support")?;
    let (method, suffix, body) = match action {
        SupportAction::New {
            subject,
            impact,
            file,
            request_id,
        } => {
            let reader: Box<dyn Read> = if file.as_os_str() == "-" {
                Box::new(std::io::stdin())
            } else {
                Box::new(
                    std::fs::File::open(file)
                        .map_err(|_| Error::rejected("cannot open support description file"))?,
                )
            };
            let mut bytes = Vec::new();
            reader
                .take(16_001)
                .read_to_end(&mut bytes)
                .map_err(|_| Error::rejected("cannot read support description"))?;
            if bytes.len() > 16_000 {
                return Err(Error::rejected("support description is too long"));
            }
            let description = String::from_utf8(bytes)
                .map_err(|_| Error::rejected("support description must be UTF-8"))?;
            let request_id = request_id.unwrap_or_else(uuid::Uuid::new_v4);
            eprintln!("support request id: {request_id} (retain for --request-id if the outcome is unknown)");
            (
                "POST",
                String::new(),
                Some(json!({
                    "requestId": request_id.to_string(),
                    "subject": subject,
                    "impact": impact.as_str(),
                    "description": description,
                })),
            )
        }
        SupportAction::Status { id } => {
            if id.len() != 20
                || !id.starts_with("SUP-")
                || !id[4..]
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
            {
                return Err(Error::rejected(
                    "support case id must be SUP- followed by 16 uppercase hex digits",
                ));
            }
            ("GET", format!("/{id}"), None)
        }
        SupportAction::Ls { offset } => ("GET", format!("?offset={offset}"), None),
    };
    let answer = cadence_agent::remote_cli::support_request(
        &target,
        method,
        &suffix,
        body.as_ref(),
        timeout,
    )?;
    let valid = match action {
        SupportAction::New { impact, .. } => {
            support_receipt(&answer) && answer["impact"] == impact.as_str()
        }
        SupportAction::Status { id } => support_receipt(&answer) && answer["id"] == *id,
        SupportAction::Ls { .. } => {
            answer.get("hasMore").and_then(Value::as_bool).is_some()
                && answer
                    .get("cases")
                    .and_then(Value::as_array)
                    .is_some_and(|cases| cases.iter().all(support_receipt))
        }
    };
    if !valid {
        return Err(if method == "POST" {
            Error::unknown("support response was invalid; the case may have been saved; repeat only with the same --request-id and input")
        } else {
            Error::rejected("support response was invalid")
        });
    }
    print_json(&answer);
    Ok(0)
}

#[cfg(test)]
mod support_tests {
    use super::*;

    #[test]
    fn support_receipt_requires_complete_public_case() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/agenticos/hosted-technical-support.json"
        ))
        .unwrap();
        let mut receipt = fixture["receipt"].clone();
        assert!(support_receipt(&receipt));
        receipt["id"] = json!("SUP-0123456789abcdef");
        assert!(!support_receipt(&receipt));
        receipt["id"] = json!("SUP-0123456789ABCDEF");
        receipt.as_object_mut().unwrap().remove("updatedAt");
        assert!(!support_receipt(&receipt));
    }
}

/// Entry point for a `Remote` resolution (called by `action_dispatch`
/// instead of the local `dispatch`). `Org` stays local — it edits the
/// registry, not a daemon — so `org switch local` still gets you home.
/// Everything else maps through [`verb_for`] or refuses before a request
/// exists; a remote command never opens local state or a socket.
pub(super) fn run(
    target: cadence_agent::remote_cli::RemoteTarget,
    command: Commands,
    wake_timeout: u64,
    local_state: Option<std::path::PathBuf>,
    command_path: Option<String>,
) -> Result<i32> {
    run_with_finish(
        target,
        command,
        wake_timeout,
        local_state,
        command_path,
        local_agent::hosted_finish,
    )
}

fn run_with_finish<F>(
    target: cadence_agent::remote_cli::RemoteTarget,
    command: Commands,
    wake_timeout: u64,
    local_state: Option<std::path::PathBuf>,
    command_path: Option<String>,
    finish: F,
) -> Result<i32>
where
    F: FnOnce(
        &RemoteTarget,
        &str,
        Option<&std::path::Path>,
        Option<&std::path::Path>,
    ) -> Result<serde_json::Value>,
{
    if let Commands::Org { action } = command {
        return org::run(action);
    }
    if let Commands::Support { action } = &command {
        return support(target, action, wake_timeout);
    }
    // CAD-1586: remote settings authority is the stored LOGIN credential —
    // the gateway mints an envelope from it, and a `user`+`owner` envelope
    // lands as RemoteOwner: blanket settings authority with no agent
    // grant binding. A managed caller (CADENCE_ALIAS — worker, master or
    // a daemon-approved argv child under CADENCE_GRANT_TOKEN) spending it
    // would impersonate the human owner. Since CAD-2149 a managed session
    // does hold an agent credential, but that one is deliberately not
    // owner-class and binds no settings grant, so settings and master
    // diagnostics are still refused for managed callers outright — never
    // narrowed to "no grant" and never silently allowed. Operators on their
    // own shell are unaffected.
    if matches!(&command, Commands::Settings { .. })
        || matches!(
            &command,
            Commands::Master {
                action: MasterAction::Status { .. } | MasterAction::Resume { .. },
            }
        )
    {
        if target.identity.is_some()
            || std::env::var_os("CADENCE_ALIAS").is_some()
            || std::env::var_os("CADENCE_GRANT_TOKEN").is_some()
        {
            return Err(Error::invalid(
                "settings_agent_session_required",
                format!(
                    "remote `{}` refused for a managed caller: the call would spend the \
                 stored owner login, and owner-class settings authority is never \
                 delegated to an agent credential; the operator runs this from a plain \
                 shell, or grant-bound ops run on the local daemon (`cadence \
                 settings agents grant request …`)",
                    name(&command)
                ),
            ));
        }
        cadence_agent::remote_cli::refuse_non_human_actor(Some(&target), name(&command))?;
    }
    // CAD-1586: resource commands carry their payloads directly through the
    // explicit `settings_agents` verb before the generic
    // verb map; nothing settings-shaped ever falls back to local state.
    if let Commands::Settings {
        action: settings::SettingsAction::Agents { action, grant },
    } = &command
    {
        return settings::run_remote(&target, action, grant, wake_timeout, local_state.as_deref());
    }
    if let Commands::Agent { action } = &command {
        // `--cloud` and `agent cloud` talk to the local daemon. A saved
        // remote org must not send them over the hosted pickup path:
        // `agent connect` without `--cloud` is that path.
        match action {
            AgentAction::Connect {
                cloud: true,
                workspace,
                alias,
                ..
            } => {
                let state = local_state
                    .clone()
                    .map(Ok)
                    .unwrap_or_else(cadence_agent::client::state_dir)?;
                return cloud_agent::connect(state, workspace.clone(), alias.clone());
            }
            AgentAction::Cloud { action } => {
                let state = local_state
                    .clone()
                    .map(Ok)
                    .unwrap_or_else(cadence_agent::client::state_dir)?;
                return cloud_agent::run(state, action.clone());
            }
            _ => {}
        }
        if let Some(bridge) = action.bridge() {
            return local_agent::run(&target, &bridge, wake_timeout, local_state);
        }
    }
    if let Commands::App { action } = &command {
        if !action.is_hosted_action() {
            return super::hosted_app::run(&target, action);
        }
    }
    if let Commands::Restore {
        source,
        repos,
        force,
        portable,
        preflight,
        replace,
        controller_state,
        expected_package_digest,
        expected_destination_digest,
        expected_generation,
        activate,
        activate_disabled,
        activate_preflight,
        reconciliation,
        request_id,
        status,
        rollback,
    } = command
    {
        return remote_restore(
            target,
            portable,
            preflight,
            replace,
            source,
            repos,
            force,
            controller_state,
            expected_package_digest,
            expected_destination_digest,
            expected_generation,
            activate,
            activate_disabled,
            activate_preflight,
            reconciliation,
            request_id,
            status,
            rollback,
            local_state,
        );
    }
    if let Commands::Dispatch {
        issue,
        to,
        job,
        profile,
        ..
    } = &command
    {
        if *job {
            return Err(Error::usage(
                "hosted dispatch does not open a job. Nothing was sent.",
            ));
        }
        let Some(to) = to.as_deref() else {
            return Err(Error::usage("hosted dispatch requires --to <alias>"));
        };
        return local_agent::dispatch(&target, issue, to, profile.as_deref());
    }
    if let Commands::Issue {
        action:
            cadence_agent::issue::cli::IssueAction::Finish {
                id,
                worktree,
                force,
                keep_branch,
                remote,
                merged,
                dry_run,
                ..
            },
    } = &command
    {
        // CAD-2178: hosted finish releases one merged, clean, idle lane and
        // nothing else. An option that would widen or soften that is refused
        // rather than ignored — `--keep-branch` ignored would delete a branch
        // the caller asked to keep.
        for (set, flag) in [
            (*force, "--force"),
            (*keep_branch, "--keep-branch"),
            (*remote, "--remote"),
            (*merged, "--merged"),
            (*dry_run, "--dry-run"),
        ] {
            if set {
                return Err(Error::rejected(format!(
                    "`issue finish {flag}` is not available on a hosted org; hosted finish \
                     takes only <ID> [--worktree <path>] and releases a merged, clean, idle \
                     lane. Nothing was removed"
                )));
            }
        }
        let Some(id) = id.as_deref() else {
            return Err(Error::usage("hosted issue finish requires an issue id"));
        };
        let value = finish(&target, id, worktree.as_deref(), local_state.as_deref())?;
        print_json(&value);
        return Ok(0);
    }
    if let Commands::Issue {
        action:
            cadence_agent::issue::cli::IssueAction::Start {
                id,
                repo,
                name,
                base,
                owner,
                job,
                pm,
                spec,
                assignee,
                force,
                by,
                take_over,
                profile,
                kind,
            },
    } = &command
    {
        if *job
            || owner.is_some()
            || pm.is_some()
            || spec.is_some()
            || assignee.is_some()
            || *force
            || by.is_some()
            || take_over.is_some()
            || (base.is_some() && profile.is_none())
        {
            return Err(Error::usage(
                "hosted issue start accepts --repo, --name, --profile and --base (with --profile). It claims this issue for this session and does not open a job. Nothing was sent.",
            ));
        }
        return local_agent::start(
            &target,
            id,
            repo.as_deref(),
            name.as_deref(),
            profile.as_deref(),
            base.as_deref(),
            kind.as_deref(),
            wake_timeout,
            local_state,
        );
    }
    if let Commands::Wiki {
        action:
            WikiAction::Upload {
                file,
                path,
                overwrite,
            },
    } = &command
    {
        return upload(&target, file, path, *overwrite, wake_timeout);
    }
    if let Commands::Artifact { action } = &command {
        return artifact(&target, action, wake_timeout);
    }
    if let Commands::Template { action } = &command {
        return remote_template(&target, action, wake_timeout);
    }
    if let Commands::Document { action } = &command {
        return remote_document(&target, action, wake_timeout);
    }
    if let Commands::Endpoint { action } = &command {
        return remote_endpoint(&target, action, wake_timeout);
    }
    if let Commands::Platform {
        action: PlatformAction::Artifact { reference, out },
    } = &command
    {
        return remote_platform_artifact(
            &target,
            reference,
            out,
            wake_timeout,
            eprint_line,
            print_json,
        );
    }
    if let Commands::Wiki {
        action:
            WikiAction::Cp {
                source,
                dest,
                recursive,
                update,
                resume,
                wait_index,
            },
    } = &command
    {
        return cadence_agent::wiki::transfer_client::copy_remote(
            &target,
            wake_timeout,
            &cadence_agent::wiki::transfer_client::CopyRequest {
                source,
                dest,
                recursive: *recursive,
                update: *update,
                resume: resume.as_deref(),
                wait_index: *wait_index,
            },
        );
    }
    if let Some(code) = merge_gate(&target, &command, wake_timeout)? {
        return Ok(code);
    }
    // CAD-1999: a hosted project create is the live human workspace owner's
    // own act — the same CAD-1586 rule the merge approval and Settings
    // follow. A managed caller (worker, master, grant-bound argv child)
    // spending the stored login would act as that owner, so it refuses
    // before a request exists; the board's own owner check would otherwise
    // be satisfied by the owner's credential, not by the caller.
    if matches!(
        &command,
        Commands::Project {
            action: ProjectCmd::New { .. }
        }
    ) {
        refuse_managed(&target, "project new")?;
    }
    // CAD-2226: provider enrollment and the reads around it are the live human
    // owner's own acts — the same CAD-1586 rule the merge approval and Settings
    // follow. A managed caller spending the stored login would act as that
    // owner, so it refuses before a request exists; the board independently
    // requires a live human owner for the same three operations.
    if let Some(verb) = connection_owner_verb(&command) {
        refuse_managed(&target, verb)?;
    }
    // Owner-only workspace app governance acts: managed callers must never
    // spend a stored owner login to mutate autonomy, manage standing grants,
    // or approve/reject staged writes.
    let app_owner_verb = match &command {
        Commands::App {
            action: AppAction::Autonomy { .. },
        } => Some("app autonomy"),
        Commands::App {
            action: AppAction::Approvals { .. },
        } => Some("app approvals"),
        Commands::App {
            action:
                AppAction::Pending {
                    action: Some(crate::cli::app::PendingAction::Approve { .. }),
                    ..
                },
        } => Some("app pending approve"),
        Commands::App {
            action:
                AppAction::Pending {
                    action: Some(crate::cli::app::PendingAction::Reject { .. }),
                    ..
                },
        } => Some("app pending reject"),
        _ => None,
    };
    if let Some(verb) = app_owner_verb {
        refuse_managed(&target, verb)?;
    }
    let non_human_actor = target.identity.is_some()
        || cadence_agent::remote_cli::cli_actor_is_non_human()
        || cadence_agent::remote_cli::saved_login_is_assistant_only(&target);
    let mut command = command;
    if let Commands::Agent {
        action: AgentAction::Profile { action },
    } = &mut command
    {
        // CAD-2101: refused in the client before any request exists; the
        // board cannot tell a managed agent on its owner's login from the
        // owner (docs/guides/hosted-workspace.md).
        super::agent_profile::refuse_managed_write(action, non_human_actor)?;
        super::agent_profile::resolve_latest(&target, action, wake_timeout)?;
    }
    if let Commands::Agent {
        action: AgentAction::Enroll { action },
    } = &command
    {
        // CAD-2758: managed daemon panes are refused for all enroll verbs;
        // owner verbs require human/owner authority; start/status stay allowed
        // for an unmanaged coding harness on a normal login.
        super::agent_enroll::refuse_disallowed_caller(action, &target)?;
    }
    if let Commands::WorkspaceSkill { action } = &command {
        // CAD-2396: approve and revoke are an owner's decision, refused for a
        // managed caller before any request exists; the board cannot tell a
        // managed agent on its owner's login from the owner.
        super::workspace_skill::refuse_managed_decision(action, non_human_actor)?;
    }
    if let Commands::Issue { action } = &command {
        if issue_text::needs_human(action) {
            refuse_managed(&target, "hosted issue text editing")?;
        }
    }
    let (verb, mut args) = verb_for(&command, command_path.as_deref())?;
    // `review_claim`, `review_diff` and `review_submit` are decided by the
    // tenant: only an enrolled agent credential whose subject names the job's
    // profile may claim, and the server refuses a person, an MCP assistant or
    // an unenrolled session. The client never supplies a review identity.
    if verb == "delivery_ship" {
        refuse_managed(&target, "delivery ship")?;
    }
    let keyed_issue_create = verb == "issue_new" && args.contains_key("request_id");
    // CAD-1568: a remote send keeps its caller-chosen `--message` id for
    // reconciliation. An `unknown` outcome — the response was lost after
    // the call was attempted — may have recorded the message anyway; the
    // note names the id and the readback so the caller reconciles by id
    // instead of resubmitting a possible duplicate. Definite refusals
    // (`rejected`) and pre-forward `busy` verdicts name their own remedy.
    let send_key = (verb == "message_send")
        .then(|| {
            args.get("message")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .flatten();
    let channel_post_key = (verb == "channel_post")
        .then(|| {
            args.get("room")
                .and_then(Value::as_str)
                .map(str::to_string)
                .zip(
                    args.get("client_id")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                )
        })
        .flatten();
    let stage_operation = args.get("operation") == Some(&json!("connected_effect"));
    let platform_key = (verb == "platform_call")
        .then(|| args.get("key").and_then(Value::as_str).map(str::to_string))
        .flatten();
    let app_action = matches!(
        args.get("tool").and_then(Value::as_str),
        Some("app_call" | "app_describe" | "app_skill" | "board_pending_actions")
    );
    if verb == "platform_call" {
        use std::fmt::Write as _;

        let op = args
            .get("operation")
            .and_then(Value::as_str)
            .unwrap_or("call");
        let (mut line, show_tool) = match &command {
            Commands::App {
                action: AppAction::Describe { app: Some(app) },
            } => (
                format!(
                    "cadence app org={} operation=describe app={app:?}",
                    target.org
                ),
                false,
            ),
            Commands::App {
                action: AppAction::Describe { app: None },
            } => (
                format!("cadence app org={} operation=describe", target.org),
                false,
            ),
            Commands::App {
                action: AppAction::Call { app, operation, .. },
            } => (
                format!(
                    "cadence app org={} operation=call app={app:?} action={operation:?}",
                    target.org
                ),
                false,
            ),
            Commands::App {
                action: AppAction::Skill { app, skill },
            } => (
                format!(
                    "cadence app org={} operation=skill app={app:?} skill={skill:?}",
                    target.org
                ),
                false,
            ),
            Commands::App {
                action:
                    AppAction::Pending {
                        action: pending_sub,
                        status,
                        id,
                        conversation,
                    },
            } => {
                let (status, id, conversation) = match pending_sub {
                    Some(crate::cli::app::PendingAction::List {
                        status: s2,
                        id: i2,
                        conversation: c2,
                    }) => (
                        s2.or(*status),
                        i2.as_ref().or(id.as_ref()),
                        c2.as_ref().or(conversation.as_ref()),
                    ),
                    _ => (*status, id.as_ref(), conversation.as_ref()),
                };
                let mut summary = format!("cadence app org={} operation=pending", target.org);
                if let Some(status) = status {
                    write!(&mut summary, " status={}", status.as_str())
                        .expect("writing to a string cannot fail");
                }
                if let Some(id) = id {
                    write!(&mut summary, " id={id:?}").expect("writing to a string cannot fail");
                }
                if let Some(conversation) = conversation {
                    write!(&mut summary, " conversation={conversation:?}")
                        .expect("writing to a string cannot fail");
                }
                (summary, false)
            }
            _ => (
                format!("cadence platform org={} operation={op}", target.org),
                true,
            ),
        };
        if show_tool {
            if let Some(tool) = args.get("tool").and_then(Value::as_str) {
                write!(&mut line, " tool={tool}").expect("writing to a string cannot fail");
            }
        }
        if let Some(key) = platform_key.as_deref() {
            write!(&mut line, " request={key}").expect("writing to a string cannot fail");
        }
        if let Some(job_id) = args.get("jobId").and_then(Value::as_str) {
            write!(&mut line, " job={job_id}").expect("writing to a string cannot fail");
        }
        eprint_line(&line);
    }
    let deadline = std::time::Instant::now()
        .checked_add(std::time::Duration::from_secs(wake_timeout))
        .ok_or_else(|| Error::rejected("invalid wake timeout"))?;
    let edits_issue_text =
        verb == "issue_set" && issue_text::resolve(&target, &mut args, deadline, wake_timeout)?;
    let call = |verb: &str, args| {
        cadence_agent::remote_cli::call_verb(
            &target,
            verb,
            args,
            deadline,
            wake_timeout,
            eprint_line,
        )
    };
    let send = |args| call(verb, args);
    let result = match &command {
        Commands::Issue { action } if verb == issue_query::VERB => {
            issue_query::call(action, args, &target.org, send)
        }
        Commands::Issue {
            action: cadence_agent::issue::cli::IssueAction::ReviewAssignments(_),
        } => review_assignments::inspect(&args, call),
        Commands::Issue {
            action: cadence_agent::issue::cli::IssueAction::CancelReview(_),
        } => review_assignments::change(review_assignments::Change::Cancel, args, call),
        Commands::Issue {
            action: cadence_agent::issue::cli::IssueAction::RetryReview(_),
        } => review_assignments::change(review_assignments::Change::Retry, args, call),
        _ => send(args),
    };
    let out = match result {
        Ok(out) => out,
        Err(error) => {
            if edits_issue_text && error.code() == Some("invalid_request") {
                eprint_line(
                    "The server refused this edit. If this board predates CLI body editing, \
                     use the issue page's description editor or upgrade the board.",
                );
            }
            if verb == "issue_new" && error.kind() == "unknown" {
                if keyed_issue_create {
                    eprint_line(
                        "Issue creation was not confirmed. If the board supports retry IDs, \
                         repeat the same command with the same --request-id, unchanged \
                         arguments, and the same user and acting agent or human identity. \
                         If that identity is unavailable, inspect the board instead. \
                         Do not remove the ID after an unknown outcome.",
                    );
                } else {
                    eprint_line(
                        "Issue creation was not confirmed. Inspect the board before \
                         repeating the create; it may already have succeeded.",
                    );
                }
            }
            if let Some(id) = send_key.filter(|_| error.kind() == "unknown") {
                eprint_line(&format!(
                    "remote send `{id}` was not confirmed — it may or may not have \
                     been recorded. Reconcile before resubmitting: `cadence message \
                     read {id} --org {}` returns your durable message and its state. \
                     If nothing is recorded, retry `send` with the same --message {id} \
                     — the same id and content does not enqueue another message.",
                    target.org
                ));
            }
            if let Some((room, id)) = channel_post_key.filter(|_| error.kind() == "unknown") {
                eprint_line(&format!(
                    "remote channel post `{id}` to `{room}` was not confirmed — it may or \
                     may not have been recorded. Reconcile before resubmitting: `cadence \
                     channel read {room} --org {}` checks recent messages, or retry `channel \
                     post` with the same --id {id}, room and text — an identical retry \
                     deduplicates without double-posting.",
                    target.org
                ));
            }
            if let Some(key) = platform_key
                .as_deref()
                .filter(|_| error.kind() == "unknown")
                .filter(|_| stage_operation)
            {
                eprint_line(&format!(
                    "remote stage `{key}` on org `{}` was not confirmed — nothing runs \
                     without an owner's approval, and repeating the same `platform stage` \
                     with `--request {key}` replays the same staged action instead of \
                     staging a second one.",
                    target.org
                ));
            }
            if let Some(key) = platform_key
                .filter(|_| error.kind() == "unknown" && !stage_operation && !app_action)
            {
                eprint_line(&format!(
                    "remote platform call `{key}` on org `{}` was not confirmed — \
                     reconcile read-only with `cadence --org {} platform status --request {key}` \
                     before repeating; replaying `platform call` returns a recorded outcome, \
                     or starts and charges a new call if `{key}` was not recorded.",
                    target.org, target.org
                ));
            }
            let error = if matches!(
                verb,
                "agent_enroll_list" | "agent_enroll_approve" | "agent_enroll_revoke"
            ) {
                scope_hint(
                    error,
                    &cadence_agent::remote_cli::saved_capabilities(&target),
                    "audit.approve",
                    "cadence login --audit-approve",
                )
            } else {
                error
            };
            return remote_failure(error);
        }
    };
    match out {
        cadence_agent::remote_cli::RemoteAnswer::Ok(mut body) => {
            // A placement read filter is a client-side projection of the
            // same derived value, so the hosted read applies it before
            // printing and recomputes the capacity count it projects.
            if let Some(want) = placement_of(&command) {
                retain_by_placement(&mut body, want);
            }
            if print_issue_artifact(&command, &body)? {
                return Ok(0);
            }
            if print_issue_bundle(&command, &target.org, &body)? {
                return Ok(0);
            }
            match remote_blob_cat(&target, &command, &body, deadline, wake_timeout) {
                Ok(true) => return Ok(0),
                Ok(false) => {}
                Err(error) => return remote_failure(error),
            }
            if wiki_text(&command, &body)? {
                return Ok(0);
            }
            // CAD-2226: a hosted enrollment's only useful output is the
            // one-time provider link the transport verified. Print it for the
            // person's own browser — this server-side flow never opens one —
            // and note that it enrolls the account only.
            if matches!(
                &command,
                Commands::Connection {
                    action: ConnectionAction::Enroll { .. }
                }
            ) {
                print_json(&hosted_enrollment_document(&body)?);
                eprint_line(
                    "Open this one-time link in your own browser; no browser was opened here. \
                     It enrolls the provider account only — selecting a verified property \
                     (for example a Search Console site) is not part of enrollment.",
                );
                return Ok(0);
            }
            if let Commands::Connection {
                action: ConnectionAction::Whatsapp { action },
            } = &command
            {
                if let Some(hint) = whatsapp_connection_stderr_hint(action, &body) {
                    eprint_line(&hint);
                }
            }
            if matches!(&command, Commands::Platform { .. }) {
                for summary in super::platform::platform_human_summary(&body) {
                    eprint_line(&summary);
                }
            }
            // The ordinary hosted answer is one JSON document under the
            // shared stdout policy, like a local verb's.
            let exit = if matches!(
                &command,
                Commands::App {
                    action: AppAction::Call { .. }
                }
            ) {
                app_call_receipt_exit(&body)
            } else {
                0
            };
            print_json(&body);
            if exit != 0 {
                return Err(Error::invalid(
                    "staged_action_not_applied",
                    "The staged action was denied or failed; inspect the returned status.",
                ));
            }
            Ok(0)
        }
        cadence_agent::remote_cli::RemoteAnswer::Conflict(body) => {
            // A checked conflict is the remote's "not written" verdict:
            // print the whole body so the caller resyncs from
            // `current_rev`/`card`, and exit 5 — the same conflict code
            // the local write path exits (see `error::EXIT_TABLE`). The
            // report cannot change that verdict: `print_json` absorbs a
            // closed consumer instead of panicking.
            print_json(&body);
            Ok(5)
        }
    }
}

/// A terminal refusal remains nonzero while the action receipt stays visible.
fn app_call_receipt_exit(body: &Value) -> i32 {
    let Some(data) = body.get("data").and_then(Value::as_object) else {
        return 0;
    };
    if data.get("staged").and_then(Value::as_bool) == Some(true)
        && data
            .get("actionId")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty())
        && matches!(
            data.get("status").and_then(Value::as_str),
            Some("denied" | "failed")
        )
    {
        3
    } else {
        0
    }
}

/// The connection acts a hosted org serves, named as the stable command a
/// refusal quotes. Every other `connection` action keeps the local custody
/// path and refuses on a hosted org rather than half-mapping to a relay
/// operation that does not exist.
fn connection_owner_verb(command: &Commands) -> Option<&'static str> {
    match command {
        Commands::Connection {
            action: ConnectionAction::Providers,
        } => Some("connection providers"),
        Commands::Connection {
            action: ConnectionAction::Ls,
        } => Some("connection ls"),
        Commands::Connection {
            action: ConnectionAction::Enroll { .. },
        } => Some("connection enroll"),
        Commands::Connection {
            action: ConnectionAction::Whatsapp { action },
        } => Some(match action {
            super::connection::WhatsappAction::Status { .. } => "connection whatsapp status",
            super::connection::WhatsappAction::Connect { .. } => "connection whatsapp connect",
            super::connection::WhatsappAction::Start { .. } => "connection whatsapp start",
            super::connection::WhatsappAction::Stop { .. } => "connection whatsapp stop",
            super::connection::WhatsappAction::Disconnect { .. } => {
                "connection whatsapp disconnect"
            }
            super::connection::WhatsappAction::Rescope { .. } => "connection whatsapp rescope",
        }),
        _ => None,
    }
}

/// CAD-2226: the user-facing success of a hosted enrollment is the one-time
/// provider link, and only a link the transport verified. It is printed for
/// the person's own browser — nothing here opens one, logs it or repeats it.
fn hosted_enrollment_document(body: &Value) -> Result<Value> {
    let url = cadence_agent::remote_cli::connection_authorization_url(body).ok_or_else(|| {
        Error::unknown(
            "remote connection enrollment returned no usable authorization link — the provider \
             link may or may not exist. An account appears in `cadence --org <org> connection ls` \
             only after the provider callback completes, so an empty list does not prove no link \
             was issued; nothing is retried automatically, and starting again is a deliberate new \
             enrollment",
        )
    })?;
    Ok(json!({ "entry_url": url }))
}

/// CAD-1593: `restore` against a remote org. Only `--portable` forms exist
/// remotely — everything else refuses before a request is built, exactly
/// like the local flag checks, so a misplaced knob is a usage error, never
/// a silently ignored local-mode option. `dir` is the *credential* state
/// dir (`cli_material_until` reads the registered workspace login); a
/// caller-chosen `--state-dir` never becomes a hosted path.
#[allow(clippy::too_many_arguments)]
fn remote_restore(
    target: RemoteTarget,
    portable: bool,
    preflight: bool,
    replace: bool,
    source: Option<PathBuf>,
    repos: Vec<PathBuf>,
    force: bool,
    controller_state: Option<PathBuf>,
    expected_package_digest: Option<String>,
    expected_destination_digest: Option<String>,
    expected_generation: Option<String>,
    activate: bool,
    activate_disabled: bool,
    activate_preflight: bool,
    reconciliation: Option<PathBuf>,
    request_id: Option<String>,
    status: Option<String>,
    rollback: Option<String>,
    state_dir: Option<PathBuf>,
) -> Result<i32> {
    if state_dir.is_some() {
        return Err(unsupported(
            "restore --portable",
            "--state-dir",
            "it names a local destination — the hosted migration never opens one",
        ));
    }
    if !portable {
        return Err(Error::rejected(
            "remote `restore` is `restore --portable` only — a hosted workspace \
             holds no local backup or export-bundle path",
        ));
    }
    for (flag, present) in [
        ("--repo", !repos.is_empty()),
        ("--force", force),
        ("--controller-state", controller_state.is_some()),
        ("--activate", activate),
        ("--activate-disabled", activate_disabled),
        ("--activate-preflight", activate_preflight),
        ("--reconciliation", reconciliation.is_some()),
    ] {
        if present {
            return Err(unsupported(
                "restore --portable",
                flag,
                "it names a local destination or controller — the hosted \
                 migration never opens one",
            ));
        }
    }
    let note = eprint_line;
    let digests = expected_package_digest.is_some()
        || expected_destination_digest.is_some()
        || expected_generation.is_some();
    if let Some(id) = status.as_deref() {
        if source.is_some() || rollback.is_some() || preflight || replace || digests {
            return Err(Error::usage(
                "--status takes an operation id or request:<id>, without a source — choose one remote \
                 restore action: --preflight, --status, --rollback or an \
                 import/--replace run",
            ));
        }
        let receipt = cadence_ops::remote_migration::run(
            &target,
            MigrationCommand::Status {
                operation_id: id.to_string(),
                // A caller-supplied request id binds the receipt check.
                request_id,
            },
            note,
        )?;
        print_json(&receipt);
        return Ok(0);
    }
    if let Some(id) = rollback {
        if source.is_some() || preflight || replace || expected_package_digest.is_some() {
            return Err(Error::usage(
                "choose one remote restore action: --rollback does not combine \
                 with --preflight, --replace or --expected-package-digest",
            ));
        }
        if request_id.is_none() {
            return Err(Error::usage(
                "--rollback needs --request-id — the same stable id the \
                 replacement run minted, never a fresh one",
            ));
        }
        if expected_destination_digest.is_none() || expected_generation.is_none() {
            return Err(Error::usage(
                "--rollback needs --expected-destination-digest and \
                 --expected-generation — the CURRENT values from \
                 `restore --portable --status`, never a preflight pair",
            ));
        }
        let receipt = cadence_ops::remote_migration::run(
            &target,
            MigrationCommand::Rollback {
                operation_id: id,
                request_id: request_id.unwrap_or_default(),
                expected_destination_digest: expected_destination_digest.unwrap_or_default(),
                expected_generation: expected_generation.unwrap_or_default(),
            },
            note,
        )?;
        print_json(&receipt);
        return Ok(migration_outcome_exit_code(&receipt));
    }
    let source = source.ok_or_else(|| {
        Error::usage(
            "remote `restore --portable` needs the package directory — \
             only `--status`/`--rollback` omit the source",
        )
    })?;
    if preflight {
        if digests || request_id.is_some() || replace {
            return Err(Error::usage(
                "--preflight is read-only: no --request-id, --replace or \
                 --expected-* — it prints the values those flags need",
            ));
        }
        let receipt = cadence_ops::remote_migration::run(
            &target,
            MigrationCommand::Preflight { source },
            note,
        )?;
        print_json(&receipt);
        return Ok(0);
    }
    let request_id = request_id.ok_or_else(|| {
        Error::usage(
            "remote `restore --portable` needs --request-id — a stable id you \
             mint once and reuse verbatim on replay",
        )
    })?;
    if replace {
        if expected_package_digest.is_none()
            || expected_destination_digest.is_none()
            || expected_generation.is_none()
        {
            return Err(Error::usage(
                "remote `restore --portable --replace` needs \
                 --expected-package-digest, --expected-destination-digest \
                 and --expected-generation — the exact values from \
                 `restore --portable --preflight`",
            ));
        }
        let receipt = cadence_ops::remote_migration::run(
            &target,
            MigrationCommand::Replace {
                source,
                request_id,
                expected_package_digest: expected_package_digest.unwrap_or_default(),
                expected_destination_digest: expected_destination_digest.unwrap_or_default(),
                expected_generation: expected_generation.unwrap_or_default(),
            },
            note,
        )?;
        print_json(&receipt);
        return Ok(migration_outcome_exit_code(&receipt));
    }
    if digests {
        return Err(Error::usage(
            "--expected-* digests belong to --replace; a plain remote \
             `restore --portable` imports inactive with just --request-id",
        ));
    }
    // A plain remote `restore --portable --request-id …` imports INACTIVE —
    // it never replaces or activates a running workspace.
    let receipt = cadence_ops::remote_migration::run(
        &target,
        MigrationCommand::Import { source, request_id },
        note,
    )?;
    print_json(&receipt);
    Ok(migration_outcome_exit_code(&receipt))
}

/// Mutation success means a verified terminal result, not HTTP acceptance.
/// Status queries remain successful reads even when the recorded job failed.
fn migration_outcome_exit_code(receipt: &Value) -> i32 {
    match receipt.get("phase").and_then(Value::as_str) {
        Some("committed_inactive" | "replaced_inactive" | "rolled_back") => 0,
        Some("failed") => cadence_agent::error::exit_code_for_kind("rejected"),
        Some("unknown") => cadence_agent::error::exit_code_for_kind("unknown"),
        _ => cadence_agent::error::exit_code_for_kind("busy"),
    }
}

pub(super) fn remote_failure(error: Error) -> Result<i32> {
    if error.kind() == "busy" && error.code() == Some("waking") {
        // The wake verdict is a nonzero status (75): print it through the
        // closed-consumer-tolerant writer so a closed stderr cannot turn
        // it into a panic that exits 0.
        eprint_line(&json!({"kind": "busy", "state": "waking"}).to_string());
        Ok(75)
    } else {
        Err(error)
    }
}

#[cfg(test)]
mod cad1946_hosted_gate_refusal_tests;
#[cfg(test)]
mod hosted_finish_acceptance;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_call_review_denied_or_failed_staged_calls_exit_nonzero() {
        for status in ["denied", "failed"] {
            let receipt = json!({"ok": true, "data": {
                "staged": true, "actionId": "act_synthetic", "status": status, "replayed": true
            }});
            assert_eq!(app_call_receipt_exit(&receipt), 3, "{status}");
        }
        for status in ["pending", "applied"] {
            let receipt = json!({"ok": true, "data": {
                "staged": true, "actionId": "act_synthetic", "status": status, "replayed": true
            }});
            assert_eq!(app_call_receipt_exit(&receipt), 0, "{status}");
        }
        assert_eq!(
            app_call_receipt_exit(&json!({"ok": true, "data": {"status": "failed"}})),
            0
        );
        assert_eq!(
            app_call_receipt_exit(
                &json!({"ok": true, "data": {"staged": true, "status": "failed"}})
            ),
            0
        );
    }
    #[test]
    fn accept_revise_is_refused_before_any_request_for_a_managed_caller() {
        let target = cadence_agent::remote_cli::RemoteTarget {
            org: "fav-limited".into(),
            endpoint: "https://example.invalid".into(),
            org_id: "org_synthetic".into(),
            identity: Some(cadence_agent::remote_cli::CliIdentityPin {
                subject_id: "usr_agent".into(),
                issuer: "iss_synthetic".into(),
            }),
        };
        let err = refuse_managed(&target, "audit accept-revise").unwrap_err();
        assert!(err.to_string().contains("managed caller"), "{err}");
        assert!(err.to_string().contains("Nothing was sent"), "{err}");
    }

    /// Through the real hosted call site: the endpoint is unreachable and the
    /// credential directory is absent, so a missing gate would answer a
    /// transport error instead of the managed-caller refusal.
    #[test]
    fn hosted_owner_enrollment_is_refused_to_a_managed_caller_before_any_request() {
        let _lock = crate::cli::org::tests::RESOLVE_ENV
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::env::set_var("CADENCE_ALIAS", "synthetic-worker");
        let target = || cadence_agent::remote_cli::RemoteTarget {
            org: "acme".into(),
            endpoint: "https://127.0.0.1:1".into(),
            org_id: "ws_synthetic".into(),
            identity: None,
        };
        let enroll = || Commands::Connection {
            action: ConnectionAction::Enroll {
                provider: "google_search_console".into(),
                scopes: Vec::new(),
                shape: None,
                agent: None,
                no_open: true,
            },
        };
        let out = [
            run(
                target(),
                Commands::Connection {
                    action: ConnectionAction::Providers,
                },
                1,
                None,
                Some("connection providers".into()),
            ),
            run(
                target(),
                Commands::Connection {
                    action: ConnectionAction::Ls,
                },
                1,
                None,
                Some("connection ls".into()),
            ),
            run(
                target(),
                enroll(),
                1,
                None,
                Some("connection enroll".into()),
            ),
        ];
        std::env::remove_var("CADENCE_ALIAS");
        for result in out {
            let err = result.unwrap_err();
            assert!(err.to_string().contains("managed caller"), "{err}");
            assert!(err.to_string().contains("Nothing was sent"), "{err}");
        }
    }

    // CAD-2165: the managed refusal for owner-class settings names the reason
    // and refuses before any request, including `master resume`.
    #[test]
    fn hosted_settings_is_refused_to_a_managed_caller_before_any_request() {
        let _lock = crate::cli::org::tests::RESOLVE_ENV
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::env::set_var("CADENCE_ALIAS", "synthetic-worker");
        let target = || cadence_agent::remote_cli::RemoteTarget {
            org: "acme".into(),
            endpoint: "https://127.0.0.1:1".into(),
            org_id: "ws_synthetic".into(),
            identity: None,
        };
        let out = [
            run(
                target(),
                Commands::Settings {
                    action: settings::SettingsAction::Agents {
                        grant: None,
                        action: settings::AgentsAction::Show,
                    },
                },
                1,
                None,
                Some("settings agents show".into()),
            ),
            run(
                target(),
                Commands::Master {
                    action: MasterAction::Resume { grant: None },
                },
                1,
                None,
                Some("master resume".into()),
            ),
        ];
        std::env::remove_var("CADENCE_ALIAS");
        for result in out {
            let error = result.unwrap_err();
            assert!(error.to_string().contains("managed caller"), "{error}");
            assert!(error.to_string().contains("never delegated"), "{error}");
        }
    }

    #[test]
    fn hosted_finish_refuses_through_remote_dispatch_without_tracker_access() {
        use cadence_agent::issue::cli::IssueAction;
        use cadence_ops::local_assignment::{CoordHttp, Coordinator, Reply};
        use std::{cell::Cell, os::unix::fs::PermissionsExt, rc::Rc};

        struct FakeRemote(Rc<Cell<usize>>);
        impl CoordHttp for FakeRemote {
            fn send(&mut self, _: &str, _: &str, _: Option<&Value>) -> Result<Reply> {
                self.0.set(self.0.get() + 1);
                Err(Error::rejected("unexpected remote call"))
            }
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let calls = Rc::new(Cell::new(0));
        let coordinator = Coordinator::new(
            FakeRemote(calls.clone()),
            "ws_synthetic".into(),
            dir.path().to_path_buf(),
        )
        .unwrap();
        let tracker = dir.path().join("local-tracker");
        let command = Commands::Issue {
            action: IssueAction::Finish {
                id: Some("CAD-42".into()),
                worktree: None,
                force: false,
                keep_branch: false,
                remote: false,
                merged: false,
                project: None,
                dry_run: false,
                json: false,
            },
        };
        let target = RemoteTarget {
            org: "synthetic".into(),
            endpoint: "https://synthetic.cadencecloud.app".into(),
            org_id: "ws_synthetic".into(),
            identity: None,
        };
        let error = run_with_finish(
            target,
            command,
            1,
            Some(tracker.clone()),
            Some("issue finish".into()),
            |_, issue, worktree, state| {
                cadence_ops::local_assignment::finish_guidance::release(
                    &coordinator,
                    issue,
                    worktree,
                    state.unwrap(),
                )
            },
        )
        .unwrap_err();
        assert_eq!(error.kind(), "rejected");
        assert!(error.to_string().contains("cannot be confirmed"), "{error}");
        assert!(!error.to_string().contains("reconcile"), "{error}");
        assert_eq!(calls.get(), 0, "no remote tracker call");
        assert!(!tracker.exists(), "no local tracker operation");
    }

    #[test]
    fn remote_wiki_cat_refuses_a_directory_like_local_cat() {
        // CAD-1401 repair: a directory is a nonzero refusal (local `wiki cat`
        // refuses it with or without --meta), never printed as JSON.
        let dir = json!({"kind": "dir", "path": "global"});
        for meta in [false, true] {
            let cat = Commands::Wiki {
                action: WikiAction::Cat {
                    path: "global".into(),
                    meta,
                    offset: None,
                    bytes: None,
                    rev: None,
                },
            };
            let err = wiki_text(&cat, &dir).unwrap_err();
            assert!(err.to_string().contains("use `wiki ls`"), "{err}");
        }
    }
}

#[cfg(test)]
mod read_contract_tests {
    use super::*;
    use cadence_agent::issue::cli::IssueAction;

    fn outcome(command: &Commands) -> std::result::Result<(&'static str, Value), String> {
        match verb_for(command, None) {
            Ok((verb, args)) => Ok((verb, Value::Object(args))),
            Err(e) => Err(e.to_string()),
        }
    }

    fn policy(
        project: &str,
        file: Option<PathBuf>,
        apply: bool,
        expected_revision: Option<u64>,
        preview_digest: Option<&str>,
    ) -> Commands {
        Commands::Delivery {
            action: DeliveryAction::Policy {
                project: project.into(),
                file,
                apply,
                expected_revision,
                preview_digest: preview_digest.map(str::to_string),
            },
        }
    }

    #[test]
    fn delivery_policy_read_preview_and_apply_map_exact_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("proposal.json");
        let proposal = json!({"repos": ["owner/repo"], "delivery": "delivery: lean"});
        std::fs::write(&path, proposal.to_string()).unwrap();
        assert_eq!(
            outcome(&policy("project-1", None, false, None, None)).unwrap(),
            ("delivery_policy", json!({"project": "project-1"}))
        );
        assert_eq!(
            outcome(&policy("project-1", Some(path.clone()), false, None, None)).unwrap(),
            (
                "delivery_policy",
                json!({"project": "project-1", "proposal": proposal})
            )
        );
        assert_eq!(
            outcome(&policy("project-1", Some(path.clone()), true, None, None)).unwrap(),
            (
                "delivery_policy_set",
                json!({"project": "project-1", "repos": ["owner/repo"], "delivery": "delivery: lean", "expected_revision": null})
            )
        );
        let digest = format!("sha256:{}", "a".repeat(64));
        assert_eq!(
            outcome(&policy(
                "project-1",
                Some(path),
                true,
                Some(7),
                Some(&digest)
            ))
            .unwrap(),
            (
                "delivery_policy_set",
                json!({"project": "project-1", "repos": ["owner/repo"], "delivery": "delivery: lean", "expected_revision": 7, "preview_digest": digest})
            )
        );
    }

    #[test]
    fn delivery_policy_refuses_invalid_local_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("proposal.json");
        assert!(outcome(&policy("-bad", None, false, None, None))
            .unwrap_err()
            .contains("project"));
        assert!(
            outcome(&policy("project", Some(path.clone()), false, None, None))
                .unwrap_err()
                .contains("--file")
        );
        std::fs::write(&path, r#"{"repos":["owner/repo"],"assigned_reviews":{}}"#).unwrap();
        assert!(
            outcome(&policy("project", Some(path.clone()), true, None, None))
                .unwrap_err()
                .contains("--preview-digest")
        );
        std::fs::write(&path, "[]").unwrap();
        assert!(
            outcome(&policy("project", Some(path.clone()), false, None, None))
                .unwrap_err()
                .contains("JSON object")
        );
        std::fs::write(&path, "x".repeat(64 * 1024 + 1)).unwrap();
        assert!(outcome(&policy("project", Some(path), false, None, None))
            .unwrap_err()
            .contains("64 KiB"));
    }

    fn platform(action: PlatformAction) -> Commands {
        Commands::Platform { action }
    }

    fn call_with(
        tool: &str,
        input: Option<&str>,
        query: Option<&str>,
        request: Option<&str>,
    ) -> Commands {
        platform(PlatformAction::Call {
            tool: tool.into(),
            input: input.map(str::to_string),
            query: query.map(str::to_string),
            request: request.map(str::to_string),
            platform: None,
            account: None,
            project: None,
            connection: None,
            max_charge: None,
        })
    }

    #[test]
    fn hosted_connected_read_retry_key_binds_the_connection() {
        let call = |connection: &str| {
            platform(PlatformAction::Call {
                tool: "search_console_report".into(),
                input: Some(r#"{"site_url":"sc-domain:example.test"}"#.into()),
                query: None,
                request: None,
                platform: None,
                account: None,
                project: None,
                connection: Some(connection.into()),
                max_charge: None,
            })
        };
        let (_, first) = outcome(&call("con_first")).expect("hosted read should be accepted");
        let (_, repeat) = outcome(&call("con_first")).expect("identical read should be accepted");
        let (_, different) = outcome(&call("con_second")).expect("other connection is distinct");
        assert!(valid_platform_handle(first["key"].as_str().unwrap()));
        assert_eq!(first["key"], repeat["key"]);
        assert_ne!(first["key"], different["key"]);
    }

    fn stage(tool: &str, input: &str, connection: &str, request: Option<&str>) -> Commands {
        platform(PlatformAction::Stage {
            tool: tool.into(),
            input: input.into(),
            connection: connection.into(),
            request: request.map(str::to_string),
        })
    }

    #[test]
    fn hosted_stage_sends_exactly_the_connected_effect_arguments() {
        let (verb, args) = outcome(&stage(
            "gmail_send",
            r#"{"to":"a@b.test"}"#,
            "con_one",
            Some("req-1"),
        ))
        .expect("stage is accepted");
        assert_eq!(verb, "platform_call");
        assert_eq!(
            args,
            json!({
                "operation": "connected_effect",
                "tool": "gmail_send",
                "connectionId": "con_one",
                "body": {"to": "a@b.test"},
                "key": "req-1",
            })
        );
    }

    #[test]
    fn hosted_stage_derives_its_key_from_tool_connection_and_input() {
        let key = |tool, input, con| {
            outcome(&stage(tool, input, con, None)).unwrap().1["key"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let first = key("gmail_send", r#"{"to":"a"}"#, "con_one");
        assert!(valid_platform_handle(&first));
        assert_eq!(first, key("gmail_send", r#"{"to":"a"}"#, "con_one"));
        assert_ne!(first, key("gmail_send", r#"{"to":"b"}"#, "con_one"));
        assert_ne!(first, key("gmail_send", r#"{"to":"a"}"#, "con_two"));
    }

    #[test]
    fn local_stage_refuses_before_contacting_anything() {
        let missing = std::path::Path::new("/nonexistent-cadence-state-dir");
        let action = PlatformAction::Stage {
            tool: "gmail_send".into(),
            input: "{}".into(),
            connection: "con_one".into(),
            request: None,
        };
        let error = super::super::platform::run_platform(missing, &action).unwrap_err();
        assert!(error.to_string().contains("Nothing was sent"), "{error}");
    }

    #[test]
    fn hosted_connected_read_status_uses_the_same_connection_bound_key() {
        let input = r#"{"site_url":"sc-domain:example.test"}"#;
        let call = platform(PlatformAction::Call {
            tool: "search_console_report".into(),
            input: Some(input.into()),
            query: None,
            request: None,
            platform: None,
            account: None,
            project: None,
            connection: Some("con_first".into()),
            max_charge: None,
        });
        let (_, call_args) = outcome(&call).unwrap();
        let cli = Cli::try_parse_from([
            "cadence",
            "platform",
            "status",
            "--tool",
            "search_console_report",
            "--connection",
            "con_first",
            "--input",
            input,
        ])
        .expect("status accepts the connection needed to identify the read");
        let (_, status_args) = outcome(&cli.command).unwrap();
        assert_eq!(status_args["key"], call_args["key"]);
        assert_eq!(status_args["connectionId"], "con_first");
        assert_eq!(status_args["body"], call_args["body"]);
    }

    #[test]
    fn hosted_platform_replay_key_is_stable_and_input_bound() {
        let (_, args) = outcome(&call_with(
            "generate_image",
            Some(r#"{"prompt": "synthetic"}"#),
            None,
            None,
        ))
        .unwrap();
        let key = args["key"].as_str().expect("a call carries a reply key");
        assert!(valid_platform_handle(key), "{key}");
        // The same command replays the same key; another input is another call.
        assert_eq!(
            outcome(&call_with(
                "generate_image",
                Some(r#"{"prompt": "synthetic"}"#),
                None,
                None
            ))
            .unwrap()
            .1["key"],
            json!(key)
        );
        assert_ne!(
            outcome(&call_with(
                "generate_image",
                Some(r#"{"prompt": "a different prompt"}"#),
                None,
                None
            ))
            .unwrap()
            .1["key"],
            json!(key)
        );
        let ordered = outcome(&call_with(
            "example_tool",
            Some(r#"{"nested":{"a":1,"b":2},"name":"x"}"#),
            None,
            None,
        ))
        .unwrap()
        .1["key"]
            .clone();
        let reordered = outcome(&call_with(
            "example_tool",
            Some(r#"{"name":"x","nested":{"b":2,"a":1}}"#),
            None,
            None,
        ))
        .unwrap()
        .1["key"]
            .clone();
        assert_eq!(
            ordered, reordered,
            "object key order must not trigger a new charge"
        );
        let query_key = outcome(&call_with(
            "read_posts",
            None,
            Some(r#"{"handle": "first"}"#),
            None,
        ))
        .unwrap()
        .1["key"]
            .clone();
        let other_query_key = outcome(&call_with(
            "read_posts",
            None,
            Some(r#"{"handle": "second"}"#),
            None,
        ))
        .unwrap()
        .1["key"]
            .clone();
        assert_ne!(
            query_key, other_query_key,
            "distinct queries cannot share a replay"
        );
    }

    #[test]
    fn hosted_platform_refuses_an_invalid_request_handle() {
        let refused = outcome(&call_with(
            "generate_image",
            Some("{}"),
            None,
            Some("bad handle"),
        ))
        .unwrap_err();
        assert!(refused.contains("1-128"), "{refused}");
    }

    #[test]
    fn hosted_platform_refuses_flags_the_workspace_owns() {
        for (label, action) in [
            (
                "--project",
                PlatformAction::Tools {
                    json: true,
                    project: Some("cadence".into()),
                },
            ),
            (
                "--platform",
                PlatformAction::Call {
                    tool: "generate_image".into(),
                    input: Some("{}".into()),
                    query: None,
                    request: None,
                    platform: Some("agenticos".into()),
                    account: None,
                    project: None,
                    connection: None,
                    max_charge: None,
                },
            ),
            (
                "--account",
                PlatformAction::Call {
                    tool: "generate_image".into(),
                    input: Some("{}".into()),
                    query: None,
                    request: None,
                    platform: None,
                    account: Some("work".into()),
                    project: None,
                    connection: None,
                    max_charge: None,
                },
            ),
        ] {
            let refused = outcome(&platform(action)).unwrap_err();
            assert!(refused.contains(label), "{label}: {refused}");
        }
    }

    fn connection(action: ConnectionAction) -> Commands {
        Commands::Connection { action }
    }

    fn enroll(
        toolkit: &str,
        scopes: Vec<String>,
        shape: Option<&str>,
        agent: Option<&str>,
        no_open: bool,
    ) -> Commands {
        connection(ConnectionAction::Enroll {
            provider: toolkit.into(),
            scopes,
            shape: shape.map(str::to_string),
            agent: agent.map(str::to_string),
            no_open,
        })
    }

    #[test]
    fn hosted_connection_owner_reads_map_to_their_relay_operations() {
        for (action, operation) in [
            (ConnectionAction::Providers, "connection_providers"),
            (ConnectionAction::Ls, "connection_list"),
        ] {
            let (verb, args) = outcome(&connection(action)).unwrap();
            assert_eq!(verb, "platform_call");
            assert_eq!(args["operation"], json!(operation));
            assert_eq!(
                args.as_object().unwrap().len(),
                1,
                "a hosted connection read carries the operation and nothing else"
            );
        }
    }

    #[test]
    fn hosted_connection_enroll_sends_only_the_exact_toolkit_body() {
        for no_open in [true, false] {
            let (verb, args) = outcome(&enroll(
                "google_search_console",
                Vec::new(),
                None,
                None,
                no_open,
            ))
            .unwrap();
            assert_eq!(verb, "platform_call");
            assert_eq!(args["operation"], json!("connection_start"));
            assert_eq!(
                args["body"],
                json!({"toolkit": "google_search_console"}),
                "the relay admits exactly the toolkit"
            );
            assert_eq!(
                args.as_object().unwrap().len(),
                2,
                "--no-open selects nothing on the wire: hosted enrollment never opens a browser"
            );
        }
    }

    #[test]
    fn hosted_connection_enroll_refuses_local_only_flags() {
        for (label, scopes, shape, agent) in [
            (
                "--scope",
                vec!["search_console.read".to_string()],
                None,
                None,
            ),
            ("--shape", Vec::new(), Some("token"), None),
            ("--agent", Vec::new(), None, Some("synthetic-worker")),
        ] {
            let refused =
                outcome(&enroll("google_search_console", scopes, shape, agent, true)).unwrap_err();
            assert!(refused.contains(label), "{label}: {refused}");
            assert!(
                refused.contains("cannot"),
                "a discarded local flag must refuse, not be dropped: {refused}"
            );
        }
    }

    #[test]
    fn hosted_connection_enroll_refuses_an_unsafe_toolkit_before_dispatch() {
        for toolkit in [
            String::new(),
            "Google".into(),
            "../etc".into(),
            "a b".into(),
            "UPPER".into(),
            "a.b".into(),
            "1abc".into(),
            "_abc".into(),
            "a".repeat(65),
        ] {
            let refused = outcome(&enroll(&toolkit, Vec::new(), None, None, true)).unwrap_err();
            assert!(refused.contains("toolkit"), "{toolkit:?}: {refused}");
        }
        // The server's own grammar is accepted, hyphens and digits included.
        let (_, args) = outcome(&enroll(
            "google-search_console2",
            Vec::new(),
            None,
            None,
            true,
        ))
        .expect("a lowercase identifier toolkit is accepted");
        assert_eq!(args["body"]["toolkit"], json!("google-search_console2"));
    }

    #[test]
    fn hosted_connection_actions_outside_owner_enrollment_stay_unavailable() {
        // Local credential custody, rotation and SMTP keep refusing instead
        // of being half-mapped to a hosted operation that does not exist.
        // CAD-2233 routed revocation to the hosted `connection_revoke`
        // operation on purpose; its managed-caller owner gate is CAD-2320.
        let (verb, args) = outcome(&connection(ConnectionAction::Revoke {
            connection_id: "con_synthetic".into(),
        }))
        .expect("CAD-2233 maps revoke to its hosted operation");
        assert_eq!(verb, "platform_call");
        assert_eq!(
            args,
            json!({"operation": "connection_revoke", "connectionId": "con_synthetic"})
        );
        for action in [
            ConnectionAction::Show {
                connection_id: "con_synthetic".into(),
            },
            ConnectionAction::Check {
                connection_id: "con_synthetic".into(),
            },
            ConnectionAction::Manage { no_open: true },
        ] {
            let refused = outcome(&connection(action)).unwrap_err();
            assert!(
                refused.contains("not available on a remote org"),
                "{refused}"
            );
        }
    }

    #[test]
    fn only_the_three_owner_enrollment_acts_are_the_managed_caller_gate() {
        assert_eq!(
            connection_owner_verb(&connection(ConnectionAction::Providers)),
            Some("connection providers")
        );
        assert_eq!(
            connection_owner_verb(&connection(ConnectionAction::Ls)),
            Some("connection ls")
        );
        assert_eq!(
            connection_owner_verb(&enroll(
                "google_search_console",
                Vec::new(),
                None,
                None,
                true
            )),
            Some("connection enroll")
        );
        assert_eq!(
            connection_owner_verb(&connection(ConnectionAction::Show {
                connection_id: "con_synthetic".into()
            })),
            None
        );
        assert_eq!(connection_owner_verb(&Commands::MyWork), None);
    }

    #[test]
    fn hosted_connected_tools_maps_to_platform_call_and_allows_agents() {
        let bare = platform(PlatformAction::ConnectedTools { query: None });
        assert_eq!(connection_owner_verb(&bare), None);
        let (verb, args) = outcome(&bare).expect("bare connected-tools should be accepted");
        assert_eq!(verb, "platform_call");
        assert_eq!(args, json!({ "operation": "connected_tools" }));

        let filtered = platform(PlatformAction::ConnectedTools {
            query: Some("  linkedin  ".into()),
        });
        assert_eq!(connection_owner_verb(&filtered), None);
        let (verb, args) = outcome(&filtered).expect("filtered connected-tools should be accepted");
        assert_eq!(verb, "platform_call");
        assert_eq!(
            args,
            json!({ "operation": "connected_tools", "q": "linkedin" })
        );

        let too_long = platform(PlatformAction::ConnectedTools {
            query: Some("x".repeat(101)),
        });
        let err = outcome(&too_long).unwrap_err();
        assert!(err.contains("1-100"), "{err}");

        let empty = platform(PlatformAction::ConnectedTools {
            query: Some("   ".into()),
        });
        let err = outcome(&empty).unwrap_err();
        assert!(err.contains("1-100"), "{err}");

        let missing = std::path::Path::new("/nonexistent-cadence-state-dir");
        let local_err = super::super::platform::run_platform(
            missing,
            &PlatformAction::ConnectedTools { query: None },
        )
        .unwrap_err();
        assert!(local_err.to_string().contains("--org"), "{local_err}");
    }

    #[test]
    fn a_hosted_enrollment_success_is_only_its_validated_link() {
        let url = "https://provider.example.test/oauth?synthetic=1";
        let body = json!({"ok": true, "data": {"url": url}});
        let document = hosted_enrollment_document(&body).expect("a validated HTTPS link succeeds");
        assert_eq!(document, json!({"entry_url": url}));
        assert_eq!(
            document.as_object().unwrap().len(),
            1,
            "the link is the only user-facing value, and it is never repeated"
        );
        // The opaque query and an explicit valid port are preserved verbatim.
        for url in [
            "https://provider.example.test/oauth?a=1&b=%2F&c=two+words",
            "https://provider.example.test:443/oauth",
            "https://[2001:db8::1]:8443/oauth",
        ] {
            let body = json!({"ok": true, "data": {"url": url}});
            assert_eq!(
                hosted_enrollment_document(&body).expect("a valid HTTPS link succeeds"),
                json!({"entry_url": url})
            );
        }
        for refused in [
            json!({"ok": true}),
            json!({"ok": true, "data": {}}),
            json!({"ok": false, "data": {"url": url}}),
            json!({"ok": true, "data": {"url": "http://provider.example.test/oauth"}}),
            json!({"ok": true, "data": {"url": "/oauth"}}),
            json!({"ok": true, "data": {"url": "https://"}}),
            json!({"ok": true, "data": {"url": "https://provider.example.test}not"}}),
            json!({"ok": true, "data": {"url": "https://provider.example.test:notaport/x"}}),
            json!({"ok": true, "data": {"url": "https://provider.example.test:999999/oauth"}}),
            json!({"ok": true, "data": {"url": "https://provider.example.test:65536/oauth"}}),
            json!({"ok": true, "data": {"url": "https://provider.example.test:/oauth"}}),
            json!({"ok": true, "data": {"url": "https://user:secret@provider.example.test/x"}}),
            json!({"ok": true, "data": {"url": "https://provider.example.test/\n"}}),
        ] {
            assert!(
                hosted_enrollment_document(&refused).is_err(),
                "must not report a link it cannot verify: {refused}"
            );
        }
    }

    #[test]
    fn hosted_platform_mixed_query_and_body_preserve_distinct_replay_keys() {
        use clap::Parser;

        let replay_key = |body: &str, query: &str| {
            let cli = Cli::try_parse_from([
                "cadence",
                "--org",
                "acme",
                "platform",
                "call",
                "example_tool",
                "--input",
                body,
                "--query",
                query,
            ])
            .unwrap_or_else(|error| {
                panic!("a hosted tool must accept query fields alongside its POST body: {error}")
            });
            let (_, args) = outcome(&cli.command).expect("mixed-input call needs a replay key");
            args["key"]
                .as_str()
                .expect("a hosted call needs a replay handle")
                .to_owned()
        };

        let original = replay_key(r#"{"prompt":"alpha"}"#, r#"{"resource":"first"}"#);
        let repeated = replay_key(r#"{"prompt":"alpha"}"#, r#"{"resource":"first"}"#);
        let changed_query = replay_key(r#"{"prompt":"alpha"}"#, r#"{"resource":"second"}"#);
        let changed_body = replay_key(r#"{"prompt":"beta"}"#, r#"{"resource":"first"}"#);

        assert_eq!(
            original, repeated,
            "repeating the same mixed-input invocation must reconcile the original call"
        );
        assert_ne!(
            original, changed_query,
            "changing only the query must not replay a call for a different resource"
        );
        assert_ne!(
            original, changed_body,
            "changing only the body must not replay a call with different content"
        );
    }

    #[test]
    fn hosted_app_skill_maps_to_app_skill_platform_call() {
        use clap::Parser;

        let parse_skill = |app: &str, skill: &str| {
            let cli = Cli::try_parse_from(["cadence", "app", "skill", app, skill])
                .expect("app skill parses cleanly");
            outcome(&cli.command).expect("app skill maps to platform_call")
        };

        let (verb, args) = parse_skill("accounting", "bookkeeping");
        assert_eq!(verb, "platform_call");
        assert_eq!(args["operation"], json!("call"));
        assert_eq!(args["tool"], json!("app_skill"));
        assert_eq!(
            args["body"],
            json!({
                "app": "accounting",
                "skill": "bookkeeping",
            })
        );
        let key = args["key"]
            .as_str()
            .expect("app skill carries a replay handle");
        assert!(valid_platform_handle(key), "{key}");

        let (_, repeated) = parse_skill("accounting", "bookkeeping");
        assert_eq!(repeated["key"], json!(key));

        let (_, other) = parse_skill("accounting", "tax");
        assert_ne!(other["key"], json!(key));

        assert!(
            Cli::try_parse_from([
                "cadence",
                "app",
                "skill",
                "accounting",
                "bookkeeping",
                "--ref",
                "x"
            ])
            .is_err(),
            "app skill must not accept an unsupported --ref flag"
        );
    }

    #[test]
    fn hosted_app_pending_maps_to_board_pending_actions_with_optional_filters() {
        use clap::Parser;

        let cli = Cli::try_parse_from(["cadence", "app", "pending"])
            .expect("bare app pending parses cleanly");
        let (verb, args) = outcome(&cli.command).expect("app pending maps to platform_call");
        assert_eq!(verb, "platform_call");
        assert_eq!(args["operation"], json!("call"));
        assert_eq!(args["tool"], json!("board_pending_actions"));
        assert_eq!(args["body"], json!({}));
        let key = args["key"]
            .as_str()
            .expect("app pending carries a replay handle");
        assert!(valid_platform_handle(key), "{key}");

        let filtered = Cli::try_parse_from([
            "cadence",
            "app",
            "pending",
            "--status",
            "pending",
            "--id",
            "act_123",
            "--conversation",
            "conv_456",
        ])
        .expect("filtered app pending parses cleanly");
        let (_, filtered_args) = outcome(&filtered.command).expect("filtered app pending maps");
        assert_eq!(
            filtered_args["body"],
            json!({
                "status": "pending",
                "id": "act_123",
                "conversation": "conv_456",
            })
        );

        for status in ["approved", "denied"] {
            let cli = Cli::try_parse_from(["cadence", "app", "pending", "--status", status])
                .unwrap_or_else(|e| panic!("status {status} should parse: {e}"));
            let (_, parsed) = outcome(&cli.command).expect("status filter maps");
            assert_eq!(parsed["body"], json!({ "status": status }));
        }

        assert!(
            Cli::try_parse_from(["cadence", "app", "pending", "--status", "invalid"]).is_err(),
            "app pending must reject unknown --status values"
        );
    }

    #[test]
    fn hosted_app_pending_decisions_and_approvals_map_to_hosted_verbs() {
        use super::super::app::{run as run_local_app, ApprovalsAction};
        use clap::Parser;

        let list =
            Cli::try_parse_from(["cadence", "app", "pending", "list", "--status", "pending"])
                .expect("app pending list parses");
        let (verb, args) = outcome(&list.command).expect("pending list maps");
        assert_eq!(verb, "platform_call");
        assert_eq!(args["tool"], json!("board_pending_actions"));
        assert_eq!(args["body"], json!({ "status": "pending" }));

        let approve_once =
            Cli::try_parse_from(["cadence", "app", "pending", "approve", "act_123", "--once"])
                .expect("app pending approve --once parses");
        let (verb, args) = outcome(&approve_once.command).expect("approve --once maps");
        assert_eq!(verb, "app_pending_approve");
        assert_eq!(args, json!({ "action_id": "act_123" }));

        let approve_always = Cli::try_parse_from([
            "cadence",
            "app",
            "pending",
            "approve",
            "act_456",
            "--always",
            "--ttl-seconds",
            "604800",
            "--max-lines",
            "200",
            "--max-amount-minor",
            "500000",
            "--scope-json",
            r#"{"bank_account_id":"ba_1"}"#,
        ])
        .expect("app pending approve --always parses");
        let (verb, args) = outcome(&approve_always.command).expect("approve --always maps");
        assert_eq!(verb, "app_pending_approve");
        assert_eq!(
            args,
            json!({
                "action_id": "act_456",
                "always": true,
                "consent_confirmed": true,
                "ttl_seconds": 604800,
                "max_lines": 200,
                "max_amount_minor": 500000,
                "scope": { "bank_account_id": "ba_1" }
            })
        );

        assert!(
            Cli::try_parse_from([
                "cadence", "app", "pending", "approve", "act_456", "--once", "--always",
            ])
            .is_err(),
            "--once and --always must be mutually exclusive"
        );
        assert!(
            Cli::try_parse_from([
                "cadence",
                "app",
                "pending",
                "approve",
                "act_456",
                "--ttl-seconds",
                "3600",
            ])
            .is_err(),
            "--ttl-seconds must require --always"
        );

        let reject = Cli::try_parse_from([
            "cadence",
            "app",
            "pending",
            "reject",
            "act_789",
            "--reason",
            "duplicate upload",
        ])
        .expect("app pending reject parses");
        let (verb, args) = outcome(&reject.command).expect("reject maps");
        assert_eq!(verb, "app_pending_reject");
        assert_eq!(
            args,
            json!({ "action_id": "act_789", "reason": "duplicate upload" })
        );

        let approvals_list =
            Cli::try_parse_from(["cadence", "app", "approvals", "list", "--app", "accounting"])
                .expect("app approvals list parses");
        let (verb, args) = outcome(&approvals_list.command).expect("approvals list maps");
        assert_eq!(verb, "app_grants_list");
        assert_eq!(args, json!({ "app": "accounting" }));

        let approvals_revoke = Cli::try_parse_from([
            "cadence",
            "app",
            "approvals",
            "revoke",
            "ag_123",
            "--app",
            "accounting",
        ])
        .expect("app approvals revoke parses");
        let (verb, args) = outcome(&approvals_revoke.command).expect("approvals revoke maps");
        assert_eq!(verb, "app_grants_revoke");
        assert_eq!(args, json!({ "grant_id": "ag_123", "app": "accounting" }));

        let approvals = AppAction::Approvals {
            action: ApprovalsAction::List { app: None },
        };
        assert!(approvals.is_hosted_action());
        let err =
            run_local_app(PathBuf::from("/nonexistent-cadence-state-dir"), approvals).unwrap_err();
        assert_eq!(err.kind(), "usage", "{err}");
        assert!(err.to_string().contains("--org"), "{err}");
    }

    #[test]
    fn hosted_app_skill_and_pending_require_org_and_stay_off_local_daemon() {
        use super::super::app::{run as run_local_app, PendingStatus};

        let skill = AppAction::Skill {
            app: "accounting".into(),
            skill: "bookkeeping".into(),
        };
        let pending = AppAction::Pending {
            action: None,
            status: Some(PendingStatus::Pending),
            id: None,
            conversation: None,
        };
        assert!(skill.is_hosted_action());
        assert!(pending.is_hosted_action());
        assert!(!AppAction::Ls { project: None }.is_hosted_action());

        for action in [skill, pending] {
            let err =
                run_local_app(PathBuf::from("/nonexistent-cadence-state-dir"), action).unwrap_err();
            assert_eq!(err.kind(), "usage", "{err}");
            assert!(err.to_string().contains("--org"), "{err}");
        }
    }

    #[test]
    fn hosted_app_autonomy_show_and_set_build_verbs_and_stay_off_local_daemon() {
        use super::super::app::{run as run_local_app, AppAutonomyAction};
        use clap::Parser;

        let show = Cli::try_parse_from(["cadence", "app", "autonomy", "show", "crm"])
            .expect("app autonomy show parses cleanly");
        assert_eq!(
            outcome(&show.command).expect("app autonomy show maps to app_autonomy_show"),
            ("app_autonomy_show", json!({ "app": "crm" }))
        );

        let set = Cli::try_parse_from([
            "cadence",
            "app",
            "autonomy",
            "set",
            "crm",
            "--read-only",
            "false",
            "--tier1-auto-apply",
            "true",
            "--if-rev",
            "3",
        ])
        .expect("app autonomy set parses cleanly");
        assert_eq!(
            outcome(&set.command).expect("app autonomy set maps to app_autonomy_set"),
            (
                "app_autonomy_set",
                json!({
                    "app": "crm",
                    "read_only": false,
                    "tier1_auto_apply": true,
                    "if_rev": 3,
                })
            )
        );

        let missing_flags = Cli::try_parse_from(["cadence", "app", "autonomy", "set", "crm"])
            .expect("flags validated on build");
        let err = outcome(&missing_flags.command).unwrap_err();
        assert!(
            err.contains("--read-only") && err.contains("--tier1-auto-apply"),
            "{err}"
        );

        let action = AppAction::Autonomy {
            action: AppAutonomyAction::Show { app: "crm".into() },
        };
        assert!(action.is_hosted_action());
        let local_err =
            run_local_app(PathBuf::from("/nonexistent-cadence-state-dir"), action).unwrap_err();
        assert_eq!(local_err.kind(), "usage", "{local_err}");
        assert!(local_err.to_string().contains("--org"), "{local_err}");
    }

    #[test]
    fn hosted_app_autonomy_is_refused_to_a_managed_caller_before_any_request() {
        use super::super::app::{AppAutonomyAction, ApprovalsAction, PendingAction};
        let _lock = crate::cli::org::tests::RESOLVE_ENV
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::env::set_var("CADENCE_ALIAS", "synthetic-worker");
        let target = || cadence_agent::remote_cli::RemoteTarget {
            org: "acme".into(),
            endpoint: "https://127.0.0.1:1".into(),
            org_id: "ws_synthetic".into(),
            identity: None,
        };
        let out = [
            run(
                target(),
                Commands::App {
                    action: AppAction::Autonomy {
                        action: AppAutonomyAction::Show { app: "crm".into() },
                    },
                },
                1,
                None,
                Some("app autonomy show".into()),
            ),
            run(
                target(),
                Commands::App {
                    action: AppAction::Autonomy {
                        action: AppAutonomyAction::Set {
                            app: "crm".into(),
                            read_only: Some(false),
                            tier1_auto_apply: Some(true),
                            if_rev: Some(1),
                        },
                    },
                },
                1,
                None,
                Some("app autonomy set".into()),
            ),
            run(
                target(),
                Commands::App {
                    action: AppAction::Approvals {
                        action: ApprovalsAction::List {
                            app: Some("accounting".into()),
                        },
                    },
                },
                1,
                None,
                Some("app approvals list".into()),
            ),
            run(
                target(),
                Commands::App {
                    action: AppAction::Approvals {
                        action: ApprovalsAction::Revoke {
                            grant_id: "ag_1".into(),
                            app: Some("accounting".into()),
                        },
                    },
                },
                1,
                None,
                Some("app approvals revoke".into()),
            ),
            run(
                target(),
                Commands::App {
                    action: AppAction::Pending {
                        action: Some(PendingAction::Approve {
                            action_id: "act_1".into(),
                            once: true,
                            always: false,
                            ttl_seconds: None,
                            max_lines: None,
                            max_amount_minor: None,
                            scope_json: None,
                        }),
                        status: None,
                        id: None,
                        conversation: None,
                    },
                },
                1,
                None,
                Some("app pending approve".into()),
            ),
            run(
                target(),
                Commands::App {
                    action: AppAction::Pending {
                        action: Some(PendingAction::Reject {
                            action_id: "act_1".into(),
                            reason: Some("nope".into()),
                        }),
                        status: None,
                        id: None,
                        conversation: None,
                    },
                },
                1,
                None,
                Some("app pending reject".into()),
            ),
        ];
        std::env::remove_var("CADENCE_ALIAS");
        for result in out {
            let err = result.unwrap_err();
            assert!(err.to_string().contains("managed caller"), "{err}");
            assert!(err.to_string().contains("Nothing was sent"), "{err}");
        }
    }

    struct AgentLs {
        all: bool,
        state: Vec<String>,
        provider: Vec<String>,
        kind: Vec<String>,
        project: Vec<String>,
        sort: Option<String>,
        limit: Option<usize>,
        fields: Vec<String>,
    }
    fn agent_ls(f: impl FnOnce(&mut AgentLs)) -> Commands {
        let mut ls = AgentLs {
            all: false,
            state: vec![],
            provider: vec![],
            kind: vec![],
            project: vec![],
            sort: None,
            limit: None,
            fields: vec![],
        };
        f(&mut ls);
        Commands::Agent {
            action: AgentAction::List {
                all: ls.all,
                state: ls.state,
                provider: ls.provider,
                kind: ls.kind,
                project: ls.project,
                sort: ls.sort,
                limit: ls.limit,
                fields: ls.fields,
                placement: None,
                json: false,
            },
        }
    }

    #[derive(Default)]
    struct IssueLs {
        project: Vec<String>,
        status: Vec<String>,
        tags: Vec<String>,
        epic: Vec<String>,
        owner: Vec<String>,
        component: Vec<String>,
        priority: Vec<String>,
        types: Vec<String>,
        milestone: Vec<String>,
        stage: Vec<String>,
        health: Vec<String>,
        plan: Vec<String>,
        since: Option<String>,
        until: Option<String>,
        open: bool,
        ready: bool,
        blocked: bool,
        at: Option<String>,
        sort: Option<String>,
        limit: Option<usize>,
        fields: Vec<String>,
        summary: bool,
    }
    fn issue_ls(f: impl FnOnce(&mut IssueLs)) -> Commands {
        let mut ls = IssueLs::default();
        f(&mut ls);
        Commands::Issue {
            action: IssueAction::Ls {
                project: ls.project,
                status: ls.status,
                tags: ls.tags,
                epic: ls.epic,
                owner: ls.owner,
                component: ls.component,
                priority: ls.priority,
                types: ls.types,
                milestone: ls.milestone,
                stage: ls.stage,
                health: ls.health,
                plan: ls.plan,
                since: ls.since,
                until: ls.until,
                open: ls.open,
                ready: ls.ready,
                blocked: ls.blocked,
                at: ls.at,
                sort: ls.sort,
                limit: ls.limit,
                fields: ls.fields,
                summary: ls.summary,
                json: false,
            },
        }
    }

    fn inbox_cmd(
        alias: Option<&str>,
        peek: bool,
        after: Option<i64>,
        wait: u64,
        follow: bool,
        reader: Option<&str>,
        exec: Option<Vec<String>>,
    ) -> Commands {
        Commands::Inbox {
            alias: alias.map(str::to_string),
            action: None,
            peek,
            after,
            wait,
            follow,
            reader: reader.map(str::to_string),
            exec,
            exec_retry_ms: 1000,
            exec_timeout_ms: 120_000,
            exec_max_failures: 5,
        }
    }

    #[test]
    fn agent_list_filters_use_the_plural_names_the_route_reads() {
        let (verb, args) = outcome(&agent_ls(|l| {
            l.state = vec!["idle".into(), "busy".into()];
            l.provider = vec!["pi".into()];
            l.kind = vec!["pty".into()];
        }))
        .unwrap();
        assert_eq!(verb, "agent_list");
        assert_eq!(
            args,
            json!({
                "states": ["idle", "busy"],
                "providers": ["pi"],
                "kinds": ["pty"],
            })
        );
    }

    #[test]
    fn agent_list_unsupported_flags_refuse_before_any_request() {
        type Cases = Vec<(&'static str, fn(&mut AgentLs))>;
        let cases: Cases = vec![
            ("--all", |l| l.all = true),
            ("--project", |l| l.project = vec!["cadence".into()]),
            ("--sort", |l| l.sort = Some("alias".into())),
            ("--limit", |l| l.limit = Some(3)),
            ("--fields", |l| l.fields = vec!["alias".into()]),
        ];
        for (flag, over) in cases {
            let err = outcome(&agent_ls(over)).unwrap_err();
            assert!(err.contains(flag), "{flag}: {err}");
        }
    }

    #[test]
    fn agent_show_sends_alias_and_limit_or_refuses_since() {
        let (verb, args) = outcome(&Commands::Agent {
            action: AgentAction::Show {
                alias: "w1".into(),
                limit: Some(5),
                since: None,
                all: false,
            },
        })
        .unwrap();
        assert_eq!(verb, "agent_show");
        assert_eq!(args, json!({"alias": "w1", "limit": 5}));

        let (_, args) = outcome(&Commands::Agent {
            action: AgentAction::Show {
                alias: "w1".into(),
                limit: None,
                since: None,
                all: false,
            },
        })
        .unwrap();
        assert_eq!(args["limit"], json!(20));

        let (_, args) = outcome(&Commands::Agent {
            action: AgentAction::Show {
                alias: "w1".into(),
                limit: None,
                since: None,
                all: true,
            },
        })
        .unwrap();
        assert_eq!(args, json!({"alias": "w1"}));
        let err = outcome(&Commands::Agent {
            action: AgentAction::Show {
                alias: "w1".into(),
                limit: None,
                since: Some("m1".into()),
                all: false,
            },
        })
        .unwrap_err();
        assert!(err.contains("--since"), "{err}");
    }

    #[test]
    fn agent_roles_crosses_the_relay_without_arguments() {
        let (verb, args) = outcome(&Commands::Agent {
            action: AgentAction::Roles,
        })
        .unwrap();
        assert_eq!(verb, "agent_roles");
        assert_eq!(args, json!({}));
    }

    #[test]
    fn agent_profile_reads_send_only_the_profile_id() {
        let (verb, args) = outcome(&Commands::Agent {
            action: AgentAction::Profiles,
        })
        .unwrap();
        assert_eq!(verb, "agent_profile_list");
        assert_eq!(args, json!({}));

        let (verb, args) = outcome(&Commands::Agent {
            action: AgentAction::Context {
                id: "ap_11111111-2222-4333-8444-555555555555".into(),
            },
        })
        .unwrap();
        assert_eq!(verb, "agent_profile_context");
        assert_eq!(
            args,
            json!({"id": "ap_11111111-2222-4333-8444-555555555555"})
        );
    }

    #[test]
    fn agent_profile_commands_map_to_the_hosted_verbs() {
        use crate::cli::agent_profile::ProfileAction;
        let id = "ap_11111111-2222-4333-8444-555555555555";
        let profile = |action| Commands::Agent {
            action: AgentAction::Profile { action },
        };
        let (verb, args) = outcome(&profile(ProfileAction::Get { id: id.into() })).unwrap();
        assert_eq!((verb, args), ("agent_profile_show", json!({"id": id})));

        let (verb, args) = outcome(&profile(ProfileAction::Create {
            alias: "ledger".into(),
            catalogue: "accountant".into(),
            job_file: None,
            model: Some("inherit".into()),
        }))
        .unwrap();
        assert_eq!(verb, "agent_profile_create");
        assert_eq!(
            args,
            json!({"alias": "ledger", "catalogue": "accountant", "model": "inherit"})
        );

        let (verb, args) = outcome(&profile(ProfileAction::Edit {
            id: id.into(),
            set: vec!["role=Planner".into()],
            set_json: vec!["skills=[\"a\"]".into()],
            file: vec![],
            expect_rev: Some(4),
            latest: false,
        }))
        .unwrap();
        assert_eq!(verb, "agent_profile_update");
        assert_eq!(
            args,
            json!({"id": id, "expectedRevision": 4, "role": "Planner", "skills": ["a"]})
        );

        let (verb, args) = outcome(&profile(ProfileAction::Archive {
            id: id.into(),
            expect_rev: Some(4),
            latest: false,
        }))
        .unwrap();
        assert_eq!(verb, "agent_profile_update");
        assert_eq!(
            args,
            json!({"id": id, "expectedRevision": 4, "status": "archived"})
        );
    }

    #[test]
    fn agent_enroll_commands_map_to_the_hosted_verbs() {
        use crate::cli::agent_enroll::EnrollAction;
        let id = "ap_11111111-2222-4333-8444-555555555555";
        let req = "cae_11111111-2222-4333-8444-555555555555";
        let enroll = |action| Commands::Agent {
            action: AgentAction::Enroll { action },
        };

        assert_eq!(
            outcome(&enroll(EnrollAction::Start { profile: None })).unwrap(),
            ("agent_enroll_start", json!({}))
        );
        assert_eq!(
            outcome(&enroll(EnrollAction::Start {
                profile: Some(id.into()),
            }))
            .unwrap(),
            ("agent_enroll_start", json!({"profile_id": id}))
        );
        assert_eq!(
            outcome(&enroll(EnrollAction::Status)).unwrap(),
            ("agent_enroll_status", json!({}))
        );
        assert_eq!(
            outcome(&enroll(EnrollAction::List)).unwrap(),
            ("agent_enroll_list", json!({}))
        );
        assert_eq!(
            outcome(&enroll(EnrollAction::Approve {
                request: req.into(),
                profile: id.into(),
                write: false,
            }))
            .unwrap(),
            (
                "agent_enroll_approve",
                json!({"request_id": req, "profile_id": id})
            )
        );
        assert_eq!(
            outcome(&enroll(EnrollAction::Approve {
                request: req.into(),
                profile: id.into(),
                write: true,
            }))
            .unwrap(),
            (
                "agent_enroll_approve",
                json!({"request_id": req, "profile_id": id, "capabilities": ["cli.read", "cli.write"]})
            )
        );
        assert_eq!(
            outcome(&enroll(EnrollAction::Revoke {
                request: req.into(),
            }))
            .unwrap(),
            ("agent_enroll_revoke", json!({"request_id": req}))
        );
    }

    #[test]
    fn status_refuses_group_all_and_watch() {
        for command in [
            Commands::Status {
                group: Some("pm".into()),
                all: false,
                json: false,
                watch: None,
                placement: None,
            },
            Commands::Status {
                group: None,
                all: true,
                json: false,
                watch: None,
                placement: None,
            },
            Commands::Status {
                group: None,
                all: false,
                json: false,
                watch: Some(2),
                placement: None,
            },
        ] {
            assert!(outcome(&command).is_err());
        }
        let (verb, args) = outcome(&Commands::Status {
            group: None,
            all: false,
            json: false,
            watch: None,
            placement: None,
        })
        .unwrap();
        assert_eq!(verb, "status");
        assert_eq!(args, json!({}));
    }

    #[test]
    fn issue_new_preserves_optional_retry_id() {
        let parse = |key: &str| {
            Cli::try_parse_from([
                "cadence",
                "issue",
                "new",
                "Synthetic issue",
                "--project",
                "demo",
                "--request-id",
                key,
            ])
            .expect("issue new accepts a retry ID")
        };
        let (verb, args) = outcome(&parse(" create-1 ").command).unwrap();
        assert_eq!(verb, "issue_new");
        assert_eq!(
            args,
            json!({
                "project": "demo",
                "title": "Synthetic issue",
                "request_id": " create-1 "
            })
        );
        for invalid in [" ", &"x".repeat(129)] {
            let err = outcome(&parse(invalid).command).unwrap_err();
            assert!(err.contains("--request-id"), "{err}");
        }
        let without_key = Cli::try_parse_from([
            "cadence",
            "issue",
            "new",
            "Synthetic issue",
            "--project",
            "demo",
        ])
        .unwrap();
        let (_, args) = outcome(&without_key.command).unwrap();
        assert!(args.get("request_id").is_none());
    }

    #[test]
    fn issue_ls_sends_only_the_filter_the_route_owns() {
        use cadence_agent::remote_cli::{RemoteAnswer, ISSUE_LS_LIMIT_UNSUPPORTED};

        let command = issue_ls(|l| {
            l.project = vec!["ops".into()];
            l.status = vec!["doing".into()];
            l.tags = vec!["t".into()];
            l.owner = vec!["me".into()];
            l.plan = vec!["approved".into()];
            l.open = true;
            l.limit = Some(2);
        });
        let (verb, args) = verb_for(&command, None).unwrap();
        assert_eq!(verb, "issue_ls");
        let mut expected_args = json!({
            "project": "ops",
            "status": ["doing"], "tag": ["t"], "owner": ["me"],
            "plan": ["approved"], "open": true, "limit": 2,
        });
        assert_eq!(Some(&args), expected_args.as_object());

        for bad_limit in [0usize, 5001usize] {
            let err = outcome(&issue_ls(|l| l.limit = Some(bad_limit))).unwrap_err();
            assert!(err.contains("--limit"), "{bad_limit}: {err}");
        }

        let legacy_body = json!({
            "issues": [{"id": "OPS-1"}, {"id": "OPS-2"}, {"id": "OPS-3"}]
        });
        let Commands::Issue { action } = command else {
            unreachable!();
        };
        let mut replies = [
            Err(Error::invalid(
                ISSUE_LS_LIMIT_UNSUPPORTED,
                "the board does not know `limit` for `issue ls`",
            )),
            Ok(RemoteAnswer::Ok(legacy_body)),
        ]
        .into_iter();
        let answer = issue_query::call(&action, args, "ops", |sent| {
            assert_eq!(Some(&sent), expected_args.as_object());
            expected_args.as_object_mut().unwrap().remove("limit");
            replies.next().expect("unexpected issue ls request")
        })
        .unwrap();
        let RemoteAnswer::Ok(legacy_body) = answer else {
            panic!("expected a successful issue list after the compatibility retry");
        };
        assert_eq!(
            legacy_body,
            json!({"issues": [{"id": "OPS-1"}, {"id": "OPS-2"}]})
        );
    }

    #[test]
    fn issue_ls_refuses_more_than_one_project() {
        // CAD-1999: the hosted route filters a single key; a repeated
        // `--project` must refuse, never silently keep one of them.
        let err = outcome(&issue_ls(|l| l.project = vec!["ops".into(), "cad".into()])).unwrap_err();
        assert!(err.contains("one --project"), "{err}");
    }

    #[test]
    fn issue_ls_rejects_every_flag_the_route_cannot_apply() {
        type Cases = Vec<(&'static str, fn(&mut IssueLs))>;
        let cases: Cases = vec![
            ("--stage", |l| l.stage = vec!["build".into()]),
            ("--health", |l| l.health = vec!["on_track".into()]),
            ("--since", |l| l.since = Some("7d".into())),
            ("--until", |l| l.until = Some("now".into())),
            ("--ready", |l| l.ready = true),
            ("--blocked", |l| l.blocked = true),
            ("--at", |l| l.at = Some("HEAD~1".into())),
            ("--sort", |l| l.sort = Some("id".into())),
            ("--fields", |l| l.fields = vec!["id".into()]),
            ("--summary", |l| l.summary = true),
        ];
        for (flag, over) in cases {
            let err = outcome(&issue_ls(over)).unwrap_err();
            assert!(err.contains(flag), "{flag}: {err}");
        }
    }

    #[test]
    fn issue_show_and_history_keep_their_id_limit_contract() {
        let (verb, args) = outcome(&Commands::Issue {
            action: IssueAction::Show {
                id: "CAD-1".into(),
                json: false,
            },
        })
        .unwrap();
        assert_eq!(verb, "issue_show");
        assert_eq!(args, json!({"id": "CAD-1"}));

        let (verb, args) = outcome(&Commands::Issue {
            action: IssueAction::Bundle {
                id: "CAD-1".into(),
                profile: None,
                json: false,
            },
        })
        .unwrap();
        assert_eq!(verb, "issue_bundle");
        assert_eq!(args, json!({"id": "CAD-1"}));

        let (verb, args) = outcome(&Commands::Issue {
            action: IssueAction::Bundle {
                id: "CAD-1".into(),
                profile: Some("ap_test_1".into()),
                json: false,
            },
        })
        .unwrap();
        assert_eq!(verb, "issue_bundle");
        assert_eq!(args, json!({"id": "CAD-1", "profile_id": "ap_test_1"}));

        let (verb, args) = outcome(&Commands::Issue {
            action: IssueAction::Log {
                id: "CAD-1".into(),
                limit: 50,
            },
        })
        .unwrap();
        assert_eq!(verb, "issue_history");
        assert_eq!(args, json!({"id": "CAD-1"}));
        let (_, args) = outcome(&Commands::Issue {
            action: IssueAction::Log {
                id: "CAD-1".into(),
                limit: 10,
            },
        })
        .unwrap();
        assert_eq!(args, json!({"id": "CAD-1", "limit": 10}));
    }

    #[test]
    fn ticket_message_verbs_send_exactly_what_the_tenant_reads() {
        let say = |from: Option<&str>| {
            outcome(&Commands::Issue {
                action: IssueAction::Say {
                    id: "CAD-1".into(),
                    to: "developer".into(),
                    from: from.map(Into::into),
                    message: "tm-1".into(),
                    text: Some("REVISE: head moved".into()),
                    file: None,
                },
            })
            .unwrap()
        };
        let (verb, args) = say(Some("reviewer"));
        assert_eq!(verb, "issue_message_send");
        assert_eq!(
            args,
            json!({
                "id": "CAD-1",
                "to": "developer",
                "from": "reviewer",
                "message": "tm-1",
                "text": "REVISE: head moved",
            })
        );
        // Unset options are absent, not null: the tenant's argument check is exact.
        assert!(say(None).1.get("from").is_none());

        let messages = |to: Option<&str>, after: Option<u64>| {
            outcome(&Commands::Issue {
                action: IssueAction::Messages {
                    id: "CAD-1".into(),
                    to: to.map(Into::into),
                    after,
                },
            })
            .unwrap()
        };
        assert_eq!(
            messages(None, None),
            ("issue_messages", json!({"id": "CAD-1"}))
        );
        assert_eq!(
            messages(Some("developer"), Some(7)).1,
            json!({"id": "CAD-1", "to": "developer", "after": 7})
        );

        let (verb, args) = outcome(&Commands::Issue {
            action: IssueAction::MessagesRead {
                id: "CAD-1".into(),
                role: "developer".into(),
                through: 7,
            },
        })
        .unwrap();
        assert_eq!(verb, "issue_messages_read");
        assert_eq!(
            args,
            json!({"id": "CAD-1", "role": "developer", "through": 7})
        );
    }

    #[test]
    fn ticket_message_verbs_refuse_a_bad_value_before_the_wire() {
        let say = |to: &str, from: Option<&str>, message: &str, text: &str| {
            outcome(&Commands::Issue {
                action: IssueAction::Say {
                    id: "CAD-1".into(),
                    to: to.into(),
                    from: from.map(Into::into),
                    message: message.into(),
                    text: Some(text.into()),
                    file: None,
                },
            })
        };
        assert!(say(&"r".repeat(32), None, &"m".repeat(64), &"x".repeat(16_000)).is_ok());
        for bad in [
            say("Not A Role", None, "tm-1", "hi"),
            say("-dev", None, "tm-1", "hi"),
            say("", None, "tm-1", "hi"),
            say(&"r".repeat(33), None, "tm-1", "hi"),
            say("developer", Some("Not A Role"), "tm-1", "hi"),
            say("developer", None, "sys-reserved", "hi"),
            say("developer", None, "-leading", "hi"),
            say("developer", None, &"m".repeat(65), "hi"),
            say("developer", None, "tm-1", "   "),
            say("developer", None, "tm-1", &"x".repeat(16_001)),
        ] {
            assert!(bad.unwrap_err().contains("nothing was sent"));
        }
        let too_big = 1u64 << 53;
        assert!(outcome(&Commands::Issue {
            action: IssueAction::Messages {
                id: "CAD-1".into(),
                to: None,
                after: Some(too_big),
            },
        })
        .is_err());
        assert!(outcome(&Commands::Issue {
            action: IssueAction::MessagesRead {
                id: "CAD-1".into(),
                role: "developer".into(),
                through: too_big,
            },
        })
        .is_err());
    }

    // CAD-2083 acceptance, written from the ticket by the reviewer: real argv,
    // the real verb map, and the tenant's own grammar (`TICKET_ROLE`,
    // `TICKET_MESSAGE_ID`, `TICKET_MESSAGE_BODY_MAX`, `Number.isSafeInteger`).
    fn cad2083_argv(args: &[String]) -> std::result::Result<(&'static str, Value), String> {
        use clap::Parser;
        let mut argv = vec!["cadence".to_string(), "--org".into(), "acme".into()];
        argv.extend_from_slice(args);
        let cli = crate::cli::Cli::try_parse_from(argv).map_err(|e| e.to_string())?;
        outcome(&cli.command)
    }

    fn cad2083_say(to: &str, from: Option<&str>, message: &str, text: &str) -> Vec<String> {
        let mut args: Vec<String> = ["issue", "say", "CAD-1"].map(Into::into).to_vec();
        args.push(format!("--to={to}"));
        if let Some(from) = from {
            args.push(format!("--from={from}"));
        }
        args.push(format!("--message={message}"));
        args.push(format!("--text={text}"));
        args
    }

    #[test]
    fn cad2083_argv_sends_exactly_the_keys_the_tenant_admits() {
        assert_eq!(
            cad2083_argv(&cad2083_say("developer", Some("reviewer"), "tm-1", "hi")).unwrap(),
            (
                "issue_message_send",
                json!({"id": "CAD-1", "to": "developer", "from": "reviewer",
                    "message": "tm-1", "text": "hi"})
            )
        );
        // The tenant's `exactKeys` and role check refuse a null: unset is absent.
        assert_eq!(
            cad2083_argv(&cad2083_say("developer", None, "tm-1", "hi")).unwrap(),
            (
                "issue_message_send",
                json!({"id": "CAD-1", "to": "developer", "message": "tm-1", "text": "hi"})
            )
        );
        let argv =
            |args: &[&str]| cad2083_argv(&args.iter().map(ToString::to_string).collect::<Vec<_>>());
        assert_eq!(
            argv(&["issue", "messages", "CAD-1"]).unwrap(),
            ("issue_messages", json!({"id": "CAD-1"}))
        );
        assert_eq!(
            argv(&[
                "issue",
                "messages",
                "CAD-1",
                "--to",
                "developer",
                "--after",
                "0"
            ])
            .unwrap(),
            (
                "issue_messages",
                json!({"id": "CAD-1", "to": "developer", "after": 0})
            )
        );
        assert_eq!(
            argv(&[
                "issue",
                "messages-read",
                "CAD-1",
                "--role",
                "developer",
                "--through",
                "7"
            ])
            .unwrap(),
            (
                "issue_messages_read",
                json!({"id": "CAD-1", "role": "developer", "through": 7})
            )
        );
        // `--role` and `--through` are both required by the tenant.
        assert!(argv(&["issue", "messages-read", "CAD-1", "--role", "developer"]).is_err());
        assert!(argv(&["issue", "messages-read", "CAD-1", "--through", "7"]).is_err());
    }

    #[test]
    fn cad2083_values_follow_the_tenant_grammar_before_the_wire() {
        let refused = |args: Vec<String>| {
            let err = cad2083_argv(&args).unwrap_err();
            assert!(err.contains("nothing was sent"), "{args:?}: {err}");
        };
        let long_role = "r".repeat(32);
        for good in ["a", "a-", "a1", long_role.as_str()] {
            cad2083_argv(&cad2083_say(good, Some(good), "tm-1", "hi")).unwrap();
        }
        let too_long_role = "r".repeat(33);
        for bad in [
            "",
            "-a",
            "1a",
            "A",
            "a_b",
            "é",
            "a\n",
            too_long_role.as_str(),
        ] {
            refused(cad2083_say(bad, None, "tm-1", "hi"));
            refused(cad2083_say("developer", Some(bad), "tm-1", "hi"));
        }
        let long_id = "m".repeat(64);
        for good in ["1", "a-", "0-0", "sys", "sysx-1", long_id.as_str()] {
            cad2083_argv(&cad2083_say("developer", None, good, "hi")).unwrap();
        }
        let too_long_id = "m".repeat(65);
        for bad in ["", "-a", "A", "a_b", "sys-1", "a\n", too_long_id.as_str()] {
            refused(cad2083_say("developer", None, bad, "hi"));
        }
        // The cap is UTF-8 bytes, not characters.
        cad2083_argv(&cad2083_say("developer", None, "tm-1", &"é".repeat(8_000))).unwrap();
        refused(cad2083_say(
            "developer",
            None,
            "tm-1",
            &format!("{}x", "é".repeat(8_000)),
        ));
        for blank in ["   ", " \n\t"] {
            refused(cad2083_say("developer", None, "tm-1", blank));
        }
        let seq = |flag: &str, value: &str| -> Vec<String> {
            let mut args: Vec<String> = match flag {
                "--after" => ["issue", "messages", "CAD-1"].map(Into::into).to_vec(),
                _ => ["issue", "messages-read", "CAD-1", "--role", "developer"]
                    .map(Into::into)
                    .to_vec(),
            };
            args.push(format!("{flag}={value}"));
            args
        };
        for flag in ["--after", "--through"] {
            cad2083_argv(&seq(flag, "9007199254740991")).unwrap();
            refused(seq(flag, "9007199254740992"));
            assert!(cad2083_argv(&seq(flag, "-1")).is_err());
        }
    }

    #[test]
    fn hosted_review_workflow_uses_shared_wire_fixture() {
        use clap::Parser;
        // Vendored from agenticos-v2/packages/contracts/src/hosted-cadence-review-workflow.fixture.json.
        let fixture: Value = serde_json::from_str(include_str!(
            "../../contracts/hosted-cadence-review-workflow.fixture.json"
        ))
        .unwrap();
        let target = fixture["calls"]["delivery_ship"]["target"]
            .as_str()
            .unwrap();
        let cases: Vec<(&str, Vec<&str>)> = vec![
            (
                "review_request",
                vec![
                    "issue",
                    "review",
                    "request",
                    "SALE-42",
                    "--target",
                    target,
                    "--slot",
                    "commercial",
                    "--agent",
                    "ap_commercial",
                    "--text",
                    "Check scope and terms.",
                ],
            ),
            ("review_claim", vec!["issue", "claim", "revjob_example"]),
            (
                "review_claim",
                vec![
                    "issue",
                    "claim",
                    "revjob_example",
                    "--harness",
                    "omp",
                    "--session-id",
                    "omp-sess-1",
                ],
            ),
            (
                "review_submit",
                vec![
                    "issue",
                    "review",
                    "submit",
                    "revjob_example",
                    "--decision",
                    "pass",
                    "--text",
                    "Scope and terms checked.",
                ],
            ),
            (
                "delivery_ship",
                vec![
                    "delivery",
                    "ship",
                    "SALE-42",
                    "--target",
                    target,
                    "--override",
                    "--reason",
                    "Owner accepts the remaining review risk.",
                ],
            ),
        ];
        for (verb, args) in cases {
            let mut argv = vec!["cadence"];
            argv.extend(args);
            let parsed = crate::cli::Cli::try_parse_from(argv).unwrap();
            assert!(
                parsed.agent.is_none(),
                "recipient --agent must not select the caller"
            );
            let (actual, body) = outcome(&parsed.command).unwrap();
            assert_eq!(actual, verb);
            assert_eq!(body, fixture["calls"][verb]);
        }
    }
    #[test]
    fn issue_review_diff_maps_to_the_scoped_read_verb() {
        let parse = |argv: &[&str]| {
            let mut full = vec!["cadence"];
            full.extend_from_slice(argv);
            crate::cli::Cli::try_parse_from(full).unwrap()
        };
        let parsed = parse(&[
            "issue",
            "review",
            "diff",
            "revjob_example",
            "--cursor",
            "2:40",
        ]);
        let (verb, args) = outcome(&parsed.command).unwrap();
        assert_eq!(verb, "review_diff");
        assert_eq!(
            args,
            json!({
                "version": "hosted-cadence-review-workflow.v1",
                "review_id": "revjob_example",
                "cursor": "2:40",
            })
        );
        // The first page carries no cursor at all.
        let first = parse(&["issue", "review", "diff", "revjob_example"]);
        let (_, body) = outcome(&first.command).unwrap();
        assert_eq!(
            body,
            json!({
                "version": "hosted-cadence-review-workflow.v1",
                "review_id": "revjob_example",
            })
        );
        // Oversized, malformed and zero-page cursors never cross the wire.
        let with_cursor = |cursor: &str| {
            let mut argv = vec!["issue", "review", "diff", "revjob_example", "--cursor"];
            argv.push(cursor);
            parse(&argv)
        };
        let long = "x".repeat(65);
        for cursor in [
            "abc",
            "0:0",
            "2:x",
            "02:0",
            "301:0",
            "2:1000000000",
            long.as_str(),
        ] {
            let refused = with_cursor(cursor);
            assert!(outcome(&refused.command).is_err(), "{cursor} was accepted");
        }
        // The largest cursor the reader can return is still accepted.
        let (_, body) = outcome(&with_cursor("300:999999999").command).unwrap();
        assert_eq!(body["cursor"], "300:999999999");
    }
    #[test]
    fn hosted_review_workflow_refuses_invalid_shapes() {
        let args = |parts: &[&str]| {
            parts
                .iter()
                .map(|part| (*part).to_string())
                .collect::<Vec<_>>()
        };
        for parts in [
            vec![
                "issue",
                "review",
                "request",
                "SALE-42",
                "--slot",
                "commercial",
            ],
            vec!["issue", "review", "request", "SALE-42", "--text", "brief"],
            vec!["issue", "claim", "revjob_"],
            vec!["issue", "claim", "revjob_example", "--by", "someone"],
            vec![
                "issue",
                "review",
                "submit",
                "revjob_example",
                "--decision",
                "approve",
                "--text",
                "report",
            ],
            vec!["delivery", "ship", "SALE-42", "--target", "x", "--override"],
        ] {
            assert!(cad2083_argv(&args(&parts)).is_err());
        }
    }

    #[test]
    fn issue_review_sends_the_digest_it_was_given_and_refuses_a_bad_one() {
        let digest = "7743ce348d9284d677a185f33295b92266cc435a5b5f775029b300066d26693a";
        let (verb, args) = outcome(&Commands::Issue {
            action: IssueAction::Review {
                action: None,
                id: Some("CAD-1".into()),
                artifact: Some("hosted:drafts.md".into()),
                digest: Some(digest.into()),
                decision: Some("pass".into()),
                text: Some("Uses only the supplied facts.".into()),
                file: None,
            },
        })
        .unwrap();
        assert_eq!(verb, "issue_review");
        assert_eq!(
            args,
            json!({
                "id": "CAD-1",
                "artifact": "hosted:drafts.md",
                "digest": digest,
                "decision": "pass",
                "text": "Uses only the supplied facts.",
            })
        );

        let bad = |action: IssueAction| outcome(&Commands::Issue { action }).unwrap_err();
        let review = |artifact: &str, digest: &str, decision: &str, text: Option<&str>| {
            IssueAction::Review {
                action: None,
                id: Some("CAD-1".into()),
                artifact: Some(artifact.into()),
                digest: Some(digest.into()),
                decision: Some(decision.into()),
                text: text.map(str::to_string),
                file: None,
            }
        };
        // A native basename, an uppercase or short digest, an unknown decision
        // and a missing body are refused before any request is built.
        assert!(bad(review("drafts.md", digest, "pass", Some("Supported.")))
            .contains("invalid artifact identifier"));
        assert!(bad(review(
            "hosted:drafts.md",
            &digest.to_uppercase(),
            "pass",
            Some("Supported.")
        ))
        .contains("lowercase hex sha256"));
        assert!(bad(review(
            "hosted:drafts.md",
            "abc",
            "pass",
            Some("Supported.")
        ))
        .contains("lowercase hex sha256"));
        assert!(bad(review(
            "hosted:drafts.md",
            digest,
            "approve",
            Some("Supported.")
        ))
        .contains("pass, revise or blocked"));
        assert!(
            bad(review("hosted:drafts.md", digest, "pass", None)).contains("one of -m or --file")
        );
    }

    #[test]
    fn issue_request_review_dispatches_exact_binding_and_refuses_invalid_values() {
        let head = "0123456789abcdef0123456789abcdef01234567";
        let request = |project: &str, repo: &str, pr: u64, head: &str| Commands::Issue {
            action: IssueAction::RequestReview {
                id: "CAD-1".into(),
                project: project.into(),
                pr,
                head: head.into(),
                repo: Some(repo.into()),
            },
        };
        let (verb, args) = outcome(&request("cadence", "favcrm/cadence", 42, head)).unwrap();
        assert_eq!(verb, "review_assignments_write");
        assert_eq!(
            args,
            json!({
                "project": "cadence",
                "issue": "CAD-1",
                "repo": "favcrm/cadence",
                "pr": 42,
                "head": head,
                "action": "dispatch",
            })
        );
        let bad = |project, repo, pr, head| outcome(&request(project, repo, pr, head)).unwrap_err();
        let upper = head.to_uppercase();
        assert!(bad("cadence", "favcrm/cadence", 42, "abc").contains("--head"));
        assert!(bad("cadence", "favcrm/cadence", 42, &upper).contains("--head"));
        assert!(bad("cadence", "favcrm/cadence", 0, head).contains("--pr"));
        for project in ["", "-cadence", "cadence-", "Cadence"] {
            assert!(bad(project, "favcrm/cadence", 42, head).contains("--project"));
        }
        for repo in ["", "cadence", "owner/name/extra"] {
            assert!(bad("cadence", repo, 42, head).contains("--repo"));
        }
    }

    #[test]
    fn message_read_keeps_its_window_contract() {
        let (verb, args) = outcome(&Commands::Message {
            action: MessageAction::Read {
                message: "m1".into(),
                offset: 0,
                limit: None,
            },
        })
        .unwrap();
        assert_eq!(verb, "message_read");
        assert_eq!(args, json!({"message": "m1"}));
        let (_, args) = outcome(&Commands::Message {
            action: MessageAction::Read {
                message: "m1".into(),
                offset: 40,
                limit: Some(2000),
            },
        })
        .unwrap();
        assert_eq!(args, json!({"message": "m1", "offset": 40, "limit": 2000}));
    }

    #[test]
    fn inbox_is_peek_only_and_needs_an_alias() {
        let err = outcome(&inbox_cmd(Some("m"), false, None, 0, false, None, None)).unwrap_err();
        assert!(err.contains("--peek"), "{err}");
        let err = outcome(&inbox_cmd(None, true, None, 0, false, None, None)).unwrap_err();
        assert!(err.contains("alias"), "{err}");
        for command in [
            inbox_cmd(Some("m"), true, None, 0, true, None, None),
            inbox_cmd(
                Some("m"),
                true,
                None,
                0,
                false,
                None,
                Some(vec!["cat".into()]),
            ),
            inbox_cmd(Some("m"), true, None, 5, false, None, None),
        ] {
            assert!(outcome(&command).is_err());
        }
        let (verb, args) = outcome(&inbox_cmd(
            Some("m"),
            true,
            Some(7),
            0,
            false,
            Some("ops"),
            None,
        ))
        .unwrap();
        assert_eq!(verb, "message_inbox");
        assert_eq!(args, json!({"alias": "m", "after": 7, "reader": "ops"}));
    }

    #[test]
    fn inbox_runner_knobs_refuse_even_under_peek() {
        for (flag, retry, timeout, failures) in [
            ("--exec-retry-ms", 2000, 120_000, 5),
            ("--exec-timeout-ms", 1000, 60_000, 5),
            ("--exec-max-failures", 1000, 120_000, 3),
        ] {
            let mut command = inbox_cmd(Some("m"), true, None, 0, false, None, None);
            let Commands::Inbox {
                exec_retry_ms,
                exec_timeout_ms,
                exec_max_failures,
                ..
            } = &mut command
            else {
                unreachable!()
            };
            *exec_retry_ms = retry;
            *exec_timeout_ms = timeout;
            *exec_max_failures = failures;
            let err = outcome(&command).unwrap_err();
            assert!(err.contains(flag), "{flag}: {err}");
        }
        let (verb, _) = outcome(&inbox_cmd(Some("m"), true, None, 0, false, None, None)).unwrap();
        assert_eq!(verb, "message_inbox");
    }

    #[allow(clippy::too_many_arguments)]
    fn inbox_ack_cmd(
        alias: &str,
        seqs: Vec<i64>,
        through: Option<i64>,
        reader: Option<&str>,
        reset: bool,
    ) -> Commands {
        Commands::Inbox {
            alias: None,
            action: Some(InboxAction::Ack {
                alias: alias.into(),
                seqs,
                through,
                reader: reader.map(str::to_string),
                reset,
            }),
            peek: false,
            after: None,
            wait: 0,
            follow: false,
            reader: None,
            exec: None,
            exec_retry_ms: 1000,
            exec_timeout_ms: 120_000,
            exec_max_failures: 5,
        }
    }

    #[test]
    fn inbox_ack_maps_to_message_ack_with_seqs_through_and_reader() {
        let (verb, args) =
            outcome(&inbox_ack_cmd("bookkeeper", vec![3, 5], None, None, false)).unwrap();
        assert_eq!(verb, "message_ack");
        assert_eq!(args, json!({"alias": "bookkeeper", "seqs": [3, 5]}));

        let (verb, args) = outcome(&inbox_ack_cmd(
            "bookkeeper",
            vec![],
            Some(10),
            Some("ops"),
            false,
        ))
        .unwrap();
        assert_eq!(verb, "message_ack");
        assert_eq!(
            args,
            json!({"alias": "bookkeeper", "through": 10, "reader": "ops"})
        );
    }

    #[test]
    fn inbox_ack_refuses_reset_invalid_bounds_and_outer_flags() {
        let err = outcome(&inbox_ack_cmd("m", vec![], None, None, true)).unwrap_err();
        assert!(err.contains("--reset"), "{err}");

        for cmd in [
            inbox_ack_cmd("  ", vec![1], None, None, false),
            inbox_ack_cmd("m", vec![], None, None, false),
            inbox_ack_cmd("m", vec![0], None, None, false),
            inbox_ack_cmd("m", vec![-2], None, None, false),
            inbox_ack_cmd("m", (1..=101).collect(), None, None, false),
            inbox_ack_cmd("m", vec![], Some(0), None, false),
            inbox_ack_cmd("m", vec![1], None, Some("  "), false),
            inbox_ack_cmd("m", vec![1], None, Some(&"r".repeat(65)), false),
        ] {
            assert!(outcome(&cmd).is_err());
        }

        for mutate in [
            |c: &mut Commands| {
                let Commands::Inbox { follow, .. } = c else {
                    unreachable!()
                };
                *follow = true;
            },
            |c: &mut Commands| {
                let Commands::Inbox { peek, .. } = c else {
                    unreachable!()
                };
                *peek = true;
            },
            |c: &mut Commands| {
                let Commands::Inbox { exec, .. } = c else {
                    unreachable!()
                };
                *exec = Some(vec!["cat".into()]);
            },
            |c: &mut Commands| {
                let Commands::Inbox { alias, .. } = c else {
                    unreachable!()
                };
                *alias = Some("outer".into());
            },
        ] {
            let mut cmd = inbox_ack_cmd("m", vec![1], None, None, false);
            mutate(&mut cmd);
            assert!(outcome(&cmd).is_err());
        }
    }

    #[test]
    fn remote_send_accepts_specialist_alias() {
        let cmd = Commands::Send {
            alias: Some("bookkeeper".into()),
            to: None,
            text: Some("Check bill #104".into()),
            file: None,
            message: Some("bk-msg-1".into()),
            reply_to: None,
            task: None,
            ready: false,
            force: false,
            nudge: false,
            steer: SteerArgs::default(),
            wait: None,
        };
        let (verb, args) = outcome(&cmd).unwrap();
        assert_eq!(verb, "message_send");
        assert_eq!(
            args,
            json!({"alias": "bookkeeper", "text": "Check bill #104", "message": "bk-msg-1"})
        );
    }

    #[test]
    fn remote_project_new_and_ls_map_but_add_and_set_remote_stay_unmapped() {
        use cadence_agent::issue::cli::ProjectAction;
        let (verb, args) = outcome(&Commands::Project {
            action: ProjectCmd::New {
                key: "ops".into(),
                name: Some("Operations".into()),
                repo: None,
                prefix: Some("OPS".into()),
                goal: None,
                agents: vec![],
                issue: None,
                visibility: None,
                grants: vec![],
                preset: None,
                client: None,
                target_date: None,
                financials: None,
            },
        })
        .unwrap();
        assert_eq!(verb, "project_new");
        assert_eq!(
            args,
            json!({"key": "ops", "name": "Operations", "prefix": "OPS"})
        );

        // The name is the hosted registry's own field: a create without it
        // refuses, and the local repo/PROJECT.md flags never cross.
        let err = outcome(&Commands::Project {
            action: ProjectCmd::New {
                key: "ops".into(),
                name: None,
                repo: None,
                prefix: None,
                goal: None,
                agents: vec![],
                issue: None,
                visibility: None,
                grants: vec![],
                preset: None,
                client: None,
                target_date: None,
                financials: None,
            },
        })
        .unwrap_err();
        assert!(err.contains("--name"), "{err}");
        let err = outcome(&Commands::Project {
            action: ProjectCmd::New {
                key: "ops".into(),
                name: Some("Operations".into()),
                repo: Some(std::path::PathBuf::from("/tmp/ops")),
                prefix: None,
                goal: None,
                agents: vec![],
                issue: None,
                visibility: None,
                grants: vec![],
                preset: None,
                client: None,
                target_date: None,
                financials: None,
            },
        })
        .unwrap_err();
        assert!(err.contains("--repo"), "{err}");

        // CAD-1950: the hosted create contract carries no access policy, so
        // the policy flags refuse rather than being dropped; the policy is
        // set afterwards with `issue project policy`. The last case is the
        // one a value comparison missed: `workspace-visible` is the local
        // default, but naming it here is still a request this verb cannot
        // honour, so it refuses by presence.
        for (visibility, grants) in [
            (
                Some(cadence_agent::issue::cli::PolicyVisibility::Private),
                Vec::new(),
            ),
            (
                Some(cadence_agent::issue::cli::PolicyVisibility::WorkspaceVisible),
                vec!["users/alex".to_string()],
            ),
            (
                Some(cadence_agent::issue::cli::PolicyVisibility::WorkspaceVisible),
                Vec::new(),
            ),
        ] {
            let err = outcome(&Commands::Project {
                action: ProjectCmd::New {
                    key: "ops".into(),
                    name: Some("Operations".into()),
                    repo: None,
                    prefix: None,
                    goal: None,
                    agents: vec![],
                    issue: None,
                    visibility,
                    grants,
                    preset: None,
                    client: None,
                    target_date: None,
                    financials: None,
                },
            })
            .unwrap_err();
            assert!(err.contains("issue project policy"), "{err}");
        }

        let (verb, args) = outcome(&Commands::Project {
            action: ProjectCmd::Ls {
                sort: None,
                limit: None,
                fields: vec![],
                archived: false,
                json: false,
            },
        })
        .unwrap();
        assert_eq!(verb, "project_ls");
        assert_eq!(args, json!({}));

        let err = outcome(&Commands::Project {
            action: ProjectCmd::Ls {
                sort: None,
                limit: Some(5),
                fields: vec![],
                archived: false,
                json: false,
            },
        })
        .unwrap_err();
        assert!(err.contains("--limit"), "{err}");

        let (verb, args) = outcome(&Commands::Issue {
            action: IssueAction::Project {
                action: ProjectAction::Ls {
                    sort: None,
                    limit: None,
                    fields: vec![],
                    archived: false,
                    json: false,
                },
            },
        })
        .unwrap();
        assert_eq!(verb, "project_ls");
        assert_eq!(args, json!({}));

        let timeline = |kinds: Vec<String>, limit| {
            outcome(&Commands::Issue {
                action: IssueAction::Project {
                    action: ProjectAction::Timeline {
                        key: "atlas".into(),
                        since: Some("2026-11-01".into()),
                        kinds,
                        open: true,
                        limit,
                        before: Some("cursor".into()),
                        json: false,
                    },
                },
            })
        };
        let (verb, args) = timeline(vec!["status".into(), "review".into()], Some(20)).unwrap();
        assert_eq!(verb, "project_timeline");
        assert_eq!(
            args,
            json!({"project": "atlas", "limit": 20, "before": "cursor",
                   "kinds": ["status", "review"], "since": "2026-11-01T00:00:00Z",
                   "open_only": true})
        );
        assert!(timeline(vec!["decision".into()], None)
            .unwrap_err()
            .contains("--kind"));
        assert!(timeline(vec![], Some(101)).unwrap_err().contains("--limit"));
        let (_, args) = timeline(vec!["status".into(), "status".into()], None).unwrap();
        assert_eq!(args["kinds"], json!(["status"]));
        // A millisecond epoch is past year 9999: refused here, so the board's 400
        // for it can never be read as "this board is too old".
        let far = outcome(&Commands::Issue {
            action: IssueAction::Project {
                action: ProjectAction::Timeline {
                    key: "atlas".into(),
                    since: Some("1762819200000".into()),
                    kinds: vec![],
                    open: false,
                    limit: None,
                    before: None,
                    json: false,
                },
            },
        });
        assert!(far.unwrap_err().contains("--since"));

        let err = outcome(&Commands::Issue {
            action: IssueAction::Project {
                action: ProjectAction::Ls {
                    sort: Some("key".into()),
                    limit: None,
                    fields: vec![],
                    archived: false,
                    json: false,
                },
            },
        })
        .unwrap_err();
        assert!(err.contains("--sort"), "{err}");

        let add = outcome(&Commands::Issue {
            action: IssueAction::Project {
                action: ProjectAction::Add {
                    key: "cadence".into(),
                    prefix: "CAD".into(),
                    repos: vec![],
                    components: vec![],
                    tags: vec![],
                    owner: None,
                },
            },
        })
        .unwrap_err();
        assert!(add.contains("not available on a remote org"), "{add}");
        let set_remote = outcome(&Commands::Issue {
            action: IssueAction::Project {
                action: ProjectAction::SetRemote {
                    key: "cadence".into(),
                    from: "github.com/old/name".into(),
                    to: "github.com/new/name".into(),
                },
            },
        })
        .unwrap_err();
        assert!(
            set_remote.contains("not available on a remote org"),
            "{set_remote}"
        );

        let policy_with_key = |key: &str, visibility, grants: Vec<String>, clear_grants| {
            outcome(&Commands::Issue {
                action: IssueAction::Project {
                    action: ProjectAction::Policy {
                        key: key.into(),
                        visibility,
                        grants,
                        clear_grants,
                        json: false,
                    },
                },
            })
        };
        let policy = |visibility, grants: Vec<String>, clear_grants| {
            policy_with_key("atlas", visibility, grants, clear_grants)
        };
        assert_eq!(
            policy(None, Vec::new(), false).unwrap(),
            ("project_policy_read", json!({"project": "atlas"}))
        );
        for err in [
            policy_with_key("../escape", None, Vec::new(), false).unwrap_err(),
            policy_with_key("ATLAS", None, Vec::new(), false).unwrap_err(),
            policy_with_key("", None, Vec::new(), false).unwrap_err(),
        ] {
            assert!(err.contains("nothing was sent"), "{err}");
        }
        let err = policy(None, vec!["users/alex".into()], false).unwrap_err();
        assert!(
            err.contains("--visibility") && err.contains("nothing was sent"),
            "{err}"
        );
        let err = policy(None, Vec::new(), true).unwrap_err();
        assert!(
            err.contains("--visibility") && err.contains("nothing was sent"),
            "{err}"
        );
        let err = policy(None, vec!["users/alex".into()], true).unwrap_err();
        assert!(
            err.contains("--visibility") && err.contains("nothing was sent"),
            "{err}"
        );
        let err = policy(
            Some(cadence_agent::issue::cli::PolicyVisibility::Private),
            Vec::new(),
            false,
        )
        .unwrap_err();
        assert!(
            err.contains("--clear-grants") && err.contains("nothing was sent"),
            "{err}"
        );
        for blank in ["", "   "] {
            let err = policy(
                Some(cadence_agent::issue::cli::PolicyVisibility::Private),
                vec![blank.into()],
                false,
            )
            .unwrap_err();
            assert!(
                err.contains("non-empty") && err.contains("nothing was sent"),
                "{err}"
            );
        }
        let err = policy(
            Some(cadence_agent::issue::cli::PolicyVisibility::Private),
            vec!["operator".into()],
            true,
        )
        .unwrap_err();
        assert!(
            err.contains("cannot be combined") && err.contains("nothing was sent"),
            "{err}"
        );
        let err = policy(
            Some(cadence_agent::issue::cli::PolicyVisibility::WorkspaceVisible),
            Vec::new(),
            true,
        )
        .unwrap_err();
        assert!(
            err.contains("--clear-grants") && err.contains("nothing was sent"),
            "{err}"
        );
        let err = policy(
            Some(cadence_agent::issue::cli::PolicyVisibility::WorkspaceVisible),
            vec!["users/alex".into()],
            true,
        )
        .unwrap_err();
        assert!(
            err.contains("cannot be combined") && err.contains("nothing was sent"),
            "{err}"
        );
        assert_eq!(
            policy(
                Some(cadence_agent::issue::cli::PolicyVisibility::Private),
                Vec::new(),
                true,
            )
            .unwrap(),
            (
                "project_policy",
                json!({"project": "atlas", "visibility": "private", "grants": []}),
            )
        );
        assert_eq!(
            policy(
                Some(cadence_agent::issue::cli::PolicyVisibility::Private),
                vec!["agents/ap_11111111-1111-4111-8111-111111111111".into()],
                false,
            )
            .unwrap(),
            (
                "project_policy",
                json!({
                    "project": "atlas",
                    "visibility": "private",
                    "grants": ["agents/ap_11111111-1111-4111-8111-111111111111"],
                }),
            )
        );
        assert_eq!(
            policy(
                Some(cadence_agent::issue::cli::PolicyVisibility::WorkspaceVisible),
                Vec::new(),
                false,
            )
            .unwrap(),
            (
                "project_policy",
                json!({"project": "atlas", "visibility": "workspace-visible", "grants": []}),
            )
        );
        // End-to-end Clap argv parsing for CAD-2650 policy read, --json parity, and guarded writes.
        let argv = |parts: &[&str]| {
            cad2083_argv(&parts.iter().map(ToString::to_string).collect::<Vec<_>>())
        };
        assert_eq!(
            argv(&["issue", "project", "policy", "atlas"]).unwrap(),
            ("project_policy_read", json!({"project": "atlas"}))
        );
        assert_eq!(
            argv(&["issue", "project", "policy", "atlas", "--json"]).unwrap(),
            ("project_policy_read", json!({"project": "atlas"}))
        );
        assert_eq!(
            argv(&[
                "issue",
                "project",
                "policy",
                "atlas",
                "--visibility",
                "private",
                "--clear-grants",
            ])
            .unwrap(),
            (
                "project_policy",
                json!({"project": "atlas", "visibility": "private", "grants": []}),
            )
        );
        assert!(argv(&[
            "issue",
            "project",
            "policy",
            "atlas",
            "--visibility",
            "workspace-visible",
            "--clear-grants",
        ])
        .is_err());
    }

    /// CAD-1568: `cadence send`/`message send` become `message_send` with
    /// exactly `alias`+`text`+`message`. `--message` is required: it is the
    /// stable key a lost reply reconciles by and a safe resubmission dedupes
    /// under. Every local-only surface is refused before a request exists.
    fn send_cmd(f: impl FnOnce(&mut Commands)) -> Commands {
        let mut command = Commands::Send {
            alias: Some("master".into()),
            to: None,
            text: Some("please coordinate".into()),
            file: None,
            message: Some("cad1568-proof-1".into()),
            reply_to: None,
            task: None,
            ready: false,
            force: false,
            nudge: false,
            steer: SteerArgs::default(),
            wait: None,
        };
        f(&mut command);
        command
    }

    #[test]
    fn remote_send_refuses_wait() {
        let with_wait = send_cmd(|c| {
            let Commands::Send { wait, .. } = c else {
                unreachable!()
            };
            *wait = Some(30);
        });
        let err = outcome(&with_wait).unwrap_err();
        assert!(err.to_string().contains("--wait"), "{err}");
    }

    #[test]
    fn remote_send_requires_an_explicit_stable_message_id() {
        let missing_id = send_cmd(|c| {
            let Commands::Send { message, .. } = c else {
                unreachable!()
            };
            *message = None;
        });
        assert!(outcome(&missing_id).is_err());
        let reserved_id = send_cmd(|c| {
            let Commands::Send { message, .. } = c else {
                unreachable!()
            };
            *message = Some("sys-wake-9".into());
        });
        assert!(outcome(&reserved_id).is_err());
    }

    #[test]
    fn remote_send_refuses_local_only_flags_before_any_request() {
        let cases: [fn(&mut Commands); 6] = [
            |c| {
                let Commands::Send { ready, .. } = c else {
                    unreachable!()
                };
                *ready = true;
            },
            |c| {
                let Commands::Send { nudge, .. } = c else {
                    unreachable!()
                };
                *nudge = true;
            },
            |c| {
                let Commands::Send { steer, .. } = c else {
                    unreachable!()
                };
                steer.priority = Some("urgent".into());
            },
            |c| {
                let Commands::Send { steer, .. } = c else {
                    unreachable!()
                };
                steer.supersedes = vec!["m1".into()];
            },
            |c| {
                let Commands::Send { reply_to, .. } = c else {
                    unreachable!()
                };
                *reply_to = Some("pm".into());
            },
            |c| {
                let Commands::Send { task, .. } = c else {
                    unreachable!()
                };
                *task = Some("j1-t1".into());
            },
        ];
        for mutate in cases {
            assert!(outcome(&send_cmd(mutate)).is_err());
        }
    }

    #[test]
    fn remote_send_refuses_missing_or_empty_body() {
        let root = tempfile::tempdir().unwrap();
        let missing_file = send_cmd(|c| {
            let Commands::Send { text, file, .. } = c else {
                unreachable!()
            };
            *text = None;
            *file = Some(root.path().join("absent.md"));
        });
        assert!(outcome(&missing_file).is_err());
        let empty_text = send_cmd(|c| {
            let Commands::Send { text, .. } = c else {
                unreachable!()
            };
            *text = Some("   ".into());
        });
        assert!(outcome(&empty_text).is_err());
    }

    #[test]
    fn remote_link_maps_to_the_board_verb_and_refuses_locally() {
        use cadence_agent::issue::cli::IssueAction;
        let link = |kind: &str, target: &str| Commands::Issue {
            action: IssueAction::Link {
                id: "CAD-16".into(),
                kind: kind.into(),
                target: target.into(),
            },
        };

        let (verb, args) = verb_for(&link("blocked_by", "CAD-9"), None).unwrap();
        assert_eq!(verb, "issue_link");
        assert_eq!(args.get("id").and_then(Value::as_str), Some("CAD-16"));
        assert_eq!(args.get("kind").and_then(Value::as_str), Some("blocked_by"));
        assert_eq!(args.get("target").and_then(Value::as_str), Some("CAD-9"));

        // Both refusals are knowable here, so neither reaches the wire.
        let unknown = verb_for(&link("cousin", "CAD-9"), None)
            .unwrap_err()
            .to_string();
        assert!(
            unknown.contains("blocked_by, relates, parent or duplicate_of"),
            "{unknown}"
        );
        assert!(unknown.contains("nothing was sent"), "{unknown}");

        // A value the board would refuse is refused here, never trimmed into a
        // different write: a trailing newline is not "repaired" to a valid kind.
        let padded_kind = verb_for(&link("relates\n", "CAD-9"), None)
            .unwrap_err()
            .to_string();
        assert!(padded_kind.contains("unknown link kind"), "{padded_kind}");

        let self_link = verb_for(&link("relates", "CAD-16"), None)
            .unwrap_err()
            .to_string();
        assert!(self_link.contains("cannot link itself"), "{self_link}");

        // The shared grammar bounds both ids, so a malformed one costs no request.
        for malformed in ["CAD-", "cad-16", "CAD-1234567890", "CAD-9\nX"] {
            let err = verb_for(&link("relates", malformed), None)
                .unwrap_err()
                .to_string();
            assert!(err.contains("invalid target id"), "{malformed}: {err}");
            assert!(err.contains("nothing was sent"), "{malformed}: {err}");
        }

        let unlink = Commands::Issue {
            action: IssueAction::Unlink {
                id: "CAD-16".into(),
                kind: "parent".into(),
                target: "CAD-9".into(),
            },
        };
        assert_eq!(verb_for(&unlink, None).unwrap().0, "issue_unlink");
    }

    #[test]
    fn verbs_outside_the_read_allowlist_refuse() {
        let err = outcome(&Commands::Agent {
            action: AgentAction::Stop { alias: "w1".into() },
        })
        .unwrap_err();
        assert!(err.contains("not available on a remote org"), "{err}");
    }

    #[test]
    fn a_scope_gap_refusal_names_the_login_flag_and_the_credential() {
        let caps = vec!["cli.read".to_string(), "cli.write".to_string()];
        let uncertain = Error::rejected(
            "the remote did not confirm why it refused the credential (uncertain, HTTP 401); \
             nothing was retried",
        );
        let hinted = scope_hint(
            uncertain,
            &caps,
            "audit.approve",
            "cadence login --audit-approve",
        )
        .to_string();
        assert!(
            hinted.contains("does not carry `audit.approve`"),
            "{hinted}"
        );
        assert!(hinted.contains("cadence login --audit-approve"), "{hinted}");
        assert!(hinted.contains("cli.read, cli.write"), "{hinted}");
        // A known cause replaces the uncertain-401 text; it never leads with it.
        assert!(!hinted.contains("uncertain"), "{hinted}");

        // A credential that carries the scope keeps the original message.
        let owned = vec!["audit.approve".to_string()];
        let plain =
            scope_hint(Error::rejected("boom"), &owned, "audit.approve", "unused").to_string();
        assert!(plain.contains("boom"), "{plain}");
        assert!(!plain.contains("does not carry"), "{plain}");

        // A different refusal is never rewritten.
        let ended = Error::rejected("the remote session ended (authentication, HTTP 401)");
        let kept = scope_hint(ended, &caps, "audit.approve", "unused").to_string();
        assert!(kept.contains("session ended"), "{kept}");
        assert!(!kept.contains("does not carry"), "{kept}");
    }

    #[test]
    fn unavailable_commands_keep_the_hosted_context_and_hide_arguments() {
        for (argv, expected) in [
            (
                vec![
                    "cadence",
                    "issue",
                    "edit",
                    "CAD-1",
                    "--unlink",
                    "blocked_by:private-value",
                ],
                "`cadence issue edit`",
            ),
            (
                vec!["cadence", "wiki", "mkdir", "private-value"],
                "`cadence wiki mkdir`",
            ),
        ] {
            let matches = super::super::help::root_command(false)
                .try_get_matches_from(argv)
                .unwrap();
            let cli = <Cli as clap::FromArgMatches>::from_arg_matches(&matches).unwrap();
            let path = super::super::action_dispatch::command_path(&matches);
            let err = verb_for(&cli.command, path.as_deref()).unwrap_err();
            let message = err.to_string();
            assert_eq!(err.kind(), "rejected");
            assert!(message.contains(expected), "{message}");
            assert!(!message.contains("private-value"), "{message}");
            assert!(!message.contains("--org local"), "{message}");
            assert!(!message.contains("org switch"), "{message}");
            assert!(message.contains("nothing was sent"), "{message}");
            if expected == "`cadence wiki mkdir`" {
                assert!(message.contains("cadence commands --all"), "{message}");
            }
        }
    }

    // CAD-2127: `platform status` is a read that resolves the same request
    // handle a `platform call` used — by `--request`, by `--job`, or by
    // deriving the identical `pcli_<sha256>` key from `--tool` plus its
    // input/query.
    fn status_with(
        request: Option<&str>,
        job: Option<&str>,
        tool: Option<&str>,
        input: Option<&str>,
        query: Option<&str>,
    ) -> Commands {
        platform(PlatformAction::Status {
            request: request.map(str::to_string),
            job: job.map(str::to_string),
            tool: tool.map(str::to_string),
            input: input.map(str::to_string),
            query: query.map(str::to_string),
            connection: None,
        })
    }

    /// The mapped refusal for a command that must never build a request.
    fn refusal(command: &Commands) -> Error {
        match verb_for(command, None) {
            Ok((verb, _)) => panic!("`{verb}` must refuse before any request is built"),
            Err(error) => error,
        }
    }

    #[test]
    fn hosted_connections_map_to_owner_platform_calls() {
        let cases = [
            (
                ConnectionAction::Providers,
                json!({"operation": "connection_providers"}),
            ),
            (
                ConnectionAction::Ls,
                json!({"operation": "connection_list"}),
            ),
            (
                ConnectionAction::Revoke {
                    connection_id: "con_synthetic".into(),
                },
                json!({
                    "operation": "connection_revoke",
                    "connectionId": "con_synthetic"
                }),
            ),
            (
                ConnectionAction::Sites {
                    connection_id: "con_synthetic".into(),
                },
                json!({
                    "operation": "connection_sites",
                    "connectionId": "con_synthetic"
                }),
            ),
            (
                ConnectionAction::SelectSite {
                    connection_id: "con_synthetic".into(),
                    site_url: "sc-domain:example.test".into(),
                },
                json!({
                    "operation": "connection_select_site",
                    "connectionId": "con_synthetic",
                    "body": {"siteUrl": "sc-domain:example.test"}
                }),
            ),
            (
                ConnectionAction::Assets {
                    connection_id: "con_synthetic".into(),
                },
                json!({
                    "operation": "connection_assets",
                    "connectionId": "con_synthetic"
                }),
            ),
            (
                ConnectionAction::SelectAsset {
                    connection_id: "con_synthetic".into(),
                    value: "act_1234567890".into(),
                },
                json!({
                    "operation": "connection_select_asset",
                    "connectionId": "con_synthetic",
                    "body": {"value": "act_1234567890"}
                }),
            ),
        ];
        for (action, expected) in cases {
            let (verb, args) = outcome(&Commands::Connection { action }).unwrap();
            assert_eq!(verb, "platform_call");
            assert_eq!(args, expected);
        }
    }

    #[test]
    fn hosted_whatsapp_connections_map_strictly_and_require_human_owner() {
        use super::super::connection::{WhatsappAction, WhatsappProviderArg};
        for (action, expected, owner_verb) in [
            (
                WhatsappAction::Status {
                    provider: WhatsappProviderArg::Linked,
                },
                json!({"operation": "whatsapp_status", "body": {"provider": "linked"}}),
                "connection whatsapp status",
            ),
            (
                WhatsappAction::Status {
                    provider: WhatsappProviderArg::Official,
                },
                json!({"operation": "whatsapp_status", "body": {"provider": "official"}}),
                "connection whatsapp status",
            ),
            (
                WhatsappAction::Connect {
                    provider: WhatsappProviderArg::Linked,
                },
                json!({"operation": "whatsapp_connect", "body": {"provider": "linked"}}),
                "connection whatsapp connect",
            ),
            (
                WhatsappAction::Start {
                    provider: WhatsappProviderArg::Official,
                },
                json!({"operation": "whatsapp_start", "body": {"provider": "official"}}),
                "connection whatsapp start",
            ),
            (
                WhatsappAction::Stop {
                    provider: WhatsappProviderArg::Linked,
                },
                json!({"operation": "whatsapp_stop", "body": {"provider": "linked"}}),
                "connection whatsapp stop",
            ),
            (
                WhatsappAction::Disconnect {
                    provider: WhatsappProviderArg::Official,
                    confirm: true,
                },
                json!({"operation": "whatsapp_disconnect", "body": {"provider": "official", "confirm": true}}),
                "connection whatsapp disconnect",
            ),
            (
                WhatsappAction::Rescope { request: None },
                json!({"operation": "whatsapp_rescope", "body": {"provider": "official"}}),
                "connection whatsapp rescope",
            ),
            (
                WhatsappAction::Rescope {
                    request: Some("req_rescope_1".into()),
                },
                json!({"operation": "whatsapp_rescope", "body": {"provider": "official"}, "key": "req_rescope_1"}),
                "connection whatsapp rescope",
            ),
        ] {
            let cmd = Commands::Connection {
                action: ConnectionAction::Whatsapp { action },
            };
            assert_eq!(connection_owner_verb(&cmd), Some(owner_verb));
            let (verb, args) = outcome(&cmd).unwrap();
            assert_eq!(verb, "platform_call");
            assert_eq!(args, expected);
        }

        let err = outcome(&Commands::Connection {
            action: ConnectionAction::Whatsapp {
                action: WhatsappAction::Disconnect {
                    provider: WhatsappProviderArg::Linked,
                    confirm: false,
                },
            },
        })
        .unwrap_err();
        assert!(
            err.contains("--confirm"),
            "disconnect without --confirm must refuse: {err}"
        );

        for payload in [
            json!({"ok": true, "data": {"qr": "secret"}}),
            json!({"ok": true, "data": {"qrCode": "secret"}}),
            json!({"ok": true, "data": {"QRCode": "secret"}}),
            json!({"nested": [{"QR_SVG": "<svg/>"}]}),
            json!({"nested": [{"pairingQr": "raw"}]}),
            json!({"nested": [{"pairingQR": "raw"}]}),
            json!({"meta": {"qr-data": "raw"}}),
        ] {
            assert!(
                cadence_agent::remote_cli::contains_qr_key(&payload),
                "expected QR key detection for {payload}"
            );
        }
        for safe in [
            json!({"ok": true, "data": {"provider": "linked", "state": "pairing", "pairing_url": "https://example.test/account#linked"}}),
            json!({"ok": true, "data": {"query": "ok", "square": 1, "require": true, "displayPhoneNumber": "+85290001111"}}),
        ] {
            assert!(
                !cadence_agent::remote_cli::contains_qr_key(&safe),
                "unexpected false positive QR key detection for {safe}"
            );
        }

        let linked_status = cadence_agent::remote_cli::project_whatsapp_connection_answer(
            "whatsapp_status",
            &json!({"ok": true, "data": {
                "provider": "linked",
                "connected": true,
                "state": "connected",
                "extraInternalToken": "strip-me"
            }}),
        )
        .unwrap();
        assert_eq!(
            linked_status,
            json!({"ok": true, "data": {"provider": "linked", "connected": true, "state": "connected"}})
        );

        let official_status = cadence_agent::remote_cli::project_whatsapp_connection_answer(
            "whatsapp_status",
            &json!({"ok": true, "data": {
                "provider": "official",
                "connected": true,
                "enabled": true,
                "binding": {"status": "active", "workspaceName": "Acme", "favcrmToken": "secret"},
                "displayPhoneNumber": "+852 9000 1111",
                "verifiedName": "Acme Support",
                "webhook": {"subscribed": true, "status": "verified", "rawSecret": "strip"},
                "wabaId": "strip-me",
                "phoneNumberId": "strip-me"
            }}),
        )
        .unwrap();
        assert_eq!(
            official_status,
            json!({"ok": true, "data": {
                "provider": "official",
                "connected": true,
                "enabled": true,
                "binding": {"status": "active", "workspaceName": "Acme"},
                "displayPhoneNumber": "+852 9000 1111",
                "verifiedName": "Acme Support",
                "webhook": {"subscribed": true, "status": "verified"}
            }})
        );

        let connect_ok = cadence_agent::remote_cli::project_whatsapp_connection_answer(
            "whatsapp_connect",
            &json!({"ok": true, "data": {
                "provider": "linked",
                "action": "connect",
                "state": "pairing",
                "url": "https://alpha.board.example.test/apps/waba?waba=connection&mode=linked",
                "expiresAt": "2026-11-23T02:00:00Z",
                "extraRenamedSecret": "strip-me"
            }}),
        )
        .unwrap();
        assert_eq!(
            connect_ok,
            json!({"ok": true, "data": {
                "provider": "linked",
                "action": "connect",
                "state": "pairing",
                "url": "https://alpha.board.example.test/apps/waba?waba=connection&mode=linked",
                "expiresAt": "2026-11-23T02:00:00Z"
            }})
        );
        for bad_connect in [
            json!({"ok": true, "data": {"provider": "linked", "action": "connect", "url": "http://insecure.example.test"}}),
            json!({"ok": true, "data": {"provider": "linked", "action": "connect", "url": "data:text/plain,abc"}}),
            json!({"ok": true, "data": {"provider": "linked", "action": "connect", "url": "https://user:pass@example.test/"}}),
            json!({"ok": true, "data": {"provider": "linked", "action": "connect", "qr": "raw"}}),
            json!({"ok": true, "data": {"provider": "linked", "action": "connect", "qrCode": "raw"}}),
        ] {
            assert!(
                cadence_agent::remote_cli::project_whatsapp_connection_answer(
                    "whatsapp_connect",
                    &bad_connect
                )
                .is_none(),
                "expected refusal for {bad_connect}"
            );
        }

        let linked_pairing_hint = whatsapp_connection_stderr_hint(
            &WhatsappAction::Connect {
                provider: WhatsappProviderArg::Linked,
            },
            &connect_ok,
        )
        .unwrap();
        assert!(linked_pairing_hint.contains("Cadence WhatsApp Settings"));
        assert!(linked_pairing_hint
            .contains("https://alpha.board.example.test/apps/waba?waba=connection&mode=linked"));
        assert!(linked_pairing_hint.contains("no QR secret is printed"));

        let linked_connected_hint = whatsapp_connection_stderr_hint(
            &WhatsappAction::Connect {
                provider: WhatsappProviderArg::Linked,
            },
            &json!({"ok": true, "data": {
                "provider": "linked",
                "action": "connect",
                "alreadyConnected": true,
                "url": "https://alpha.board.example.test/apps/waba?waba=connection&mode=linked"
            }}),
        )
        .unwrap();
        assert!(linked_connected_hint.contains("already connected"));
        assert!(linked_connected_hint.contains("$0/mo"));

        assert!(whatsapp_connection_stderr_hint(
            &WhatsappAction::Connect {
                provider: WhatsappProviderArg::Linked,
            },
            &json!({"ok": true, "data": {
                "provider": "linked",
                "action": "connect",
                "url": "http://insecure.example.test/apps/waba"
            }}),
        )
        .is_none());

        assert!(whatsapp_connection_stderr_hint(
            &WhatsappAction::Connect {
                provider: WhatsappProviderArg::Official,
            },
            &json!({"ok": true, "data": {
                "provider": "official",
                "action": "connect",
                "url": "https://portal.favcrm.example.test/wa/connect?token=tok"
            }}),
        )
        .is_none());

        assert!(whatsapp_connection_stderr_hint(
            &WhatsappAction::Rescope { request: None },
            &json!({"ok": true, "data": {
                "provider": "official",
                "action": "rescope",
                "url": "https://portal.favcrm.example.test/wa/connect?token=tok"
            }}),
        )
        .is_none());

        assert!(whatsapp_connection_stderr_hint(
            &WhatsappAction::Status {
                provider: WhatsappProviderArg::Linked
            },
            &json!({"ok": true, "data": {"provider": "linked", "state": "connected"}}),
        )
        .is_none());
    }

    #[test]
    fn hosted_platform_status_maps_a_request_handle_or_job_id_to_a_read() {
        let (verb, args) = outcome(&status_with(Some("cad2127-run-1"), None, None, None, None))
            .expect("a request handle is a complete status target");
        assert_eq!(verb, "platform_call");
        assert_eq!(args, json!({"operation": "status", "key": "cad2127-run-1"}));

        let (verb, args) = outcome(&status_with(None, Some("med_job-1"), None, None, None))
            .expect("a hosted media job id is a complete status target");
        assert_eq!(verb, "platform_call");
        assert_eq!(args, json!({"operation": "status", "jobId": "med_job-1"}));

        // Both targets may ride together; neither dispatches or polls.
        let (_, args) = outcome(&status_with(
            Some("cad2127-run-1"),
            Some("med_job-1"),
            None,
            None,
            None,
        ))
        .unwrap();
        assert_eq!(
            args,
            json!({"operation": "status", "key": "cad2127-run-1", "jobId": "med_job-1"})
        );
    }

    #[test]
    fn hosted_platform_status_derives_exactly_the_call_key_from_tool_and_body() {
        // The status key must be the same replay handle the failed call used:
        // a derived key that differed would reconcile the wrong request.
        for (tool, input, query) in [
            ("generate_image", Some(r#"{"prompt": "synthetic"}"#), None),
            ("read_posts", None, Some(r#"{"handle": "first"}"#)),
            (
                "example_tool",
                Some(r#"{"prompt": "synthetic"}"#),
                Some(r#"{"resource": "first"}"#),
            ),
        ] {
            let (verb, call_args) = outcome(&call_with(tool, input, query, None))
                .expect("the call maps to a replay key");
            assert_eq!(verb, "platform_call");
            let call_key = call_args["key"]
                .as_str()
                .expect("a call carries its reply key")
                .to_owned();
            assert!(
                call_key.starts_with("pcli_"),
                "a derived handle is the sha256 replay key: {call_key}"
            );
            assert_eq!(call_key.len(), "pcli_".len() + 64, "{call_key}");

            let (verb, status_args) = outcome(&status_with(None, None, Some(tool), input, query))
                .expect("tool plus its input derives the same handle");
            assert_eq!(verb, "platform_call");
            assert_eq!(status_args["operation"], json!("status"));
            assert_eq!(status_args["key"], json!(call_key));
            assert_eq!(status_args["tool"], json!(tool));
            assert!(
                valid_platform_handle(&call_key),
                "the derived handle is the wire grammar: {call_key}"
            );
        }
    }

    #[test]
    fn hosted_platform_status_refuses_bad_handles_jobs_and_missing_targets() {
        // Everything below is decided in `verb_for`, before any request exists.
        let bad_handles: Vec<String> = vec![
            String::new(),
            "bad handle".into(),
            "bad/handle".into(),
            "a".repeat(129),
        ];
        for handle in bad_handles {
            let error = refusal(&status_with(Some(handle.as_str()), None, None, None, None));
            assert_eq!(error.kind(), "rejected", "{handle:?}: {error}");
            let message = error.to_string();
            assert!(message.contains("1-128"), "{handle:?}: {message}");
        }

        let too_long = format!("med_{}", "a".repeat(81));
        for job in ["job-1", "med_", "med_bad/job", too_long.as_str()] {
            let error = refusal(&status_with(None, Some(job), None, None, None));
            assert_eq!(error.kind(), "rejected", "{job:?}: {error}");
            let message = error.to_string();
            assert!(message.contains("med_"), "{job:?}: {message}");
        }

        // No target at all.
        let error = refusal(&status_with(None, None, None, None, None));
        assert_eq!(error.kind(), "usage", "{error}");
        let message = error.to_string();
        assert!(message.contains("--request"), "{message}");
        assert!(message.contains("--job"), "{message}");

        // A tool with no request and no body/query cannot derive a handle.
        let error = refusal(&status_with(None, None, Some("generate_image"), None, None));
        assert_eq!(error.kind(), "usage", "{error}");
        let message = error.to_string();
        assert!(message.contains("--input"), "{message}");
        assert!(message.contains("--query"), "{message}");

        // Body/query without a tool cannot name the tool the key hashed.
        let error = refusal(&status_with(None, None, None, Some("{}"), None));
        assert_eq!(error.kind(), "usage", "{error}");
        let message = error.to_string();
        assert!(message.contains("--tool"), "{message}");
    }

    // CAD-2127 follow-up (independent security review): the hosted call echoes
    // the tool name on the pre-call correlation line and puts it on the wire,
    // so a name outside the slug grammar — notably one carrying a newline or
    // control byte that could forge that line — is refused while the call is
    // mapped, before any request or stderr correlation exists.
    #[test]
    fn hosted_platform_refuses_an_unsafe_tool_name_before_dispatch() {
        let too_long = format!("a{}", "a".repeat(128));
        for tool in [
            "GenerateImage",
            "generate image",
            "generate\nimage",
            "generate\rimage",
            "generate\u{1b}image",
            "-generate_image",
            ".generate_image",
            "generate/image",
            "genérate_image",
            "",
            too_long.as_str(),
        ] {
            let error = refusal(&call_with(tool, Some("{}"), None, None));
            assert_eq!(error.kind(), "rejected", "{tool:?}: {error}");
            let message = error.to_string();
            assert!(message.contains("a-z"), "{tool:?}: {message}");
            // The refusal is a fixed sentence: the rejected name cannot forge
            // a second line in the caller's terminal.
            assert!(!message.contains('\n'), "{tool:?}: {message:?}");
            assert!(!message.contains('\r'), "{tool:?}: {message:?}");
        }
        // The same guard accepts the declared slug, so it is a grammar check,
        // not a blanket refusal.
        assert!(outcome(&call_with("generate_image", Some("{}"), None, None)).is_ok());
    }

    #[test]
    fn hosted_platform_artifact_maps_a_verified_ref_and_refuses_bad_ones() {
        let digest = "a".repeat(64);
        let reference = format!("med_job-1.{digest}");
        let (verb, args) = outcome(&platform(PlatformAction::Artifact {
            reference: reference.clone(),
            out: PathBuf::from("/tmp/cad2127-image.png"),
        }))
        .expect("a complete ref maps to the artifact read");
        assert_eq!(verb, "platform_call");
        assert_eq!(args, json!({"operation": "artifact", "ref": reference}));

        // A ref without a job id, a short/upper-case digest, or a non-hex
        // digest cannot name a retained artifact, so it refuses locally.
        for bad in [
            "med_job-1".to_string(),
            format!("job-1.{digest}"),
            format!("med_.{digest}"),
            format!("med_job-1.{}", "a".repeat(63)),
            format!("med_job-1.{}", "A".repeat(64)),
            format!("med_job-1.{}", "z".repeat(64)),
        ] {
            let error = refusal(&platform(PlatformAction::Artifact {
                reference: bad.clone(),
                out: PathBuf::from("/tmp/cad2127-image.png"),
            }));
            assert_eq!(error.kind(), "rejected", "{bad}: {error}");
            let message = error.to_string();
            assert!(message.contains("med_<job-id>"), "{bad}: {message}");
        }
    }

    fn artifact_ref_for(bytes: &[u8]) -> (String, String) {
        use sha2::{Digest, Sha256};
        let digest: String = Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        (format!("med_job1.{digest}"), digest)
    }

    fn artifact_page(
        reference: &str,
        job_id: &str,
        digest: &str,
        mime: &str,
        offset: u64,
        total: u64,
        chunk: &[u8],
    ) -> Value {
        use base64::Engine;
        json!({
            "ok": true,
            "data": {
                "ref": reference,
                "jobId": job_id,
                "digest": digest,
                "mime": mime,
                "offset": offset,
                "total": total,
                "bytes": chunk.len(),
                "content_base64": base64::engine::general_purpose::STANDARD.encode(chunk),
            },
        })
    }

    fn run_artifact_pages(
        reference: &str,
        out: &std::path::Path,
        pages: Vec<std::result::Result<Value, String>>,
    ) -> (Result<Value>, usize) {
        let served = std::cell::Cell::new(0usize);
        let mut pages = pages.into_iter();
        let result = collect_platform_artifact(reference, out, |_offset| {
            served.set(served.get() + 1);
            match pages.next() {
                Some(Ok(page)) => Ok(page),
                Some(Err(message)) => Err(Error::rejected(message)),
                None => Err(Error::rejected(
                    "the download asked for a page it should not need",
                )),
            }
        });
        (result, served.get())
    }

    // CAD-2127: a multi-page artifact is spooled, checked page by page and in
    // full, and only then created at the destination.
    #[test]
    fn a_multi_page_artifact_is_verified_before_the_destination_is_created() {
        let bytes = b"\x89PNG\r\n\x1a\nsynthetic-provider-image-bytes";
        let (reference, digest) = artifact_ref_for(bytes);
        let total = bytes.len() as u64;
        let split = 8usize; // page one keeps the PNG signature intact
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("image.png");
        let mut fetched = Vec::new();
        let mut existed_during_fetch = false;
        let receipt = collect_platform_artifact(&reference, &out, |offset| {
            fetched.push(offset);
            existed_during_fetch |= out.exists();
            let chunk = if offset == 0 {
                &bytes[..split]
            } else {
                &bytes[split..]
            };
            Ok(artifact_page(
                &reference,
                "med_job1",
                &digest,
                "image/png",
                offset,
                total,
                chunk,
            ))
        })
        .expect("a verified two-page artifact is written");
        assert_eq!(fetched, vec![0, split as u64], "pages are contiguous");
        assert!(
            !existed_during_fetch,
            "the destination must not exist before the full digest check"
        );
        assert_eq!(receipt["ref"].as_str(), Some(reference.as_str()));
        assert_eq!(receipt["jobId"], json!("med_job1"));
        assert_eq!(receipt["digest"].as_str(), Some(digest.as_str()));
        assert_eq!(receipt["mime"], json!("image/png"));
        assert_eq!(receipt["bytes"], json!(total));
        assert_eq!(
            receipt["written"].as_str(),
            Some(out.to_str().unwrap()),
            "the receipt names the created file"
        );
        assert_eq!(std::fs::read(&out).unwrap(), bytes.as_slice());
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&out).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "a retained artifact stays private");
    }

    #[test]
    fn a_large_video_artifact_is_verified_before_the_destination_is_created() {
        let bytes = vec![0x56; 10 * 1024 * 1024 + 1];
        let (reference, digest) = artifact_ref_for(&bytes);
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("video.mp4");
        let receipt = collect_platform_artifact(&reference, &out, |offset| {
            assert!(
                !out.exists(),
                "unverified video must not reach the destination"
            );
            let start = offset as usize;
            let end = (start + 1024 * 1024).min(bytes.len());
            Ok(artifact_page(
                &reference,
                "med_job1",
                &digest,
                "video/mp4",
                offset,
                bytes.len() as u64,
                &bytes[start..end],
            ))
        })
        .expect("a verified video above the image limit is written");
        assert_eq!(receipt["mime"], json!("video/mp4"));
        assert_eq!(receipt["bytes"], json!(bytes.len()));
        assert_eq!(std::fs::read(&out).unwrap(), bytes);
    }

    #[test]
    fn a_tampered_video_leaves_no_destination() {
        let bytes = b"synthetic-webm";
        let (reference, digest) = artifact_ref_for(bytes);
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("verified.webm");
        let (verified, _) = run_artifact_pages(
            &reference,
            &good,
            vec![Ok(artifact_page(
                &reference,
                "med_job1",
                &digest,
                "video/webm",
                0,
                bytes.len() as u64,
                bytes,
            ))],
        );
        assert!(verified.is_ok());
        assert_eq!(std::fs::read(&good).unwrap(), bytes);
        let out = dir.path().join("video.webm");
        let (result, _) = run_artifact_pages(
            &reference,
            &out,
            vec![Ok(artifact_page(
                &reference,
                "med_job1",
                &digest,
                "video/webm",
                0,
                bytes.len() as u64,
                b"tampered-webm!",
            ))],
        );
        assert!(result.is_err());
        assert!(!out.exists());
    }

    #[test]
    fn an_existing_destination_is_refused_before_any_page_is_fetched() {
        let bytes = b"\x89PNG\r\n\x1a\nsynthetic-provider-image-bytes";
        let (reference, digest) = artifact_ref_for(bytes);
        let split = 8usize;
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("image.png");
        std::fs::write(&out, b"keep me").unwrap();
        let (result, served) = run_artifact_pages(
            &reference,
            &out,
            vec![Ok(artifact_page(
                &reference,
                "med_job1",
                &digest,
                "image/png",
                0,
                bytes.len() as u64,
                &bytes[..split],
            ))],
        );
        let error = result.expect_err("an existing file must never be adopted");
        assert_eq!(error.kind(), "rejected", "{error}");
        assert!(error.to_string().contains("already exists"), "{error}");
        assert_eq!(served, 0, "no page may be fetched for an existing file");
        assert_eq!(std::fs::read(&out).unwrap(), b"keep me".as_slice());
    }

    #[test]
    fn a_destination_created_during_download_is_not_replaced() {
        let bytes = b"synthetic-video";
        let (reference, digest) = artifact_ref_for(bytes);
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("video.mp4");
        let result = collect_platform_artifact(&reference, &out, |offset| {
            std::fs::write(&out, b"other writer").unwrap();
            Ok(artifact_page(
                &reference,
                "med_job1",
                &digest,
                "video/mp4",
                offset,
                bytes.len() as u64,
                bytes,
            ))
        });
        assert!(result.is_err());
        assert_eq!(std::fs::read(&out).unwrap(), b"other writer");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_replaced_destination_directory_is_not_reported_as_success() {
        let bytes = b"synthetic-video";
        let (reference, digest) = artifact_ref_for(bytes);
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("destination");
        let moved = dir.path().join("moved-destination");
        std::fs::create_dir(&parent).unwrap();
        let out = parent.join("video.mp4");
        let result = collect_platform_artifact(&reference, &out, |offset| {
            std::fs::rename(&parent, &moved).unwrap();
            std::fs::create_dir(&parent).unwrap();
            Ok(artifact_page(
                &reference,
                "med_job1",
                &digest,
                "video/mp4",
                offset,
                bytes.len() as u64,
                bytes,
            ))
        });
        assert!(
            result.is_err(),
            "the reported path no longer names the pinned directory"
        );
        assert!(!out.exists());
    }

    #[test]
    fn a_substituted_spool_cannot_publish_unverified_bytes() {
        let bytes = b"synthetic-video";
        let (reference, digest) = artifact_ref_for(bytes);
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("video.mp4");
        let result = collect_platform_artifact(&reference, &out, |offset| {
            let stage = std::fs::read_dir(dir.path())
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|path| {
                    path.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with(".cadence-media-artifact-")
                })
                .expect("the download is staged before fetching");
            let is_dir = stage.is_dir();
            std::fs::rename(&stage, dir.path().join("moved-stage")).unwrap();
            if is_dir {
                std::fs::create_dir(&stage).unwrap();
                std::fs::write(stage.join("artifact"), b"substituted").unwrap();
            } else {
                std::fs::write(&stage, b"substituted").unwrap();
            }
            Ok(artifact_page(
                &reference,
                "med_job1",
                &digest,
                "video/mp4",
                offset,
                bytes.len() as u64,
                bytes,
            ))
        });
        if result.is_ok() {
            assert_eq!(std::fs::read(&out).unwrap(), bytes);
        } else {
            assert!(!out.exists(), "a refused download must not publish a file");
        }
    }

    #[test]
    fn an_unverified_artifact_page_leaves_no_partial_file() {
        let bytes = b"\x89PNG\r\n\x1a\nsynthetic-provider-image-bytes";
        let (reference, digest) = artifact_ref_for(bytes);
        let total = bytes.len() as u64;
        let split = 8usize;
        let first = || {
            artifact_page(
                &reference,
                "med_job1",
                &digest,
                "image/png",
                0,
                total,
                &bytes[..split],
            )
        };
        let second = |offset, total, chunk: &[u8]| {
            artifact_page(
                &reference,
                "med_job1",
                &digest,
                "image/png",
                offset,
                total,
                chunk,
            )
        };
        let (other_reference, other_digest) = artifact_ref_for(b"not the served bytes");

        let cases: Vec<(&str, Vec<std::result::Result<Value, String>>)> = vec![
            (
                "a foreign ref",
                vec![
                    Ok(first()),
                    Ok(artifact_page(
                        &format!("med_other.{digest}"),
                        "med_job1",
                        &digest,
                        "image/png",
                        split as u64,
                        total,
                        &bytes[split..],
                    )),
                ],
            ),
            (
                "a foreign job id",
                vec![
                    Ok(first()),
                    Ok(artifact_page(
                        &reference,
                        "med_job2",
                        &digest,
                        "image/png",
                        split as u64,
                        total,
                        &bytes[split..],
                    )),
                ],
            ),
            (
                "a foreign digest",
                vec![
                    Ok(first()),
                    Ok(artifact_page(
                        &reference,
                        "med_job1",
                        &"0".repeat(64),
                        "image/png",
                        split as u64,
                        total,
                        &bytes[split..],
                    )),
                ],
            ),
            (
                "a non-contiguous offset",
                vec![
                    Ok(first()),
                    Ok(second(split as u64 + 1, total, &bytes[split..])),
                ],
            ),
            (
                "a changed total",
                vec![
                    Ok(first()),
                    Ok(second(split as u64, total + 1, &bytes[split..])),
                ],
            ),
            (
                "a changed mime",
                vec![
                    Ok(first()),
                    Ok(artifact_page(
                        &reference,
                        "med_job1",
                        &digest,
                        "image/jpeg",
                        split as u64,
                        total,
                        &bytes[split..],
                    )),
                ],
            ),
            (
                "a digest that does not match the bytes",
                vec![
                    Ok(artifact_page(
                        &other_reference,
                        "med_job1",
                        &other_digest,
                        "image/png",
                        0,
                        total,
                        &bytes[..split],
                    )),
                    Ok(artifact_page(
                        &other_reference,
                        "med_job1",
                        &other_digest,
                        "image/png",
                        split as u64,
                        total,
                        &bytes[split..],
                    )),
                ],
            ),
            (
                "a later page fetch error",
                vec![Ok(first()), Err("the second page never arrived".into())],
            ),
        ];

        for (label, pages) in cases {
            let dir = tempfile::tempdir().unwrap();
            let out = dir.path().join("image.png");
            let (result, served) = run_artifact_pages(&reference, &out, pages);
            let error = result.unwrap_err();
            assert_eq!(error.kind(), "rejected", "{label}: {error}");
            assert!(
                !out.exists(),
                "{label}: a refused download must leave no file at {}",
                out.display()
            );
            assert!(served >= 1, "{label}: no page was fetched");
            assert!(
                std::fs::read_dir(dir.path()).unwrap().next().is_none(),
                "{label}: the destination directory must stay empty"
            );
        }

        // A total of zero or beyond the supported bound cannot be a real
        // artifact, so it is refused before the destination is created.
        for (total, mime) in [
            (0u64, "image/png"),
            (PLATFORM_MEDIA_ARTIFACT_MAX_BYTES + 1, "image/png"),
            (PLATFORM_VIDEO_ARTIFACT_MAX_BYTES + 1, "video/mp4"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let out = dir.path().join("image.png");
            let (result, _) = run_artifact_pages(
                &reference,
                &out,
                vec![Ok(artifact_page(
                    &reference,
                    "med_job1",
                    &digest,
                    mime,
                    0,
                    total,
                    &bytes[..split],
                ))],
            );
            let error = result.expect_err("an impossible total must refuse");
            assert_eq!(error.kind(), "rejected", "{total}: {error}");
            assert!(!out.exists(), "{total}: {error}");
        }
    }

    #[test]
    fn remote_channel_commands_map_validate_and_mint_client_id() {
        let (verb, args) = outcome(&Commands::Channel {
            action: ChannelAction::Ls,
        })
        .unwrap();
        assert_eq!(verb, "channel_list");
        assert_eq!(args, json!({}));

        let (verb, args) = outcome(&Commands::Channel {
            action: ChannelAction::Read {
                room: " room-1 ".into(),
                before: Some("cur-9".into()),
                limit: Some(25),
            },
        })
        .unwrap();
        assert_eq!(verb, "channel_read");
        assert_eq!(
            args,
            json!({"room": "room-1", "before": "cur-9", "limit": 25})
        );

        let (verb, args) = outcome(&Commands::Channel {
            action: ChannelAction::Post {
                room: "room-1".into(),
                text: "Ship update".into(),
                client_id: Some("cid-1".into()),
            },
        })
        .unwrap();
        assert_eq!(verb, "channel_post");
        assert_eq!(
            args,
            json!({"room": "room-1", "body": "Ship update", "client_id": "cid-1"})
        );

        let (verb, auto_args) = outcome(&Commands::Channel {
            action: ChannelAction::Post {
                room: "room-1".into(),
                text: "Auto id".into(),
                client_id: None,
            },
        })
        .unwrap();
        assert_eq!(verb, "channel_post");
        let generated = auto_args["client_id"].as_str().unwrap();
        assert!(generated.starts_with("chn-"), "{generated}");
        assert!(generated.len() > 8 && generated.len() <= 128);

        for invalid in [
            Commands::Channel {
                action: ChannelAction::Read {
                    room: "   ".into(),
                    before: None,
                    limit: None,
                },
            },
            Commands::Channel {
                action: ChannelAction::Read {
                    room: "r".repeat(129),
                    before: None,
                    limit: None,
                },
            },
            Commands::Channel {
                action: ChannelAction::Read {
                    room: "room-1".into(),
                    before: Some("   ".into()),
                    limit: None,
                },
            },
            Commands::Channel {
                action: ChannelAction::Read {
                    room: "room-1".into(),
                    before: None,
                    limit: Some(0),
                },
            },
            Commands::Channel {
                action: ChannelAction::Read {
                    room: "room-1".into(),
                    before: None,
                    limit: Some(101),
                },
            },
            Commands::Channel {
                action: ChannelAction::Post {
                    room: "room-1".into(),
                    text: "   ".into(),
                    client_id: Some("cid-1".into()),
                },
            },
            Commands::Channel {
                action: ChannelAction::Post {
                    room: "room-1".into(),
                    text: "x".repeat(16_001),
                    client_id: Some("cid-1".into()),
                },
            },
            Commands::Channel {
                action: ChannelAction::Post {
                    room: "room-1".into(),
                    text: "ok".into(),
                    client_id: Some("bad\nid".into()),
                },
            },
        ] {
            assert!(outcome(&invalid).is_err());
        }

        let local_err = super::super::channel::run_local().unwrap_err().to_string();
        assert!(local_err.contains("--org"), "{local_err}");
        assert!(local_err.contains("cadence topic"), "{local_err}");
    }
}

#[cfg(test)]
mod blob_download_tests {
    use super::*;
    use cadence_agent::{issue::Pm, wiki};
    use std::io::Read;

    fn plant(pm: &Pm, state: &std::path::Path, bytes: &[u8]) -> Value {
        let uploads = state.join(wiki::UPLOAD_DIR);
        std::fs::create_dir_all(&uploads).unwrap();
        let tmp = uploads.join("blob");
        std::fs::write(&tmp, bytes).unwrap();
        wiki::put_blob(
            pm,
            state,
            &wiki::Caller::Operator,
            "global/proof.bin",
            &tmp,
            None,
            None,
        )
        .unwrap()
    }

    #[test]
    fn original_blob_bytes_are_assembled_and_verified_before_release() {
        for bytes in [
            Vec::new(),
            b"%PDF-1.4\nsynthetic original\n%%EOF\n".to_vec(),
            (0..100_000).map(|n| (n % 256) as u8).collect(),
        ] {
            let root = tempfile::tempdir().unwrap();
            let pm = Pm::init(&root.path().join("pm")).unwrap();
            let meta = plant(&pm, &root.path().join("state"), &bytes);
            let mut calls = 0;
            let mut spool = collect_remote_blob(&meta, |offset, rev| {
                calls += 1;
                wiki::read_range(
                    &pm,
                    &wiki::Caller::Operator,
                    "global/proof.bin",
                    wiki::BodyRange {
                        offset,
                        bytes: None,
                        rev: Some(rev),
                    },
                )
            })
            .unwrap();
            let mut actual = Vec::new();
            spool.read_to_end(&mut actual).unwrap();
            assert_eq!(actual, bytes);
            if bytes.len() == 100_000 {
                assert!(calls > 1, "large binary must exercise continuation");
            }
        }
    }

    #[test]
    fn corrupt_or_replaced_blob_cannot_be_released() {
        for replace_pointer in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let pm = Pm::init(&root.path().join("pm")).unwrap();
            let state = root.path().join("state");
            let bytes = vec![0xff; 100_000];
            let meta = plant(&pm, &state, &bytes);
            if !replace_pointer {
                let object = wiki::blobs_dir(&wiki::vault_dir(&pm).unwrap())
                    .join(meta["sha256"].as_str().unwrap());
                std::fs::write(object, vec![0xfe; bytes.len()]).unwrap();
            }
            let mut calls = 0;
            let error = collect_remote_blob(&meta, |offset, rev| {
                if replace_pointer && calls == 1 {
                    plant(&pm, &state, b"replacement");
                }
                calls += 1;
                wiki::read_range(
                    &pm,
                    &wiki::Caller::Operator,
                    "global/proof.bin",
                    wiki::BodyRange {
                        offset,
                        bytes: None,
                        rev: Some(rev),
                    },
                )
            })
            .unwrap_err();
            let message = error.to_string();
            assert!(
                message.contains(if replace_pointer {
                    "revision"
                } else {
                    "sha256"
                }),
                "{message}"
            );
        }
    }

    #[test]
    fn oversized_range_with_valid_bytes_is_not_released() {
        use base64::Engine;
        let root = tempfile::tempdir().unwrap();
        let pm = Pm::init(&root.path().join("pm")).unwrap();
        let bytes = vec![0xff; 37_497];
        let meta = plant(&pm, &root.path().join("state"), &bytes);
        let error = collect_remote_blob(&meta, |offset, rev| {
            let mut page = wiki::read_range(
                &pm,
                &wiki::Caller::Operator,
                "global/proof.bin",
                wiki::BodyRange {
                    offset,
                    bytes: None,
                    rev: Some(rev),
                },
            )?;
            // A peer ignores the native bound, but keeps the bytes and hash valid.
            page["data_base64"] = json!(base64::engine::general_purpose::STANDARD.encode(&bytes));
            page["range"]["end"] = json!(bytes.len());
            Ok(page)
        })
        .unwrap_err();
        assert!(error.to_string().contains("complete blob range"), "{error}");
    }

    #[test]
    fn hosted_endpoint_routes_and_managed_refusal_hold() {
        let (verb, method, path, body) = endpoint_request_plan(&EndpointAction::Add {
            agent: "sales".into(),
            kind: "webhook".into(),
            slug: "orders".into(),
            project: None,
            workflow: None,
            target_kind: Some("inbox".into()),
            routine: None,
            auth_mode: Some("hmac_sha256".into()),
            allow_sender: vec![],
            rate_limit_rpm: Some(120),
            hold_capacity: None,
        })
        .unwrap();
        assert_eq!(verb, "endpoint add");
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/endpoints");
        let payload = body.unwrap();
        assert_eq!(payload["agent_uid"], "sales");
        assert_eq!(payload["auth_mode"], "hmac_sha256");
        assert_eq!(payload["rate_limit_rpm"], 120);

        let (_, g_method, g_path, _) = endpoint_request_plan(&EndpointAction::Deliveries {
            id: "ep_abc123".into(),
            limit: 25,
        })
        .unwrap();
        assert_eq!(g_method, "GET");
        assert_eq!(g_path, "/api/endpoints/ep_abc123/deliveries?limit=25");

        let bad = endpoint_request_plan(&EndpointAction::Verify {
            id: "../escape".into(),
        })
        .unwrap_err();
        assert!(bad.to_string().contains("invalid endpoint id"), "{bad}");

        let target = RemoteTarget {
            org: "acme".into(),
            endpoint: "https://acme.cadencecloud.app".into(),
            org_id: "ws_1".into(),
            identity: Some(cadence_agent::remote_cli::CliIdentityPin {
                subject_id: "agt_1".into(),
                issuer: "https://api-v2.agenticos.hk".into(),
            }),
        };
        let managed = remote_endpoint(
            &target,
            &EndpointAction::List {
                agent: None,
                state: None,
            },
            10,
        )
        .unwrap_err();
        assert!(managed.to_string().contains("managed caller"), "{managed}");
    }
}

fn valid_endpoint_id_param(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn percent_encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn endpoint_request_plan(
    action: &EndpointAction,
) -> Result<(&'static str, &'static str, String, Option<Value>)> {
    let id_path = |id: &str, suffix: &str| -> Result<String> {
        if !valid_endpoint_id_param(id) {
            return Err(Error::usage("invalid endpoint id"));
        }
        Ok(format!("/api/endpoints/{id}{suffix}"))
    };
    match action {
        EndpointAction::Add {
            agent,
            kind,
            slug,
            project: _,
            workflow: _,
            target_kind,
            routine,
            auth_mode,
            allow_sender,
            rate_limit_rpm,
            hold_capacity,
        } => {
            let mut body = serde_json::Map::new();
            body.insert("agent_uid".into(), json!(agent));
            body.insert("kind".into(), json!(kind));
            body.insert("slug".into(), json!(slug));
            if let Some(target) = target_kind {
                body.insert("target_kind".into(), json!(target));
            }
            if let Some(routine_id) = routine {
                body.insert("routine_id".into(), json!(routine_id));
            }
            if let Some(mode) = auth_mode {
                body.insert("auth_mode".into(), json!(mode));
            }
            if !allow_sender.is_empty() {
                body.insert("sender_allowlist".into(), json!(allow_sender));
            }
            if let Some(rpm) = rate_limit_rpm {
                body.insert("rate_limit_rpm".into(), json!(rpm));
            }
            if let Some(cap) = hold_capacity {
                body.insert("hold_capacity".into(), json!(cap));
            }
            Ok((
                "endpoint add",
                "POST",
                "/api/endpoints".into(),
                Some(Value::Object(body)),
            ))
        }
        EndpointAction::List { agent, .. } => {
            let path = match agent.as_deref() {
                Some(agent_uid) if !agent_uid.trim().is_empty() => {
                    format!(
                        "/api/endpoints?agent={}",
                        percent_encode_query(agent_uid.trim())
                    )
                }
                _ => "/api/endpoints".into(),
            };
            Ok(("endpoint ls", "GET", path, None))
        }
        EndpointAction::Show { id } => Ok(("endpoint show", "GET", id_path(id, "")?, None)),
        EndpointAction::Deliveries { id, limit } => Ok((
            "endpoint deliveries",
            "GET",
            id_path(id, &format!("/deliveries?limit={}", (*limit).clamp(1, 50)))?,
            None,
        )),
        EndpointAction::Verify { id } => {
            Ok(("endpoint verify", "POST", id_path(id, "/verify")?, None))
        }
        EndpointAction::Enable { id } => {
            Ok(("endpoint enable", "POST", id_path(id, "/enable")?, None))
        }
        EndpointAction::Pause { id } => {
            Ok(("endpoint pause", "POST", id_path(id, "/pause")?, None))
        }
        EndpointAction::Disable { id } => {
            Ok(("endpoint disable", "POST", id_path(id, "/disable")?, None))
        }
        EndpointAction::RotateSecret { id } => Ok((
            "endpoint rotate-secret",
            "POST",
            id_path(id, "/rotate-secret")?,
            None,
        )),
        EndpointAction::Remove { id } => Ok(("endpoint rm", "POST", id_path(id, "/delete")?, None)),
    }
}

fn remote_endpoint(
    target: &RemoteTarget,
    action: &EndpointAction,
    wake_timeout: u64,
) -> Result<i32> {
    let (verb, method, path, body) = endpoint_request_plan(action)?;
    refuse_managed(target, verb)?;
    let mut answer = cadence_agent::remote_cli::endpoint_request(
        target,
        method,
        &path,
        body.as_ref(),
        wake_timeout,
        eprint_line,
    )?;
    if let EndpointAction::List {
        state: Some(want_state),
        ..
    } = action
    {
        if let Some(items) = answer.get_mut("endpoints").and_then(Value::as_array_mut) {
            items.retain(|item| {
                item.get("state").and_then(Value::as_str) == Some(want_state.as_str())
            });
        }
    }
    print_json(&answer);
    Ok(0)
}
