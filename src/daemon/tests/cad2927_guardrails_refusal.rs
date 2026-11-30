//! CAD-2927 independent acceptance tests for personal-assistant guardrails.
//!
//! Authored strictly from the CAD-2927 acceptance criteria:
//! 1. `bootstrap_files::Profile::parse` runs `crate::secret::guard` on `name`,
//!    `tone`, `preferences`, and `user_name` (in addition to `soul`), refusing
//!    secret-shaped values before any write while accepting clean values.
//! 2. `rpc_assistant_context_update` (and `assistant_memory::update_soul` /
//!    `write_topic`) computes `line_diff`, persists `added`/`removed` in
//!    `.memory-history.jsonl`, returns them, and writes non-empty
//!    `added_preview` / `removed_preview` onto the `context_receipt` thread
//!    entry on a live interactive member turn.
//! 3. `assistant_memory_tidy::validate_and_apply_tidy_ops` mechanically refuses
//!    `TidyOp::Archive` and `TidyOp::MoveToTopic` on lines matching
//!    `is_explicit_rule_or_decision`, leaving `MEMORY.md`, `memory/`,
//!    `.memory-history.jsonl`, and `.memory-readd-guard.jsonl` untouched, and
//!    stamps ` · from: tidy_up` on `TidyOp::Add` bullets (while ordinary stale
//!    lines still archive/move cleanly).

use crate::board_identity;
use crate::daemon::assistant_memory::{self, HistoryEntry};
use crate::daemon::assistant_memory_tidy::{
    is_explicit_rule_or_decision, numbered_memory_lines, validate_and_apply_tidy_ops, TidyOp,
};
use crate::daemon::bootstrap_files::{self, Profile};
use crate::daemon::{ServeOptions, Shared};
use crate::delegation::sha256_hex;
use crate::issue::Pm;
use crate::store::{MemberAuthority, NewAgent, Sender, KIND_CONTEXT_RECEIPT};
use crate::test_seam::{scoped, Asserted};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

fn dynamic_ghp_secret() -> String {
    format!("ghp_{}", "A1b2C3d4E5".repeat(4).get(..36).unwrap())
}

fn dynamic_aws_secret() -> String {
    ["AK", "IA", &"A2B3C4D5".repeat(2)].concat()
}

