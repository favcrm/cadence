use std::cell::Cell;
use std::rc::Rc;

use super::*;

/// `cadence auth login` stores `credential.json`, not `cli-<slug>.json`:
/// a signed-in machine must never be reported signed out.
#[test]
fn cad1922_auth_login_credential_counts_as_a_saved_login() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(saved_logins_in(dir.path()), Some(SavedLogins::default()));
    assert!(SignInFact::saved(&SavedLogins::default()).is_signed_out());

    std::fs::write(dir.path().join("credential.json"), b"{}").unwrap();
    let saved = saved_logins_in(dir.path()).unwrap();
    assert!(saved.unnamed && saved.slugs.is_empty() && !saved.is_empty());
    let fact = SignInFact::saved(&saved);
    assert_eq!(fact.state, "saved");
    assert!(!fact.is_signed_out());
    assert_eq!(fact.slug, None);
    assert!(
        fact.detail.contains("cannot name its workspace"),
        "{}",
        fact.detail
    );

    std::fs::write(dir.path().join("cli-acme.json"), b"{}").unwrap();
    let both = SignInFact::saved(&saved_logins_in(dir.path()).unwrap());
    assert_eq!(both.state, "saved");
    assert_eq!(both.slug, None);
    assert!(both.detail.contains("acme"), "{}", both.detail);

    // A missing store is empty; one that cannot be listed is unknown.
    assert_eq!(
        saved_logins_in(&dir.path().join("absent")),
        Some(SavedLogins::default())
    );
    assert_eq!(saved_logins_in(&dir.path().join("credential.json")), None);
}

#[test]
fn cad1922_active_trial_and_open_checkout_are_independent_handover_facts() {
    let offer = OfferRead::Offer(serde_json::json!({
        "asOf": "2030-01-01T00:00:00Z",
        "plan": {
            "label": "Example",
            "amount": "10.000000",
            "currency": "USD",
            "period": "month",
            "includedCredit": "10.000000",
            "grantsEnabled": true
        },
        "trial": {
            "state": "active",
            "eligibility": "used",
            "deadlineAt": "2030-01-04T00:00:00Z",
            "credit": "7.000000",
            "tokenCap": 12345,
            "terms": null
        },
        "subscription": {"state": "none"},
        "checkout": {
            "state": "open",
            "url": "https://checkout.stripe.com/c/pay/cs_fixture",
            "expiresAt": "2030-01-02T00:00:00Z",
            "available": false,
            "blocked": "checkout_open"
        }
    }));

    let fact = plan_fact(&offer);
    assert_eq!(fact.state, "checkout_open");
    assert_eq!(fact.trial.as_ref().unwrap().state, "trial_active");
    assert_eq!(
        fact.subscription.as_ref().unwrap().state,
        "subscription_none"
    );
    assert_eq!(fact.checkout.as_ref().unwrap().state, "checkout_open");
    assert_eq!(
        fact.checkout_url.as_deref(),
        Some("https://checkout.stripe.com/c/pay/cs_fixture")
    );
    assert!(
        fact.detail.contains("Cardless trial active"),
        "{}",
        fact.detail
    );
    assert!(
        fact.detail.contains("2030-01-04T00:00:00Z"),
        "{}",
        fact.detail
    );
    assert!(fact.detail.contains("12345"), "{}", fact.detail);
    assert!(
        fact.detail.contains("Checkout is already open"),
        "{}",
        fact.detail
    );
    assert!(
        fact.detail.contains("2030-01-02T00:00:00Z"),
        "{}",
        fact.detail
    );
    assert!(
        fact.detail.contains("No paid subscription"),
        "{}",
        fact.detail
    );
}

fn no_env(_: &str) -> Option<String> {
    None
}

fn ctx(dir: &Path) -> Ctx {
    Ctx {
        state_dir: dir.join("state"),
        pm_dir: dir.join("pm"),
        home: dir.join("home"),
        port: Some(3111),
        sandbox: None,
        env: no_env,
        probe_timeout: Duration::from_secs(1),
        verbs: Vec::new(),
    }
}

