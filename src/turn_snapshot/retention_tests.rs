use std::path::Path;
use std::process::Command;

use super::{
    capture_after, capture_before, diff_refs, list, remove_worktree_store, run_shadow_git,
    store_dir_for, undo_by_target, DEFAULT_MAX_SNAPSHOTS,
};

fn real_git(repo: &Path, args: &[&str]) -> Vec<u8> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

#[test]
fn automatic_retention_collects_packed_ancestry_and_preserves_usable_snapshots() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    super::tests::init_real_repo(&repo);
    let canon = repo.canonicalize().unwrap();
    let shadow = store_dir_for(&state, &canon).join("repo.git");
    let initial_head = real_git(&repo, &["rev-parse", "HEAD"]);
    let real_blob = real_git(&repo, &["rev-parse", "HEAD:app.txt"]);
    let mut records = Vec::new();

    // Separate before/after contents prevent the next retained tree from
    // legitimately keeping an expired turn's blob alive.
    for i in 0..DEFAULT_MAX_SNAPSHOTS {
        let message = format!("turn-{i}");
        std::fs::write(repo.join("app.txt"), format!("before-{i}\n")).unwrap();
        let before = capture_before(&state, &repo, "worker", &message).unwrap();
        if i == 0 {
            // Legacy stores can have reflogs as well as a linear HEAD ancestry.
            run_shadow_git(
                &shadow,
                &canon,
                &["config", "core.logAllRefUpdates", "true"],
            )
            .unwrap();
        }
        std::fs::write(repo.join("app.txt"), format!("after-{i}\n")).unwrap();
        records.push(capture_after(before, "worker", &message).unwrap());
    }
    assert_eq!(list(&state, &repo).unwrap(), records);
    run_shadow_git(
        &shadow,
        &canon,
        &[
            "merge-base",
            "--is-ancestor",
            &records[0].after_sha,
            &records.last().unwrap().after_sha,
        ],
    )
    .unwrap();
    assert!(shadow.join("logs/HEAD").is_file());

    // Pack the old reachable history before pruning, including the blobs that
    // will expire. Pruning loose objects alone would miss this regression.
    let mut expired_objects = Vec::new();
    for record in &records[..2] {
        for sha in [&record.before_sha, &record.after_sha] {
            let blob =
                run_shadow_git(&shadow, &canon, &["rev-parse", &format!("{sha}:app.txt")]).unwrap();
            expired_objects.push((
                sha.clone(),
                String::from_utf8(blob).unwrap().trim().to_owned(),
            ));
        }
    }
    run_shadow_git(&shadow, &canon, &["config", "gc.bigPackThreshold", "1"]).unwrap();
    run_shadow_git(&shadow, &canon, &["repack", "-ad"]).unwrap();
    assert!(std::fs::read_dir(shadow.join("objects/pack"))
        .unwrap()
        .any(|entry| entry
            .unwrap()
            .path()
            .extension()
            .is_some_and(|ext| ext == "pack")));

    for i in DEFAULT_MAX_SNAPSHOTS..DEFAULT_MAX_SNAPSHOTS + 2 {
        let message = format!("turn-{i}");
        std::fs::write(repo.join("app.txt"), format!("before-{i}\n")).unwrap();
        let before = capture_before(&state, &repo, "worker", &message).unwrap();
        if i == DEFAULT_MAX_SNAPSHOTS {
            let overlapping = capture_before(&state, &repo, "other", "overlapping");
            assert!(overlapping.is_err(), "overlapping capture must be refused");
            assert!(
                remove_worktree_store(&state, &repo).is_err(),
                "removing a store with an active capture must be refused"
            );
        }
        std::fs::write(repo.join("app.txt"), format!("after-{i}\n")).unwrap();
        let status_before_prune = real_git(&repo, &["status", "--porcelain=v1"]);
        let head_before_prune = real_git(&repo, &["rev-parse", "HEAD"]);
        let record = capture_after(before, "worker", &message).unwrap();
        records.push(record);
        assert_eq!(
            real_git(&repo, &["status", "--porcelain=v1"]),
            status_before_prune
        );
        assert_eq!(real_git(&repo, &["rev-parse", "HEAD"]), head_before_prune);
        assert_eq!(head_before_prune, initial_head);
        assert_eq!(real_git(&repo, &["rev-parse", "HEAD:app.txt"]), real_blob);

        let dropped = i + 1 - DEFAULT_MAX_SNAPSHOTS;
        let retained = list(&state, &repo).unwrap();
        assert_eq!(retained, records[dropped..]);
        let newest = retained.last().unwrap();
        let patch = diff_refs(&state, &repo, &newest.before_sha, Some(&newest.after_sha)).unwrap();
        assert!(patch.contains(&format!("-before-{i}")), "{patch}");
        assert!(patch.contains(&format!("+after-{i}")), "{patch}");
        for (commit, blob) in &expired_objects[..dropped * 2] {
            assert!(
                run_shadow_git(&shadow, &canon, &["cat-file", "-e", commit]).is_err(),
                "expired commit {commit} remains"
            );
            assert!(
                run_shadow_git(&shadow, &canon, &["cat-file", "-e", blob]).is_err(),
                "expired blob {blob} remains"
            );
        }
        for record in &retained {
            for sha in [&record.before_sha, &record.after_sha] {
                run_shadow_git(&shadow, &canon, &["cat-file", "-e", sha]).unwrap();
            }
        }
    }

    let retained = list(&state, &repo).unwrap();
    let latest = retained.last().unwrap();
    let patch = diff_refs(&state, &repo, &latest.before_sha, Some(&latest.after_sha)).unwrap();
    assert!(
        patch.contains(&format!("-before-{}", DEFAULT_MAX_SNAPSHOTS + 1)),
        "{patch}"
    );
    assert!(
        patch.contains(&format!("+after-{}", DEFAULT_MAX_SNAPSHOTS + 1)),
        "{patch}"
    );
    let outcome = undo_by_target(&state, &repo, &latest.after_sha, false).unwrap();
    assert_eq!(outcome.message_id, latest.message_id);
    assert_eq!(
        std::fs::read_to_string(repo.join("app.txt")).unwrap(),
        format!("before-{}\n", DEFAULT_MAX_SNAPSHOTS + 1)
    );
    assert_eq!(real_git(&repo, &["rev-parse", "HEAD"]), initial_head);
}

