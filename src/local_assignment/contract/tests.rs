use super::*;

fn base_assignment() -> Value {
    json!({
        "version": VERSION,
        "assignment_id": "hla_00000000-0000-4000-8000-000000000001",
        "organization_id": "ws_1",
        "issue_id": "CAD-2746",
        "action": "dispatch",
        "execution": "local",
        "state": "queued",
        "generation": 1,
        "claim_id": null,
        "target": "usr_1",
        "created_by_subject_id": "usr_owner",
        "client_agent_id": null,
        "guidance": null,
        "reported_head_sha": null,
        "text": null,
    })
}

#[test]
fn cad2746_parses_target_agent_and_validated_spawn_spec() {
    let mut seat = base_assignment();
    seat["target_agent_id"] = json!("lag_00000000-0000-4000-8000-000000000002");
    let parsed_seat = parse_assignment(&seat).expect("seat assignment parses");
    assert_eq!(
        parsed_seat.target_agent_id.as_deref(),
        Some("lag_00000000-0000-4000-8000-000000000002")
    );
    assert!(parsed_seat.spawn.is_none());

    let mut spawn = base_assignment();
    spawn["spawn"] = json!({
        "runner_id": "lri_00000000-0000-4000-8000-000000000003",
        "provider": "omp",
        "model": "sonnet-4",
        "effort": "high",
        "repo": "fav-limited/cadence",
        "profile_id": "ap_2ca20330f4db4195",
    });
    let parsed_spawn = parse_assignment(&spawn).expect("spawn assignment parses");
    let spec = parsed_spawn.spawn.expect("spawn populated");
    assert_eq!(spec.provider, "omp");
    assert_eq!(spec.repo, "fav-limited/cadence");
    assert_eq!(spec.effort.as_deref(), Some("high"));
}

#[test]
fn cad2746_refuses_forbidden_paths_and_traversal_in_spawn_repo() {
    for bad_repo in [
        "/etc/passwd",
        "../escape",
        "foo/../../bar",
        "~/repo",
        "a\\b",
    ] {
        let mut row = base_assignment();
        row["spawn"] = json!({
            "runner_id": "lri_00000000-0000-4000-8000-000000000003",
            "provider": "omp",
            "repo": bad_repo,
        });
        assert!(
            parse_assignment(&row).is_err(),
            "must refuse repo '{bad_repo}'"
        );
    }

    let mut bad_guidance = base_assignment();
    bad_guidance["guidance"] = json!({"repo": "/host/path"});
    assert!(
        parse_assignment(&bad_guidance).is_err(),
        "forbidden_path_key must remain active outside spawn"
    );

    let mut bad_top = base_assignment();
    bad_top["repo"] = json!("any");
    assert!(
        parse_assignment(&bad_top).is_err(),
        "top-level repo key remains forbidden"
    );
}

