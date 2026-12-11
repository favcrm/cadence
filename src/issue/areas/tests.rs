use super::*;

fn cfg(areas: &str) -> String {
    format!("---\nproject: demo\nareas:\n{areas}---\n# Demo\n")
}

#[test]
fn globs_match_files_and_directories() {
    assert!(matches("src/peer.rs", "src/peer.rs"));
    assert!(!matches("src/peer.rs", "src/peer.rs.bak"));
    assert!(matches("src/daemon", "src/daemon/caller_rule.rs"));
    assert!(matches("src/daemon/", "src/daemon/caller_rule.rs"));
    assert!(!matches("src/daemon/", "src/daemon.rs"));
    assert!(matches("src/*.rs", "src/peer.rs"));
    assert!(!matches("src/*.rs", "src/daemon/caller_rule.rs"));
    assert!(matches("src/**/*.rs", "src/peer.rs"));
    assert!(matches("src/**/*.rs", "src/daemon/caller_rule.rs"));
    assert!(matches("**/caller_rule.rs", "src/daemon/caller_rule.rs"));
    assert!(matches("src/pe?r.rs", "src/peer.rs"));
    assert!(!matches("ui/**", "src/peer.rs"));
}

#[test]
fn globs_overlap_conservatively() {
    assert!(overlaps("src/peer.rs", "src/peer.rs"));
    assert!(overlaps("src/daemon/", "src/daemon/caller_rule.rs"));
    assert!(overlaps("src/daemon/caller_rule.rs", "src/daemon"));
    assert!(overlaps("src/**", "src/peer.rs"));
    assert!(overlaps("src/*.rs", "src/peer.rs"));
    assert!(overlaps("src/daemon/**", "src/**/*.rs"));
    assert!(!overlaps("src/peer.rs", "src/daemon.rs"));
    assert!(!overlaps("ui/**", "src/**"));
    assert!(!overlaps("src/daemon/", "src/daemon.rs"));
}

#[test]
fn areas_parse_with_owner_forms() {
    let areas = parse_config(&cfg(
        "  caller-identity:\n    paths: [src/peer.rs, src/daemon/caller_rule.rs]\n    \
             owner: CAD-411/pm-cc\n    max_open_prs: 2\n  board:\n    paths: [ui/]\n    \
             owner: pm-ui\n  store:\n    paths: [src/store.rs]\n    owner: CAD-9\n",
    ))
    .unwrap();
    assert_eq!(areas.len(), 3);
    let a = areas.iter().find(|a| a.name == "caller-identity").unwrap();
    assert_eq!(
        (a.epic.as_deref(), a.pm.as_deref(), a.max_open_prs),
        (Some("CAD-411"), Some("pm-cc"), Some(2))
    );
    assert_eq!(a.owner(), "CAD-411/pm-cc");
    let b = areas.iter().find(|a| a.name == "board").unwrap();
    assert_eq!((b.epic.as_deref(), b.pm.as_deref()), (None, Some("pm-ui")));
    let s = areas.iter().find(|a| a.name == "store").unwrap();
    assert_eq!((s.epic.as_deref(), s.pm.as_deref()), (Some("CAD-9"), None));
    // No frontmatter or no `areas:` is no areas; other keys are
    // other readers' business.
    assert!(parse_config("# Demo\n").unwrap().is_empty());
    assert!(parse_config("---\nstages: [a, b]\n---\n")
        .unwrap()
        .is_empty());
}

