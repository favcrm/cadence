use super::*;
use super::{generated_extraction_status, sha256_bytes, stage_path, STANDARD};
use crate::issue::Pm;
use crate::store::Store;
use crate::wiki::{
    blobs_dir, ingest, put_blob, read, vault_dir, write, Caller, ABSENT, UPLOAD_DIR,
};
use base64::Engine;
use std::fs;

#[test]
fn digest_follows_path_order_not_input_order() {
    let mut manifest = Manifest {
        version: 1,
        source_id: "src".into(),
        root: "global/box".into(),
        entries: vec![
            ManifestEntry {
                id: "b".into(),
                path: "b.txt".into(),
                kind: "text".into(),
                size: 1,
                sha256: Some("ab".into()),
                if_rev: "none".into(),
            },
            ManifestEntry {
                id: "a".into(),
                path: "a.txt".into(),
                kind: "text".into(),
                size: 1,
                sha256: Some("cd".into()),
                if_rev: "none".into(),
            },
        ],
    };
    let forward = manifest_digest(&manifest).unwrap();
    manifest.entries.swap(0, 1);
    assert_eq!(manifest_digest(&manifest).unwrap(), forward);
}

#[test]
fn metadata_pages_bound_escaped_bytes_without_losing_entries() {
    let mut offset = 0;
    let mut seen = Vec::new();
    for _ in 0..32 {
        if offset == 32 {
            break;
        }
        let page = bounded_metadata_page((offset..32).map(|id| {
            let relative = format!("{id}/{}", "n".repeat(440));
            json!({
                "entry_id": format!("entry-{id}"),
                "path": relative,
                "full_path": format!("global/qa/{relative}"),
                "manifest_entry": {"path": relative},
                "error": "\0".repeat(512),
            })
        }))
        .unwrap();
        offset += page.len();
        seen.extend(
            page.iter()
                .map(|entry| entry["entry_id"].as_str().unwrap().to_string()),
        );
        let reply = json!({
            "job_id": "fixture",
            "root": "global/qa",
            "entries": page,
            "next_offset": if offset < 32 { Some(offset) } else { None },
        });
        assert!(serde_json::to_vec(&reply).unwrap().len() < super::super::NATIVE_TOOL_LINE_BOUND);
    }
    assert_eq!(
        seen,
        (0..32).map(|id| format!("entry-{id}")).collect::<Vec<_>>()
    );
}

fn generated_extraction_page(path: &str, sha: &str, status: &str, body: &str) -> String {
    let quoted_path = serde_json::to_string(path).unwrap();
    let name = path.rsplit('/').next().unwrap_or(path);
    format!(
        "---\nkind: extracted-source\nsource_path: {quoted_path}\nsource_sha256: {sha}\nextraction_status: {status}\n---\n\n# Source text: {name}\n\n{body}\n"
    )
}

#[test]
fn stale_extraction_header_ignores_body_status_markers() {
    let path = "global/qa/scan.pdf";
    let live = "a".repeat(64);
    let stale = "b".repeat(64);
    let indexed = generated_extraction_page(
        path,
        &live,
        "indexed",
        "source_sha256: stale\nextraction_status: failed\n",
    );
    assert_eq!(
        super::generated_extraction_status(&indexed, path, &live),
        Some("indexed")
    );

    let lied = generated_extraction_page(
        path,
        &stale,
        "failed",
        &format!("source_sha256: {live}\nextraction_status: indexed\n"),
    );
    assert_eq!(super::generated_extraction_status(&lied, path, &live), None);
    assert_eq!(
        super::generated_extraction_status(&lied, path, &stale),
        Some("failed")
    );

    assert_eq!(
        super::generated_extraction_status(
            &generated_extraction_page(path, &live, "empty", ""),
            path,
            &live
        ),
        Some("empty")
    );
    assert_eq!(
        super::generated_extraction_status(
            &generated_extraction_page(path, &live, "failed", "extraction_status: indexed\n",),
            path,
            &live
        ),
        Some("failed")
    );

    let quoted = serde_json::to_string(path).unwrap();
    let unclosed = format!(
        "---\nkind: extracted-source\nsource_path: {quoted}\nsource_sha256: {live}\nextraction_status: indexed\n\nsource_sha256: {live}\nextraction_status: indexed\n---\n"
    );
    assert_eq!(
        super::generated_extraction_status(&unclosed, path, &live),
        None
    );
    let body_only = format!("source_sha256: {live}\nextraction_status: indexed\n");
    assert_eq!(
        super::generated_extraction_status(&body_only, path, &live),
        None
    );

    for status in ["indexed ", "indexedX", "emptyish", "failure", ""] {
        let page = generated_extraction_page(path, &live, status, "extraction_status: indexed\n");
        assert_eq!(
            super::generated_extraction_status(&page, path, &live),
            Some("conflict"),
            "{status:?}"
        );
    }

    let other = generated_extraction_page(
        "global/qa/other.pdf",
        &live,
        "indexed",
        &format!("source_path: {quoted}\nsource_sha256: {live}\nextraction_status: indexed\n"),
    );
    assert_eq!(
        super::generated_extraction_status(&other, path, &live),
        None
    );

    let escaped = "global/qa/a\"b\\c.pdf";
    assert_eq!(
        super::generated_extraction_status(
            &generated_extraction_page(escaped, &live, "indexed", "source_sha256: no\n"),
            escaped,
            &live
        ),
        Some("indexed")
    );
}

