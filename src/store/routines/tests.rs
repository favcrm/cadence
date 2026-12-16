use super::*;

fn test_store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("cadence.sqlite3")).unwrap();
    (dir, store)
}

fn base_create(now_epoch: i64) -> RoutineCreate {
    RoutineCreate {
        name: "Morning inbox triage".to_string(),
        agent_alias: "assistant".to_string(),
        trigger_kind: "schedule".to_string(),
        cron: Some("0 9 * * 1-5".to_string()),
        interval_mins: None,
        timezone: Some("Asia/Hong_Kong".to_string()),
        event_source: None,
        target_kind: "markdown".to_string(),
        markdown_path: Some("wiki:global/triage.md".to_string()),
        script_path: None,
        destination_thread: None,
        connection_account: None,
        checklist: vec![ChecklistStep {
            id: "s1".to_string(),
            label: "Summarize urgent threads".to_string(),
            requires_approval: false,
            state: "pending".to_string(),
        }],
        inputs: json!({}),
        now_epoch,
    }
}

#[test]
fn rejects_sub_15_minute_schedules_and_invalid_timezones() {
    let (_dir, store) = test_store();
    let mut fast_interval = base_create(1_760_000_000);
    fast_interval.cron = None;
    fast_interval.interval_mins = Some(10);
    assert!(store.routine_create(fast_interval).is_err());

    let mut fast_cron = base_create(1_760_000_000);
    fast_cron.cron = Some("*/5 * * * *".to_string());
    assert!(store.routine_create(fast_cron).is_err());

    let mut bad_tz = base_create(1_760_000_000);
    bad_tz.timezone = Some("Mars/Olympus_Mons".to_string());
    assert!(store.routine_create(bad_tz).is_err());

    let ok = store.routine_create(base_create(1_760_000_000)).unwrap();
    assert_eq!(ok.status, "waiting_approval");
}

#[test]
fn enforces_idempotency_stale_skip_overlap_and_10_failure_autopause() {
    let (_dir, store) = test_store();
    let created = store.routine_create(base_create(1_760_000_000)).unwrap();
    let approved = store
        .routine_approve(
            &created.id,
            Some("fnv1a:0123456789abcdef".to_string()),
            None,
            1_760_000_000,
        )
        .unwrap();
    assert_eq!(approved.status, "on");

    // 1. Stale slot (> 600s late) skips without running or replaying burst.
    let due_stale = 1_760_000_900;
    let stale = store
        .routine_admit_slot(&created.id, due_stale, due_stale + 601, "schedule")
        .unwrap();
    match stale {
        SlotAdmission::SkippedStale(r) => assert_eq!(r.state, "skipped_stale"),
        other => panic!("expected SkippedStale, got {other:?}"),
    }

    // 2. Idempotent deduplication for same (routine_id, due_instant).
    let dup = store
        .routine_admit_slot(&created.id, due_stale, due_stale + 602, "schedule")
        .unwrap();
    assert!(matches!(dup, SlotAdmission::Duplicate(_)));

    // 3. Single-flight overlap guard while run is active.
    let due_live = 1_760_003_600;
    let started = match store
        .routine_admit_slot(&created.id, due_live, due_live + 5, "schedule")
        .unwrap()
    {
        SlotAdmission::Started(r) => r,
        other => panic!("expected Started, got {other:?}"),
    };
    let overlap = store
        .routine_admit_slot(&created.id, due_live + 900, due_live + 905, "schedule")
        .unwrap();
    assert!(matches!(overlap, SlotAdmission::SkippedOverlap(_)));
    store
        .routine_finish_run(
            &started.id,
            RunOutcome::Completed {
                message_id: Some("msg_1".to_string()),
                script_output: None,
                checklist_state: created.checklist.clone(),
            },
        )
        .unwrap();

    // 4. Ten consecutive failures auto-pause the routine.
    for idx in 0..10 {
        let slot = 1_760_010_000 + idx * 900;
        let run = match store
            .routine_admit_slot(&created.id, slot, slot + 1, "schedule")
            .unwrap()
        {
            SlotAdmission::Started(r) => r,
            other => panic!("expected Started on failure #{idx}, got {other:?}"),
        };
        store
            .routine_finish_run(
                &run.id,
                RunOutcome::Failed {
                    error: format!("upstream timeout #{idx}"),
                },
            )
            .unwrap();
    }
    let paused = store.routine_get(&created.id).unwrap();
    assert_eq!(paused.status, "paused");
    assert_eq!(paused.pause_reason.as_deref(), Some("auto_paused_failures"));
    assert_eq!(paused.consecutive_failures, 10);
}

#[test]
fn missing_destination_thread_transitions_to_repoint_required_and_recovers() {
    let (_dir, store) = test_store();
    let mut create = base_create(1_760_000_000);
    create.destination_thread = Some("thr_deleted".to_string());
    let created = store.routine_create(create).unwrap();
    assert_eq!(created.status, "repoint_required");

    let approved = store
        .routine_approve(
            &created.id,
            Some("fnv1a:0123456789abcdef".to_string()),
            None,
            1_760_000_000,
        )
        .unwrap();
    assert_eq!(approved.status, "repoint_required");

    // Clearing destination_thread (or pointing to a live thread) restores status = 'on'.
    let repointed = store
        .routine_update(
            &created.id,
            RoutineUpdate {
                name: None,
                trigger_kind: None,
                cron: None,
                interval_mins: None,
                timezone: None,
                event_source: None,
                target_kind: None,
                markdown_path: None,
                script_path: None,
                destination_thread: Some(None),
                connection_account: None,
                checklist: None,
                inputs: None,
                now_epoch: 1_760_000_100,
            },
        )
        .unwrap();
    assert_eq!(repointed.status, "on");
}