fn snapshot_tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let rel = path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                out.insert(format!("dir:{rel}/"), Vec::new());
                walk(base, &path, out);
            } else {
                out.insert(rel, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

#[test]
fn cad2927_profile_parse_runs_secret_guard_on_all_text_fields() {
    let dir = tempfile::Builder::new()
        .prefix("c2927-prof")
        .tempdir()
        .unwrap();
    bootstrap_files::seed_for(dir.path(), false, None).unwrap();
    let baseline = snapshot_tree(dir.path());

    let ghp = dynamic_ghp_secret();
    let aws = dynamic_aws_secret();

    for field in ["name", "tone", "preferences", "user_name", "soul"] {
        for secret in [&ghp, &aws] {
            let mut obj = Map::new();
            obj.insert(
                field.to_string(),
                Value::String(format!("Prefix {secret} suffix")),
            );
            let err = Profile::parse(&obj)
                .expect_err(&format!(
                    "Profile::parse must refuse secret-shaped value in '{field}'"
                ))
                .to_string();
            assert!(
                err.contains("secret") || err.contains("detected"),
                "expected secret refusal for '{field}', got: {err}"
            );
        }
    }

    // Parse-then-write guard: a failing parse must happen before any disk write.
    let mut bad_batch = Map::new();
    bad_batch.insert("name".into(), Value::String("Atlas".into()));
    bad_batch.insert("preferences".into(), Value::String(format!("token={ghp}")));
    let batch_res =
        Profile::parse(&bad_batch).and_then(|p| bootstrap_files::write_profile(dir.path(), &p));
    assert!(
        batch_res.is_err(),
        "secret in preferences must refuse before writing name"
    );
    assert_eq!(
        snapshot_tree(dir.path()),
        baseline,
        "refused Profile::parse mutated bootstrap files on disk"
    );

    // Positive control: clean values across all fields parse and write cleanly.
    let mut clean = Map::new();
    clean.insert("name".into(), Value::String("Atlas".into()));
    clean.insert("tone".into(), Value::String("crisp and direct".into()));
    clean.insert(
        "preferences".into(),
        Value::String("Use UTC timestamps in digests".into()),
    );
    clean.insert("user_name".into(), Value::String("Alex".into()));
    clean.insert(
        "soul".into(),
        Value::String("## Working Style\n- Keep summaries concise.\n".into()),
    );
    clean.insert("look".into(), Value::String("builder".into()));

    let parsed = Profile::parse(&clean).expect("clean Profile::parse must succeed");
    assert_eq!(parsed.name.as_deref(), Some("Atlas"));
    assert_eq!(parsed.tone.as_deref(), Some("crisp and direct"));
    assert_eq!(
        parsed.preferences.as_deref(),
        Some("Use UTC timestamps in digests")
    );
    assert_eq!(parsed.user_name.as_deref(), Some("Alex"));
    assert!(parsed
        .soul
        .as_deref()
        .is_some_and(|s| s.contains("Keep summaries concise.")));
    assert_eq!(parsed.look.as_deref(), Some("builder"));

    bootstrap_files::write_profile(dir.path(), &parsed)
        .expect("writing clean parsed profile should succeed");
    let identity = bootstrap_files::read_identity(dir.path()).unwrap();
    assert_eq!(identity.name.as_deref(), Some("Atlas"));
    assert_eq!(identity.tone.as_deref(), Some("crisp and direct"));
}

struct LoopbackRevalidate {
    port: u16,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl LoopbackRevalidate {
    fn start() -> Self {
        let server = tiny_http::Server::http(("127.0.0.1", 0)).expect("bind loopback server");
        let port = match server.server_addr() {
            tiny_http::ListenAddr::IP(a) => a.port(),
            _ => panic!("unexpected server addr"),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let handle = std::thread::spawn(move || {
            for mut req in server.incoming_requests() {
                if stop_thread.load(Ordering::SeqCst) {
                    let _ = req.respond(tiny_http::Response::empty(200));
                    break;
                }
                let path = req.url().split('?').next().unwrap_or("/").to_string();
                let mut body = Vec::new();
                let _ = req.as_reader().take(64 * 1024).read_to_end(&mut body);
                let resp_body = if path == "/__platform/assistant/revalidate" {
                    json!({"allow": true}).to_string()
                } else {
                    json!({"ok": false}).to_string()
                };
                let status = if path == "/__platform/assistant/revalidate" {
                    200
                } else {
                    404
                };
                let resp = tiny_http::Response::from_string(resp_body)
                    .with_status_code(tiny_http::StatusCode(status))
                    .with_header(
                        tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap(),
                    );
                let _ = req.respond(resp);
            }
        });
        Self {
            port,
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for LoopbackRevalidate {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", self.port)) {
            let _ = stream.write_all(
                b"GET /__shutdown HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            );
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn load_history_entries(root: &Path) -> Vec<HistoryEntry> {
    let raw = std::fs::read_to_string(root.join(".memory-history.jsonl"))
        .expect(".memory-history.jsonl missing");
    raw.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<HistoryEntry>(l).expect("valid HistoryEntry line"))
        .collect()
}

fn json_str_vec(v: &Value) -> Vec<String> {
    v.as_array()
        .expect("expected JSON array")
        .iter()
        .map(|item| item.as_str().expect("expected JSON string").to_string())
        .collect()
}

#[test]
fn cad2927_context_update_records_line_diff_history_and_receipt_previews() {
    let dir = tempfile::Builder::new()
        .prefix("c2927-ctx")
        .tempdir()
        .unwrap();
    let pm = dir.path().join("pm");
    Pm::init(&pm).unwrap();
    let opts = ServeOptions {
        test_seam: true,
        ..Default::default()
    };
    opts.provider_env
        .set("CADENCE_PM_DIR", pm.to_str().unwrap());
    let shared = Shared::new(dir.path(), &opts).unwrap();

    let srv = LoopbackRevalidate::start();
    let host = format!("localhost:{}", srv.port);
    let org = "org-cad2927";
    let sub = "sub-cad2927";
    let alias = "assist-cad2927";
    let assistant_id = "asst-cad2927";

    board_identity::write_config(
        dir.path(),
        &board_identity::Config {
            host,
            issuer: format!("http://localhost:{}", srv.port),
            company: org.to_string(),
        },
    )
    .unwrap();

    let cwd = shared.assistant_principal_cwd(org, sub);
    std::fs::create_dir_all(&cwd).unwrap();
    bootstrap_files::seed_for(&cwd, false, None).unwrap();

    shared
        .store
        .assistant_bind(org, sub, assistant_id, alias, Some("rev-1"))
        .unwrap();
    shared
        .store
        .register_agent(&NewAgent {
            alias,
            provider: "pi",
            endpoint_kind: "managed",
            role: "worker",
            cwd: cwd.to_str().unwrap(),
            sandbox: "workspace-write",
            instructions: None,
            params: None,
            team_role: None,
            model_policy: None,
        })
        .unwrap();
    let conv_id = shared.store.ensure_thread(alias).unwrap().id;
    shared
        .store
        .assistant_set_conversation(org, sub, &conv_id)
        .unwrap();

    // Start a live interactive verified-member turn.
    let msg_id = "msg-cad2927-interactive-1";
    shared
        .store
        .enqueue_sent(
            alias,
            "Update my soul and roadmap topic",
            None,
            msg_id,
            &format!("member-{sub}"),
            None,
            &Sender::VerifiedMember(MemberAuthority {
                org: org.to_string(),
                sub: sub.to_string(),
                assistant_id: assistant_id.to_string(),
                credential_id: "cred-cad2927".to_string(),
            }),
        )
        .unwrap();
    shared.store.mark_running(msg_id, "tok-cad2927").unwrap();

    let pid = std::process::id();

    // Seed baseline SOUL.md and memory/roadmap.md so the next updates produce both added and removed lines.
    scoped(Asserted::Agent(alias.into()), || {
        shared.dispatch(
            "assistant_context_update",
            &json!({
                "op": "update_soul",
                "soul": "## Norms\n- Keep replies brief.\n- Old rule to replace.\n",
                "tone": "calm"
            }),
            pid,
        )
    })
    .expect("baseline update_soul failed");

    scoped(Asserted::Agent(alias.into()), || {
        shared.dispatch(
            "assistant_context_update",
            &json!({
                "op": "write_topic",
                "topic": "roadmap",
                "content": "# Roadmap\n- Shared anchor\n- Legacy Q1 target\n"
            }),
            pid,
        )
    })
    .expect("baseline write_topic failed");

    // 1. Live update_soul via rpc_assistant_context_update.
    let soul_res = scoped(Asserted::Agent(alias.into()), || {
        shared.dispatch(
            "assistant_context_update",
            &json!({
                "op": "update_soul",
                "soul": "## Norms\n- Keep replies brief.\n- New rule with examples.\n",
                "tone": "crisp"
            }),
            pid,
        )
    })
    .expect("live update_soul failed");

    let soul_hid = soul_res["history_id"]
        .as_str()
        .expect("update_soul missing history_id");
    let soul_added = json_str_vec(&soul_res["added"]);
    let soul_removed = json_str_vec(&soul_res["removed"]);
    assert!(
        soul_added
            .iter()
            .any(|l| l.contains("New rule with examples.")),
        "update_soul returned added missing new line: {soul_added:?}"
    );
    assert!(
        soul_removed
            .iter()
            .any(|l| l.contains("Old rule to replace.")),
        "update_soul returned removed missing old line: {soul_removed:?}"
    );

    // 2. Live write_topic via rpc_assistant_context_update.
    let topic_res = scoped(Asserted::Agent(alias.into()), || {
        shared.dispatch(
            "assistant_context_update",
            &json!({
                "op": "write_topic",
                "topic": "roadmap",
                "content": "# Roadmap\n- Shared anchor\n- Fresh Q2 milestone\n"
            }),
            pid,
        )
    })
    .expect("live write_topic failed");

    let topic_hid = topic_res["history_id"]
        .as_str()
        .expect("write_topic missing history_id");
    let topic_added = json_str_vec(&topic_res["added"]);
    let topic_removed = json_str_vec(&topic_res["removed"]);
    assert_eq!(topic_added, vec!["- Fresh Q2 milestone"]);
    assert_eq!(topic_removed, vec!["- Legacy Q1 target"]);

    // Verify .memory-history.jsonl persisted added/removed for both operations.
    let history = load_history_entries(&cwd);
    let soul_hist = history
        .iter()
        .find(|h| h.id == soul_hid)
        .expect("soul history entry missing in .memory-history.jsonl");
    assert_eq!(soul_hist.op, "update_soul");
    assert_eq!(soul_hist.target, "SOUL.md");
    assert_eq!(soul_hist.added, soul_added);
    assert_eq!(soul_hist.removed, soul_removed);

    let topic_hist = history
        .iter()
        .find(|h| h.id == topic_hid)
        .expect("topic history entry missing in .memory-history.jsonl");
    assert_eq!(topic_hist.op, "write_topic");
    assert_eq!(topic_hist.target, "memory/roadmap.md");
    assert_eq!(topic_hist.added, topic_added);
    assert_eq!(topic_hist.removed, topic_removed);

    // Verify KIND_CONTEXT_RECEIPT entries in the thread store carry non-empty added_preview & removed_preview.
    let (entries, _) = shared
        .store
        .member_thread_entries_before(&conv_id, None, 50)
        .unwrap();
    let receipts: Vec<_> = entries
        .iter()
        .filter(|e| e.kind == KIND_CONTEXT_RECEIPT)
        .collect();

    let soul_receipt = receipts
        .iter()
        .find(|e| {
            e.payload
                .as_ref()
                .and_then(|p| p.get("history_id"))
                .and_then(Value::as_str)
                == Some(soul_hid)
        })
        .expect("missing KIND_CONTEXT_RECEIPT for update_soul");
    let soul_payload = soul_receipt.payload.as_ref().unwrap();
    assert_eq!(soul_payload["op"], "update_soul");
    assert_eq!(soul_payload["target"], "SOUL.md");
    assert!(
        !json_str_vec(&soul_payload["added_preview"]).is_empty(),
        "update_soul receipt added_preview must be non-empty: {soul_payload}"
    );
    assert!(
        !json_str_vec(&soul_payload["removed_preview"]).is_empty(),
        "update_soul receipt removed_preview must be non-empty: {soul_payload}"
    );

    let topic_receipt = receipts
        .iter()
        .find(|e| {
            e.payload
                .as_ref()
                .and_then(|p| p.get("history_id"))
                .and_then(Value::as_str)
                == Some(topic_hid)
        })
        .expect("missing KIND_CONTEXT_RECEIPT for write_topic");
    let topic_payload = topic_receipt.payload.as_ref().unwrap();
    assert_eq!(topic_payload["op"], "write_topic");
    assert_eq!(topic_payload["target"], "memory/roadmap.md");
    assert_eq!(
        json_str_vec(&topic_payload["added_preview"]),
        vec!["- Fresh Q2 milestone"]
    );
    assert_eq!(
        json_str_vec(&topic_payload["removed_preview"]),
        vec!["- Legacy Q1 target"]
    );

    // Direct module entrypoint check for assistant_memory::update_soul / write_topic.
    let direct_dir = tempfile::Builder::new()
        .prefix("c2927-direct")
        .tempdir()
        .unwrap();
    bootstrap_files::seed_for(direct_dir.path(), false, None).unwrap();
    let _ = assistant_memory::update_soul(
        direct_dir.path(),
        "Alpha line\nBeta line\n",
        Some("steady"),
        None,
        alias,
        "turn-1",
    )
    .unwrap();
    let direct_soul = assistant_memory::update_soul(
        direct_dir.path(),
        "Alpha line\nGamma line\n",
        Some("steady"),
        None,
        alias,
        "turn-2",
    )
    .unwrap();
    assert_eq!(json_str_vec(&direct_soul["added"]), vec!["Gamma line"]);
    assert_eq!(json_str_vec(&direct_soul["removed"]), vec!["Beta line"]);

    let _ = assistant_memory::write_topic(
        direct_dir.path(),
        "notes",
        "# Notes\n- Before\n",
        None,
        alias,
        "turn-3",
    )
    .unwrap();
    let direct_topic = assistant_memory::write_topic(
        direct_dir.path(),
        "notes",
        "# Notes\n- After\n",
        None,
        alias,
        "turn-4",
    )
    .unwrap();
    assert_eq!(json_str_vec(&direct_topic["added"]), vec!["- After"]);
    assert_eq!(json_str_vec(&direct_topic["removed"]), vec!["- Before"]);

    let direct_hist = load_history_entries(direct_dir.path());
    assert!(direct_hist.iter().any(|h| {
        h.id == direct_soul["history_id"].as_str().unwrap()
            && h.added == vec!["Gamma line"]
            && h.removed == vec!["Beta line"]
    }));
    assert!(direct_hist.iter().any(|h| {
        h.id == direct_topic["history_id"].as_str().unwrap()
            && h.added == vec!["- After"]
            && h.removed == vec!["- Before"]
    }));
}

#[test]
fn cad2927_tidy_ops_refuse_explicit_rules_and_stamp_tidy_add() {
    let dir = tempfile::Builder::new()
        .prefix("c2927-tidy")
        .tempdir()
        .unwrap();
    bootstrap_files::seed_for(dir.path(), false, None).unwrap();

    // Build MEMORY.md with 3 explicit rules/decisions and 12 ordinary stale bullets
    // (15 bullets total -> archiving/moving 2 ordinary bullets stays under the 20% cap).
    let mut lines = vec![
        "# Memory".to_string(),
        String::new(),
        "- [2026-11-01] Always run migrations on staging before production · from: member"
            .to_string(),
        "- [2026-11-02] Prefer short bullet lists over long paragraphs".to_string(),
        "- [2026-11-03] Decision: keep webhook v1 payload fields stable".to_string(),
    ];
    for i in 1..=12 {
        lines.push(format!(
            "- [2026-10-{i:02}] Checked staging preview build #{i:02}"
        ));
    }
    let initial_memory = format!("{}\n", lines.join("\n"));
    std::fs::write(dir.path().join("MEMORY.md"), &initial_memory).unwrap();
    let expected_sha = sha256_hex(initial_memory.as_bytes());
    let baseline = snapshot_tree(dir.path());

    let numbered = numbered_memory_lines(&initial_memory);
    let rule_refs: Vec<String> = numbered
        .iter()
        .filter(|n| {
            n.text.contains("Always run migrations")
                || n.text.contains("Prefer short bullet")
                || n.text.contains("Decision: keep webhook")
        })
        .map(|n| {
            assert!(
                is_explicit_rule_or_decision(&n.text),
                "expected is_explicit_rule_or_decision=true for: {}",
                n.text
            );
            n.ref_id.clone()
        })
        .collect();
    assert_eq!(rule_refs.len(), 3);

    let stale_refs: Vec<String> = numbered
        .iter()
        .filter(|n| n.text.contains("Checked staging preview build"))
        .map(|n| {
            assert!(
                !is_explicit_rule_or_decision(&n.text),
                "ordinary stale line should not match is_explicit_rule_or_decision: {}",
                n.text
            );
            n.ref_id.clone()
        })
        .collect();
    assert_eq!(stale_refs.len(), 12);

    let now_epoch = 1_760_000_000;

    // 1. Every explicit rule/decision must be refused by both Archive and MoveToTopic,
    //    even when paired with an otherwise valid TidyOp::Add, leaving all files untouched.
    for ref_id in &rule_refs {
        let archive_err = validate_and_apply_tidy_ops(
            dir.path(),
            &expected_sha,
            &[
                TidyOp::Add {
                    fact: "Should not land when batch refuses".to_string(),
                },
                TidyOp::Archive {
                    refs: vec![ref_id.clone()],
                    reason: Some("stale".to_string()),
                },
            ],
            now_epoch,
            "assist-cad2927",
            "tidy-refuse-archive",
        )
        .expect_err("TidyOp::Archive must refuse explicit rule/decision");
        assert!(
            archive_err
                .to_string()
                .contains("explicit user rule or decision"),
            "unexpected archive refusal message: {archive_err}"
        );
        assert_eq!(
            snapshot_tree(dir.path()),
            baseline,
            "refused TidyOp::Archive mutated disk state"
        );
        assert!(!dir.path().join(".memory-history.jsonl").exists());
        assert!(!dir.path().join(".memory-readd-guard.jsonl").exists());

        let move_err = validate_and_apply_tidy_ops(
            dir.path(),
            &expected_sha,
            &[TidyOp::MoveToTopic {
                refs: vec![ref_id.clone()],
                topic: "rules".to_string(),
            }],
            now_epoch,
            "assist-cad2927",
            "tidy-refuse-move",
        )
        .expect_err("TidyOp::MoveToTopic must refuse explicit rule/decision");
        assert!(
            move_err
                .to_string()
                .contains("explicit user rule or decision"),
            "unexpected move_to_topic refusal message: {move_err}"
        );
        assert_eq!(
            snapshot_tree(dir.path()),
            baseline,
            "refused TidyOp::MoveToTopic mutated disk state"
        );
        assert!(!dir.path().join(".memory-history.jsonl").exists());
        assert!(!dir.path().join(".memory-readd-guard.jsonl").exists());
    }

    // 2. Positive control: ordinary stale lines archive & move cleanly, and TidyOp::Add
    //    stamps ` · from: tidy_up` while all explicit rules remain in MEMORY.md.
    let added_fact = "Release cut happens Fridays at 15:00 UTC";
    let ok = validate_and_apply_tidy_ops(
        dir.path(),
        &expected_sha,
        &[
            TidyOp::Archive {
                refs: vec![stale_refs[0].clone()],
                reason: Some("superseded".to_string()),
            },
            TidyOp::MoveToTopic {
                refs: vec![stale_refs[1].clone()],
                topic: "staging-logs".to_string(),
            },
            TidyOp::Add {
                fact: added_fact.to_string(),
            },
        ],
        now_epoch,
        "assist-cad2927",
        "tidy-ok",
    )
    .expect("positive tidy batch should succeed");
    assert_eq!(ok["applied"], true);

    let after_memory = std::fs::read_to_string(dir.path().join("MEMORY.md")).unwrap();
    let stamped_line = after_memory
        .lines()
        .find(|l| l.contains(added_fact))
        .expect("TidyOp::Add bullet missing from MEMORY.md");
    assert!(
        stamped_line.ends_with(" · from: tidy_up"),
        "TidyOp::Add bullet must be stamped with ` · from: tidy_up`: {stamped_line}"
    );
    assert!(after_memory.contains("Always run migrations on staging before production"));
    assert!(after_memory.contains("Prefer short bullet lists over long paragraphs"));
    assert!(after_memory.contains("Decision: keep webhook v1 payload fields stable"));
    assert!(!after_memory.contains("Checked staging preview build #01"));
    assert!(!after_memory.contains("Checked staging preview build #02"));

    let archive_md = std::fs::read_to_string(dir.path().join("memory/archive.md")).unwrap();
    assert!(archive_md.contains("Checked staging preview build #01"));
    let topic_md = std::fs::read_to_string(dir.path().join("memory/staging-logs.md")).unwrap();
    assert!(topic_md.contains("Checked staging preview build #02"));
    assert!(dir.path().join(".memory-history.jsonl").exists());
    assert!(dir.path().join(".memory-readd-guard.jsonl").exists());
}
