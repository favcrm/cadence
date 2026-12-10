use super::*;

/// CAD-1219: the display fields clip, strip and refuse command text.
#[test]
fn display_text_clips_strips_and_refuses_commands() {
    assert_eq!(
        display_text("  Send\n\temail\u{7}  to   212 customers ", 50).as_deref(),
        Some("Send email to 212 customers")
    );
    let long = "é".repeat(80);
    let clipped = display_text(&long, SHORT_TITLE_MAX).unwrap();
    assert_eq!(clipped.chars().count(), SHORT_TITLE_MAX);
    assert!(clipped.ends_with('…'));
    for bad in [
        "run `rm -rf x` now",
        "cadence issue set X status=done",
        "Cadence  go",
        "Cadence  issue list",
        "cadence confine off",
        "cadence daemon stop",
        "cadence resume worker-1",
        "\u{3F2}adence stop x",
        "\u{3F9}adence stop x",
        "\u{2800}\u{2800}",
        "run cadence --state-dir x",
        "c\u{430}dence issue set X",
        "echo $(id)",
        "  \n\u{0} ",
        "cadence\u{200B} issue set X status=done",
        "please run: cadence issue set X",
        "echo ${HOME}",
        "run \u{FF40}id\u{FF40}",
    ] {
        assert_eq!(display_text(bad, 50), None, "{bad:?}");
    }
    assert_eq!(
        display_text("\u{202E}Send\u{200B} mail\u{2066}", 50).as_deref(),
        Some("Send mail")
    );
    for (raw, want) in [
        ("a\u{13430}b\u{1BCA0}c\u{34F}d\u{3164}e", "abcde"),
        ("## Heading words", "Heading words"),
    ] {
        assert_eq!(display_text(raw, 50).as_deref(), Some(want), "{raw:?}");
    }
    assert_eq!(
        display_sentence("Uses tools, e.g. git. Then more.", WHY_MAX).as_deref(),
        Some("Uses tools, e.g. git.")
    );
    assert_eq!(
        display_sentence("It sends mail. Then more words follow.", WHY_MAX).as_deref(),
        Some("It sends mail.")
    );
    let mut row = item(1, "plan", "t", 0, "", None, "c");
    row.set_display(Some("cadence plan approve X"), Some(""));
    assert!(row.json.get("short_title").is_none() && row.json.get("why").is_none());
}