/// A check over a flag: present once `apply` flipped it.
fn flag_check(name: &'static str, applied: Rc<Cell<u32>>, works: bool) -> Check {
    let seen = applied.clone();
    Check::new(
        name,
        move |_| {
            if seen.get() > 0 && works {
                Found::Present("here".into())
            } else {
                Found::Absent("gone".into())
            }
        },
        move |_| format!("make {name}"),
    )
    .apply(move |_| {
        applied.set(applied.get() + 1);
        Ok(Applied::Created("made it".into()))
    })
}

#[test]
fn absent_is_applied_once_and_present_is_never_reapplied() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let applied = Rc::new(Cell::new(0));
    let checks = [flag_check("a", applied.clone(), true)];
    let first = run_checks(&ctx, &checks, |_| {});
    assert_eq!(first[0].status, Status::Created);
    assert_eq!(first[0].fix, None);
    let second = run_checks(&ctx, &checks, |_| {});
    assert_eq!(second[0].status, Status::Ok);
    assert!(
        second[0].detail.starts_with("already present"),
        "{second:?}"
    );
    assert_eq!(applied.get(), 1, "apply ran on a present check");
}

#[test]
fn an_apply_that_does_not_take_fails_with_the_fix() {
    let dir = tempfile::tempdir().unwrap();
    let out = run_checks(
        &ctx(dir.path()),
        &[flag_check("a", Rc::new(Cell::new(0)), false)],
        |_| {},
    );
    assert_eq!(out[0].status, Status::Failed);
    assert_eq!(out[0].fix.as_deref(), Some("make a"));
}

#[test]
fn an_unready_prerequisite_blocks_apply() {
    let dir = tempfile::tempdir().unwrap();
    let applied = Rc::new(Cell::new(0));
    let broken = Check::new("base", |_| Found::broken("bad"), |_| "fix base".into());
    let dependent = flag_check("top", applied.clone(), true).needs(&["base"]);
    let out = run_checks(&ctx(dir.path()), &[broken, dependent], |_| {});
    assert_eq!(out[0].status, Status::Failed);
    assert_eq!(out[1].status, Status::Missing);
    assert!(out[1].detail.contains("needs `base`"), "{:?}", out[1]);
    assert_eq!(applied.get(), 0);
}

#[test]
fn detect_only_checks_report_missing_and_unknown_with_a_fix() {
    let dir = tempfile::tempdir().unwrap();
    let checks = [
        Check::new("m", |_| Found::Absent("no".into()), |_| "get m".into()),
        Check::new("u", |_| Found::Unknown("?".into()), |_| "ask u".into()),
    ];
    let out = run_checks(&ctx(dir.path()), &checks, |_| {});
    assert_eq!(out[0].status, Status::Missing);
    assert_eq!(out[0].fix.as_deref(), Some("get m"));
    assert_eq!(out[1].status, Status::Unknown);
    assert_eq!(out[1].fix.as_deref(), Some("ask u"));
}

#[test]
fn outcome_serialises_as_the_four_documented_fields() {
    let o = Outcome {
        check: "x".into(),
        status: Status::Created,
        detail: "d".into(),
        fix: None,
    };
    let v = serde_json::to_value(&o).unwrap();
    assert_eq!(
        v,
        json!({"check": "x", "status": "created", "detail": "d", "fix": null})
    );
}

#[test]
fn tracker_refuses_a_non_empty_dir_that_is_not_a_tracker() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    std::fs::create_dir_all(&ctx.pm_dir).unwrap();
    std::fs::write(ctx.pm_dir.join("notes.txt"), "mine").unwrap();
    let out = run_checks(&ctx, &[tracker_check()], |_| {});
    assert_eq!(out[0].status, Status::Failed);
    assert!(out[0].detail.contains("refusing"), "{:?}", out[0]);
    assert!(!ctx.pm_dir.join("pm.yaml").exists());
    assert!(!ctx.pm_dir.join(".git").exists());
}

#[test]
fn a_state_dir_too_long_for_a_socket_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = ctx(dir.path());
    ctx.state_dir = dir.path().join("s".repeat(120));
    let out = run_checks(&ctx, &[state_dir_check()], |_| {});
    assert_eq!(out[0].status, Status::Failed);
    assert!(!ctx.state_dir.exists());
}

