use super::*;
use crate::issue::Pm;
use serde_json::json;

/// CAD-2187, the acceptance check: a page under a project answers only to
/// a caller that project's policy admits, and says the same thing to
/// everyone else that it says about a page that does not exist.
#[test]
fn a_project_page_is_refused_unless_its_policy_admits_the_caller() {
    let dir = tempfile::TempDir::new().unwrap();
    let pm_dir = dir.path().join("pm");
    std::fs::create_dir_all(&pm_dir).unwrap();
    std::fs::write(
        pm_dir.join("pm.yaml"),
        "schema: 1\nnotes_dir: /var/www/agent-notes\n",
    )
    .unwrap();
    let project = pm_dir.join("secret");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("project.yaml"),
        "key: secret\nprefix: SEC\npolicy:\n  version: 3\n  visibility: private\n  members:\n  - users/mia\n",
    )
    .unwrap();
    let pm = Pm::at(&pm_dir).unwrap();

    let page = "projects/secret/notes.md";
    // The grant and the owner read it.
    assert!(admitted(&pm, &Caller::Operator, page));
    assert!(admitted(&pm, &Caller::User("mia".to_string()), page));
    // Everyone else is refused, in the words of a missing page — so the
    // refusal cannot be read as "this project exists".
    assert!(!admitted(&pm, &Caller::User("rob".to_string()), page));
    assert!(no_such_page(page).to_string().contains("no such file"));
    assert!(no_such_directory("projects/secret")
        .to_string()
        .contains("no such directory"));
    // The shallowest spelling of the project is gated too — it is a page.
    assert!(!admitted(
        &pm,
        &Caller::User("rob".to_string()),
        "projects/secret"
    ));
    // `global` names no project, so no policy can empty it.
    assert!(admitted(
        &pm,
        &Caller::User("rob".to_string()),
        "global/x/y.md"
    ));

    // An empty tracker admits no project page, which is the fail-closed
    // direction; `global` is still served.
    let empty_dir = dir.path().join("empty");
    std::fs::create_dir_all(&empty_dir).unwrap();
    std::fs::write(
        empty_dir.join("pm.yaml"),
        "schema: 1\nnotes_dir: /var/www/agent-notes\n",
    )
    .unwrap();
    let empty = Pm::at(&empty_dir).unwrap();
    assert!(!admitted(&empty, &Caller::Operator, page));
    assert!(admitted(&empty, &Caller::Operator, "global/x.md"));
}

#[test]
fn evidence_distinguishes_an_unreadable_project_from_a_proven_missing_page() {
    let root = tempfile::tempdir().unwrap();
    let pm = Pm::init(&root.path().join("private")).unwrap();
    let project = pm.dir.join("secret");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("project.yaml"),
        "key: secret\nprefix: SEC\npolicy:\n  version: 3\n  visibility: private\n  members:\n  - users/mia\n",
    )
    .unwrap();

    let page = "projects/secret/notes.md";
    write(&pm, &Caller::Operator, page, "private original", None).unwrap();
    let revision = crate::issue::git(&pm.dir, &["rev-parse", "HEAD"])
        .unwrap()
        .trim()
        .to_string();
    let member = Caller::User("mia".into());
    let outsider = Caller::User("rob".into());

    let original = read_revision_for_evidence(&pm, &member, page, &revision, 1024)
        .unwrap()
        .unwrap();
    assert_eq!(original["text"], "private original");
    assert!(read_revision_for_evidence(
        &pm,
        &member,
        "projects/secret/missing.md",
        &revision,
        1024,
    )
    .unwrap()
    .is_none());
    assert!(read_revision_for_evidence(&pm, &member, page, &"0".repeat(40), 1024).is_err());

    let denied = read_revision_for_evidence(&pm, &outsider, page, &revision, 1024)
        .unwrap_err()
        .to_string();
    let empty = Pm::init(&root.path().join("empty")).unwrap();
    let unknown = read_revision_for_evidence(&empty, &outsider, page, &revision, 1024)
        .unwrap_err()
        .to_string();
    assert_eq!(denied, unknown, "refusal must not reveal project existence");
    assert!(!denied.contains("private original"));
}

fn segs(path: &str) -> Vec<&str> {
    if path.is_empty() {
        Vec::new()
    } else {
        path.split('/').collect()
    }
}

fn agent() -> Caller {
    Caller::Agent {
        alias: "swe-1".to_string(),
        project: Some("cadence".to_string()),
    }
}

fn agentless() -> Caller {
    Caller::Agent {
        alias: "swe-1".to_string(),
        project: None,
    }
}

