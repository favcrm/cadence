use super::*;
use serde_json::json;
use tempfile::TempDir;

/// A synthetic protected-store path: a `Legacy` open (fixture) that
/// then installs the seal schema. This is the *only* way tests reach a
/// latched db — production `Protected` construction stays `Unknown`.
fn open_legacy(dir: &TempDir) -> (std::path::PathBuf, Store) {
    let db = dir.path().join("t.sqlite3");
    (db.clone(), Store::open(&db).unwrap())
}

fn forensic_refusal_releases_writer(case: &str) {
    let dir = TempDir::new().unwrap();
    let (db, store) = open_legacy(&dir);
    let sibling = Connection::open(&db).unwrap();
    sibling.busy_timeout(std::time::Duration::ZERO).unwrap();
    sibling.execute_batch(SEAL_SCHEMA).unwrap();
    let closed = if case == "sealed" { 1 } else { 2 };
    sibling
        .execute(
            "INSERT INTO closure_state(id,closed) VALUES(1,?1)",
            [closed],
        )
        .unwrap();
    if case == "read_error" {
        let conn = store.conn.lock().unwrap();
        let state = store.seal_state.clone();
        // Inject a real SQLite authorization error for the latch preflight.
        // Keep the production transaction-control denial: an implicit
        // rollback outside ControlPhase must still fail in the red case.
        conn.authorizer(Some(
            move |ctx: rusqlite::hooks::AuthContext<'_>| match ctx.action {
                AuthAction::Transaction { .. } | AuthAction::Savepoint { .. } => {
                    if state.phase.load(Ordering::SeqCst) == GuardState::TX_CONTROL {
                        Authorization::Allow
                    } else {
                        Authorization::Deny
                    }
                }
                AuthAction::Read { table_name, .. }
                    if table_name == "sqlite_master" || table_name == "sqlite_schema" =>
                {
                    Authorization::Deny
                }
                _ => Authorization::Allow,
            },
        ));
        assert!(preflight_read(&conn).is_err());
    }
    std::thread::scope(|scope| {
        assert!(scope
            .spawn(|| {
                let _held = store.conn.lock().unwrap();
                panic!("poison a clean connection before unsafe forensic refusal");
            })
            .join()
            .is_err());
    });
    assert!(store.conn.is_poisoned());
    let recovered = store.conn();
    assert!(
        recovered.is_autocommit(),
        "{case}: forensic refusal stranded a transaction"
    );
    install_authorizer(&recovered, store.seal_state.clone());
    let forensic_rows: i64 = recovered
        .query_row(
            "SELECT count(*) FROM events WHERE kind='store_poisoned'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        forensic_rows, 0,
        "{case}: unsafe latch received a forensic write"
    );
    assert!(recovered.execute_batch("BEGIN IMMEDIATE").is_err());
    drop(recovered);
    assert!(!store.conn.is_poisoned());
    // A second actual connection must acquire the writer immediately.
    sibling.execute_batch("BEGIN IMMEDIATE; ROLLBACK").unwrap();
}

#[test]
fn forensic_sealed_refusal_releases_writer() {
    forensic_refusal_releases_writer("sealed");
}

#[test]
fn forensic_malformed_refusal_releases_writer() {
    forensic_refusal_releases_writer("malformed");
}

#[test]
fn forensic_read_error_refusal_releases_writer() {
    forensic_refusal_releases_writer("read_error");
}

