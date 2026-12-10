use super::*;

#[test]
fn preflight_preserves_nested_empty_entries_and_refuses_symlinks() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("empty")).unwrap();
    fs::write(root.path().join("note.txt"), "").unwrap();
    fs::write(root.path().join("blob.bin"), b"abc").unwrap();
    fs::create_dir(root.path().join("nested")).unwrap();
    fs::write(root.path().join("nested/child.txt"), b"nested").unwrap();
    std::os::unix::fs::symlink("note.txt", root.path().join("link.txt")).unwrap();
    assert!(walk_local(root.path(), None).is_err());

    fs::remove_file(root.path().join("link.txt")).unwrap();
    let first = walk_local(root.path(), None).unwrap();
    let rels: Vec<_> = first.iter().map(|e| e.rel.clone()).collect();
    assert_eq!(
        rels,
        vec![
            "blob.bin".to_string(),
            "empty".to_string(),
            "nested".to_string(),
            "nested/child.txt".to_string(),
            "note.txt".to_string()
        ]
    );
    assert_eq!(first[1].kind, "dir");
    assert_eq!(first[1].sha256, None);
    assert_eq!(first[2].kind, "dir");
    assert_eq!(first[4].kind, "text");
    assert_eq!(first[4].size, 0);
    assert_eq!(
        first[4].sha256.as_deref(),
        Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
    );
    assert_eq!(first[0].kind, "blob");
}

/// `./linked/subdir` must be refused before any child is hashed, even
/// when the leaf directory itself is a real directory outside cwd.
#[test]
fn source_ancestor_symlink_is_refused_before_discovery() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir(outside.path().join("subdir")).unwrap();
    fs::write(outside.path().join("subdir/secret.txt"), b"outside-cwd").unwrap();
    std::os::unix::fs::symlink(outside.path(), root.path().join("linked")).unwrap();
    let linked = root.path().join("linked/subdir");

    let err = match walk_local(&linked, None) {
        Ok(_) => panic!("symlinked ancestor was walked"),
        Err(error) => error.to_string(),
    };
    assert!(!err.contains("outside-cwd"), "{err}");

    assert!(contained_source_meta(&linked).is_err());
    let secret = linked.join("secret.txt");
    let mut admitted = Vec::new();
    let err = push_file(&mut admitted, &secret, "secret.txt", true)
        .unwrap_err()
        .to_string();
    assert!(admitted.is_empty(), "{err}");
    assert!(!err.contains("outside-cwd"), "{err}");

    fs::create_dir(root.path().join("real")).unwrap();
    fs::create_dir(root.path().join("real/empty")).unwrap();
    fs::write(root.path().join("real/note.txt"), "café").unwrap();
    let walked = walk_local(&root.path().join("real"), None).unwrap();
    let rels: Vec<_> = walked.iter().map(|e| e.rel.as_str()).collect();
    assert_eq!(rels, vec!["empty", "note.txt"]);
    assert_eq!(walked[0].kind, "dir");
    assert_eq!(walked[1].kind, "text");
}

/// A destination created after preflight keeps its bytes unless `--update`.
#[test]
fn export_create_only_refuses_a_destination_created_during_download() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("page.txt");
    let raced = b"created-after-preflight";
    let entry = ExportEntry {
        path: "page.txt".to_string(),
        kind: "text".to_string(),
        size: 4,
        sha256: Some(
            "12a435ec8454c6d1c90a1d92812b09af11bee711fbe524d56a8f26ea7c5ccee8".to_string(),
        ),
        rev: "fnv1a:0123456789abcdef".to_string(),
    };
    let listed = [entry.clone(), empty_dir_entry()];
    // Preflight sees no destination. The channel plants one on the first read.
    check_export_dest(dir.path(), "global/docs", &listed, false).unwrap();
    assert!(!dest.exists());
    write_export_entry(
        &mut RaceChannel {
            dest: dest.clone(),
            raced: raced.to_vec(),
        },
        "global/docs",
        dir.path(),
        &listed[0],
        &listed,
        false,
    )
    .unwrap_err();
    assert_eq!(fs::read(&dest).unwrap(), raced);

    fs::remove_file(&dest).unwrap();
    write_export_entry(
        &mut RaceChannel {
            dest: dest.clone(),
            raced: raced.to_vec(),
        },
        "global/docs",
        dir.path(),
        &listed[0],
        &listed,
        true,
    )
    .unwrap();
    assert_eq!(fs::read(&dest).unwrap(), b"wiki");
    assert!(
        fs::read_dir(dir.path()).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".cadence-transfer-")),
        "failed create-only persist left its private stage"
    );
}

