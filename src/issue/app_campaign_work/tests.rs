use super::*;

const AT: &str = "2026-10-25T09:00:00.000Z";
const LATER: &str = "2026-10-26T10:30:00.000Z";
const DIGEST: &str = concat!(
    "sha256:",
    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
);

fn record() -> WorkRecord {
    WorkRecord {
        revision: 1,
        content_revision: Some(4),
        assignee: Some("Ada".into()),
        assigned_by: Some("operator".into()),
        assigned_at: Some(AT.into()),
        due_at: Some("2026-11-01".into()),
        status: Some(WorkStatus::InProgress),
        blocked_reason: None,
        updated_at: AT.into(),
    }
}

fn content() -> ContentFacts {
    ContentFacts {
        revision: 4,
        digest: DIGEST.into(),
    }
}

fn attribution(actor: &str, at: &str) -> WorkAttribution {
    WorkAttribution {
        actor: actor.into(),
        at: at.into(),
    }
}

fn ready() -> ReadinessFacts {
    ReadinessFacts {
        draft: Some(true),
        audience_valid: Some(true),
        sender_live: Some(true),
        test_accepted: Some(true),
    }
}

#[test]
fn value_grammar_refuses_the_same_values_the_source_refuses() {
    assert!(check_assignee("Ada Lovelace").is_ok());
    for bad in ["", " Ada", "Ada ", "<Ada>", "Ada\u{0}"] {
        assert!(check_assignee(bad).is_err(), "{bad:?} must refuse");
    }
    assert!(check_assignee(&"x".repeat(80)).is_ok());
    assert!(check_assignee(&"x".repeat(81)).is_err());
    for bad in [
        "",
        "2026-2-3",
        "2026-02-30",
        "2026-13-01",
        "01-02-2026",
        " 2026-02-03",
    ] {
        assert!(check_due_at(bad).is_err(), "{bad:?} must refuse");
    }
    assert!(check_due_at("2024-02-29").is_ok());
    assert!(check_due_at("2026-02-28").is_ok());
    assert!(check_due_at("2026-02-32").is_err());
    assert!(check_blocked_reason("").is_err());
    assert!(check_blocked_reason(&"x".repeat(201)).is_err());
    assert_eq!(check_work_status("blocked").unwrap(), WorkStatus::Blocked);
    assert!(check_work_status("Blocked").is_err());
    for bad in ["", "bad id", "a/b"] {
        assert!(check_campaign_id(bad).is_err(), "{bad:?} must refuse");
    }
    assert!(check_campaign_id("welcome_1-a").is_ok());
    assert!(check_campaign_id(&"a".repeat(129)).is_err());
}

#[test]
fn apply_records_attribution_revisions_and_the_content_binding() {
    let first = apply(
        None,
        &WorkPatch {
            assignee: Some(Some("Ada".into())),
            due_at: Some(Some("2026-11-01".into())),
            status: Some(Some(WorkStatus::InProgress)),
            blocked_reason: None,
        },
        &attribution("operator", AT),
        Some(4),
    )
    .unwrap();
    assert_eq!(first.revision, 1);
    assert_eq!(first.assignee.as_deref(), Some("Ada"));
    assert_eq!(first.assigned_by.as_deref(), Some("operator"));
    assert_eq!(first.assigned_at.as_deref(), Some(AT));
    assert_eq!(first.content_revision, Some(4));
    assert_eq!(first.due_at.as_deref(), Some("2026-11-01"));
    assert_eq!(first.updated_at, AT);

    // A due-date-only write keeps the existing assignment provenance
    // while re-binding the content revision.
    let second = apply(
        Some(first.clone()),
        &WorkPatch {
            due_at: Some(Some("2026-11-05".into())),
            ..WorkPatch::default()
        },
        &attribution("agent", LATER),
        Some(5),
    )
    .unwrap();
    assert_eq!(second.revision, 2);
    assert_eq!(second.assigned_by.as_deref(), Some("operator"));
    assert_eq!(second.due_at.as_deref(), Some("2026-11-05"));
    assert_eq!(second.content_revision, Some(5));

    // Unassigning is itself an attributed decision.
    let third = apply(
        Some(second),
        &WorkPatch {
            assignee: Some(None),
            ..WorkPatch::default()
        },
        &attribution("agent", LATER),
        None,
    )
    .unwrap();
    assert_eq!(third.revision, 3);
    assert_eq!(third.assignee, None);
    assert_eq!(third.assigned_by.as_deref(), Some("agent"));
    assert_eq!(third.assigned_at.as_deref(), Some(LATER));
    // A `None` content revision leaves the previous binding untouched.
    assert_eq!(third.content_revision, Some(5));
}