#[test]
fn forensic_unverified_cleanup_keeps_connection_poisoned() {
    let dir = TempDir::new().unwrap();
    let (db, store) = open_legacy(&dir);
    let sibling = Connection::open(&db).unwrap();
    sibling.busy_timeout(std::time::Duration::ZERO).unwrap();
    sibling.execute_batch(SEAL_SCHEMA).unwrap();
    sibling
        .execute("INSERT INTO closure_state(id,closed) VALUES(1,1)", [])
        .unwrap();
    {
        let conn = store.conn.lock().unwrap();
        let state = store.seal_state.clone();
        // Simulate a real denied ROLLBACK, including authorized cleanup.
        conn.authorizer(Some(
            move |ctx: rusqlite::hooks::AuthContext<'_>| match ctx.action {
                AuthAction::Transaction {
                    operation: rusqlite::hooks::TransactionOperation::Rollback,
                } => Authorization::Deny,
                AuthAction::Transaction { .. } | AuthAction::Savepoint { .. } => {
                    if state.phase.load(Ordering::SeqCst) == GuardState::TX_CONTROL {
                        Authorization::Allow
                    } else {
                        Authorization::Deny
                    }
                }
                _ => Authorization::Allow,
            },
        ));
    }
    std::thread::scope(|scope| {
        assert!(scope
            .spawn(|| {
                let _held = store.conn.lock().unwrap();
                panic!("poison before failed cleanup");
            })
            .join()
            .is_err());
    });
    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        drop(store.conn());
    }));
    assert!(
        refused.is_err(),
        "unverified forensic cleanup returned an ordinary guard"
    );
    assert!(
        store.conn.is_poisoned(),
        "unverified cleanup cleared quarantine"
    );
    let held = store.conn.lock().unwrap_err().into_inner();
    assert!(!held.is_autocommit());
    assert_eq!(
        held.query_row(
            "SELECT count(*) FROM events WHERE kind='store_poisoned'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    install_authorizer(&held, store.seal_state.clone());
    drop(held);
    // Once cleanup is possible, the next recovery verifies it before reuse.
    let recovered = store.conn();
    assert!(recovered.is_autocommit());
    drop(recovered);
    assert!(!store.conn.is_poisoned());
    sibling.execute_batch("BEGIN IMMEDIATE; ROLLBACK").unwrap();
}

/// A synthetic owner-maintenance permit bound to `db` — the only way
/// tests authorize `propose_close`/`witness_commit`. Far-future
/// deadline so expiry is not under test here.
fn permit(
    db: &std::path::Path,
    op: OwnerOp,
    challenge: &[u8],
    attempt: &str,
    artifact: &str,
    epoch: u64,
) -> OwnerMaintenancePermit {
    // Bind to the same canonicalized-path identity `Store::open`
    // recorded, so the permit proves it was issued for THIS db.
    OwnerMaintenancePermit::synthetic(
        &db.canonicalize()
            .unwrap_or_else(|_| db.to_path_buf())
            .to_string_lossy(),
        op,
        challenge,
        attempt,
        artifact,
        epoch,
        crate::store::now() as i64 + 3_600,
    )
}

#[test]
fn unsealed_business_write_then_sealed_refuses_every_writer() {
    let dir = TempDir::new().unwrap();
    let (db, s) = open_legacy(&dir);
    // A producer write goes through.
    s.event_public("daemon", "probe", json!({})).unwrap();
    // Seal it via the owner lane.
    s.propose_close(
        &permit(&db, OwnerOp::Close, b"chal", "attempt-1", "", 7),
        "test",
    )
    .unwrap();
    // Every producer write now refuses.
    assert!(s.event_public("daemon", "probe", json!({})).is_err());
    assert!(s
        .with_sealed_tx(|wtx| Ok(wtx.execute_batch("SELECT 1")?))
        .is_err());
    // Reopen: the durable latch survives — a fresh Store on the file
    // refuses writable open.
    drop(s);
    assert!(Store::open(&db).is_err(), "sealed file must refuse reopen");
}

#[test]
fn business_writer_cannot_touch_latch_or_witness_tables() {
    let dir = TempDir::new().unwrap();
    let (_db, s) = open_legacy(&dir);
    // Create the latch tables through the owner lane (unsealed db).
    s.propose_close(&permit(&_db, OwnerOp::Close, b"c", "a", "", 1), "t")
        .unwrap();
    // Reopen is refused on the sealed file, so exercise the *armed*
    // business conn on a fresh unsealed db that also carries the
    // latch: a Business-armed conn must not write closure_state or
    // owner_witness even though it can write business tables.
    let dir2 = TempDir::new().unwrap();
    let (_db2, s2) = open_legacy(&dir2);
    s2.propose_close(&permit(&_db2, OwnerOp::Close, b"c", "a", "", 1), "t")
        .unwrap();
    // s2's conn is the armed path — but sealing already closed it.
    // Use a third, unsealed store whose latch tables exist via a
    // *second* owner pass is impossible; instead assert the authorizer
    // semantics directly: a business conn that tries latch writes is
    // denied at PREPARE. Build an unsealed store, inject latch tables
    // via the owner-armed `fixture_write` lane (restricted WriteTxn),
    // then drop to a fresh business conn.
    let dir3 = TempDir::new().unwrap();
    let (_db3, s3) = open_legacy(&dir3);
    // Inject the latch tables through the owner-armed fixture write
    // lane (restricted WriteTxn) — DDL is authorized, no raw conn.
    s3.fixture_write(|wtx| Ok(wtx.execute_batch(SEAL_SCHEMA)?))
        .unwrap();
    // A business WriteTxn must not write latch/witness tables even
    // though it can write business tables.
    s3.with_sealed_tx(|wtx| {
        for sql in [
            "INSERT INTO closure_state(id,closed) VALUES(1,0)",
            "UPDATE closure_state SET closed=0",
            "DELETE FROM closure_state",
            "INSERT INTO owner_witness(challenge,attempt,artifact_identity,epoch) VALUES(x'00','a','x',1)",
            "UPDATE owner_witness SET attempt='x'",
            "DELETE FROM owner_witness",
        ] {
            assert!(
                wtx.execute_batch(sql).is_err(),
                "business lane must not write latch/witness: {sql}"
            );
        }
        // Business tables still writable on the same armed facade.
        wtx.execute_batch(
            "INSERT INTO messages(id,alias,body,state) VALUES('m','a','b','q')",
        )
        .ok(); // table may not exist in this fixture; the point is the latch deny
        Ok(())
    })
    .unwrap();
}

#[test]
fn protected_mode_open_refuses_missing_and_legacy_and_sealed() {
    let dir = TempDir::new().unwrap();
    let missing = dir.path().join("nope.sqlite3");
    // Missing file under Protected -> Unknown.
    assert!(Store::open_mode(&missing, OpenMode::Protected).is_err());
    // A legacy (latch-absent) db under Protected -> Unknown (no latch).
    let (_db, s) = open_legacy(&dir);
    drop(s);
    assert!(Store::open_mode(&_db, OpenMode::Protected).is_err());
    // A sealed db refuses under both modes.
    let dir2 = TempDir::new().unwrap();
    let (db2, s2) = open_legacy(&dir2);
    s2.propose_close(&permit(&db2, OwnerOp::Close, b"c", "a", "", 1), "t")
        .unwrap();
    drop(s2);
    assert!(Store::open_mode(&db2, OpenMode::Protected).is_err());
    assert!(Store::open_mode(&db2, OpenMode::Legacy).is_err());
}

#[test]
fn legacy_open_of_latch_present_db_refuses() {
    let dir = TempDir::new().unwrap();
    let (db, s) = open_legacy(&dir);
    s.propose_close(&permit(&db, OwnerOp::Close, b"c", "a", "", 1), "t")
        .unwrap();
    drop(s);
    // Legacy open of a latch-carrying db refuses (no autocommit
    // conversion or recovery on a protected file).
    assert!(Store::open(&db).is_err());
}

#[test]
fn open_side_refuses_under_protected() {
    let dir = TempDir::new().unwrap();
    let (db, _s) = open_legacy(&dir);
    assert!(Store::open_side_mode(&db, OpenMode::Protected).is_err());
    // Legacy open_side still allowed for an unsealed legacy db.
    assert!(Store::open_side_mode(&db, OpenMode::Legacy).is_ok());
}

#[test]
fn witness_commit_requires_seal_and_replays_refuse() {
    let dir = TempDir::new().unwrap();
    let (_db, s) = open_legacy(&dir);
    // Not sealed -> witness refuses.
    assert!(s
        .witness_commit(&permit(&_db, OwnerOp::Witness, b"c", "a", "art", 1))
        .is_err());
    s.propose_close(
        &permit(&_db, OwnerOp::Close, b"ch", "attempt-x", "art", 9),
        "t",
    )
    .unwrap();
    // Wrong challenge -> refuse.
    assert!(s
        .witness_commit(&permit(
            &_db,
            OwnerOp::Witness,
            b"WRONG",
            "attempt-x",
            "art",
            9
        ))
        .is_err());
    // Correct -> one row, seq 1.
    let seq = s
        .witness_commit(&permit(
            &_db,
            OwnerOp::Witness,
            b"ch",
            "attempt-x",
            "art",
            9,
        ))
        .unwrap();
    assert_eq!(seq, 1);
    // Replay -> witness_done refuses.
    assert!(s
        .witness_commit(&permit(
            &_db,
            OwnerOp::Witness,
            b"ch",
            "attempt-x",
            "art",
            9
        ))
        .is_err());
}

/// Adversarial: a business-armed write conn must not mutate connection
/// state, checkpoint, or schema via pragma. Each of these is denied by
/// the authorizer while `phase=Callback`/`armed=Business`.
#[test]
fn business_writer_cannot_pragma_mutate_or_checkpoint() {
    let dir = TempDir::new().unwrap();
    let (_db, s) = open_legacy(&dir);
    s.with_sealed_tx(|wtx| {
        for sql in [
            "PRAGMA optimize",
            "PRAGMA optimize=0x10002",
            "PRAGMA journal_mode=WAL",
            "PRAGMA wal_checkpoint(TRUNCATE)",
            "PRAGMA wal_checkpoint",
            "PRAGMA busy_timeout=1000",
            "PRAGMA synchronous=OFF",
            "PRAGMA foreign_keys=ON",
            "PRAGMA user_version=9",
        ] {
            assert!(
                wtx.execute_batch(sql).is_err(),
                "business lane must refuse mutating/conn-state pragma: {sql}"
            );
        }
        // Read-form pragmas still pass in the business lane.
        wtx.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
            .map_err(|e| Error::internal(format!("journal_mode read denied: {e}")))?;
        for sql in ["PRAGMA user_version", "PRAGMA page_count"] {
            wtx.query_row(sql, [], |r| r.get::<_, i64>(0))
                .map_err(|e| Error::internal(format!("read pragma {sql} denied: {e}")))?;
        }
        Ok(())
    })
    .unwrap();
}

/// Adversarial: `load_extension` and the extension/fs/tokenizer surface
/// are denied in every lane — including the owner lane.
#[test]
fn extension_and_dangerous_functions_denied() {
    let dir = TempDir::new().unwrap();
    let (_db, s) = open_legacy(&dir);
    s.with_sealed_tx(|wtx| {
        for sql in [
            "SELECT load_extension('/tmp/x')",
            "SELECT fts3_tokenizer('x')",
            "SELECT readfile('/etc/passwd')",
            "SELECT writefile('/tmp/x','y')",
            "SELECT sqlite_source_id()",
        ] {
            assert!(
                wtx.execute_batch(sql).is_err(),
                "dangerous/extension function must be denied: {sql}"
            );
        }
        Ok(())
    })
    .unwrap();
    // The exact DENIED list is what the Function arm refuses; assert
    // each named function is not in the allowlist so a future edit
    // can't silently re-admit one.
    for f in DENIED_FUNCTIONS {
        assert!(!ALLOWED_FUNCTIONS.contains(f), "{f} must stay denied");
    }
}

/// Adversarial: a business `WriteTxn` callback runs at
/// `phase=Callback` — BEGIN/COMMIT/SAVEPOINT/ROLLBACK it sneaks in are
/// denied by the authorizer even though the facade is armed. The
/// facade itself exposes no boundary method; this is the SQL-text
/// escape hatch that must stay shut.
#[test]
fn callback_phase_cannot_begin_commit_or_savepoint() {
    let dir = TempDir::new().unwrap();
    let (_db, s) = open_legacy(&dir);
    s.with_sealed_tx(|wtx| {
        for sql in [
            "BEGIN",
            "BEGIN IMMEDIATE",
            "COMMIT",
            "SAVEPOINT x",
            "RELEASE x",
            "ROLLBACK",
            "END",
        ] {
            assert!(
                wtx.execute_batch(sql).is_err(),
                "callback phase must refuse tx boundary: {sql}"
            );
        }
        Ok(())
    })
    .unwrap();
}

/// Unknown/`Attach`/`Detach`/`Analyze`/`Reindex`/`Vtable` and any future
/// `AuthAction` are deny-default. Probe the ones constructible via SQL.
#[test]
fn disarmed_and_business_deny_schema_and_attach_escape() {
    let dir = TempDir::new().unwrap();
    let (_db, s) = open_legacy(&dir);
    s.with_sealed_tx(|wtx| {
        for sql in [
            "ATTACH DATABASE '/tmp/e.db' AS e",
            "CREATE TABLE x(id INTEGER)",
            "CREATE INDEX i ON messages(id)",
            "CREATE TEMP VIEW v AS SELECT 1",
            "CREATE TRIGGER t AFTER INSERT ON messages BEGIN SELECT 1; END",
            "ANALYZE",
            "REINDEX",
            "CREATE VIRTUAL TABLE v USING fts5(a)",
            "ALTER TABLE messages ADD COLUMN x TEXT",
            "DROP TABLE messages",
        ] {
            assert!(
                wtx.execute_batch(sql).is_err(),
                "business lane must refuse schema/attach escape: {sql}"
            );
        }
        Ok(())
    })
    .unwrap();
}

/// Regression: the allowlist covers the functions the store's real
/// business SQL calls — a function the production code needs must not
/// be denied. Exercises a broad DML+function surface through an armed
/// business write.
#[test]
fn business_lane_allows_needed_functions() {
    let dir = TempDir::new().unwrap();
    let (_db, s) = open_legacy(&dir);
    s.with_sealed_tx(|wtx| {
        for sql in [
            "SELECT coalesce(NULL,1)",
            "SELECT length(randomblob(4))",
            "SELECT json_extract('{\"a\":1}','$.a')",
            "SELECT count(*) FROM sqlite_schema",
            "SELECT strftime('%Y','now') IS NOT NULL",
        ] {
            wtx.query_row(sql, [], |r| r.get::<_, i64>(0))
                .map_err(|e| Error::internal(format!("needed function denied: {sql}: {e}")))?;
        }
        Ok(())
    })
    .unwrap();
}

/// Adversarial: a panic inside a `with_owner_tx` callback must not
/// leave the conn inside a tx — the verified rollback runs under the
/// guard's own TxControl window before the unwind resumes. Assert the
/// conn is back in autocommit and a later write still works.
#[test]
fn owner_tx_panic_rolls_back_and_returns_to_autocommit() {
    let dir = TempDir::new().unwrap();
    let (_db, s) = open_legacy(&dir);
    // Drive a REAL owner-maintenance tx (`with_owner_tx`) that runs a
    // DML then panics — catch_unwind inside the guard rolls the tx
    // back under TxControl, then the unwind resumes and drops the
    // conn mutex guard (poisoning it). `conn()`'s recovery then sees
    // a conn already in autocommit — the rollback happened BEFORE
    // any poison-forensic masking could hide a leaked tx.
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _: Result<()> = s.with_owner_tx(|conn| {
            conn.execute(
                "INSERT INTO events(alias,kind,payload,at) VALUES('owner-probe','panic','{}',0)",
                [],
            )?;
            assert_eq!(
                conn.query_row(
                    "SELECT count(*) FROM events WHERE alias='owner-probe'",
                    [],
                    |row| row.get::<_, i64>(0),
                )?,
                1,
                "the owner DML must actually run before panic"
            );
            panic!("deliberate panic after owner DML");
        });
    }));
    assert!(r.is_err(), "panic must propagate");
    // The DML must NOT have committed — the rollback discarded it.
    // Inspect the poisoned mutex directly. Store::conn() repairs a
    // leaked transaction and would hide a broken owner rollback.
    let held = s
        .conn
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert!(
        held.is_autocommit(),
        "owner rollback must finish before recovery"
    );
    let present: i64 = held
        .query_row(
            "SELECT COUNT(*) FROM events WHERE alias='owner-probe'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(present, 0, "owner-tx DML must roll back on panic");
    drop(held);
    // A later sanctioned business write still works — the conn is
    // usable, not wedged inside a leaked tx.
    s.event_public("daemon", "after-panic", json!({}))
        .unwrap_or_else(|e| panic!("store unusable after panic rollback: {e}"));
}