fn empty_dir_entry() -> ExportEntry {
    ExportEntry {
        path: "empty".to_string(),
        kind: "dir".to_string(),
        size: 0,
        sha256: None,
        rev: ABSENT.to_string(),
    }
}

struct RaceChannel {
    dest: PathBuf,
    raced: Vec<u8>,
}

impl Channel for RaceChannel {
    fn transfer(&mut self, _root: &str, _op: Value, _write: bool) -> Result<Value> {
        if !self.dest.exists() {
            fs::write(&self.dest, &self.raced).unwrap();
        }
        Ok(json!({
            "kind": "text",
            "rev": "fnv1a:0123456789abcdef",
            "size": 4,
            "sha256": "12a435ec8454c6d1c90a1d92812b09af11bee711fbe524d56a8f26ea7c5ccee8",
            "data_base64": base64::engine::general_purpose::STANDARD.encode(b"wiki"),
        }))
    }
    fn discover(&mut self, _path: &str) -> Result<()> {
        Ok(())
    }
    fn current_rev(&mut self, _path: &str) -> Result<String> {
        Ok(ABSENT.to_string())
    }
}

/// CAD-2261: the first cross-language vector. Every manifest the tenant
/// board admitted in the AOS-566 fixture (a byte-identical copy of
/// agenticos-v2 `apps/api/src/board/fixtures/wiki-transfer.contract.json`
/// at `67a3839ae1222b2e6a9be7904aca270f5a449aea`) must hash here to the
/// digest the board answered, or no hosted copy could ever begin.
#[test]
fn manifest_digest_matches_the_tenant_board_fixture() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/agenticos/wiki-transfer.contract.json"
    ))
    .unwrap();
    let mut vectors = 0;
    for step in fixture["steps"].as_array().unwrap() {
        let transfer = &step["arguments"]["transfer"];
        if transfer["op"] != "begin" || step["response"]["status"] != 200 {
            continue;
        }
        let manifest: Manifest = serde_json::from_value(transfer["manifest"].clone()).unwrap();
        check_manifest(&manifest).unwrap();
        assert_eq!(
            manifest_digest(&manifest).unwrap(),
            step["response"]["body"]["digest"].as_str().unwrap(),
            "{}",
            step["label"]
        );
        vectors += 1;
    }
    assert!(vectors > 0, "the fixture holds no admitted manifest");
}

fn exit(error: &Error) -> i32 {
    crate::error::exit_code_for_kind(error.kind())
}

/// CAD-2261: a board refusal wrapped as "wiki cp job J stopped on …"
/// keeps the board's code. CAD-2271: this client's own deadline stop
/// keeps `busy` and its code, so it exits 75 and `--resume` retries it.
#[test]
fn the_job_wrapper_keeps_the_board_code() {
    let refused = job_refused(
        "J",
        "wiki cp job J stopped on 'a.bin'",
        Error::invalid("stage_incomplete", "not all bytes yet (stage_incomplete)"),
    );
    assert_eq!(
        (refused.kind(), refused.code()),
        ("rejected", Some("stage_incomplete"))
    );
    assert_eq!(exit(&refused), 3);
    assert!(refused.to_string().starts_with("wiki cp job J stopped"));
    let late = job_refused(
        "J",
        "wiki cp job J finish stopped",
        Error::busy_coded("timeout", "deadline elapsed"),
    );
    assert_eq!((late.kind(), late.code()), ("busy", Some("timeout")));
    assert_eq!(exit(&late), 75);
}