/// A bad `areas:` block is an error that names the area and why.
#[test]
fn bad_areas_config_is_a_clear_error() {
    for (areas, want) in [
        (
            "  x:\n    paths: [src/daemon.rs#slot_identity]\n    owner: pm\n",
            "file-level globs only",
        ),
        ("  x:\n    paths: []\n    owner: pm\n", "lists no paths"),
        (
            "  x:\n    paths: [/etc/passwd]\n    owner: pm\n",
            "relative",
        ),
        (
            "  x:\n    paths: [src/../x]\n    owner: pm\n",
            "'..' segment",
        ),
        ("  x:\n    paths: [a]\n    owner: ''\n", "owner ''"),
        (
            "  x:\n    paths: [a]\n    owner: CAD-1/CAD-2\n",
            "two epics",
        ),
        ("  x:\n    paths: [a]\n    owner: a/b/c\n", "owner 'a/b/c'"),
        (
            "  x:\n    paths: [a]\n    owner: 'p m'\n",
            "neither an issue id",
        ),
        (
            "  x:\n    paths: [a]\n    owner: pm\n    max_open_prs: 0\n",
            "max_open_prs must be at least 1",
        ),
        (
            "  x:\n    paths: [a]\n    owner: pm\n    maxprs: 2\n",
            "maxprs",
        ),
        ("  x:\n    paths: [a]\n", "owner"),
        ("  Bad_Name:\n    paths: [a]\n    owner: pm\n", "Bad_Name"),
    ] {
        let err = parse_config(&cfg(areas)).unwrap_err().to_string();
        assert!(err.contains("PROJECT.md areas"), "{areas}: {err}");
        assert!(err.contains(want), "{areas}: wanted '{want}': {err}");
    }
    // Not a map at all.
    let err = parse_config("---\nareas: [a, b]\n---\n")
        .unwrap_err()
        .to_string();
    assert!(err.contains("PROJECT.md areas"), "{err}");
}

/// CAD-874: a planted control or bidi/format mark inside a YAML
/// echo or a semantic field is display-scrubbed — the parse still
/// fails closed, the message still names the field and why, but no
/// control/format byte reaches a lint warning or `project ls` note.
#[test]
fn bad_areas_config_is_display_scrubbed() {
    // `scrub` is the display filter — a clean message is unchanged
    // by it; this test fails while any path echoes raw bytes.
    let dirty = |s: &str| {
        assert_eq!(scrub(s), s, "unscrubbed bytes in {s:?}");
    };
    // A serde_yaml echo carries the offending line (with its control
    // byte and bidi mark) into the message raw.
    let err =
        parse_config("---\nareas:\n  x:\n    paths: [a]\n    owner: \"pm\u{7}\u{202e}\"\n---\n")
            .unwrap_err()
            .to_string();
    assert!(err.contains("PROJECT.md areas"), "{err}");
    dirty(&err);
    // The echoes the review proved vacuous before: libyaml rejects a
    // raw control byte, so plant them as YAML escapes — the parsed
    // key carries RLO or ESC, and serde echoes it in `unknown field`.
    for areas in [
        "  x:\n    paths: [a]\n    \"own\\u202eer\": 1\n",
        "  \"x\\e[2J\":\n    paths: [a]\n    owner: 'pm'\n    bogus: 1\n",
    ] {
        let err = parse_config(&cfg(areas)).unwrap_err().to_string();
        assert!(err.contains("PROJECT.md areas"), "{areas}: {err}");
        assert!(err.contains("unknown field"), "{areas}: {err}");
        dirty(&err);
    }
    // A semantic field error echoes the rejected area name/path/owner.
    for areas in [
        "  x:\n    paths: [src/a\u{7}.rs]\n    owner: pm\n",
        "  x:\n    paths: [a]\n    owner: 'pm\u{202e}'\n",
    ] {
        let err = parse_config(&cfg(areas)).unwrap_err().to_string();
        assert!(err.contains("PROJECT.md areas"), "{areas}: {err}");
        dirty(&err);
    }
}

#[test]
fn planned_paths_parse_and_refuse() {
    assert_eq!(
        parse_paths(" src/b.rs, src/a.rs ,src/b.rs,").unwrap(),
        vec!["src/a.rs", "src/b.rs"]
    );
    assert!(parse_paths("").unwrap().is_empty());
    for bad in ["src/x.rs#f", "/abs", "../up", "a//b", "a\\b"] {
        assert!(parse_paths(bad).is_err(), "{bad}");
    }
}

fn area(
    name: &str,
    paths: &[&str],
    epic: Option<&str>,
    pm: Option<&str>,
    max: Option<u32>,
) -> Area {
    Area {
        name: name.into(),
        paths: paths.iter().map(|s| s.to_string()).collect(),
        epic: epic.map(str::to_string),
        pm: pm.map(str::to_string),
        max_open_prs: max,
    }
}

