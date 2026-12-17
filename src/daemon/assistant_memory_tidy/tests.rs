use super::*;
use crate::daemon::{assistant_memory, bootstrap_files};
use crate::delegation::sha256_hex;
use tempfile::TempDir;

fn setup_root() -> TempDir {
    let dir = TempDir::new().unwrap();
    bootstrap_files::seed(dir.path(), true).unwrap();
    dir
}

fn write_mem(root: &Path, body: &str) -> String {
    let path = root.join("MEMORY.md");
    std::fs::write(&path, body).unwrap();
    sha256_hex(body.as_bytes())
}

#[test]
fn status_sweeper_moves_transient_snapshots_preserves_rules_and_undoes_atomically() {
    let dir = setup_root();
    let initial = "\
# Memory

- 2026-11-20: Always verify staging health before production deploy.
- 2026-11-21: Decision: use pg_advisory_lock for webhook dedupe.
- 2026-11-22: Prefer Traditional Chinese bullets · from: member
- 2026-11-25: Status: waiting on PR #2213 CI checks.
- 2026-10-18: CAD-2830 blocked on approval in merge queue.
- 2026-11-26: Deploy #42 currently in progress and pending smoke run.
";
    let before_sha = write_mem(dir.path(), initial);
    let now = 1_795_680_000; // 2026-11-26 UTC

    let swept = sweep_status_snapshots(dir.path(), now, "assist-u1", "sweep-1").unwrap();
    assert_eq!(swept["swept"], true);
    assert_eq!(swept["moved_count"], 3);
    let hist_id = swept["history_id"].as_str().unwrap().to_string();

    let mem_after = std::fs::read_to_string(dir.path().join("MEMORY.md")).unwrap();
    assert!(mem_after.contains("Always verify staging health"));
    assert!(mem_after.contains("Decision: use pg_advisory_lock"));
    assert!(mem_after.contains("Prefer Traditional Chinese bullets"));
    assert!(!mem_after.contains("waiting on PR #2213"));
    assert!(!mem_after.contains("CAD-2830 blocked"));
    assert!(!mem_after.contains("Deploy #42"));

    let nov_journal =
        std::fs::read_to_string(dir.path().join("memory/journal/2026-11.md")).unwrap();
    assert!(nov_journal.contains("waiting on PR #2213"));
    assert!(nov_journal.contains("Deploy #42"));
    let oct_journal =
        std::fs::read_to_string(dir.path().join("memory/journal/2026-10.md")).unwrap();
    assert!(oct_journal.contains("CAD-2830 blocked"));

    // Second sweep finds nothing left to move.
    let second = sweep_status_snapshots(dir.path(), now, "assist-u1", "sweep-2").unwrap();
    assert_eq!(second["swept"], false);
    assert_eq!(second["moved_count"], 0);

    // 1-click Undo restores MEMORY.md AND removes the newly created journal files cleanly.
    let undid = assistant_memory::undo(dir.path(), &hist_id, "member", "ui").unwrap();
    assert_eq!(undid["sha"], before_sha);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("MEMORY.md")).unwrap(),
        initial
    );
    assert!(!dir.path().join("memory/journal/2026-11.md").exists());
    assert!(!dir.path().join("memory/journal/2026-10.md").exists());
}