#[test]
fn iso_parses() {
    assert_eq!(parse_iso("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(parse_iso("2000-01-01T00:00:00Z"), Some(946684800));
    assert_eq!(parse_iso("2026-09-19T05:33:43"), None);
    assert_eq!(parse_iso(""), None);
    assert_eq!(parse_iso("not a date at all!!!!"), None);
}

#[test]
fn pr_numbers() {
    assert_eq!(pr_number("board: tailnet sharing (#51)"), Some(51));
    assert_eq!(pr_number("no number"), None);
    assert_eq!(pr_number("mid (#5) subject"), None);
    assert_eq!(pr_number("edge (#abc)"), None);
}

#[test]
fn rollup_verdict_and_green() {
    let rollup = vec![
        json!({"__typename":"CheckRun","name":"test","status":"COMPLETED","conclusion":"SUCCESS"}),
        json!({"__typename":"StatusContext","context":"qa-verdict","state":"SUCCESS"}),
    ];
    assert_eq!(verdict_state(&rollup).as_deref(), Some("SUCCESS"));
    assert!(checks_green(&rollup));
    let red = vec![
        json!({"__typename":"CheckRun","name":"test","status":"COMPLETED","conclusion":"FAILURE"}),
        json!({"__typename":"StatusContext","context":"qa-verdict","state":"SUCCESS"}),
    ];
    assert!(!checks_green(&red));
    let pending =
        vec![json!({"__typename":"StatusContext","context":"qa-verdict","state":"PENDING"})];
    assert!(checks_green(&pending));
    assert_eq!(verdict_state(&pending).as_deref(), Some("PENDING"));
    assert_eq!(verdict_state(&[]), None);
    assert!(checks_green(&[]));
}

#[test]
fn ordering_rank_then_age() {
    let mut v = vec![
        item(60, "pr_no_verdict", "b", 5, "", None, "c"),
        item(10, "merge", "a", 1, "", None, "c"),
        item(60, "pr_no_verdict", "c", 50, "", None, "c"),
    ];
    sort_needs(&mut v);
    let kinds: Vec<&str> = v.iter().map(|i| i.json["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["merge", "pr_no_verdict", "pr_no_verdict"]);
    assert_eq!(v[1].json["title"], "c"); // older first within a kind
}

/// CAD-252: an agent that is both stalled and silently ended is one
#[test]
fn merge_ready_decision_survives_an_older_no_safe_next_step_alert() {
    let state = tempfile::TempDir::new().unwrap();
    let sha = "a".repeat(40);
    let mut rec = crate::delivery::Record::new_ordinary("DEM-2", "demo", "w1", 0, "m-demo");
    rec.state = crate::delivery::State::Passed;
    rec.pr = Some("https://github.com/acme/demo/pull/1".into());
    rec.verdict = Some(crate::delivery::VerdictRec {
        verdict: "pass".into(),
        sha: sha.clone(),
        reviewer: "r1".into(),
        summary: "reviewed".into(),
        report: "DEM-2/reports/r1.md".into(),
        at: 0,
    });
    rec.observed = Some(crate::delivery::Observed {
        head: sha.clone(),
        pr_state: "OPEN".into(),
        ci_green: true,
        ..crate::delivery::Observed::default()
    });
    crate::delivery::save(
        state.path(),
        &std::collections::BTreeMap::from([("DEM-2".into(), rec.clone())]),
    )
    .unwrap();
    let mut rows = delivery_items(state.path(), 10);
    rows.push(
        item(
            20,
            "next_action",
            "no safe next step",
            9,
            "demo",
            None,
            "cadence issue show DEM-2",
        )
        .about("issue", "DEM-2"),
    );
    let merged = merge_by_subject(rows);
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].json["kind"], "merge_decision");
    assert_eq!(merged[0].json["merge"]["sha"], sha);
    assert_eq!(merged[0].json["merge"]["reviewer"], "r1");
    assert_eq!(merged[0].json["causes"][1]["cause"], "next_action");
    rec.observed.as_mut().unwrap().ci_green = false;
    crate::delivery::save(
        state.path(),
        &std::collections::BTreeMap::from([("DEM-2".into(), rec)]),
    )
    .unwrap();
    assert!(
        delivery_items(state.path(), 10).is_empty(),
        "precedence must not bypass CI"
    );
}

/// row with two causes, most severe first; other subjects stay put.
#[test]
fn stalled_and_silent_end_merge_into_one_row() {
    let now = 1_000_000;
    let agent = json!({
        "alias": "w1", "provider": "devin", "endpoint_kind": "pty",
        "state": "busy", "updated": (now - 30) as f64,
        "stalled": true, "silent_secs": 900,
        "silent_ended": true, "ended_secs": 600,
    });
    let mut rows = agent_items(&agent, &AgentProbe::default(), "cadence", now);
    assert_eq!(rows.len(), 2, "two raw causes");
    rows.push(
        item(
            70,
            "review_no_pr",
            "CAD-1 in review",
            5,
            "cadence",
            None,
            "c",
        )
        .about("issue", "CAD-1"),
    );
    let merged = merge_by_subject(rows);
    assert_eq!(merged.len(), 2, "one row per subject");
    let w1 = &merged[0].json;
    assert_eq!(w1["subject"], json!({"kind": "agent", "id": "w1"}));
    assert_eq!(w1["kind"], "stalled", "primary cause keeps `kind`");
    assert_eq!(w1["cause"], "stalled");
    let causes: Vec<&str> = w1["causes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["cause"].as_str().unwrap())
        .collect();
    assert_eq!(causes, ["stalled", "silent_end"]);
    assert_eq!(w1["causes"][1]["command"], cmd_agent_attach("w1"));
    assert_eq!(w1["project"], "cadence");
    // A lone row still carries its one cause.
    assert_eq!(merged[1].json["causes"].as_array().unwrap().len(), 1);
    assert_eq!(merged[1].json["subject"]["kind"], "issue");
}

/// Severity decides the primary cause, not emit order; a stale inbox
/// merges with its unread row and names its owner.
#[test]
fn merge_orders_causes_by_severity_and_keeps_stale_owner() {
    let now = 1_000_000;
    let inbox = json!({
        "alias": "obs", "provider": "inbox", "endpoint_kind": "inbox",
        "state": "idle", "updated": now as f64,
        "inbox": {"queued": 60},
        "inbox_health": {"stale": true, "unread": 60,
                         "oldest_unread_age_secs": 90_000, "owner": "pm"},
    });
    let merged = merge_by_subject(agent_items(&inbox, &AgentProbe::default(), "", now));
    assert_eq!(merged.len(), 1);
    let row = &merged[0];
    assert_eq!(row.json["kind"], "inbox_stale", "{}", row.json);
    assert_eq!(row.json["owner"], "pm");
    assert!(row.json["title"].as_str().unwrap().contains("60 unread"));
    let causes: Vec<&str> = row.json["causes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["cause"].as_str().unwrap())
        .collect();
    assert_eq!(causes, ["inbox_stale", "inbox_unread"]);
    // Attributed to the owner for `--group pm`, and to the inbox.
    assert_eq!(row.agents, ["obs", "pm"]);
}

// ---- CAD-253: needs-me audience from owner liveness and the
// unhandled clock ----

const NOW: i64 = 1_000_000;

/// A fenced worker `w1` whose PM is `pm`: its turn went `unknown`
/// `fenced_ago` seconds before [`NOW`]. Its last state write is two
/// days old — the clock must never read it.
fn fenced_worker(fenced_ago: i64) -> (Value, AgentProbe) {
    let a = json!({
        "alias": "w1", "provider": "devin", "endpoint_kind": "pty",
        "state": "attention", "updated": (NOW - 2 * 86_400) as f64,
        "params": {"upstream": "pm"}, "dead": false,
    });
    let probe = AgentProbe {
        show: Some(json!({"messages": [
            {"id": "m0", "state": "completed", "completed": (NOW - 3 * 86_400) as f64},
            {"id": "m1", "state": "unknown", "completed": (NOW - fenced_ago) as f64},
        ]})),
        ..AgentProbe::default()
    };
    (a, probe)
}

fn pm_row(dead: bool, state: &str) -> Value {
    json!({"alias": "pm", "provider": "devin", "endpoint_kind": "pty",
           "state": state, "dead": dead})
}

/// Classify then merge, the way `overview_with` does.
fn resolve(mut rows: Vec<Item>, agents: &[Value]) -> Vec<Value> {
    classify_needs(
        &mut rows,
        &Owners::new(true, agents),
        NOW,
        ESCALATE_AFTER_SECS,
    );
    merge_by_subject(rows).into_iter().map(|i| i.json).collect()
}

fn fenced_rows(fenced_ago: i64, pm: Option<Value>) -> Vec<Value> {
    let (w1, probe) = fenced_worker(fenced_ago);
    let mut agents = vec![w1.clone()];
    agents.extend(pm);
    resolve(agent_items(&w1, &probe, "cadence", NOW), &agents)
}

/// CAD-374: only the operator may unfence or reconcile, so a fenced
/// agent's row is the operator's from the start — live PM or dead.
#[test]
fn fenced_agent_goes_to_the_operator_whatever_its_pm() {
    for (pm, ago) in [
        (pm_row(true, "idle"), 120),
        (pm_row(false, "idle"), 10 * 60),
    ] {
        let out = fenced_rows(ago, Some(pm));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["kind"], "fenced");
        assert_eq!(out[0]["since"], NOW - ago, "{}", out[0]);
        assert_eq!(out[0]["audience"], "operator", "{}", out[0]);
        assert_eq!(out[0]["audience_reason"], "operator decision");
    }
}

/// CAD-413: a failed auto-resume is one row naming the agent and
/// the waiting message, clocked from the failure — it replaces the
/// generic `fenced` row the failed open left in `attention`.
#[test]
fn failed_auto_resume_names_agent_and_waiting_message() {
    let (mut w1, probe) = fenced_worker(120);
    w1["auto_resume_failed"] = json!({
        "at": (NOW - 300) as f64, "message": "m-wait", "queued": 1,
        "reason": "fake open refused", "resume": "cadence agent resume w1",
    });
    let pm = pm_row(false, "idle");
    let out = resolve(agent_items(&w1, &probe, "cadence", NOW), &[w1.clone(), pm]);
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!(out[0]["kind"], "auto_resume_failed", "{}", out[0]);
    let title = out[0]["title"].as_str().unwrap();
    assert!(title.contains("agent w1"), "{title}");
    assert!(title.contains("message m-wait waiting"), "{title}");
    assert!(title.contains("fake open refused"), "{title}");
    assert_eq!(out[0]["command"], "cadence agent resume w1");
    assert_eq!(out[0]["since"], NOW - 300, "{}", out[0]);
}

/// CAD-477: a stopped agent still holding queued work is one
/// operator row — the idle timer's own stop is auto-resume's to
/// restart, so it shows none; an empty queue is nobody's row.
#[test]
fn stopped_agent_with_queued_work_is_an_operator_row() {
    let pm = pm_row(false, "idle");
    let a = |queued: i64| {
        json!({
            "alias": "w1", "provider": "devin", "endpoint_kind": "pty",
            "state": "stopped", "updated": (NOW - 600) as f64,
            "params": {"upstream": "pm"}, "dead": false,
            "inbox": {"queued": queued},
        })
    };
    let out = resolve(
        agent_items(&a(2), &AgentProbe::default(), "cadence", NOW),
        &[a(2), pm.clone()],
    );
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!(out[0]["kind"], "stopped", "{}", out[0]);
    assert_eq!(out[0]["audience"], "operator", "{}", out[0]);
    assert_eq!(out[0]["command"], "cadence agent resume w1");
    // The idle timer's own stop: auto-resume owns it — no row.
    let mut auto = a(2);
    auto["auto_stopped"] = json!({"at": (NOW - 60) as f64, "label": "auto-stopped"});
    let out = resolve(
        agent_items(&auto, &AgentProbe::default(), "cadence", NOW),
        &[auto.clone(), pm.clone()],
    );
    assert_eq!(out.len(), 0, "{out:?}");
    // Nothing queued — nobody's row.
    let out = resolve(
        agent_items(&a(0), &AgentProbe::default(), "cadence", NOW),
        &[a(0), pm],
    );
    assert_eq!(out.len(), 0, "{out:?}");
}

/// The clock is when the issue entered its status, not its age: an
/// issue created 30 days ago that went to review 10 minutes ago is
/// fresh team work; 74 minutes in review escalates.
#[test]
fn tracker_row_clock_is_its_status_change_not_the_issue_age() {
    let pm = pm_row(false, "idle");
    let review = |in_status: i64| {
        item(
            70,
            "review_no_pr",
            "CAD-1 in review",
            30 * 86_400,
            "",
            None,
            "c",
        )
        .about("issue", "CAD-1")
        .owned_by(Some("pm"))
        .since(Some(NOW - in_status))
    };
    let out = resolve(vec![review(10 * 60)], std::slice::from_ref(&pm));
    assert_eq!(out[0]["audience"], "team", "{}", out[0]);
    assert_eq!(out[0]["audience_reason"], "owner pm can act");
    let out = resolve(vec![review(74 * 60)], &[pm]);
    assert_eq!(out[0]["audience"], "operator", "{}", out[0]);
    assert_eq!(out[0]["audience_reason"], "unhandled 74m");
}

/// A row with no reliable start time never escalates by age, however
/// old its subject, and never claims "unhandled".
#[test]
fn row_without_a_start_time_never_escalates_by_age() {
    let pm = pm_row(false, "idle");
    let old = 30 * 86_400;
    // An approval menu is a pane sample with no start, even on a
    // days-old agent row.
    let a = json!({
        "alias": "w1", "provider": "devin", "endpoint_kind": "pty",
        "state": "busy", "updated": (NOW - old) as f64,
        "params": {"upstream": "pm"}, "pane_menu": "1. Yes",
    });
    let mut rows = agent_items(&a, &AgentProbe::default(), "", NOW);
    // A tracker row whose status has no single change (a rollup),
    // and a PR head with no checks yet.
    rows.push(
        item(70, "review_no_pr", "CAD-9", old, "", None, "c")
            .about("issue", "CAD-9")
            .owned_by(Some("pm")),
    );
    rows.push(
        item(60, "pr_no_verdict", "PR #3", old, "", None, "c")
            .about("pr", "a/b#3")
            .owned_by(Some("pm"))
            .since(rollup_span(&[]).0),
    );
    let out = resolve(rows, &[a.clone(), pm]);
    assert_eq!(out.len(), 3);
    for row in &out {
        assert_eq!(row["since"], Value::Null, "{row}");
        assert_eq!(row["audience"], "team", "{row}");
        assert_eq!(row["audience_reason"], "owner pm can act", "{row}");
    }
}

/// A fence with no unknown turn (a disconnect while idle) is timed
/// from the row's last write — a lower bound on time in `attention`.
#[test]
fn fence_without_an_unknown_turn_is_timed_from_its_last_write() {
    let pm = pm_row(false, "idle");
    let fenced = |written_ago: i64| {
        let a = json!({
            "alias": "w1", "provider": "devin", "endpoint_kind": "pty",
            "state": "attention", "updated": (NOW - written_ago) as f64,
            "params": {"upstream": "pm"},
            "error": "Provider process disconnected while idle",
        });
        let probe = AgentProbe {
            show: Some(json!({"messages": [
                {"id": "m0", "state": "completed", "completed": (NOW - 9 * 3_600) as f64},
            ]})),
            ..AgentProbe::default()
        };
        resolve(agent_items(&a, &probe, "", NOW), &[a.clone(), pm.clone()])
    };
    let out = fenced(74 * 60);
    assert_eq!(out[0]["since"], NOW - 74 * 60, "{}", out[0]);
    // The operator's from the start (CAD-374).
    assert_eq!(out[0]["audience_reason"], "operator decision");
    // A later params write shortens the clock; it never inflates it.
    assert_eq!(fenced(10 * 60)[0]["since"], NOW - 10 * 60);
}

#[test]
fn owner_that_cannot_act_escalates_with_the_reason() {
    // A team row the PM owns (a fenced row is the operator's alone,
    // CAD-374, so it cannot show the owner's reason).
    let owners_of = |pm: Option<Value>| {
        let agents: Vec<Value> = pm.into_iter().collect();
        let mut rows = vec![item(40, "stalled", "t", 60, "", None, "c").owned_by(Some("pm"))];
        classify_needs(
            &mut rows,
            &Owners::new(true, &agents),
            NOW,
            ESCALATE_AFTER_SECS,
        );
        (
            rows[0].json["audience"].clone(),
            rows[0].json["audience_reason"].clone(),
        )
    };
    assert_eq!(
        owners_of(Some(pm_row(false, "attention"))),
        (json!("operator"), json!("owner pm is fenced"))
    );
    assert_eq!(
        owners_of(Some(pm_row(false, "stopped"))),
        (json!("operator"), json!("owner pm is stopped"))
    );
    assert_eq!(
        owners_of(None),
        (json!("operator"), json!("owner pm is absent"))
    );
    let drained = json!({"alias": "pm", "provider": "inbox", "state": "idle",
                         "dead": false, "inbox_health": {"stale": true}});
    assert_eq!(
        owners_of(Some(drained)),
        (json!("operator"), json!("owner pm has no inbox consumer"))
    );
    // An unreachable daemon cannot vouch for any owner.
    let mut rows = vec![item(40, "stalled", "t", 1, "", None, "c").owned_by(Some("pm"))];
    classify_needs(
        &mut rows,
        &Owners::new(false, &[]),
        NOW,
        ESCALATE_AFTER_SECS,
    );
    assert_eq!(rows[0].json["audience"], "operator");
}

#[test]
fn merge_ready_pr_with_live_issue_owner_stays_team() {
    let owner = json!({"alias": "w9", "provider": "devin", "state": "busy", "dead": false});
    // Merge-ready since the verdict landed 5 minutes ago.
    let rollup = [
        json!({"__typename": "CheckRun", "startedAt": "1970-01-12T13:16:40Z",
               "completedAt": "1970-01-12T13:40:00Z"}),
        json!({"__typename": "StatusContext", "context": "qa-verdict",
               "startedAt": "1970-01-12T13:41:40Z"}),
        json!({"__typename": "CheckRun", "startedAt": "0001-01-01T00:00:00Z",
               "completedAt": "0001-01-01T00:00:00Z"}),
    ];
    let (first, last) = rollup_span(&rollup);
    assert_eq!((first, last), (Some(NOW - 1_800), Some(NOW - 300)));
    let pr = item(
        10,
        "merge",
        "PR #7 fix — verdict pass",
        3_600,
        "cadence",
        None,
        "c",
    )
    .about("pr", "acme/widgets#7")
    .for_agent("w9")
    .owned_by(Some("w9"))
    .since(last);
    let out = resolve(vec![pr], &[owner]);
    assert_eq!(out[0]["audience"], "team", "{}", out[0]);
    assert_eq!(out[0]["audience_reason"], "owner w9 can act");
}

#[test]
fn row_without_a_resolvable_owner_is_the_operators() {
    let out = resolve(
        vec![
            item(90, "ci_red", "main CI failed", 60, "", None, "c").about("ci", "a/b@main"),
            // An issue with no owner (`owned_by` drops the empty one).
            item(70, "review_no_pr", "CAD-1", 60, "", None, "c")
                .about("issue", "CAD-1")
                .owned_by(Some("")),
            // A root agent — no upstream PM.
            item(40, "stalled", "w2", 60, "", None, "c").about("agent", "w2"),
        ],
        &[],
    );
    for row in &out {
        assert_eq!(row["audience"], "operator", "{row}");
        assert_eq!(row["audience_reason"], "no owner", "{row}");
    }
}

#[test]
fn kind_class_holds_outside_team_rows() {
    let old = Some(NOW - ESCALATE_AFTER_SECS * 10);
    let out = resolve(
        vec![
            item(20, "approval", "a", 1, "", None, "c").about("agent", "w1"),
            item(50, "drift", "d", 1, "", None, "c")
                .about("deploy", "x")
                .since(old),
            item(100, "inbox_unread", "i", 1, "", None, "c")
                .about("agent", "w2")
                .since(old),
            item(110, "tracker_behind", "t", 1, "", None, "c")
                .about("tracker", "pm")
                .since(old),
        ],
        &[],
    );
    let got: Vec<(&str, &Value)> = out
        .iter()
        .map(|r| (r["audience"].as_str().unwrap(), &r["audience_reason"]))
        .collect();
    assert_eq!(
        got,
        [
            ("operator", &json!("operator decision")),
            ("dependency", &Value::Null),
            ("info", &Value::Null),
            ("info", &Value::Null),
        ]
    );
}

/// A merged row is for whoever its most urgent cause is for: a
/// fresh approval menu (team) plus an old stall (escalated) on one
/// agent is the operator's, and each cause keeps its own audience.
#[test]
fn merged_row_takes_its_most_urgent_audience() {
    let pm = pm_row(false, "idle");
    let a = json!({
        "alias": "w1", "provider": "devin", "endpoint_kind": "pty",
        "state": "busy", "updated": (NOW - 60) as f64,
        "params": {"upstream": "pm"}, "pane_menu": "1. Yes",
        "stalled": true, "silent_secs": ESCALATE_AFTER_SECS + 60,
    });
    let out = resolve(agent_items(&a, &AgentProbe::default(), "", NOW), &[pm]);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0]["kind"], "approval_menu", "primary stays by rank");
    assert_eq!(out[0]["audience"], "operator");
    assert_eq!(out[0]["audience_reason"], "unhandled 61m");
    assert_eq!(out[0]["causes"][0]["audience"], "team");
    assert_eq!(out[0]["causes"][1]["audience"], "operator");
    assert_eq!(out[0]["causes"][1]["since"], NOW - ESCALATE_AFTER_SECS - 60);
}

#[test]
fn scope_keeps_project_and_group_rows() {
    let rows = || {
        vec![
            item(40, "stalled", "a", 1, "cadence", None, "c")
                .about("agent", "w1")
                .for_agent("w1"),
            item(40, "stalled", "b", 1, "other", None, "c")
                .about("agent", "w2")
                .for_agent("w2"),
            item(90, "ci_red", "c", 1, "cadence", None, "c").about("repo", "a/b"),
        ]
    };
    let titles = |v: Vec<Item>| -> Vec<String> {
        v.iter()
            .map(|i| i.json["title"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(
        titles(scope_rows(rows(), Some("cadence"), None)),
        ["a", "c"]
    );
    let members = vec!["pm".to_string(), "w2".to_string()];
    assert_eq!(titles(scope_rows(rows(), None, Some(&members))), ["b"]);
    assert_eq!(titles(scope_rows(rows(), None, None)).len(), 3);
}

#[test]
fn agent_project_is_longest_repo_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let wt = root.join(".cadence/wt/x");
    std::fs::create_dir_all(&wt).unwrap();
    let repos = vec![
        (root.clone(), "outer".to_string()),
        (root.join(".cadence"), "inner".to_string()),
    ];
    let a = json!({"cwd": wt.to_str().unwrap()});
    assert_eq!(agent_project(&a, &repos), "inner");
    assert_eq!(agent_project(&json!({"cwd": "/elsewhere"}), &repos), "");
    assert_eq!(agent_project(&json!({}), &repos), "");
    // CAD-2001: two projects on one checkout tie at the same depth,
    // so neither is named — and two rows of one project still are.
    let shared = vec![
        (root.clone(), "alpha".to_string()),
        (root.clone(), "beta".to_string()),
    ];
    assert_eq!(agent_project(&a, &shared), "");
    let twice = vec![
        (root.clone(), "alpha".to_string()),
        (root.clone(), "alpha".to_string()),
    ];
    assert_eq!(agent_project(&a, &twice), "alpha");
}

// ---- CAD-267: default-branch CI from Actions runs ----

/// A fake 40-hex SHA from a digit — built at runtime, never a
/// credential-shaped literal.
fn sha(n: u8) -> String {
    format!("{n}").repeat(40)
}

/// One workflow run the way the runs API lists it. `created` orders
/// runs; `id` rises with it.
fn run(workflow: &str, sha_n: u8, id: u64, status: &str, conclusion: Option<&str>) -> Value {
    json!({
        "id": id, "head_sha": sha(sha_n), "status": status,
        "conclusion": conclusion, "event": "push",
        "path": format!(".github/workflows/{workflow}"), "head_branch": "main",
        "html_url": format!("https://github.com/o/r/actions/runs/{id}"),
        "created_at": format!("2026-09-23T01:{:02}:00Z", id % 60),
    })
}

fn ci(sha_n: u8, id: u64, status: &str, conclusion: Option<&str>) -> Value {
    run("ci.yml", sha_n, id, status, conclusion)
}

fn states(shas: &[ShaCi]) -> Vec<(&str, CiState, Option<&str>)> {
    shas.iter()
        .map(|s| {
            (
                &s.sha[..1],
                s.state,
                s.covered_by.as_deref().map(|c| &c[..1]),
            )
        })
        .collect()
}

/// First-parent log for SHAs 1 (oldest) … n (newest), newest first.
fn log(n: u8) -> Vec<String> {
    (1..=n).rev().map(sha).collect()
}

/// Three rapid pushes: 1 passed, 2's run cancelled, 3 still pending.
/// 2 has no covering descendant yet → ci_unverified; pending never
/// alerts and nothing is red.
#[test]
fn main_ci_middle_cancelled_newest_pending_is_unverified() {
    let runs = [
        ci(3, 30, "in_progress", None),
        ci(2, 20, "completed", Some("cancelled")),
        ci(1, 10, "completed", Some("success")),
    ];
    let shas = classify_main_ci(&runs, &log(3));
    use CiState::*;
    assert_eq!(
        states(&shas),
        [
            ("3", Pending, None),
            ("2", Cancelled, None),
            ("1", Passed, None)
        ]
    );
    let a = main_ci_alerts(&shas);
    assert!(a.red.is_none(), "pending never alerts");
    assert_eq!(a.unverified.len(), 1);
    assert_eq!(a.unverified[0].sha, sha(2));
}

/// Newest failed: ci_red on it, and the cancelled middle stays
/// uncovered — a failed descendant covers nothing.
#[test]
fn main_ci_newest_failed_is_red_and_middle_uncovered() {
    use CiState::*;
    for bad in ["failure", "timed_out", "startup_failure"] {
        let runs = [
            ci(3, 30, "completed", Some(bad)),
            ci(2, 20, "completed", Some("cancelled")),
            ci(1, 10, "completed", Some("success")),
        ];
        let shas = classify_main_ci(&runs, &log(3));
        assert_eq!(
            states(&shas),
            [
                ("3", Failed, None),
                ("2", Cancelled, None),
                ("1", Passed, None)
            ],
            "{bad}"
        );
        let a = main_ci_alerts(&shas);
        assert_eq!(a.red.map(|s| s.sha.clone()), Some(sha(3)), "{bad}");
        assert_eq!(a.unverified.len(), 1, "{bad}");
        assert_eq!(a.unverified[0].sha, sha(2));
    }
}

/// Newest passed: the cancelled middle is covered by it — and still
/// labelled cancelled, never passed. No alert.
#[test]
fn main_ci_newest_passed_covers_middle_without_passing_it() {
    let runs = [
        ci(3, 30, "completed", Some("success")),
        ci(2, 20, "completed", Some("cancelled")),
        ci(1, 10, "completed", Some("success")),
    ];
    let shas = classify_main_ci(&runs, &log(3));
    use CiState::*;
    assert_eq!(
        states(&shas),
        [
            ("3", Passed, None),
            ("2", Cancelled, Some("3")),
            ("1", Passed, None)
        ]
    );
    assert_ne!(shas[1].state, Passed);
    let a = main_ci_alerts(&shas);
    assert!(a.red.is_none());
    assert!(a.unverified.is_empty(), "covered clears the alert");
}

/// A SHA whose only runs are another workflow's (Handover) — even a
/// passing one — is missing, never passed; a non-push ci run does
/// not count either.
#[test]
fn main_ci_handover_only_sha_is_missing_not_passed() {
    let mut dispatch = ci(2, 21, "completed", Some("success"));
    dispatch["event"] = json!("workflow_dispatch");
    let runs = [
        run("handover.yml", 2, 22, "completed", Some("success")),
        dispatch,
        ci(1, 10, "completed", Some("success")),
    ];
    let shas = classify_main_ci(&runs, &log(2));
    use CiState::*;
    assert_eq!(states(&shas), [("2", Missing, None), ("1", Passed, None)]);
    assert!(shas[0].run_id.is_none());
    let a = main_ci_alerts(&shas);
    assert_eq!(a.unverified.len(), 1);
    assert_eq!(a.unverified[0].state, Missing);
    // A later passing SHA covers the missing one; it stays missing.
    let runs = [ci(3, 30, "completed", Some("success")), runs[0].clone()];
    let shas = classify_main_ci(&runs, &log(3));
    assert_eq!(shas[1].state, Missing);
    assert_eq!(shas[1].covered_by, Some(sha(3)));
}

/// Run SHAs newer than the clone's last fetch lead the list; an
/// unlisted SHA older than every listed run is not first-parent
/// history and is dropped. With no clone, runs alone give the order.
#[test]
fn main_ci_places_runs_the_clone_has_not_fetched() {
    let runs = [
        ci(4, 40, "completed", Some("success")),
        ci(2, 20, "completed", Some("cancelled")),
        ci(1, 10, "completed", Some("success")),
        // Off first-parent history (older than every listed run).
        ci(9, 5, "completed", Some("success")),
    ];
    use CiState::*;
    // The clone knows 1..2 only; 4 was pushed after its fetch.
    let shas = classify_main_ci(&runs, &log(2));
    assert_eq!(
        states(&shas),
        [
            ("4", Passed, None),
            ("2", Cancelled, Some("4")),
            ("1", Passed, None)
        ]
    );
    // No clone: every run SHA, newest run first.
    let shas = classify_main_ci(&runs, &[]);
    assert_eq!(
        shas.iter().map(|s| &s.sha[..1]).collect::<Vec<_>>(),
        ["4", "2", "1", "9"]
    );
    // Per SHA the newest run decides (a re-push of the same SHA).
    let runs = [
        ci(1, 11, "completed", Some("failure")),
        ci(1, 10, "completed", Some("success")),
    ];
    assert_eq!(classify_main_ci(&runs, &log(1))[0].state, Failed);
}

/// The needs-me rows: ci_red and ci_unverified share the branch's
/// subject (one row, two causes); titles end in the slug, which
/// `session`'s ack key reads.
#[test]
fn main_ci_rows_share_the_branch_subject() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q", "-b", "main"]);
    git(repo, &["config", "user.email", "t@t"]);
    git(repo, &["config", "user.name", "t"]);
    let mut shas = Vec::new();
    for i in 0..3 {
        std::fs::write(repo.join("f"), format!("{i}")).unwrap();
        git(repo, &["add", "f"]);
        git(repo, &["commit", "-qm", &format!("c{i}")]);
        shas.push(
            git_text(repo, &["rev-parse".into(), "HEAD".into()])
                .unwrap()
                .trim()
                .to_string(),
        );
    }
    let with_sha = |mut r: Value, i: usize| {
        r["head_sha"] = json!(shas[i]);
        r
    };
    let data = json!({"main_ci": {"branch": "main", "runs": [
        with_sha(ci(0, 30, "completed", Some("failure")), 2),
        with_sha(ci(0, 20, "completed", Some("cancelled")), 1),
        with_sha(ci(0, 10, "completed", Some("success")), 0),
    ]}});
    let (view, rows) = main_ci_view("o/r", "cadence", &data, Some(repo), 0);
    assert_eq!(view["order"], "first_parent", "{view}");
    let got: Vec<&str> = view["shas"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["state"].as_str().unwrap())
        .collect();
    assert_eq!(got, ["failed", "cancelled", "passed"], "{view}");
    let merged = merge_by_subject(rows);
    assert_eq!(merged.len(), 1);
    let row = &merged[0].json;
    assert_eq!(row["subject"], json!({"kind": "ci", "id": "o/r@main"}));
    assert_eq!(row["kind"], "ci_red");
    assert_eq!(row["command"], "gh run view 30 --repo o/r");
    let causes: Vec<&str> = row["causes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["cause"].as_str().unwrap())
        .collect();
    assert_eq!(causes, ["ci_red", "ci_unverified"]);
    assert_eq!(row["causes"][1]["command"], "gh run rerun 20 --repo o/r");
    assert!(row["title"].as_str().unwrap().ends_with(" o/r"), "{row}");
    assert!(row["causes"][1]["title"]
        .as_str()
        .unwrap()
        .contains(&shas[1][..7]));
    // No ci.yml workflow: nothing to show, nothing to alert.
    let absent = json!({"main_ci": {"branch": "main", "absent": true}});
    let (view, rows) = main_ci_view("o/r", "cadence", &absent, Some(repo), 0);
    assert!(view.is_null() && rows.is_empty());
    // A failed fetch surfaces its error, never a verdict.
    let failed = json!({"main_ci": {"branch": "main", "error": "gh: boom"}});
    let (view, rows) = main_ci_view("o/r", "cadence", &failed, Some(repo), 0);
    assert_eq!(view["error"], "gh: boom");
    assert!(rows.is_empty());
}

/// Controlled dependency delay; each observer owns its refresh lifetime.
#[derive(Default)]
struct FetchGate {
    state: Mutex<FetchGateState>,
    wake: std::sync::Condvar,
}

#[derive(Default)]
struct FetchGateState {
    released: bool,
    attempts: usize,
    observers: usize,
}

impl FetchGate {
    fn release(&self) {
        self.state.lock().unwrap().released = true;
        self.wake.notify_all();
    }

    fn attempts(&self) -> usize {
        self.state.lock().unwrap().attempts
    }

    fn fetch(&self) {
        let mut state = self.state.lock().unwrap();
        state.attempts += 1;
        while !state.released {
            state = self.wake.wait(state).unwrap();
        }
    }
}

/// Dropped after refresh completion, or immediately if no refresh starts.
struct RefreshLease(std::sync::Arc<FetchGate>);

impl Drop for RefreshLease {
    fn drop(&mut self) {
        self.0
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .observers -= 1;
        self.0.wake.notify_all();
    }
}

#[derive(Default)]
struct GateHold(std::sync::Arc<FetchGate>);

impl GateHold {
    fn observed(
        &self,
        state_dir: &Path,
        slugs: &[String],
        wait: Duration,
        cache_secs: i64,
    ) -> (HashMap<String, Value>, Value, Receiver<()>) {
        self.0.state.lock().unwrap().observers += 1;
        let lease = RefreshLease(self.0.clone());
        let fetch = self.0.clone();
        let (done_tx, done_rx) = channel();
        let out = github_bounded_notify(
            state_dir,
            slugs,
            wait,
            cache_secs,
            move |_| {
                fetch.fetch();
                Ok(json!({"prs": [{"number": 2}], "ci": {"state": "success"}}))
            },
            move || {
                let _lease = lease;
                let _ = done_tx.send(());
            },
        );
        (out.0, out.1, done_rx)
    }
}

impl Drop for GateHold {
    fn drop(&mut self) {
        // Release on panic too; await even workers not yet in the fetch closure.
        self.0.release();
        let state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        let (state, _) = self
            .0
            .wake
            .wait_timeout_while(state, Duration::from_secs(15), |state| state.observers != 0)
            .unwrap_or_else(|e| e.into_inner());
        if state.observers != 0 {
            if std::thread::panicking() {
                eprintln!("refresh cleanup timed out: {} observers", state.observers);
            } else {
                panic!("refresh cleanup timed out: {} observers", state.observers);
            }
        }
    }
}

#[test]
fn cad627_gh_cache_setting_bounds_and_default() {
    assert_eq!(gh_cache_secs(None), 60);
    assert_eq!(gh_cache_secs(Some(" 300 ")), 300);
    assert_eq!(gh_cache_secs(Some("3600")), 3600);
    for raw in ["", "0", "59", "-1", "3601", "NaN", "9999999999999999999999"] {
        assert_eq!(gh_cache_secs(Some(raw)), 60, "{raw}");
    }
}

#[test]
fn cad627_gh_cache_configurable_expiry_and_stale_fallback() {
    fn fresh(_slug: &str) -> Result<Value, String> {
        Ok(json!({"prs": [{"number": 2}]}))
    }
    fn failing(_slug: &str) -> Result<Value, String> {
        Err("fixture outage".to_string())
    }
    let dir = tempfile::tempdir().unwrap();
    let slugs = vec!["acme/widgets".to_string()];
    let repos = HashMap::from([(slugs[0].clone(), json!({"prs": [{"number": 1}]}))]);
    let old = now_epoch() - 120;
    write_cache(&cache_file(dir.path()), &slugs, &repos, old);
    let wait = Duration::from_secs(2);
    let (got, state) = github_bounded(dir.path(), &slugs, wait, 300, fresh);
    assert_eq!(state["state"], "cached");
    assert_eq!(state["as_of"], old);
    assert_eq!(got[&slugs[0]]["prs"][0]["number"], 1);
    let (got, state) = github_bounded(dir.path(), &slugs, wait, 60, fresh);
    assert_eq!(state["state"], "ok");
    assert_eq!(got[&slugs[0]]["prs"][0]["number"], 2);
    let expired = now_epoch() - 301;
    write_cache(&cache_file(dir.path()), &slugs, &repos, expired);
    let (got, state) = github_bounded(dir.path(), &slugs, wait, 300, failing);
    assert_eq!(state["state"], "stale");
    assert_eq!(state["as_of"], expired);
    assert_eq!(got[&slugs[0]]["prs"][0]["number"], 1);
    assert_eq!(read_cache(&cache_file(dir.path())).unwrap().at, expired);
    let (got, state) = github_bounded(dir.path(), &slugs, wait, 300, fresh);
    assert_eq!(state["state"], "ok");
    assert_eq!(got[&slugs[0]]["prs"][0]["number"], 2);
}

#[test]
fn partial_gh_failure_keeps_reused_rows_stale_until_all_repos_refresh() {
    fn partial(slug: &str) -> Result<Value, String> {
        if slug == "acme/stale" {
            Err("fixture outage".to_string())
        } else {
            Ok(json!({"prs": [{"number": 2}]}))
        }
    }
    fn fresh(_slug: &str) -> Result<Value, String> {
        Ok(json!({"prs": [{"number": 3}]}))
    }
    let dir = tempfile::tempdir().unwrap();
    let slugs = vec!["acme/fresh".to_string(), "acme/stale".to_string()];
    let prior = HashMap::from([
        (slugs[0].clone(), json!({"prs": [{"number": 1}]})),
        (slugs[1].clone(), json!({"prs": [{"number": 1}]})),
    ]);
    let old = now_epoch() - 120;
    write_cache(&cache_file(dir.path()), &slugs, &prior, old);
    let wait = Duration::from_secs(2);

    for _ in 0..2 {
        let (got, state) = github_bounded(dir.path(), &slugs, wait, 60, partial);
        assert_eq!(got[&slugs[0]]["prs"][0]["number"], 2);
        assert_eq!(got[&slugs[1]]["prs"][0]["number"], 1);
        assert_eq!(state["state"], "stale", "{state}");
        assert_eq!(state["as_of"], old, "{state}");
        assert_eq!(read_cache(&cache_file(dir.path())).unwrap().at, old);
    }

    let (got, state) = github_bounded(dir.path(), &slugs, wait, 60, fresh);
    assert_eq!(state["state"], "ok", "{state}");
    assert_eq!(got[&slugs[1]]["prs"][0]["number"], 3);
    assert!(read_cache(&cache_file(dir.path())).unwrap().at > old);
}

#[test]
fn gh_failure_does_not_reuse_cache_from_a_different_slug_set() {
    fn partial(slug: &str) -> Result<Value, String> {
        if slug == "acme/new" {
            Err("fixture outage".to_string())
        } else {
            Ok(json!({"prs": [{"number": 2}]}))
        }
    }
    fn failing(_slug: &str) -> Result<Value, String> {
        Err("fixture outage".to_string())
    }
    let dir = tempfile::tempdir().unwrap();
    let prior_slugs = vec!["acme/fresh".to_string(), "acme/old".to_string()];
    let requested = vec!["acme/fresh".to_string(), "acme/new".to_string()];
    let prior = HashMap::from([
        (prior_slugs[0].clone(), json!({"prs": [{"number": 1}]})),
        (prior_slugs[1].clone(), json!({"prs": [{"number": 1}]})),
    ]);
    write_cache(
        &cache_file(dir.path()),
        &prior_slugs,
        &prior,
        now_epoch() - 120,
    );

    let (got, state) = github_bounded(dir.path(), &requested, Duration::from_secs(2), 60, failing);
    assert!(got.is_empty());
    assert_eq!(state["state"], "unavailable", "{state}");

    let (got, state) = github_bounded(dir.path(), &requested, Duration::from_secs(2), 60, partial);
    assert_eq!(got.len(), 1);
    assert_eq!(got[&requested[0]]["prs"][0]["number"], 2);
    assert_eq!(state["state"], "stale", "{state}");
    assert!(state["as_of"].is_null(), "{state}");
    assert_eq!(state["error"], "fixture outage");
    assert_eq!(
        read_cache(&cache_file(dir.path())).unwrap().slugs,
        prior_slugs
    );
}

#[test]
fn cad627_overview_probe_requests_active_history() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    let dir = tempfile::tempdir().unwrap();
    let listener = UnixListener::bind(client::socket_path(dir.path())).unwrap();
    let server = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            let result = if req["method"] == "agent_show" {
                json!({"messages": [{"state": "unknown", "completed": 42.0}]})
            } else {
                json!({"requests": []})
            };
            writeln!(stream, "{}", json!({"ok": true, "result": result})).unwrap();
            seen.push(req);
        }
        seen
    });
    let row = json!({"alias": "w1", "provider": "fake", "endpoint_kind": "managed"});
    let probe = probe_agent(
        dir.path(),
        &row,
        Duration::from_secs(2),
        Instant::now() + Duration::from_secs(4),
    );
    let seen = server.join().unwrap();
    assert_eq!(seen[0]["method"], "agent_show");
    assert_eq!(seen[0]["params"]["active_only"], true);
    assert_eq!(fenced_since(&row, &probe), Some(42));
    assert!(!probe.holds_drift);
}