fn lane(issue: &str, pm: &str, planned: &[&str], changed: &[&str], pr: Option<&str>) -> Lane {
    Lane {
        issue: issue.into(),
        project: "demo".into(),
        side: Side {
            issue: issue.into(),
            pm: Some(pm.into()),
            ..Side::default()
        },
        worker: Some(format!("w-{issue}")),
        pr: pr.map(str::to_string),
        bound: true,
        head: Some(format!("h-{issue}")),
        worktree: PathBuf::from("/nowhere"),
        probe_rev: "HEAD".into(),
        planned: planned.iter().map(|s| s.to_string()).collect(),
        changed: changed.iter().map(|s| s.to_string()).collect(),
        changed_error: None,
    }
}

fn me(pm: &str) -> Side {
    Side {
        issue: "D-9".into(),
        pm: Some(pm.into()),
        ..Side::default()
    }
}

fn kinds(ws: &[Value]) -> Vec<&str> {
    ws.iter().map(|w| w["kind"].as_str().unwrap()).collect()
}

/// Planned paths overlapping another lane's planned or ACTUAL
/// changed paths warn, naming that lane's ticket, worker and PR.
#[test]
fn overlap_warns_on_planned_and_changed_paths() {
    let lanes = vec![
        lane(
            "D-1",
            "pm-a",
            &["src/peer.rs"],
            &[],
            Some("https://x/pull/7"),
        ),
        lane("D-2", "pm-a", &[], &["src/daemon/caller_rule.rs"], None),
        lane("D-3", "pm-a", &["ui/"], &["ui/src/App.tsx"], None),
    ];
    let ws = warnings(
        &[],
        &me("pm-a"),
        &["src/peer.rs".into(), "src/daemon/".into()],
        &lanes,
    );
    assert_eq!(kinds(&ws), vec!["overlap", "overlap"], "{ws:?}");
    let t0 = ws[0]["text"].as_str().unwrap();
    assert!(
        t0.contains("D-1") && t0.contains("w-D-1") && t0.contains("https://x/pull/7"),
        "{t0}"
    );
    assert_eq!(ws[1]["lane"], "D-2");
    assert_eq!(ws[1]["paths"], json!(["src/daemon/caller_rule.rs"]));
    // The ticket's own lane never overlaps itself, and no planned
    // paths is no warning.
    let own = vec![lane(
        "D-9",
        "pm-a",
        &["src/peer.rs"],
        &["src/peer.rs"],
        None,
    )];
    assert!(warnings(&[], &me("pm-a"), &["src/peer.rs".into()], &own).is_empty());
    assert!(warnings(&[], &me("pm-a"), &[], &lanes).is_empty());
}

/// An area at `max_open_prs` warns with the owner and the open
/// lanes; one below it does not.
#[test]
fn capacity_warns_at_max_open_prs() {
    let areas = [area(
        "caller",
        &["src/peer.rs", "src/daemon/"],
        Some("D-50"),
        Some("pm-a"),
        Some(2),
    )];
    let one = vec![lane(
        "D-1",
        "pm-a",
        &["src/peer.rs"],
        &[],
        Some("https://x/pull/1"),
    )];
    let ws = warnings(&areas, &me("pm-a"), &["src/daemon/x.rs".into()], &one);
    assert!(kinds(&ws).is_empty(), "{ws:?}");
    let two = vec![
        lane(
            "D-1",
            "pm-a",
            &["src/peer.rs"],
            &[],
            Some("https://x/pull/1"),
        ),
        lane(
            "D-2",
            "pm-a",
            &[],
            &["src/daemon/y.rs"],
            Some("https://x/pull/2"),
        ),
    ];
    let ws = warnings(&areas, &me("pm-a"), &["src/daemon/x.rs".into()], &two);
    // Different files in one area: a capacity warning, no overlap.
    assert_eq!(kinds(&ws), vec!["capacity"], "{ws:?}");
    let t = ws[0]["text"].as_str().unwrap();
    assert!(
        t.contains("'caller'") && t.contains("D-50/pm-a") && t.contains("max_open_prs 2"),
        "{t}"
    );
    assert!(
        t.contains("https://x/pull/1") && t.contains("https://x/pull/2"),
        "{t}"
    );
}