fn fixture() -> (tempfile::TempDir, Pm, Store, std::path::PathBuf) {
    let root = tempfile::TempDir::new().unwrap();
    let pm = Pm::init(&root.path().join("pm")).unwrap();
    let state = root.path().join("state");
    fs::create_dir_all(&state).unwrap();
    let store = Store::open(&state.join("cadence.sqlite3")).unwrap();
    (root, pm, store, state)
}

fn head_commit(pm: &Pm) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(&pm.dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn tracker_rel(pm: &Pm, vault_rel: &str) -> String {
    let vault = vault_dir(pm).unwrap();
    vault
        .join(vault_rel)
        .strip_prefix(&pm.dir)
        .unwrap()
        .to_str()
        .unwrap()
        .replace('\\', "/")
}

fn committed_bytes(pm: &Pm, vault_rel: &str) -> Option<Vec<u8>> {
    let spec = format!("HEAD:{}", tracker_rel(pm, vault_rel));
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(&pm.dir)
        .args(["cat-file", "blob", &spec])
        .output()
        .unwrap();
    if out.status.success() {
        Some(out.stdout)
    } else {
        None
    }
}

fn commit_paths(pm: &Pm, rels: &[&str]) {
    let mut add = std::process::Command::new("git");
    add.arg("-C").arg(&pm.dir).args(["add", "--"]);
    add.args(rels);
    assert!(add.status().unwrap().success());
    let mut commit = std::process::Command::new("git");
    commit.arg("-C").arg(&pm.dir).args([
        "-c",
        "user.name=cadence",
        "-c",
        "user.email=cadence@localhost",
        "commit",
        "-q",
        "-m",
        "fixture publication",
        "--",
    ]);
    commit.args(rels);
    let status = commit.status().unwrap();
    assert!(status.success(), "fixture commit failed");
}

fn text_manifest(relative: &str, bytes: &[u8], if_rev: &str) -> Manifest {
    Manifest {
        version: 1,
        source_id: "src".into(),
        root: "global/box".into(),
        entries: vec![ManifestEntry {
            id: "note".into(),
            path: relative.into(),
            kind: "text".into(),
            size: bytes.len() as u64,
            sha256: Some(sha256_bytes(bytes)),
            if_rev: if_rev.into(),
        }],
    }
}

fn stage_and_apply(
    store: &Store,
    pm: &Pm,
    state: &std::path::Path,
    manifest: &Manifest,
    entry_id: &str,
    bytes: &[u8],
) -> Value {
    let caller = Caller::Operator;
    let owner = "transfer-reconcile";
    let started = begin(store, pm, &caller, owner, None, manifest, 128).unwrap();
    let job_id = started["job_id"].as_str().unwrap().to_string();
    let request = JobRequest {
        caller: &caller,
        owner,
        job_id: &job_id,
        root: "global/box",
    };
    if !bytes.is_empty() || manifest.entries[0].kind != "dir" {
        chunk(
            store,
            pm,
            state,
            &request,
            entry_id,
            0,
            &STANDARD.encode(bytes),
        )
        .unwrap();
    }
    apply(store, pm, state, &request, entry_id).unwrap()
}

/// Desired bytes in the worktree, missing from HEAD, are not publication.
#[test]
fn uncommitted_text_match_is_unresolved_and_keeps_stage() {
    let (_root, pm, store, state) = fixture();
    let bytes = b"hello";
    let manifest = text_manifest("note.txt", bytes, ABSENT);
    let caller = Caller::Operator;
    let owner = "transfer-reconcile";
    let started = begin(&store, &pm, &caller, owner, None, &manifest, 128).unwrap();
    let job_id = started["job_id"].as_str().unwrap().to_string();
    let request = JobRequest {
        caller: &caller,
        owner,
        job_id: &job_id,
        root: "global/box",
    };
    chunk(
        &store,
        &pm,
        &state,
        &request,
        "note",
        0,
        &STANDARD.encode(bytes),
    )
    .unwrap();
    let dest = vault_dir(&pm).unwrap().join("global/box/note.txt");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    fs::write(&dest, bytes).unwrap();
    let head = head_commit(&pm);
    let body = apply(&store, &pm, &state, &request, "note").unwrap();
    assert_eq!(body["outcome"], "unresolved", "{body}");
    assert!(stage_path(&state, &job_id, "note").is_file());
    assert_eq!(head_commit(&pm), head);
    assert!(committed_bytes(&pm, "global/box/note.txt").is_none());
    assert_eq!(fs::read(&dest).unwrap(), bytes);
    let finished = finish(&store, &pm, &state, &request);
    assert!(
        finished.is_err(),
        "unresolved publication must not finish: {finished:?}"
    );

    commit_paths(&pm, &[&tracker_rel(&pm, "global/box/note.txt")]);
    let committed_head = head_commit(&pm);
    let retry = apply(&store, &pm, &state, &request, "note").unwrap();
    assert_eq!(retry["outcome"], "skipped", "{retry}");
    assert_eq!(head_commit(&pm), committed_head);
    assert!(!stage_path(&state, &job_id, "note").exists());
    assert_eq!(
        committed_bytes(&pm, "global/box/note.txt").as_deref(),
        Some(bytes.as_slice())
    );
}

/// A committed file whose worktree was replaced still needs HEAD, not the dirty bytes.
#[test]
fn dirty_worktree_matching_desired_bytes_is_not_committed() {
    let (_root, pm, store, state) = fixture();
    let committed = write(
        &pm,
        &Caller::Operator,
        "global/box/note.txt",
        "nope!!",
        Some(ABSENT),
    )
    .unwrap();
    let rev = committed["rev"].as_str().unwrap().to_string();
    let bytes = b"hello";
    let manifest = text_manifest("note.txt", bytes, &rev);
    let caller = Caller::Operator;
    let owner = "transfer-reconcile";
    let started = begin(&store, &pm, &caller, owner, None, &manifest, 128).unwrap();
    let job_id = started["job_id"].as_str().unwrap().to_string();
    let request = JobRequest {
        caller: &caller,
        owner,
        job_id: &job_id,
        root: "global/box",
    };
    chunk(
        &store,
        &pm,
        &state,
        &request,
        "note",
        0,
        &STANDARD.encode(bytes),
    )
    .unwrap();
    let dest = vault_dir(&pm).unwrap().join("global/box/note.txt");
    fs::write(&dest, bytes).unwrap();
    let head = head_commit(&pm);
    let body = apply(&store, &pm, &state, &request, "note").unwrap();
    assert_eq!(body["outcome"], "unresolved", "{body}");
    assert_eq!(head_commit(&pm), head);
    assert_eq!(
        committed_bytes(&pm, "global/box/note.txt").as_deref(),
        Some(b"nope!!".as_slice())
    );
    assert!(stage_path(&state, &job_id, "note").is_file());
}

/// An already committed match skips and must not add another wiki commit.
#[test]
fn committed_text_retry_skips_without_a_new_commit() {
    let (_root, pm, store, state) = fixture();
    let wrote = write(
        &pm,
        &Caller::Operator,
        "global/box/note.txt",
        "hello",
        Some(ABSENT),
    )
    .unwrap();
    let rev = wrote["rev"].as_str().unwrap();
    let manifest = text_manifest("note.txt", b"hello", rev);
    let head = head_commit(&pm);
    let body = stage_and_apply(&store, &pm, &state, &manifest, "note", b"hello");
    assert_eq!(body["outcome"], "skipped", "{body}");
    assert_eq!(head_commit(&pm), head);
    let job_id = body["job_id"].as_str().unwrap();
    assert!(!stage_path(&state, job_id, "note").exists());
    let caller = Caller::Operator;
    let request = JobRequest {
        caller: &caller,
        owner: "transfer-reconcile",
        job_id,
        root: "global/box",
    };
    let retry = apply(&store, &pm, &state, &request, "note").unwrap();
    assert_eq!(retry["outcome"], "skipped", "{retry}");
    assert_eq!(head_commit(&pm), head);
}

#[test]
fn uncommitted_blob_pointer_is_not_committed_publication() {
    let (_root, pm, store, state) = fixture();
    let bytes = b"blob-bytes";
    let hash = sha256_bytes(bytes);
    let manifest = Manifest {
        version: 1,
        source_id: "src".into(),
        root: "global/box".into(),
        entries: vec![ManifestEntry {
            id: "file".into(),
            path: "file.bin".into(),
            kind: "blob".into(),
            size: bytes.len() as u64,
            sha256: Some(hash.clone()),
            if_rev: ABSENT.into(),
        }],
    };
    let caller = Caller::Operator;
    let owner = "transfer-reconcile";
    let started = begin(&store, &pm, &caller, owner, None, &manifest, 128).unwrap();
    let job_id = started["job_id"].as_str().unwrap().to_string();
    let request = JobRequest {
        caller: &caller,
        owner,
        job_id: &job_id,
        root: "global/box",
    };
    chunk(
        &store,
        &pm,
        &state,
        &request,
        "file",
        0,
        &STANDARD.encode(bytes),
    )
    .unwrap();
    let vault = vault_dir(&pm).unwrap();
    let blob = blobs_dir(&vault).join(&hash);
    fs::create_dir_all(blob.parent().unwrap()).unwrap();
    fs::write(&blob, bytes).unwrap();
    let pointer = vault.join("global/box/file.bin.blob");
    fs::create_dir_all(pointer.parent().unwrap()).unwrap();
    fs::write(
        &pointer,
        serde_json::to_string_pretty(&json!({
            "sha256": hash,
            "size": bytes.len(),
            "mime": "application/octet-stream",
            "name": "file.bin",
        }))
        .unwrap(),
    )
    .unwrap();
    let head = head_commit(&pm);
    let body = apply(&store, &pm, &state, &request, "file").unwrap();
    assert_eq!(body["outcome"], "unresolved", "{body}");
    assert_eq!(head_commit(&pm), head);
    assert!(committed_bytes(&pm, "global/box/file.bin.blob").is_none());
    assert!(stage_path(&state, &job_id, "file").is_file());
}

#[test]
fn uncommitted_directory_is_not_skipped() {
    let (_root, pm, store, state) = fixture();
    let manifest = Manifest {
        version: 1,
        source_id: "src".into(),
        root: "global/box".into(),
        entries: vec![ManifestEntry {
            id: "nested".into(),
            path: "nested".into(),
            kind: "dir".into(),
            size: 0,
            sha256: None,
            if_rev: ABSENT.into(),
        }],
    };
    let caller = Caller::Operator;
    let owner = "transfer-reconcile";
    let started = begin(&store, &pm, &caller, owner, None, &manifest, 128).unwrap();
    let job_id = started["job_id"].as_str().unwrap().to_string();
    let request = JobRequest {
        caller: &caller,
        owner,
        job_id: &job_id,
        root: "global/box",
    };
    let dir = vault_dir(&pm).unwrap().join("global/box/nested");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(".gitkeep"), b"").unwrap();
    let head = head_commit(&pm);
    let body = apply(&store, &pm, &state, &request, "nested").unwrap();
    assert_eq!(body["outcome"], "unresolved", "{body}");
    assert_eq!(head_commit(&pm), head);
    assert!(committed_bytes(&pm, "global/box/nested/.gitkeep").is_none());
}

