use super::*;
use std::sync::{Arc, Barrier};
use std::time::Duration;

fn init_repo(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"t\"\nversion = \"0.0.0\"\n",
    )
    .unwrap();
    fs::write(dir.join("Cargo.lock"), "# lock\n").unwrap();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .status()
            .unwrap();
        assert!(status.success(), "{args:?}");
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "init"]);
}

fn limits_one() -> Limits {
    Limits {
        build_slots: 1,
        jobs_per_lane: 4,
    }
}

fn submit_repo(state: &Path, repo: &Path, filter: &str, no_cache: bool, env_lock: &str) -> Value {
    let mut env = BTreeMap::new();
    env.insert("CADENCE_SUITE_LOCK".into(), env_lock.into());
    env.insert("CADENCE_ALIAS".into(), "should-not-key".into());
    env.insert(
        "CADENCE_STATE_DIR".into(),
        "/home/ubuntu/.local/state/cadence".into(),
    );
    submit_with(
        state,
        &Submit {
            worktree: repo.to_path_buf(),
            filter: filter.into(),
            full: false,
            no_cache,
            env,
            rustflags: String::new(),
            features: String::new(),
            priority: "dev".into(),
            by: "cur-129".into(),
        },
        &limits_one(),
        &Runner::Shell("exit 0\n".into()),
    )
    .unwrap()
}

fn settle(worker: &mut Worker) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        worker.tick().unwrap();
        let view = queue_view(&worker.state_dir).unwrap();
        let running = view["running"].as_array().map(|a| a.len()).unwrap_or(0);
        let queued = view["queued"].as_u64().unwrap_or(0);
        if running == 0 && queued == 0 {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "job did not finish");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn allowlist_drops_identity_and_state_dir() {
    let env = allowlisted_env([
        ("CADENCE_ALIAS", "cur-129"),
        ("CADENCE_STATE_DIR", "/home/ubuntu/.local/state/cadence"),
        ("CADENCE_SUITE_LOCK", "/tmp/suite"),
        ("PATH", "/usr/bin"),
        ("CADENCE_TEST_SEAM", "1"),
    ]);
    assert_eq!(env.len(), 1);
    assert_eq!(
        env.get("CADENCE_SUITE_LOCK").map(String::as_str),
        Some("/tmp/suite")
    );
}

#[test]
fn child_env_never_points_at_the_daemon_state() {
    let tmp = tempfile::tempdir().unwrap();
    let daemon = tmp.path().join("state");
    fs::create_dir_all(&daemon).unwrap();
    let isolation = daemon.join("test-queue/run/tq-1");
    fs::create_dir_all(isolation.join("state")).unwrap();
    let mut pass = BTreeMap::new();
    pass.insert("PATH".into(), "/usr/bin".into());
    pass.insert(
        "CADENCE_STATE_DIR".into(),
        "/home/ubuntu/.local/state/cadence".into(),
    );
    pass.insert("CADENCE_ALIAS".into(), "cur-129".into());
    pass.insert("SECRET".into(), "nope".into());
    pass.insert("RUSTUP_HOME".into(), "/opt/rustup".into());
    let mut bound = BTreeMap::new();
    bound.insert(
        "CADENCE_REVIEW_CONFIG".into(),
        "/tmp/review-contract".into(),
    );
    bound.insert(
        "CADENCE_STATE_DIR".into(),
        "/home/ubuntu/.local/state/cadence".into(),
    );
    let env = child_env(&IsoSpec {
        daemon_state: &daemon,
        isolation: &isolation,
        jobs: 4,
        port: 3110,
        pass: &pass,
        bound: &bound,
        rustflags: "--cfg cadence_bound",
    })
    .unwrap();
    let state = env.get("CADENCE_STATE_DIR").unwrap();
    assert_ne!(state, daemon.to_str().unwrap());
    assert_ne!(state, "/home/ubuntu/.local/state/cadence");
    assert!(state.ends_with("test-queue/run/tq-1/state"), "{state}");
    assert_eq!(env.get("CARGO_BUILD_JOBS").map(String::as_str), Some("4"));
    assert_eq!(env.get("CADENCE_PORT").map(String::as_str), Some("3110"));
    assert_eq!(
        env.get("RUSTUP_HOME").map(String::as_str),
        Some("/opt/rustup")
    );
    assert!(!env.contains_key("CADENCE_ALIAS"));
    assert!(!env.contains_key("SECRET"));
    assert!(!env
        .values()
        .any(|v| v == "/home/ubuntu/.local/state/cadence"));
    assert_eq!(
        env.get("CADENCE_REVIEW_CONFIG").map(String::as_str),
        Some("/tmp/review-contract")
    );
    assert_eq!(
        env.get("RUSTFLAGS").map(String::as_str),
        Some("--cfg cadence_bound")
    );
}