#[test]
fn apply_clears_the_block_on_resume_and_refuses_an_orphan_reason() {
    let blocked = record_with_status(WorkStatus::Blocked, Some("waiting on legal"));
    let resumed = apply(
        Some(blocked.clone()),
        &WorkPatch {
            status: Some(Some(WorkStatus::InProgress)),
            ..WorkPatch::default()
        },
        &attribution("operator", LATER),
        Some(4),
    )
    .unwrap();
    assert_eq!(resumed.status, Some(WorkStatus::InProgress));
    assert_eq!(resumed.blocked_reason, None);

    let orphan = apply(
        Some(record()),
        &WorkPatch {
            blocked_reason: Some(Some("no owner".into())),
            ..WorkPatch::default()
        },
        &attribution("operator", LATER),
        Some(4),
    );
    assert!(orphan.is_err(), "a reason without blocked must refuse");

    // A reason-only edit of an already-blocked row carries the status.
    let reason_only = apply(
        Some(blocked),
        &WorkPatch {
            status: Some(Some(WorkStatus::Blocked)),
            blocked_reason: Some(Some("waiting on finance".into())),
            ..WorkPatch::default()
        },
        &attribution("operator", LATER),
        Some(4),
    )
    .unwrap();
    assert_eq!(
        reason_only.blocked_reason.as_deref(),
        Some("waiting on finance")
    );
    assert_eq!(reason_only.revision, 2);

    // A reason-only write against an already-blocked row still has to
    // send `status: "blocked"` itself: the current row's status is not
    // the request's claim.
    let omitted = apply(
        Some(record_with_status(
            WorkStatus::Blocked,
            Some("waiting on finance"),
        )),
        &WorkPatch {
            blocked_reason: Some(Some("waiting on legal".into())),
            ..WorkPatch::default()
        },
        &attribution("operator", LATER),
        Some(4),
    );
    assert!(omitted.is_err(), "an omitted blocked status must refuse");
}

fn record_with_status(status: WorkStatus, reason: Option<&str>) -> WorkRecord {
    WorkRecord {
        status: Some(status),
        blocked_reason: reason.map(str::to_string),
        ..record()
    }
}

#[test]
fn save_body_is_closed_and_carries_no_authority_claim() {
    let ok = WorkPatch::from_body(&json!({"assignee": "Ada", "due_at": null})).unwrap();
    assert_eq!(ok.assignee, Some(Some("Ada".into())));
    assert_eq!(ok.due_at, Some(None));
    for body in [
        json!({"revision": 9}),
        json!({"assigned_by": "someone"}),
        json!({"next_decision": {"key": "send"}}),
        json!({"campaign_id": "welcome"}),
        json!({}),
        json!({"assignee": 5}),
        json!({"due_at": "2026-02-30"}),
        json!({"status": "Blocked"}),
    ] {
        assert!(WorkPatch::from_body(&body).is_err(), "{body} must refuse");
    }
}

#[test]
fn next_decision_follows_lifecycle_first_then_the_readiness_chain() {
    let facts = ready();
    assert_eq!(
        next_decision(Some(&record_with_status(WorkStatus::Done, None)), &facts)["key"],
        "closed"
    );
    assert_eq!(
        next_decision(
            Some(&record_with_status(WorkStatus::Cancelled, None)),
            &facts
        )["key"],
        "closed"
    );
    assert_eq!(next_decision(Some(&record()), &facts)["key"], "send");
    // An unassigned campaign still shows the campaign's next decision.
    assert_eq!(next_decision(None, &facts)["key"], "send");
    let blocked = next_decision(
        Some(&record_with_status(
            WorkStatus::Blocked,
            Some("waiting on legal"),
        )),
        &facts,
    );
    assert_eq!(blocked["key"], "unblock");
    assert_eq!(blocked["reason"], "waiting on legal");
    assert!(blocked["label"]
        .as_str()
        .unwrap()
        .contains("waiting on legal"));

    for (key, facts) in [
        (
            "draft",
            ReadinessFacts {
                draft: Some(false),
                ..ready()
            },
        ),
        (
            "audience",
            ReadinessFacts {
                audience_valid: Some(false),
                ..ready()
            },
        ),
        (
            "sender",
            ReadinessFacts {
                sender_live: Some(false),
                ..ready()
            },
        ),
        (
            "test",
            ReadinessFacts {
                test_accepted: Some(false),
                ..ready()
            },
        ),
    ] {
        assert_eq!(next_decision(Some(&record()), &facts)["key"], key);
    }
    // A missing chain answer is "not recorded", never a failed check.
    assert_eq!(
        next_decision(Some(&record()), &ReadinessFacts::default())["key"],
        "unknown"
    );
}

