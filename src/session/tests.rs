#[test]
fn an_orphan_worktree_row_is_inert_when_the_whole_line_is_pasted() {
    use crate::printed_command::tests::{assert_inert_when_pasted, CRAFTED};
    let root = std::path::Path::new("/repo");
    assert_eq!(
        super::orphan_worktree_key(root, ".cadence/wt/cad-1-a"),
        "worktree:/repo/.cadence/wt/cad-1-a"
    );
    let scrubbed_shape = ["a;touch owned; Authorization: Basic zzzzzz"];
    for name in CRAFTED.iter().chain(&scrubbed_shape) {
        let rel = format!(".cadence/wt/{name}");
        // As it prints: the key, then the text through the scrubber.
        let row = format!(
            "· [{}] {}",
            super::orphan_worktree_key(root, &rel),
            super::scrub_line(&super::orphan_worktree_text(root, &rel)),
        );
        assert_inert_when_pasted(&row);
    }
    let text = super::orphan_worktree_text(root, ".cadence/wt/a;x Authorization: Basic zzzzzz");
    assert!(text.contains("cannot be printed"), "{text}");
    assert!(!text.contains("git -C"), "{text}");
    let text = super::orphan_worktree_text(root, ".cadence/wt/cad-1-a");
    assert!(
        text.contains("`git -C '/repo' worktree remove '.cadence/wt/cad-1-a'`"),
        "{text}"
    );
}

#[test]
fn a_crafted_orphan_worktree_name_cannot_run_as_a_command() {
    let shown =
        super::orphan_worktree_remedy(std::path::Path::new("/repo"), ".cadence/wt/x;touch owned;y");
    assert_eq!(
        shown,
        "`git -C '/repo' worktree remove '.cadence/wt/x;touch owned;y'`"
    );
    let shown = super::orphan_worktree_remedy(
        std::path::Path::new("/repo"),
        ".cadence/wt/x'; touch owned; '",
    );
    assert!(
        shown.starts_with("`git -C '/repo' worktree remove VALUE_1`"),
        "{shown}"
    );
}

/// CAD-149: the gc row names what the caller rule kept this caller
/// from sweeping — a warning with the remedy, never silence.
#[test]
fn gc_row_surfaces_not_permitted() {
    let row = gc_not_permitted(Row::new("gc"), "removed 1".into(), &[]);
    assert!(matches!(row.sev, Sev::Ok));
    assert_eq!(row.detail, "removed 1");
    let refused = vec!["w6".to_string(), "w7".to_string()];
    let row = gc_not_permitted(Row::new("gc"), "removed 1".into(), &refused);
    assert!(matches!(row.sev, Sev::Warn));
    assert!(
        row.detail.contains("2 dead agent(s) not permitted"),
        "{}",
        row.detail
    );
    assert!(row.remedy.unwrap().contains("operator"));
    assert_eq!(
        row.items,
        vec![
            "w6 (not permitted for this caller)".to_string(),
            "w7 (not permitted for this caller)".to_string()
        ]
    );
    assert_eq!(str_list(&json!(["a", 1, "b"])), vec!["a", "b"]);
    assert!(str_list(&Value::Null).is_empty());
}

use super::*;

#[test]
fn uptime_reads_fractional_started_at() {
    // daemon_info serializes started_at as f64 epoch seconds; an
    // integer read yields None and used to measure from 1970.
    let info = json!({"started_at": 1_000_000.75});
    assert_eq!(uptime_mins(&info, 1_000_000 + 125), Some(2));
    assert_eq!(uptime_mins(&json!({}), 1_000_000), None);
    assert_eq!(uptime_mins(&json!({"started_at": 0.0}), 1_000_000), None);
    assert_eq!(uptime_mins(&info, 999_000), None);
}