fn transfer_blob(
    store: &Store,
    pm: &Pm,
    state: &std::path::Path,
    relative: &str,
    entry_id: &str,
    bytes: &[u8],
    if_rev: &str,
) -> Value {
    let manifest = Manifest {
        version: 1,
        source_id: "src".into(),
        root: "global/box".into(),
        entries: vec![ManifestEntry {
            id: entry_id.into(),
            path: relative.into(),
            kind: "blob".into(),
            size: bytes.len() as u64,
            sha256: Some(sha256_bytes(bytes)),
            if_rev: if_rev.into(),
        }],
    };
    let caller = Caller::Operator;
    let owner = "transfer-reconcile";
    let started = begin(store, pm, &caller, owner, None, &manifest, 256).unwrap();
    let job_id = started["job_id"].as_str().unwrap().to_string();
    let request = JobRequest {
        caller: &caller,
        owner,
        job_id: &job_id,
        root: "global/box",
    };
    chunk(
        store,
        pm,
        state,
        &request,
        entry_id,
        0,
        &STANDARD.encode(bytes),
    )
    .unwrap();
    apply(store, pm, state, &request, entry_id).unwrap()
}

#[test]
fn foreign_and_manual_sidecar_markers_in_body_are_not_overwritten() {
    let (_root, pm, store, state) = fixture();
    let foreign_path = "global/box/doc.pdf.extracted.md";
    let manual_path = "global/box/notes.pdf.extracted.md";
    let doc_marker = serde_json::to_string("global/box/doc.pdf").unwrap();
    let notes_marker = serde_json::to_string("global/box/notes.pdf").unwrap();
    let foreign = format!(
        "---\nkind: extracted-source\nsource_path: \"global/box/other.pdf\"\nsource_sha256: {}\nextraction_status: indexed\n---\n\n# kept\n\nsource_path: {doc_marker}\nextraction_status: indexed\n",
        "a".repeat(64)
    );
    // Looks generated, but the frontmatter is not a source header. The
    // target marker sits only in the body, which the old body scan accepted.
    let manual = format!(
        "---\nkind: extracted-source\nsource_path: \"global/box/other.pdf\"\nextraction_status: indexed\n---\n\n# kept\n\nsource_path: {notes_marker}\nextraction_status: indexed\n"
    );
    write(&pm, &Caller::Operator, foreign_path, &foreign, Some(ABSENT)).unwrap();
    write(&pm, &Caller::Operator, manual_path, &manual, Some(ABSENT)).unwrap();
    let foreign_before = committed_bytes(&pm, foreign_path);
    let manual_before = committed_bytes(&pm, manual_path);
    let pdf = b"%PDF-1.4\nforeign\n";
    let doc = transfer_blob(&store, &pm, &state, "doc.pdf", "doc", pdf, ABSENT);
    let notes = transfer_blob(&store, &pm, &state, "notes.pdf", "notes", pdf, ABSENT);
    assert_eq!(doc["outcome"], "applied", "{doc}");
    assert_eq!(notes["outcome"], "applied", "{notes}");
    assert_eq!(doc["extraction"], "conflict", "{doc}");
    assert_eq!(notes["extraction"], "conflict", "{notes}");
    assert_eq!(committed_bytes(&pm, foreign_path), foreign_before);
    assert_eq!(committed_bytes(&pm, manual_path), manual_before);
    assert_eq!(
        read(&pm, &Caller::Operator, foreign_path).unwrap()["text"].as_str(),
        Some(foreign.as_str())
    );
    assert_eq!(
        read(&pm, &Caller::Operator, manual_path).unwrap()["text"].as_str(),
        Some(manual.as_str())
    );
    assert!(committed_bytes(&pm, "global/box/doc.pdf.blob").is_some());
    assert!(committed_bytes(&pm, "global/box/notes.pdf.blob").is_some());
}

