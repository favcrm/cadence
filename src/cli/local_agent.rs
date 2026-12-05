//! Hosted local-assignment verbs behind `agent` (CAD-1460).
//!
//! These commands talk to
//! `/__platform/hosted-cadence/:organizationId/local-assignments`.
//! They do not forward `issue start` or `dispatch` into the container.
//! A claim is not execution until the configured local actor accepts the
//! issue note through the existing daemon send.

#[cfg(test)]
use std::fs;
use std::path::{Path, PathBuf};

use cadence_agent::remote_cli::RemoteTarget;
use cadence_ops::local_assignment::delivery::deliver_kickoff;
#[cfg(test)]
use cadence_ops::local_assignment::delivery::{redact_secrets, write_note};
use cadence_ops::local_assignment::http::BoardHttp;
use cadence_ops::local_assignment::{Coordinator, Kickoff};
use clap::Subcommand;
use serde_json::{json, Value};

use super::{print_json, Error, Result};

#[derive(Subcommand)]
pub(crate) enum LocalAgentAction {
    /// List one hosted directory page with server-authored presence and registration state.
    Directory {
        /// Continue from the previous page's after_id; null means exhausted.
        #[arg(long)]
        after_id: Option<String>,
    },
    /// Store an FYI receipt only: never start inference, send work, or copy referenced content.
    Notify {
        /// Stable lag_<UUID> from the selected hosted workspace's directory.
        agent_id: String,
        /// Literal FYI body (1..4000 UTF-16 code units).
        #[arg(long)]
        text: String,
        /// Explicit idempotency key (1..120 units). Retry identical content with this same key.
        #[arg(long)]
        operation_id: String,
        /// Issue id pointer only; repeat up to 16 total references.
        #[arg(long = "issue")]
        issues: Vec<String>,
        /// Wiki id/path pointer only; no file or page is read.
        #[arg(long = "wiki")]
        wiki: Vec<String>,
    },
    /// Save this machine's local actor and claim queued work for you.
    Connect {
        /// Local daemon alias that will read the issue.
        #[arg(long)]
        alias: Option<String>,
        /// Local git checkout. Without it the alias is only saved.
        #[arg(long)]
        repo: Option<PathBuf>,
        /// Lane slug. Defaults to `work`.
        #[arg(long)]
        name: Option<String>,
        /// Register this explicit agent for FYI only; preserve the assignment default.
        #[arg(long)]
        fyi_only: bool,
        /// Opt-in: allow workspace owners to spawn isolated worker lanes on this host from the hosted Issue Dispatch modal.
        #[arg(long)]
        allow_spawn: bool,
        /// Allowlisted local repository binding (`<logical-name>=<path>` or `<path>`). Repeatable.
        #[arg(long = "spawn-repo")]
        spawn_repos: Vec<String>,
        /// Allowlisted harnesses for spawned workers (comma-separated, e.g. `agy,omp,pi,claude,codex`).
        #[arg(long, value_delimiter = ',')]
        harnesses: Vec<String>,
        /// Concurrent spawned lane cap for this daemon (1..=32). Defaults to 2 when `--allow-spawn` is set.
        #[arg(long)]
        max_concurrent: Option<u32>,
    },
    /// Observe the daemon's durable workspace inbox; never claim work.
    Watch,
    /// Stop local pickup without stopping actors or cancelling their claims.
    Disconnect,
    /// Show this machine's alias and the assignments the board returned.
    Status,
    /// Display durable FYI notices. --clear removes displayed informational notices only.
    Inbox {
        #[arg(long)]
        clear: bool,
    },
    /// Report a claim this machine already holds.
    Report {
        assignment: String,
        /// `running`, `blocked`, `failed`, or `result`.
        #[arg(long)]
        state: String,
        #[arg(long)]
        text: Option<String>,
        /// 40 or 64 lowercase hex characters. Required for a dev result.
        #[arg(long, conflicts_with = "artifact")]
        head: Option<String>,
        /// Qualified artifact reference for a repo-free result.
        #[arg(long)]
        artifact: Option<String>,
    },
    /// Move or cancel a live assignment.
    Reassign {
        assignment: String,
        /// Directory user id that should take the work.
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        cancel: bool,
        /// After cancellation, try to release its merged, clean, idle lane.
        #[arg(long, requires = "cancel", conflicts_with = "to")]
        release_lane: bool,
    },
    /// Clear a local guard for an already absent, unregistered lane.
    ReconcileRelease { assignment: String },
    /// Save one optional legacy tool/publisher credential; does not activate tooling.
    Tool {
        /// Legacy `provider.draft` or `publish.send`; normal account images need neither.
        #[arg(long)]
        lane: String,
    },
}