/// The allowlist, row by row: every (caller, op, path) the policy
/// names. Each row pins a decision — a policy change edits THIS
/// table, and a missing row is a gap the test catches.
#[test]
fn allowlist_table() {
    let op = Caller::Operator;
    let public = Caller::Public;
    let user = Caller::User("fable".to_string());
    let user2 = Caller::User("other".to_string());
    let master = Caller::Agent {
        alias: "master".to_string(),
        project: None,
    };
    // (caller, op, path, allow?)
    let table: &[(&Caller, Op, &str, bool)] = &[
        // The root: listable, never writable.
        (&op, Op::Read, "", true),
        (&public, Op::Read, "", true),
        (&op, Op::Write, "", false),
        // global/: read by all; members may mutate pages, not the namespace root.
        (&op, Op::Read, "global/notes.md", true),
        (&agent(), Op::Read, "global/notes.md", true),
        (&public, Op::Read, "global/notes.md", true),
        (&user, Op::Read, "global/notes.md", true),
        (&op, Op::Write, "global/notes.md", true),
        (&op, Op::Remove, "global/notes.md", true),
        (&agent(), Op::Write, "global/notes.md", false),
        (&agent(), Op::Remove, "global/notes.md", false),
        (&user, Op::Write, "global/notes.md", true),
        (&user, Op::Remove, "global/notes.md", true),
        (&user, Op::Write, "global", false),
        (&user, Op::Remove, "global", false),
        (&public, Op::Write, "global/notes.md", false),
        (&public, Op::Remove, "global/notes.md", false),
        // global/COMPANY.md and global/SOUL.md: read by all; written/removed ONLY by operator.
        (&op, Op::Read, "global/COMPANY.md", true),
        (&agent(), Op::Read, "global/COMPANY.md", true),
        (&public, Op::Read, "global/COMPANY.md", true),
        (&user, Op::Read, "global/COMPANY.md", true),
        (&op, Op::Write, "global/COMPANY.md", true),
        (&op, Op::Remove, "global/COMPANY.md", true),
        (&user, Op::Write, "global/COMPANY.md", false),
        (&user, Op::Remove, "global/COMPANY.md", false),
        (&agent(), Op::Write, "global/COMPANY.md", false),
        (&agent(), Op::Remove, "global/COMPANY.md", false),
        (&public, Op::Write, "global/COMPANY.md", false),
        (&public, Op::Remove, "global/COMPANY.md", false),
        (&op, Op::Write, "global/SOUL.md", true),
        (&op, Op::Remove, "global/SOUL.md", true),
        (&user, Op::Write, "global/SOUL.md", false),
        (&user, Op::Remove, "global/SOUL.md", false),
        (&agent(), Op::Write, "global/SOUL.md", false),
        (&agent(), Op::Remove, "global/SOUL.md", false),
        (&public, Op::Write, "global/SOUL.md", false),
        (&public, Op::Remove, "global/SOUL.md", false),
        (&op, Op::Write, "global/company.md", true),
        (&user, Op::Write, "global/company.md", false),
        (&user, Op::Remove, "global/company.md", false),
        (&user, Op::Write, "global/soul.md", false),
        (&user, Op::Remove, "global/soul.md", false),
        // projects/<key>/: all read; write = operator, owning agent, or a board member.
        (&op, Op::Read, "projects/cadence/a.md", true),
        (&public, Op::Read, "projects/cadence/a.md", true),
        (&agent(), Op::Write, "projects/cadence/a.md", true),
        (&agent(), Op::Remove, "projects/cadence/a.md", true),
        (&agent(), Op::Write, "projects/other/a.md", false),
        (&agentless(), Op::Write, "projects/cadence/a.md", false),
        (&user, Op::Write, "projects/cadence/a.md", true),
        (&user, Op::Remove, "projects/cadence/a.md", true),
        (&public, Op::Write, "projects/cadence/a.md", false),
        (&op, Op::Write, "projects", false),
        (&agent(), Op::Read, "projects", true),
        // agents/<a>/profile/: read by all; written by NOBODY via
        // the wiki — profile writes go through agent_file_write.
        (&public, Op::Read, "agents/swe-1/profile/SOUL.md", true),
        (&agent(), Op::Read, "agents/other/profile/AGENT.md", true),
        (
            &public,
            Op::Read,
            "agents/master/profile/permissions.yaml",
            true,
        ),
        (&op, Op::Write, "agents/swe-1/profile/SOUL.md", false),
        (&agent(), Op::Write, "agents/swe-1/profile/SOUL.md", false),
        (
            &op,
            Op::Write,
            "agents/master/profile/permissions.yaml",
            false,
        ),
        (&op, Op::Write, "agents/master/permissions.yaml", false),
        (&agent(), Op::Write, "agents/master/permissions.yaml", false),
        // agents/<a>/memory/: read-only view for everyone.
        (&public, Op::Read, "agents/swe-1/memory/cadence/x.md", true),
        (&op, Op::Write, "agents/swe-1/memory/cadence/x.md", false),
        (
            &agent(),
            Op::Write,
            "agents/swe-1/memory/cadence/x.md",
            false,
        ),
        // agents/<a>/knowledge/: all read; self + operator write.
        (&public, Op::Read, "agents/swe-1/knowledge/n.md", true),
        (&agent(), Op::Read, "agents/other/knowledge/n.md", true),
        (&agent(), Op::Write, "agents/swe-1/knowledge/n.md", true),
        (&agent(), Op::Write, "agents/swe-2/knowledge/n.md", false),
        // CAD-614: the master is an agent whose alias is `master`.
        // It reads global/ and writes only agents/master/knowledge/.
        (&master, Op::Read, "global/x.md", true),
        (&master, Op::Write, "global/x.md", false),
        (&master, Op::Write, "agents/master/knowledge/n.md", true),
        (&master, Op::Write, "agents/swe-1/knowledge/n.md", false),
        (&master, Op::Read, "agents/swe-1/knowledge/n.md", true),
        (&user, Op::Write, "agents/swe-1/knowledge/n.md", false),
        (&op, Op::Write, "agents/swe-1/knowledge/n.md", true),
        // unknown agents/<a>/ subdirs refuse outright.
        (&agent(), Op::Read, "agents/swe-1/secrets/x", false),
        (&op, Op::Write, "agents/swe-1/secrets/x", false),
        // users/<u>/: private — the member and the operator only.
        (&op, Op::Read, "users", true),
        (&user, Op::Read, "users", true),
        (&agent(), Op::Read, "users", false),
        (&public, Op::Read, "users", false),
        (&op, Op::Read, "users/fable/diary.md", true),
        (&user, Op::Read, "users/fable/diary.md", true),
        (&user, Op::Write, "users/fable/diary.md", true),
        (&user, Op::Remove, "users/fable/diary.md", true),
        (&user2, Op::Read, "users/fable/diary.md", false),
        (&user2, Op::Write, "users/fable/diary.md", false),
        (&user2, Op::Remove, "users/fable/diary.md", false),
        (&agent(), Op::Read, "users/fable/diary.md", false),
        (&agent(), Op::Write, "users/fable/diary.md", false),
        (&public, Op::Read, "users/fable/diary.md", false),
        // Unknown roots refuse — for every caller, both ops.
        (&op, Op::Read, "etc/passwd", false),
        (&op, Op::Write, "etc/passwd", false),
        (&agent(), Op::Read, "random/x", false),
        (&public, Op::Read, "wiki/x", false),
    ];
    for (caller, op, path, want) in table {
        let got = allowed_by_table(caller, *op, &segs(path));
        assert_eq!(
            got.is_ok(),
            *want,
            "{caller:?} {op:?} '{path}' → {got:?}, want {want}"
        );
    }
}

#[test]
fn normalize_refuses_traversal() {
    // Every refused shape, each naming its guard.
    for bad in [
        "..",
        "../x",
        "a/../b",
        "a/./b",
        "agents/w1/knowledge/../../projects/other/x",
        "agents/w1/knowledge/../../global/x",
        "global/../users/fable/x",
        "global/../../x",
        "/abs",
        "/a/b",
        "a//b",
        "a/b/",
        "a/b//",
        "global//",
        "a\\b",
        "a\0b",
        "a%2Fb",
        "a%2fb",
        "100%legit",
        ".hidden",
        ".trash/x",
        ".blobs/deadbeef",
        ".git/config",
        "a/.x",
        "x.blob",
        "a/x.blob",
        "a\u{202e}b",
        "a\tb",
        "a\nb",
    ] {
        assert!(normalize(bad).is_err(), "'{bad}' must refuse");
    }
}

#[test]
fn normalize_accepts_good_names() {
    for (raw, want) in [
        ("", ""),
        ("global/notes.md", "global/notes.md"),
        ("projects/cadence/spec v2.md", "projects/cadence/spec v2.md"),
        (
            "agents/swe-1/knowledge/日本語.md",
            "agents/swe-1/knowledge/日本語.md",
        ),
    ] {
        assert_eq!(normalize(raw).unwrap(), want, "'{raw}'");
    }
    // NFC: the NFD form of é normalizes to the NFC byte string.
    let nfd = "projects/p/cafe\u{301}.md";
    assert_eq!(normalize(nfd).unwrap(), "projects/p/caf\u{e9}.md");
}