#[test]
fn same_source_old_sha_reimport_updates_generated_sidecar() {
    let (_root, pm, store, state) = fixture();
    let first_bytes = b"%PDF-1.4\nnot-a-real-pdf-v1\n";
    let second_bytes = b"%PDF-1.4\nnot-a-real-pdf-v2\n";
    let first = transfer_blob(
        &store,
        &pm,
        &state,
        "hello.pdf",
        "hello",
        first_bytes,
        ABSENT,
    );
    assert_eq!(first["outcome"], "applied", "{first}");
    assert_eq!(first["extraction"], "failed", "{first}");
    let pointer_rev = read(&pm, &Caller::Operator, "global/box/hello.pdf").unwrap()["rev"]
        .as_str()
        .unwrap()
        .to_string();
    let sidecar = "global/box/hello.pdf.extracted.md";
    let current = read(&pm, &Caller::Operator, sidecar).unwrap();
    assert_eq!(
        generated_extraction_status(
            current["text"].as_str().unwrap(),
            "global/box/hello.pdf",
            &sha256_bytes(first_bytes)
        ),
        Some("failed")
    );
    let old_sha = "b".repeat(64);
    let stale = generated_extraction_page(
        "global/box/hello.pdf",
        &old_sha,
        "indexed",
        "STALE-BODY\nsource_path: \"global/box/other.pdf\"\nextraction_status: failed\n",
    );
    write(
        &pm,
        &Caller::Operator,
        sidecar,
        &stale,
        current["rev"].as_str(),
    )
    .unwrap();
    let body = transfer_blob(
        &store,
        &pm,
        &state,
        "hello.pdf",
        "hello",
        second_bytes,
        &pointer_rev,
    );
    assert_eq!(body["outcome"], "applied", "{body}");
    assert_eq!(body["extraction"], "failed", "{body}");
    let page = read(&pm, &Caller::Operator, sidecar).unwrap();
    let text = page["text"].as_str().unwrap();
    assert!(!text.contains("STALE-BODY"), "{text}");
    assert_eq!(
        generated_extraction_status(text, "global/box/hello.pdf", &sha256_bytes(second_bytes)),
        Some("failed")
    );
    assert_eq!(
        committed_bytes(&pm, sidecar).as_deref(),
        Some(text.as_bytes())
    );
    let blobs = blobs_dir(&vault_dir(&pm).unwrap());
    assert_eq!(
        fs::read(blobs.join(sha256_bytes(first_bytes))).unwrap(),
        first_bytes
    );
    assert_eq!(
        fs::read(blobs.join(sha256_bytes(second_bytes))).unwrap(),
        second_bytes
    );
}