#[test]
fn worktree_inside_the_daemon_state_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let repo = state.join("repo");
    fs::create_dir_all(&state).unwrap();
    init_repo(&repo);
    let err = submit_with(
        &state,
        &Submit {
            worktree: repo,
            filter: String::new(),
            full: false,
            no_cache: false,
            env: BTreeMap::new(),
            rustflags: String::new(),
            features: String::new(),
            priority: "dev".into(),
            by: "cur-129".into(),
        },
        &limits_one(),
        &Runner::Shell("exit 0\n".into()),
    )
    .unwrap_err();
    assert!(err.to_string().contains("daemon state"), "{err}");
}

#[test]
fn cache_hit_returns_the_same_job_and_no_cache_reruns() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&state).unwrap();
    init_repo(&repo);
    let first = submit_repo(&state, &repo, "alpha", false, "/tmp/suite");
    assert_eq!(first["cache"], "miss");
    let mut worker = Worker::new(&state, limits_one(), Runner::Shell("exit 0\n".into())).unwrap();
    settle(&mut worker);
    let again = submit_repo(&state, &repo, "alpha", false, "/tmp/suite");
    assert_eq!(again["cache"], "hit");
    assert_eq!(again["id"], first["id"]);
    assert!(again["age_secs"].as_u64().is_some());
    let forced = submit_repo(&state, &repo, "alpha", true, "/tmp/suite");
    assert_eq!(forced["cache"], "miss");
    assert_ne!(forced["id"], first["id"]);
}

#[test]
fn a_failure_is_not_a_cache_hit() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&state).unwrap();
    init_repo(&repo);
    let first = submit_repo(&state, &repo, "alpha", false, "/tmp/suite");
    let mut worker = Worker::new(&state, limits_one(), Runner::Shell("exit 3\n".into())).unwrap();
    settle(&mut worker);
    let view = status(&state, first["id"].as_str().unwrap()).unwrap();
    assert_eq!(view["state"], "failed");
    assert_eq!(view["exit_code"], 3);
    let again = submit_repo(&state, &repo, "alpha", false, "/tmp/suite");
    assert_eq!(again["cache"], "miss");
    assert_ne!(again["id"], first["id"]);
    let ledger = fs::read_to_string(state.join("reviews/test-runs.jsonl")).unwrap();
    assert!(ledger.contains("\"outcome\":\"failed\""), "{ledger}");
    assert!(ledger.contains("\"tree\""), "{ledger}");
}

#[test]
fn a_different_filter_or_env_is_a_different_key() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&state).unwrap();
    init_repo(&repo);
    let a = submit_repo(&state, &repo, "alpha", false, "/tmp/suite");
    let b = submit_repo(&state, &repo, "beta", false, "/tmp/suite");
    let c = submit_repo(&state, &repo, "alpha", false, "/tmp/other");
    assert_ne!(a["id"], b["id"]);
    assert_ne!(a["key"], b["key"]);
    assert_ne!(a["key"], c["key"]);
}

#[test]
fn concurrent_submits_of_the_same_tree_join_one_job() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&state).unwrap();
    init_repo(&repo);
    let state = Arc::new(state);
    let repo = Arc::new(repo);
    let barrier = Arc::new(Barrier::new(2));
    let mut handles = Vec::new();
    for _ in 0..2 {
        let (state, repo, barrier) = (Arc::clone(&state), Arc::clone(&repo), Arc::clone(&barrier));
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            submit_repo(&state, &repo, "alpha", false, "/tmp/suite")
        }));
    }
    let ids: Vec<String> = handles
        .into_iter()
        .map(|h| h.join().unwrap()["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids[0], ids[1], "{ids:?}");
}

#[test]
fn no_cache_joins_an_inflight_run_but_not_a_finished_one() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&state).unwrap();
    init_repo(&repo);
    let hold = r#"