/// CAD-249: a gh refresh slower than the caller's wait serves the
/// last cache as `stale` with its `as_of` inside the bound, and the
/// refresh still lands in the cache for the next request. CAD-1124:
/// the slowness is a parked gate, not a sleep — the refresh provably
/// outlives the wait, its completion is observed directly on the
/// worker, and a single parked fetch proves single-flight.
#[test]
fn slow_gh_serves_stale_cache_within_the_wait() {
    let dir = tempfile::tempdir().unwrap();
    let slugs = vec!["acme/widgets".to_string()];
    let hold = GateHold::default();
    let old = now_epoch() - 600;
    let mut repos = HashMap::new();
    repos.insert(
        "acme/widgets".to_string(),
        json!({"prs": [{"number": 1}], "ci": {}}),
    );
    write_cache(&cache_file(dir.path()), &slugs, &repos, old);

    let started = Instant::now();
    let (got, state, refresh_done) = hold.observed(
        dir.path(),
        &slugs,
        Duration::from_millis(300),
        GH_CACHE_SECS,
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(state["state"], "stale", "{state}");
    assert_eq!(state["as_of"], old, "{state}");
    assert!(
        state["error"].as_str().unwrap().contains("still running"),
        "{state}"
    );
    assert_eq!(got["acme/widgets"]["prs"][0]["number"], 1);

    // A second request while the refresh is parked starts no other
    // one — single-flight, proven by the fetch count.
    let (_, again, second_done) = hold.observed(
        dir.path(),
        &slugs,
        Duration::from_millis(100),
        GH_CACHE_SECS,
    );
    assert_eq!(again["state"], "stale", "{again}");
    assert!(
        matches!(
            second_done.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Disconnected)
        ),
        "a second refresh was created while the first was parked"
    );
    assert!(
        hold.0.attempts() <= 1,
        "a second fetch attempted while parked"
    );

    // Admit the fetch; the worker's own completion signal lands
    // after refresh_github returns and the cache is written.
    hold.0.release();
    refresh_done
        .recv_timeout(Duration::from_secs(15))
        .expect("refresh worker never completed");
    assert_eq!(hold.0.attempts(), 1);
    let (got, state, cache_done) =
        hold.observed(dir.path(), &slugs, Duration::from_millis(1), GH_CACHE_SECS);
    assert!(matches!(
        cache_done.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Disconnected)
    ));
    assert_eq!(state["state"], "cached", "{state}");
    assert_eq!(got["acme/widgets"]["prs"][0]["number"], 2);
}