#[test]
fn committed_retry_receipt_uses_proved_revision_after_head_advances() {
    let (_root, pm, store, _state) = fixture();
    let path = "global/box/note.txt";
    let expected = b"committed expected source";
    let first = write(
        &pm,
        &Caller::Operator,
        path,
        std::str::from_utf8(expected).unwrap(),
        Some(ABSENT),
    )
    .unwrap();
    let manifest = text_manifest("note.txt", expected, ABSENT);
    let started = begin(
        &store,
        &pm,
        &Caller::Operator,
        "revision-proof",
        None,
        &manifest,
        128,
    )
    .unwrap();
    let entry = store
        .wiki_transfer_entry(started["job_id"].as_str().unwrap(), "note")
        .unwrap()
        .unwrap();
    let Publication::Committed(proved_rev) = publication(&pm, &Caller::Operator, &entry).unwrap()
    else {
        panic!("the expected source was committed");
    };
    let newer = write(
        &pm,
        &Caller::Operator,
        path,
        "newer committed source",
        first["rev"].as_str(),
    )
    .unwrap();
    let head = head_commit(&pm);
    let receipt = reconcile_match(&pm, &Caller::Operator, &entry, proved_rev).unwrap();
    assert_eq!(receipt.rev.as_deref(), first["rev"].as_str());
    assert_ne!(receipt.rev.as_deref(), newer["rev"].as_str());
    assert_eq!(
        receipt.source_hash.as_deref(),
        Some(sha256_bytes(expected).as_str())
    );
    assert_eq!(head_commit(&pm), head);
    assert_eq!(
        read(&pm, &Caller::Operator, path).unwrap()["text"],
        "newer committed source"
    );
}