touch "$CADENCE_TEST_ISOLATION/started"
while [ ! -f "$CADENCE_TEST_ISOLATION/go" ]; do sleep 0.02; done
exit 0
"#;
    let first = submit_repo(&state, &repo, "alpha", true, "/tmp/suite");
    let mut worker = Worker::new(&state, limits_one(), Runner::Shell(hold.into())).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        worker.tick().unwrap();
        let marker = PathBuf::from(first["isolation_dir"].as_str().unwrap()).join("started");
        if marker.exists() {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "runner did not start");
        std::thread::sleep(Duration::from_millis(20));
    }
    let joined = submit_repo(&state, &repo, "alpha", true, "/tmp/suite");
    assert_eq!(joined["joined"], true);
    assert_eq!(joined["id"], first["id"]);
    fs::write(
        PathBuf::from(first["isolation_dir"].as_str().unwrap()).join("go"),
        "1",
    )
    .unwrap();
    settle(&mut worker);
    let rerun = submit_repo(&state, &repo, "alpha", true, "/tmp/suite");
    assert_eq!(rerun["cache"], "miss");
    assert_ne!(rerun["id"], first["id"]);
}

#[test]
fn fifo_runs_one_at_a_time_in_submit_order() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&state).unwrap();
    init_repo(&repo);
    let hold = r#"
echo "$CADENCE_TEST_JOB_WAIT" >> "$CADENCE_TEST_ISOLATION/order" || true
touch "$CADENCE_TEST_ISOLATION/started"
while [ ! -f "$CADENCE_TEST_ISOLATION/go" ]; do sleep 0.02; done
exit 0
"#;
    // The shell runner does not receive the job id in argv. Record
    // order by which isolation dir starts first.
    let a = submit_repo(&state, &repo, "alpha", false, "/tmp/suite");
    let b = submit_repo(&state, &repo, "beta", false, "/tmp/suite");
    let mut worker = Worker::new(&state, limits_one(), Runner::Shell(hold.into())).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        worker.tick().unwrap();
        let started = PathBuf::from(a["isolation_dir"].as_str().unwrap()).join("started");
        if started.exists() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "first job did not start"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let view = queue_view(&state).unwrap();
    assert_eq!(view["holder"], a["id"]);
    assert_eq!(view["queued"], 1);
    assert!(!PathBuf::from(b["isolation_dir"].as_str().unwrap())
        .join("started")
        .exists());
    fs::write(
        PathBuf::from(a["isolation_dir"].as_str().unwrap()).join("go"),
        "1",
    )
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        worker.tick().unwrap();
        let started = PathBuf::from(b["isolation_dir"].as_str().unwrap()).join("started");
        if started.exists() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "second job did not start"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    fs::write(
        PathBuf::from(b["isolation_dir"].as_str().unwrap()).join("go"),
        "1",
    )
    .unwrap();
    settle(&mut worker);
    let a_done = status(&state, a["id"].as_str().unwrap()).unwrap();
    assert_eq!(a_done["state"], "passed");
    assert!(a_done["seq"].as_u64() < b["seq"].as_u64());
}

#[test]
fn a_full_run_does_not_share_the_queue() {
    let running = vec![Job {
        id: "tq-full".into(),
        seq: 1,
        state: "running".into(),
        key: "k".into(),
        worktree: "/w".into(),
        filter: String::new(),
        full: true,
        tree: "t".into(),
        commit: "c".into(),
        repo: "r".into(),
        by: "b".into(),
        no_cache: false,
        runner: "shell".into(),
        argv: vec![],
        created_at: 0.0,
        started_at: Some(0.0),
        finished_at: None,
        exit_code: None,
        outcome: None,
        pid: Some(1),
        port: Some(3110),
        cargo_build_jobs: 4,
        isolation_dir: "/i".into(),
        log_path: "/i/log".into(),
        queued_ms: Some(0),
        execute_ms: None,
        features: String::new(),
        priority: "dev".into(),
        env: BTreeMap::new(),
        rustflags: String::new(),
    }];
    let queued = vec![Job {
        full: false,
        seq: 2,
        id: "tq-next".into(),
        state: "queued".into(),
        ..running[0].clone()
    }];
    assert!(select_next(&running, &queued, 3).is_empty());
}