#[test]
fn a_sandbox_never_writes_the_skill_into_home() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = ctx(dir.path());
    ctx.sandbox = Some("s".into());
    let out = run_checks(&ctx, &[skill_check()], |_| {});
    assert_eq!(out[0].status, Status::Unknown);
    assert!(!ctx.home.join(".agents").exists());
}

#[test]
fn master_is_reported_never_created() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let tracker = Check::new("tracker", |_| Found::Present("t".into()), |_| String::new());
    let checks = [tracker, master_check()];
    // Without the verb in this binary: no fix to paste.
    let out = run_checks(&ctx, &checks, |_| {});
    assert_eq!(out[1].status, Status::Missing);
    assert_eq!(out[1].fix, None);
    assert!(
        out[1].detail.contains("arrives with CAD-339"),
        "{:?}",
        out[1]
    );
    let with_verb = Ctx {
        verbs: vec!["master".into()],
        ..ctx
    };
    let out = run_checks(&with_verb, &checks, |_| {});
    assert_eq!(out[1].status, Status::Missing);
    assert!(out[1].fix.as_deref().unwrap().ends_with("master start"));
    assert!(!with_verb.pm_dir.join("agents").exists());
}

/// A missing tracker blocks master; the fix still names only a verb
/// this binary has.
#[test]
fn master_behind_a_missing_tracker_names_no_absent_verb() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let tracker = Check::new("tracker", |_| Found::Absent("t".into()), |_| "init".into());
    let checks = [tracker, master_check()];
    let out = detect_checks(&ctx, &checks);
    assert!(out[1].detail.contains("needs `tracker`"), "{:?}", out[1]);
    assert_eq!(out[1].fix, None, "{:?}", out[1]);
    let with_verb = Ctx {
        verbs: vec!["master".into()],
        ..ctx
    };
    let out = detect_checks(&with_verb, &checks);
    assert!(out[1].fix.as_deref().unwrap().ends_with("master start"));
}

/// CAD-448/CAD-439: the master's own login is its own check —
/// `missing` with the separate-login command until the master's
/// `CLAUDE_CONFIG_DIR` holds a `.credentials.json`; never applied.
/// Where the host cannot confine the master it uses the operator's
/// login, and nothing is asked for.
#[test]
fn master_login_is_detected_and_never_applied() {
    let dir = tempfile::tempdir().unwrap();
    let with_master = Ctx {
        verbs: vec!["master".into()],
        ..ctx(dir.path())
    };
    let out = detect_checks(&with_master, &[master_login_check()]);
    if crate::confine::available().is_ok() {
        assert_eq!(out[0].status, Status::Missing, "{:?}", out[0]);
        let fix = out[0].fix.as_deref().unwrap();
        assert!(fix.contains("claude auth login"), "{fix}");
        assert!(fix.contains("CLAUDE_CONFIG_DIR="), "{fix}");
        assert!(
            fix.contains(&with_master.state_dir.display().to_string()),
            "{fix}"
        );
        let creds =
            crate::master::claude_config_dir(&with_master.state_dir).join(".credentials.json");
        std::fs::create_dir_all(creds.parent().unwrap()).unwrap();
        std::fs::write(&creds, "{}").unwrap();
        let out = detect_checks(&with_master, &[master_login_check()]);
        assert_eq!(out[0].status, Status::Ok, "{:?}", out[0]);
        assert_eq!(out[0].fix, None, "{:?}", out[0]);
        assert!(out[0].detail.contains("own claude login"), "{:?}", out[0]);
    } else {
        assert_eq!(out[0].status, Status::Ok, "{:?}", out[0]);
        assert!(out[0].detail.contains("--unconfined"), "{:?}", out[0]);
    }
    // A build without `master` asks for nothing and names nothing.
    let out = detect_checks(&ctx(dir.path()), &[master_login_check()]);
    assert_eq!(out[0].status, Status::Unknown);
    assert_eq!(out[0].fix, None);
}