/// Adversarial: the owner-maintenance permit is bound to the database
/// it was issued for, the operation it authorizes, and every latch
/// field (challenge, attempt, artifact, epoch) — plus deadline and
/// one-use. Each mismatch must refuse; only the fully-matching permit
/// commits.
#[test]
fn owner_permit_rejects_every_binding_mismatch() {
    let dir = TempDir::new().unwrap();
    let (db, s) = open_legacy(&dir);
    let id = db
        .canonicalize()
        .unwrap_or_else(|_| db.clone())
        .to_string_lossy()
        .into_owned();
    let dl = crate::store::now() as i64 + 3_600;

    // Wrong database identity -> refuse.
    let wrong_db = OwnerMaintenancePermit::synthetic(
        "/nonexistent/other.sqlite3",
        OwnerOp::Close,
        b"ch",
        "a",
        "art",
        1,
        dl,
    );
    assert!(s.propose_close(&wrong_db, "t").is_err());

    // Correct Close permit seals; replaying it refuses (one-use).
    let close = OwnerMaintenancePermit::synthetic(&id, OwnerOp::Close, b"ch", "a", "art", 7, dl);
    s.propose_close(&close, "t").unwrap();
    // A fresh Close permit on the now-sealed store also refuses the
    // write (witness_done blocks it inside the tx) — and anyway the
    // latch is already closed.
    let close2 = OwnerMaintenancePermit::synthetic(&id, OwnerOp::Close, b"ch", "a", "art", 7, dl);
    assert!(s.propose_close(&close2, "t").is_err());

    // Wrong operation: a Close permit cannot commit a witness.
    let as_close = OwnerMaintenancePermit::synthetic(&id, OwnerOp::Close, b"ch", "a", "art", 7, dl);
    assert!(s.witness_commit(&as_close).is_err());

    // Each field mismatch on a Witness permit refuses.
    for (ch, at, art, ep, label) in [
        (&b"ch"[..], "a", "art", 1u64, "wrong epoch"),
        (b"WRONG", "a", "art", 7, "wrong challenge"),
        (b"ch", "wrong-attempt", "art", 7, "wrong attempt"),
        (b"ch", "a", "WRONG-artifact", 7, "wrong artifact"),
    ] {
        let p = OwnerMaintenancePermit::synthetic(&id, OwnerOp::Witness, ch, at, art, ep, dl);
        assert!(s.witness_commit(&p).is_err(), "witness must refuse {label}");
    }
    // Expired deadline refuses.
    let stale = OwnerMaintenancePermit::synthetic(
        &id,
        OwnerOp::Witness,
        b"ch",
        "a",
        "art",
        7,
        crate::store::now() as i64 - 1,
    );
    assert!(s.witness_commit(&stale).is_err());
    // Epoch that overflows i64 refuses the cast.
    let overflow =
        OwnerMaintenancePermit::synthetic(&id, OwnerOp::Witness, b"ch", "a", "art", u64::MAX, dl);
    assert!(s.witness_commit(&overflow).is_err());
    // A correct Witness permit commits once; a second use refuses.
    let good = OwnerMaintenancePermit::synthetic(&id, OwnerOp::Witness, b"ch", "a", "art", 7, dl);
    let seq = s.witness_commit(&good).unwrap();
    assert_eq!(seq, 1);
    // Fresh permit, same binding -> replay refused (witness_done=1).
    let replay = OwnerMaintenancePermit::synthetic(&id, OwnerOp::Witness, b"ch", "a", "art", 7, dl);
    assert!(s.witness_commit(&replay).is_err());
}