/// No cache at all and a slow gh: `unavailable` inside the bound,
/// never a hang. CAD-1124: the fetch is parked on a gate, so the
/// bounded return cannot race a finishing fixture; the worker's
/// completion is awaited before the tempdir drops.
#[test]
fn slow_gh_without_cache_is_unavailable_not_blocking() {
    let dir = tempfile::tempdir().unwrap();
    let slugs = vec!["acme/gadgets".to_string()];
    let hold = GateHold::default();
    let started = Instant::now();
    let (got, state, refresh_done) = hold.observed(
        dir.path(),
        &slugs,
        Duration::from_millis(200),
        GH_CACHE_SECS,
    );
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(got.is_empty());
    assert_eq!(state["state"], "unavailable", "{state}");
    assert!(state["as_of"].is_null());
    // The parked refresh still runs in the background; admit it and
    // await the worker's completion before the tempdir drops.
    hold.0.release();
    refresh_done
        .recv_timeout(Duration::from_secs(15))
        .expect("refresh worker never completed");
    assert_eq!(hold.0.attempts(), 1);
}

/// A daemon that answers `health`/`agent_list` but never answers
/// the per-agent probes: the overview still returns inside its
/// bounds, naming what timed out in `degraded`.
#[test]
fn wedged_agent_probes_degrade_within_the_bound() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    let dir = tempfile::tempdir().unwrap();
    let listener = UnixListener::bind(client::socket_path(dir.path())).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut line = String::new();
                let mut reader = BufReader::new(&stream);
                if reader.read_line(&mut line).is_err() {
                    return;
                }
                let req: Value = serde_json::from_str(&line).unwrap_or_default();
                let result = match req["method"].as_str().unwrap_or_default() {
                    "health" => json!({"state": "ready"}),
                    "daemon_info" => json!({"build_commit": "unknown"}),
                    "agent_list" => json!({"agents": [{
                        "alias": "w1", "provider": "claude",
                        "endpoint_kind": "managed", "state": "busy",
                        "updated": 0.0,
                    }]}),
                    // agent_show / agent_requests / monitors: wedged.
                    _ => {
                        std::thread::sleep(Duration::from_secs(30));
                        return;
                    }
                };
                let frame = json!({"ok": true, "result": result});
                let _ = writeln!(&stream, "{frame}");
            });
        }
    });
    let opts = Options {
        probe_timeout: Duration::from_millis(300),
        probe_budget: Duration::from_millis(800),
        ..Options::board()
    };
    let started = Instant::now();
    let view = overview_with(dir.path(), &dir.path().join("no-pm"), &opts).unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(view["daemon"]["reachable"], true, "{view}");
    let notes = view["degraded"].as_array().unwrap();
    assert!(
        notes
            .iter()
            .any(|d| d["source"] == "agent_show" && d["subject"] == "w1"),
        "{view}"
    );
    assert!(
        notes[0]["detail"]
            .as_str()
            .unwrap()
            .contains("no answer within"),
        "{view}"
    );
}