#[test]
fn validator_refuses_unsafe_and_overaggressive_tidy_ops_without_touching_disk() {
    let dir = setup_root();
    let initial = "\
# Memory

- 2026-11-01: Default supplier batch size is 500 units.
- 2026-11-02: Weekly report goes out Fridays at 09:00 HKT.
- 2026-11-03: Primary warehouse is Tsuen Wan Bay 4.
- 2026-11-04: Invoice currency defaults to HKD.
- 2026-11-05: Support escalation goes to ops@example.test.
- 2026-11-06: Stale one-off booth check for Oct Expo.
";
    let sha = write_mem(dir.path(), initial);
    let lines = numbered_memory_lines(initial);
    let l3 = lines
        .iter()
        .find(|l| l.text.contains("Tsuen Wan"))
        .unwrap()
        .ref_id
        .clone();
    let l4 = lines
        .iter()
        .find(|l| l.text.contains("HKD"))
        .unwrap()
        .ref_id
        .clone();
    let l6 = lines
        .iter()
        .find(|l| l.text.contains("Oct Expo"))
        .unwrap()
        .ref_id
        .clone();
    let now = 1_795_680_000;

    // 1. Parser rejects malformed JSON, unknown fields, and >6 adds.
    assert!(parse_tidy_ops("not json").is_err());
    assert!(parse_tidy_ops(r#"[{"op":"add","fact":"x","extra":1}]"#).is_err());
    let seven_adds = vec![TidyOp::Add { fact: "x".into() }; TIDY_MAX_ADD_OPS + 1];
    assert!(parse_tidy_ops(&serde_json::to_string(&seven_adds).unwrap()).is_err());
    assert!(validate_and_apply_tidy_ops(dir.path(), &sha, &seven_adds, now, "a", "t").is_err());

    // 2. Hash mismatch, non-existent ref, duplicate ref, reserved topic, secret leak, >20% removal cap.
    let bad_hash = vec![TidyOp::Archive {
        refs: vec!["L3#deadbe".into()],
        reason: None,
    }];
    assert!(validate_and_apply_tidy_ops(dir.path(), &sha, &bad_hash, now, "a", "t").is_err());

    let header_ref = vec![TidyOp::Archive {
        refs: vec![lines[0].ref_id.clone()],
        reason: None,
    }];
    assert!(validate_and_apply_tidy_ops(dir.path(), &sha, &header_ref, now, "a", "t").is_err());

    let dup_ref = vec![
        TidyOp::Archive {
            refs: vec![l6.clone()],
            reason: None,
        },
        TidyOp::MoveToTopic {
            refs: vec![l6.clone()],
            topic: "events".into(),
        },
    ];
    assert!(validate_and_apply_tidy_ops(dir.path(), &sha, &dup_ref, now, "a", "t").is_err());

    let bad_topic = vec![TidyOp::MoveToTopic {
        refs: vec![l6.clone()],
        topic: "archive".into(),
    }];
    assert!(validate_and_apply_tidy_ops(dir.path(), &sha, &bad_topic, now, "a", "t").is_err());

    let synthetic_pat = format!("token is ghp_{}", "A1b2C3d4E5".repeat(4).get(..36).unwrap());
    let secret_add = vec![TidyOp::Add {
        fact: synthetic_pat,
    }];
    assert!(validate_and_apply_tidy_ops(dir.path(), &sha, &secret_add, now, "a", "t").is_err());

    // Under 160 lines, removing 2 of 6 bullets = 33% > 20% cap -> refused.
    let too_many_removed = vec![TidyOp::Archive {
        refs: vec![l3, l4],
        reason: Some("aggressive".into()),
    }];
    assert!(
        validate_and_apply_tidy_ops(dir.path(), &sha, &too_many_removed, now, "a", "t").is_err()
    );

    // Stale SHA refused.
    assert!(validate_and_apply_tidy_ops(
        dir.path(),
        "wrongsha",
        &[TidyOp::Add {
            fact: "New safe fact".into()
        }],
        now,
        "a",
        "t"
    )
    .is_err());

    // >200 resulting lines cap check.
    let mut add_over_cap = Vec::new();
    let mut seed_big = vec!["# Memory".to_string()];
    for i in 1..=198 {
        seed_big.push(format!("- 2026-11-01: Fact row number {i}"));
    }
    let big_body = format!("{}\n", seed_big.join("\n"));
    let big_sha = write_mem(dir.path(), &big_body);
    for i in 1..=5 {
        add_over_cap.push(TidyOp::Add {
            fact: format!("Overflow fact {i}"),
        });
    }
    assert!(
        validate_and_apply_tidy_ops(dir.path(), &big_sha, &add_over_cap, now, "a", "t").is_err()
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("MEMORY.md")).unwrap(),
        big_body
    );
    assert_eq!(
        std::fs::read_dir(dir.path().join("memory"))
            .unwrap()
            .count(),
        0
    );
    assert!(!dir.path().join(".memory-history.jsonl").exists());
    assert!(!dir.path().join(".memory-readd-guard.jsonl").exists());
}

#[test]
fn atomic_tidy_applier_undo_conflict_and_readd_guard_lifecycle() {
    let dir = setup_root();
    let initial = "\
# Memory

- 2026-11-01: Default supplier batch size is 500 units.
- 2026-11-02: Weekly report goes out Fridays at 09:00 HKT.
- 2026-11-03: Supplier contact is ops@example-supplier.test.
- 2026-11-04: Supplier alternate email is sales@example-supplier.test.
- 2026-11-05: Primary warehouse is Tsuen Wan Bay 4.
- 2026-11-06: Old one-off Oct Expo booth note.
- 2026-11-07: Invoice currency defaults to HKD.
- 2026-11-08: Design reviews happen on Tuesday mornings.
- 2026-11-09: Production deploys freeze on Sundays.
- 2026-11-10: Backup window starts at 02:00 UTC.
";
    let before_sha = write_mem(dir.path(), initial);
    let lines = numbered_memory_lines(initial);
    let ref_of = |needle: &str| {
        lines
            .iter()
            .find(|l| l.text.contains(needle))
            .unwrap()
            .ref_id
            .clone()
    };

    // 1 of 10 archived + 1 merge + 1 move_to_topic + 1 add = net 10 -> 9 bullets (10% <= 20%).
    let ops = parse_tidy_ops(
        &format!(
            r#"```json
[
  {{"op":"merge","refs":["{}","{}"],"into":"Supplier emails: ops@example-supplier.test (primary) and sales@example-supplier.test."}},
  {{"op":"move_to_topic","refs":["{}"],"topic":"warehouse"}},
  {{"op":"archive","refs":["{}"],"reason":"past_event"}},
  {{"op":"add","fact":"Quarterly audit archive runs on the 1st."}}
]
```"#,
            ref_of("ops@example-supplier.test"),
            ref_of("sales@example-supplier.test"),
            ref_of("Tsuen Wan"),
            ref_of("Oct Expo"),
        ),
    )
    .unwrap();

    let now = 1_795_680_000;
    let res =
        validate_and_apply_tidy_ops(dir.path(), &before_sha, &ops, now, "assist-u1", "tidy-1")
            .unwrap();
    assert_eq!(res["applied"], true);
    let hist_id = res["history_id"].as_str().unwrap().to_string();

    let mem_after = std::fs::read_to_string(dir.path().join("MEMORY.md")).unwrap();
    assert!(mem_after.contains("Quarterly audit archive runs on the 1st."));
    assert!(mem_after.contains("Supplier emails: ops@example-supplier.test"));
    assert!(!mem_after.contains("Tsuen Wan"));
    assert!(!mem_after.contains("Oct Expo"));

    let topic_text = std::fs::read_to_string(dir.path().join("memory/warehouse.md")).unwrap();
    assert!(topic_text.contains("Tsuen Wan"));
    let archive_text = std::fs::read_to_string(dir.path().join("memory/archive.md")).unwrap();
    assert!(archive_text.contains("Oct Expo"));

    // 14-day Re-Add Guard: stale session without user ask diverts back to archive.md.
    let guarded = assistant_memory::remember_with_context(
        dir.path(),
        "Old one-off Oct Expo booth note.",
        None,
        Some("Can you summarize yesterday's meeting?"),
        now + 3 * 86_400,
        "assist-u1",
        "stale-turn-1",
    )
    .unwrap();
    assert_eq!(guarded["added"], false);
    assert_eq!(guarded["readd_guarded"], true);
    assert_eq!(guarded["diverted_to"], "memory/archive.md");
    assert!(!std::fs::read_to_string(dir.path().join("MEMORY.md"))
        .unwrap()
        .contains("Oct Expo"));

    // Guard blocks even after moving to topic unless user explicitly asks for it.
    let explicit = assistant_memory::remember_with_context(
        dir.path(),
        "Primary warehouse is Tsuen Wan Bay 4.",
        None,
        Some("Please remember our primary warehouse is Tsuen Wan Bay 4."),
        now + 4 * 86_400,
        "assist-u1",
        "user-override-turn",
    )
    .unwrap();
    assert_eq!(explicit["added"], true);
    assert!(std::fs::read_to_string(dir.path().join("MEMORY.md"))
        .unwrap()
        .contains("Tsuen Wan"));

    // Revert explicit override first so MEMORY.md matches tidy_up head for atomic undo check.
    assistant_memory::undo(
        dir.path(),
        explicit["history_id"].as_str().unwrap(),
        "member",
        "ui",
    )
    .unwrap();

    // Companion tamper triggers revision_conflict without touching MEMORY.md!
    let warehouse_path = dir.path().join("memory/warehouse.md");
    std::fs::write(&warehouse_path, "# warehouse\n- tampered outside\n").unwrap();
    let err = assistant_memory::undo(dir.path(), &hist_id, "member", "ui").unwrap_err();
    assert_eq!(err.code(), Some("revision_conflict"));
    assert!(!std::fs::read_to_string(dir.path().join("MEMORY.md"))
        .unwrap()
        .contains("Oct Expo"));

    // Restore companion file to expected after_sha, then Undo succeeds atomically!
    std::fs::write(&warehouse_path, &topic_text).unwrap();
    let undid = assistant_memory::undo(dir.path(), &hist_id, "member", "ui").unwrap();
    assert_eq!(undid["sha"], before_sha);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("MEMORY.md")).unwrap(),
        initial
    );
    assert!(!warehouse_path.exists());
    assert!(!dir.path().join("memory/archive.md").exists());

    // Undoing cleared the guard entries too, so remember adds normally again.
    let after_undo_add = assistant_memory::remember_with_context(
        dir.path(),
        "Old one-off Oct Expo booth note.",
        None,
        None,
        now + 5 * 86_400,
        "assist-u1",
        "turn-after-undo",
    )
    .unwrap();
    assert_eq!(after_undo_add["added"], false);
    assert_eq!(after_undo_add["duplicate"], true);
}

#[test]
fn readd_guard_expires_after_fourteen_days() {
    let dir = setup_root();
    let initial = "\
# Memory

- 2026-11-01: Temporary vendor demo note.
- 2026-11-02: Fact two.
- 2026-11-03: Fact three.
- 2026-11-04: Fact four.
- 2026-11-05: Fact five.
";
    let sha = write_mem(dir.path(), initial);
    let lines = numbered_memory_lines(initial);
    let r1 = lines
        .iter()
        .find(|l| l.text.contains("Temporary vendor"))
        .unwrap()
        .ref_id
        .clone();
    let now = 1_795_680_000;
    let ops = [TidyOp::Archive {
        refs: vec![r1],
        reason: Some("stale".into()),
    }];
    validate_and_apply_tidy_ops(dir.path(), &sha, &ops, now, "a", "t").unwrap();

    let within = assistant_memory::remember_with_context(
        dir.path(),
        "Temporary vendor demo note.",
        None,
        None,
        now + READD_GUARD_WINDOW_SECS - 10,
        "a",
        "t2",
    )
    .unwrap();
    assert_eq!(within["readd_guarded"], true);

    let expired = assistant_memory::remember_with_context(
        dir.path(),
        "Temporary vendor demo note.",
        None,
        None,
        now + READD_GUARD_WINDOW_SECS,
        "a",
        "t3",
    )
    .unwrap();
    assert_eq!(expired["added"], true);
}

#[test]
fn scheduled_runner_sweeps_and_runs_toolless_tidy_with_intervals() {
    let dir = setup_root();
    let body = "\
# Memory

- 2026-11-26: Always format SQL tables cleanly.
- 2026-11-26: Status: waiting on CAD-2835 PR review.
- 2026-11-26: Supplier pricing approved.
";
    write_mem(dir.path(), body);
    let now = 1_795_680_000;
    let cfg = TidyScheduleConfig::default();
    let turns = vec![
        "member: From now on invoice emails go to billing@example.test".to_string(),
        "agent: Noted.".to_string(),
    ];

    let mut calls = 0usize;
    let cycle1 = run_tidy_cycle_for_root(dir.path(), now, &turns, 2, &cfg, "assist-u1", |_s, u| {
        calls += 1;
        assert!(u.contains("billing@example.test"));
        assert!(!u.contains("CAD-2835 PR review")); // status_sweep ran before tidy prompt built
        Ok(Some(
            r#"[{"op":"add","fact":"Invoice emails go to billing@example.test."}]"#.into(),
        ))
    })
    .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(cycle1["sweep"]["swept"], true);
    assert_eq!(cycle1["tidy"]["applied"], true);

    // Immediately calling again within intervals and turn threshold is a clean no-op.
    let cycle2 = run_tidy_cycle_for_root(
        dir.path(),
        now + 60,
        &turns,
        3,
        &cfg,
        "assist-u1",
        |_, _| {
            calls += 1;
            Ok(None)
        },
    )
    .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(cycle2["sweep"]["swept"], false);
    assert_eq!(cycle2["tidy"]["applied"], false);

    // Exceeding turn threshold runs tidy again without waiting 24h.
    run_tidy_cycle_for_root(
        dir.path(),
        now + 120,
        &turns,
        3 + cfg.tidy_turn_threshold,
        &cfg,
        "assist-u1",
        |_, _| {
            calls += 1;
            Ok(Some("[]".into()))
        },
    )
    .unwrap();
    assert_eq!(calls, 2);
}

#[test]
fn compacting_above_target_lines_allows_more_than_twenty_percent_reduction() {
    let dir = setup_root();
    let mut lines = vec!["# Memory".to_string(), String::new()];
    for i in 1..=168 {
        lines.push(format!("- 2026-11-01: Historical vendor fact {i}"));
    }
    let body = format!("{}\n", lines.join("\n"));
    assert!(body.lines().count() > TIDY_TARGET_LINES);
    let sha = write_mem(dir.path(), &body);
    let numbered = numbered_memory_lines(&body);
    let archive_refs: Vec<String> = numbered
        .iter()
        .filter(|l| l.text.starts_with("- "))
        .take(50) // 50/168 (~30% > 20%) allowed because lines > TIDY_TARGET_LINES (160)
        .map(|l| l.ref_id.clone())
        .collect();
    let now = 1_795_680_000;
    let ops = [TidyOp::Archive {
        refs: archive_refs,
        reason: Some("above_target_compaction".into()),
    }];
    let out =
        validate_and_apply_tidy_ops(dir.path(), &sha, &ops, now, "assist-u1", "tidy-big").unwrap();
    assert_eq!(out["applied"], true);
    assert_eq!(out["line_count"], 120);
    assert!(dir.path().join("memory/archive.md").exists());
}

#[test]
fn corrupt_readd_guard_fails_closed_without_mutating_memory() {
    let dir = setup_root();
    let initial = "# Memory\n\n- 2026-11-01: Keep SQL concise.\n";
    write_mem(dir.path(), initial);
    std::fs::write(dir.path().join(READD_GUARD_FILE), "{not valid json\n").unwrap();

    let err = assistant_memory::remember_with_context(
        dir.path(),
        "Some stale fact",
        None,
        None,
        1_795_680_000,
        "assist-u1",
        "turn-corrupt",
    )
    .unwrap_err();
    assert!(err.to_string().contains(READD_GUARD_FILE));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("MEMORY.md")).unwrap(),
        initial
    );
    assert!(!dir.path().join("memory/archive.md").exists());
}