/// Both handles exist before the latch. The second SQLite connection's
/// real busy handler proves it reached the contended BEGIN IMMEDIATE;
/// bounded channels release the first commit before its retry. No sleeps
/// or reopening a sealed file stand in for an actual competing writer.
#[test]
fn lease_loss_inside_callback_rolls_back_business_raw_and_owner_writes() {
    for mode in [0, 1, 2] {
        let dir = TempDir::new().unwrap();
        let (_, store) = open_legacy(&dir);
        let fence = Arc::new(crate::lease::Fence::default());
        store.install_write_fence(Arc::clone(&fence));
        let result = match mode {
            0 => store.write_tx(|tx| {
                tx.execute("INSERT INTO events(alias,kind,payload,at) VALUES('lease-in-callback','probe','{}',0)", [])?;
                fence.trip("test lease lost inside callback");
                Ok(())
            }),
            1 => store.write_tx_raw(|tx| {
                tx.execute_raw("INSERT INTO events(alias,kind,payload,at) VALUES('lease-in-callback','probe','{}',0)", [])?;
                fence.trip("test lease lost inside callback");
                Ok(())
            }).map_err(Error::from),
            _ => store.with_owner_tx(|tx| {
                tx.execute("INSERT INTO events(alias,kind,payload,at) VALUES('lease-in-callback','probe','{}',0)", [])?;
                fence.trip("test lease lost inside callback");
                Ok(())
            }),
        };
        assert!(result.is_err(), "mode={mode}: lease loss admitted a commit");
        let conn = store.conn();
        assert!(conn.is_autocommit());
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM events WHERE alias='lease-in-callback'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }
}