#[test]
fn capture_before_recovers_interrupted_prune() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    super::tests::init_real_repo(&repo);
    let canon = repo.canonicalize().unwrap();
    let store = store_dir_for(&state, &canon);
    let shadow = store.join("repo.git");
    let mut records = Vec::new();

    for i in 0..2 {
        let message = format!("turn-{i}");
        std::fs::write(repo.join("app.txt"), format!("before-{i}\n")).unwrap();
        let before = capture_before(&state, &repo, "worker", &message).unwrap();
        std::fs::write(repo.join("app.txt"), format!("after-{i}\n")).unwrap();
        records.push(capture_after(before, "worker", &message).unwrap());
    }
    // An abandoned pre-turn capture leaves HEAD beyond the latest indexed SHA.
    std::fs::write(repo.join("app.txt"), "unrecorded-before\n").unwrap();
    drop(capture_before(&state, &repo, "worker", "abandoned").unwrap());
    let expired = &records[0];
    let retained = &records[1];
    let mut expired_objects = Vec::new();
    for sha in [&expired.before_sha, &expired.after_sha] {
        let blob =
            run_shadow_git(&shadow, &canon, &["rev-parse", &format!("{sha}:app.txt")]).unwrap();
        expired_objects.push((
            sha.clone(),
            String::from_utf8(blob).unwrap().trim().to_owned(),
        ));
    }
    run_shadow_git(&shadow, &canon, &["config", "gc.bigPackThreshold", "1"]).unwrap();
    run_shadow_git(&shadow, &canon, &["repack", "-ad"]).unwrap();

    // Simulate a crash after the durable index trim, before object collection.
    std::fs::write(
        store.join("snapshots.json"),
        serde_json::to_vec(&records[1..]).unwrap(),
    )
    .unwrap();
    let marker = store.join("prune.pending");
    std::fs::write(&marker, b"").unwrap();
    let head_ref = run_shadow_git(&shadow, &canon, &["symbolic-ref", "HEAD"]).unwrap();
    let head_ref = String::from_utf8(head_ref).unwrap();
    let ref_lock = shadow.join(format!("{}.lock", head_ref.trim()));
    std::fs::write(&ref_lock, b"").unwrap();
    let gc_lock = shadow.join("gc.pid.lock");
    std::fs::write(&gc_lock, b"").unwrap();
    for (commit, blob) in &expired_objects {
        run_shadow_git(&shadow, &canon, &["cat-file", "-e", commit]).unwrap();
        run_shadow_git(&shadow, &canon, &["cat-file", "-e", blob]).unwrap();
    }

    std::fs::write(repo.join("app.txt"), "after-interruption\n").unwrap();
    let _capture = capture_before(&state, &repo, "worker", "resumed").unwrap();
    assert!(
        !marker.exists(),
        "completed recovery must remove its marker"
    );
    assert!(
        !ref_lock.exists(),
        "recovery must remove the stale HEAD ref lock"
    );
    assert!(
        !gc_lock.exists(),
        "recovery must remove the stale foreground Git lock"
    );
    for (commit, blob) in &expired_objects {
        assert!(
            run_shadow_git(&shadow, &canon, &["cat-file", "-e", commit]).is_err(),
            "expired commit {commit} remains"
        );
        assert!(
            run_shadow_git(&shadow, &canon, &["cat-file", "-e", blob]).is_err(),
            "expired blob {blob} remains"
        );
    }
    assert_eq!(list(&state, &repo).unwrap(), records[1..]);
    for sha in [&retained.before_sha, &retained.after_sha] {
        run_shadow_git(&shadow, &canon, &["cat-file", "-e", sha]).unwrap();
    }
    let patch = diff_refs(
        &state,
        &repo,
        &retained.before_sha,
        Some(&retained.after_sha),
    )
    .unwrap();
    assert!(patch.contains("-before-1"), "{patch}");
    assert!(patch.contains("+after-1"), "{patch}");
}