/// CAD-2275: the board's record of an entry holding more bytes than its
/// pinned size cannot be fixed by resuming (a resume reads the same
/// record), so it says to copy again, before any chunk is sent.
#[test]
fn an_over_staged_entry_says_to_copy_again() {
    struct OverStaged {
        entry: String,
        job_id: Option<String>,
        operations: Vec<String>,
    }
    impl Channel for OverStaged {
        fn transfer(&mut self, root: &str, op: Value, _write: bool) -> Result<Value> {
            let name = op["op"].as_str().unwrap();
            self.operations.push(name.to_string());
            match name {
                "begin" => {
                    let job_id = op["job_id"].as_str().unwrap().to_string();
                    let manifest: Manifest =
                        serde_json::from_value(op["manifest"].clone()).unwrap();
                    let digest = manifest_digest(&manifest).unwrap();
                    self.job_id = Some(job_id.clone());
                    Ok(json!({"job_id": job_id, "digest": digest, "root": root}))
                }
                "status" => Ok(json!({
                    "job_id": self.job_id.as_deref().unwrap(), "root": root,
                    "entries": [{"entry_id": self.entry, "received": 10, "outcome": "pending"}],
                    "next_offset": null
                })),
                other => panic!("unexpected transfer operation: {other}"),
            }
        }
        fn discover(&mut self, _path: &str) -> Result<()> {
            Ok(())
        }
        fn current_rev(&mut self, _path: &str) -> Result<String> {
            panic!("create-only copy must not read a revision")
        }
    }
    let cwd = std::env::current_dir().unwrap();
    let source = tempfile::Builder::new()
        .prefix("cad2275-")
        .tempdir_in(cwd)
        .unwrap();
    fs::write(source.path().join("note.txt"), b"abc").unwrap();
    let request = CopyRequest {
        source: source.path().to_str().unwrap(),
        dest: "wiki:global/synthetic",
        recursive: true,
        update: false,
        resume: None,
        wait_index: false,
    };
    let mut channel = OverStaged {
        entry: entry_id("note.txt"),
        job_id: None,
        operations: Vec::new(),
    };
    let error = import_local(
        &request,
        "global/synthetic",
        &mut channel,
        Instant::now() + Duration::from_secs(5),
    )
    .unwrap_err();
    let text = error.to_string();
    assert_eq!(channel.operations, ["begin", "status"], "no chunk was sent");
    assert_eq!((error.kind(), exit(&error)), ("rejected", 3), "{text}");
    assert!(
        text.contains("holds 10 staged bytes for 'note.txt', more than its pinned size 3"),
        "{text}"
    );
    assert!(text.contains("copy again without `--resume`"), "{text}");
    assert!(text.contains("resuming this job cannot fix that"), "{text}");
    assert!(!text.contains("this run did not apply"), "{text}");
}

/// CAD-2275: a `waking` stop names one next step. The wake budget's own
/// text says "retry", and a plain rerun would start a new job, so this
/// client says what happened and to resume the same job.
#[test]
fn a_waking_stop_names_one_next_step() {
    let waking = job_refused(
        "J",
        "wiki cp job J apply 'a.md' stopped",
        Error::busy_coded(
            "waking",
            "org 'demo' is still waking after 120s — retry, or pass a larger --wake-timeout",
        ),
    );
    let text = waking.to_string();
    assert_eq!(
        (waking.kind(), waking.code(), exit(&waking)),
        ("busy", Some("waking"), 75),
        "{text}"
    );
    assert!(text.contains("the board did not run the request"), "{text}");
    assert!(text.contains("resume with `--resume J`"), "{text}");
    assert!(text.contains("a larger `--wake-timeout`"), "{text}");
    assert!(!text.contains("retry"), "{text}");
    assert!(!text.contains("still waking after"), "{text}");
}