fn coordinator(target: &RemoteTarget) -> Result<Coordinator<BoardHttp>> {
    BoardHttp::open(target)?.into_coordinator()
}
pub(super) fn hosted_finish(
    target: &RemoteTarget,
    issue: &str,
    worktree: Option<&Path>,
    local_state: Option<&Path>,
) -> Result<Value> {
    let coord = coordinator(target).map_err(|e| {
        Error::rejected(format!(
            "Hosted lane release is unavailable: the coordinator ledger could not be opened ({e}). \
             Nothing was removed. If the lane's work is merged and nothing is using it, remove it \
             yourself with `git worktree remove <path>` (this deletes its ignored files) and \
             `git branch -d <branch>`, which refuses a squash-merged branch: use `-D` only \
             after verifying the merge"
        ))
    })?;
    let state = match local_state {
        Some(dir) => dir.to_path_buf(),
        None => cadence_agent::client::state_dir()?,
    };
    cadence_ops::local_assignment::finish_guidance::release(&coord, issue, worktree, &state)
}

pub(super) fn run(
    target: &RemoteTarget,
    action: &LocalAgentAction,
    wake_timeout: u64,
    local_state: Option<PathBuf>,
) -> Result<i32> {
    // These explicit hosted reads/writes need neither a coordinator ledger nor
    // a running daemon. BoardHttp retains saved-login renewal and identity pins.
    match action {
        LocalAgentAction::Directory { after_id } => {
            return finish(&cadence_ops::local_assignment::notifications::directory(
                target,
                after_id.as_deref(),
            )?);
        }
        LocalAgentAction::Notify {
            agent_id,
            operation_id,
            text,
            issues,
            wiki,
        } => {
            let value = cadence_ops::local_assignment::notifications::notify(
                target,
                agent_id,
                operation_id,
                text,
                issues,
                wiki,
            )?;
            print_json(&value);
            return Ok(match value["status"].as_str() {
                Some("stored") => 0,
                Some("refused") => 5,
                _ => 1,
            });
        }
        _ => {}
    }
    let mut coord = coordinator(target)?;
    let value = match action {
        LocalAgentAction::Directory { .. } | LocalAgentAction::Notify { .. } => {
            unreachable!("handled before opening the coordinator")
        }
        LocalAgentAction::Connect {
            repo,
            name,
            alias,
            fyi_only,
            allow_spawn,
            spawn_repos,
            harnesses,
            max_concurrent,
        } => {
            let state = local_state
                .clone()
                .map(Ok)
                .unwrap_or_else(cadence_agent::client::state_dir)?;
            ensure_report_driver(&state);
            let alias = alias
                .clone()
                .or(coord.configured_alias()?)
                .ok_or_else(|| Error::usage("connect requires --alias <explicit local agent>"))?;
            let mut parsed_repos: Vec<Value> = Vec::new();
            for raw in spawn_repos {
                let (repo_name, repo_path) = match raw.split_once('=') {
                    Some((k, v)) if !k.trim().is_empty() && !v.trim().is_empty() => {
                        (k.trim().to_string(), PathBuf::from(v.trim()))
                    }
                    None => {
                        let p = PathBuf::from(raw.trim());
                        let derived = p
                            .file_name()
                            .and_then(|s| s.to_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .ok_or_else(|| {
                                Error::usage(format!(
                                    "could not derive a logical repo name from '{raw}'; pass --spawn-repo <name>=<path>"
                                ))
                            })?
                            .to_string();
                        (derived, p)
                    }
                    Some(_) => {
                        return Err(Error::usage(format!(
                            "invalid --spawn-repo '{raw}'; expected <name>=<path> or <path>"
                        )))
                    }
                };
                parsed_repos.push(json!({ "name": repo_name, "path": repo_path }));
            }
            if *allow_spawn && parsed_repos.is_empty() {
                if let Some(repo_path) = repo.as_ref() {
                    let derived = repo_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            Error::usage("could not derive a logical repo name from --repo; pass --spawn-repo <name>=<path>")
                        })?;
                    parsed_repos.push(json!({ "name": derived, "path": repo_path }));
                } else {
                    return Err(Error::usage(
                        "--allow-spawn requires at least one --spawn-repo <name>=<path> (or --repo)",
                    ));
                }
            }
            let mut connect_params = json!({
                "org": target.org, "organization_id": target.org_id, "endpoint": target.endpoint,
                "alias": alias, "repo": repo, "name": name, "fyi_only": fyi_only,
            });
            if *allow_spawn {
                connect_params["allow_spawn"] = json!(true);
                connect_params["spawn_repos"] = json!(parsed_repos);
                if !harnesses.is_empty() {
                    connect_params["harnesses"] = json!(harnesses);
                }
                if let Some(cap) = max_concurrent {
                    connect_params["max_concurrent"] = json!(cap);
                }
            }
            cadence_agent::client::rpc_timeout(
                &state,
                "hosted_local_agent_connect",
                connect_params,
                std::time::Duration::from_secs(30),
            )?
        }
        LocalAgentAction::Watch => {
            let state = local_state
                .clone()
                .map(Ok)
                .unwrap_or_else(cadence_agent::client::state_dir)?;
            ensure_report_driver(&state);
            let mut previous: Option<Value> = None;
            loop {
                let value = cadence_agent::client::rpc_timeout(
                    &state,
                    "hosted_local_agent_observe",
                    json!({
                        "organization_id": target.org_id,
                        "after": previous.as_ref().and_then(|value| value["cursor"].as_u64()),
                        "wait": previous.is_some(),
                    }),
                    std::time::Duration::from_secs(35),
                )?;
                if previous.as_ref() != Some(&value) {
                    if !cadence_agent::output::stream_json(&value) {
                        return Ok(0);
                    }
                    previous = Some(value);
                }
            }
        }
        LocalAgentAction::Disconnect => {
            let state = local_state
                .clone()
                .map(Ok)
                .unwrap_or_else(cadence_agent::client::state_dir)?;
            ensure_report_driver(&state);
            let value = cadence_agent::client::rpc(
                &state,
                "hosted_local_agent_disconnect",
                json!({"organization_id": target.org_id}),
            )?;
            coord.disconnect()?;
            value
        }
        LocalAgentAction::Status => {
            let mut value = coord.status()?;
            let state = local_state
                .clone()
                .map(Ok)
                .unwrap_or_else(cadence_agent::client::state_dir)?;
            value["inbox"] =
                cadence_ops::local_assignment::events::observe(&state, &target.org_id, false)?;
            value
        }
        LocalAgentAction::Inbox { clear } => {
            let state = local_state
                .clone()
                .map(Ok)
                .unwrap_or_else(cadence_agent::client::state_dir)?;
            // Observation/clear never authorizes starting actors or pickup.
            // A stopped daemon is reported by the observer RPC unchanged.
            cadence_agent::client::rpc(
                &state,
                "hosted_local_agent_observe",
                json!({"organization_id": target.org_id, "clear": clear}),
            )?
        }
        LocalAgentAction::Report {
            assignment,
            state,
            text,
            head,
            artifact,
        } => {
            let value = coord.report_with_artifact(
                assignment,
                state,
                text.as_deref(),
                head.as_deref(),
                artifact.as_deref(),
                |issue, reference| verify_artifact(target, issue, reference, wake_timeout),
            )?;
            if *state == "result" {
                // The assignment ends here; the ticket does not move on its own.
                // Say the next step instead of leaving the session to infer it.
                cadence_agent::output::eprint_line(
                    "cadence: assignment complete — close the ticket with \
                     `cadence issue set <ID> status=done` once the work is accepted",
                );
            }
            value
        }
        LocalAgentAction::Reassign {
            assignment,
            to,
            cancel,
            release_lane,
        } => {
            if *release_lane && (!*cancel || to.is_some()) {
                return Err(Error::usage(
                    "--release-lane requires --cancel and cannot be used with --to",
                ));
            }
            let state = if *release_lane {
                Some(
                    local_state
                        .clone()
                        .map(Ok)
                        .unwrap_or_else(cadence_agent::client::state_dir)?,
                )
            } else {
                None
            };
            let cancelled = coord.reassign(assignment, to.as_deref(), *cancel)?;
            if let Some(state) = state {
                let released = cadence_ops::local_assignment::finish_guidance::release_cancelled(
                    &coord, assignment, &state,
                )
                .map_err(|error| Error::unknown(format!(
                    "Assignment {assignment} was cancelled; cancellation does not stop the actor. \
                     Guarded lane release did not report success: {error}. Inspect the lane before \
                     retrying; if it still exists and the refusal is resolved, run \
                     `cadence --org {} issue finish <issue-id>` for this assignment's recorded issue. Do not repeat cancellation.",
                    target.org
                )))?;
                json!({ "assignment": cancelled, "release": released })
            } else {
                cancelled
            }
        }
        LocalAgentAction::ReconcileRelease { assignment } => {
            cadence_ops::local_assignment::finish_guidance::reconcile_absent_guard(
                &coord, assignment,
            )?
        }
        LocalAgentAction::Tool { lane } => coord.authorize_tool(lane)?,
    };
    finish(&value)
}