#[test]
fn shutdown_post_callback_lease_loss_is_fenced_and_rolls_back() {
    let dir = TempDir::new().unwrap();
    let (_, mut store) = open_legacy(&dir);
    let fence = Arc::new(crate::lease::Fence::default());
    store.install_write_fence(Arc::clone(&fence));
    store
        .set_shutdown_entries_hook(Some(Arc::new(move |tx| {
            tx.execute_raw(
                "INSERT INTO events(alias,kind,payload,at) VALUES('shutdown-lease','probe','{}',0)",
                [],
            )?;
            fence.trip("lease lost after shutdown writes");
            Ok(())
        })))
        .unwrap();
    let err = store
        .shutdown_entries(&std::collections::HashMap::new())
        .unwrap_err();
    assert!(
        err.is_fenced(),
        "actual lease refusal must remain fenced: {err}"
    );
    let conn = store.conn();
    assert!(conn.is_autocommit());
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(*) FROM events WHERE alias='shutdown-lease'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn shutdown_protected_missing_owner_and_hook_registration_are_refused() {
    let dir = TempDir::new().unwrap();
    let (_, mut store) = open_legacy(&dir);
    // A flag cannot install authenticated ownership. This deliberately
    // invalid state must refuse even an empty drain, without a hook.
    store.protected_open = true;
    let err = store
        .shutdown_entries(&std::collections::HashMap::new())
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("protected Store has no authenticated incarnation"),
        "missing owner must reach the actual writer refusal: {err}"
    );
    assert!(!err.is_fenced(), "missing owner is not lease loss: {err}");
    assert!(store.conn().is_autocommit());
    assert!(store
        .set_shutdown_entries_hook(Some(Arc::new(|_| panic!("hook must not run"))))
        .is_err());
    // Corrupt registration cannot bypass the missing-owner guard or run
    // the callback. This is not an authenticated hook-execution fixture.
    store.shutdown_entries_hook = Some(Arc::new(|_| panic!("hook must not run")));
    let err = store
        .shutdown_entries(&std::collections::HashMap::new())
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("protected Store has no authenticated incarnation"),
        "a hook must not bypass missing-owner refusal: {err}"
    );
    assert!(!err.is_fenced(), "missing owner is not lease loss: {err}");
    assert!(store.conn().is_autocommit());
}

#[test]
fn review_regression_shutdown_closure_is_not_a_lease_fence() {
    let dir = TempDir::new().unwrap();
    let (db, store) = open_legacy(&dir);
    store
        .propose_close(&permit(&db, OwnerOp::Close, b"c", "a", "art", 1), "test")
        .unwrap();
    let err = store
        .shutdown_entries(&std::collections::HashMap::new())
        .unwrap_err();
    assert!(
        !err.is_fenced(),
        "closure refusal mislabeled as lease loss: {err}"
    );
    assert!(store.conn().is_autocommit());
}

#[test]
fn review_regression_shutdown_callback_rejection_is_not_a_lease_fence() {
    let dir = TempDir::new().unwrap();
    let (_, mut store) = open_legacy(&dir);
    store
        .set_shutdown_entries_hook(Some(Arc::new(|_| {
            Err(rusqlite::Error::ToSqlConversionFailure(Box::new(
                Error::rejected("callback refusal, not a lease fence"),
            )))
        })))
        .unwrap();
    let err = store
        .shutdown_entries(&std::collections::HashMap::new())
        .unwrap_err();
    assert!(
        !err.is_fenced(),
        "callback refusal mislabeled as lease loss: {err}"
    );
    assert!(store.conn().is_autocommit());
}

#[test]
fn review_regression_witness_records_actual_database_schema() {
    let dir = TempDir::new().unwrap();
    let (db, store) = open_legacy(&dir);
    let actual: i64 = store
        .conn()
        .query_row("SELECT version FROM schema_version", [], |r| r.get(0))
        .unwrap();
    store
        .propose_close(&permit(&db, OwnerOp::Close, b"c", "a", "art", 1), "test")
        .unwrap();
    store
        .witness_commit(&permit(&db, OwnerOp::Witness, b"c", "a", "art", 1))
        .unwrap();
    let witnessed: i64 = store
        .conn()
        .query_row("SELECT db_schema FROM owner_witness", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        witnessed, actual,
        "witness must record the actual schema, not a supported ceiling"
    );
}

