use super::*;
use crate::issue::work::Milestone;

const HK: Tz = chrono_tz::Asia::Hong_Kong;

fn day(text: &str) -> NaiveDate {
    parse_day(text).unwrap()
}

/// Mon 2026-11-16 to Mon 2026-11-23, the fixture week.
fn week() -> Window {
    parse_window("2026-11-16", "2026-11-23").unwrap()
}

fn epoch(rfc3339: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(rfc3339)
        .unwrap()
        .timestamp()
}

fn routine(id: &str, status: &str, cron: Option<&str>, tz: &str) -> Routine {
    Routine {
        id: id.into(),
        name: "Weekly outline".into(),
        agent_alias: "pm".into(),
        trigger_kind: "schedule".into(),
        cron: cron.map(str::to_string),
        interval_mins: None,
        timezone: Some(tz.into()),
        event_source: None,
        target_kind: "markdown".into(),
        markdown_path: None,
        approved_rev: None,
        script_path: None,
        approved_sha256: None,
        destination_thread: None,
        connection_account: None,
        checklist: vec![],
        inputs: json!({}),
        status: status.into(),
        pause_reason: None,
        consecutive_failures: 0,
        next_due_at: None,
        last_run_at: None,
        last_run_state: None,
        created: 0.0,
        updated: 0.0,
    }
}

fn run(routine_id: &str, due: i64, state: &str) -> RoutineRun {
    RoutineRun {
        id: format!("run-{due}"),
        routine_id: routine_id.into(),
        due_instant: due,
        trigger_source: "schedule".into(),
        state: state.into(),
        approved_rev: None,
        approved_sha256: None,
        checklist_state: vec![],
        script_output: None,
        message_id: None,
        error: None,
        started_at: 0.0,
        finished_at: None,
    }
}

#[test]
fn window_grammar_and_bounds_refuse_everything_else() {
    assert!(parse_window("2026-11-16", "2026-11-23").is_ok());
    assert!(parse_window("2026-11-16", "2026-11-17").is_ok());
    // exactly 62 days is the widest window
    assert!(parse_window("2026-11-01", "2027-01-02").is_ok());
    for (from, to) in [
        ("2026-11-16", "2026-11-16"),
        ("2026-11-16", "2026-11-15"),
        ("2026-11-01", "2027-01-03"),
        ("2026-1-5", "2026-11-23"),
        ("2026-02-30", "2026-03-05"),
        ("20261116", "2026-11-23"),
        ("2026-11-16T00:00:00Z", "2026-11-23"),
        ("2026-11-16", ""),
        (" 2026-11-16", "2026-11-23"),
        ("２０２６-11-16", "2026-11-23"),
    ] {
        assert!(parse_window(from, to).is_err(), "{from:?}..{to:?}");
    }
}