/// The root listing promises `global` and `projects` even before
/// anyone has created them, and the board prints those folders with
/// a trailing slash. Listing either form is an empty directory.
/// A path under a missing folder is still missing.
#[test]
fn advertised_roots_list_empty_with_or_without_a_trailing_slash() {
    assert!(
        normalize("global/").is_err(),
        "a file path keeps the trailing-slash refusal"
    );
    assert_eq!(normalize_dir("global/").unwrap(), "global");
    assert_eq!(
        normalize_dir("projects/cadence/").unwrap(),
        "projects/cadence"
    );
    assert!(normalize_dir("a//b").is_err());
    assert!(normalize_dir("a/b//").is_err());

    let root = tempfile::TempDir::new().unwrap();
    let pm = cad911_pm(root.path());
    let vault = vault_dir(&pm).unwrap();
    let _ = std::fs::remove_dir_all(vault.join("global"));
    let _ = std::fs::remove_dir_all(vault.join("projects"));

    let root_names: Vec<_> = ls(&pm, &Caller::Operator, "").unwrap()["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap().to_string())
        .collect();
    assert!(root_names.iter().any(|n| n == "global"), "{root_names:?}");
    assert!(root_names.iter().any(|n| n == "projects"), "{root_names:?}");

    for path in ["global", "global/", "projects", "projects/"] {
        let got = ls(&pm, &Caller::Operator, path).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert_eq!(got["path"], path.trim_end_matches('/'), "{path}: {got}");
        assert!(
            got["entries"].as_array().unwrap().is_empty(),
            "{path}: {got}"
        );
    }
    let missing = ls(&pm, &Caller::Operator, "global/missing").unwrap_err();
    assert!(
        missing.to_string().contains("no such directory"),
        "{missing}"
    );

    std::fs::create_dir_all(pm.dir.join("agents/master")).unwrap();
    let layout: Vec<_> = ls(&pm, &Caller::Operator, "agents/master").unwrap()["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap().to_string())
        .collect();
    assert!(layout.iter().any(|n| n == "knowledge"), "{layout:?}");
    for path in ["agents/master/knowledge", "agents/master/knowledge/"] {
        let got = ls(&pm, &Caller::Operator, path).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert_eq!(got["path"], "agents/master/knowledge", "{path}: {got}");
        assert!(
            got["entries"].as_array().unwrap().is_empty(),
            "{path}: {got}"
        );
    }
    let missing_knowledge =
        ls(&pm, &Caller::Operator, "agents/master/knowledge/missing").unwrap_err();
    assert!(
        missing_knowledge.to_string().contains("no such directory"),
        "{missing_knowledge}"
    );
    std::fs::create_dir_all(vault.join("agents/master/knowledge")).unwrap();
    std::fs::write(vault.join("agents/master/knowledge/notes.md"), b"hello\n").unwrap();
    let filed = ls(&pm, &Caller::Operator, "agents/master/knowledge/").unwrap();
    let filed_names: Vec<_> = filed["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap().to_string())
        .collect();
    assert!(
        filed_names.iter().any(|n| n == "notes.md"),
        "{filed_names:?}"
    );

    std::fs::create_dir_all(vault.join("global")).unwrap();
    std::fs::write(vault.join("global/notes.md"), b"hello\n").unwrap();
    for path in ["global", "global/"] {
        let got = ls(&pm, &Caller::Operator, path).unwrap();
        assert_eq!(got["path"], "global");
        let names: Vec<_> = got["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap().to_string())
            .collect();
        assert!(names.iter().any(|n| n == "notes.md"), "{path}: {names:?}");
    }
}

#[test]
fn actor_names() {
    assert_eq!(Caller::Operator.actor(), "operator");
    assert_eq!(agent().actor(), "swe-1");
    assert_eq!(Caller::User("f".into()).actor(), "f (ui)");
    assert_eq!(Caller::Public.actor(), "anonymous (ui)");
}

fn body_range<'a>(offset: u64, bytes: Option<u64>, rev: Option<&'a str>) -> BodyRange<'a> {
    BodyRange { offset, bytes, rev }
}

fn range_pm() -> (tempfile::TempDir, Pm) {
    let root = tempfile::TempDir::new().unwrap();
    let pm = Pm::init(&root.path().join("pm")).unwrap();
    (root, pm)
}

/// CAD-1456: a large original is readable in revision-pinned ranges.
/// The compact line stays under the native tool bound, slices
/// concatenate to the original, and a later revision is not mixed in.
#[test]
fn bounded_ranges_pin_one_revision_and_cover_a_large_original() {
    let (_root, pm) = range_pm();
    let path = "global/large.md";
    let original = format!("BODYSTART{}", "a".repeat(60_000));
    write(&pm, &Caller::Operator, path, &original, None).unwrap();
    let before = std::fs::read(vault_dir(&pm).unwrap().join(path)).unwrap();

    let full = read(&pm, &Caller::Operator, path).unwrap();
    assert!(
        full.get("range").is_none(),
        "an unbounded read stays unbounded"
    );
    assert_eq!(full["text"].as_str().unwrap(), original);
    let rev = full["rev"].as_str().unwrap().to_string();

    let mut got = String::new();
    let mut offset = 0u64;
    for _ in 0..8 {
        let page = read_range(
            &pm,
            &Caller::Operator,
            path,
            body_range(offset, None, Some(&rev)),
        )
        .unwrap();
        let line = serde_json::to_string(&page).unwrap();
        assert!(
            line.len() + 1 < NATIVE_TOOL_LINE_BOUND,
            "range line is {} bytes",
            line.len() + 1
        );
        assert_eq!(page["path"].as_str(), Some(path));
        assert_eq!(page["rev"].as_str(), Some(rev.as_str()));
        assert_eq!(page["range"]["start"].as_u64().unwrap(), offset);
        let end = page["range"]["end"].as_u64().unwrap();
        let total = page["range"]["total"].as_u64().unwrap();
        assert_eq!(total, original.len() as u64);
        assert!(end > offset && end <= total);
        let text = page["text"].as_str().unwrap();
        assert_eq!(
            text.as_bytes(),
            &original.as_bytes()[offset as usize..end as usize]
        );
        got.push_str(text);
        offset = end;
        if offset == total {
            break;
        }
    }
    assert_eq!(got, original);
    assert_eq!(
        std::fs::read(vault_dir(&pm).unwrap().join(path)).unwrap(),
        before
    );

    let err = read_range(
        &pm,
        &Caller::Operator,
        path,
        body_range(0, Some(original.len() as u64), None),
    )
    .unwrap_err();
    let err = err.to_string();
    assert!(err.contains("50000"), "{err}");
    assert!(!err.contains("BODYSTART"), "{err}");

    write(&pm, &Caller::Operator, path, "NEXTVERSION-SENTINEL", None).unwrap();
    let mismatch = read_range(
        &pm,
        &Caller::Operator,
        path,
        body_range(0, Some(4), Some(&rev)),
    )
    .unwrap_err()
    .to_string();
    assert!(mismatch.contains(&rev), "{mismatch}");
    assert!(!mismatch.contains("NEXTVERSION-SENTINEL"), "{mismatch}");
    assert!(!mismatch.contains("BODYSTART"), "{mismatch}");
}

#[test]
fn range_edges_are_exact_utf8_boundaries() {
    let (_root, pm) = range_pm();
    let path = "global/chars.md";
    let text = "a\u{00e9}b";
    assert_eq!(text.len(), 4);
    write(&pm, &Caller::Operator, path, text, None).unwrap();

    let mid = read_range(&pm, &Caller::Operator, path, body_range(1, Some(2), None)).unwrap();
    assert_eq!(mid["text"], "\u{00e9}");
    assert_eq!(mid["range"]["start"].as_u64(), Some(1));
    assert_eq!(mid["range"]["end"].as_u64(), Some(3));
    assert_eq!(mid["range"]["total"].as_u64(), Some(4));

    let split = read_range(&pm, &Caller::Operator, path, body_range(0, Some(2), None))
        .unwrap_err()
        .to_string();
    assert!(split.contains("UTF-8"), "{split}");
    let inside = read_range(&pm, &Caller::Operator, path, body_range(2, Some(1), None))
        .unwrap_err()
        .to_string();
    assert!(inside.contains("UTF-8"), "{inside}");

    let eof = read_range(&pm, &Caller::Operator, path, body_range(4, Some(10), None)).unwrap();
    assert_eq!(eof["text"], "");
    assert_eq!(eof["range"]["start"].as_u64(), Some(4));
    assert_eq!(eof["range"]["end"].as_u64(), Some(4));
    let empty = read_range(&pm, &Caller::Operator, path, body_range(0, Some(0), None)).unwrap();
    assert_eq!(empty["text"], "");
    assert_eq!(empty["range"]["end"].as_u64(), Some(0));

    let past = read_range(&pm, &Caller::Operator, path, body_range(5, None, None))
        .unwrap_err()
        .to_string();
    assert!(past.contains("past"), "{past}");
    assert!(!past.contains('\u{00e9}'));
}

#[test]
fn range_read_denies_the_same_callers_and_leaves_bytes_in_place() {
    let (root, pm) = range_pm();
    let secret = "DENY-SENTINEL-private";
    write(
        &pm,
        &Caller::Operator,
        "users/fable/secret.md",
        secret,
        None,
    )
    .unwrap();
    let denied = read_range(
        &pm,
        &agent(),
        "users/fable/secret.md",
        body_range(0, Some(1), None),
    )
    .unwrap_err()
    .to_string();
    let full = read(&pm, &agent(), "users/fable/secret.md")
        .unwrap_err()
        .to_string();
    assert_eq!(denied, full);
    assert!(!denied.contains("DENY-SENTINEL"), "{denied}");
    assert_eq!(
        std::fs::read(vault_dir(&pm).unwrap().join("users/fable/secret.md")).unwrap(),
        secret.as_bytes()
    );

    mkdir(&pm, &Caller::Operator, "global/folder").unwrap();
    let dir = read_range(
        &pm,
        &Caller::Operator,
        "global/folder",
        body_range(0, None, None),
    )
    .unwrap_err()
    .to_string();
    assert!(dir.contains("text page"), "{dir}");

    let bad = vault_dir(&pm).unwrap().join("global/bad.md");
    let raw = [0xff, 0xfe, b'x'];
    std::fs::write(&bad, raw).unwrap();
    let utf8 = read_range(
        &pm,
        &Caller::Operator,
        "global/bad.md",
        body_range(0, Some(1), None),
    )
    .unwrap_err()
    .to_string();
    assert!(utf8.contains("UTF-8"), "{utf8}");
    assert_eq!(std::fs::read(&bad).unwrap(), raw);

    let state = root.path().join("state");
    let uploads = state.join(UPLOAD_DIR);
    std::fs::create_dir_all(&uploads).unwrap();
    let tmp = uploads.join("a.bin");
    std::fs::write(&tmp, b"not-text-blob").unwrap();
    put_blob(
        &pm,
        &state,
        &Caller::Operator,
        "global/a.bin",
        &tmp,
        None,
        None,
    )
    .unwrap();
    let blob = read_range(
        &pm,
        &Caller::Operator,
        "global/a.bin",
        body_range(0, Some(4), None),
    )
    .unwrap();
    assert_eq!(blob["kind"], "blob");
    assert_eq!(blob["range"]["start"], 0);
    assert_eq!(blob["range"]["end"], 4);
    assert_eq!(blob["range"]["total"], b"not-text-blob".len() as u64);
    assert!(blob.get("text").is_none(), "{blob}");
    let encoded = blob["data_base64"].as_str().unwrap();
    use base64::Engine;
    let raw = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .unwrap();
    assert_eq!(raw, b"not-");
    let line = serde_json::to_string(&blob).unwrap();
    assert!(line.len() + 1 < NATIVE_TOOL_LINE_BOUND, "{}", line.len());
    assert!(!line.contains("not-text-blob"), "{line}");
    let rev = blob["rev"].as_str().unwrap().to_string();
    let rest = read_range(
        &pm,
        &Caller::Operator,
        "global/a.bin",
        body_range(4, None, Some(&rev)),
    )
    .unwrap();
    assert_eq!(rest["rev"], rev);
    assert_eq!(rest["sha256"], blob["sha256"]);
    assert_eq!(rest["range"]["start"], 4);
    assert_eq!(rest["range"]["end"], b"not-text-blob".len() as u64);
    let tail = base64::engine::general_purpose::STANDARD
        .decode(rest["data_base64"].as_str().unwrap())
        .unwrap();
    assert_eq!(tail, b"text-blob");
    let stale = read_range(
        &pm,
        &Caller::Operator,
        "global/a.bin",
        body_range(0, Some(4), Some("fnv1a:0000000000000000")),
    )
    .unwrap_err()
    .to_string();
    assert!(stale.contains("revision"), "{stale}");
    assert!(!stale.contains("not-text"), "{stale}");
    let meta_only = read(&pm, &Caller::Operator, "global/a.bin").unwrap();
    assert!(meta_only.get("data_base64").is_none(), "{meta_only}");
    assert!(meta_only.get("range").is_none(), "{meta_only}");
    assert_eq!(meta_only["sha256"], blob["sha256"]);
    let object = blobs_dir(&vault_dir(&pm).unwrap()).join(blob["sha256"].as_str().unwrap());
    assert_eq!(std::fs::read(&object).unwrap(), b"not-text-blob");
    std::fs::write(&object, b"short").unwrap();
    let short = read_range(
        &pm,
        &Caller::Operator,
        "global/a.bin",
        body_range(0, Some(4), Some(&rev)),
    )
    .unwrap_err()
    .to_string();
    assert!(short.contains("pointer size"), "{short}");
    assert!(!short.contains("data_base64"), "{short}");
    std::fs::write(&object, b"not-text-blob").unwrap();
    let empty_tmp = uploads.join("empty.bin");
    std::fs::write(&empty_tmp, b"").unwrap();
    put_blob(
        &pm,
        &state,
        &Caller::Operator,
        "global/empty.bin",
        &empty_tmp,
        None,
        None,
    )
    .unwrap();
    let empty = read_range(
        &pm,
        &Caller::Operator,
        "global/empty.bin",
        body_range(0, None, None),
    )
    .unwrap();
    assert_eq!(empty["data_base64"], "");
    assert_eq!(empty["range"]["start"], 0);
    assert_eq!(empty["range"]["end"], 0);
    assert_eq!(empty["range"]["total"], 0);
    assert_eq!(empty["size"], 0);

    let wide_tmp = uploads.join("wide.bin");
    std::fs::write(&wide_tmp, vec![0xA5u8; 60_000]).unwrap();
    put_blob(
        &pm,
        &state,
        &Caller::Operator,
        "global/wide.bin",
        &wide_tmp,
        None,
        None,
    )
    .unwrap();
    let refused = read_range(
        &pm,
        &Caller::Operator,
        "global/wide.bin",
        body_range(0, Some(50_000), None),
    )
    .unwrap_err()
    .to_string();
    assert!(
        refused.contains("50000-byte native tool line bound"),
        "{refused}"
    );
    assert!(!refused.contains("data_base64"), "{refused}");
    let fitted = read_range(
        &pm,
        &Caller::Operator,
        "global/wide.bin",
        body_range(0, None, None),
    )
    .unwrap();
    let n = (fitted["range"]["end"].as_u64().unwrap() - fitted["range"]["start"].as_u64().unwrap())
        as usize;
    let line = serde_json::to_string(&fitted).unwrap();
    assert!(n < 40_000, "slice {n} did not reserve base64 and metadata");
    assert!(
        line.len() > n,
        "compact JSON must count base64 and metadata"
    );
    assert!(line.len() + 1 < NATIVE_TOOL_LINE_BOUND, "{}", line.len());
    let raw = base64::engine::general_purpose::STANDARD
        .decode(fitted["data_base64"].as_str().unwrap())
        .unwrap();
    assert_eq!(raw, vec![0xA5u8; n]);
    let past = read_range(
        &pm,
        &Caller::Operator,
        "global/wide.bin",
        body_range(0, Some(n as u64 + 1), None),
    )
    .unwrap_err()
    .to_string();
    assert!(past.contains("50000-byte native tool line bound"), "{past}");
}

#[test]
fn json_u64_rejects_non_integers() {
    let params = json!({"ok": 0, "float": 1.5, "neg": -1, "str": "1", "flag": true});
    assert_eq!(json_u64(&params, "ok").unwrap(), Some(0));
    assert_eq!(json_u64(&params, "missing").unwrap(), None);
    assert!(json_u64(&params, "float").is_err());
    assert!(json_u64(&params, "neg").is_err());
    assert!(json_u64(&params, "str").is_err());
    assert!(json_u64(&params, "flag").is_err());
}

#[test]
fn sniff_table() {
    assert_eq!(sniff_mime(&[0x89, b'P', b'N', b'G', 0, 0]), "image/png");
    assert_eq!(sniff_mime(b"%PDF-1.7"), "application/pdf");
    assert_eq!(sniff_mime(b"<svg xmlns='x'></svg>"), "image/svg+xml");
    assert_eq!(sniff_mime(b"<!DOCTYPE html><html>"), "text/html");
    assert_eq!(sniff_mime(b"hello world"), "text/plain");
    assert_eq!(
        sniff_mime(&[0xde, 0xad, 0xbe, 0xef]),
        "application/octet-stream"
    );
}

// ---- CAD-911: deterministic custody evidence --------------------
//
// These tests exercise the REAL `put_blob` end to end (Pm, vault,
// pointer commit included). The publication↔pointer-lock seam is
// `test_pause`: a thread arms its own next call, parks there, and
// the test orchestrates a second real call — channel ordering,
// never sleeps. Coverage the suite carries for this fix:
//
//   unit/deterministic — this module: both interleavings of a
//       same-bytes winner/loser pair through the publish seam;
//       a same-length wrong-digest dedupe refusal; the real-I/O
//       partial-copy cleanup (a capped child writes a genuine
//       partial stage).
//   integration/live-RPC — tests/wiki.rs:
//       `concurrent_same_bytes_upload_never_orphans_an_accepted_
//       pointer` (probabilistic Barrier check) and the sequential
//       `same_bytes_accepted_and_rejected_keep_bytes_under_both_
//       orderings` (an invariant, NOT the race reproduction — the
//       defect needed an interleaving, which is what the seam
//       tests below pin down).

/// A private tracker + upload-state pair under one root. `Pm::at`
/// is what a second caller would open — each thread takes its own
/// handle; the pointer lock is the file lock, so that is the same
/// serialization the daemon gets.
fn cad911_pm(root: &Path) -> Pm {
    Pm::init(&root.join("pm")).unwrap()
}

fn cad911_uploads(state: &Path) -> PathBuf {
    let up = state.join(UPLOAD_DIR);
    std::fs::create_dir_all(&up).unwrap();
    up
}

fn cad911_stage_tmp(uploads: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let tmp = uploads.join(name);
    std::fs::write(&tmp, bytes).unwrap();
    tmp
}

/// `.blobs/` entry names — staging-leak evidence.
fn cad911_blob_names(blobs: &Path) -> Vec<String> {
    let mut v: Vec<_> = std::fs::read_dir(blobs)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

fn cad911_no_stage_left(blobs: &Path) {
    let stray: Vec<_> = cad911_blob_names(blobs)
        .into_iter()
        .filter(|n| n.contains(".upload-"))
        .collect();
    assert!(stray.is_empty(), "staging leftovers: {stray:?}");
}

/// One `put_blob` against `pm_dir` for `path`, armed to park at
/// the publish seam. The `Control` is sent to `ctl_tx` BEFORE the
/// call runs — the call itself parks, so handing the controller
/// back afterwards would deadlock.
fn cad911_call(
    pm_dir: &Path,
    state: &Path,
    path: &str,
    tmp: &Path,
    if_rev: Option<&str>,
    ctl_tx: &std::sync::mpsc::Sender<test_pause::Control>,
) -> Result<Value> {
    let pm = Pm::at(pm_dir).unwrap();
    ctl_tx.send(test_pause::arm()).unwrap();
    put_blob(&pm, state, &Caller::Operator, path, tmp, None, if_rev)
}

/// CAD-911 — deterministic interleaving (a): the LOSER publishes
/// `.blobs/<sha>` first and parks; the WINNER dedupes those exact
/// bytes and commits its pointer; the loser resumes and conflicts
/// on its stale `if_rev`. Under the legacy `created=true` cleanup
/// the loser's exit unlinked the object the winner's pointer now
/// references — restoring that cleanup makes this test fail.
/// Channel rendezvous order the stages; no sleeps, no timing loop.
#[test]
fn loser_publishes_winner_dedupes_and_commits_then_loser_conflicts() {
    let root = tempfile::TempDir::new().unwrap();
    let pm = cad911_pm(root.path());
    let pm_dir = pm.dir.clone();
    let state = root.path().join("state");
    let uploads = cad911_uploads(&state);
    let bytes: &[u8] = b"identical bytes for winner and loser (a)";
    let loser_tmp = cad911_stage_tmp(&uploads, "loser.bin", bytes);
    let winner_tmp = cad911_stage_tmp(&uploads, "winner.bin", bytes);
    let vault = vault_dir(&pm).unwrap();
    let blobs = blobs_dir(&vault);

    let (ctl_tx, ctl_rx) = std::sync::mpsc::channel();
    let state_t = state.clone();
    let pm_dir_t = pm_dir.clone();
    let loser = std::thread::spawn(move || {
        cad911_call(
            &pm_dir_t,
            &state_t,
            "global/loser.bin",
            &loser_tmp,
            Some("fnv1a:deadbeefdeadbeef"),
            &ctl_tx,
        )
    });
    let loser_ctl = ctl_rx
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("the loser thread never armed its call");
    // The loser has PUBLISHED the shared object and is parked
    // before its pointer lock — the exact window the defect hit.
    loser_ctl.arrived();

    let winner_out = put_blob(
        &pm,
        &state,
        &Caller::Operator,
        "global/winner.bin",
        &winner_tmp,
        None,
        None,
    )
    .unwrap();
    let sha = winner_out["sha256"].as_str().unwrap().to_string();
    loser_ctl.release();
    let loser_out = loser.join().unwrap().unwrap();

    assert!(winner_out["rev"].is_string(), "winner commits");
    assert_eq!(
        loser_out["conflict"].as_str().unwrap_or(""),
        "if_rev",
        "loser conflicts, never an error or success: {loser_out}"
    );
    assert_eq!(
        std::fs::read(blobs.join(&sha))
            .unwrap_or_else(|e| panic!("the accepted pointer's blob is missing/corrupt: {e}")),
        bytes,
        "a rejected same-bytes upload must never delete the accepted blob"
    );
    assert!(
        vault
            .join("global/loser.bin.blob")
            .symlink_metadata()
            .is_err(),
        "no loser pointer"
    );
    cad911_no_stage_left(&blobs);
}

/// CAD-911 — deterministic interleaving (b): the loser publishes
/// and parks; the WINNER dedupes the published bytes and parks
/// before ITS pointer finalization; the loser resumes and
/// conflicts; the winner resumes and commits. The legacy
/// `created=true` cleanup deleted the object in the loser's
/// conflict exit — between the winner's dedupe and its commit —
/// so this fails there too, deterministically.
#[test]
fn winner_dedupes_then_pauses_loser_conflicts_then_winner_commits() {
    let root = tempfile::TempDir::new().unwrap();
    let pm = cad911_pm(root.path());
    let pm_dir = pm.dir.clone();
    let state = root.path().join("state");
    let uploads = cad911_uploads(&state);
    let bytes: &[u8] = b"identical bytes for winner and loser (b)";
    let loser_tmp = cad911_stage_tmp(&uploads, "loser.bin", bytes);
    let winner_tmp = cad911_stage_tmp(&uploads, "winner.bin", bytes);
    let vault = vault_dir(&pm).unwrap();
    let blobs = blobs_dir(&vault);

    let (l_tx, l_rx) = std::sync::mpsc::channel();
    let (w_tx, w_rx) = std::sync::mpsc::channel();
    let pm_l = pm_dir.clone();
    let state_l = state.clone();
    let loser = std::thread::spawn(move || {
        cad911_call(
            &pm_l,
            &state_l,
            "global/loser.bin",
            &loser_tmp,
            Some("fnv1a:deadbeefdeadbeef"),
            &l_tx,
        )
    });
    let loser_ctl = l_rx
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("the loser thread never armed its call");
    // Stage 1 — the loser published the shared object and parks.
    // The winner is spawned only AFTER that rendezvous, so the
    // loser is provably the publisher and the winner provably the
    // deduper — the interleaving, not a race for who creates it.
    loser_ctl.arrived();
    let pm_w = pm_dir.clone();
    let state_w = state.clone();
    let winner = std::thread::spawn(move || {
        cad911_call(
            &pm_w,
            &state_w,
            "global/winner.bin",
            &winner_tmp,
            None,
            &w_tx,
        )
    });
    let winner_ctl = w_rx
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("the winner thread never armed its call");
    // Stage 2 — the winner deduped that object (same bytes) and
    // parks before its pointer write; the object is now visible
    // to a second caller's commit path.
    winner_ctl.arrived();
    // Stage 3 — the loser resumes and conflicts on its stale rev.
    loser_ctl.release();
    let loser_out = loser.join().unwrap().unwrap();
    assert_eq!(loser_out["conflict"], "if_rev", "{loser_out}");
    // Stage 4 — the winner resumes and commits its pointer.
    winner_ctl.release();
    let winner_out = winner.join().unwrap().unwrap();

    assert!(winner_out["rev"].is_string(), "winner commits");
    let sha = winner_out["sha256"].as_str().unwrap();
    assert_eq!(
        std::fs::read(blobs.join(sha))
            .unwrap_or_else(|e| panic!("the accepted pointer's blob is missing/corrupt: {e}")),
        bytes,
        "the loser's conflict must not delete bytes the winner deduped"
    );
    assert!(
        vault
            .join("global/loser.bin.blob")
            .symlink_metadata()
            .is_err(),
        "no loser pointer"
    );
    cad911_no_stage_left(&blobs);
}

/// CAD-911 — the dedupe guard's DIGEST half. A foreign object
/// planted at the upload's hash name with the SAME length as the
/// upload passes the size check and is refused ONLY by the
/// sha256 comparison — the discriminating line. Removing that
/// comparison (counterfactual) makes this dedupe commit a pointer
/// to foreign bytes and the test fails.
#[test]
fn same_length_foreign_bytes_at_the_hash_name_refuse() {
    let root = tempfile::TempDir::new().unwrap();
    let pm = cad911_pm(root.path());
    let state = root.path().join("state");
    let uploads = cad911_uploads(&state);
    let vault = vault_dir(&pm).unwrap();
    let blobs = blobs_dir(&vault);

    // Publish once so the hash name exists, then REPLACE the
    // object with same-length foreign bytes.
    let bytes: &[u8] = b"uploaded bytes, 38 bytes long exactly.";
    let foreign: &[u8] = b"FOREIGN bytes,  38 bytes long exactly!";
    assert_eq!(
        bytes.len(),
        foreign.len(),
        "the plant must be same-length — only the digest discriminates"
    );
    let tmp_a = cad911_stage_tmp(&uploads, "a.bin", bytes);
    let out = put_blob(
        &pm,
        &state,
        &Caller::Operator,
        "global/a.bin",
        &tmp_a,
        None,
        None,
    )
    .unwrap();
    let sha = out["sha256"].as_str().unwrap().to_string();
    let object = blobs.join(&sha);
    std::fs::write(&object, foreign).unwrap();

    let tmp_b = cad911_stage_tmp(&uploads, "b.bin", bytes);
    let err = put_blob(
        &pm,
        &state,
        &Caller::Operator,
        "global/b.bin",
        &tmp_b,
        None,
        None,
    )
    .expect_err("same-length foreign bytes at the hash name must refuse");
    assert!(
        err.to_string().contains("content does not match"),
        "the digest guard names its refusal: {err}"
    );
    assert_eq!(
        std::fs::read(&object).unwrap(),
        foreign,
        "the refused upload leaves the planted object byte-exact"
    );
    assert!(
        vault.join("global/b.bin.blob").symlink_metadata().is_err(),
        "no pointer commits against unverified bytes"
    );
    cad911_no_stage_left(&blobs);
}

// ---- CAD-911: a REAL failed partial copy ------------------------
//
// `cad911_partial_copy_child` re-executes this test binary under a
// CHILD-ONLY RLIMIT_FSIZE (applied in pre_exec — post-fork,
// pre-exec; the parent suite's own limits are never touched) with
// SIGXFSZ ignored so the kernel reports EFBIG to `fs::copy`
// instead of killing the child. The tmp lives on /dev/shm
// (proven a different filesystem than the fixture root), so the
// tmp→stage publish takes the real EXDEV `fs::copy` branch — and
// the cap makes that copy fail mid-write: a genuine partial
// private stage, then the real cleanup path. No injected fault.

/// Set only on the spawned child; names the env keys carrying its
/// fixture paths.
const COPY_CHILD_ENV: &str = "CAD911_PARTIAL_COPY_CHILD";
const COPY_CHILD_PM: &str = "CAD911_PARTIAL_COPY_PM";
const COPY_CHILD_STATE: &str = "CAD911_PARTIAL_COPY_STATE";
const COPY_CHILD_TMP: &str = "CAD911_PARTIAL_COPY_TMP";

/// Exclusive state dir on tmpfs — `create_dir`, never `create_dir_all`:
/// a pre-existing or raced name is a failure, not a shared dir.
struct Cad911ShmState {
    dir: PathBuf,
}
impl Cad911ShmState {
    fn new(vault_fs_root: &Path) -> Self {
        use std::os::unix::fs::MetadataExt;
        let shm = Path::new("/dev/shm");
        assert_ne!(
            shm.metadata().unwrap().dev(),
            vault_fs_root.metadata().unwrap().dev(),
            "/dev/shm must be a different filesystem than the fixture root \
             — the EXDEV copy path is the point of this test"
        );
        let dir = shm.join(format!(
            "cad911-copy-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir(&dir).unwrap_or_else(|e| {
            panic!(
                "exclusive shm state dir {} must not exist: {e}",
                dir.display()
            )
        });
        Self { dir }
    }
}
impl Drop for Cad911ShmState {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// CAD-911 — a REAL partial-copy failure through the real
/// `put_blob` EXDEV branch, in an owned child whose RLIMIT_FSIZE
/// caps its file writes mid-copy. Asserts: the failed upload
/// removes only its private `.upload-` stage, the source tmp is
/// untouched, the already-accepted blob keeps byte-exact custody,
/// and no pointer commits. Omitting the copy-failure cleanup
/// (counterfactual) leaves the partial stage and fails this test.
#[test]
fn failed_partial_copy_cleans_only_its_private_stage() {
    use std::os::unix::process::CommandExt;

    let root = tempfile::TempDir::new().unwrap();
    let pm = cad911_pm(root.path());
    let pm_dir = pm.dir.clone();
    let shm_state = Cad911ShmState::new(root.path());
    let uploads = cad911_uploads(&shm_state.dir);
    let vault = vault_dir(&pm).unwrap();
    let blobs = blobs_dir(&vault);

    // An accepted blob BEFORE the failure — the custody the failed
    // copy must never touch. Its commit also settles `.gitignore`
    // so the capped child writes nothing before the copy itself.
    let kept_bytes: &[u8] = b"the already-accepted blob, byte-exact";
    let kept_tmp = cad911_stage_tmp(&uploads, "kept.bin", kept_bytes);
    let kept = put_blob(
        &pm,
        &shm_state.dir,
        &Caller::Operator,
        "global/kept.bin",
        &kept_tmp,
        None,
        None,
    )
    .unwrap();
    let kept_sha = kept["sha256"].as_str().unwrap().to_string();

    // The failing upload's tmp: created on tmpfs NOW, before any
    // limit exists — and sized over the child's 512-byte cap so
    // the copy fails mid-write with a partial stage on disk.
    let fail_bytes: Vec<u8> = (0..4096u32).map(|i| (i % 251) as u8 ^ 0x5a).collect();
    let fail_tmp = cad911_stage_tmp(&uploads, "failed.bin", &fail_bytes);
    let fail_sha = sha256_file(&fail_tmp).unwrap();

    // Spawn THIS test binary's ignored child entry with the
    // child-only file-size cap. The suite lock/nextest markers are
    // not the child's to honour — it is a plain libtest process.
    let logs = tempfile::TempDir::new().unwrap();
    let out_path = logs.path().join("child.log");
    let out = std::fs::File::create(&out_path).unwrap();
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "--exact",
        "wiki::tests::cad911_partial_copy_child",
        "--ignored",
        "--test-threads=1",
    ])
    .stdout(out.try_clone().unwrap())
    .stderr(out)
    .env(COPY_CHILD_ENV, "1")
    .env(COPY_CHILD_PM, &pm_dir)
    .env(COPY_CHILD_STATE, &shm_state.dir)
    .env(COPY_CHILD_TMP, &fail_tmp)
    .env_remove("CADENCE_SUITE_LOCK")
    .env_remove("CADENCE_REVIEW_SUITE_LOCK_HELD");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("NEXTEST") {
            cmd.env_remove(key);
        }
    }
    unsafe {
        cmd.pre_exec(|| {
            // Child-only, pre-exec: cap file writes so fs::copy
            // fails mid-write with EFBIG. SIGXFSZ is ignored so
            // the syscall reports the error instead of killing
            // the child before cleanup runs.
            let mut rl = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            if libc::getrlimit(libc::RLIMIT_FSIZE, &mut rl) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            rl.rlim_cur = 512;
            if libc::setrlimit(libc::RLIMIT_FSIZE, &rl) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            Ok(())
        });
    }
    let mut child = cmd.spawn().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "the partial-copy child did not finish: {}",
                std::fs::read_to_string(&out_path).unwrap_or_default()
            );
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let text = std::fs::read_to_string(&out_path).unwrap_or_default();
    assert!(status.success(), "the partial-copy child failed: {text}");
    assert!(
        text.contains("test result: ok. 1 passed"),
        "the child must actually run its assertion: {text}"
    );

    // The child saw the copy fail. Now the custody assertions:
    // tmp untouched, no object at the failed hash name, no
    // pointer, no stage — and the earlier accepted blob intact.
    assert_eq!(
        std::fs::read(&fail_tmp).unwrap(),
        fail_bytes,
        "a failed copy preserves the source tmp"
    );
    assert!(
        blobs.join(&fail_sha).symlink_metadata().is_err(),
        "no object may be left at the failed upload's hash name"
    );
    assert!(
        vault
            .join("global/failed.bin.blob")
            .symlink_metadata()
            .is_err(),
        "no pointer commits for a failed copy"
    );
    assert_eq!(
        std::fs::read(blobs.join(&kept_sha)).unwrap(),
        kept_bytes,
        "the accepted blob is byte-exact after the failed copy"
    );
    cad911_no_stage_left(&blobs);
}

