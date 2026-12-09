//! Output and exit status for definitive hosted CLI answers.

use std::time::Instant;

use cadence_agent::adapter::registry;
use cadence_agent::remote_cli::{RemoteAnswer, RemoteTarget};
use cadence_agent::wiki::cli::WikiAction;
use cadence_agent::{Error, Result};
use serde_json::{json, Value};

use super::{blob_cat::remote_blob_cat, remote_failure};
use crate::cli::connection::{WhatsappAction, WhatsappProviderArg};
use crate::cli::platform::platform_human_summary;
use crate::cli::{
    eprint_line, print_json, print_line, print_text, retain_by_placement, write_stdout,
    AgentAction, AppAction, Commands, ConnectionAction, PlacementArg,
};

pub(super) fn render(
    command: &Commands,
    target: &RemoteTarget,
    answer: RemoteAnswer,
    deadline: Instant,
    wake_timeout: u64,
) -> Result<i32> {
    let mut body = match answer {
        RemoteAnswer::Ok(body) => body,
        RemoteAnswer::Conflict(body) => {
            // A checked conflict is a "not written" verdict. Keep the whole
            // receipt for resync and the local conflict exit code, even if
            // the stdout consumer has closed.
            print_json(&body);
            return Ok(5);
        }
    };

    if let Some(want) = placement_of(command) {
        retain_by_placement(&mut body, want);
    }
    if print_issue_artifact(command, &body)? || print_issue_bundle(command, &target.org, &body)? {
        return Ok(0);
    }
    match remote_blob_cat(target, command, &body, deadline, wake_timeout) {
        Ok(true) => return Ok(0),
        Ok(false) => {}
        Err(error) => return remote_failure(error),
    }
    if wiki_text(command, &body)? {
        return Ok(0);
    }
    if matches!(
        command,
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
    } = command
    {
        if let Some(hint) = whatsapp_connection_stderr_hint(action, &body) {
            eprint_line(&hint);
        }
    }
    if matches!(command, Commands::Platform { .. }) {
        for summary in platform_human_summary(&body) {
            eprint_line(&summary);
        }
    }

    // Print the complete receipt even when a staged action was refused.
    let refused = matches!(
        command,
        Commands::App {
            action: AppAction::Call { .. }
        }
    ) && staged_app_refused(&body);
    print_json(&body);
    if refused {
        return Err(Error::invalid(
            "staged_action_not_applied",
            "The staged action was denied or failed; inspect the returned status.",
        ));
    }
    Ok(0)
}

fn staged_app_refused(body: &Value) -> bool {
    let Some(data) = body.get("data").and_then(Value::as_object) else {
        return false;
    };
    data.get("staged").and_then(Value::as_bool) == Some(true)
        && data
            .get("actionId")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty())
        && matches!(
            data.get("status").and_then(Value::as_str),
            Some("denied" | "failed")
        )
}

fn whatsapp_connection_stderr_hint(action: &WhatsappAction, body: &Value) -> Option<String> {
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
            for m in body["matches"].as_array().into_iter().flatten() {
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

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn staged_app_receipts_distinguish_terminal_refusals() {
        for status in ["denied", "failed", "pending", "applied"] {
            let receipt = json!({"ok": true, "data": {
                "staged": true, "actionId": "act_synthetic", "status": status, "replayed": true
            }});
            assert_eq!(
                staged_app_refused(&receipt),
                matches!(status, "denied" | "failed"),
                "{status}"
            );
        }
        assert!(!staged_app_refused(
            &json!({"ok": true, "data": {"status": "failed"}})
        ));
        assert!(!staged_app_refused(
            &json!({"ok": true, "data": {"staged": true, "status": "failed"}})
        ));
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
    fn only_linked_whatsapp_pairing_or_connected_receipts_get_settings_hints() {
        let connect_ok = json!({"ok": true, "data": {
            "provider": "linked", "action": "connect", "state": "pairing",
            "url": "https://alpha.board.example.test/apps/waba?waba=connection&mode=linked"
        }});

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
}