#[test]
fn lagged_pdf_extraction_does_not_replace_newer_source_sidecar() {
    let (_root, pm, store, state) = fixture();
    let path = "global/box/lagged.pdf";
    let first = b"%PDF-1.4\ninvalid older source\n";
    let second = b"%PDF-1.4\ninvalid newer source\n";
    transfer_blob(&store, &pm, &state, "lagged.pdf", "older", first, ABSENT);
    let prior = read(&pm, &Caller::Operator, path).unwrap();
    transfer_blob(
        &store,
        &pm,
        &state,
        "lagged.pdf",
        "newer",
        second,
        prior["rev"].as_str().unwrap(),
    );
    let sidecar = "global/box/lagged.pdf.extracted.md";
    let before = read(&pm, &Caller::Operator, sidecar).unwrap();
    let head = head_commit(&pm);
    let lagged = ingest::pdf(&pm, &Caller::Operator, path, &sha256_bytes(first)).unwrap();
    assert_eq!(lagged["status"], "conflict");
    assert_eq!(read(&pm, &Caller::Operator, sidecar).unwrap(), before);
    assert_eq!(head_commit(&pm), head);
    assert_eq!(
        read(&pm, &Caller::Operator, path).unwrap()["sha256"].as_str(),
        Some(sha256_bytes(second).as_str())
    );
}

#[test]
fn unresolved_text_does_not_republish_after_residue_disappears() {
    let (_root, pm, store, state) = fixture();
    let bytes = b"hello";
    let manifest = text_manifest("note.txt", bytes, ABSENT);
    let caller = Caller::Operator;
    let owner = "transfer-reconcile";
    let started = begin(&store, &pm, &caller, owner, None, &manifest, 128).unwrap();
    let job_id = started["job_id"].as_str().unwrap().to_string();
    let request = JobRequest {
        caller: &caller,
        owner,
        job_id: &job_id,
        root: "global/box",
    };
    chunk(
        &store,
        &pm,
        &state,
        &request,
        "note",
        0,
        &STANDARD.encode(bytes),
    )
    .unwrap();
    let dest = vault_dir(&pm).unwrap().join("global/box/note.txt");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    fs::write(&dest, bytes).unwrap();
    let body = apply(&store, &pm, &state, &request, "note").unwrap();
    assert_eq!(body["outcome"], "unresolved", "{body}");
    fs::remove_file(&dest).unwrap();
    let head = head_commit(&pm);
    let retry = apply(&store, &pm, &state, &request, "note").unwrap();
    assert_eq!(retry["outcome"], "unresolved", "{retry}");
    assert_eq!(head_commit(&pm), head);
    assert!(!dest.exists());
    assert!(stage_path(&state, &job_id, "note").is_file());
    assert!(committed_bytes(&pm, "global/box/note.txt").is_none());
    assert!(finish(&store, &pm, &state, &request).is_err());
    assert_eq!(
        store
            .wiki_transfer_entry(&job_id, "note")
            .unwrap()
            .unwrap()
            .outcome,
        "unresolved"
    );

    write(
        &pm,
        &caller,
        "global/box/note.txt",
        std::str::from_utf8(bytes).unwrap(),
        Some(ABSENT),
    )
    .unwrap();
    let committed = head_commit(&pm);
    let skipped = apply(&store, &pm, &state, &request, "note").unwrap();
    assert_eq!(skipped["outcome"], "skipped", "{skipped}");
    assert_eq!(head_commit(&pm), committed);
    assert!(!stage_path(&state, &job_id, "note").exists());
}

#[test]
fn fenced_publication_attempt_is_not_replayed() {
    let (_root, pm, store, state) = fixture();
    let bytes = b"fenced";
    let manifest = text_manifest("note.txt", bytes, ABSENT);
    let caller = Caller::Operator;
    let owner = "transfer-reconcile";
    let started = begin(&store, &pm, &caller, owner, None, &manifest, 128).unwrap();
    let job_id = started["job_id"].as_str().unwrap().to_string();
    let request = JobRequest {
        caller: &caller,
        owner,
        job_id: &job_id,
        root: "global/box",
    };
    chunk(
        &store,
        &pm,
        &state,
        &request,
        "note",
        0,
        &STANDARD.encode(bytes),
    )
    .unwrap();
    let entry = store.wiki_transfer_entry(&job_id, "note").unwrap().unwrap();
    super::note_attempt(&store, &job_id, &entry).unwrap();
    let head = head_commit(&pm);
    let body = apply(&store, &pm, &state, &request, "note").unwrap();
    assert_eq!(body["outcome"], "unresolved", "{body}");
    assert_eq!(head_commit(&pm), head);
    let dest = vault_dir(&pm).unwrap().join("global/box/note.txt");
    assert!(!dest.exists());
    assert!(stage_path(&state, &job_id, "note").is_file());
    assert!(committed_bytes(&pm, "global/box/note.txt").is_none());
    assert_eq!(
        store
            .wiki_transfer_entry(&job_id, "note")
            .unwrap()
            .unwrap()
            .outcome,
        "unresolved"
    );
    assert!(finish(&store, &pm, &state, &request).is_err());
}