#[test]
fn cad2777_parses_resume_spec_and_announces_daemon_resume() {
    assert!(CLIENT_FEATURES
        .split(',')
        .any(|feat| feat == "daemon-resume"));

    let mut row = base_assignment();
    row["action"] = json!("resume");
    row["resume"] = json!({
        "runner_id": "lri_00000000-0000-4000-8000-000000000003",
        "prior_assignment_id": "hla_00000000-0000-4000-8000-000000000010",
        "lane_alias": "omp-abc123",
        "model": "sonnet-4",
        "effort": "high",
    });
    let parsed = parse_assignment(&row).expect("resume assignment parses");
    assert_eq!(parsed.action, "resume");
    let spec = parsed.resume.as_ref().expect("resume populated");
    assert_eq!(
        spec.prior_assignment_id.as_deref(),
        Some("hla_00000000-0000-4000-8000-000000000010")
    );
    assert_eq!(spec.lane_alias.as_deref(), Some("omp-abc123"));
    assert_eq!(spec.model.as_deref(), Some("sonnet-4"));
    assert_eq!(spec.effort.as_deref(), Some("high"));
    assert_eq!(parsed.to_json()["resume"]["lane_alias"], "omp-abc123");

    // action=resume without resume spec refuses
    let mut missing_spec = base_assignment();
    missing_spec["action"] = json!("resume");
    assert!(parse_assignment(&missing_spec).is_err());

    // resume with unknown key or forbidden path key refuses
    let mut bad_field = row.clone();
    bad_field["resume"]["worktree"] = json!("/tmp/evil");
    assert!(parse_assignment(&bad_field).is_err());

    // resume with no locator refuses
    let mut no_locator = base_assignment();
    no_locator["action"] = json!("resume");
    no_locator["resume"] = json!({
        "runner_id": "lri_00000000-0000-4000-8000-000000000003",
    });
    assert!(parse_assignment(&no_locator).is_err());

    // resume + spawn combined refuses
    let mut both = row;
    both["spawn"] = json!({
        "runner_id": "lri_00000000-0000-4000-8000-000000000003",
        "provider": "omp",
        "repo": "fav-limited/cadence",
    });
    assert!(parse_assignment(&both).is_err());
}

#[test]
fn cad3010_parses_pinned_review_spawn_and_keeps_bare_review_refused() {
    assert!(CLIENT_FEATURES
        .split(',')
        .any(|feat| feat == "work-kind.review"));

    let mut pinned = base_assignment();
    pinned["kind"] = json!("review");
    pinned["spawn"] = json!({
        "runner_id": "lri_00000000-0000-4000-8000-000000000003",
        "provider": "omp",
        "repo": "favcrm/cadence",
        "profile_id": "ap_1d02f4ed-601b-4439-8572-27e6d5b7e5ba",
        "review_id": "revjob_00000000-0000-4000-8000-000000000099",
        "slot": "refactor",
        "target": "pr:favcrm/cadence#2380@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "brief": "Check diff correctness",
    });
    let parsed = parse_assignment(&pinned).expect("pinned review parses");
    assert!(parsed.is_pinned_review());
    assert_eq!(
        parsed.spawn.as_ref().and_then(|s| s.review_id.as_deref()),
        Some("revjob_00000000-0000-4000-8000-000000000099")
    );

    let mut bare_review = base_assignment();
    bare_review["kind"] = json!("review");
    let parsed_bare = parse_assignment(&bare_review).expect("bare review parses safely");
    assert!(!parsed_bare.is_pinned_review());
    assert_eq!(
        parsed_bare.work_kind_refusal().unwrap().code(),
        Some("unsupported_work_kind")
    );

    let mut bad_review_id = pinned.clone();
    bad_review_id["spawn"]["review_id"] = json!("not_a_review_job");
    assert!(parse_assignment(&bad_review_id).is_err());

    // CAD-3030: agy harness is also accepted for pinned reviews.
    let mut agy_pinned = pinned;
    agy_pinned["spawn"]["provider"] = json!("agy");
    let parsed_agy = parse_assignment(&agy_pinned).expect("agy pinned review parses");
    assert!(parsed_agy.is_pinned_review());
    assert_eq!(VALID_SPAWN_HARNESSES[0], "agy");
}