/// CAD-2261: a mid-job stop tells the user one next step that works. A
/// job the board no longer has is copied again; an unchanged stop is
/// resumed; anything that may have reached the board or daemon (a lost
/// local reply is `internal`) is reconciled, never called refused.
/// CAD-2271: and its exit code says which: 3 refused, 75 stopped before
/// sending, 1 not confirmed.
#[test]
fn a_mid_job_stop_names_one_next_step_that_works() {
    let gone = apply_stopped(
        "J",
        "a.bin",
        Stop::Unchanged(Error::invalid(
            "not_found",
            "the board no longer has this copy job",
        )),
    );
    let text = gone.to_string();
    assert_eq!((gone.kind(), gone.code()), ("rejected", Some("not_found")));
    assert_eq!(exit(&gone), 3);
    assert!(text.contains("copy again without `--resume`"), "{text}");
    assert!(!text.contains("--resume J"), "{text}");

    let short = apply_stopped(
        "J",
        "a.bin",
        Stop::Unchanged(Error::invalid("stage_incomplete", "not all bytes yet")),
    );
    let text = short.to_string();
    assert_eq!(short.code(), Some("stage_incomplete"));
    assert!(
        text.starts_with("wiki cp job J apply 'a.bin' stopped: "),
        "{text}"
    );
    assert!(text.contains("resume with `--resume J`"), "{text}");

    let late = finish_stopped(
        "J",
        Stop::Unchanged(Error::busy_coded("timeout", "deadline elapsed")),
    );
    assert!(
        late.to_string().contains("resume with `--resume J`"),
        "{late}"
    );
    assert_eq!(
        (late.kind(), late.code(), exit(&late)),
        ("busy", Some("timeout"), 75)
    );

    // A lost reply may have committed: never "stopped" or "refused".
    for lost in [
        apply_stopped(
            "J",
            "a.bin",
            Stop::Unconfirmed(Error::internal("io: timed out")),
        ),
        finish_stopped("J", Stop::Unconfirmed(Error::internal("io: timed out"))),
        apply_stopped(
            "J",
            "a.bin",
            Stop::Unconfirmed(Error::unknown("reply lost")),
        ),
        finish_stopped("J", Stop::Unconfirmed(Error::unknown("reply lost"))),
    ] {
        let text = lost.to_string();
        assert!(text.contains("was not confirmed"), "{text}");
        assert!(text.contains("reconcile"), "{text}");
        assert!(
            !text.contains("stopped") && !text.contains("refused"),
            "{text}"
        );
        assert_eq!((lost.kind(), exit(&lost)), ("unknown", 1), "{text}");
    }
    // A native daemon can publish and then fail to record the outcome:
    // its `busy`, a code-less `rejected` or its own code is not proof of
    // no effect.
    for after_publish in [
        apply_stopped(
            "J",
            "a.md",
            Stop::Unconfirmed(Error::busy_coded("busy", "guarded core writer is busy")),
        ),
        finish_stopped(
            "J",
            Stop::Unconfirmed(Error::busy_coded("busy", "guarded core writer is busy")),
        ),
        apply_stopped(
            "J",
            "a.md",
            Stop::Unconfirmed(Error::rejected("the daemon's hosted lease is lost")),
        ),
        finish_stopped(
            "J",
            Stop::Unconfirmed(Error::invalid("storage_unavailable", "store unavailable")),
        ),
    ] {
        let text = after_publish.to_string();
        assert!(text.contains("was not confirmed"), "{text}");
        assert!(!text.contains("stopped"), "{text}");
        assert_eq!(exit(&after_publish), 1, "{text}");
    }
    let chunk = chunk_stopped(
        "J",
        "a.bin",
        Stop::Unconfirmed(Error::internal("io: reset")),
    );
    assert!(
        chunk
            .to_string()
            .contains("may or may not have been staged"),
        "{chunk}"
    );
    assert_eq!(exit(&chunk), 1);
    let chunk = chunk_stopped(
        "J",
        "a.bin",
        Stop::Unchanged(Error::invalid("chunk_conflict", "differ")),
    );
    assert_eq!(chunk.code(), Some("chunk_conflict"));
    assert_eq!(exit(&chunk), 3);
    assert!(
        chunk.to_string().contains("resume with `--resume J`"),
        "{chunk}"
    );
    // CAD-2275: a local source problem stopped before this run applied
    // the file. It is a refusal (exit 3) that speaks only for this run
    // and names one next step that always works: a new copy. It never
    // also says the chunk may or may not have been staged, so "nothing
    // was sent" from a refused path cannot contradict the wrapper.
    for source in [
        Error::rejected("source 'a.bin' changed after the manifest was pinned"),
        Error::rejected("source 'a.bin' shrank during copy"),
        refused_path(Path::new("notes/a.bin"), "a symlink"),
        Error::internal("io: read failed"),
    ] {
        let error = chunk_stopped("J", "a.bin", Stop::Client(source));
        let text = error.to_string();
        assert_eq!(
            (error.kind(), error.code(), exit(&error)),
            ("rejected", None, 3),
            "{text}"
        );
        assert!(
            text.contains("this run did not apply this file and did not finish the job"),
            "{text}"
        );
        assert!(!text.contains("may or may not have been staged"), "{text}");
        assert!(text.contains("copy again without `--resume`"), "{text}");
        assert!(!text.contains("--resume J"), "{text}");
    }
    // A chunk answer this client could not read may have staged it.
    let unread = chunk_stopped(
        "J",
        "a.bin",
        Stop::Client(Error::unknown(
            "chunk 'a.bin' did not confirm its received bytes",
        )),
    );
    let text = unread.to_string();
    assert_eq!(exit(&unread), 1);
    assert!(text.contains("may or may not have been staged"), "{text}");
}

/// CAD-2271: a stop at the command deadline is decided before anything is
/// sent, so it is unchanged on every channel and exits 75.
#[test]
fn a_deadline_stop_sends_nothing_and_exits_busy() {
    struct Counts(u32);
    impl Channel for Counts {
        fn transfer(&mut self, _root: &str, _op: Value, _write: bool) -> Result<Value> {
            self.0 += 1;
            Ok(json!({}))
        }
        fn discover(&mut self, _path: &str) -> Result<()> {
            Ok(())
        }
        fn current_rev(&mut self, _path: &str) -> Result<String> {
            Ok(ABSENT.to_string())
        }
    }
    let mut channel = Counts(0);
    let stop = send_step(
        &mut channel,
        "global/synthetic",
        json!({"op": "finish", "job_id": "J", "root": "global/synthetic"}),
        Instant::now(),
    )
    .unwrap_err();
    assert_eq!(channel.0, 0, "nothing was sent");
    let error = finish_stopped("J", stop);
    let text = error.to_string();
    assert_eq!(
        (error.kind(), error.code(), exit(&error)),
        ("busy", Some("timeout"), 75),
        "{text}"
    );
    assert!(text.contains("resume with `--resume J`"), "{text}");
}

