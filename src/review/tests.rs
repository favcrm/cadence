use super::*;

const DIFF: &str = "\
diff --git a/src/main.rs b/src/main.rs
index 111..222 100644
--- a/src/main.rs
+++ b/src/main.rs
@@ -1,2 +1,3 @@
+fn helper_not_a_test() {}
 fn old() {}
diff --git a/tests/daemon.rs b/tests/daemon.rs
index 333..444 100644
--- a/tests/daemon.rs
+++ b/tests/daemon.rs
@@ -10,0 +11,6 @@
+#[test]
+fn new_daemon_wait() {
+    let a = wait_agent(\"w\", \"idle\", 10);
+    drop(a);
+}
 fn existing_test() {}
@@ -40,0 +47,4 @@
+#[test]
+fn new_quiet_test() {
+    assert_eq!(1, 1);
+}
+fn helper_without_attr() {}
+#[cfg(test)]
+fn attr_but_cfg_only() {}
+#[tokio::test]
+fn tokio_wait() {
+    wait_agent(\"w\", \"idle\", 10);
+}
diff --git a/tests/deep/sub.rs b/tests/deep/sub.rs
index 555..666 100644
--- a/tests/deep/sub.rs
+++ b/tests/deep/sub.rs
@@ -1,0 +2,4 @@
+#[test]
+fn another_wait() {
+    wait_message(\"m\");
+}
";

fn globs() -> Vec<String> {
    vec!["tests/**".into()]
}

#[test]
fn glob_matching() {
    assert!(glob_match("tests/**", "tests/daemon.rs"));
    assert!(glob_match("tests/**", "tests/deep/sub.rs"));
    assert!(!glob_match("tests/**", "src/tests/x.rs"));
    assert!(glob_match("tests/*.rs", "tests/a.rs"));
    assert!(!glob_match("tests/*.rs", "tests/deep/a.rs"));
    assert!(glob_match("a/**/b", "a/b"));
    assert!(glob_match("a/**/b", "a/x/y/b"));
    assert!(glob_match("a?c", "abc"));
    assert!(!glob_match("a?c", "a/c"));
    assert!(glob_match("*", "x"));
    assert!(!glob_match("*", "x/y"));
}

#[test]
fn new_tests_only_under_globs_and_matching_pattern() {
    let pats = vec!["wait_".to_string()];
    let tests = parse_new_tests(DIFF, &globs(), &pats);
    let names: Vec<&str> = tests.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, vec!["new_daemon_wait", "tokio_wait", "another_wait"]);
    assert_eq!(tests[0].file, "tests/daemon.rs");
    assert_eq!(tests[2].file, "tests/deep/sub.rs");
}

#[test]
fn helpers_without_test_attr_are_not_tests() {
    let tests = parse_new_tests(DIFF, &globs(), &[]);
    let names: Vec<&str> = tests.iter().map(|t| t.name.as_str()).collect();
    // #[test] and #[tokio::test] count; bare helpers and #[cfg]-only
    // functions do not.
    assert_eq!(
        names,
        vec![
            "new_daemon_wait",
            "new_quiet_test",
            "tokio_wait",
            "another_wait"
        ]
    );
}

#[test]
fn test_command_substitution() {
    let nt = NewTest {
        name: "x".into(),
        file: "tests/daemon.rs".into(),
        body: String::new(),
    };
    // Substitutions arrive shell-quoted — the template must not
    // pre-quote.
    assert_eq!(
        test_command("cargo test --test {target} {test}", &nt, &[]),
        "cargo test --test 'daemon' 'x'"
    );
}

#[test]
fn validation_and_classification() {
    assert!(valid_test_name("tests::a::b"));
    assert!(valid_test_name("new_flaky"));
    assert!(!valid_test_name("bad;name"));
    assert!(!valid_test_name("$(evil)"));
    assert!(!valid_test_name("a b"));
    assert!(!valid_test_name(""));
    assert!(safe_rel_path("tests/deep/sub.rs"));
    assert!(!safe_rel_path("../x.rs"));
    assert!(!safe_rel_path("/abs/x.rs"));
    assert!(!safe_rel_path("a;b.rs"));

    let step = |outcome: &'static str, output: &str| Step {
        name: "t".into(),
        cmd: "c".into(),
        duration_ms: 0,
        outcome,
        exit: None,
        tail: vec![],
        output: output.to_string(),
        result: None,
    };
    assert_eq!(
        classify_isolated(&step("ok", "test result: ok. 3 passed; 0 failed")),
        "pass"
    );
    // A filter that matched nothing is `unknown`, not `ok`.
    assert_eq!(
        classify_isolated(&step("ok", "test result: ok. 0 passed; 0 failed")),
        "unknown"
    );
    // Non-cargo output still classifies by exit.
    assert_eq!(classify_isolated(&step("ok", "done")), "pass");
    assert_eq!(classify_isolated(&step("fail", "boom")), "fail");
    assert_eq!(classify_isolated(&step("timeout", "")), "unknown");
}

#[test]
fn cargo_failure_extraction() {
    let out = "\
test a ... ok
test b ... FAILED
failures:

failures:
    b
    c

test result: FAILED. 1 passed; 2 failed
";
    assert_eq!(extract_failed_tests(out), vec!["b", "c"]);
}

#[test]
fn schema_heuristic() {
    // Positive lines built at runtime — source literals reading as
    // migration SQL would trip the heuristic on this file's own diff.
    let mig = format!("+ UPDATE {} SET version={}", "schema_version", 4);
    let ddl = format!("+ {} {} ADD COLUMN x", "ALTER TABLE", "agents");
    assert_eq!(schema_migration_hit(&mig).len(), 1);
    assert_eq!(schema_migration_hit(&ddl).len(), 1);
    assert!(schema_migration_hit("+let version = 4;").is_empty());
    let quoted = format!("+ {}", "\"alter table\"");
    assert!(schema_migration_hit(&quoted).is_empty());
}

#[test]
fn config_missing_names_keys() {
    let err = ReviewConfig::load(Path::new("/nonexistent-dir-xyz")).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("prepare"), "{msg}");
    assert!(msg.contains("test_globs"), "{msg}");
}