/// The owned child the parent test re-executes: RLIMIT_FSIZE is
/// already in force (set pre-exec), the fixture was pre-built by
/// the parent, and the real `put_blob` EXDEV copy is the only
/// file write the cap cuts. Runs `#[ignore]`d — never standalone.
#[test]
#[ignore = "child entry point of failed_partial_copy_cleans_only_its_private_stage"]
fn cad911_partial_copy_child() {
    if std::env::var_os(COPY_CHILD_ENV).is_none() {
        return;
    }
    let pm_dir = PathBuf::from(std::env::var_os(COPY_CHILD_PM).unwrap());
    let state = PathBuf::from(std::env::var_os(COPY_CHILD_STATE).unwrap());
    let tmp = PathBuf::from(std::env::var_os(COPY_CHILD_TMP).unwrap());
    let before = std::fs::read(&tmp).unwrap();
    let pm = Pm::at(&pm_dir).unwrap();
    let err = put_blob(
        &pm,
        &state,
        &Caller::Operator,
        "global/failed.bin",
        &tmp,
        None,
        None,
    )
    .expect_err("a copy capped mid-write must fail");
    // An I/O failure — never a wiki policy refusal — so the store
    // could not even consider committing a pointer.
    assert!(
        !err.to_string().contains("refused"),
        "the failure is the real I/O error, not a guard: {err}"
    );
    assert_eq!(
        std::fs::read(&tmp).unwrap(),
        before,
        "the capped copy preserved the source tmp"
    );
}

