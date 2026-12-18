use super::*;

fn key_file(dir: &Path) -> PathBuf {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let keys = dir.join("keys");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&keys)
        .unwrap();
    let path = keys.join("key");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    file.write_all(&[7u8; 32]).unwrap();
    path
}

fn vault() -> (tempfile::TempDir, EncryptedVault) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let key = key_file(dir.path());
    let vault = EncryptedVault::new(EncryptedCustodyConfig {
        key_file: key,
        vault_dir: dir.path().join("vault"),
    })
    .unwrap();
    (dir, vault)
}

fn identity() -> ExpectedIdentity {
    ExpectedIdentity {
        workspace_id: "ab".repeat(16),
        connection_id: "conn-a".into(),
        provider: "smtp".into(),
        account: "owner".into(),
        credential_revision: 1,
        exchange: "smtp".into(),
        key_id: crate::secret::fingerprint_key_id(&[7u8; 32]),
    }
}

#[test]
fn write_and_exact_read_roundtrip() {
    let (_dir, vault) = vault();
    vault.initialize(&identity().workspace_id, false).unwrap();
    let reference = vault.write_row(&identity(), b"synthetic-secret").unwrap();
    assert!(reference.starts_with(TAG_PREFIX));
    let out = vault.read_exact(&reference, &identity()).unwrap();
    assert_eq!(out.as_slice(), b"synthetic-secret");
}

#[test]
fn substituted_identity_refuses_and_preserves_row() {
    let (_dir, vault) = vault();
    vault.initialize(&identity().workspace_id, false).unwrap();
    let reference = vault.write_row(&identity(), b"payload").unwrap();
    let mut wrong = identity();
    wrong.account = "other".into();
    assert!(matches!(
        vault.read_exact(&reference, &wrong),
        Err(ref e) if e.code() == Some(CODE_INTEGRITY)
    ));
    assert_eq!(
        vault
            .read_exact(&reference, &identity())
            .unwrap()
            .as_slice(),
        b"payload"
    );
}

#[test]
fn locked_read_refuses() {
    let (_dir, vault) = vault();
    vault.initialize(&identity().workspace_id, false).unwrap();
    let reference = vault.write_row(&identity(), b"payload").unwrap();
    vault.lock().unwrap();
    assert!(matches!(
        vault.read_exact(&reference, &identity()),
        Err(ref e) if e.code() == Some(CODE_LOCKED)
    ));
    vault.unlock(&identity().workspace_id).unwrap();
    assert_eq!(
        vault
            .read_exact(&reference, &identity())
            .unwrap()
            .as_slice(),
        b"payload"
    );
}

fn agenticos_native_identity(account: &str) -> ExpectedIdentity {
    ExpectedIdentity {
        workspace_id: "ab".repeat(16),
        connection_id: "33333333-4444-4555-8666-777777777777".into(),
        provider: "agenticos".into(),
        account: account.into(),
        credential_revision: 1,
        exchange: NATIVE_MODEL_EXCHANGE.into(),
        key_id: crate::secret::fingerprint_key_id(&[7u8; 32]),
    }
}

#[test]
fn agenticos_native_model_workspace_account_roundtrip_and_scope_guards() {
    let (_dir, vault) = vault();
    let workspace = "ws_11111111-2222-4333-8444-555555555555";
    let id = agenticos_native_identity(workspace);
    vault.initialize(&id.workspace_id, false).unwrap();

    let reference = vault
        .write_row(&id, b"synthetic-agenticos-model-token")
        .unwrap();
    assert!(reference.starts_with(TAG_PREFIX));
    assert_eq!(
        vault.read_exact(&reference, &id).unwrap().as_slice(),
        b"synthetic-agenticos-model-token"
    );

    vault.lock().unwrap();
    vault.unlock(&id.workspace_id).unwrap();
    assert_eq!(
        vault.read_exact(&reference, &id).unwrap().as_slice(),
        b"synthetic-agenticos-model-token"
    );

    // Cross-workspace substitution refuses with integrity failure and preserves the row.
    let wrong_workspace = agenticos_native_identity("ws_22222222-3333-4444-8555-666666666666");
    assert!(matches!(
        vault.read_exact(&reference, &wrong_workspace),
        Err(ref e) if e.code() == Some(CODE_INTEGRITY)
    ));
    assert_eq!(
        vault.read_exact(&reference, &id).unwrap().as_slice(),
        b"synthetic-agenticos-model-token"
    );

    // Business exchanges continue refusing ws_<uuid> accounts on both write and read.
    for business in ["token", "smtp", "consent"] {
        let mut wrong_exchange = id.clone();
        wrong_exchange.exchange = business.into();
        assert!(
            matches!(
                vault.write_row(&wrong_exchange, b"other"),
                Err(ref e) if e.code() == Some(CODE_INVALID_STORE)
            ),
            "write {business}"
        );
        assert!(
            matches!(
                vault.read_exact(&reference, &wrong_exchange),
                Err(ref e) if e.code() == Some(CODE_INVALID_STORE)
            ),
            "read {business}"
        );
    }

    // Non-canonical or business-only account spellings fail under agenticos/native-model-v1.
    let upper = workspace.to_uppercase();
    for bad_account in [
        upper.as_str(),
        "ws_example",
        "ws_not-a-uuid",
        "hosted",
        "foo_bar",
    ] {
        let bad = agenticos_native_identity(bad_account);
        assert!(
            matches!(
                vault.write_row(&bad, b"other"),
                Err(ref e) if e.code() == Some(CODE_INVALID_STORE)
            ),
            "bad account {bad_account}"
        );
    }

    // Devin native-model-v1 continues refusing ws_<uuid> while accepting canonical UUIDs.
    let mut devin_ws = id.clone();
    devin_ws.provider = "devin".into();
    assert!(matches!(
        vault.write_row(&devin_ws, b"other"),
        Err(ref e) if e.code() == Some(CODE_INVALID_STORE)
    ));
    let mut devin_uuid = id;
    devin_uuid.provider = "devin".into();
    devin_uuid.account = "44444444-5555-4666-8777-888888888888".into();
    let devin_ref = vault.write_row(&devin_uuid, b"devin-secret").unwrap();
    assert_eq!(
        vault
            .read_exact(&devin_ref, &devin_uuid)
            .unwrap()
            .as_slice(),
        b"devin-secret"
    );
}

#[cfg(all(unix, feature = "test-seam"))]
#[test]
fn agenticos_native_model_rows_for_returns_workspace_account() {
    let (_dir, vault) = vault();
    let workspace = "ws_11111111-2222-4333-8444-555555555555";
    let id = agenticos_native_identity(workspace);
    vault.initialize(&id.workspace_id, false).unwrap();
    let reference = vault
        .write_row(&id, b"synthetic-agenticos-model-token")
        .unwrap();
    let rows = vault.rows_for(&id.connection_id).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].reference, reference);
    assert_eq!(rows[0].provider, "agenticos");
    assert_eq!(rows[0].exchange, NATIVE_MODEL_EXCHANGE);
    assert_eq!(rows[0].account, workspace);
}