/// CAD-2271: a local daemon's code crosses the socket unchanged and its
/// refusal can follow a publish, so no code it sends makes a stop
/// definite. Only the hosted channel trusts the board's refusal table.
#[test]
fn a_coded_refusal_from_the_local_daemon_is_never_definite() {
    let daemon = LocalChannel {
        state_dir: Path::new("/nonexistent-cad2271"),
        deadline: Instant::now(),
    };
    // The real hosted channel, never sent anything here.
    let target = crate::remote_cli::RemoteTarget {
        org: "synthetic".to_string(),
        endpoint: "https://synthetic.invalid".to_string(),
        org_id: "ws_synthetic".to_string(),
        identity: None,
    };
    let hosted = RemoteChannel {
        target: &target,
        wake_timeout: 0,
        deadline: Instant::now(),
    };
    let mut codes = 0;
    for code in crate::remote_cli::wiki_copy_refusal_codes() {
        let refusal = Error::invalid(code, "refused");
        assert!(!daemon.proves_unchanged(&refusal), "{code}");
        assert!(hosted.proves_unchanged(&refusal), "{code}");
        codes += 1;
    }
    assert!(codes > 0);
    for stop in [
        Error::busy_coded("timeout", "deadline elapsed"),
        Error::busy_coded("waking", "still waking"),
    ] {
        assert!(!daemon.proves_unchanged(&stop), "{stop}");
        assert!(hosted.proves_unchanged(&stop), "{stop}");
    }
    for other in [
        Error::rejected("no code"),
        Error::invalid("storage_unavailable", "store unavailable"),
        Error::busy_coded("busy", "writer is busy"),
        Error::internal("io: reset"),
        Error::unknown("reply lost"),
    ] {
        assert!(!hosted.proves_unchanged(&other), "{other}");
    }

    // Through a whole copy: the same refusal after `apply` is a stop on a
    // hosted channel and "not confirmed" on any other.
    struct RefusesApply {
        hosted: bool,
        refusal: Box<dyn Fn() -> Error>,
        entry: String,
        job_id: Option<String>,
        operations: Vec<String>,
    }
    impl Channel for RefusesApply {
        fn transfer(&mut self, root: &str, op: Value, _write: bool) -> Result<Value> {
            let name = op["op"].as_str().unwrap();
            self.operations.push(name.to_string());
            match name {
                "begin" => {
                    let job_id = op["job_id"].as_str().unwrap().to_string();
                    let manifest: Manifest =
                        serde_json::from_value(op["manifest"].clone()).unwrap();
                    let digest = manifest_digest(&manifest).unwrap();
                    self.job_id = Some(job_id.clone());
                    Ok(json!({"job_id": job_id, "digest": digest, "root": root}))
                }
                "status" => Ok(json!({
                    "job_id": self.job_id.as_deref().unwrap(), "root": root,
                    "entries": [{"entry_id": self.entry, "received": 0, "outcome": "pending"}],
                    "next_offset": null
                })),
                "chunk" => {
                    let sent = base64::engine::general_purpose::STANDARD
                        .decode(op["data_base64"].as_str().unwrap())
                        .unwrap()
                        .len() as u64;
                    Ok(json!({
                        "job_id": self.job_id.as_deref().unwrap(),
                        "entry_id": self.entry,
                        "received": op["offset"].as_u64().unwrap() + sent,
                    }))
                }
                "apply" => Err((self.refusal)()),
                other => panic!("unexpected transfer operation: {other}"),
            }
        }
        fn discover(&mut self, _path: &str) -> Result<()> {
            Ok(())
        }
        fn current_rev(&mut self, _path: &str) -> Result<String> {
            panic!("create-only copy must not read a revision")
        }
        fn proves_unchanged(&self, error: &Error) -> bool {
            self.hosted && hosted_stop_is_unchanged(error)
        }
    }

    let cwd = std::env::current_dir().unwrap();
    let source = tempfile::Builder::new()
        .prefix("cad2271-")
        .tempdir_in(cwd)
        .unwrap();
    fs::write(source.path().join("note.txt"), b"abc").unwrap();
    let request = CopyRequest {
        source: source.path().to_str().unwrap(),
        dest: "wiki:global/synthetic",
        recursive: true,
        update: false,
        resume: None,
        wait_index: false,
    };
    let run = |hosted: bool, code: &'static str| {
        let mut channel = RefusesApply {
            hosted,
            refusal: Box::new(move || Error::invalid(code, "refused after apply")),
            entry: entry_id("note.txt"),
            job_id: None,
            operations: Vec::new(),
        };
        let error = import_local(
            &request,
            "global/synthetic",
            &mut channel,
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap_err();
        assert_eq!(channel.operations, ["begin", "status", "chunk", "apply"]);
        error
    };
    for code in crate::remote_cli::wiki_copy_refusal_codes() {
        let error = run(false, code);
        let text = error.to_string();
        assert_eq!(
            (error.kind(), exit(&error)),
            ("unknown", 1),
            "{code}: {text}"
        );
        assert!(text.contains("was not confirmed"), "{code}: {text}");
        assert!(!text.contains("stopped"), "{code}: {text}");
    }
    let error = run(true, "not_found");
    let text = error.to_string();
    assert_eq!(
        (error.kind(), error.code(), exit(&error)),
        ("rejected", Some("not_found"), 3),
        "{text}"
    );
    assert!(text.contains("copy again without `--resume`"), "{text}");
}

