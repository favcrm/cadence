use super::*;
use std::path::PathBuf;
use tempfile::TempDir;

fn store() -> (TempDir, Store) {
    let dir = TempDir::new().unwrap();
    let s = Store::open(&dir.path().join("t.sqlite3")).unwrap();
    (dir, s)
}

#[cfg(unix)]
#[test]
fn concurrent_first_gitignore_writes_all_succeed() {
    let dir = TempDir::new().unwrap();
    let dir_fd = crate::fd_fs::DirFd::open_nofollow(dir.path()).unwrap();
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| ensure_custody_gitignore(&dir_fd)))
            .collect();
        for worker in workers {
            worker.join().unwrap().unwrap();
        }
    });
    assert_eq!(
        std::fs::read(dir.path().join(".gitignore")).unwrap(),
        b"*\n"
    );
}

fn stage(state_dir: &Path, bytes: &[u8]) -> PathBuf {
    let dir = state_dir.join(crate::wiki::UPLOAD_DIR);
    std::fs::create_dir_all(&dir).unwrap();
    let tmp = dir.join(format!("upload-{}", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, bytes).unwrap();
    tmp
}

fn workspace(state_dir: &Path) -> PathBuf {
    let ws = state_dir.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    ws
}

fn put_as(s: &Store, dir: &Path, tmp: &Path, name: &str, scope: &str) -> Result<ChatFile> {
    s.chat_file_put_in_workspace(
        ChatFileStorageRoots {
            state_dir: dir,
            workspace_dir: &workspace(dir),
        },
        tmp,
        name,
        scope,
        "",
        "operator",
    )
}

fn put(s: &Store, dir: &Path, bytes: &[u8], name: &str) -> Result<ChatFile> {
    put_as(s, dir, &stage(dir, bytes), name, CHAT_FILE_SCOPE_HOME)
}

fn read(s: &Store, dir: &Path, file: &ChatFile) -> Result<Value> {
    s.chat_file_read_row_in_workspace(&workspace(dir), file)
}

#[test]
fn put_retains_text_and_read_returns_it() {
    let (dir, s) = store();
    let f = put(&s, dir.path(), b"hello world", "notes.txt").unwrap();
    assert!(valid_id(&f.id));
    assert_eq!(f.mime, "text/plain");
    let out = read(&s, dir.path(), &f).unwrap();
    assert_eq!(out["text"], json!("hello world"));
    assert_eq!(out["extractable"], json!(true));
}

#[test]
fn put_is_idempotent_in_one_scope() {
    let (dir, s) = store();
    let a = put(&s, dir.path(), b"same", "a.txt").unwrap();
    let b = put(&s, dir.path(), b"same", "b.txt").unwrap();
    assert_eq!(a.id, b.id, "same bytes same scope dedupe to one row");
    let other = ChatFile::app_scope("inst-1", "conv-1").unwrap();
    let c = put_as(&s, dir.path(), &stage(dir.path(), b"same"), "a.txt", &other).unwrap();
    assert_ne!(a.id, c.id, "a different scope is a different row");
}

#[test]
fn refuses_bad_magic_and_unknown_binary() {
    let (dir, s) = store();
    let refused =
        |bytes: &[u8], name: &str| put(&s, dir.path(), bytes, name).unwrap_err().to_string();
    // A .pdf whose bytes are not a PDF refuses: a name is not a kind.
    assert!(refused(b"hello", "fake.pdf").contains("sniff"));
    // A .png whose bytes are a ZIP magic refuses on the sniff.
    assert!(refused(b"PK\x03\x04rest", "a.png").contains("sniff"));
    // SVG bytes mislabelled as text refuse on the sniff.
    assert!(refused(b"<svg></svg>", "x.txt").contains("sniff"));
    // Unsigned binary bytes have no attachable kind.
    assert!(refused(b"MZ", "a.exe").contains("not an attachable kind"));
    // With no extension prefilter the bytes decide: plain UTF-8 is
    // ordinary text even under an unrecognised name.
    assert_eq!(
        put(&s, dir.path(), b"plain notes", "NOTES").unwrap().mime,
        "text/plain"
    );
}

/// A minimal, well-formed one-page PDF whose only text is `text`. Built
/// here rather than embedded as a fixture, so the test exercises the real
/// converter against a real document instead of asserting that a blob
/// happens to pass.
fn minimal_pdf(text: &str) -> Vec<u8> {
    let content = format!("BT /F1 24 Tf 20 100 Td ({text}) Tj ET\n");
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>".to_string(),
        format!("<</Length {}>>\nstream\n{content}endstream", content.len()),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_string(),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::with_capacity(objects.len());
    for (index, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", index + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// The PDF path end to end: a real document uploads, and reading it back
/// returns the text the converter recovered — not a metadata-only row.
#[test]
fn a_real_pdf_uploads_and_reads_back_its_text() {
    let (dir, s) = store();
    let file = put(&s, dir.path(), &minimal_pdf("Invoice 42"), "invoice.pdf").unwrap();
    assert_eq!(file.mime, "application/pdf");
    let out = read(&s, dir.path(), &file).unwrap();
    assert_eq!(
        out["text"].as_str().unwrap_or_default().trim(),
        "Invoice 42"
    );
    assert_eq!(out["extractable"], json!(true));
}

/// A host without the converter says so and names the remedy; it must not
/// read as a fault in the user's file.
#[test]
fn a_missing_pdftotext_is_reported_as_missing_not_as_a_bad_pdf() {
    let err = pdf_attachment_text(
        "cadence-no-such-pdftotext",
        "invoice.pdf",
        &minimal_pdf("Invoice 42"),
    )
    .unwrap_err()
    .to_string();
    assert!(
        err.contains("`cadence-no-such-pdftotext` is not installed"),
        "{err}"
    );
    assert!(err.contains("poppler-utils"), "{err}");
    assert!(!err.contains("could not be read"), "{err}");
    assert!(!err.contains("corrupt"), "{err}");
}

/// A PDF whose bytes are a PDF but which no converter can read is refused
/// at upload, so it never becomes an attachment the assistant cannot read.
#[test]
fn pdf_is_read_only_when_its_text_extracts() {
    let (dir, s) = store();
    let err = put(
        &s,
        dir.path(),
        b"%PDF-1.4\nnot a real document",
        "broken.pdf",
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("corrupt, encrypted"), "{err}");
}

/// The structured text kinds are retained as text and read back verbatim.
#[test]
fn structured_text_kinds_are_readable() {
    let (dir, s) = store();
    let cases: [(&str, &[u8], &str); 6] = [
        ("data.json", br#"{"total":42}"#, "application/json"),
        (
            "data.jsonl",
            b"{\"a\":1}\n{\"b\":2}\n",
            "application/x-ndjson",
        ),
        ("conf.yaml", b"total: 100\n", "application/yaml"),
        ("conf.yml", b"total: 100\n", "application/yaml"),
        ("rows.tsv", b"a\tb\n1\t2\n", "text/tab-separated-values"),
        ("feed.xml", b"<rss><item>x</item></rss>", "application/xml"),
    ];
    for (name, bytes, mime) in cases {
        let file = put(&s, dir.path(), bytes, name).unwrap();
        assert_eq!(file.mime, mime, "{name}");
        let out = read(&s, dir.path(), &file).unwrap();
        assert_eq!(out["text"], json!(String::from_utf8_lossy(bytes)), "{name}");
    }
}

#[test]
fn refuses_oversize_and_empty() {
    let (dir, s) = store();
    let big = vec![b'x'; (CHAT_FILE_MAX_BYTES + 1) as usize];
    let err = put(&s, dir.path(), &big, "big.txt")
        .unwrap_err()
        .to_string();
    assert!(err.contains("cap"), "{err}");
    let err = put(&s, dir.path(), b"", "e.txt").unwrap_err().to_string();
    assert!(err.contains("empty"), "{err}");
}

#[test]
fn refuses_tmp_outside_staging() {
    let (dir, s) = store();
    let elsewhere = dir.path().join("elsewhere.txt");
    std::fs::write(&elsewhere, b"hi").unwrap();
    let err = put_as(&s, dir.path(), &elsewhere, "e.txt", CHAT_FILE_SCOPE_HOME)
        .unwrap_err()
        .to_string();
    assert!(err.contains("directly under"), "{err}");
}

#[test]
fn altered_blob_refuses_and_missing_blob_does_not_fall_back() {
    let (dir, s) = store();
    let f = put(&s, dir.path(), b"data", "d.txt").unwrap();
    let blob = workspace(dir.path())
        .join(".cadence")
        .join(CHAT_FILES_DIR)
        .join(&f.sha256);
    // Corrupt the blob after landing.
    std::fs::write(&blob, b"tampered").unwrap();
    let err = read(&s, dir.path(), &f).unwrap_err().to_string();
    assert!(err.contains("digest"), "{err}");
    // A state-dir copy is never consulted: removing the workspace blob
    // refuses even with the right bytes sitting in `<state>/chat-files`.
    std::fs::remove_file(&blob).unwrap();
    let legacy = dir.path().join(CHAT_FILES_DIR);
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(legacy.join(&f.sha256), b"data").unwrap();
    let err = read(&s, dir.path(), &f).unwrap_err().to_string();
    assert!(err.contains("missing"), "{err}");
}

#[test]
fn csv_and_markdown_are_text_kinds() {
    let (dir, s) = store();
    let csv = put(&s, dir.path(), b"a,b\n1,2", "ROWS.CSV").unwrap();
    assert_eq!(csv.mime, "text/csv");
    let md = put(&s, dir.path(), b"# hi", "n.md").unwrap();
    assert_eq!(md.mime, "text/markdown");
    let out = read(&s, dir.path(), &csv).unwrap();
    assert_eq!(out["text"], json!("a,b\n1,2"));
}

/// The Home operator read goes straight from the digest check to
/// `read_projection`, never through the readiness helper. The kind proof
/// therefore has to live in the projection too, or a row whose label and
/// bytes disagree would be served as text on that one path.
#[test]
fn a_row_whose_label_disagrees_with_its_bytes_is_refused_on_read() {
    let bytes = b"%PDF-1.4\n".to_vec();
    let file = ChatFile {
        id: format!("chf-{}", "a".repeat(32)),
        sha256: sha256_hex(&bytes),
        size: bytes.len() as u64,
        mime: "application/json".to_string(),
        name: "payload.json".to_string(),
        scope: CHAT_FILE_SCOPE_HOME.to_string(),
        context_id: String::new(),
        uploader: format!("acu-{}", "b".repeat(32)),
        user_id: None,
        thread_id: None,
        location_version: None,
        created: 0.0,
    };
    let err = file.read_projection(bytes).unwrap_err().to_string();
    assert!(err.contains("do not match its declared kind"), "{err}");
}

#[test]
fn names_are_sanitized() {
    let (dir, s) = store();
    let f = put(&s, dir.path(), b"x", "../evil/\u{1}\u{2}name.txt").unwrap();
    assert_eq!(f.name, "name.txt");
}

/// A multibyte character straddling byte 8192 is valid UTF-8, not
/// binary: the head sniff trims to the boundary. Genuinely invalid
/// bytes in the same place still refuse.
#[test]
fn multibyte_char_across_sniff_window_uploads_invalid_bytes_refuse() {
    let (dir, s) = store();
    let mut ok = vec![b'a'; 8191];
    ok.extend_from_slice("中文\n".as_bytes());
    let f = put(&s, dir.path(), &ok, "names.csv").unwrap();
    let out = read(&s, dir.path(), &f).unwrap();
    assert_eq!(out["text"].as_str().unwrap().len(), ok.len());
    let mut bad = vec![b'a'; 8191];
    bad.extend_from_slice(&[0xff, b'\n']);
    let err = put(&s, dir.path(), &bad, "bad.csv")
        .unwrap_err()
        .to_string();
    assert!(err.contains("sniff"), "{err}");
}

/// The workspace is the tracker's git tree: after an upload the
/// custody paths are git-ignored, so no tracker commit or `git add -A`
/// can pick up customer bytes.
#[test]
fn custody_is_git_ignored_in_the_workspace_repo() {
    let (dir, s) = store();
    let ws = workspace(dir.path());
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(&ws)
            .args(args)
            .output()
            .unwrap()
    };
    assert!(git(&["init", "-q"]).status.success());
    let f = put(&s, dir.path(), b"a,b\n1,2", "rows.csv").unwrap();
    let status = git(&["status", "--porcelain", "--untracked-files=all"]);
    assert!(
        status.stdout.is_empty(),
        "{:?}",
        String::from_utf8_lossy(&status.stdout)
    );
    let blob = format!(".cadence/{CHAT_FILES_DIR}/{}", f.sha256);
    assert!(git(&["check-ignore", "-q", &blob]).status.success());
    // A pre-existing rule that is not exactly `*` is rewritten, and a
    // symlinked `.gitignore` is replaced, never followed.
    let rule = ws.join(".cadence").join(CHAT_FILES_DIR).join(".gitignore");
    let outside = dir.path().join("outside.txt");
    std::fs::write(&outside, b"keep").unwrap();
    std::fs::remove_file(&rule).unwrap();
    std::os::unix::fs::symlink(&outside, &rule).unwrap();
    put(&s, dir.path(), b"c,d\n3,4", "more.csv").unwrap();
    assert_eq!(std::fs::read(&rule).unwrap(), b"*\n");
    assert_eq!(std::fs::read(&outside).unwrap(), b"keep");
    std::fs::write(&rule, b"# nothing\n").unwrap();
    put(&s, dir.path(), b"e,f\n5,6", "again.csv").unwrap();
    assert_eq!(std::fs::read(&rule).unwrap(), b"*\n");
}