// ---- CAD-911 R4: seam release lifecycle -------------------------
//
// These tests pin the `test_pause` seam's own release lifecycle,
// distinct from the put_blob custody choreography above: a Timeout
// (controller still connected but never released within the bound)
// is a loud failure, while Disconnected (the controller dropped)
// is a bounded teardown. They run the private `wait_for_release`
// collaborator directly — no real put_blob, no lock — and use a
// per-test bound so the timeout path costs milliseconds, not 60s.

/// Release the parked call explicitly → Released. Baseline: the
/// normal, intended exit the custody tests rely on.
#[test]
fn release_wait_released_is_ok() {
    // channel() -> (Sender, Receiver): the controller holds the
    // Sender; the parked call waits on the Receiver.
    let (release_tx, parked_rx) = std::sync::mpsc::channel::<()>();
    let ctl = std::thread::spawn(move || {
        // The channel retains the release even before the waiter parks.
        let _ = release_tx.send(());
    });
    let out = test_pause::wait_for_release(&parked_rx, std::time::Duration::from_secs(60));
    ctl.join().unwrap();
    assert_eq!(
        out,
        test_pause::WaitOutcome::Released,
        "an explicit release resumes the seam"
    );
}

/// A controller that stays connected but NEVER releases within the
/// bound → Timeout. This is the loud failure: without it, a >BOUND
/// controller stall re-sequences the strict choreography into a
/// silently-passing sequential run. A tiny private bound proves
/// the timeout branch without a real 60s wait.
#[test]
fn release_wait_timeout_fails() {
    let (release_tx, parked_rx) = std::sync::mpsc::channel::<()>();
    // The sender stays ALIVE (never dropped, never sends) so only
    // the bound can end the wait — a connected-but-stalled
    // controller, which must be Timeout, not Disconnected.
    let _keep_connected = release_tx;
    let out = test_pause::wait_for_release(&parked_rx, std::time::Duration::from_millis(20));
    assert_eq!(
        out,
        test_pause::WaitOutcome::Timeout,
        "a connected controller that never releases must fail loudly"
    );
}