fn record_for(
    repo: &Path,
    features: &str,
    env: &BTreeMap<String, String>,
    rustflags: &str,
) -> Value {
    let tree = git(repo, &["rev-parse", "HEAD^{tree}"]).unwrap();
    let argv = cargo_argv("", false, features, "2");
    KeyParts {
        repo: "path:test",
        tree: &tree,
        filter: "",
        full: false,
        features,
        env,
        rustflags,
        jobs: 4,
        worktree: repo,
        argv: &argv,
        runner: "shell",
    }
    .record()
    .unwrap()
}

#[test]
fn cache_key_drops_tree_features_or_toolchain_and_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    let mut env_a = BTreeMap::new();
    env_a.insert("CADENCE_PM_DIR".into(), "/tmp/pm-a".into());
    let mut env_b = BTreeMap::new();
    env_b.insert("CADENCE_PM_DIR".into(), "/tmp/pm-b".into());
    let base = record_for(&repo, "feat_a", &env_a, "--cfg cadence_bound");
    let other_features = record_for(&repo, "feat_b", &env_a, "--cfg cadence_bound");
    let other_env = record_for(&repo, "feat_a", &env_b, "--cfg cadence_bound");
    assert_ne!(cache_key(&base), cache_key(&other_features));
    assert_ne!(cache_key(&base), cache_key(&other_env));
    assert_eq!(base["features"], "feat_a");
    assert_eq!(base["env"]["CADENCE_PM_DIR"], "/tmp/pm-a");
    assert!(base["argv"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "feat_a"));
    assert!(base["toolchain"]["rustc"]
        .as_str()
        .unwrap()
        .contains("rustc"));
    for field in ["tree", "features", "toolchain"] {
        assert!(
            base.get(field).is_some(),
            "cache key is missing {field}; deleting it must fail this test"
        );
        let mut stripped = base.clone();
        assert!(stripped.as_object_mut().unwrap().remove(field).is_some());
        assert_ne!(
            cache_key(&base),
            cache_key(&stripped),
            "{field} is not part of the cache key"
        );
    }
}

#[test]
fn a_cache_hit_is_a_run_whose_child_saw_the_hashed_env() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&state).unwrap();
    init_repo(&repo);
    let mut env = BTreeMap::new();
    env.insert(
        "CADENCE_REVIEW_CONFIG".into(),
        "/tmp/review-contract".into(),
    );
    env.insert("CADENCE_SUITE_LOCK".into(), "/tmp/suite-contract".into());
    env.insert("CADENCE_ALIAS".into(), "forged-alias".into());
    env.insert(
        "CADENCE_STATE_DIR".into(),
        "/home/ubuntu/.local/state/cadence".into(),
    );
    let submit = Submit {
        worktree: repo,
        filter: "alpha".into(),
        full: false,
        no_cache: false,
        env,
        rustflags: "--cfg cadence_bound".into(),
        features: "feat_a".into(),
        priority: "dev".into(),
        by: "cur-129".into(),
    };
    let script = "env | sort > \"$CADENCE_TEST_ISOLATION/child-env\"\nexit 0\n";
    let first = submit_with(
        &state,
        &submit,
        &limits_one(),
        &Runner::Shell(script.into()),
    )
    .unwrap();
    let mut worker = Worker::new(&state, limits_one(), Runner::Shell(script.into())).unwrap();
    settle(&mut worker);
    let dumped = fs::read_to_string(
        PathBuf::from(first["isolation_dir"].as_str().unwrap()).join("child-env"),
    )
    .unwrap();
    assert!(
        dumped
            .lines()
            .any(|l| l == "CADENCE_REVIEW_CONFIG=/tmp/review-contract"),
        "{dumped}"
    );
    assert!(
        dumped
            .lines()
            .any(|l| l == "CADENCE_SUITE_LOCK=/tmp/suite-contract"),
        "{dumped}"
    );
    assert!(
        dumped.lines().any(|l| l == "RUSTFLAGS=--cfg cadence_bound"),
        "{dumped}"
    );
    assert!(!dumped.contains("CADENCE_ALIAS="), "{dumped}");
    assert!(
        !dumped.contains("/home/ubuntu/.local/state/cadence\n"),
        "{dumped}"
    );
    let again = submit_with(
        &state,
        &submit,
        &limits_one(),
        &Runner::Shell(script.into()),
    )
    .unwrap();
    assert_eq!(again["cache"], "hit");
    assert_eq!(again["id"], first["id"]);
}

