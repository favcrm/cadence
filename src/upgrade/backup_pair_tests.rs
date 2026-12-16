use super::*;

/// The embedded trust anchor is pinned by a recorded digest so a
/// reviewer can re-derive its provenance. That pin is only worth
/// anything if the embedded bytes still hash to it: an edit to
/// `upgrade/trusted_root.jsonl` that does not re-pin the digest
/// would otherwise leave the recorded provenance quietly false.
#[test]
fn the_embedded_trusted_root_snapshot_matches_its_recorded_digest() {
    let digest = format!("{:x}", Sha256::digest(TRUSTED_ROOT_SNAPSHOT.as_bytes()));
    assert_eq!(
        digest, TRUSTED_ROOT_SNAPSHOT_SHA256,
        "the embedded trusted-root snapshot no longer matches its recorded \
         sha256 — re-pin TRUSTED_ROOT_SNAPSHOT_SHA256 in review, never \
         silently"
    );
}

#[test]
fn cad396_a_missing_pre_update_backup_refuses_the_install() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("cadence-pre-update-x.sqlite3");
    let manifest = dir.path().join("cadence-pre-update-x.manifest.json");
    fs::write(&manifest, b"{}").unwrap();
    let backup = json!({"backup": true, "db": db, "manifest": manifest});
    let err = verify_backup_pair(&backup).unwrap_err().to_string();
    assert!(err.contains("missing"), "{err}");
    // Present but not a verified pair: refused too.
    fs::write(&db, b"x").unwrap();
    let err = verify_backup_pair(&backup).unwrap_err().to_string();
    assert!(err.contains("no longer verifies"), "{err}");
    // No store yet: nothing to check.
    verify_backup_pair(&json!({"skipped": "no database"})).unwrap();
}

/// CAD-1455 policy checks, not crypto evidence: `capture_bounded`,
/// `capture_package` and `check_subjects` enforce the file and
/// statement rules the verifier relies on; the actual signature
/// check belongs to the real `gh attestation verify` on production
/// bytes. These fake JSON/policy cases prove only the parsing and
/// bounds, never that a real bundle verifies.
#[test]
fn cad1455_retained_policy_checks_refuse_bad_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let dst = dir.path().join("out");
    // Missing file is refused, not read.
    assert!(capture_bounded(&dir.path().join("missing"), 1024, &dst, "file").is_err());
    // A directory is not a regular file.
    assert!(capture_bounded(dir.path(), 1024, &dst, "file").is_err());
    // Empty and oversized files are refused.
    let empty = dir.path().join("empty");
    fs::write(&empty, b"").unwrap();
    assert!(capture_bounded(&empty, 4, &dst, "file").is_err());
    let big = dir.path().join("big");
    fs::write(&big, b"0123456789").unwrap();
    assert!(capture_bounded(&big, 4, &dst, "file").is_err());
    // A bounded capture succeeds and copies the bytes.
    capture_bounded(&big, 16, &dst, "file").unwrap();
    assert_eq!(fs::read(&dst).unwrap(), b"0123456789");
    // A symlink is refused without following it.
    let target = dir.path().join("real");
    fs::write(&target, b"x").unwrap();
    let link = dir.path().join("link");
    symlink(&target, &link).unwrap();
    assert!(capture_bounded(&link, 16, &dst, "file").is_err());

    // check_subjects: wrong subject name or digest refuses; the
    // certificate's signer digest must be a full sha and identical
    // across entries.
    let entry = |name: &str, digest: &str, signer: &str| {
        json!({"verificationResult": {
            "statement": {"subject": [{"name": name, "digest": {"sha256": digest}}]},
            "signature": {"certificate": {"sourceRepositoryDigest": signer}}
        }})
    };
    let empty_subject = |signer: &str| {
        json!({"verificationResult": {
            "statement": {"subject": []},
            "signature": {"certificate": {"sourceRepositoryDigest": signer}}
        }})
    };
    let sha = "a".repeat(64);
    let signer = "b".repeat(40);
    let good = serde_json::to_vec(&json!([entry("cadence", &sha, &signer)])).unwrap();
    let facts = check_subjects(&good, "cadence", &sha).unwrap();
    assert_eq!(facts.signer_sha, signer);
    assert_eq!(facts.subject_digest, sha);
    // Wrong subject digest is refused.
    let bad = serde_json::to_vec(&json!([entry("cadence", &"c".repeat(64), &signer)])).unwrap();
    assert!(check_subjects(&bad, "cadence", &sha).is_err());
    // Missing signer digest is refused.
    let no_signer = serde_json::to_vec(&json!([entry("cadence", &sha, "")])).unwrap();
    assert!(check_subjects(&no_signer, "cadence", &sha).is_err());
    // An empty subject list refuses, never vacuously accepted.
    let empty = serde_json::to_vec(&json!([empty_subject(&signer)])).unwrap();
    assert!(check_subjects(&empty, "cadence", &sha).is_err());
    // Empty entry list is refused.
    assert!(check_subjects(b"[]", "cadence", &sha).is_err());
}