/// CAD-448: each provider `master start` accepts is offered with its
/// own outcome's readiness and — ready and the verb present — the
/// exact start command. A provider `master start` refuses is never
/// offered.
#[test]
fn master_offers_follow_the_provider_checks() {
    let dir = tempfile::tempdir().unwrap();
    let with_master = Ctx {
        verbs: vec!["master".into()],
        ..ctx(dir.path())
    };
    let provider = |name: &str, ready: bool| Outcome {
        check: name.to_string(),
        status: if ready { Status::Ok } else { Status::Missing },
        detail: String::new(),
        fix: None,
    };
    let done = [
        provider("claude", true),
        provider("codex", true),
        provider("pi", false),
        provider("tracker", true),
    ];
    let offers = master_offers(&with_master, &checks(), &done);
    // Only master::PROVIDERS are offered — a signed-in codex is not
    // a master choice while the daemon refuses it.
    assert_eq!(
        offers.iter().map(|o| o.bin).collect::<Vec<_>>(),
        crate::master::PROVIDERS
    );
    let claude = &offers[0];
    assert!(claude.ready);
    let start = claude.start.as_deref().unwrap();
    assert!(start.contains("master start"), "{start}");
    assert!(start.contains("--provider claude"), "{start}");
    if crate::confine::available().is_err() {
        assert!(start.contains("--unconfined"), "{start}");
        assert_eq!(
            claude.warning,
            Some(crate::master::UNCONFINED_WARNING),
            "{claude:?}"
        );
    } else {
        assert_eq!(claude.warning, None, "{claude:?}");
    }
    // The served state dir is not the default: the command names it.
    assert!(start.contains("--state-dir"), "{start}");
    // Provider not ready → no command to start on it.
    let done = [provider("claude", false), provider("tracker", true)];
    assert_eq!(master_offers(&with_master, &checks(), &done)[0].start, None);
    // No `master` verb in this build → nothing to start with.
    let no_verb = ctx(dir.path());
    assert_eq!(master_offers(&no_verb, &checks(), &done)[0].start, None);
}

/// CAD-448 review (N4): while the `master` check's prerequisites
/// are unmet — `tracker` missing on a fresh host — the offer shows
/// the provider's state but no start command; the step's one
/// command is the check's own fix, not two commands for one action.
#[test]
fn master_offers_wait_for_the_master_checks_prerequisites() {
    let dir = tempfile::tempdir().unwrap();
    let with_master = Ctx {
        verbs: vec!["master".into()],
        ..ctx(dir.path())
    };
    let provider = |name: &str, ready: bool| Outcome {
        check: name.to_string(),
        status: if ready { Status::Ok } else { Status::Missing },
        detail: String::new(),
        fix: None,
    };
    // `tracker` ran and reported missing → the offer carries no
    // command, whatever the provider's own readiness.
    let done = [provider("claude", true), provider("tracker", false)];
    let offers = master_offers(&with_master, &checks(), &done);
    assert!(offers[0].ready);
    assert_eq!(offers[0].start, None, "{offers:?}");
    assert_eq!(offers[0].warning, None, "{offers:?}");
    // Once `tracker` is ready the same offer earns its command.
    let done = [provider("claude", true), provider("tracker", true)];
    let offers = master_offers(&with_master, &checks(), &done);
    assert!(
        offers[0].start.as_deref().unwrap().contains("master start"),
        "{offers:?}"
    );
}