#[test]
fn status_and_log_reject_absolute_dotdot_and_forged_ids() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    fs::create_dir_all(&state).unwrap();
    let secret = tmp.path().join("secret.txt");
    fs::write(&secret, "SECRET-BYTES").unwrap();
    let secret_id = secret.to_str().unwrap();
    for id in [
        secret_id,
        "/tmp/pwn",
        "..",
        "../secret.txt",
        "tq-aaaaaaaa/../../etc/passwd",
        "tq-DEADBEEF",
        "operator",
        "",
        "tq-aaaaaaa",
        "tq-aaaaaaaa ",
    ] {
        let status_err = status(&state, id).unwrap_err();
        let log_err = log(&state, id).unwrap_err();
        let status_text = status_err.to_string();
        let log_text = log_err.to_string();
        assert!(
            status_text.contains("must look like"),
            "status {id:?}: {status_text}"
        );
        assert!(
            log_text.contains("must look like"),
            "log {id:?}: {log_text}"
        );
        assert!(!status_text.contains("SECRET-BYTES"), "{status_text}");
        assert!(!log_text.contains("SECRET-BYTES"), "{log_text}");
    }
    let missing = status(&state, "tq-00000000").unwrap_err();
    assert!(
        missing.to_string().contains("unknown test job"),
        "{missing}"
    );
}

#[test]
fn a_later_review_job_starts_before_an_earlier_dev_job() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&state).unwrap();
    init_repo(&repo);
    let hold = r#"
touch "$CADENCE_TEST_ISOLATION/started"
while [ ! -f "$CADENCE_TEST_ISOLATION/go" ]; do sleep 0.02; done
exit 0
"#;
    let mut dev_env = BTreeMap::new();
    dev_env.insert("CADENCE_SUITE_LOCK".into(), "/tmp/suite".into());
    let dev = submit_with(
        &state,
        &Submit {
            worktree: repo.clone(),
            filter: "alpha".into(),
            full: false,
            no_cache: false,
            env: dev_env.clone(),
            rustflags: String::new(),
            features: String::new(),
            priority: "dev".into(),
            by: "cur-129".into(),
        },
        &limits_one(),
        &Runner::Shell(hold.into()),
    )
    .unwrap();
    let review = submit_with(
        &state,
        &Submit {
            worktree: repo,
            filter: "beta".into(),
            full: false,
            no_cache: false,
            env: dev_env,
            rustflags: String::new(),
            features: String::new(),
            priority: "review".into(),
            by: "cur-129".into(),
        },
        &limits_one(),
        &Runner::Shell(hold.into()),
    )
    .unwrap();
    assert!(dev["seq"].as_u64() < review["seq"].as_u64());
    let mut worker = Worker::new(&state, limits_one(), Runner::Shell(hold.into())).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        worker.tick().unwrap();
        let started = PathBuf::from(review["isolation_dir"].as_str().unwrap()).join("started");
        if started.exists() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "review job did not start"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !PathBuf::from(dev["isolation_dir"].as_str().unwrap())
            .join("started")
            .exists(),
        "dev job started ahead of the review job"
    );
    let view = queue_view(&state).unwrap();
    assert_eq!(view["holder"], review["id"]);
    fs::write(
        PathBuf::from(review["isolation_dir"].as_str().unwrap()).join("go"),
        "1",
    )
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        worker.tick().unwrap();
        let started = PathBuf::from(dev["isolation_dir"].as_str().unwrap()).join("started");
        if started.exists() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "dev job did not start"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    fs::write(
        PathBuf::from(dev["isolation_dir"].as_str().unwrap()).join("go"),
        "1",
    )
    .unwrap();
    settle(&mut worker);
}