fn verify_artifact(
    target: &RemoteTarget,
    issue: &str,
    reference: &str,
    wake_timeout: u64,
) -> Result<()> {
    if !reference
        .strip_prefix("hosted:")
        .is_some_and(cadence_agent::issue::model::valid_artifact_name)
    {
        return Err(Error::rejected(
            "invalid hosted artifact reference; no result was sent",
        ));
    }
    let mut args = serde_json::Map::new();
    args.insert("id".into(), json!(issue));
    let answer = cadence_agent::remote_cli::call_verb(
        target,
        "issue_show",
        args,
        std::time::Instant::now() + std::time::Duration::from_secs(wake_timeout),
        wake_timeout,
        cadence_agent::output::eprint_line,
    )?;
    let bad =
        || Error::rejected("the exact artifact is not visible on this issue; no result was sent");
    let cadence_agent::remote_cli::RemoteAnswer::Ok(body) = answer else {
        return Err(bad());
    };
    if !body
        .get("id")
        .and_then(Value::as_str)
        .is_some_and(|id| id.eq_ignore_ascii_case(issue))
        || !body
            .get("artifacts")
            .and_then(Value::as_array)
            .is_some_and(|artifacts| {
                artifacts.iter().any(|artifact| {
                    artifact.get("name").and_then(Value::as_str) == Some(reference)
                        && artifact.get("size").and_then(Value::as_u64).is_some()
                })
            })
    {
        return Err(bad());
    }
    Ok(())
}