#[test]
fn config_parses() {
    let toml = r#"
prepare = ["make deps"]
gates = ["cargo fmt --check", "cargo clippy"]
full_suite = "cargo test"
test_globs = ["tests/**"]
test_command = "cargo test --test {target} {test}"
stress_pattern = ["wait_", "sleep"]
[timeouts]
gate_secs = 42
"#;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(CONFIG_FILE), toml).unwrap();
    let cfg = ReviewConfig::load(dir.path()).unwrap();
    assert_eq!(cfg.gates.len(), 2);
    assert_eq!(cfg.timeouts.gate_secs, 42);
    assert_eq!(cfg.timeouts.full_secs, 3600);
    assert_eq!(cfg.stress_pattern.0, vec!["wait_", "sleep"]);
    assert_eq!(cfg.suite_scope, SuiteScope::Full);
    assert_eq!(cfg.runner.backend, ReviewBackend::Cargo);
    assert_eq!(cfg.runner.result_format, ResultFormat::Cargo);
}

#[test]
fn config_parse_names_its_origin() {
    let origin = "abc123:cadence-review.toml";
    let err = ReviewConfig::parse(
            "prepare = []\ngates = []\nfull_suite = \"x\"\ntest_globs = [\"t/**\"]\ntest_command = \"{test}\"\n",
            origin,
        )
        .unwrap_err()
        .to_string();
    assert!(err.contains(origin) && err.contains("`gates`"), "{err}");
    let err = ReviewConfig::parse("gates = [", origin)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains(&format!("{origin} is not valid TOML")),
        "{err}"
    );
}

#[test]
fn review_baseline_scope_is_explicit_and_unknown_scope_refuses() {
    let recipe = "prepare = []\ngates = [\"true\"]\nfull_suite = \"cargo test --lib\"\ntest_globs = [\"tests/**\"]\ntest_command = \"cargo test {test}\"\n";
    let legacy = ReviewConfig::parse(recipe, "legacy").unwrap();
    assert_eq!(legacy.suite_scope.as_str(), "full");
    assert_eq!(legacy.suite_scope.label(), "Full suite");
    let baseline = ReviewConfig::parse(
        &format!("{recipe}suite_scope = \"review-baseline\"\n"),
        "baseline",
    )
    .unwrap();
    assert_eq!(baseline.suite_scope.as_str(), "review-baseline");
    assert_eq!(baseline.suite_scope.label(), "Review baseline");
    let report = json!({"full_suite": {
        "scope": baseline.suite_scope.as_str(),
        "label": baseline.suite_scope.label(),
        "outcome": "ok"
    }});
    let markdown = render_markdown(&report);
    assert!(markdown.contains("## Review baseline"));
    assert!(!markdown.contains("## Full suite"));
    assert!(ReviewConfig::parse(&format!("{recipe}suite_scope = \"none\"\n"), "bad",).is_err());
}

#[test]
fn config_comes_from_the_base_commit_and_pr_changes_are_detected() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    let g = |args: &[&str]| git(repo, args, 60).unwrap();
    g(&["init", "-q"]);
    g(&["config", "user.email", "t@t"]);
    g(&["config", "user.name", "t"]);
    g(&["commit", "-q", "--allow-empty", "-m", "no config"]);
    let bare = g(&["rev-parse", "HEAD"]);
    let base_toml = "prepare = []\ngates = [\"false\"]\nfull_suite = \"x\"\n\
                         test_globs = [\"t/**\"]\ntest_command = \"{test}\"\n";
    std::fs::write(repo.join(CONFIG_FILE), base_toml).unwrap();
    g(&["add", "-A"]);
    g(&["commit", "-q", "-m", "config"]);
    let base = g(&["rev-parse", "HEAD"]);
    // The working tree says otherwise — it is never read.
    std::fs::write(repo.join(CONFIG_FILE), base_toml.replace("false", "true")).unwrap();

    let err = config_at_base(repo, "main", &bare, 60)
        .unwrap_err()
        .to_string();
    assert!(err.contains(&bare) && err.contains("base head"), "{err}");
    let cfg = config_at_base(repo, "main", &base, 60).unwrap();
    assert_eq!(cfg.gates, vec!["false"]);

    g(&["commit", "-q", "-am", "pr weakens gates"]);
    let pr = g(&["rev-parse", "HEAD"]);
    assert!(config_changed_by_pr(repo, &base, &pr, 60).unwrap());
    assert!(!config_changed_by_pr(repo, &base, &base, 60).unwrap());
    // Added where the merge-base had none counts as a change.
    assert!(config_changed_by_pr(repo, &bare, &base, 60).unwrap());
}