#[test]
fn capture_after_refuses_a_replaced_checkout_path() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let repo = tmp.path().join("repo");
    let moved_repo = tmp.path().join("moved-repo");
    let replacement = tmp.path().join("replacement");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&replacement).unwrap();
    super::tests::init_real_repo(&repo);
    std::fs::write(replacement.join("app.txt"), "replacement-only\n").unwrap();

    let before = capture_before(&state, &repo, "worker", "replaced").unwrap();
    std::fs::rename(&repo, &moved_repo).unwrap();
    std::os::unix::fs::symlink(&replacement, &repo).unwrap();

    assert!(
        capture_after(before, "worker", "replaced").is_err(),
        "capture must not follow a replaced checkout path"
    );
    assert_eq!(
        std::fs::read_to_string(replacement.join("app.txt")).unwrap(),
        "replacement-only\n"
    );
    std::fs::remove_file(&repo).unwrap();
    std::fs::rename(&moved_repo, &repo).unwrap();
    assert!(
        list(&state, &repo).unwrap().is_empty(),
        "a refused capture must not publish a snapshot"
    );
}

#[test]
fn capture_after_refuses_a_different_checkout_at_the_same_path() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let repo = tmp.path().join("repo");
    let moved_repo = tmp.path().join("moved-repo");
    let replacement = tmp.path().join("replacement");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&replacement).unwrap();
    super::tests::init_real_repo(&repo);
    super::tests::init_real_repo(&replacement);
    std::fs::write(replacement.join("app.txt"), "replacement-only\n").unwrap();

    let before = capture_before(&state, &repo, "worker", "replaced").unwrap();
    std::fs::rename(&repo, &moved_repo).unwrap();
    std::fs::rename(&replacement, &repo).unwrap();

    assert!(
        capture_after(before, "worker", "replaced").is_err(),
        "capture must refuse a different checkout at the same path"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("app.txt")).unwrap(),
        "replacement-only\n"
    );
    std::fs::rename(&repo, &replacement).unwrap();
    std::fs::rename(&moved_repo, &repo).unwrap();
    assert!(
        list(&state, &repo).unwrap().is_empty(),
        "a refused capture must not publish a snapshot"
    );
}