// These pin the session-side boundary — every display line goes
// through `scrub_line` before it renders or serializes.
// `scrub_line` is `scrub_auth_spans` (key<sep>value expressions
// argv-tokenization can't see) feeding `doctor::host::redact_argv`
// (CAD-108's shared per-token scrubber) plus the docker-login
// positional.

#[test]
fn scrub_line_redacts_flag_env_and_bare_shapes() {
    // The observed figma argv — flag=value form.
    assert_eq!(
        scrub_line(concat!(
            "npm exec figma-developer-mcp --figma-api-key=",
            "figd_ABC123 --stdio"
        )),
        "npm exec figma-developer-mcp --figma-api-key=[REDACTED] --stdio"
    );
    // `--flag value`, `NAME=value`, and a bare credential token
    // with no flag name at all — the shape catches it.
    for (line, want) in [
        (
            "cmd --token s3cr3t --verbose",
            "cmd --token [REDACTED] --verbose",
        ),
        (
            "env GITHUB_TOKEN=ghp_XYZ run",
            "env GITHUB_TOKEN=[REDACTED] run",
        ),
        (
            concat!(
                "pid 9 leaked ",
                "figd_",
                "TESTTOKEN00000000000000000000000 here"
            ),
            "pid 9 leaked [REDACTED] here",
        ),
        ("auth: Bearer ghp_abcdefghijklmnopqrst", "auth: [REDACTED]"),
        // AWS access-key id and JWT shapes, no keyword at all.
        (
            "leaked AKIAIOSFODNN7EXAMPLE in argv",
            "leaked [REDACTED] in argv",
        ),
        (
            "head eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.rTwpG2U8x9 tail",
            "head [REDACTED] tail",
        ),
    ] {
        assert_eq!(scrub_line(line), want, "{line}");
    }
    // Ordinary text passes through untouched.
    let keep = "disk: /tmp 12.4% free (30.6 GiB) — du -xh --max-depth=1 /tmp | sort -h";
    assert_eq!(scrub_line(keep), keep);
}

#[test]
fn scrub_line_redacts_auth_schemes_and_quoted_values() {
    // The observed leak: a non-Bearer scheme left the credential
    // after the masked scheme word. The whole `scheme credential`
    // expression is masked now, whatever the scheme.
    for (line, want) in [
        (
            "curl -H Authorization: Basic dXNlcjpwYXNzd29yZA== https://api.example.com",
            "curl -H Authorization: [REDACTED] https://api.example.com",
        ),
        (
            "Authorization: Token abc123def456",
            "Authorization: [REDACTED]",
        ),
        ("Authorization: ApiKey zzz", "Authorization: [REDACTED]"),
        ("Authorization: Negotiate YlBJ", "Authorization: [REDACTED]"),
        // Quoted value: mask to the close quote, keep the quotes.
        (
            "cmd --auth-token \"Bearer sk-live-abc123\" --verbose",
            "cmd --auth-token \"[REDACTED]\" --verbose",
        ),
        ("token 'sekret v2' done", "token '[REDACTED]' done"),
        // `key:`/`key =` text separators.
        ("secret_key: hunter2 rest", "secret_key: [REDACTED] rest"),
        ("api-key = abc123 rest", "api-key = [REDACTED] rest"),
    ] {
        assert_eq!(scrub_line(line), want, "{line}");
    }
}