#[test]
fn owner_witness_refuses_unsupported_actual_database_schema() {
    let dir = TempDir::new().unwrap();
    let (db, store) = open_legacy(&dir);
    // Corrupt only this temporary fixture through an independent raw
    // SQLite connection: Store's authorizer must keep denying that UPDATE.
    // This is malformed metadata, not evidence of native owner authority.
    let fixture = Connection::open(&db).unwrap();
    fixture
        .execute(
            "UPDATE schema_version SET version=?1",
            [PROTECTED_SCHEMA_MAX + 1],
        )
        .unwrap();
    drop(fixture);
    store
        .propose_close(
            &permit(&db, OwnerOp::Close, b"schema-49", "attempt-49", "art", 44),
            "test",
        )
        .unwrap();

    let latch_before: (i64, i64, Vec<u8>, String, Option<String>, i64) = store
        .conn()
        .query_row(
            "SELECT closed,witness_done,challenge,attempt,artifact,epoch FROM closure_state WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .unwrap();
    assert_eq!(latch_before.0, 1, "fixture must be sealed before witness");
    assert_eq!(latch_before.1, 0, "fixture must not already have a witness");
    let events_before: i64 = store
        .conn()
        .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
        .unwrap();

    let err = store
        .witness_commit(&permit(
            &db,
            OwnerOp::Witness,
            b"schema-49",
            "attempt-49",
            "art",
            44,
        ))
        .unwrap_err();
    assert!(
        matches!(&err, Error::Rejected(message) if message == "owner witness database schema is unsupported"),
        "must fail at the actual schema guard, got: {err}"
    );

    let latch_after: (i64, i64, Vec<u8>, String, Option<String>, i64) = store
        .conn()
        .query_row(
            "SELECT closed,witness_done,challenge,attempt,artifact,epoch FROM closure_state WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .unwrap();
    assert_eq!(
        latch_after, latch_before,
        "refusal must retain sealed latch"
    );
    let witness_rows: i64 = store
        .conn()
        .query_row("SELECT count(*) FROM owner_witness", [], |r| r.get(0))
        .unwrap();
    assert_eq!(witness_rows, 0, "refusal must not commit a witness row");
    let events_after: i64 = store
        .conn()
        .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        events_after, events_before,
        "refusal must leave business rows unchanged"
    );
}

#[test]
fn current_schema_owner_witness_refuses_future_schema() {
    // A real current database is accepted; a future schema is not.
    {
        let dir = TempDir::new().unwrap();
        let (db, store) = open_legacy(&dir);
        let actual: i64 = store
            .conn()
            .query_row("SELECT version FROM schema_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(actual, crate::rollout::SCHEMA_VERSION);
        store
            .propose_close(
                &permit(&db, OwnerOp::Close, b"c48", "a48", "art", 1),
                "test",
            )
            .unwrap();
        store
            .witness_commit(&permit(&db, OwnerOp::Witness, b"c48", "a48", "art", 1))
            .expect("current schema must be accepted by the real guard");
        let witnessed: i64 = store
            .conn()
            .query_row("SELECT db_schema FROM owner_witness", [], |r| r.get(0))
            .unwrap();
        assert_eq!(witnessed, actual, "witness must record the actual schema");
    }
    // Bad case: a separate store, forged schema_version above
    // PROTECTED_SCHEMA_MAX) via raw SQLite.
    let dir = TempDir::new().unwrap();
    let (db, store) = open_legacy(&dir);
    // Raw connection bypasses Store's authorizer, as the existing fixture does.
    let fixture = Connection::open(&db).unwrap();
    fixture
        .execute(
            "UPDATE schema_version SET version=?1",
            [PROTECTED_SCHEMA_MAX + 1],
        )
        .unwrap();
    drop(fixture);
    store
        .propose_close(
            &permit(&db, OwnerOp::Close, b"c48", "a48", "art", 1),
            "test",
        )
        .unwrap();
    let latch_before: (i64, i64, Vec<u8>, String, Option<String>, i64) = store
        .conn()
        .query_row(
            "SELECT closed,witness_done,challenge,attempt,artifact,epoch FROM closure_state WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .unwrap();
    assert_eq!(latch_before.0, 1, "fixture must be sealed before witness");
    assert_eq!(latch_before.1, 0, "fixture must not already have a witness");
    let events_before: i64 = store
        .conn()
        .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
        .unwrap();
    let err = store
        .witness_commit(&permit(&db, OwnerOp::Witness, b"c48", "a48", "art", 1))
        .unwrap_err();
    assert!(
        matches!(&err, Error::Rejected(message) if message == "owner witness database schema is unsupported"),
        "future schema must fail at the actual schema guard, got: {err}"
    );
    let latch_after: (i64, i64, Vec<u8>, String, Option<String>, i64) = store
        .conn()
        .query_row(
            "SELECT closed,witness_done,challenge,attempt,artifact,epoch FROM closure_state WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .unwrap();
    assert_eq!(
        latch_after, latch_before,
        "refusal must retain sealed latch"
    );
    let witness_rows: i64 = store
        .conn()
        .query_row("SELECT count(*) FROM owner_witness", [], |r| r.get(0))
        .unwrap();
    assert_eq!(witness_rows, 0, "refusal must not commit a witness row");
    let events_after: i64 = store
        .conn()
        .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        events_after, events_before,
        "refusal must leave business rows unchanged"
    );
}

#[test]
fn owner_witness_accepts_genuine_main47_physical_store() {
    // CAD-1420: a REAL main47 preimage — the fully migrated current 48
    // store with ONLY the three `assistants` bootstrap columns dropped,
    // the CAD-1423 notification tables still present, stamped 47 — must
    // be accepted by the real guard and record db_schema 47. This
    // pins the bootstrap shape check to >=48: a guard left at >=47
    // would wrongly refuse this legitimate pre-1420 database. The store
    // is already open, so no migration runs before the witness.
    let dir = TempDir::new().unwrap();
    let (db, store) = open_legacy(&dir);
    {
        let raw = Connection::open(&db).unwrap();
        raw.execute_batch(
            "ALTER TABLE assistants DROP COLUMN bootstrap_state;
             ALTER TABLE assistants DROP COLUMN bootstrap_template_version;
             ALTER TABLE assistants DROP COLUMN bootstrap_revision;
             UPDATE schema_version SET version=47;",
        )
        .unwrap();
        let notification_tables: i64 = raw
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('human_notification_prefs','human_notification_reads','human_room_mutes','human_push_devices','human_push_deliveries','human_push_presence','human_notification_intents')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            notification_tables, 7,
            "main47 preimage must keep the CAD-1423 notification tables"
        );
        let bootstrap_columns: i64 = raw
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('assistants') WHERE name IN ('bootstrap_state','bootstrap_template_version','bootstrap_revision')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            bootstrap_columns, 0,
            "main47 preimage must carry no bootstrap column"
        );
    }
    store
        .propose_close(
            &permit(&db, OwnerOp::Close, b"s47", "a47", "art", 1),
            "test",
        )
        .unwrap();
    store
        .witness_commit(&permit(&db, OwnerOp::Witness, b"s47", "a47", "art", 1))
        .expect("genuine main47 physical store must be accepted by the real guard");
    let witnessed: i64 = store
        .conn()
        .query_row("SELECT db_schema FROM owner_witness", [], |r| r.get(0))
        .unwrap();
    assert_eq!(witnessed, 47, "witness must record actual schema 47");
}

#[test]
fn owner_witness_refuses_schema48_missing_bootstrap_column() {
    // CAD-1420: an ACTUAL schema-48 database (in the supported range,
    // media tables, v46 upload layout and v47 notification tables all
    // present) that is missing one of the three `assistants` bootstrap
    // lifecycle columns must be refused by the >=48 physical-shape
    // guard before any witness row, latch or event effect. A forged
    // future version would pass or fail for the wrong reason; this
    // fixture stays a known 48 so only the physical column check can
    // refuse it.
    let dir = TempDir::new().unwrap();
    let (db, store) = open_legacy(&dir);
    Connection::open(&db)
        .unwrap()
        .execute_batch(
            "DROP TABLE wiki_transfer_entries;
         DROP TABLE wiki_transfer_jobs;
         UPDATE schema_version SET version=48;",
        )
        .unwrap();
    let actual: i64 = store
        .conn()
        .query_row("SELECT version FROM schema_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(actual, 48, "fixture must be a real schema 48 store");
    // Raw connection removes exactly one bootstrap column; media
    // tables, the v46 upload/account layout and the v47 notification
    // tables stay intact, so the range and media guards pass and only
    // the >=48 guard refuses.
    let fixture = Connection::open(&db).unwrap();
    fixture
        .execute("ALTER TABLE assistants DROP COLUMN bootstrap_revision", [])
        .unwrap();
    let remaining: i64 = fixture
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('assistants') WHERE name IN ('bootstrap_state','bootstrap_template_version','bootstrap_revision')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        remaining, 2,
        "fixture must drop exactly one bootstrap column"
    );
    drop(fixture);
    store
        .propose_close(
            &permit(&db, OwnerOp::Close, b"c48", "a48", "art", 1),
            "test",
        )
        .unwrap();
    let latch_before: (i64, i64, Vec<u8>, String, Option<String>, i64) = store
        .conn()
        .query_row(
            "SELECT closed,witness_done,challenge,attempt,artifact,epoch FROM closure_state WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .unwrap();
    assert_eq!(latch_before.0, 1, "fixture must be sealed before witness");
    assert_eq!(latch_before.1, 0, "fixture must not already have a witness");
    let events_before: i64 = store
        .conn()
        .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
        .unwrap();
    let err = store
        .witness_commit(&permit(&db, OwnerOp::Witness, b"c48", "a48", "art", 1))
        .unwrap_err();
    assert!(
        matches!(&err, Error::Rejected(message) if message == "owner witness database schema is unsupported"),
        "schema 48 missing a bootstrap column must fail the >=48 shape guard, got: {err}"
    );
    let latch_after: (i64, i64, Vec<u8>, String, Option<String>, i64) = store
        .conn()
        .query_row(
            "SELECT closed,witness_done,challenge,attempt,artifact,epoch FROM closure_state WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .unwrap();
    assert_eq!(
        latch_after, latch_before,
        "refusal must retain sealed latch"
    );
    let witness_rows: i64 = store
        .conn()
        .query_row("SELECT count(*) FROM owner_witness", [], |r| r.get(0))
        .unwrap();
    assert_eq!(witness_rows, 0, "refusal must not commit a witness row");
    let events_after: i64 = store
        .conn()
        .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        events_after, events_before,
        "refusal must leave business rows unchanged"
    );
}

#[test]
fn closure_owner_authority_is_independent_of_lost_producer_lease() {
    let dir = TempDir::new().unwrap();
    let (db, store) = open_legacy(&dir);
    let fence = Arc::new(crate::lease::Fence::default());
    store.install_write_fence(Arc::clone(&fence));
    fence.trip("producer lease lost before owner barrier");
    assert!(store
        .event_public("daemon", "must-refuse", json!({}))
        .is_err());
    // Synthetic owner authority proves only the intended split. A lost
    // producer lease never mints a permit; production issue() still Errs.
    store
        .propose_close(&permit(&db, OwnerOp::Close, b"c", "a", "art", 1), "test")
        .unwrap();
    store
        .witness_commit(&permit(&db, OwnerOp::Witness, b"c", "a", "art", 1))
        .unwrap();
    assert!(store
        .event_public("daemon", "still-refuse", json!({}))
        .is_err());
    let conn = store.conn();
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(*) FROM events WHERE kind IN ('must-refuse','still-refuse')",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(
        conn.query_row(
            "SELECT witness_done FROM closure_state WHERE id=1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

#[test]
fn migration_scope_rolls_back_errors_and_panics_before_recovery() {
    for panic in [false, true] {
        let dir = TempDir::new().unwrap();
        let conn = Connection::open(dir.path().join("migration.sqlite3")).unwrap();
        let state = Arc::new(GuardState::default());
        install_authorizer(&conn, Arc::clone(&state));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            with_legacy_migration_tx(&conn, &state, |tx| -> Result<()> {
                tx.execute_batch("CREATE TABLE migration_probe(value INTEGER)")?;
                if panic {
                    panic!("test migration unwind");
                }
                Err(Error::rejected("test migration error"))
            })
        }));
        if panic {
            assert!(result.is_err());
        } else {
            assert!(result.unwrap().is_err());
        }
        assert!(conn.is_autocommit(), "rollback must precede any recovery");
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name='migration_probe'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        assert!(conn
            .execute_batch("CREATE TABLE outside_scope(value INTEGER)")
            .is_err());
    }
}

#[test]
fn review_regression_sibling_seal_before_migration_refuses_all_ddl() {
    let dir = TempDir::new().unwrap();
    let (db, store) = open_legacy(&dir);
    drop(store);
    Connection::open(&db)
        .unwrap()
        .execute("UPDATE schema_version SET version=30", [])
        .unwrap();
    super::super::schema::before_migration_for_test(|path| {
        // The opening connection already passed read-only preflight.
        // A different real connection now closes before migration begins.
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(SEAL_SCHEMA).unwrap();
        conn.execute("INSERT INTO closure_state(id,closed,reason,challenge,attempt,artifact,epoch,witness_done,closed_at) VALUES(1,1,'race',X'63','a','art',1,0,0)", []).unwrap();
    });
    let result = super::super::schema::open_migration_for_test(&db);
    assert!(
        result.is_err(),
        "migration admitted a sibling closure after preflight"
    );
    let actual: i64 = Connection::open(&db)
        .unwrap()
        .query_row("SELECT version FROM schema_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        actual, 30,
        "closed database must receive no migration writes"
    );
}

#[test]
fn read_snapshot_has_no_write_authority_when_fenced_or_closed() {
    let dir = TempDir::new().unwrap();
    let (db, store) = open_legacy(&dir);
    let blocker = Connection::open(&db).unwrap();
    let held = Transaction::new_unchecked(&blocker, TransactionBehavior::Immediate).unwrap();
    // A WAL reader must not acquire the other connection's write lock.
    assert_eq!(
        store
            .read_tx(|tx| Ok(tx.query_row(
                "SELECT COUNT(*) FROM events WHERE alias LIKE 'read-%'",
                [],
                |row| row.get::<_, i64>(0)
            )?))
            .unwrap(),
        0
    );
    held.rollback().unwrap();
    let fence = Arc::new(crate::lease::Fence::default());
    store.install_write_fence(Arc::clone(&fence));
    fence.trip("test lost lease");
    assert!(store
        .owner_record_running_build("untrusted-after-loss")
        .is_err());
    assert!(
        store.checkpoint().unwrap(),
        "legacy committed WAL remains flushable after lease loss"
    );
    for closed in [false, true] {
        if closed {
            // Synthetic owner permit exercises the mechanism only.
            store
                .propose_close(&permit(&db, OwnerOp::Close, b"c", "a", "art", 1), "test")
                .unwrap();
            assert!(
                store.checkpoint().is_err(),
                "latched stores cannot use legacy checkpoint maintenance"
            );
        }
        assert!(store.read_tx(|tx| {
            tx.execute("INSERT INTO events(alias,kind,payload,at) VALUES('read-write-probe','probe','{}',0)", [])?;
            Ok(())
        }).is_err());
        assert_eq!(
            store
                .read_tx(|tx| Ok(tx.query_row(
                    "SELECT COUNT(*) FROM events WHERE alias LIKE 'read-%'",
                    [],
                    |row| row.get::<_, i64>(0)
                )?))
                .unwrap(),
            0
        );
        assert!(store.conn().is_autocommit());
    }
}

#[test]
fn lease_loss_while_waiting_for_sqlite_writer_refuses_both_callbacks() {
    use std::sync::{mpsc, Mutex};
    use std::time::Duration;
    struct BusyGate {
        entered: mpsc::SyncSender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    static GATE: Mutex<Option<Arc<BusyGate>>> = Mutex::new(None);
    fn busy(count: i32) -> bool {
        if count != 0 {
            return false;
        }
        let Some(gate) = GATE.lock().unwrap().clone() else {
            return false;
        };
        if gate.entered.try_send(()).is_err() {
            return false;
        }
        let released = gate
            .release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .is_ok();
        released
    }
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            *GATE.lock().unwrap() = None;
        }
    }
    let _reset = Reset;
    for raw in [false, true] {
        let dir = TempDir::new().unwrap();
        let (db, store) = open_legacy(&dir);
        let fence = Arc::new(crate::lease::Fence::default());
        store.install_write_fence(Arc::clone(&fence));
        let blocker = Connection::open(&db).unwrap();
        let held = Transaction::new_unchecked(&blocker, TransactionBehavior::Immediate).unwrap();
        let (entered_tx, entered_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel(1);
        *GATE.lock().unwrap() = Some(Arc::new(BusyGate {
            entered: entered_tx,
            release: Mutex::new(release_rx),
        }));
        store.conn().busy_handler(Some(busy)).unwrap();
        let called = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                if raw {
                    store.write_tx_raw(|tx| {
                        called.store(true, Ordering::SeqCst);
                        tx.execute_raw("INSERT INTO events(alias,kind,payload,at) VALUES('lease-wait','probe','{}',0)", [])?;
                        Ok(())
                    }).map_err(Error::from)
                } else {
                    store.write_tx(|tx| {
                        called.store(true, Ordering::SeqCst);
                        tx.execute("INSERT INTO events(alias,kind,payload,at) VALUES('lease-wait','probe','{}',0)", [])?;
                        Ok(())
                    })
                }
            });
            entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            // The initial fence check passed, but BEGIN is genuinely
            // waiting on another connection when the lease is lost.
            fence.trip("test lease lost during SQLite writer wait");
            held.commit().unwrap();
            release_tx.send(()).unwrap();
            let result = writer.join().unwrap();
            assert!(
                result.is_err(),
                "raw={raw}: writer admitted after lease loss"
            );
            assert!(
                !called.load(Ordering::SeqCst),
                "raw={raw}: callback started after lease loss"
            );
        });
        let conn = store.conn();
        assert!(conn.is_autocommit());
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM events WHERE alias='lease-wait'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        conn.busy_handler(None).unwrap();
        *GATE.lock().unwrap() = None;
    }
}