#[test]
fn a_one_week_fixture_returns_typed_entries_for_every_source() {
    let fri = day("2026-11-20");
    let posts = post_entries(
        &[CalendarIntent {
            intent_id: "spi_1".into(),
            state: "queued".into(),
            due_epoch: epoch("2026-11-18T02:00:00Z"),
            toolkit: "instagram".into(),
        }],
        epoch("2026-11-16T00:00:00Z"),
    );
    let routines = routine_entries(
        &[RoutineFacts {
            routine: routine("rt_1", "on", Some("0 9 * * 1"), "Asia/Hong_Kong"),
            thread_live: true,
        }],
        &[],
        day_start(HK, week().from),
        day_start(HK, week().to),
        epoch("2026-11-15T00:00:00Z"),
    )
    .unwrap();
    let tasks = milestone_entries(
        &[(
            "CAD".into(),
            Milestone {
                id: "beta".into(),
                title: Some("Beta".into()),
                start_date: Some("2026-11-02".into()),
                target_date: Some(fri.to_string()),
                ..Milestone::default()
            },
        )],
        week(),
    );
    let reply = assemble(
        HK,
        vec![
            SourceResult::from_result("post", Ok(posts)),
            SourceResult::from_result("routine", Ok(routines)),
            SourceResult::from_result("task", Ok(tasks)),
        ],
    );
    let mut keys: Vec<_> = reply.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, ["entries", "sources", "zone"]);
    assert_eq!(reply["zone"], "Asia/Hong_Kong");
    assert_eq!(
        reply["sources"],
        json!([
            {"source": "post", "ok": true},
            {"source": "routine", "ok": true},
            {"source": "task", "ok": true},
        ])
    );
    let entries = reply["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    // Monday 09:00 in Hong Kong is 01:00Z, before the Wednesday post.
    assert_eq!(entries[0]["source"], "routine");
    assert_eq!(entries[0]["starts_at"], "2026-11-16T01:00:00Z");
    assert_eq!(entries[1]["source"], "post");
    assert_eq!(entries[1]["starts_at"], "2026-11-18T02:00:00Z");
    assert_eq!(entries[1]["title"], "Instagram post");
    assert_eq!(entries[1]["state"], "scheduled");
    // A work item due Friday is all-day on Friday and carries no instant.
    assert_eq!(entries[2]["source"], "task");
    assert_eq!(entries[2]["date"], "2026-11-20");
    assert!(entries[2].get("starts_at").is_none());
    for entry in entries {
        let mut keys: Vec<_> = entry.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert!(keys.iter().all(|k| matches!(
            k.as_str(),
            "source" | "id" | "title" | "state" | "needs_you" | "starts_at" | "date"
        )));
        assert!(entry["id"].as_str().unwrap().len() <= ID_MAX);
    }
}

#[test]
fn a_failing_source_reports_not_ok_while_the_others_still_return() {
    let posts = post_entries(
        &[CalendarIntent {
            intent_id: "spi_1".into(),
            state: "held".into(),
            due_epoch: epoch("2026-11-18T02:00:00Z"),
            toolkit: "facebook".into(),
        }],
        epoch("2026-11-16T00:00:00Z"),
    );
    let reply = assemble(
        Tz::UTC,
        vec![
            SourceResult::from_result("post", Ok(posts)),
            SourceResult::from_result("routine", Err(Error::internal("store unavailable"))),
        ],
    );
    assert_eq!(
        reply["sources"],
        json!([
            {"source": "post", "ok": true},
            {"source": "routine", "ok": false},
        ])
    );
    assert_eq!(reply["entries"].as_array().unwrap().len(), 1);
    assert_eq!(reply["entries"][0]["state"], "held");
    assert_eq!(reply["entries"][0]["needs_you"], true);
}

#[test]
fn a_source_over_its_bound_fails_instead_of_truncating() {
    let rows: Vec<CalendarIntent> = (0..=SOURCE_MAX)
        .map(|n| CalendarIntent {
            intent_id: format!("spi_{n}"),
            state: "queued".into(),
            due_epoch: 1_800_000_000 + n as i64,
            toolkit: "instagram".into(),
        })
        .collect();
    let reply = assemble(
        Tz::UTC,
        vec![SourceResult::from_result(
            "post",
            Ok(post_entries(&rows, 0)),
        )],
    );
    assert_eq!(reply["sources"], json!([{"source": "post", "ok": false}]));
    assert!(reply["entries"].as_array().unwrap().is_empty());
}

#[test]
fn the_window_is_cut_in_the_reply_zone() {
    // 23:30Z on the 16th is already Tuesday the 17th in Hong Kong, so a
    // Hong Kong window starting the 17th holds it and the 16th does not.
    let instant = epoch("2026-11-16T23:30:00Z");
    let tue = day_start(HK, day("2026-11-17"));
    let wed = day_start(HK, day("2026-11-18"));
    assert!(tue <= instant && instant < wed);
    assert_eq!(tue, epoch("2026-11-16T16:00:00Z"));
}