#[test]
fn scrub_line_covers_uri_env_glued_and_positional_shapes() {
    for (line, want) in [
        // Attached short flag — mysql's own argv shape.
        ("mysql -uroot -pHunter2 db", "mysql -uroot -p[REDACTED] db"),
        // URI userinfo keeps the user, masks the password.
        (
            "git clone https://alice:s3cr3t@github.com/x/y",
            "git clone https://alice:[REDACTED]@github.com/x/y",
        ),
        // Glued env names — no separator before the keyword.
        (
            "env PGPASSWORD=hunter2 psql",
            "env PGPASSWORD=[REDACTED] psql",
        ),
        ("env MYSQL_PWD=s3cr3t db", "env MYSQL_PWD=[REDACTED] db"),
        ("GITHUBTOKEN=tok123 deploy", "GITHUBTOKEN=[REDACTED] deploy"),
        // `docker login`'s password is positional — no keyword
        // names it and a plain value carries no shape.
        (
            "docker login -u me s3cr3tvalue",
            "docker login -u me [REDACTED]",
        ),
        (
            "docker login --user me s3cr3tvalue",
            "docker login --user me [REDACTED]",
        ),
    ] {
        assert_eq!(scrub_line(line), want, "{line}");
    }
    // A registry argument after `-u <user>` is indistinguishable
    // from the positional password — masking wins, safe side.
    assert_eq!(
        scrub_line("docker login -u me ghcr.io"),
        "docker login -u me [REDACTED]"
    );
}

#[test]
fn scrub_line_space_separator_masks_only_secret_values() {
    // Prose with a keyword in it must not lose the next word.
    for keep in [
        "token is expired",
        "pytest tests/auth test_x",
        "auth refresh flow finished",
        "credential stuffing attacks",
    ] {
        assert_eq!(scrub_line(keep), keep, "{keep}");
    }
    for (line, want) in [
        ("token hunter2", "token [REDACTED]"),
        ("auth Bearer ghp_abcdefghijklmnopqrst", "auth [REDACTED]"),
        // `=`/`:` imply a value — unconditional.
        ("password: hunter2", "password: [REDACTED]"),
        ("password = hunter2", "password = [REDACTED]"),
    ] {
        assert_eq!(scrub_line(line), want, "{line}");
    }
}

#[test]
fn scrub_line_whitespace_blobs_mask_whole() {
    // CAD-141: a quoted run is one argv element — a secret inside
    // it masks the whole blob, never just the shaped word.
    for (line, want) in [
        // `flag value` inside one element — the span pass masks
        // the value, the flag name stays (same convention as
        // `--token [REDACTED]`).
        (
            "cmd \"--password hunter2\" rest",
            "cmd \"--password [REDACTED]\" rest",
        ),
        // Header shape whose left side is no keyword.
        (
            "curl -H \"X-Custom: figd_abc123 tail\"",
            "curl -H \"[REDACTED]\"",
        ),
        // A bare shaped token inside quotes (the quote would
        // defeat the argv charset check).
        ("x \"figd_secret0000\" y", "x \"[REDACTED]\" y"),
        // Quoted prose stays prose.
        (
            "say \"token is expired\" twice",
            "say \"token is expired\" twice",
        ),
        // An unmatched quote is literal text — `don't` is one word.
        ("don't split on apostrophes", "don't split on apostrophes"),
    ] {
        assert_eq!(scrub_line(line), want, "{line}");
    }
}

#[test]
fn scrub_line_preserves_whitespace_when_nothing_masks() {
    let keep = "a  b\tc   indented\ttext";
    assert_eq!(scrub_line(keep), keep);
    // The span pass edits in place — a masked line keeps its
    // whitespace unless the argv pass had more to say.
    assert_eq!(
        scrub_line("a  b --token=hunter2x"),
        "a  b --token=[REDACTED]"
    );
}

#[test]
fn scrub_line_keyword_needs_word_boundaries() {
    // Keywords inside ordinary words must not cost the next word —
    // the unbounded scan ate it (`monkey`, `author`, `keystore`).
    for keep in [
        "the monkey ate the sandwich",
        "the author wrote the docs",
        "keystore files on disk",
    ] {
        assert_eq!(scrub_line(keep), keep, "{keep}");
    }
}

#[test]
fn scrub_line_multibyte_is_safe() {
    let out = scrub_line("pröc --token=tök rest");
    assert!(out.contains("[REDACTED]") && !out.contains("tök"));
}