#[test]
fn junit_results_name_failures_and_reject_zero_tests() {
    let xml = r#"<?xml version="1.0"?>
<testsuites tests="2" failures="1">
  <testsuite name="cadence-agent::daemon" tests="2" failures="1">
    <testcase name="healthy_test" time="0.125"></testcase>
    <testcase name="broken_test" time="0.25"><failure type="test failure">boom</failure></testcase>
  </testsuite>
</testsuites>"#;
    let summary = parse_junit(xml);
    assert!(summary.valid);
    assert_eq!(summary.test_count, 2);
    assert_eq!(summary.passed, 1);
    assert_eq!(summary.failed, 1);
    assert_eq!(summary.failed_tests, vec!["broken_test"]);
    assert_eq!(summary.tests[0].duration_s, Some(0.125));

    let zero = parse_junit("<testsuites tests=\"0\"></testsuites>");
    assert!(!zero.valid);
    assert_eq!(zero.test_count, 0);
    assert!(zero.reason.unwrap().contains("zero testcases"));

    let missing_dir = tempfile::tempdir().unwrap();
    let missing = parse_junit_file(&missing_dir.path().join("junit.xml"));
    assert!(!missing.valid);
    assert!(missing.reason.unwrap().contains("unavailable"));

    let malformed = parse_junit("<testsuites><testsuite><testcase name=\"x\">");
    assert!(!malformed.valid);
    assert!(malformed.reason.unwrap().contains("closing all tags"));
}

#[test]
fn junit_ignored_only_is_unknown_not_failure() {
    let ignored = parse_junit(
        r#"<testsuites tests="1" skipped="1" failures="0">
  <testsuite name="ignored" tests="1" skipped="1" failures="0">
    <testcase name="ignored_case"><skipped/></testcase>
  </testsuite>
</testsuites>"#,
    );
    assert!(ignored.valid);
    assert_eq!(ignored.test_count, 1);
    assert_eq!(ignored.executed_count(), 0);
    assert_eq!(
        ignored.reason.as_deref(),
        Some("JUnit report contained no executed testcases")
    );

    let step = |outcome: &'static str, result: TestRunSummary| Step {
        name: "ignored_case".into(),
        cmd: "scripts/cadence-nextest --test daemon -- ignored_case --exact".into(),
        duration_ms: 0,
        outcome,
        exit: Some(4),
        tail: Vec::new(),
        output: String::new(),
        result: Some(result),
    };
    assert_eq!(classify_isolated(&step("fail", ignored.clone())), "unknown");
    assert_eq!(classify_isolated(&step("ok", ignored)), "unknown");

    let executed = parse_junit(
        r#"<testsuites tests="1" skipped="0" failures="0">
  <testsuite name="executed" tests="1" skipped="0" failures="0">
    <testcase name="executed_case"/>
  </testsuite>
</testsuites>"#,
    );
    assert_eq!(executed.executed_count(), 1);
    assert_eq!(classify_isolated(&step("ok", executed)), "pass");
}

#[test]
fn report_exposes_cad173_schema_and_preserves_legacy_paths() {
    let summary = parse_junit(
        r#"<testsuites tests="1" skipped="0" failures="0">
  <testsuite name="contract" tests="1" skipped="0" failures="0">
    <testcase name="executed_case" time="0.125"/>
  </testsuite>
</testsuites>"#,
    );
    let step = Step {
        name: "full-suite".into(),
        cmd: "scripts/cadence-nextest --all-targets".into(),
        duration_ms: 125,
        outcome: "ok",
        exit: Some(0),
        tail: Vec::new(),
        output: String::new(),
        result: Some(summary),
    };
    let full = full_suite_report(Some(&step), "scripts/cadence-nextest", 0);

    // Canonical CAD-173 consumers read the concise top-level fields.
    assert_eq!(full["retries"], 0);
    assert_eq!(full["duration_s"], 0.125);
    assert_eq!(full["tests"].as_array().unwrap().len(), 1);
    assert_eq!(full["tests"][0]["name"], "executed_case");
    // Existing consumers retain the nested step/result representation.
    assert_eq!(full["result"]["tests"].as_array().unwrap().len(), 1);

    let gated = json!({"outcome": "pass"});
    let base = json!({"outcome": "pass"});
    let row = json!({
        "test": "executed_case",
        "result": "pass",
        "gated": gated.clone(),
        "base": base.clone(),
        "isolated_gated": gated,
        "isolated_base": base,
        "verdict": "flake-under-load",
    });
    let mut report = json!({});
    set_failure_reports(&mut report, &[row]);
    assert_eq!(report["isolated"][0]["gated"]["outcome"], "pass");
    assert_eq!(report["isolated"][0]["result"], "pass");
    assert_eq!(report["failures"][0]["isolated_base"]["outcome"], "pass");
}

#[test]
fn no_execution_full_suite_evidence_is_unknown_and_blocks() {
    let all_skipped = parse_junit(
        r#"<testsuites tests="1" skipped="1" failures="0">
  <testsuite name="ignored" tests="1" skipped="1" failures="0">
    <testcase name="ignored_case"><skipped/></testcase>
  </testsuite>
</testsuites>"#,
    );
    assert!(all_skipped.valid);
    assert_eq!(all_skipped.executed_count(), 0);

    let missing_dir = tempfile::tempdir().unwrap();
    let missing = parse_junit_file(&missing_dir.path().join("junit.xml"));
    let malformed = parse_junit("<testsuites><testsuite><testcase name=\"x\">");
    let cases = [missing, malformed, all_skipped];
    for summary in cases {
        let step = Step {
            name: "full-suite".into(),
            cmd: "scripts/cadence-nextest --all-targets".into(),
            duration_ms: 250,
            outcome: "fail",
            exit: Some(0),
            tail: Vec::new(),
            output: String::new(),
            result: Some(summary),
        };
        let row = unknown_full_suite_row(&step);
        assert_eq!(row["source"], "full_suite");
        assert_eq!(row["result"], "unknown");
        assert_eq!(row["verdict"], "inconclusive");
        assert!(row["test"].is_null(), "must not invent a testcase name");
        assert_eq!(row["gated"]["outcome"], "unknown");
        assert_eq!(row["base"]["outcome"], "unknown");

        let mut report = json!({
            "merge": {}, "prepare": [], "gates": [], "stress": [],
            "open_pr_conflicts": [], "full_suite": {"outcome": "fail"}
        });
        set_failure_reports(&mut report, &[row]);
        assert_eq!(report["isolated"].as_array().unwrap().len(), 1);
        assert_eq!(suggest(&report, false).0, "blocked");
    }
}