/// CAD-2260: a hosted board names a missing path by code, with no
/// "not found" wording. Discovery must read that as a new import root, and
/// must not hide any other refusal.
#[test]
fn a_hosted_not_found_is_a_new_destination_for_discovery() {
    let missing = || Error::invalid("not_found", "no page at that path (HTTP 404)");
    assert!(is_absent(&missing()));
    discover_read_or_list(Err(missing()), || unreachable!("absent needs no listing")).unwrap();
    let denied = Error::invalid("forbidden", "not permitted (HTTP 403)");
    assert!(!is_absent(&denied));
    assert!(discover_read_or_list(Err(denied), || unreachable!()).is_err());
}

#[test]
fn unresolved_status_is_retryable_and_unknown_outcome_is_refused() {
    struct Page {
        outcome: &'static str,
    }
    impl Channel for Page {
        fn transfer(&mut self, root: &str, op: Value, _write: bool) -> Result<Value> {
            assert_eq!(op["op"], "status");
            Ok(json!({
                "root": root,
                "job_id": "job-unresolved",
                "entries": [{
                    "entry_id": "note",
                    "received": 5,
                    "outcome": self.outcome,
                }],
                "next_offset": null,
            }))
        }
        fn discover(&mut self, _path: &str) -> Result<()> {
            Ok(())
        }
        fn current_rev(&mut self, _path: &str) -> Result<String> {
            Err(Error::rejected(
                "current_rev recomputed an admitted revision",
            ))
        }
    }
    let mut unresolved = Page {
        outcome: "unresolved",
    };
    let progress = status_received(&mut unresolved, "global/notes", "job-unresolved").unwrap();
    assert!(!progress["note"].decided);
    let mut unknown = Page { outcome: "guessed" };
    assert!(status_received(&mut unknown, "global/notes", "job-unresolved").is_err());
}

fn wiki_slice() -> Value {
    json!({
        "kind": "text",
        "rev": "fnv1a:0123456789abcdef",
        "size": 4,
        "sha256": "12a435ec8454c6d1c90a1d92812b09af11bee711fbe524d56a8f26ea7c5ccee8",
        "data_base64": base64::engine::general_purpose::STANDARD.encode(b"wiki"),
    })
}

fn text_entry(path: &str) -> ExportEntry {
    ExportEntry {
        path: path.to_string(),
        kind: "text".to_string(),
        size: 4,
        sha256: Some(
            "12a435ec8454c6d1c90a1d92812b09af11bee711fbe524d56a8f26ea7c5ccee8".to_string(),
        ),
        rev: "fnv1a:0123456789abcdef".to_string(),
    }
}

fn stage_leftovers(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| {
            let name = entry.unwrap().file_name();
            let text = name.to_string_lossy().into_owned();
            text.starts_with(".cadence-transfer-").then_some(text)
        })
        .collect()
}