/// A controller that is DROPPED while the call is parked →
/// Disconnected → the parked call resumes for bounded teardown.
/// This is the seam's strand-prevention: a panicking controller
/// must not leave the armed thread parked forever.
#[test]
fn release_wait_disconnected_resumes() {
    let (release_tx, parked_rx) = std::sync::mpsc::channel::<()>();
    // Drop the controller side: the parked call sees Disconnected.
    drop(release_tx);
    let out = test_pause::wait_for_release(&parked_rx, std::time::Duration::from_secs(60));
    assert_eq!(
        out,
        test_pause::WaitOutcome::Disconnected,
        "a dropped controller resumes the parked call for teardown"
    );
}

/// The `at_publish_seam` entry a real `put_blob` hits: arm this
/// thread with a tiny bound, never release, and the parked seam
/// PANICS on Timeout — the loud failure the choreography requires.
/// Using a per-test bound keeps the run at milliseconds.
#[test]
fn publish_seam_timeout_panics() {
    test_pause::set_wait_bound(Some(std::time::Duration::from_millis(20)));
    let _ctl = test_pause::arm();
    // The seam consumes the armed pause and panics on Timeout.
    let outcome = std::panic::catch_unwind(test_pause::at_publish_seam);
    test_pause::set_wait_bound(None);
    let err = outcome.expect_err("an unreleased armed seam must fail loudly on timeout");
    let msg = err
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| err.downcast_ref::<&str>().copied())
        .unwrap_or("");
    assert!(
        msg.contains("never released"),
        "the timeout panic names its cause: {msg}"
    );
}