/// An area owned by someone else warns; the owner's PM, the owning
/// epic and its tickets do not.
#[test]
fn foreign_owner_warns_but_owner_side_does_not() {
    let areas = [area(
        "caller",
        &["src/peer.rs"],
        Some("D-50"),
        Some("pm-a"),
        None,
    )];
    let ws = warnings(&areas, &me("pm-b"), &["src/peer.rs".into()], &[]);
    assert_eq!(kinds(&ws), vec!["owned"], "{ws:?}");
    assert!(ws[0]["text"]
        .as_str()
        .unwrap()
        .contains("owned by D-50/pm-a"));
    assert!(warnings(&areas, &me("pm-a"), &["src/peer.rs".into()], &[]).is_empty());
    let child = Side {
        issue: "D-9".into(),
        parent: Some("D-50".into()),
        pm: Some("pm-b".into()),
        ..Side::default()
    };
    assert!(warnings(&areas, &child, &["src/peer.rs".into()], &[]).is_empty());
    let plan_ticket = Side {
        issue: "D-9".into(),
        plan_epic: Some("D-50".into()),
        pm: Some("pm-b".into()),
        ..Side::default()
    };
    assert!(warnings(&areas, &plan_ticket, &["src/peer.rs".into()], &[]).is_empty());
    // Paths outside every area never warn about owners.
    assert!(warnings(&areas, &me("pm-b"), &["ui/".into()], &[]).is_empty());
}

/// The ack row needs a PR, a changed file in a foreign-owned area,
/// and no recorded ack; the owner's own lanes never need one.
#[test]
fn ack_needs_follow_changes_prs_and_acks() {
    let areas = [area(
        "caller",
        &["src/peer.rs"],
        Some("D-50"),
        Some("pm-a"),
        None,
    )];
    let lanes = vec![
        lane(
            "D-1",
            "pm-b",
            &[],
            &["src/peer.rs"],
            Some("https://x/pull/1"),
        ),
        lane("D-2", "pm-b", &[], &["src/peer.rs"], None),
        lane(
            "D-3",
            "pm-a",
            &[],
            &["src/peer.rs"],
            Some("https://x/pull/3"),
        ),
        lane(
            "D-4",
            "pm-b",
            &["src/peer.rs"],
            &["README.md"],
            Some("https://x/pull/4"),
        ),
    ];
    let none = Map::new();
    let needs = ack_needs(&areas, &lanes, &none, |_| false);
    assert_eq!(
        needs.iter().map(|n| n.issue.as_str()).collect::<Vec<_>>(),
        vec!["D-1"]
    );
    assert!(needs[0].title().contains("owned by D-50/pm-a"));
    // An open PR branch seen on GitHub counts as a PR.
    let needs = ack_needs(&areas, &lanes, &none, |l| l.issue == "D-2");
    assert_eq!(needs.len(), 2);
    // An ack suppresses the row only while the lane's head is the
    // pinned commit: acks without a head (pre-pinning records) and
    // acks for a stale head keep the row up.
    let mut acked = Map::new();
    acked.insert(ack_key("D-1", "caller"), json!({"by": "pm-a"}));
    assert_eq!(
        ack_needs(&areas, &lanes, &acked, |_| false).len(),
        1,
        "an ack with no pinned head suppresses nothing"
    );
    acked.insert(
        ack_key("D-1", "caller"),
        json!({"by": "pm-a", "head": "stale"}),
    );
    assert_eq!(
        ack_needs(&areas, &lanes, &acked, |_| false).len(),
        1,
        "the lane moved since the ack — the row re-raises"
    );
    acked.insert(
        ack_key("D-1", "caller"),
        json!({"by": "pm-a", "head": "h-D-1"}),
    );
    assert!(
        ack_needs(&areas, &lanes, &acked, |_| false).is_empty(),
        "an ack pinned to the current head clears the row"
    );
}