/// The admitted directory is renamed to a symlink during the download.
/// Publication stays on the original inode: create-only leaves raced
/// bytes, and `--update` replaces only those bytes.
#[test]
fn export_parent_symlink_swap_cannot_publish_outside() {
    struct Swap {
        dest: PathBuf,
        outside: PathBuf,
        real: PathBuf,
        plant: Option<Vec<u8>>,
        swapped: bool,
    }
    impl Channel for Swap {
        fn transfer(&mut self, _root: &str, _op: Value, _write: bool) -> Result<Value> {
            if !self.swapped {
                fs::rename(&self.dest, &self.real).unwrap();
                std::os::unix::fs::symlink(&self.outside, &self.dest).unwrap();
                if let Some(bytes) = &self.plant {
                    fs::write(self.real.join("page.txt"), bytes).unwrap();
                }
                self.swapped = true;
            }
            Ok(wiki_slice())
        }
        fn discover(&mut self, _path: &str) -> Result<()> {
            Ok(())
        }
        fn current_rev(&mut self, _path: &str) -> Result<String> {
            Ok(ABSENT.to_string())
        }
    }

    let root = tempfile::tempdir().unwrap();
    let dest = root.path().join("dest");
    let outside = root.path().join("outside");
    let real = root.path().join("real");
    fs::create_dir(&dest).unwrap();
    fs::create_dir(&outside).unwrap();
    let entry = text_entry("page.txt");
    let listed = [entry.clone()];
    check_export_dest(&dest, "global/docs", &listed, false).unwrap();
    let raced = b"created-after-preflight";
    write_export_entry(
        &mut Swap {
            dest: dest.clone(),
            outside: outside.clone(),
            real: real.clone(),
            plant: Some(raced.to_vec()),
            swapped: false,
        },
        "global/docs",
        &dest,
        &entry,
        &listed,
        false,
    )
    .unwrap_err();
    assert!(dest.symlink_metadata().unwrap().file_type().is_symlink());
    assert_eq!(fs::read(real.join("page.txt")).unwrap(), raced);
    assert!(!outside.join("page.txt").exists());
    assert!(stage_leftovers(&real).is_empty());
    assert!(stage_leftovers(&outside).is_empty());

    let root = tempfile::tempdir().unwrap();
    let dest = root.path().join("dest");
    let outside = root.path().join("outside");
    let real = root.path().join("real");
    fs::create_dir(&dest).unwrap();
    fs::create_dir(&outside).unwrap();
    write_export_entry(
        &mut Swap {
            dest: dest.clone(),
            outside: outside.clone(),
            real: real.clone(),
            plant: None,
            swapped: false,
        },
        "global/docs",
        &dest,
        &entry,
        &listed,
        true,
    )
    .unwrap();
    assert!(dest.symlink_metadata().unwrap().file_type().is_symlink());
    assert_eq!(fs::read(real.join("page.txt")).unwrap(), b"wiki");
    assert!(!outside.join("page.txt").exists());
    assert!(stage_leftovers(&real).is_empty());
    assert!(stage_leftovers(&outside).is_empty());
}