#[test]
fn capture_after_refuses_a_retargeted_checkout_symlink() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let original = tmp.path().join("original");
    let replacement = tmp.path().join("replacement");
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&original).unwrap();
    std::fs::create_dir_all(&replacement).unwrap();
    super::tests::init_real_repo(&original);
    super::tests::init_real_repo(&replacement);
    std::fs::write(replacement.join("app.txt"), "replacement-only\n").unwrap();
    std::os::unix::fs::symlink(&original, &repo).unwrap();

    let before = capture_before(&state, &repo, "worker", "retargeted").unwrap();
    std::fs::remove_file(&repo).unwrap();
    std::os::unix::fs::symlink(&replacement, &repo).unwrap();

    assert!(
        capture_after(before, "worker", "retargeted").is_err(),
        "capture must refuse a retargeted checkout symlink"
    );
    assert_eq!(
        std::fs::read_to_string(replacement.join("app.txt")).unwrap(),
        "replacement-only\n"
    );
    assert!(
        list(&state, &original).unwrap().is_empty(),
        "a refused capture must not publish a snapshot"
    );
}

#[test]
fn spawned_git_keeps_store_locked_until_it_exits() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::process::CommandExt;
    use std::time::{Duration, Instant};

    struct ChildGuard(std::process::Child, bool);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            if self.1 {
                // The Git alias can run in a shell child that also holds the lock.
                let _ = crate::reaper::status(
                    Command::new("kill")
                        .args(["-s", "KILL"])
                        .arg(format!("-{}", self.0.id())),
                );
                let _ = self.0.wait();
            }
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    super::tests::init_real_repo(&repo);
    drop(capture_before(&state, &repo, "worker", "setup").unwrap());
    let canon = repo.canonicalize().unwrap();
    let store = store_dir_for(&state, &canon);
    let fifo = tmp.path().join("release");
    assert!(crate::reaper::status(Command::new("mkfifo").arg(&fifo))
        .unwrap()
        .success());

    let lock = super::lock_store(&store).unwrap();
    let mut cmd = super::shadow_git(
        &store.join("repo.git"),
        &canon,
        &[
            "-c",
            "alias.wait-capture=!printf 'ready\\n'; IFS= read -r signal < \"$CADENCE_TEST_FIFO\"",
            "wait-capture",
        ],
    );
    cmd.env("CADENCE_TEST_FIFO", &fifo).process_group(0);
    let mut child = ChildGuard(super::spawn_locked_git(&mut cmd, &lock).unwrap(), true);
    let stdout = child.0.stdout.take().unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(stdout).read_line(&mut line);
        let _ = ready_tx.send((result, line));
    });
    let (result, line) = ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    result.unwrap();
    assert_eq!(line, "ready\n");
    drop(lock);

    let err = match capture_before(&state, &repo, "worker", "blocked") {
        Ok(_) => panic!("capture succeeded while Git held the store lock"),
        Err(err) => err,
    };
    assert!(err.to_string().contains("busy"), "{err}");

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut writer = loop {
        match std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&fifo)
        {
            Ok(writer) => break writer,
            Err(err) if err.raw_os_error() == Some(libc::ENXIO) && Instant::now() < deadline => {
                std::thread::yield_now();
            }
            Err(err) => panic!("opening release FIFO: {err}"),
        }
    };
    writer.write_all(b"release\n").unwrap();
    drop(writer);
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "git did not exit after release");
        std::thread::yield_now();
    };
    child.1 = false;
    assert!(status.success(), "git exited with {status}");
    drop(capture_before(&state, &repo, "worker", "resumed").unwrap());
}