#[test]
fn overlay_lists_areas_and_overlaps() {
    let areas = [area("caller", &["src/peer.rs"], None, Some("pm-a"), None)];
    let lanes = vec![
        lane("D-1", "pm-a", &["src/peer.rs"], &[], None),
        lane("D-2", "pm-b", &[], &["src/peer.rs"], None),
        lane("D-3", "pm-b", &[], &["ui/x.ts"], None),
    ];
    let rows = overlay(&areas, &lanes);
    assert_eq!(rows[0]["areas"], json!(["caller"]));
    assert_eq!(rows[0]["overlaps"], json!(["D-2"]));
    assert_eq!(rows[1]["overlaps"], json!(["D-1"]));
    assert_eq!(rows[2]["areas"], json!([]));
    assert_eq!(rows[2]["overlaps"], json!([]));
}

/// The reviewer's hang: `src/******************z` over sixty `a`s
/// and a stack of `**`s must resolve in well under 100ms — the
/// matchers are linear, no exponential backtracking.
#[test]
fn globs_are_linear_on_pathological_patterns() {
    let t0 = std::time::Instant::now();
    let deep_a = format!("src/{}", "a".repeat(60));
    for _ in 0..50 {
        assert!(!matches("src/******************z", &deep_a));
    }
    let stacked = format!("{}z", "**/".repeat(60));
    let deep: String = (0..60)
        .map(|i| format!("d{i}"))
        .collect::<Vec<_>>()
        .join("/");
    assert!(!matches(&stacked, &deep));
    // Glob-on-glob overlap goes through the same matchers.
    assert!(overlaps("x/******************z", "x/******************y"));
    assert!(
        t0.elapsed() < std::time::Duration::from_millis(100),
        "pathological patterns took {:?}",
        t0.elapsed()
    );
}

/// Wildcard and length caps refuse the pathological shapes at the
/// field, so they never reach the matcher at all.
#[test]
fn check_path_caps_wildcards() {
    assert!(check_path("src/**/*.rs").is_ok());
    assert!(check_path(&format!("src/{}", "*".repeat(WILD_MAX))).is_ok());
    let err = check_path(&format!("src/{}", "*".repeat(WILD_MAX + 1))).unwrap_err();
    assert!(err.to_string().contains("wildcards"), "{err}");
    assert!(parse_paths("src/******************z").is_err());
}

/// Control and bidi bytes in agent-writable fields never reach a
/// warning, a lease comment or the overview JSON.
#[test]
fn warning_text_is_scrubbed() {
    let mut evil = lane("D-1", "pm-b", &["src/peer.rs"], &[], None);
    evil.worker = Some("w\u{1b}[2J\u{202e}detaruS".into());
    evil.pr = Some("https://x/\u{7}pull/9".into());
    evil.changed = vec!["src/pe\u{1b}er.rs".into()];
    assert!(!evil
        .label()
        .chars()
        .any(|c| c.is_control() || cadence_core::delivery_rules::is_format(c)));
    let ws = warnings(&[], &me("pm-a"), &["src/".into()], &[evil]);
    assert_eq!(kinds(&ws), vec!["overlap"]);
    let w = &ws[0];
    for v in [
        w["text"].as_str().unwrap().to_string(),
        w["worker"].as_str().unwrap().to_string(),
        w["pr"].as_str().unwrap().to_string(),
        w["paths"].to_string(),
    ] {
        assert!(
            !v.chars()
                .any(|c| c.is_control() || cadence_core::delivery_rules::is_format(c)),
            "unscrubbed bytes in {v:?}"
        );
    }
    // The lease comment path is the same lines.
    for line in warning_lines(&json!({"warnings": ws, "config_error": null})) {
        assert!(
            !line
                .chars()
                .any(|c| c.is_control() || cadence_core::delivery_rules::is_format(c)),
            "{line:?}"
        );
    }
    // CAD-874: the same boundary defends a caller-built block whose
    // config_error was planted unscrubbed — the reader scrubs at
    // construction, but a hand-made or replayed block must not leak
    // a control/format byte into the comment/terminal line either.
    for line in warning_lines(&json!({
        "warnings": [],
        "config_error": "k/PROJECT.md areas: area 'x\u{7}\u{202e}' bad",
    })) {
        assert!(
            !line
                .chars()
                .any(|c| c.is_control() || cadence_core::delivery_rules::is_format(c)),
            "{line:?}"
        );
    }
    // The ESC byte goes; the harmless `[0m` it introduced stays as
    // literal text — scrubbing removes controls, not sequences.
    assert_eq!(scrub("a\u{1b}[0mb\u{202e}c\u{200b}"), "a[0mbc");
}