#[test]
fn nextest_config_requires_same_exact_backend_for_isolation() {
    let toml = r#"
prepare = ["make deps"]
gates = ["cargo fmt --check"]
full_suite = "scripts/cadence-nextest --all-targets"
test_globs = ["tests/**"]
test_command = "scripts/cadence-nextest --test {target} -- {test} --exact"
[runner]
backend = "nextest"
result_format = "junit"
result_path = "target/nextest/cadence/junit.xml"
"#;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(CONFIG_FILE), toml).unwrap();
    let cfg = ReviewConfig::load(dir.path()).unwrap();
    assert_eq!(cfg.runner.backend, ReviewBackend::Nextest);
    assert_eq!(cfg.runner.result_format, ResultFormat::Junit);

    let mismatched = toml.replace(
        "test_command = \"scripts/cadence-nextest --test {target} -- {test} --exact\"",
        "test_command = \"cargo test --test {target} {test}\"",
    );
    std::fs::write(dir.path().join(CONFIG_FILE), mismatched).unwrap();
    let err = ReviewConfig::load(dir.path()).unwrap_err().to_string();
    assert!(err.contains("full_suite and every test_command"), "{err}");
}

/// CAD-799: `test_command_lib` is optional — absent parses to
/// `None`; when present it needs `{test}` and, under the nextest
/// backend, the same pinned runner and exact-filter shape as
/// `test_command`.
#[test]
fn test_command_lib_is_optional_and_validated_like_test_command() {
    let toml = r#"
prepare = []
gates = ["true"]
full_suite = "scripts/cadence-nextest --all-targets"
test_globs = ["tests/**"]
test_command = "scripts/cadence-nextest --test {target} -- {test} --exact"
[runner]
backend = "nextest"
result_format = "junit"
result_path = "target/nextest/cadence/junit.xml"
"#;
    let cfg = ReviewConfig::parse(toml, "t").unwrap();
    assert_eq!(cfg.test_command_lib, None);

    // The key is top-level — it must sit before the `[runner]`
    // table, not after it.
    let with = |lib: &str| toml.replace("[runner]", &format!("{lib}\n[runner]"));
    let cfg = ReviewConfig::parse(
        &with("test_command_lib = \"scripts/cadence-nextest --lib -- {test} --exact\""),
        "t",
    )
    .unwrap();
    assert_eq!(
        cfg.test_command_lib.as_deref(),
        Some("scripts/cadence-nextest --lib -- {test} --exact")
    );

    for bad in [
        with("test_command_lib = \"scripts/cadence-nextest --lib --exact\""),
        with("test_command_lib = \"cargo test --lib -- {test} --exact\""),
        with("test_command_lib = \"scripts/cadence-nextest --lib {test}\""),
    ] {
        let err = ReviewConfig::parse(&bad, "t").unwrap_err().to_string();
        assert!(
            err.contains("test_command_lib")
                || err.contains("cadence-nextest")
                || err.contains("exact libtest filter"),
            "{err}"
        );
    }
}

/// CAD-799: a failing test locatable under `test_globs` runs the
/// `--test <stem>` template; a `src/` unit test (no file under the
/// globs) runs `test_command_lib` by name; without that key it
/// cannot be isolated.
#[test]
fn isolated_command_falls_back_to_the_lib_template() {
    let toml = r#"
prepare = []
gates = ["true"]
full_suite = "x"
test_globs = ["tests/**"]
test_command = "cargo test --test {target} -- {test}"
test_command_lib = "cargo test --lib --bins -- {test} --exact"
"#;
    let cfg = ReviewConfig::parse(toml, "t").unwrap();

    let cmd = isolated_command(&cfg, "t::x", Some("tests/daemon.rs".into()), &[]).unwrap();
    assert_eq!(cmd, "cargo test --test 'daemon' -- 't::x'");

    let cmd = isolated_command(&cfg, "rollout::tests::x", None, &[]).unwrap();
    assert_eq!(
        cmd,
        "cargo test --lib --bins -- 'rollout::tests::x' --exact"
    );

    let no_lib: ReviewConfig =
        ReviewConfig::parse(&toml.replace("test_command_lib", "unused_lib"), "t").unwrap();
    assert!(isolated_command(&no_lib, "rollout::tests::x", None, &[]).is_none());
    // An unsafe relative path is never executed — falls to the
    // lib template, not to `--test <stem>`.
    let cmd = isolated_command(&cfg, "x", Some("../escape.rs".into()), &[]).unwrap();
    assert_eq!(cmd, "cargo test --lib --bins -- 'x' --exact");
}