/// CAD-448 review (I1): `CADENCE_TEST_NO_LANDLOCK` (the daemon's
/// debug-build seam) forces the unconfined branch — the offer's
/// command names `--unconfined` and carries the warning, and
/// `master_login` states the risk instead of asking for a login.
/// Runs on any host, confined or not.
#[test]
fn unconfined_offers_carry_the_flag_and_the_warning() {
    fn no_landlock(name: &str) -> Option<String> {
        (name == crate::master::TEST_NO_LANDLOCK).then(|| "1".to_string())
    }
    let dir = tempfile::tempdir().unwrap();
    let unconfined = Ctx {
        verbs: vec!["master".into()],
        env: no_landlock,
        ..ctx(dir.path())
    };
    let provider = |name: &str, ready: bool| Outcome {
        check: name.to_string(),
        status: if ready { Status::Ok } else { Status::Missing },
        detail: String::new(),
        fix: None,
    };
    let done = [provider("claude", true), provider("tracker", true)];
    let offers = master_offers(&unconfined, &checks(), &done);
    let claude = &offers[0];
    let start = claude.start.as_deref().unwrap();
    assert!(start.contains("--unconfined"), "{start}");
    assert!(start.contains("--provider claude"), "{start}");
    assert_eq!(
        claude.warning,
        Some(crate::master::UNCONFINED_WARNING),
        "{claude:?}"
    );
    // The login check asks for nothing and says why the choice is
    // risky — not a convenience.
    let out = detect_checks(&unconfined, &[master_login_check()]);
    assert_eq!(out[0].status, Status::Ok, "{:?}", out[0]);
    assert!(out[0].detail.contains("--unconfined"), "{:?}", out[0]);
    assert!(
        out[0].detail.contains("no filesystem sandbox")
            && out[0].detail.contains("read and write your files"),
        "{:?}",
        out[0]
    );
}

#[test]
fn a_started_apply_reports_started() {
    let dir = tempfile::tempdir().unwrap();
    let on = Rc::new(Cell::new(false));
    let seen = on.clone();
    let check = Check::new(
        "svc",
        move |_| {
            if seen.get() {
                Found::Present("up".into())
            } else {
                Found::Absent("down".into())
            }
        },
        |_| "start svc".into(),
    )
    .apply(move |_| {
        on.set(true);
        Ok(Applied::Started("started again".into()))
    });
    let out = run_checks(&ctx(dir.path()), &[check], |_| {});
    assert_eq!(out[0].status, Status::Started);
    assert!(out[0].status.ready());
}

#[test]
fn the_shipped_check_list_orders_every_dependency() {
    validate(&checks());
    validate(&board_checks("http://127.0.0.1:3111"));
}

#[test]
fn detect_only_never_applies_and_reports_the_fix() {
    let dir = tempfile::tempdir().unwrap();
    let applied = Rc::new(Cell::new(0));
    let checks = [flag_check("a", applied.clone(), true)];
    let out = detect_checks(&ctx(dir.path()), &checks);
    assert_eq!(out[0].status, Status::Missing, "{:?}", out[0]);
    assert_eq!(out[0].detail, "gone");
    assert_eq!(out[0].fix.as_deref(), Some("make a"));
    assert_eq!(applied.get(), 0, "detect-only ran an apply");
}

/// Every shipped check, detect only, over an empty host: nothing is
/// created — no state dir, tracker, skill or board.
#[test]
fn the_board_list_detect_only_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let url = "http://127.0.0.1:3111";
    let out = detect_checks(&ctx, &board_checks(url));
    let names: Vec<&str> = out.iter().map(|o| o.check.as_str()).collect();
    let shipped: Vec<String> = checks().into_iter().map(|c| c.name).collect();
    assert_eq!(names, shipped, "the board runs setup's own list");
    let by = |n: &str| out.iter().find(|o| o.check == n).unwrap();
    for name in ["state_dir", "tracker", "skill"] {
        assert_eq!(by(name).status, Status::Missing, "{:?}", by(name));
        assert!(by(name).fix.is_some(), "{:?}", by(name));
    }
    assert_eq!(by("ui").status, Status::Ok);
    assert!(by("ui").detail.contains(url), "{:?}", by("ui"));
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        0,
        "detect-only created files"
    );
}

#[test]
fn checks_are_grouped_for_the_wizard() {
    assert_eq!(check_group("claude"), "provider");
    assert_eq!(check_group("pi"), "provider");
    assert_eq!(check_group("master"), "master");
    assert_eq!(check_group("daemon"), "environment");
}

#[test]
#[should_panic(expected = "not an earlier check")]
fn a_dependency_on_a_later_check_is_a_bug() {
    let late = Check::new("a", |_| Found::Present("x".into()), |_| String::new()).needs(&["b"]);
    let b = Check::new("b", |_| Found::Present("x".into()), |_| String::new());
    validate(&[late, b]);
}