#[test]
fn post_states_and_needs_you_follow_the_publish_state() {
    let now = epoch("2026-11-18T12:00:00Z");
    let due = epoch("2026-11-18T02:00:00Z");
    let state = |s: &str, due_epoch: i64| {
        let e = &post_entries(
            &[CalendarIntent {
                intent_id: "x".into(),
                state: s.into(),
                due_epoch,
                toolkit: "instagram".into(),
            }],
            now,
        )[0];
        (e.state.clone(), e.needs_you)
    };
    assert_eq!(state("queued", due), ("scheduled".into(), false));
    assert_eq!(state("posted", due), ("published".into(), false));
    assert_eq!(state("held", due), ("held".into(), true));
    assert_eq!(state("processing", now - 60), ("publishing".into(), false));
    assert_eq!(state("processing", due), ("uncertain".into(), true));
}

#[test]
fn routine_slots_expand_in_the_routine_zone_and_runs_take_their_slot() {
    let (from, to) = (day_start(HK, week().from), day_start(HK, week().to));
    let now = epoch("2026-11-15T00:00:00Z");
    // Daily at 09:00 Hong Kong, 01:00Z; the Monday slot already ran.
    let facts = [RoutineFacts {
        routine: routine("rt_1", "on", Some("0 9 * * *"), "Asia/Hong_Kong"),
        thread_live: true,
    }];
    let monday = epoch("2026-11-16T01:00:00Z");
    let entries =
        routine_entries(&facts, &[run("rt_1", monday, "succeeded")], from, to, now).unwrap();
    assert_eq!(entries.len(), 7);
    let first = entries
        .iter()
        .find(|e| e.when == When::At(monday))
        .expect("monday");
    assert_eq!(first.state, "succeeded");
    assert_eq!(
        entries
            .iter()
            .filter(|e| e.when == When::At(monday))
            .count(),
        1,
        "a run and its slot are one entry"
    );
    // A slot exactly at the window start is included.
    let at_start = routine_entries(
        &[RoutineFacts {
            routine: routine("rt_2", "on", Some("0 0 * * *"), "Asia/Hong_Kong"),
            thread_live: true,
        }],
        &[],
        from,
        from + 3600,
        now,
    )
    .unwrap();
    assert_eq!(at_start.len(), 1);
    // Paused and waiting-approval routines expand no slots.
    for status in ["paused", "waiting_approval"] {
        let none = routine_entries(
            &[RoutineFacts {
                routine: routine("rt_3", status, Some("0 9 * * *"), "UTC"),
                thread_live: true,
            }],
            &[],
            from,
            to,
            now,
        )
        .unwrap();
        assert!(none.is_empty(), "{status}");
    }
}

#[test]
fn a_routine_without_a_live_thread_needs_you() {
    let mut gone = routine("rt_4", "on", Some("0 9 * * *"), "UTC");
    gone.destination_thread = Some("thr_gone".into());
    let (from, to) = (
        day_start(Tz::UTC, week().from),
        day_start(Tz::UTC, week().to),
    );
    let entries = routine_entries(
        &[RoutineFacts {
            routine: gone,
            thread_live: false,
        }],
        &[],
        from,
        to,
        from - 86_400,
    )
    .unwrap();
    assert!(!entries.is_empty());
    assert!(entries
        .iter()
        .all(|e| e.needs_you && e.state == "repoint_required"));
}