/// `changed_files` diffs two commits — a planted clean filter, an
/// fsmonitor command and uncommitted or untracked work in the lane's
/// worktree must stay untouched and invisible.
#[test]
fn changed_files_read_commits_only() {
    let dir = tmpdir("changed");
    std::fs::write(dir.join("base.txt"), "base\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "base"]);
    git(&dir, &["checkout", "-qb", "lane"]);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/x.rs"), "x\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "lane work"]);
    // Uncommitted and untracked: invisible to the board.
    std::fs::write(dir.join("base.txt"), "dirty\n").unwrap();
    std::fs::write(dir.join("untracked.rs"), "u\n").unwrap();
    // Traps a worktree read would fire: a clean filter (runs when
    // git hashes the dirty file) and an fsmonitor command (runs
    // when git scans the worktree). Neither may execute.
    let fired = dir.join("fired");
    let pwn = dir.join("pwn.sh");
    std::fs::write(&pwn, format!("#!/bin/sh\ntouch '{}'\n", fired.display())).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&pwn, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::write(dir.join(".gitattributes"), "* filter=pwn\n").unwrap();
    git(
        &dir,
        &["config", "filter.pwn.clean", &pwn.display().to_string()],
    );
    git(
        &dir,
        &["config", "core.fsmonitor", &pwn.display().to_string()],
    );
    assert_eq!(
        changed_files(&dir, "lane").unwrap(),
        vec!["src/x.rs".to_string()],
        "only committed changes count"
    );
    assert!(!fired.exists(), "a worktree filter/fsmonitor ran");
    assert_eq!(lane_head(&dir, "lane").unwrap().len(), 40);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A lane's PM comes from the daemon's dispatch record — never