/// `run_checks` validates the list in debug builds.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "not an earlier check")]
fn an_unknown_dependency_is_a_bug() {
    let dir = tempfile::tempdir().unwrap();
    let check = Check::new("a", |_| Found::Present("x".into()), |_| String::new()).needs(&["nope"]);
    run_checks(&ctx(dir.path()), &[check], |_| {});
}

#[test]
fn a_foreign_provider_entry_is_named_and_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let first = run_checks(&ctx, &[skill_check()], |_| {});
    assert_eq!(first[0].status, Status::Created, "{:?}", first[0]);
    let foreign = ctx.home.join(".claude/skills/cadence");
    std::fs::remove_file(&foreign).unwrap();
    std::fs::create_dir(&foreign).unwrap();
    std::fs::write(foreign.join("keep.txt"), "foreign\n").unwrap();
    let out = run_checks(&ctx, &[skill_check()], |_| {});
    assert_eq!(out[0].status, Status::Ok, "{:?}", out[0]);
    assert!(
        out[0].detail.contains("foreign"),
        "setup must show the conflict: {:?}",
        out[0]
    );
    assert!(out[0].detail.contains("left unchanged"), "{:?}", out[0]);
    assert_eq!(
        std::fs::read(foreign.join("keep.txt")).unwrap(),
        b"foreign\n"
    );
    assert!(foreign.is_dir());
}

#[test]
fn an_installed_skill_that_differs_is_reported_and_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let first = run_checks(&ctx, &[skill_check()], |_| {});
    assert_eq!(first[0].status, Status::Created, "{:?}", first[0]);
    let file = ctx.home.join(".agents/skills/cadence/SKILL.md");
    let link = ctx.home.join(".cursor/skills/cadence");
    // The operator edits the skill and removes one link.
    std::fs::write(&file, "operator's own skill\n").unwrap();
    std::fs::remove_file(&link).unwrap();
    let out = run_checks(&ctx, &[skill_check()], |_| {});
    assert_eq!(out[0].status, Status::Unknown, "{:?}", out[0]);
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "operator's own skill\n"
    );
    assert!(std::fs::symlink_metadata(&link).is_err(), "link re-created");
}

#[test]
fn a_probe_that_leaves_a_background_child_is_still_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let fake = dir.path().join("fake");
    // Answers at once, but its background child keeps stdout open.
    std::fs::write(&fake, "#!/bin/sh\necho 'fake 1.2.3'\n( sleep 40 ) &\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let started = std::time::Instant::now();
    let _ = version(&fake, Duration::from_secs(1));
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(10), "probe took {elapsed:?}");
}

#[test]
fn only_a_version_shaped_token_is_reported() {
    assert_eq!(
        version_token("2.1.280 (Claude Code)").as_deref(),
        Some("2.1.280")
    );
    assert_eq!(
        version_token("codex-cli 0.156.0").as_deref(),
        Some("0.156.0")
    );
    assert_eq!(
        version_token("2026.09.18-9a7762b").as_deref(),
        Some("2026.09.18-9a7762b")
    );
    assert_eq!(version_token("sk-ant-api03-abcdef"), None);
    assert_eq!(version_token("1234567890abcdef"), None);
    assert_eq!(version_token(""), None);
}

#[test]
fn a_file_signal_is_read_by_presence_only() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx(dir.path());
    let devin = PROVIDERS.iter().find(|p| p.bin == "devin").unwrap();
    let (state, _) = signed_in(&ctx, Path::new("/bin/false"), devin);
    assert_eq!(state, Some(false));
    let creds = ctx.home.join(".local/share/devin/credentials.toml");
    std::fs::create_dir_all(creds.parent().unwrap()).unwrap();
    // Unreadable: presence is the whole signal, the file is never opened.
    std::fs::write(&creds, "token = 'x'").unwrap();
    std::fs::set_permissions(&creds, std::fs::Permissions::from_mode(0o000)).unwrap();
    let (state, signal) = signed_in(&ctx, Path::new("/bin/false"), devin);
    assert_eq!(state, Some(true));
    assert!(!signal.contains("token"), "{signal}");
}
