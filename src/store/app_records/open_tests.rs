use super::*;

fn sqlite_failure(code: std::os::raw::c_int) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), None)
}

#[test]
fn cad780_open_classifies_contention_by_code_not_text() {
    // SQLITE_BUSY (5) and SQLITE_LOCKED (6) — including extended
    // BUSY_SNAPSHOT and LOCKED_SHAREDCACHE variants — are
    // contention whatever their message says.
    for code in [5, 6, 5 | (2 << 8), 6 | (3 << 8)] {
        assert!(
            is_contention(&sqlite_failure(code)),
            "code {code} not classified as contention"
        );
    }
    // Generic failures, constraint violations and corrupt-page
    // reports are never contention.
    for code in [1, 8, 11, 19] {
        assert!(
            !is_contention(&sqlite_failure(code)),
            "code {code} misclassified as contention"
        );
    }
    assert!(!is_contention(&rusqlite::Error::QueryReturnedNoRows));
    // Exactly the three retry signals are transient; genuine
    // refusals fail closed on the first attempt.
    for signal in [
        "record file initialization diverged",
        "record file initialization in progress",
        "record file is busy",
    ] {
        assert!(
            is_transient_open_error(&Error::internal(signal)),
            "{signal} must retry"
        );
    }
    for refusal in [
        "record file is corrupt or foreign; restore the installation backup or remove the file after inspection",
        "record file schema is unsupported; restore the installation backup or remove the file after inspection",
        "record file identity differs from the installation; restore the installation backup or remove the file after inspection",
        "record file unavailable",
    ] {
        assert!(
            !is_transient_open_error(&Error::internal(refusal)),
            "{refusal} must refuse at once"
        );
    }
    // The contention map preserves the existing refusal for
    // non-contention errors and substitutes the retry signal.
    let busy = busy_or(
        &sqlite_failure(5),
        Error::rejected("record file is corrupt or foreign"),
    );
    assert!(is_transient_open_error(&busy));
    let corrupt = busy_or(
        &sqlite_failure(11),
        Error::rejected("record file is corrupt or foreign"),
    );
    assert!(!is_transient_open_error(&corrupt));
}

#[test]
fn cad780_open_classifies_lost_init_by_extended_code() {
    // The real race, pinned live: a duplicate install_id insert
    // against the exact identity schema reports PRIMARYKEY.
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE record_identity(install_id TEXT PRIMARY KEY, created REAL NOT NULL);
         INSERT INTO record_identity(install_id, created) VALUES('install-a', 0.0);",
    )
    .unwrap();
    let raced = conn
        .execute(
            "INSERT INTO record_identity(install_id, created) VALUES('install-a', 0.0)",
            [],
        )
        .unwrap_err();
    assert_eq!(
        raced.sqlite_error().map(|detail| detail.extended_code),
        Some(rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY)
    );
    assert!(is_lost_init(&raced));
    // Sibling constraint codes are not a lost init race —
    // including UNIQUE, which this schema never emits here.
    for code in [
        rusqlite::ffi::SQLITE_CONSTRAINT,
        rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE,
        rusqlite::ffi::SQLITE_CONSTRAINT_NOTNULL,
    ] {
        assert!(
            !is_lost_init(&sqlite_failure(code)),
            "code {code} misclassified as a lost init race"
        );
    }
    // A message that merely mentions uniqueness with a generic
    // code must not route to the init-race retry.
    let decoy = rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(1),
        Some("UNIQUE constraint failed: record_identity.install_id".to_string()),
    );
    assert!(!is_lost_init(&decoy));
}