fn git(repo: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {:?}", out.stderr);
}

#[test]
fn drift_counts_commits_and_prs() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-b", "main"]);
    git(repo, &["config", "user.email", "t@t"]);
    git(repo, &["config", "user.name", "t"]);
    let commit = |msg: &str| {
        std::fs::write(repo.join("f"), msg).unwrap();
        git(repo, &["add", "f"]);
        git(repo, &["commit", "-m", msg]);
        git_text(repo, &["rev-parse".into(), "HEAD".into()])
            .unwrap()
            .trim()
            .to_string()
    };
    let base = commit("one (#1)");
    // Zero drift: building at HEAD.
    let d = compute_drift(repo, &base);
    assert_eq!(d["known"], true);
    assert_eq!(d["count"], 0);
    commit("two (#2)");
    commit("three — no pr");
    commit("four (#4)");
    let d = compute_drift(repo, &base);
    assert_eq!(d["known"], true);
    assert_eq!(d["count"], 3);
    let prs: Vec<Option<u64>> = d["commits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["pr"].as_u64())
        .collect();
    assert_eq!(prs, vec![Some(4), None, Some(2)]);
    // Unknown build — cannot tell, not zero.
    let d = compute_drift(repo, "unknown");
    assert_eq!(d["known"], false);
    assert!(d["reason"].as_str().unwrap().contains("cannot tell"));
    // A commit git cannot place — also cannot tell.
    let d = compute_drift(repo, "deadbeef".repeat(5).as_str());
    assert_eq!(d["known"], false);
}