#[test]
fn unresolved_directory_does_not_mkdir_after_residue_disappears() {
    let (_root, pm, store, state) = fixture();
    let manifest = Manifest {
        version: 1,
        source_id: "src".into(),
        root: "global/box".into(),
        entries: vec![ManifestEntry {
            id: "nested".into(),
            path: "nested".into(),
            kind: "dir".into(),
            size: 0,
            sha256: None,
            if_rev: ABSENT.into(),
        }],
    };
    let caller = Caller::Operator;
    let owner = "transfer-reconcile";
    let started = begin(&store, &pm, &caller, owner, None, &manifest, 128).unwrap();
    let job_id = started["job_id"].as_str().unwrap().to_string();
    let request = JobRequest {
        caller: &caller,
        owner,
        job_id: &job_id,
        root: "global/box",
    };
    let dir = vault_dir(&pm).unwrap().join("global/box/nested");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(".gitkeep"), b"").unwrap();
    let head = head_commit(&pm);
    let body = apply(&store, &pm, &state, &request, "nested").unwrap();
    assert_eq!(body["outcome"], "unresolved", "{body}");
    assert_eq!(head_commit(&pm), head);
    fs::remove_dir_all(&dir).unwrap();
    let retry = apply(&store, &pm, &state, &request, "nested").unwrap();
    assert_eq!(retry["outcome"], "unresolved", "{retry}");
    assert_eq!(head_commit(&pm), head);
    assert!(!dir.exists());
    assert!(committed_bytes(&pm, "global/box/nested/.gitkeep").is_none());

    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(".gitkeep"), b"").unwrap();
    commit_paths(&pm, &[&tracker_rel(&pm, "global/box/nested/.gitkeep")]);
    let committed = head_commit(&pm);
    let skipped = apply(&store, &pm, &state, &request, "nested").unwrap();
    assert_eq!(skipped["outcome"], "skipped", "{skipped}");
    assert_eq!(head_commit(&pm), committed);
    assert!(committed_bytes(&pm, "global/box/nested/.gitkeep").is_some());
}

fn empty_manifest(root: &str) -> Manifest {
    Manifest {
        version: 1,
        source_id: "src".into(),
        root: root.into(),
        entries: vec![],
    }
}

#[test]
fn uncommitted_empty_root_stays_open_until_committed_proof() {
    let (_root, pm, store, state) = fixture();
    let caller = Caller::Operator;
    let owner = "transfer-reconcile";
    let manifest = empty_manifest("global/empty");
    let started = begin(&store, &pm, &caller, owner, None, &manifest, 64).unwrap();
    let job_id = started["job_id"].as_str().unwrap().to_string();
    let request = JobRequest {
        caller: &caller,
        owner,
        job_id: &job_id,
        root: "global/empty",
    };
    let dir = vault_dir(&pm).unwrap().join("global/empty");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(".gitkeep"), b"").unwrap();
    let head = head_commit(&pm);
    assert!(finish(&store, &pm, &state, &request).is_err());
    assert_eq!(head_commit(&pm), head);
    assert!(committed_bytes(&pm, "global/empty/.gitkeep").is_none());
    let fenced = store.wiki_transfer_job(&job_id).unwrap().unwrap();
    assert_eq!(fenced.state, "open");
    assert_eq!(fenced.root_attempt, super::ROOT_UNRESOLVED);

    fs::remove_dir_all(&dir).unwrap();
    assert!(finish(&store, &pm, &state, &request).is_err());
    assert_eq!(head_commit(&pm), head);
    assert!(!dir.exists());
    assert_eq!(
        store
            .wiki_transfer_job(&job_id)
            .unwrap()
            .unwrap()
            .root_attempt,
        super::ROOT_UNRESOLVED
    );

    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(".gitkeep"), b"").unwrap();
    commit_paths(&pm, &[&tracker_rel(&pm, "global/empty/.gitkeep")]);
    let committed = head_commit(&pm);
    let (body, _) = finish(&store, &pm, &state, &request).unwrap();
    assert_eq!(body["state"], "complete", "{body}");
    assert_eq!(body["index"], "covered", "{body}");
    assert_eq!(head_commit(&pm), committed);
    assert!(super::committed_dir(&pm, "global/empty").unwrap());
    assert_eq!(
        store
            .wiki_transfer_job(&job_id)
            .unwrap()
            .unwrap()
            .root_attempt,
        super::ROOT_PROVED
    );
}

#[test]
fn fenced_empty_root_attempt_does_not_mkdir() {
    let (_root, pm, store, state) = fixture();
    let caller = Caller::Operator;
    let owner = "transfer-reconcile";
    let manifest = empty_manifest("global/missing-root");
    let started = begin(&store, &pm, &caller, owner, None, &manifest, 64).unwrap();
    let job_id = started["job_id"].as_str().unwrap().to_string();
    let request = JobRequest {
        caller: &caller,
        owner,
        job_id: &job_id,
        root: "global/missing-root",
    };
    store
        .wiki_transfer_note_root_attempt(&job_id, super::ROOT_UNRESOLVED)
        .unwrap();
    let head = head_commit(&pm);
    let dir = vault_dir(&pm).unwrap().join("global/missing-root");
    assert!(finish(&store, &pm, &state, &request).is_err());
    assert_eq!(head_commit(&pm), head);
    assert!(!dir.exists());
    assert!(!super::committed_dir(&pm, "global/missing-root").unwrap());
    let job = store.wiki_transfer_job(&job_id).unwrap().unwrap();
    assert_eq!(job.state, "open");
    assert_eq!(job.root_attempt, super::ROOT_UNRESOLVED);
}