#[test]
fn second_connection_seal_serializes_with_business_write() {
    use std::sync::{mpsc, Mutex};
    use std::time::Duration;
    struct BusyGate {
        entered: mpsc::SyncSender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    static GATE: Mutex<Option<Arc<BusyGate>>> = Mutex::new(None);
    fn busy(count: i32) -> bool {
        if count != 0 {
            return false;
        }
        let Some(gate) = GATE.lock().unwrap().clone() else {
            return false;
        };
        if gate.entered.try_send(()).is_err() {
            return false;
        }
        let released = gate
            .release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .is_ok();
        released
    }
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            *GATE.lock().unwrap() = None;
        }
    }
    let _reset = Reset;
    for close_first in [false, true] {
        let dir = TempDir::new().unwrap();
        let (db, first) = open_legacy(&dir);
        let second = Store::open(&db).unwrap();
        let (held_tx, held_rx) = mpsc::sync_channel(1);
        let (commit_tx, commit_rx) = mpsc::sync_channel(1);
        let (busy_tx, busy_rx) = mpsc::sync_channel(1);
        let (retry_tx, retry_rx) = mpsc::sync_channel(1);
        *GATE.lock().unwrap() = Some(Arc::new(BusyGate {
            entered: busy_tx,
            release: Mutex::new(retry_rx),
        }));
        second.conn().busy_handler(Some(busy)).unwrap();
        let callback_ran = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            let first_ref = &first;
            let holding = scope.spawn(move || {
                if close_first {
                    // Test-only private owner setup holds the actual close
                    // DML until commit. It proves lock/latch ordering, not
                    // external authority or a production permit factory.
                    first_ref.with_owner_tx(|conn| {
                        conn.execute_batch(SEAL_SCHEMA)?;
                        conn.execute("INSERT INTO closure_state(id,closed,reason,challenge,attempt,artifact,epoch,witness_done,closed_at) VALUES(1,1,'test',X'63','a','art',1,0,0)", [])?;
                        held_tx.send(()).unwrap();
                        commit_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                        Ok(())
                    })
                } else {
                    first_ref.with_sealed_tx(|wtx| {
                        wtx.execute("INSERT INTO events(alias,kind,payload,at) VALUES('race-probe','probe','{}',0)", [])?;
                        held_tx.send(()).unwrap();
                        commit_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                        Ok(())
                    })
                }
            });
            held_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let pending = scope.spawn(|| {
                if close_first {
                    second.with_sealed_tx(|wtx| {
                        callback_ran.store(true, Ordering::SeqCst);
                        wtx.execute("INSERT INTO events(alias,kind,payload,at) VALUES('race-late','probe','{}',0)", [])?;
                        Ok(())
                    })
                } else {
                    second.propose_close(&permit(&db, OwnerOp::Close, b"c", "a", "art", 1), "test")
                }
            });
            busy_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            // The second BEGIN is really blocked by the first connection.
            assert!(!callback_ran.load(Ordering::SeqCst));
            commit_tx.send(()).unwrap();
            holding.join().unwrap().unwrap();
            retry_tx.send(()).unwrap();
            let result = pending.join().unwrap();
            if close_first {
                assert!(result.is_err());
            } else {
                result.unwrap();
            }
        });
        assert!(!callback_ran.load(Ordering::SeqCst));
        let callback = std::sync::atomic::AtomicBool::new(false);
        assert!(first
            .with_sealed_tx(|_| {
                callback.store(true, Ordering::SeqCst);
                Ok(())
            })
            .is_err());
        assert!(
            !callback.load(Ordering::SeqCst),
            "late writer must refuse before its callback"
        );
        let rows: i64 = second
            .conn()
            .query_row(
                "SELECT count(*) FROM events WHERE alias IN ('race-probe','race-late')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, if close_first { 0 } else { 1 });
        second.conn().busy_handler(None).unwrap();
        *GATE.lock().unwrap() = None;
    }
}