/// CAD-1727: a test in a suite module runs the `suite` target with its
/// module-qualified name; a standalone target keeps its stem.
#[test]
fn isolated_command_routes_suite_modules() {
    let toml = r#"
prepare = []
gates = ["true"]
full_suite = "x"
test_globs = ["tests/**"]
test_command = "cargo test --test {target} -- {test}"
"#;
    let cfg = ReviewConfig::parse(toml, "t").unwrap();
    let suite = vec!["daemon".to_string()];

    let cmd = isolated_command(&cfg, "daemon::x", Some("tests/daemon.rs".into()), &suite).unwrap();
    assert_eq!(cmd, "cargo test --test 'suite' -- 'daemon::x'");

    let nt = NewTest {
        name: "x".into(),
        file: "tests/daemon.rs".into(),
        body: String::new(),
    };
    assert_eq!(
        test_command(&cfg.test_command, &nt, &suite),
        "cargo test --test 'suite' -- 'daemon::x'"
    );

    let cmd = isolated_command(&cfg, "x", Some("tests/standalone.rs".into()), &suite).unwrap();
    assert_eq!(cmd, "cargo test --test 'standalone' -- 'x'");

    // A base tree before the suite target keeps the file stem and the
    // bare test name, so the same failure still runs there.
    let cmd = isolated_command(&cfg, "daemon::x", Some("tests/daemon.rs".into()), &[]).unwrap();
    assert_eq!(cmd, "cargo test --test 'daemon' -- 'x'");
}

#[test]
fn suite_child_marker_requires_outer_lock() {
    let unowned = suite_child_env(vec![("BASE".into(), "1".into())], false);
    assert_eq!(unowned, vec![("BASE".to_string(), "1".to_string())]);

    let owned = suite_child_env(vec![("BASE".into(), "1".into())], true);
    assert_eq!(owned[0], ("BASE".to_string(), "1".to_string()));
    assert!(owned.contains(&("CADENCE_SUITE_LOCK".into(), String::new())));
    assert!(owned.contains(&("CADENCE_REVIEW_SUITE_LOCK_HELD".into(), "1".into())));
}

fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let map: std::collections::HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    move |k| map.get(k).cloned()
}

fn lookup<'a>(env: &'a [(String, String)], k: &str) -> Option<&'a str> {
    env.iter()
        .find(|(key, _)| key == k)
        .map(|(_, v)| v.as_str())
}

#[test]
fn gate_env_scrubs_identity_and_keeps_tool_homes() {
    // Bare caller: tool homes derive from the real HOME, and
    // useConfigOnly is the only config entry.
    let env = gate_env(Path::new("/scratch"), env_of(&[("HOME", "/real")]));
    assert_eq!(lookup(&env, "HOME"), Some("/scratch"));
    assert_eq!(lookup(&env, "CARGO_HOME"), Some("/real/.cargo"));
    assert_eq!(lookup(&env, "RUSTUP_HOME"), Some("/real/.rustup"));
    assert_eq!(lookup(&env, "XDG_DATA_HOME"), Some("/real/.local/share"));
    assert_eq!(lookup(&env, "GIT_CONFIG_NOSYSTEM"), Some("1"));
    assert_eq!(lookup(&env, "GIT_CONFIG_COUNT"), Some("1"));
    assert_eq!(lookup(&env, "GIT_CONFIG_KEY_0"), Some("user.useConfigOnly"));
    assert_eq!(lookup(&env, "GIT_CONFIG_VALUE_0"), Some("true"));

    // Explicit tool homes win; the caller's GIT_CONFIG entries are
    // appended to, minus identity keys (any case), renumbered.
    let env = gate_env(
        Path::new("/scratch"),
        env_of(&[
            ("HOME", "/real"),
            ("CARGO_HOME", "/opt/cargo"),
            ("RUSTUP_HOME", "/opt/rustup"),
            ("XDG_DATA_HOME", "/opt/data"),
            ("GIT_CONFIG_COUNT", "4"),
            ("GIT_CONFIG_KEY_0", "safe.directory"),
            ("GIT_CONFIG_VALUE_0", "*"),
            ("GIT_CONFIG_KEY_1", "User.Email"),
            ("GIT_CONFIG_VALUE_1", "x@example.com"),
            ("GIT_CONFIG_KEY_2", "user.useConfigOnly"),
            ("GIT_CONFIG_VALUE_2", "false"),
            ("GIT_CONFIG_KEY_3", "core.autocrlf"),
            ("GIT_CONFIG_VALUE_3", ""),
        ]),
    );
    assert_eq!(lookup(&env, "CARGO_HOME"), Some("/opt/cargo"));
    assert_eq!(lookup(&env, "RUSTUP_HOME"), Some("/opt/rustup"));
    assert_eq!(lookup(&env, "XDG_DATA_HOME"), Some("/opt/data"));
    assert_eq!(lookup(&env, "GIT_CONFIG_COUNT"), Some("3"));
    assert_eq!(lookup(&env, "GIT_CONFIG_KEY_0"), Some("safe.directory"));
    assert_eq!(lookup(&env, "GIT_CONFIG_VALUE_0"), Some("*"));
    assert_eq!(lookup(&env, "GIT_CONFIG_KEY_1"), Some("core.autocrlf"));
    assert_eq!(lookup(&env, "GIT_CONFIG_VALUE_1"), Some(""));
    assert_eq!(lookup(&env, "GIT_CONFIG_KEY_2"), Some("user.useConfigOnly"));
    assert_eq!(lookup(&env, "GIT_CONFIG_VALUE_2"), Some("true"));

    // A malformed count is git's own error; the review starts over.
    let env = gate_env(Path::new("/s"), env_of(&[("GIT_CONFIG_COUNT", "x")]));
    assert_eq!(lookup(&env, "GIT_CONFIG_COUNT"), Some("1"));
    assert_eq!(lookup(&env, "CARGO_HOME"), None);
}