#[test]
fn an_unreadable_readiness_chain_leaves_every_row_partial() {
    // The app suppresses the decision entirely when the chain is null —
    // even for a blocked, done or cancelled row. The host always passes
    // no readiness, so this is the shipped behaviour, not a corner.
    for work in [
        record(),
        record_with_status(WorkStatus::Blocked, Some("waiting on legal")),
        record_with_status(WorkStatus::Done, None),
        record_with_status(WorkStatus::Cancelled, None),
    ] {
        let reply = read(ReadInput {
            app: "crm",
            install: "inst-1",
            context: Some("ctx-1"),
            campaign: "welcome",
            work: Some(&work),
            content: None,
            readiness: None,
            access: Access::Authorized,
            expected_revision: None,
        });
        assert_eq!(reply["state"], "partial", "{work:?}");
        assert_eq!(reply["next_decision"], Value::Null, "{work:?}");
        assert_eq!(reply["unavailable"], json!(["next_decision"]), "{work:?}");
        // The recorded values still stand: partial names a gap, it does
        // not hide the row.
        assert_eq!(reply["revision"], 1);
        assert_eq!(reply["assignment"]["assignee"], "Ada");
    }
}

#[test]
fn an_authorized_current_read_returns_recorded_values() {
    let content = content();
    let facts = ready();
    let work = record();
    let reply = read(ReadInput {
        app: "crm",
        install: "inst-1",
        context: Some("ctx-1"),
        campaign: "welcome",
        work: Some(&work),
        content: Some(&content),
        readiness: Some(&facts),
        access: Access::Authorized,
        expected_revision: None,
    });
    assert_eq!(reply["contract"], CONTRACT);
    assert_eq!(reply["state"], "ok");
    assert_eq!(
        reply["source"],
        json!({"app": "crm", "install_id": "inst-1", "context_id": "ctx-1"})
    );
    assert_eq!(reply["identity"], "crm:inst-1:ctx-1:welcome");
    assert_eq!(
        reply["campaign"],
        json!({"id": "welcome", "link": "crm:campaigns/welcome"})
    );
    assert_eq!(reply["revision"], 1);
    assert_eq!(reply["content_revision"], 4);
    assert_eq!(
        reply["assignment"],
        json!({"assignee": "Ada", "assigned_by": "operator", "assigned_at": AT})
    );
    assert_eq!(reply["due_at"], "2026-11-01");
    assert_eq!(
        reply["lifecycle"],
        json!({"status": "in_progress", "blocked_reason": null, "updated_at": AT})
    );
    assert_eq!(reply["next_decision"]["key"], "send");
    assert_eq!(reply["unavailable"], json!([]));
    assert_eq!(reply["refusal"], Value::Null);
}

#[test]
fn a_campaign_without_recorded_work_is_unavailable_never_inferred() {
    let content = content();
    let facts = ReadinessFacts {
        draft: Some(true),
        audience_valid: Some(false),
        sender_live: Some(true),
        test_accepted: Some(false),
    };
    let reply = read(ReadInput {
        app: "crm",
        install: "inst-1",
        context: None,
        campaign: "welcome",
        work: None,
        content: Some(&content),
        readiness: Some(&facts),
        access: Access::Authorized,
        expected_revision: None,
    });
    assert_eq!(reply["state"], "unavailable");
    assert_eq!(reply["revision"], Value::Null);
    assert_eq!(reply["assignment"], Value::Null);
    assert_eq!(reply["due_at"], Value::Null);
    assert_eq!(reply["lifecycle"], Value::Null);
    assert_eq!(
        reply["unavailable"],
        json!([
            "assignee",
            "assigned_by",
            "assigned_at",
            "due_at",
            "status",
            "blocked_reason"
        ])
    );
    assert_eq!(reply["next_decision"]["key"], "audience");
    assert_eq!(reply["identity"], "crm:inst-1:-:welcome");
    assert_eq!(reply["content_revision"], 4);
}