pub(super) fn dispatch(
    target: &RemoteTarget,
    issue: &str,
    to: &str,
    profile: Option<&str>,
) -> Result<i32> {
    finish(&coordinator(target)?.dispatch(issue, Some(to), profile)?)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn start(
    target: &RemoteTarget,
    id: &str,
    repo: Option<&Path>,
    name: Option<&str>,
    profile: Option<&str>,
    base: Option<&str>,
    kind: Option<&str>,
    wake_timeout: u64,
    local_state: Option<PathBuf>,
) -> Result<i32> {
    if let Some(kind) = kind {
        if repo.is_some() || name.is_some() || base.is_some() {
            return Err(Error::usage(
                "--kind cannot be combined with --repo, --name, or --base; nothing was sent",
            ));
        }
        let profile =
            profile.ok_or_else(|| Error::usage("--kind requires --profile; nothing was sent"))?;
        return finish(&coordinator(target)?.start_repo_free(id, profile, kind)?);
    }
    let Some(repo) = repo else {
        return Err(Error::usage(
            "hosted issue start requires --repo <local git checkout>; nothing was sent",
        ));
    };
    if let Some(profile) = profile {
        // CAD-1964: the caller is the actor, so this claims under the
        // profile's session id and opens the lane without a local alias,
        // a daemon handoff or any other waiting assignment.
        return finish(&coordinator(target)?.start_session(id, repo, name, profile, base)?);
    }
    if base.is_some() {
        return Err(Error::usage(
            "hosted issue start accepts --base only with --profile; the alias path uses the              project's own base. Nothing was sent",
        ));
    }
    let mut deliver =
        |kickoff: &Kickoff| deliver_kickoff(target, local_state.clone(), kickoff, wake_timeout);
    let value = coordinator(target)?.start_here(id, repo, name, &mut deliver)?;
    if let Some(dir) = local_state.or_else(|| cadence_agent::client::state_dir().ok()) {
        ensure_report_driver(&dir);
    }
    finish(&value)
}

fn ensure_report_driver(state: &Path) {
    if cadence_agent::client::rpc_timeout(
        state,
        "health",
        json!({}),
        std::time::Duration::from_millis(200),
    )
    .is_ok()
    {
        return;
    }
    let _ = cadence_agent::client::daemon_start(state);
}

fn finish(value: &Value) -> Result<i32> {
    print_json(value);
    if value
        .get("refused")
        .and_then(Value::as_array)
        .is_some_and(|rows| !rows.is_empty())
    {
        return Ok(5);
    }
    Ok(0)
}

#[cfg(test)]
mod context_snapshots {
    use super::*;

    #[test]
    fn a_new_generation_cannot_overwrite_an_older_actor_context() {
        let dir = tempfile::tempdir().expect("state");
        let mut kickoff = Kickoff {
            alias: "worker",
            issue_id: "CAD1460",
            assignment_id: "hla_00000000000000000000000000000001",
            worktree: "/tmp/cad1460-work",
            message_id: "0123456789abcdef0123456789abcdef",
            claim_id: "hlc_00000000000000000000000000000001",
            generation: 1,
            organization_id: "ws_cad1460",
            audience: "https://board.test",
            subject_id: None,
            issuer: None,
            profile_id: None,
            action: "dispatch",
            note: None,
            review: None,
            task_bundle: None,
        };
        let first = write_note(dir.path(), &kickoff, &json!({"issue": "original work"}))
            .expect("first context");
        let original = fs::read(&first).expect("original snapshot");
        kickoff.message_id = "abcdef0123456789abcdef0123456789";
        kickoff.claim_id = "hlc_00000000000000000000000000000002";
        kickoff.generation = 2;
        let second = write_note(dir.path(), &kickoff, &json!({"issue": "reassigned work"}))
            .expect("replacement context");
        assert_ne!(first, second);
        assert_eq!(fs::read(first).expect("older actor context"), original);
    }

    #[test]
    fn redaction_preserves_org_selectors_but_hides_complete_credentials() {
        let credential = format!("hct_{}", "a".repeat(43));
        let redacted = redact_secrets(format!(
            "org=hct_company\ncredential={credential}\nwiki=global/hct_notes.md"
        ));
        assert!(redacted.contains("org=hct_company\n"));
        assert!(redacted.contains("wiki=global/hct_notes.md"));
        assert!(!redacted.contains(&credential));
    }
}

// Independently authored CAD-2009 consumer acceptance; do not weaken.
#[cfg(all(test, unix))]
mod cad2009_notify_acceptance {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::process::{Command, Stdio};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    const AGENT: &str = "lag_00000000-0000-4000-8000-000000000003";
    const NOTICE: &str = "lan_00000000-0000-4000-8000-000000000004";
    const OP: &str = "independent-notify-operation";
    const CHILD: &str = "CAD2009_NOTIFY_ACCEPTANCE_CHILD";
    const TEST: &str = "cad2009_notify_consumer_preserves_uncertainty_and_identical_key_recovery";

    fn action() -> LocalAgentAction {
        LocalAgentAction::Notify {
            agent_id: AGENT.into(),
            operation_id: OP.into(),
            text: "Independent FYI only".into(),
            issues: vec!["SYN-1".into()],
            wiki: vec!["global/synthetic".into()],
        }
    }

    fn target(endpoint: String) -> RemoteTarget {
        RemoteTarget {
            org: "synthetic".into(),
            org_id: "ws_synthetic".into(),
            endpoint,
            identity: None,
        }
    }

    fn child(case: &str) {
        // Parent supplies a fresh private HOME/XDG_CONFIG_HOME in this child
        // only. No global environment changes can race another acceptance.
        let config = PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap());
        let auth = config.join("cadence/remote-auth");
        fs::create_dir_all(&auth).unwrap();
        fs::set_permissions(&auth, fs::Permissions::from_mode(0o700)).unwrap();
        if case == "predispatch" {
            let outcome = run(&target("http://127.0.0.1:1".into()), &action(), 1, None);
            // No credential file exists, so no HTTP can be attempted. A local
            // refusal must not become an `unknown` successful JSON answer.
            match outcome {
                Err(error) => {
                    assert_eq!(error.kind(), "rejected");
                    std::process::exit(cadence_agent::error::exit_code_for_kind(error.kind()));
                }
                Ok(code) => std::process::exit(code),
            }
        }

        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", server.server_addr());
        let expires = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 3600;
        let credential = json!({
            "version": "hosted-cadence-auth.v1", "organization_id": "ws_synthetic",
            "organization_slug": "synthetic", "audience": endpoint,
            "issuer": "https://issuer.board.localhost", "subject_id": "user_sender",
            "capabilities": ["cli.read", "cli.write"],
            "access_token": format!("hct_{}", "a".repeat(43)), "expires_at": expires
        });
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(auth.join("cli-synthetic.json"))
            .unwrap();
        file.write_all(&serde_json::to_vec(&credential).unwrap())
            .unwrap();
        drop(file);
        let case_owned = case.to_owned();
        let worker = std::thread::spawn(move || {
            let count = if case_owned == "reconcile" { 2 } else { 1 };
            let mut requests = Vec::new();
            for index in 0..count {
                let mut req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .expect("bounded notify dispatch");
                assert_eq!(req.method().as_str(), "POST");
                assert_eq!(
                    req.url(),
                    format!("/__platform/hosted-cadence/ws_synthetic/local-agents/{AGENT}/notify")
                );
                let mut bytes = Vec::new();
                req.as_reader()
                    .take(32_769)
                    .read_to_end(&mut bytes)
                    .unwrap();
                assert!(bytes.len() <= 32_768);
                let body: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(
                    body,
                    json!({"version": "hosted-cadence-agent-directory.v1",
                    "operation_id": OP, "kind": "fyi", "text": "Independent FYI only",
                    "references": [{"kind": "issue", "id": "SYN-1"}, {"kind": "wiki", "id": "global/synthetic"}]})
                );
                requests.push(body);
                let receipt = json!({"version": "hosted-cadence-agent-directory.v1",
                    "operation_id": OP, "notice_id": NOTICE, "agent_id": AGENT,
                    "kind": "fyi", "status": "stored"});
                let (status, body) = if index == 1 || case_owned == "stored" {
                    // One persisted receipt, returned unchanged for the explicit
                    // same-member/agent/content/key recovery. Not a second notice.
                    (200, receipt)
                } else {
                    // Producer rechecks humanActor after commitLocalEvents;
                    // these exact unproved authorization envelopes can follow it.
                    (401, json!({"ok": false, "code": "unauthorized"}))
                };
                req.respond(
                    tiny_http::Response::from_string(body.to_string()).with_status_code(status),
                )
                .unwrap();
            }
            // Completion is event-driven: notify returned before this probe.
            // An automatic replay would have occupied the next expected request
            // or be pending here, rather than being silently accepted.
            (server, requests)
        });
        let target = target(endpoint);
        let first = run(&target, &action(), 1, None);
        let second = if case == "reconcile" {
            Some(run(&target, &action(), 1, None))
        } else {
            None
        };
        let (server, requests) = worker.join().unwrap();
        assert!(
            server.try_recv().unwrap().is_none(),
            "unexpected automatic replay"
        );
        assert_eq!(requests.len(), if case == "reconcile" { 2 } else { 1 });
        if case == "reconcile" {
            assert_eq!(
                requests[0], requests[1],
                "recovery must not replace the operation id or content"
            );
            assert_eq!(second.unwrap().unwrap(), 0);
        }
        let code = match first {
            Ok(code) => code,
            Err(error) => cadence_agent::error::exit_code_for_kind(error.kind()),
        };
        std::process::exit(code);
    }

    #[test]
    fn cad2009_notify_consumer_preserves_uncertainty_and_identical_key_recovery() {
        if let Ok(case) = std::env::var(CHILD) {
            child(&case);
            return;
        }
        for (case, expected_exit) in [
            ("predispatch", 3),
            ("unknown", 1),
            ("stored", 0),
            ("reconcile", 1),
        ] {
            let home = tempfile::tempdir().unwrap();
            let output = Command::new(std::env::current_exe().unwrap())
                .args([TEST, "--nocapture", "--test-threads=1"])
                .env_clear()
                .env(CHILD, case)
                .env("HOME", home.path())
                .env("XDG_CONFIG_HOME", home.path().join("config"))
                .env("XDG_STATE_HOME", home.path().join("state"))
                .env("PATH", "/usr/bin:/bin")
                .current_dir(home.path())
                .stdin(Stdio::null())
                .output()
                .unwrap();
            let stdout = String::from_utf8(output.stdout).unwrap();
            let stderr = String::from_utf8(output.stderr).unwrap();
            // libtest adds a prefix; deserialize real print_json documents from
            // the first opening brace, not test-authored echoed expected output.
            let values: Vec<Value> = stdout
                .find('{')
                .map(|offset| {
                    serde_json::Deserializer::from_str(&stdout[offset..])
                        .into_iter::<Value>()
                        .collect::<std::result::Result<Vec<_>, _>>()
                        .unwrap()
                })
                .unwrap_or_default();
            assert_eq!(
                output.status.code(),
                Some(expected_exit),
                "{case}: stdout={stdout}; stderr={stderr}"
            );
            if case == "predispatch" {
                assert!(
                    !values.iter().any(|value| value["status"] == "unknown"),
                    "proven credential refusal was masked"
                );
            } else {
                assert_eq!(values.len(), if case == "reconcile" { 2 } else { 1 });
                assert_eq!(
                    values[0]["status"],
                    if case == "stored" {
                        "stored"
                    } else {
                        "unknown"
                    }
                );
                if case != "stored" {
                    assert_eq!(values[0]["operation_id"], OP);
                    assert_eq!(values[0]["agent_id"], AGENT);
                    let guidance = values[0]["retry"]
                        .as_str()
                        .expect("same-operation-id recovery guidance");
                    for pin in [
                        "same workspace",
                        "member",
                        "agent",
                        "--operation-id",
                        "text",
                        "references",
                    ] {
                        assert!(guidance.contains(pin), "recovery lost {pin}: {guidance}");
                    }
                    assert!(
                        guidance.contains("does not mean delivered"),
                        "FYI storage is not execution"
                    );
                }
                if case == "reconcile" {
                    assert_eq!(values[1]["status"], "stored");
                    assert_eq!(values[1]["notice_id"], NOTICE);
                }
            }
        }
    }
}