/// CAD-307: another local user must not be able to plant a
/// `.gitconfig` (or any tool config) in the scratch HOME, whatever
/// the caller's umask. The umask is process-wide and this binary
/// runs tests on many threads, so the umask 0002 half runs in a
/// child: this same test binary, re-exec'd with only this test under
/// `sh -c 'umask 0002; exec …'`. The parent never touches its own
/// umask.
#[test]
fn scratch_home_is_0700_under_umask_0002() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &Path| {
        format!(
            "{:o}",
            std::fs::metadata(p).unwrap().permissions().mode() & 0o7777
        )
    };
    const CHILD: &str = "CADENCE_TEST_SCRATCH_HOME_UMASK_CHILD";
    if std::env::var_os(CHILD).is_some() {
        // Control: a plain mkdir shows umask 0002 is in effect.
        let control = tempfile::tempdir().unwrap();
        let plain = control.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        assert_eq!(mode(&plain), "775", "child is not under umask 0002");
        let home = scratch_home().unwrap();
        assert_eq!(mode(home.path()), "700");
        return;
    }
    let home = scratch_home().unwrap();
    assert_eq!(mode(home.path()), "700");
    let out = Command::new("sh")
        .arg("-c")
        .arg("umask 0002 && exec \"$0\" --exact \"$1\" --test-threads=1")
        .arg(std::env::current_exe().unwrap())
        .arg("review::tests::scratch_home_is_0700_under_umask_0002")
        .env(CHILD, "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("1 passed"),
        "stdout: {stdout}\nstderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn verdict_logic() {
    let mut r = json!({"merge": {}, "prepare": [], "gates": [], "failures": [],
            "stress": [], "open_pr_conflicts": []});
    assert_eq!(suggest(&r, false).0, "pass");
    r["gates"] = json!([{"cmd": "g", "outcome": "fail"}]);
    assert_eq!(suggest(&r, false).0, "blocked");
    r["gates"] = json!([]);
    r["failures"] = json!([{"test": "x", "verdict": "flake-under-load"}]);
    assert_eq!(suggest(&r, false).0, "needs-hands-on");
    r["failures"] = json!([{"test": "x", "verdict": "regression"}]);
    assert_eq!(suggest(&r, false).0, "blocked");
    r["failures"] = json!([]);
    r["full_suite"] = json!({"outcome": "fail"});
    assert_eq!(suggest(&r, false).0, "blocked");
    r["full_suite"] = json!({"outcome": "ok"});
    // An inconclusive compare blocks — never launders into pass.
    r["failures"] = json!([{"test": "x", "verdict": "inconclusive"}]);
    assert_eq!(suggest(&r, false).0, "blocked");
    // A conflict-scan error is a reason, not a conflict.
    r["failures"] = json!([]);
    r["open_pr_conflicts"] = json!([{"pr": 9, "error": "merge-tree exited 128"}]);
    assert_eq!(suggest(&r, false).0, "needs-hands-on");
    // A failed base prepare blocks too.
    r["open_pr_conflicts"] = json!([]);
    r["base_prepare"] = json!([{"outcome": "fail"}]);
    assert_eq!(suggest(&r, false).0, "blocked");
}

/// CAD-295: an open PR that does not merge into the base has no
/// as-landed tree, so its overlap is unknown. That is named in the
/// verdict — needs hands-on, never blocking. When this PR is the
/// one that does not merge, the merge-conflict reason already
/// blocks and no second reason is added.
#[test]
fn not_assessed_open_prs_are_a_verdict_reason() {
    let clean = json!({"merge": {}, "prepare": [], "gates": [], "failures": [],
            "stress": [], "open_pr_conflicts": []});

    let mut r = clean.clone();
    r["open_pr_not_assessed"] = json!([
        {"pr": 136, "title": "a", "reason": "it does not merge into the current base"},
        {"pr": 154, "title": "b", "reason": "it does not merge into the current base"},
    ]);
    let (verdict, reasons) = suggest(&r, false);
    assert_eq!(verdict, "needs-hands-on", "{reasons:?}");
    assert_eq!(
        reasons,
        vec!["overlap not assessed with #136, #154 — they do not merge into the current base"]
    );

    r["open_pr_not_assessed"] = json!([
        {"pr": 136, "title": "a", "reason": "it does not merge into the current base"},
    ]);
    let (verdict, reasons) = suggest(&r, false);
    assert_eq!(verdict, "needs-hands-on", "{reasons:?}");
    assert_eq!(
        reasons,
        vec!["overlap not assessed with #136 — it does not merge into the current base"]
    );

    // Never raised to blocking, and never lowers a block either.
    r["gates"] = json!([{"cmd": "g", "outcome": "fail"}]);
    let (verdict, reasons) = suggest(&r, false);
    assert_eq!(verdict, "blocked");
    assert!(
        reasons
            .iter()
            .any(|s| s.starts_with("overlap not assessed with #136")),
        "{reasons:?}"
    );

    // This PR does not merge: every other PR is listed, but the
    // blocking merge-conflict reason is the only one.
    let mut r = clean.clone();
    r["merge"] = json!({"result": "conflict", "conflict_files": ["x.txt"]});
    r["open_pr_not_assessed"] = json!([
        {"pr": 7, "title": "a", "reason": "this PR does not merge into the current base"},
        {"pr": 8, "title": "b", "reason": "this PR does not merge into the current base"},
    ]);
    let (verdict, reasons) = suggest(&r, false);
    assert_eq!(verdict, "blocked");
    assert_eq!(
        reasons,
        vec!["does not merge into the current base — x.txt"],
        "no duplicate reason for this PR's own conflict"
    );
}