#[test]
fn cad3030_parses_task_bundle_and_rejects_custody_keys() {
    assert!(CLIENT_FEATURES.split(',').any(|feat| feat == "task-bundle"));
    assert!(CLIENT_FEATURES
        .split(',')
        .any(|feat| feat == "review-scoped-credential"));

    let valid_bundle = json!({
        "schema_version": "cadence-task-bundle.v1",
        "assignment_kind": "reviewer",
        "assignment_id": "hla_00000000-0000-4000-8000-000000000001",
        "organization_id": "ws_1",
        "project": "cadence",
        "issue_id": "CAD-3030",
        "target": "pr:favcrm/cadence#2400@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "slot": "spec",
        "brief": "Verify spec compliance",
        "profile": {
            "id": "ap_1",
            "revision": 1,
            "name": "Spec Reviewer",
            "role": "reviewer",
            "responsibilities": "Review specs",
            "skills": ["code-review"],
            "model": "gemini-3-pro",
        },
        "context": {
            "project": { "key": "cadence", "name": "Cadence", "preset": "software", "goal": "Ship" },
            "ticket": {
                "id": "CAD-3030",
                "title": "Unified Task Bundle",
                "status": "in_progress",
                "body": "Body text",
                "acceptance": { "done": 1, "total": 4 }
            },
            "company": { "available": true, "summary": "Company summary", "soul": "Be crisp" },
            "prior_reviews": []
        },
        "skills": {
            "untrusted": true,
            "skills": [{
                "name": "code-review",
                "description": "Review",
                "body": "Do review",
                "references": [{ "path": "references/guide.md", "content": "guide" }],
                "version": "sha256:abc"
            }],
            "truncated": false
        },
        "memory": {
            "untrusted": true,
            "profile": {
                "available": true,
                "pages": [{ "path": "agents/ap_1/memory/notes.md", "rev": "r1", "text": "note" }]
            },
            "project": { "available": false, "reason": "empty" }
        },
        "subagent_policy": {
            "allowed": true,
            "mode": "native_read_only",
            "max_depth": 1,
            "notes": "Read-only subagents only"
        }
    });

    let mut row = base_assignment();
    row["task_bundle"] = valid_bundle.clone();
    let parsed = parse_assignment(&row).expect("valid task_bundle parses");
    assert_eq!(parsed.task_bundle.as_ref(), Some(&valid_bundle));

    // Forbidden local-custody keys anywhere inside task_bundle refuse.
    for bad_key in [
        "cwd",
        "worktree",
        "filesystem",
        "result_custody",
        "presence",
        "attempt",
        "target_user_id",
        "bundle",
    ] {
        let mut bad_row = row.clone();
        bad_row["task_bundle"]["context"][bad_key] = json!("evil");
        assert!(
            parse_assignment(&bad_row).is_err(),
            "must reject {bad_key} in task_bundle"
        );
    }

    // `path` outside memory pages / skill references refuses.
    let mut bad_path = row.clone();
    bad_path["task_bundle"]["context"]["path"] = json!("/etc/passwd");
    assert!(parse_assignment(&bad_path).is_err());

    // Traversal inside memory page path refuses.
    let mut bad_mem_path = row.clone();
    bad_mem_path["task_bundle"]["memory"]["profile"]["pages"][0]["path"] =
        json!("../../etc/passwd");
    assert!(parse_assignment(&bad_mem_path).is_err());

    // Wrong schema_version refuses.
    let mut bad_ver = row.clone();
    bad_ver["task_bundle"]["schema_version"] = json!("cadence-task-bundle.v0");
    assert!(parse_assignment(&bad_ver).is_err());

    // Non-array references with custody keys must refuse.
    let mut bad_refs = row.clone();
    bad_refs["task_bundle"]["skills"]["skills"][0]["references"] =
        json!({"cwd": "/etc", "path": "/etc/passwd"});
    assert!(parse_assignment(&bad_refs).is_err());

    // Sibling custody keys on skills / memory / memory area (even unavailable) must refuse.
    let mut bad_skills_extra = row.clone();
    bad_skills_extra["task_bundle"]["skills"]["cwd"] = json!("/evil");
    assert!(parse_assignment(&bad_skills_extra).is_err());

    let mut bad_mem_extra = row.clone();
    bad_mem_extra["task_bundle"]["memory"]["cwd"] = json!("/evil");
    assert!(parse_assignment(&bad_mem_extra).is_err());

    let mut bad_area_extra = row;
    bad_area_extra["task_bundle"]["memory"]["project"]["cwd"] = json!("/evil");
    assert!(parse_assignment(&bad_area_extra).is_err());
}