/// With a dropped `Control`, the armed seam takes the Disconnected
/// teardown path — resumes, does not panic, and consumes the
/// one-shot pause so a later unarmed call is untouched.
#[test]
fn publish_seam_disconnect_resumes_for_teardown() {
    let ctl = test_pause::arm();
    // Controller gone before the seam runs: the parked call must
    // take the Disconnected teardown path — resume, never panic.
    drop(ctl);
    test_pause::at_publish_seam();
    // The pause was consumed: a second unarmed call is a no-op.
    test_pause::at_publish_seam();
}

// ---- CAD-912: logical entry kinds under the writer lock ----

#[test]
fn cad912_nested_mkdir_and_write_beside_blob_page_are_refused() {
    let (_root, pm) = range_pm();
    let ptr = cad912_blob_page(&pm, "global/x");
    let vault = vault_dir(&pm).unwrap();
    let m = mkdir(&pm, &Caller::Operator, "global/x/y");
    assert!(m.is_err(), "mkdir under a blob page must be refused: {m:?}");
    let w = write(&pm, &Caller::Operator, "global/x/y", "hi", Some(ABSENT));
    assert!(w.is_err(), "write under a blob page must be refused: {w:?}");
    assert!(ptr.exists(), "blob pointer intact");
    assert!(
        vault.join("global/x").symlink_metadata().is_err(),
        "no directory beside the blob page"
    );
}