#[test]
fn exe_of_strips_shell_strings_to_the_executable() {
    // argv0 is a path → basename.
    assert_eq!(exe_of("/usr/bin/bash"), "bash");
    // argv0 is one shell string holding the whole command — the
    // real leak: `npm exec --figma-api-key=figd_… --stdio` as a
    // single argv element must display as `npm`, never the args.
    assert_eq!(exe_of("npm exec --api-key=figd_x --stdio"), "npm");
    assert_eq!(exe_of("sh -c 'do --secret=1 thing'"), "sh");
    assert_eq!(exe_of(""), "(unknown)");
}

#[test]
fn row_json_redacts_detail_remedy_fixed_and_items() {
    let mut r = Row::new("sweep").warn("orphan --token=abc123", "kill --secret=hunter2");
    r.fixed = Some("restarted --api-key=zzz".into());
    r.items = vec!["pid 9 --secret=hunter2".into(), "clean".into()];
    let j = r.json();
    assert_eq!(j["detail"], "orphan --token=[REDACTED]");
    assert_eq!(j["remedy"], "kill --secret=[REDACTED]");
    assert_eq!(j["fixed"], "restarted --api-key=[REDACTED]");
    assert_eq!(j["items"][0], "pid 9 --secret=[REDACTED]");
    assert_eq!(j["items"][1], "clean");
}

fn ack(key: &str, expires: i64) -> Ack {
    Ack {
        key: key.into(),
        reason: "known".into(),
        actor: "t".into(),
        created: itime::iso(0),
        expires: itime::iso(expires),
    }
}

#[test]
fn ack_downgrades_fail_until_expiry_then_fails_again() {
    let now = 1_800_000_000;
    let acks = Acks {
        list: vec![ack("reconcile:m1", now + 60)],
        error: None,
    };
    let fresh = || Finding::new("reconcile:m1".into(), None, Sev::Fail, "lost".into());
    let mut f = fresh();
    acks.apply(&mut f, now);
    assert!(f.sev == Sev::Warn);
    assert!(f.ack.as_deref().unwrap().starts_with("(acknowledged until"));
    // Same record, clock past its expiry: fail again, still named.
    let mut f = fresh();
    acks.apply(&mut f, now + 61);
    assert!(f.sev == Sev::Fail);
    assert!(f
        .ack
        .as_deref()
        .unwrap()
        .starts_with("(acknowledgement expired"));
    // Another key is untouched; a warn stays warn under an ack.
    let mut g = Finding::new("host:disk".into(), None, Sev::Fail, "x".into());
    acks.apply(&mut g, now);
    assert!(g.sev == Sev::Fail && g.ack.is_none());
    let mut w = Finding::new("reconcile:m1".into(), None, Sev::Warn, "x".into());
    acks.apply(&mut w, now);
    assert!(w.sev == Sev::Warn && w.ack.is_some());
    // The latest expiry decides — a stale record can't mask a
    // fresh one, and vice versa.
    let both = Acks {
        list: vec![ack("reconcile:m1", now - 10), ack("reconcile:m1", now + 10)],
        error: None,
    };
    let mut f = fresh();
    both.apply(&mut f, now);
    assert!(f.sev == Sev::Warn);
}

#[test]
fn expiry_parses_durations_and_timestamps_within_14_days() {
    let now = 1_800_000_000;
    assert_eq!(parse_expiry("3d", now).unwrap(), now + 3 * 86_400);
    assert_eq!(parse_expiry("90m", now).unwrap(), now + 5_400);
    assert_eq!(parse_expiry("14d", now).unwrap(), now + 14 * 86_400);
    assert_eq!(
        parse_expiry(&itime::iso(now + 3_600), now).unwrap(),
        now + 3_600
    );
    for bad in ["15d", "0", "-1h", "soon", &itime::iso(now - 1)] {
        assert!(parse_expiry(bad, now).is_err(), "{bad}");
    }
}