#[test]
fn partial_records_list_exactly_the_values_they_do_not_have() {
    let sparse = WorkRecord {
        assignee: None,
        assigned_by: None,
        assigned_at: None,
        due_at: None,
        status: None,
        ..record()
    };
    let facts = ready();
    let reply = read(ReadInput {
        app: "crm",
        install: "inst-1",
        context: None,
        campaign: "welcome",
        work: Some(&sparse),
        content: None,
        readiness: Some(&facts),
        access: Access::Authorized,
        expected_revision: None,
    });
    assert_eq!(reply["state"], "ok");
    assert_eq!(
        reply["unavailable"],
        json!(["assignee", "assigned_by", "assigned_at", "due_at", "status"])
    );
    let no_readiness = read(ReadInput {
        app: "crm",
        install: "inst-1",
        context: None,
        campaign: "welcome",
        work: Some(&record()),
        content: None,
        readiness: None,
        access: Access::Authorized,
        expected_revision: None,
    });
    assert_eq!(no_readiness["state"], "partial");
    assert_eq!(no_readiness["next_decision"], Value::Null);
    assert_eq!(no_readiness["unavailable"], json!(["next_decision"]));
}

#[test]
fn forbidden_and_stale_reads_refuse_with_no_values() {
    let content = content();
    let facts = ready();
    let work = record();
    let forbidden = read(ReadInput {
        app: "crm",
        install: "inst-1",
        context: None,
        campaign: "welcome",
        work: Some(&work),
        content: Some(&content),
        readiness: Some(&facts),
        access: Access::Forbidden,
        expected_revision: None,
    });
    assert_eq!(forbidden["state"], "forbidden");
    assert_eq!(forbidden["refusal"]["code"], "forbidden");
    for key in [
        "revision",
        "content_revision",
        "content",
        "assignment",
        "due_at",
        "lifecycle",
        "next_decision",
    ] {
        assert_eq!(forbidden[key], Value::Null, "{key} must not leak");
    }
    assert!(forbidden["unavailable"]
        .as_array()
        .unwrap()
        .iter()
        .any(|value| value == "next_decision"));

    let stale = read(ReadInput {
        app: "crm",
        install: "inst-1",
        context: None,
        campaign: "welcome",
        work: Some(&work),
        content: Some(&content),
        readiness: Some(&facts),
        access: Access::Authorized,
        expected_revision: Some(0),
    });
    assert_eq!(stale["state"], "stale");
    assert_eq!(stale["refusal"]["code"], "stale_revision");
    // Revision tokens only — never the content facts or recorded values.
    assert_eq!(stale["revision"], 1);
    assert_eq!(stale["content_revision"], 4);
    for key in [
        "content",
        "assignment",
        "due_at",
        "lifecycle",
        "next_decision",
    ] {
        assert_eq!(stale[key], Value::Null, "{key} must not leak");
    }

    let current = read(ReadInput {
        app: "crm",
        install: "inst-1",
        context: None,
        campaign: "welcome",
        work: Some(&work),
        content: Some(&content),
        readiness: Some(&facts),
        access: Access::Authorized,
        expected_revision: Some(1),
    });
    assert_eq!(current["state"], "ok");
}

#[test]
fn identical_campaign_ids_in_different_sources_never_collide() {
    let a = identity("crm", "inst-a", None, "welcome");
    let b = identity("crm", "inst-b", None, "welcome");
    let c = identity("crm", "inst-a", Some("ctx-1"), "welcome");
    assert_eq!(a, "crm:inst-a:-:welcome");
    assert_ne!(a, b);
    assert_ne!(a, c);
    assert_eq!(link("crm", "welcome"), "crm:campaigns/welcome");
}

#[test]
fn facts_body_is_the_closed_show_shape() {
    let content = content();
    let work = record();
    let facts = facts_json(
        "crm",
        "inst-1",
        Some("ctx-1"),
        "welcome",
        Some(&work),
        Some(&content),
    );
    let keys: Vec<&str> = facts
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        ["campaign_id", "content", "contract", "source", "work"]
    );
    assert_eq!(facts["work"].as_object().unwrap().len(), 9);
    assert_eq!(facts["content"], json!({"revision": 4, "digest": DIGEST}));
    let empty = facts_json("crm", "inst-1", Some("ctx-1"), "welcome", None, None);
    assert_eq!(empty["work"], Value::Null);
    assert_eq!(empty["content"], Value::Null);
}

#[test]
fn instants_are_utc_and_out_of_range_stamps_refuse() {
    assert!(is_instant(AT));
    assert!(is_instant("2026-10-25T09:00:00Z"));
    assert!(!is_instant("2026-10-25T09:00:00+01:00"));
    assert!(!is_instant("yesterday"));
    assert_eq!(
        instant(1_792_920_600.0).unwrap(),
        "2026-10-25T09:30:00.000Z"
    );
    assert!(instant(f64::INFINITY).is_err());
}