/// A child directory is created on the held parent, then its path is
/// replaced with a symlink before publication. A destination that is
/// already a symlink is not a place to create directories.
#[test]
fn export_created_directory_does_not_follow_replaced_parent() {
    struct SwapChild {
        dest: PathBuf,
        outside: PathBuf,
        swapped: bool,
    }
    impl Channel for SwapChild {
        fn transfer(&mut self, _root: &str, _op: Value, _write: bool) -> Result<Value> {
            if !self.swapped {
                let nested = self.dest.join("nested");
                let saved = self.dest.join("nested-real");
                fs::rename(&nested, &saved).unwrap();
                std::os::unix::fs::symlink(&self.outside, &nested).unwrap();
                self.swapped = true;
            }
            Ok(wiki_slice())
        }
        fn discover(&mut self, _path: &str) -> Result<()> {
            Ok(())
        }
        fn current_rev(&mut self, _path: &str) -> Result<String> {
            Ok(ABSENT.to_string())
        }
    }

    let root = tempfile::tempdir().unwrap();
    let dest = root.path().join("dest");
    let outside = root.path().join("outside");
    fs::create_dir(&dest).unwrap();
    fs::create_dir(&outside).unwrap();
    let entry = text_entry("nested/page.txt");
    let listed = [entry.clone()];
    check_export_dest(&dest, "global/docs", &listed, true).unwrap();
    write_export_entry(
        &mut SwapChild {
            dest: dest.clone(),
            outside: outside.clone(),
            swapped: false,
        },
        "global/docs",
        &dest,
        &entry,
        &listed,
        true,
    )
    .unwrap();
    assert!(dest
        .join("nested")
        .symlink_metadata()
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(
        fs::read(dest.join("nested-real/page.txt")).unwrap(),
        b"wiki"
    );
    assert!(fs::read_dir(&outside).unwrap().next().is_none());
    assert!(stage_leftovers(&dest.join("nested-real")).is_empty());

    let root = tempfile::tempdir().unwrap();
    let dest = root.path().join("dest");
    let outside = root.path().join("outside");
    let real = root.path().join("real");
    fs::create_dir(&dest).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::rename(&dest, &real).unwrap();
    std::os::unix::fs::symlink(&outside, &dest).unwrap();
    struct Idle(u32);
    impl Channel for Idle {
        fn transfer(&mut self, _root: &str, _op: Value, _write: bool) -> Result<Value> {
            self.0 += 1;
            Err(Error::rejected(
                "transfer ran after a symlinked destination",
            ))
        }
        fn discover(&mut self, _path: &str) -> Result<()> {
            Ok(())
        }
        fn current_rev(&mut self, _path: &str) -> Result<String> {
            Ok(ABSENT.to_string())
        }
    }
    let dir_entry = ExportEntry {
        path: "nested".to_string(),
        kind: "dir".to_string(),
        size: 0,
        sha256: None,
        rev: ABSENT.to_string(),
    };
    let listed = [dir_entry];
    let mut idle = Idle(0);
    write_export_entry(&mut idle, "global/docs", &dest, &listed[0], &listed, false).unwrap_err();
    assert_eq!(idle.0, 0);
    assert!(!outside.join("nested").exists());
    assert!(!real.join("nested").exists());
    assert!(fs::read_dir(&outside).unwrap().next().is_none());
}

// CAD-2009: independently authored by the ticket author.
#[test]
fn cad2009_unproved_copy_receipts_remain_unknown_without_replay() {
    struct Uncertain {
        scenario: u8,
        entry: String,
        job_id: Option<String>,
        operations: Vec<String>,
    }
    impl Channel for Uncertain {
        fn transfer(&mut self, root: &str, op: Value, _write: bool) -> Result<Value> {
            let name = op["op"].as_str().unwrap();
            self.operations.push(name.to_string());
            Ok(match name {
                "begin" => {
                    let job_id = op["job_id"].as_str().unwrap();
                    uuid::Uuid::parse_str(job_id).unwrap();
                    self.job_id = Some(job_id.to_string());
                    if self.scenario == 5 {
                        return Err(Error::unknown("synthetic lost begin reply"));
                    }
                    let manifest: Manifest =
                        serde_json::from_value(op["manifest"].clone()).unwrap();
                    let digest = if self.scenario == 3 {
                        "0".repeat(64)
                    } else {
                        manifest_digest(&manifest).unwrap()
                    };
                    json!({"job_id": job_id, "digest": digest, "root": root})
                }
                "status" => json!({
                    "job_id": self.job_id.as_deref().unwrap(), "root": root,
                    "entries": [{"entry_id": self.entry, "received": if self.scenario == 0 { 0 } else { 3 }, "outcome": "pending"}],
                    "next_offset": null
                }),
                "chunk" => {
                    json!({"job_id": self.job_id.as_deref().unwrap(), "entry_id": self.entry})
                }
                "apply" if self.scenario == 1 => {
                    json!({"entry_id": self.entry, "outcome": "unresolved"})
                }
                "apply" if self.scenario == 4 => {
                    json!({"entry_id": self.entry, "job_id": null, "outcome": "applied"})
                }
                "apply" => json!({"entry_id": self.entry}),
                _ => panic!("unexpected transfer operation: {name}"),
            })
        }
        fn discover(&mut self, _path: &str) -> Result<()> {
            Ok(())
        }
        fn current_rev(&mut self, _path: &str) -> Result<String> {
            panic!("create-only copy must not read a revision")
        }
    }

    let cwd = std::env::current_dir().unwrap();
    let source = tempfile::Builder::new()
        .prefix("cad2009-")
        .tempdir_in(cwd)
        .unwrap();
    fs::write(source.path().join("note.txt"), b"abc").unwrap();
    let request = CopyRequest {
        source: source.path().to_str().unwrap(),
        dest: "wiki:global/synthetic",
        recursive: true,
        update: false,
        resume: None,
        wait_index: false,
    };
    for scenario in 0..6 {
        let mut channel = Uncertain {
            scenario,
            entry: entry_id("note.txt"),
            job_id: None,
            operations: Vec::new(),
        };
        let error = import_local(
            &request,
            "global/synthetic",
            &mut channel,
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap_err();
        assert_eq!(error.kind(), "unknown", "scenario {scenario}: {error}");
        let job_id = channel.job_id.as_deref().unwrap();
        assert!(error.to_string().contains(&format!("--resume {job_id}")));
        if scenario == 3 || scenario == 5 {
            assert_eq!(channel.operations, ["begin"]);
        } else {
            let last = if scenario == 0 { "chunk" } else { "apply" };
            assert_eq!(channel.operations, ["begin", "status", last]);
        }
    }
}