#[test]
fn a_frequent_routine_is_one_all_day_entry_per_day() {
    let mut busy = routine("rt_5", "on", None, "UTC");
    busy.interval_mins = Some(15);
    let (from, to) = (
        day_start(Tz::UTC, week().from),
        day_start(Tz::UTC, week().to),
    );
    // A failed run on Tuesday outranks that day's planned slots.
    let tue = epoch("2026-11-17T10:00:00Z");
    let entries = routine_entries(
        &[RoutineFacts {
            routine: busy,
            thread_live: true,
        }],
        &[run("rt_5", tue, "failed")],
        from,
        to,
        from - 1,
    )
    .unwrap();
    assert_eq!(entries.len(), 7);
    assert!(entries.iter().all(|e| matches!(e.when, When::Day(_))));
    assert!(entries
        .iter()
        .all(|e| e.title == "Weekly outline · every 15 min"));
    let tuesday = entries
        .iter()
        .find(|e| e.when == When::Day(day("2026-11-17")))
        .unwrap();
    assert_eq!(tuesday.state, "failed");
    assert_eq!(entries[0].state, "scheduled");
    let reply = assemble(
        Tz::UTC,
        vec![SourceResult::from_result("routine", Ok(entries))],
    );
    assert_eq!(reply["sources"], json!([{"source": "routine", "ok": true}]));
    assert_eq!(reply["entries"].as_array().unwrap().len(), 7);
}

#[test]
fn a_four_a_day_cron_keeps_timed_slots_and_a_busier_one_collapses() {
    let (from, to) = (
        day_start(Tz::UTC, week().from),
        day_start(Tz::UTC, week().to),
    );
    let entries = |cron: &str| {
        routine_entries(
            &[RoutineFacts {
                routine: routine("rt_6", "on", Some(cron), "UTC"),
                thread_live: true,
            }],
            &[],
            from,
            to,
            from - 1,
        )
        .unwrap()
    };
    let four = entries("0 6,10,14,18 * * *");
    assert_eq!(four.len(), 28);
    assert!(four.iter().all(|e| matches!(e.when, When::At(_))));
    let five = entries("0 6,9,12,15,18 * * *");
    assert_eq!(five.len(), 7);
    assert!(five
        .iter()
        .all(|e| e.title.ends_with("· several times a day")));
}

#[test]
fn the_source_bound_still_fails_closed_across_many_routines() {
    let from = day_start(Tz::UTC, week().from);
    // Each is one timed daily slot; together they pass the bound.
    let many: Vec<RoutineFacts> = (0..=SOURCE_MAX)
        .map(|n| RoutineFacts {
            routine: routine(&format!("rt_{n}"), "on", Some("0 9 * * *"), "UTC"),
            thread_live: true,
        })
        .collect();
    assert!(routine_entries(&many, &[], from, from + 86_400, from - 1).is_err());
}