#[test]
fn other_projects_collapse_and_cap_at_warn() {
    let f = |key: &str, p: Option<&str>, sev| {
        Finding::new(key.into(), p.map(str::to_string), sev, key.into())
    };
    let items = || {
        vec![
            f("worktree:/a", Some("tst"), Sev::Warn),
            f("reconcile:m-oth", Some("oth"), Sev::Fail),
            f("worktree:/b", Some("oth"), Sev::Warn),
            // Unattributed stays in scope — fail closed.
            f("fenced:w9", None, Sev::Fail),
        ]
    };
    let none = Acks::default();
    let focus = Focus::Project("tst".into());
    let mut elsewhere = Vec::new();
    let row = findings_row("reconcile", items(), &focus, &none, 0, "", &mut elsewhere);
    let keys: Vec<&str> = row.findings.iter().map(|f| f.key.as_str()).collect();
    assert_eq!(keys, ["worktree:/a", "fenced:w9"]);
    assert!(row.sev == Sev::Fail);
    let others = others_row(&elsewhere, &focus).unwrap();
    assert!(others.sev == Sev::Warn, "capped at warn");
    assert!(
        others.detail.contains("oth 2 (worst fail)"),
        "{}",
        others.detail
    );
    // --all: everything judged, nothing summarised.
    let mut elsewhere = Vec::new();
    let row = findings_row(
        "reconcile",
        items(),
        &Focus::All(None),
        &none,
        0,
        "",
        &mut elsewhere,
    );
    assert_eq!(row.findings.len(), 4);
    assert!(others_row(&elsewhere, &Focus::All(None)).is_none());
}

#[test]
fn need_keys_read_identity_from_overview_rows() {
    let row = |kind: &str, title: &str, command: &str| {
        need_key(&json!({"kind": kind, "title": title, "command": command}))
    };
    assert_eq!(
        row("fenced", "agent w1 fenced — reconcile then resume", "x"),
        ("fenced:w1".into(), Some("w1".into()))
    );
    assert_eq!(
        row("inbox_unread", "644 unread for fable-cc", "x"),
        ("inbox:fable-cc".into(), Some("fable-cc".into()))
    );
    assert_eq!(
        row(
            "pr_no_verdict",
            "PR #12 fix for thing — no verdict",
            "gh pr view 12 --repo o/r"
        ),
        ("pr_no_verdict:o/r#12".into(), None)
    );
    assert_eq!(
        row("intake", "CAD-3 idea report — for everyone", "x"),
        ("intake:CAD-3".into(), None)
    );
    assert_eq!(
        row("ci_red", "main CI failed at 1234567 — o/r", "x"),
        ("ci_red:o/r".into(), None)
    );
    assert_eq!(
        row(
            "ci_unverified",
            "main CI unverified: 1234567 cancelled, no later SHA passed yet — o/r",
            "x"
        ),
        ("ci_unverified:o/r".into(), None)
    );
    assert_eq!(
        row("drift", "3 merged commit(s) not running", "x").0,
        "drift"
    );
}