/// The closed completion receipt parser enforces the same schema
/// discipline; it binds run/source/digest facts, never a live run.
#[test]
fn cad1455_completion_receipt_is_closed() {
    let receipt = json!({
        "schema": 1,
        "promotion_run_id": 7,
        "promotion_run_attempt": 2,
        "promotion_head_sha": "a".repeat(40),
        "receipt_sha256": "b".repeat(64),
        "source_sha": "c".repeat(40),
        "ci_run_id": 11,
        "ci_run_attempt": 3,
        "binary_sha256": "d".repeat(64),
        "source_facts_sha256": "f".repeat(64),
        "manifest_sha256": "0".repeat(64),
        "completion_run_id": 21,
        "completion_run_attempt": 1,
        "completion_head_sha": "e".repeat(40)
    })
    .to_string();
    let parsed = parse_completion_receipt(&receipt).unwrap();
    assert_eq!(parsed.source_sha, "c".repeat(40));
    assert_eq!(parsed.completion_run_id, 21);
    // An extra field is refused by deny_unknown_fields.
    let mut v: Value = serde_json::from_str(&receipt).unwrap();
    v["extra"] = json!(true);
    assert!(parse_completion_receipt(&v.to_string()).is_err());
    // A zero id or malformed sha fails the field check.
    v = serde_json::from_str(&receipt).unwrap();
    v["promotion_run_id"] = json!(0);
    assert!(parse_completion_receipt(&v.to_string()).is_err());
    v = serde_json::from_str(&receipt).unwrap();
    v["binary_sha256"] = json!("zz");
    assert!(parse_completion_receipt(&v.to_string()).is_err());
}

/// The closed source-facts parser enforces the same schema
/// discipline: a nonempty deduplicated full-SHA ancestor list
/// ending at the candidate, plus the publication-time schema.
#[test]
fn cad1455_source_facts_is_closed() {
    let candidate = "a".repeat(40);
    let parent = "b".repeat(40);
    let facts = json!({
        "schema": 1,
        "source_sha": candidate,
        "observed_main_head": "c".repeat(40),
        "ancestors": [parent, candidate],
        "schema_version": 46
    })
    .to_string();
    let parsed = parse_source_facts(&facts).unwrap();
    assert_eq!(parsed.source_sha, candidate);
    assert_eq!(parsed.ancestors.len(), 2);
    assert_eq!(parsed.schema_version, 46);
    let mut v: Value = serde_json::from_str(&facts).unwrap();
    v["extra"] = json!(true);
    assert!(parse_source_facts(&v.to_string()).is_err());
    // The candidate must be the list's tail.
    v = serde_json::from_str(&facts).unwrap();
    v["ancestors"] = json!([candidate, parent]);
    assert!(parse_source_facts(&v.to_string()).is_err());
    // Duplicates refuse.
    v = serde_json::from_str(&facts).unwrap();
    v["ancestors"] = json!([parent, parent, candidate]);
    assert!(parse_source_facts(&v.to_string()).is_err());
    // An empty list and a non-SHA entry refuse.
    v = serde_json::from_str(&facts).unwrap();
    v["ancestors"] = json!([]);
    assert!(parse_source_facts(&v.to_string()).is_err());
    v = serde_json::from_str(&facts).unwrap();
    v["ancestors"] = json!(["zz", candidate]);
    assert!(parse_source_facts(&v.to_string()).is_err());
}

/// The retained candidate parser accepts the closed schema only and
/// does not need a live run; the online parser still requires the
/// promotion run to match.
#[test]
fn cad1455_retained_candidate_needs_no_run_but_is_closed() {
    let receipt = json!({
        "schema": 1,
        "source_sha": "a".repeat(40),
        "ci_run_id": 11,
        "ci_run_attempt": 2,
        "sha256": "b".repeat(64),
        "promotion_run_id": 99,
        "promotion_run_attempt": 1
    })
    .to_string();
    let candidate = parse_retained_candidate(&receipt).unwrap();
    assert_eq!(candidate.source_sha, "a".repeat(40));
    assert_eq!(candidate.promotion_run_id, 99);
    // An extra field is refused by deny_unknown_fields.
    let forged = json!({
        "schema": 1,
        "source_sha": "a".repeat(40),
        "ci_run_id": 11,
        "ci_run_attempt": 2,
        "sha256": "b".repeat(64),
        "promotion_run_id": 99,
        "promotion_run_attempt": 1,
        "extra": true
    })
    .to_string();
    assert!(parse_retained_candidate(&forged).is_err());
    // The online parser still needs the matching promotion run.
    let run = Run {
        id: 99,
        attempt: 1,
        head_sha: "c".repeat(40),
        head_branch: MAIN.into(),
        event: "workflow_dispatch".into(),
        status: "completed".into(),
        conclusion: "success".into(),
    };
    assert!(parse_production_candidate(&receipt, &run).is_ok());
    let wrong = Run { id: 1, ..run };
    assert!(parse_production_candidate(&receipt, &wrong).is_err());
}