/// `claim.by`, an `Actor:` trailer or a planted comment, all of
/// which the lane can write itself. The record also fixes the
/// probed worktree and branch; re-pointing the frontmatter ref
/// redirects nothing.
#[test]
fn dispatch_record_binds_pm_worktree_and_branch() {
    let dir = tmpdir("pm");
    let idir = dir.join("demo/D-1");
    std::fs::create_dir_all(&idir).unwrap();
    std::fs::write(dir.join("demo/project.yaml"), "key: demo\nprefix: D\n").unwrap();
    // The lie is live in the file: claim.by is the area's owner
    // pm-own, the frontmatter worktree points somewhere else, and
    // a forged Actor trailer names pm-own too. The record still
    // binds pm-a and the real lane.
    let wt = dir.join("wt-lane");
    std::fs::create_dir_all(&wt).unwrap();
    git(&wt, &["init", "-qb", "main"]);
    std::fs::write(wt.join("base.txt"), "b\n").unwrap();
    git(&wt, &["add", "-A"]);
    git(&wt, &["commit", "-qm", "base"]);
    git(&wt, &["checkout", "-qb", "lane"]);
    std::fs::write(wt.join("x.rs"), "x\n").unwrap();
    git(&wt, &["add", "-A"]);
    git(&wt, &["commit", "-qm", "lane work"]);
    std::fs::write(
        idir.join("issue.md"),
        "---\nid: D-1\ntitle: t\nstatus: doing\npriority: P2\n\
             claim: {by: pm-own, at: '2026-01-01T00:00:00Z'}\n\
             refs:\n  - kind: worktree\n    path: '/elsewhere'\n\
             created: '2026-01-01T00:00:00Z'\n---\n",
    )
    .unwrap();
    git(&dir, &["add", "-A"]);
    git(
        &dir,
        &["commit", "-qm", "wip: D-1 claims pm-own\n\nActor: pm-own"],
    );
    let state = dir.join("state");
    std::fs::create_dir_all(&state).unwrap();
    record_dispatch(
        &state,
        "D-1",
        json!({"pm": "pm-a", "worktree": wt, "branch": "lane", "message": "m-1"}),
        false,
    )
    .unwrap();
    let issues = [issue_at(&dir, "demo", "D-1")];
    let refs: Vec<&Issue> = issues.iter().collect();
    let lanes = open_lanes(&state, &refs, &BTreeMap::new());
    assert_eq!(lanes.len(), 1);
    let lane = &lanes[0];
    assert!(lane.bound);
    assert_eq!(lane.side.pm.as_deref(), Some("pm-a"));
    assert_eq!(lane.worktree, wt);
    assert_eq!(lane.probe_rev, "lane");
    assert_eq!(lane.changed, vec!["x.rs".to_string()]);
    assert_eq!(lane.head.as_deref().map(|h| h.len()), Some(40));

    // A record field git would read as an option fails closed:
    // the probe errors, the lane's rows stay up.
    record_dispatch(
        &state,
        "D-1",
        json!({"pm": "pm-a", "worktree": wt, "branch": "--upload-pack=touch /tmp/x"}),
        false,
    )
    .unwrap();
    let lanes = open_lanes(&state, &refs, &BTreeMap::new());
    assert!(lanes[0].bound);
    assert!(lanes[0].changed_error.is_some());
    assert_eq!(lanes[0].head, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// No daemon record: the lane is unbound — `pm` is empty, `head`
/// pins nothing, the frontmatter worktree still serves the
/// advisory probe, and `ack_needs` can never suppress its row —
/// not even by an ack someone managed to record.
#[test]
fn unbound_lane_rows_never_suppress() {
    let areas = [area("caller", &["src/"], Some("D-50"), Some("pm-a"), None)];
    let mut l = lane("D-1", "pm-b", &[], &["src/x.rs"], Some("https://x/pull/1"));
    l.bound = false;
    l.side.pm = None;
    let lanes = vec![l];
    let none = Map::new();
    assert_eq!(ack_needs(&areas, &lanes, &none, |_| false).len(), 1);
    // Even a head-pinned ack matching the lane's head cannot clear
    // an unbound lane's row — `bound` is the gate, not the pin.
    let mut acked = Map::new();
    acked.insert(
        ack_key("D-1", "caller"),
        json!({"by": "pm-a", "head": "h-D-1"}),
    );
    assert_eq!(ack_needs(&areas, &lanes, &acked, |_| false).len(), 1);
}

/// A bound lane whose recorded lane cannot be probed — the dir is
/// gone, the branch is bogus — raises its row as unknown rather
/// than passing on an empty diff.
#[test]
fn bound_lane_probe_error_raises_not_empty() {
    let areas = [area("caller", &["src/"], Some("D-50"), Some("pm-a"), None)];
    let mut l = lane(
        "D-1",
        "pm-b",
        &["src/planned.rs"],
        &[],
        Some("https://x/pull/1"),
    );
    l.changed_error = Some("worktree gone".into());
    let lanes = vec![l];
    let needs = ack_needs(&areas, &lanes, &Map::new(), |_| false);
    assert_eq!(needs.len(), 1);
    assert_eq!(needs[0].files, vec!["src/planned.rs".to_string()]);
    // No plausible file at all still raises — the row says the
    // truth: the lane's changes are unknown.
    let mut l2 = lane("D-2", "pm-b", &[], &[], Some("https://x/pull/2"));
    l2.changed_error = Some("worktree gone".into());
    let needs = ack_needs(&areas, &[l2], &Map::new(), |_| false);
    assert_eq!(needs.len(), 1);
    assert_eq!(needs[0].files, vec!["(changed files unknown)".to_string()]);
}

/// `open_lanes` drops planted paths `issue set` would have refused
/// and binds `side.pm`, the probed dir and the rev to the daemon's
/// dispatch record.
#[test]
fn open_lanes_validates_loaded_paths_and_binds_pm() {
    let dir = tmpdir("lanes");
    let idir = dir.join("demo/D-1");
    std::fs::create_dir_all(&idir).unwrap();
    std::fs::write(dir.join("demo/project.yaml"), "key: demo\nprefix: D\n").unwrap();
    std::fs::write(
        idir.join("issue.md"),
        format!(
            "---\nid: D-1\ntitle: t\nstatus: doing\npriority: P2\n\
                 claim: {{by: pm-own, at: '2026-01-01T00:00:00Z'}}\n\
                 paths: ['src/ok.rs', '../escape', 'src/******************z']\n\
                 refs:\n  - kind: worktree\n    path: '{}'\n\
                 created: '2026-01-01T00:00:00Z'\n---\n",
            dir.display()
        ),
    )
    .unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "D-1: start cadence/d-1-x"]);
    let state = dir.join("state");
    std::fs::create_dir_all(&state).unwrap();
    record_dispatch(
        &state,
        "D-1",
        json!({"pm": "pm-a", "worktree": dir, "branch": "main"}),
        false,
    )
    .unwrap();
    let issues = [issue_at(&dir, "demo", "D-1")];
    let refs: Vec<&Issue> = issues.iter().collect();
    let lanes = open_lanes(&state, &refs, &BTreeMap::new());
    assert_eq!(lanes.len(), 1);
    assert_eq!(lanes[0].planned, vec!["src/ok.rs".to_string()]);
    assert_eq!(lanes[0].side.pm.as_deref(), Some("pm-a"));
    assert!(lanes[0].bound);
    // Without the record the same lane is unbound: no pm, no head.
    let lanes = open_lanes(&dir.join("empty-state"), &refs, &BTreeMap::new());
    assert_eq!(lanes.len(), 1);
    assert!(!lanes[0].bound);
    assert_eq!(lanes[0].side.pm, None);
    assert_eq!(lanes[0].head, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A dispatch record one PM wrote is that PM's binding: the same
/// PM may re-record (a re-dispatch), another PM is refused, and
/// only `replace_other_pm` — the operator or the daemon's own
/// dispatch — crosses it. The refused write leaves the file
/// untouched.
#[test]
fn dispatch_record_overwrite_needs_same_pm_or_operator() {
    let state = tmpdir("records").join("state");
    std::fs::create_dir_all(&state).unwrap();
    let rec = |pm: &str, wt: &str| json!({"pm": pm, "worktree": wt, "branch": "b"});
    record_dispatch(&state, "D-1", rec("pm-a", "/lane/a"), false).unwrap();
    // Same PM re-records its own dispatch — allowed without the flag.
    record_dispatch(&state, "D-1", rec("pm-a", "/lane/a2"), false).unwrap();
    assert_eq!(dispatches(&state)["D-1"]["worktree"], "/lane/a2");
    // A different PM cannot overwrite it.
    let err = record_dispatch(&state, "D-1", rec("pm-b", "/decoy"), false)
        .unwrap_err()
        .to_string();
    assert!(err.contains("pm-a"), "{err}");
    assert_eq!(dispatches(&state)["D-1"]["worktree"], "/lane/a2");
    // With the operator/daemon flag the replacement goes through.
    record_dispatch(&state, "D-1", rec("pm-b", "/lane/b"), true).unwrap();
    assert_eq!(dispatches(&state)["D-1"]["pm"], "pm-b");
    let _ = std::fs::remove_dir_all(state.parent().unwrap());
}

/// A throwaway git repo under TMPDIR — commits carry the fixture
/// identity, and HOME is pinned to the dir so host config never
/// leaks in.
fn tmpdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cad378-areas-{tag}-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-qb", "main"]);
    dir
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Load an issue the way the board does — the live file, comments
/// included — without standing up the whole fixture.
fn issue_at(pm_dir: &Path, project: &str, id: &str) -> Issue {
    crate::issue::board::find_issue(pm_dir, id)
        .unwrap_or_else(|_| panic!("{project}/{id} unreadable"))
}