#[test]
fn absent_empty_root_is_committed_once() {
    let (_root, pm, store, state) = fixture();
    let caller = Caller::Operator;
    let owner = "transfer-reconcile";
    let manifest = empty_manifest("global/fresh-empty");
    let started = begin(&store, &pm, &caller, owner, None, &manifest, 64).unwrap();
    let job_id = started["job_id"].as_str().unwrap().to_string();
    let request = JobRequest {
        caller: &caller,
        owner,
        job_id: &job_id,
        root: "global/fresh-empty",
    };
    let before = head_commit(&pm);
    let (body, _) = finish(&store, &pm, &state, &request).unwrap();
    assert_eq!(body["state"], "complete", "{body}");
    assert_eq!(body["index"], "covered", "{body}");
    assert_ne!(head_commit(&pm), before);
    assert!(super::committed_dir(&pm, "global/fresh-empty").unwrap());
    assert_eq!(
        store
            .wiki_transfer_job(&job_id)
            .unwrap()
            .unwrap()
            .root_attempt,
        super::ROOT_PROVED
    );
    let committed = head_commit(&pm);
    let (retry, _) = finish(&store, &pm, &state, &request).unwrap();
    assert_eq!(retry["state"], "complete", "{retry}");
    assert_eq!(head_commit(&pm), committed);
    super::super::rm(&pm, &caller, request.root).unwrap();
    let removed = head_commit(&pm);
    let stale = status(&store, &pm, &state, &request, 0, STATUS_PAGE_MAX).unwrap();
    assert_eq!(stale["state"], "complete", "{stale}");
    assert_eq!(stale["index"], "superseded", "{stale}");
    assert!(read(&pm, &caller, request.root).is_err());
    assert_eq!(head_commit(&pm), removed, "status recreated a removed root");
}

#[test]
fn nonsuffix_pdf_failed_extraction_is_not_covered() {
    let (_root, pm, store, state) = fixture();
    let bytes = b"%PDF-1.4\nmalformed synthetic source\n";
    let cases = [
        ("report.bin", "failed", true),
        ("report.dat", "failed", false),
        ("scanfile", "empty", false),
    ];
    for (name, status, fresh) in cases {
        let hash = sha256_bytes(bytes);
        let full = format!("global/box/{name}");
        let caller = Caller::Operator;
        let sidecar = format!("{full}.extracted.md");
        let page = generated_extraction_page(&full, &hash, status, "synthetic scan");
        let if_rev = if fresh {
            write(&pm, &caller, &sidecar, &page, Some(ABSENT)).unwrap();
            ABSENT.to_string()
        } else {
            let tmp = state.join(UPLOAD_DIR).join(format!("upload-{name}"));
            fs::create_dir_all(tmp.parent().unwrap()).unwrap();
            fs::write(&tmp, bytes).unwrap();
            let wrote =
                put_blob(&pm, &state, &caller, &full, &tmp, Some(&hash), Some(ABSENT)).unwrap();
            assert_eq!(wrote["mime"], "application/pdf", "{name}");
            write(&pm, &caller, &sidecar, &page, Some(ABSENT)).unwrap();
            wrote["rev"].as_str().unwrap().to_string()
        };
        let manifest = Manifest {
            version: 1,
            source_id: "src".into(),
            root: "global/box".into(),
            entries: vec![ManifestEntry {
                id: "file".into(),
                path: name.into(),
                kind: "blob".into(),
                size: bytes.len() as u64,
                sha256: Some(hash.clone()),
                if_rev: if_rev.clone(),
            }],
        };
        let started = begin(
            &store,
            &pm,
            &caller,
            "transfer-reconcile",
            None,
            &manifest,
            256,
        )
        .unwrap();
        let job_id = started["job_id"].as_str().unwrap().to_string();
        let request = JobRequest {
            caller: &caller,
            owner: "transfer-reconcile",
            job_id: &job_id,
            root: "global/box",
        };
        chunk(
            &store,
            &pm,
            &state,
            &request,
            "file",
            0,
            &STANDARD.encode(bytes),
        )
        .unwrap();
        let before = committed_bytes(&pm, &sidecar);
        let head = head_commit(&pm);
        let body = apply(&store, &pm, &state, &request, "file").unwrap();
        assert_eq!(body["extraction"], status, "{name} {body}");
        assert_ne!(body["extraction"], "not_applicable", "{name}");
        let pointer = read(&pm, &caller, &full).unwrap();
        assert_eq!(pointer["mime"], "application/pdf", "{name} {pointer}");
        assert_eq!(committed_bytes(&pm, &sidecar), before, "{name}");
        if !fresh {
            assert_eq!(body["outcome"], "skipped", "{name} {body}");
            assert_eq!(head_commit(&pm), head, "{name}");
        } else {
            assert_eq!(body["outcome"], "applied", "{name} {body}");
        }
        let (finished, _) = finish(&store, &pm, &state, &request).unwrap();
        assert_eq!(finished["state"], "complete", "{name} {finished}");
        assert_eq!(finished["index"], "pending", "{name} {finished}");
        assert_ne!(finished["index"], "covered", "{name}");
    }
}