#[test]
fn drift_matches_repo_by_remote_or_path() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("clone");
    std::fs::create_dir_all(&repo).unwrap();
    let p = project::Project {
        key: "cadence".into(),
        prefix: "CAD".into(),
        repos: vec![project::Repo {
            path: Some(repo.to_string_lossy().into()),
            remote: Some(if BUILD_REMOTE == "unknown" {
                "git@github.com:favcrm/cadence.git".into()
            } else {
                BUILD_REMOTE.into()
            }),
            base: None,
        }],
        components: vec![],
        tags: vec![],
        default_owner: None,
        build: None,
        memory: None,
        intake: None,
        id: None,
        policy: None,
        archived: false,
        archived_at: None,
        archived_by: None,
        archive_revision: 0,
        archive_changed_at: None,
        archive_changed_by: None,
        name: None,
        goal: None,
        preset: None,
        client: None,
        target_date: None,
        financials_enabled: None,
    };
    // Path match against BUILD_ROOT (this crate's checkout) never
    // hits the temp clone — remote match does when remote differs…
    let m = build_repo_match(std::slice::from_ref(&p));
    // Build remote is github.com/favcrm/cadence in this checkout, so
    // the declared remote matches; on foreign checkouts (unknown
    // remote) nothing matches — either outcome is consistent.
    if BUILD_REMOTE != "unknown" {
        assert_eq!(m.clone().map(|(k, _)| k), Some("cadence".to_string()));
        // Two projects registering the build repo name no single
        // project (CAD-2001): drift still measures, unattributed.
        let mut twin = p.clone();
        twin.key = "cadence-twin".into();
        assert_eq!(
            build_repo_match(&[p.clone(), twin]).map(|(k, _)| k),
            Some(String::new())
        );
    } else {
        assert!(m.is_none());
    }
    // A project whose remote differs and whose path differs never
    // matches.
    let other = project::Project {
        key: "other".into(),
        prefix: "OTH".into(),
        repos: vec![project::Repo {
            path: Some("/definitely/not/the/build".into()),
            remote: Some("git@example.com:other/repo.git".into()),
            base: None,
        }],
        components: vec![],
        tags: vec![],
        default_owner: None,
        build: None,
        memory: None,
        intake: None,
        id: None,
        policy: None,
        archived: false,
        archived_at: None,
        archived_by: None,
        archive_revision: 0,
        archive_changed_at: None,
        archive_changed_by: None,
        name: None,
        goal: None,
        preset: None,
        client: None,
        target_date: None,
        financials_enabled: None,
    };
    assert!(build_repo_match(&[other]).is_none());
}