#[test]
fn cad912_mv_blob_page_onto_text_page_is_refused() {
    let root = tempfile::TempDir::new().unwrap();
    let pm = cad911_pm(root.path());
    let state = root.path().join("state");
    let uploads = cad911_uploads(&state);
    let tmp = cad911_stage_tmp(&uploads, "b.bin", b"blob page bytes");
    put_blob(&pm, &state, &Caller::Operator, "global/b", &tmp, None, None).unwrap();
    write(&pm, &Caller::Operator, "global/t", "text", None).unwrap();
    let r = mv(&pm, &Caller::Operator, "global/b", "global/t");
    assert!(
        matches!(&r, Err(e) if e.to_string().contains("destination exists")),
        "a blob page must not land beside a text page: {r:?}"
    );
    let vault = vault_dir(&pm).unwrap();
    assert!(vault.join("global/b.blob").exists(), "source pointer stays");
    assert!(
        vault.join("global/t.blob").symlink_metadata().is_err(),
        "no ambiguous pair"
    );
}

fn cad912_blob_page(pm: &Pm, logical: &str) -> PathBuf {
    let vault = vault_dir(pm).unwrap();
    let p = vault.join(format!("{logical}.blob"));
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(
        &p,
        r#"{"sha256":"00","size":1,"mime":"text/plain","name":"x"}"#,
    )
    .unwrap();
    p
}

#[test]
fn cad912_create_only_text_over_blob_page_is_refused() {
    let (_root, pm) = range_pm();
    let ptr = cad912_blob_page(&pm, "global/x");
    let before = std::fs::read(&ptr).unwrap();
    let r = write(&pm, &Caller::Operator, "global/x", "hi", Some(ABSENT));
    assert!(r.is_err(), "text over a blob page must be refused: {r:?}");
    assert_eq!(std::fs::read(&ptr).unwrap(), before, "blob pointer intact");
    let vault = vault_dir(&pm).unwrap();
    assert!(
        vault.join("global/x").symlink_metadata().is_err(),
        "no shadow text page"
    );
}

#[test]
fn cad912_mkdir_over_blob_page_is_refused() {
    let (_root, pm) = range_pm();
    let ptr = cad912_blob_page(&pm, "global/x");
    let r = mkdir(&pm, &Caller::Operator, "global/x");
    assert!(r.is_err(), "mkdir over a blob page must be refused: {r:?}");
    assert!(ptr.exists());
    let vault = vault_dir(&pm).unwrap();
    assert!(
        vault.join("global/x").symlink_metadata().is_err(),
        "no dir created"
    );
}

#[test]
fn cad912_put_blob_over_directory_is_refused() {
    let root = tempfile::TempDir::new().unwrap();
    let pm = cad911_pm(root.path());
    let state = root.path().join("state");
    let uploads = cad911_uploads(&state);
    let tmp = cad911_stage_tmp(&uploads, "d.bin", b"dir collision bytes");
    mkdir(&pm, &Caller::Operator, "global/x").unwrap();
    let r = put_blob(&pm, &state, &Caller::Operator, "global/x", &tmp, None, None);
    assert!(r.is_err(), "blob over a directory must be refused: {r:?}");
    let vault = vault_dir(&pm).unwrap();
    assert!(vault.join("global/x/.gitkeep").exists(), "dir intact");
    assert!(
        vault.join("global/x.blob").symlink_metadata().is_err(),
        "no pointer"
    );
}

#[test]
fn cad912_failed_mkdir_commit_leaves_only_preexisting_entries() {
    let (_root, pm) = range_pm();
    write(&pm, &Caller::Operator, "global/keep/page", "stay", None).unwrap();
    let hooks = pm.dir.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join("pre-commit");
    std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let r = mkdir(&pm, &Caller::Operator, "global/keep/a/b");
    assert!(r.is_err(), "the injected commit failure must surface");
    let vault = vault_dir(&pm).unwrap();
    assert!(
        vault.join("global/keep/a").symlink_metadata().is_err(),
        "created dirs removed"
    );
    assert_eq!(
        std::fs::read_to_string(vault.join("global/keep/page")).unwrap(),
        "stay"
    );
}

#[test]
fn cad912_mv_rechecks_destination_under_the_lock() {
    let (_root, pm) = range_pm();
    write(&pm, &Caller::Operator, "global/src", "moving", None).unwrap();
    let vault = vault_dir(&pm).unwrap();
    let dst = vault.join("global/dst");
    let dst_hook = dst.clone();
    before_mv_lock::set(move || std::fs::write(&dst_hook, "newly published").unwrap());
    let r = mv(&pm, &Caller::Operator, "global/src", "global/dst");
    assert!(
        r.is_err(),
        "a destination published before the lock must refuse: {r:?}"
    );
    assert_eq!(std::fs::read_to_string(&dst).unwrap(), "newly published");
    assert_eq!(
        std::fs::read_to_string(vault.join("global/src")).unwrap(),
        "moving"
    );
}