/// CAD-2001: one checkout registered by two projects. The focus names
/// both and judges both, so a real failure in either stays a failure
/// instead of collapsing into the capped "others" summary.
#[test]
fn a_shared_checkout_focuses_every_claimant() {
    let keys = |keys: &[&str]| keys.iter().map(|k| k.to_string()).collect::<Vec<_>>();
    assert!(focus_from_claimants(keys(&[])).is_none());
    assert!(matches!(
        focus_from_claimants(keys(&["tst"])),
        Some(Focus::Project(p)) if p == "tst"
    ));
    // Two rows naming one project are one repository, not a tie.
    assert!(matches!(
        focus_from_claimants(keys(&["tst", "tst"])),
        Some(Focus::Project(p)) if p == "tst"
    ));
    let shared = focus_from_claimants(keys(&["website", "tst"])).unwrap();
    let Focus::Ambiguous(names) = &shared else {
        panic!("a shared checkout must name every claimant");
    };
    assert_eq!(names, &vec!["tst".to_string(), "website".to_string()]);
    assert!(shared.covers(Some("tst")));
    assert!(shared.covers(Some("website")));
    assert!(!shared.covers(Some("other")));
    // Unattributed findings stay in scope.
    assert!(shared.covers(None));
    assert_eq!(shared.json()["ambiguous"], json!(["tst", "website"]));
    assert_eq!(shared.json()["all"], json!(false));

    let f = |key: &str, p: Option<&str>, sev| {
        Finding::new(key.into(), p.map(str::to_string), sev, key.into())
    };
    let items = vec![
        f("fenced:w1", Some("tst"), Sev::Fail),
        f("fenced:w2", Some("website"), Sev::Fail),
        f("worktree:/c", Some("third"), Sev::Fail),
    ];
    let mut elsewhere = Vec::new();
    let row = findings_row(
        "reconcile",
        items,
        &shared,
        &Acks::default(),
        0,
        "",
        &mut elsewhere,
    );
    assert!(row.sev == Sev::Fail, "a failure in either project fails");
    assert_eq!(row.findings.len(), 2);
    let others = others_row(&elsewhere, &shared).unwrap();
    assert!(
        others.sev == Sev::Warn,
        "another project still caps at warn"
    );
    assert!(
        others.detail.contains("outside tst + website"),
        "{}",
        others.detail
    );
}

/// CAD-2001: an agent whose cwd sits in a shared checkout is not
/// attributed to the last equal-depth claimant; one claimant still
/// attributes as before.
#[test]
fn agent_attribution_refuses_a_tied_checkout() {
    let scope = |repos: Vec<(&str, &str)>, views: Vec<board::View>| Scope {
        projects: Vec::new(),
        views,
        repos: repos
            .into_iter()
            .map(|(key, path)| (key.to_string(), None, PathBuf::from(path)))
            .collect(),
        issue_status: HashMap::new(),
    };
    let agents = vec![
        json!({"alias": "w1", "cwd": "/repo/.cadence/wt/cad-1-x"}),
        json!({"alias": "w2", "cwd": "/repo/.cadence/wt/cad-2-y"}),
    ];
    // One claimant: unchanged attribution.
    let owned = agent_projects(&agents, &scope(vec![("tst", "/repo")], Vec::new()));
    assert_eq!(owned.get("w1"), Some(&"tst".to_string()));
    // Two projects on one checkout: neither agent is misassigned,
    // and two rows of the same project are still one project.
    let owned = agent_projects(
        &agents,
        &scope(vec![("tst", "/repo"), ("website", "/repo")], Vec::new()),
    );
    assert!(owned.is_empty(), "{owned:?}");
    // Two repos rows of one project are one repository, not a tie.
    let owned = agent_projects(
        &agents,
        &scope(vec![("tst", "/repo"), ("tst", "/repo")], Vec::new()),
    );
    assert_eq!(owned.get("w1"), Some(&"tst".to_string()));
    // An empty declared path never claims every cwd.
    let owned = agent_projects(
        &agents,
        &scope(vec![("tst", ""), ("website", "/repo")], Vec::new()),
    );
    assert_eq!(owned.get("w2"), Some(&"website".to_string()));
}

/// CAD-2001: one checkout two projects register is scanned once, and
/// its stray worktrees are not labelled with either project.
#[test]
fn a_shared_checkout_is_scanned_once_and_unattributed() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(layout::worktrees_dir(dir.path()).join("cad-1-x")).unwrap();
    let repos = vec![
        ("tst".to_string(), None, dir.path().to_path_buf()),
        ("website".to_string(), None, dir.path().to_path_buf()),
    ];
    assert_eq!(worktree_dirs(&repos).len(), 1, "one listing per checkout");
    assert_eq!(checkout_project(&repos, dir.path()), None);
    assert_eq!(
        checkout_project(&repos[..1], dir.path()),
        Some("tst".to_string())
    );
    assert_eq!(checkout_project(&repos, Path::new("/elsewhere")), None);
}