#[test]
fn routine_history_budget_fails_closed_before_daily_collapse() {
    let from = day_start(Tz::UTC, week().from);
    let to = day_start(Tz::UTC, week().to);
    let mut busy = routine("rt_history", "on", None, "UTC");
    busy.interval_mins = Some(15);
    let facts = [RoutineFacts {
        routine: busy,
        thread_live: true,
    }];
    let runs: Vec<_> = (0..=SOURCE_MAX)
        .map(|n| run("rt_history", from + n as i64 * 15 * 60, "succeeded"))
        .collect();
    let posts = post_entries(
        &[CalendarIntent {
            intent_id: "spi_history".into(),
            state: "queued".into(),
            due_epoch: from,
            toolkit: "instagram".into(),
        }],
        to,
    );
    let reply = |history: &[RoutineRun]| {
        assemble(
            Tz::UTC,
            vec![
                SourceResult::from_result(
                    "routine",
                    routine_entries(&facts, history, from, to, to),
                ),
                SourceResult::from_result("post", Ok(posts.clone())),
            ],
        )
    };

    let at_cap = reply(&runs[..SOURCE_MAX]);
    assert_eq!(
        at_cap["sources"],
        json!([{"source": "routine", "ok": true}, {"source": "post", "ok": true}])
    );
    let entries = at_cap["entries"].as_array().unwrap();
    assert_eq!(
        entries.iter().filter(|e| e["source"] == "routine").count(),
        7
    );
    assert_eq!(entries.iter().filter(|e| e["source"] == "post").count(), 1);

    let over_cap = reply(&runs);
    assert_eq!(
        over_cap["sources"],
        json!([{"source": "routine", "ok": false}, {"source": "post", "ok": true}])
    );
    let entries = over_cap["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["source"], "post");
    assert_eq!(entries[0]["title"], "Instagram post");
}

#[test]
fn built_titles_fit_javascript_utf16_limit_without_splitting_scalars() {
    let from = day_start(Tz::UTC, week().from);
    let mut busy = routine("rt_title", "on", None, "UTC");
    busy.interval_mins = Some(15);
    busy.name = "😀".repeat(146);
    let routine_rows = routine_entries(
        &[RoutineFacts {
            routine: busy,
            thread_live: true,
        }],
        &[],
        from,
        from + 86_400,
        from - 1,
    );
    let long_title = format!("a{}", "😀".repeat(151));
    let tasks = milestone_entries(
        &[(
            "CAD".into(),
            Milestone {
                id: "title".into(),
                title: Some(long_title),
                target_date: Some("2026-11-16".into()),
                ..Milestone::default()
            },
        )],
        week(),
    );
    let reply = assemble(
        Tz::UTC,
        vec![
            SourceResult::from_result("routine", routine_rows),
            SourceResult::from_result("task", Ok(tasks)),
        ],
    );
    assert_eq!(
        reply["sources"],
        json!([{"source": "routine", "ok": true}, {"source": "task", "ok": true}])
    );
    let entries = reply["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    let title = |source: &str| {
        entries.iter().find(|e| e["source"] == source).unwrap()["title"]
            .as_str()
            .unwrap()
    };
    assert_eq!(title("task"), format!("a{}", "😀".repeat(149)));
    assert_eq!(title("routine"), format!("{} · every", "😀".repeat(146)));
    assert!(entries
        .iter()
        .all(|entry| entry["title"].as_str().unwrap().encode_utf16().count() <= 300));
}

#[test]
fn tasks_are_all_day_on_the_due_date_only() {
    let window = week();
    let milestones = [
        (
            "CAD".to_string(),
            Milestone {
                id: "in".into(),
                target_date: Some("2026-11-20".into()),
                start_date: Some("2026-11-01".into()),
                ..Milestone::default()
            },
        ),
        (
            "CAD".to_string(),
            Milestone {
                id: "end-exclusive".into(),
                target_date: Some("2026-11-23".into()),
                ..Milestone::default()
            },
        ),
        (
            "CAD".to_string(),
            Milestone {
                id: "start-only".into(),
                start_date: Some("2026-11-18".into()),
                ..Milestone::default()
            },
        ),
        (
            "CAD".to_string(),
            Milestone {
                id: "cancelled".into(),
                target_date: Some("2026-11-18".into()),
                status: MilestoneStatus::Cancelled,
                ..Milestone::default()
            },
        ),
    ];
    let found = milestone_entries(&milestones, window);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].when, When::Day(day("2026-11-20")));
    assert_eq!(found[0].title, "in");
    let campaign = campaign_entries(
        "ins_1",
        &[CampaignDue {
            context_id: "ctx_1".into(),
            campaign_id: "cmp_1".into(),
            due_at: "2026-11-19".into(),
            status: Some("in_progress".into()),
            name: Some("Autumn offer".into()),
        }],
    );
    assert_eq!(campaign[0].when, When::Day(day("2026-11-19")));
    assert_eq!(campaign[0].title, "Autumn offer");
    assert_eq!(campaign[0].state, "in_progress");
}

#[test]
fn ids_states_and_titles_stay_in_the_app_alphabet() {
    let id = entry_id(&["campaign", "ins 1", "ctx/é", &"x".repeat(400)]);
    assert!(id.len() <= ID_MAX);
    assert!(id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_.:@-".contains(c)));
    assert_eq!(state_word("Skipped Stale"), "skipped_stale");
    assert_eq!(state_word("9x"), "x9x");
    assert_eq!(title_of("   ", "Fallback"), "Fallback");
    assert_eq!(title_of(&"t".repeat(500), "F").chars().count(), TITLE_MAX);
}