/// CAD-297: a not-assessed PR's advisory overlap rides inside the
/// CAD-295 reason — one reason per PR, never a level of its own —
/// and an empty hint changes nothing.
#[test]
fn advisory_overlap_folds_into_the_not_assessed_reason() {
    let clean = json!({"merge": {}, "prepare": [], "gates": [], "failures": [],
            "stress": [], "open_pr_conflicts": []});
    let mut r = clean.clone();
    r["open_pr_not_assessed"] = json!([
        {"pr": 14, "title": "a", "reason": NOT_ASSESSED_OTHER_PR,
         "advisory_overlap": ["big.txt", "src/x.rs"]},
        {"pr": 15, "title": "b", "reason": NOT_ASSESSED_OTHER_PR},
        {"pr": 16, "title": "c", "reason": NOT_ASSESSED_OTHER_PR,
         "advisory_overlap_error": "diff-tree timed out"},
    ]);
    let (verdict, reasons) = suggest(&r, false);
    assert_eq!(verdict, "needs-hands-on", "{reasons:?}");
    assert_eq!(
        reasons,
        vec![
            "overlap not assessed with \
                 #14 (advisory, not a conflict: both PRs change big.txt, src/x.rs), #15, \
                 #16 (advisory overlap unavailable: diff-tree timed out) \
                 — they do not merge into the current base"
        ]
    );

    // This PR does not merge: CAD-295 adds nothing per PR, so a
    // shared file is named once, at level 0 — the verdict is the
    // merge conflict's alone. An empty hint adds nothing.
    let mut r = clean.clone();
    r["open_pr_not_assessed"] = json!([
        {"pr": 7, "title": "a", "reason": NOT_ASSESSED_THIS_PR,
         "advisory_overlap": ["big.txt"]},
        {"pr": 8, "title": "b", "reason": NOT_ASSESSED_THIS_PR},
    ]);
    let (verdict, reasons) = suggest(&r, false);
    assert_eq!(verdict, "pass", "{reasons:?}");
    assert_eq!(
        reasons,
        vec![
            "#7 not assessed as this PR does not merge — \
                 advisory, not a conflict: both PRs change big.txt"
        ]
    );
    r["merge"] = json!({"result": "conflict", "conflict_files": ["x.txt"]});
    let (verdict, reasons) = suggest(&r, false);
    assert_eq!(verdict, "blocked");
    assert_eq!(reasons.len(), 2, "{reasons:?}");
}

/// CAD-273: a missing or untrusted runner is named as such — one
/// blocking reason, not a failed suite plus zero-test stress noise.
#[test]
fn runner_refusal_is_its_own_blocked_reason() {
    let r = json!({"merge": {}, "prepare": [], "gates": [], "open_pr_conflicts": [],
            "full_suite": {"outcome": "fail", "tail": ["",
                "cadence-nextest: pinned cargo-nextest 0.9.150 is not installed"]},
            "failures": [{"source": "full_suite", "result": "unknown",
                "reason": "JUnit report x unavailable"}],
            "stress": [{"test": "t", "runs": 5, "failures": 0, "unknown": 5}]});
    let (verdict, reasons) = suggest(&r, false);
    assert_eq!(verdict, "blocked");
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(
        reasons[0].contains("test runner refused to start"),
        "{reasons:?}"
    );
    assert!(reasons[0].contains("is not installed"), "{reasons:?}");
    // A real suite failure whose tail merely mentions the wrapper
    // earlier is still a suite failure.
    let mut real = r.clone();
    real["full_suite"]["tail"] = json!(["cadence-nextest: note", "test result: FAILED"]);
    let (_, reasons) = suggest(&real, false);
    assert!(
        !reasons.iter().any(|m| m.contains("refused to start")),
        "{reasons:?}"
    );
    assert!(
        reasons
            .iter()
            .any(|m| m.contains("no executable testcase evidence")),
        "{reasons:?}"
    );
}

#[test]
fn config_change_by_pr_is_never_a_pass() {
    let mut r = json!({"merge": {}, "prepare": [], "gates": [], "failures": [],
            "stress": [], "open_pr_conflicts": [],
            "config": {"source": "base", "base_sha": "b", "changed_by_pr": false}});
    assert_eq!(suggest(&r, false).0, "pass");
    r["config"]["changed_by_pr"] = json!(true);
    let (verdict, reasons) = suggest(&r, false);
    assert_eq!(verdict, "needs-hands-on", "{reasons:?}");
    assert!(
        reasons
            .iter()
            .any(|m| m.contains("changes cadence-review.toml") && m.contains("risk class 7")),
        "{reasons:?}"
    );
    // Already blocked stays blocked.
    r["gates"] = json!([{"cmd": "g", "outcome": "fail"}]);
    assert_eq!(suggest(&r, false).0, "blocked");
}

#[test]
fn flake_ledger_normalizes_and_expires_without_erasing_history() {
    let now = time::now_epoch();
    let entry = json!({"repo":"O/R", "test":"t"});
    let row = |repo: Value, at: i64, head: &str| json!({"repo":repo,"test":"t","at":time::iso(at),"head":head});
    let rows = vec![
        row(json!("https://github.com/O/R.git"), now, "a"),
        row(Value::Null, now - FLAKE_WINDOW_SECS, "b"),
        row(json!("o/r"), now, "c"),
        row(json!("o/r"), now - FLAKE_WINDOW_SECS - 1, "old"),
        row(json!("o/r"), now + 1, "future"),
        json!({"repo":"o/r","test":"t","head":"undated"}),
        row(json!("other/repo"), now, "other"),
    ];
    assert_eq!(
        flake_sightings(&rows, &entry, now),
        Sightings { total: 6, heads: 3 }
    );
    assert!(!flake_sightings(&rows, &entry, now + FLAKE_WINDOW_SECS + 2).known_flake());
    assert_eq!(
        normalize_flake_repo("git@github.com:O/R.git").unwrap(),
        "o/r"
    );
    for invalid in [
        "",
        "o",
        "o/r/extra",
        "https://evil.test/o/r",
        "../r",
        "o/r?token=x",
    ] {
        assert!(normalize_flake_repo(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn flake_ledger_query_is_exact_read_only_and_missing_safe() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = dir.path().join("missing").join(FLAKE_LEDGER);
    assert!(read_flakes(&ledger, None).unwrap().is_empty());
    assert!(!ledger.parent().unwrap().exists());
    let ledger = dir.path().join(FLAKE_LEDGER);
    let bytes = b"{\"test\":\"a\"}\n{\"test\":\"aa\"}\nbroken\n";
    std::fs::write(&ledger, bytes).unwrap();
    assert_eq!(read_flakes(&ledger, Some("a")).unwrap().len(), 1);
    assert!(read_flakes(&ledger, Some("A")).unwrap().is_empty());
    assert_eq!(std::fs::read(&ledger).unwrap(), bytes);
}

#[test]
fn flake_ledger_lock_times_out_and_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = dir.path().join(FLAKE_LEDGER);
    let holder = Flock::try_lock(&ledger).unwrap().unwrap();
    let other = std::fs::OpenOptions::new()
        .append(true)
        .open(&ledger)
        .unwrap();
    let started = Instant::now();
    assert!(lock_flake_file(&other, Duration::from_millis(30)).is_err());
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(std::fs::metadata(&ledger).unwrap().len(), 0);
    drop(holder);
    lock_flake_file(&other, Duration::from_millis(30)).unwrap();
}

#[test]
fn flake_ledger_needs_three_distinct_heads() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = dir.path().join("reviews").join(FLAKE_LEDGER);
    let entry = |repo: &str, test: &str, head: &str| json!({"at": time::iso(time::now_epoch()), "repo": repo, "test": test, "pr": 1, "head": head});
    let seen = |e: Value| record_flake(&ledger, &e).unwrap();
    // First sighting: one head, not known.
    let first = seen(entry("o/r", "a", "h1"));
    assert_eq!(first, Sightings { total: 1, heads: 1 });
    assert!(!first.known_flake());
    // Three sightings on one head never qualify.
    seen(entry("o/r", "a", "h1"));
    let same_head = seen(entry("o/r", "a", "h1"));
    assert_eq!(same_head, Sightings { total: 3, heads: 1 });
    assert!(!same_head.known_flake());
    // Another repo and another test never count toward (o/r, a).
    assert_eq!(seen(entry("x/y", "a", "h2")).heads, 1);
    assert_eq!(seen(entry("o/r", "b", "h2")).heads, 1);
    // Malformed lines are skipped.
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(&ledger)
        .unwrap();
    std::io::Write::write_all(&mut f, b"{not json\n\n{\"test\": 7}\n").unwrap();
    assert_eq!(seen(entry("o/r", "a", "h2")).heads, 2);
    let third = seen(entry("o/r", "a", "h3"));
    assert_eq!(third, Sightings { total: 5, heads: 3 });
    assert!(third.known_flake());
    // A fourth review of an already-seen head adds no qualifying head.
    let again = seen(entry("o/r", "a", "h3"));
    assert_eq!(again, Sightings { total: 6, heads: 3 });
}

#[test]
fn flake_ledger_appends_stay_whole_under_concurrency() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = dir.path().join(FLAKE_LEDGER);
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let ledger = ledger.clone();
            std::thread::spawn(move || {
                for n in 0..25 {
                    record_flake(
                        &ledger,
                        &json!({"repo": "o/r", "test": "t", "head": format!("h{i}-{n}"),
                                    "at": time::iso(time::now_epoch()), "pad": "x".repeat(8000)}),
                    )
                    .unwrap();
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let text = std::fs::read_to_string(&ledger).unwrap();
    assert_eq!(text.lines().count(), 200);
    assert!(text
        .lines()
        .all(|l| serde_json::from_str::<Value>(l).is_ok()));
    // The locked read makes the count exact.
    let last = record_flake(
        &ledger,
        &json!({"repo": "o/r", "test": "t", "head": "z", "at": time::iso(time::now_epoch())}),
    )
    .unwrap();
    assert_eq!(
        last,
        Sightings {
            total: 201,
            heads: 201
        }
    );
}

#[test]
fn known_flake_does_not_block_the_verdict() {
    let mut r = json!({"merge": {}, "prepare": [], "gates": [], "stress": [],
            "open_pr_conflicts": [], "full_suite": {"outcome": "fail"}});
    r["failures"] = json!([{"test": "x", "verdict": "flake-under-load",
            "flake": {"sightings": 4, "heads": 2, "known_flake": false}}]);
    assert_eq!(suggest(&r, false).0, "needs-hands-on");
    r["failures"] = json!([{"test": "x", "verdict": "flake-under-load",
            "flake": {"sightings": 4, "heads": 3, "known_flake": true}}]);
    let (verdict, reasons) = suggest(&r, false);
    assert_eq!(verdict, "pass", "{reasons:?}");
    assert!(
        reasons.iter().any(|m| m.contains("known flake")),
        "{reasons:?}"
    );
}

#[test]
fn panic_head_takes_the_named_threads_lines() {
    let out = "noise\nthread 'other' panicked\nx\nthread 'mine' (12) panicked at t.rs:1:2:\nboom\nmore\nand\ncut";
    assert_eq!(
        panic_head(out, "mine"),
        "thread 'mine' (12) panicked at t.rs:1:2:\nboom\nmore\nand"
    );
    assert_eq!(panic_head(out, "absent"), "");
}
