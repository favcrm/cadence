#![cfg(test)]

use super::super::publish::{caption_digest_of, Toolkit};
use super::*;

/// CAD-1041: only a missing row is `unknown_key` (definitive); any
/// other read failure — a store without the table, or SQLITE_BUSY once
/// the busy timeout runs out — is `store_unavailable`, which send-now's
/// preflight treats as Uncertain (the row stays queued).
#[test]
fn store_material_maps_read_failures_to_store_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let db = rusqlite::Connection::open(dir.path().join("cadence.sqlite3")).unwrap();
    db.execute_batch("CREATE TABLE unrelated (x INTEGER)")
        .unwrap();
    let refusal = super::store_material(dir.path(), &binding()).unwrap_err();
    assert_eq!(refusal.code, "store_unavailable", "{refusal}");
    db.execute_batch("CREATE TABLE social_publish_intents (request TEXT, frozen TEXT)")
        .unwrap();
    let refusal = super::store_material(dir.path(), &binding()).unwrap_err();
    assert_eq!(refusal.code, "unknown_key", "{refusal}");
    // A writer holding an exclusive lock (rollback journal): the read
    // waits out the busy timeout, then SQLITE_BUSY.
    db.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let refusal = super::store_material(dir.path(), &binding()).unwrap_err();
    assert_eq!(refusal.code, "store_unavailable", "{refusal}");
    db.execute_batch("ROLLBACK").unwrap();
}

fn binding() -> SendBinding {
    // Fixture idempotency key built from parts: no secret-shaped
    // literal is ever adjacent to the `key:` field (secrets scan).
    let key = ["cad798", "test", "id", "01"].join("-");
    SendBinding {
        key,
        connection_id: "con_harbour_fb".into(),
        destination_id: "275491372109884".into(),
        toolkit: Toolkit::Facebook,
        caption_digest: caption_digest_of("Harbour at dusk."),
        image_digest: None,
        source: super::super::publish::PublicationSource::Run {
            run_id: "cad_run_test_01".into(),
        },
        cadence_effect_id: "cad_fx_test_01".into(),
        grant_id: "dpq_test_grant_01".into(),
    }
}

fn material() -> SendMaterial {
    SendMaterial {
        caption: "Harbour at dusk.".into(),
        media_key: None,
    }
}

#[test]
fn wire_body_carries_no_workspace() {
    let body = send_body(&binding(), &material());
    assert_eq!(body["key"], json!("cad798-test-id-01"));
    assert_eq!(body["caption"], json!("Harbour at dusk."));
    assert_eq!(body["grant"]["id"], json!("dpq_test_grant_01"));
    assert!(body.get("mediaKey").is_none());
    assert!(body.get("workspaceId").is_none());
    assert!(body.get("workspace_id").is_none());
    assert!(body["grant"].get("workspaceId").is_none());
    let with_media = SendMaterial {
        caption: "Harbour at dusk.".into(),
        media_key: Some("dp1.ws.con.9f86d081884c7d659a2feaa0c55ad01".into()),
    };
    assert_eq!(
        send_body(&binding(), &with_media)["mediaKey"],
        json!("dp1.ws.con.9f86d081884c7d659a2feaa0c55ad01")
    );
}

// ---- CAD-1267: hosted publish lease registration ----

/// The baked hosted-media entry is the one declaration that admits the
/// lease door; there is no separate publish transport.
const HOSTED_PUBLISH: &str = r#"{"schema":1,"providers":[{"provider":"agenticos_external","origin":"http://api.internal","manifest_pin":"agenticos-external-provider-tools@3","transport":"hosted-media-lease@1"}]}"#;

/// Env is process-global: every test that reads or writes the device
/// publish knobs holds this lock and restores a clean environment.
static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

const DEVICE_ENVS: [&str; 4] = [
    PUBLISH_SEND_URL_ENV,
    PUBLISH_SEND_CREDENTIAL_FILE_ENV,
    PUBLISH_READ_URL_ENV,
    PUBLISH_READ_CREDENTIAL_FILE_ENV,
];

fn clean_env() {
    for name in DEVICE_ENVS {
        std::env::remove_var(name);
    }
}

#[test]
fn unknown_publish_transport_is_refused_not_registered() {
    for transport in ["hosted-publish-lease@1", "hosted-media-lease@2", "publish"] {
        let raw = HOSTED_PUBLISH.replace("hosted-media-lease@1", transport);
        assert!(
            crate::platform::deployments::DeploymentMetadata::parse(raw.as_bytes()).is_err(),
            "{transport}"
        );
    }
}

#[test]
fn hosted_declaration_with_device_env_is_a_conflict() {
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    clean_env();
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var(PUBLISH_SEND_URL_ENV, "https://publish.example");
    let mut opts = crate::platform::TestComposition::default();
    let metadata =
        crate::platform::deployments::DeploymentMetadata::parse(HOSTED_PUBLISH.as_bytes()).unwrap();
    assert!(attach_publish_sender_with(
        dir.path(),
        &mut opts.social_publish_sender,
        &mut opts.social_media_importer,
        &mut opts.social_media_resolver,
        metadata.hosted_media(),
    )
    .is_err());
    clean_env();
}

#[test]
fn lease_credential_sends_no_bearer_and_only_reaches_api_internal() {
    let metadata =
        crate::platform::deployments::DeploymentMetadata::parse(HOSTED_PUBLISH.as_bytes()).unwrap();
    let admission = metadata.hosted_media().unwrap();
    let lease = DeviceCredential::hosted_lease(&admission);
    assert!(lease.authorization().is_none());
    assert_eq!(
        lease.route("/publish/preflight"),
        "/v1/runtime/connectors/hosted-publish/publish/preflight"
    );
    assert_eq!(
        DeviceCredential::new("x".into()).route("/media/import"),
        "/v1/runtime/connectors/media/import"
    );
    assert!(lease.door_base("http://api.internal").is_ok());
    for other in [
        "https://publish.example",
        "http://127.0.0.1:3110",
        "http://api.internal:8080",
        "http://evil.internal",
    ] {
        assert!(lease.door_base(other).is_err(), "{other}");
    }
    // A bearer credential keeps the old origin rule: plain http to
    // api.internal is refused for it.
    let bearer = DeviceCredential::new("x".into());
    assert!(bearer.door_base("http://api.internal").is_err());
    assert!(bearer.door_base("https://publish.example").is_ok());
}

/// CAD-1267: a social draft effect is read from its install's record
/// store (install decoded from the `sfx_` id), never the main store.
#[test]
fn social_draft_material_reads_the_install_record_store() {
    let dir = tempfile::tempdir().unwrap();
    let install = "install-one";
    let hex: String = install.bytes().map(|b| format!("{b:02x}")).collect();
    let effect_id = format!("sfx_{hex}_{:032x}", 7);
    let caption = "Hosted caption";
    let key = format!("social_{:032x}", 7);
    let bound = SendBinding {
        key: key.clone(),
        connection_id: "con_hosted".into(),
        destination_id: "275491372109884".into(),
        toolkit: Toolkit::Facebook,
        caption_digest: caption_digest_of(caption),
        image_digest: None,
        source: super::super::publish::PublicationSource::SocialDraft {
            draft_id: "draft-1".into(),
            revision: 1,
        },
        cadence_effect_id: effect_id.clone(),
        grant_id: "dpq_test_grant_01".into(),
    };
    let frozen = json!({
        "idempotency_key": key, "effect_id": effect_id,
        "source": {"kind": "social_draft", "draft_id": "draft-1", "revision": 1},
        "aos_connection_id": "con_hosted", "destination_id": "275491372109884",
        "caption_digest": caption_digest_of(caption), "image_digest": null,
        "grant_id": "dpq_test_grant_01", "caption": caption,
    });
    let path = crate::store::app_records::record_db_path(dir.path(), install).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch(
        "CREATE TABLE app_social_effects(effect_id TEXT, frozen_json TEXT, state TEXT, digest TEXT, media_key TEXT)",
    )
    .unwrap();
    db.execute(
        "INSERT INTO app_social_effects VALUES(?,?,?,?,NULL)",
        rusqlite::params![
            effect_id,
            frozen.to_string(),
            "approved",
            crate::store::app_runs::material_digest(&frozen)
        ],
    )
    .unwrap();
    let material = super::store_material(dir.path(), &bound).unwrap();
    assert_eq!(material.caption, caption);
    // An effect id that names no install is refused, never read from
    // the main store.
    let mut forged = bound.clone();
    forged.cadence_effect_id = "sfx_zz_bad".into();
    assert_eq!(
        super::store_material(dir.path(), &forged).unwrap_err().code,
        "unknown_key"
    );
}

#[test]
fn credential_debug_redacts() {
    let credential = DeviceCredential::new("secret-material".into());
    assert_eq!(format!("{credential:?}"), "DeviceCredential(redacted)");
    assert!(credential
        .authorization()
        .unwrap()
        .contains("secret-material"));
}

#[test]
fn material_mismatch_fails_closed_before_any_door_call() {
    let frozen = binding();
    let wrong_caption = SendMaterial {
        caption: "Tampered caption.".into(),
        media_key: None,
    };
    assert!(check_material(&frozen, &wrong_caption).is_err());
    let wrong_media = SendMaterial {
        caption: "Harbour at dusk.".into(),
        media_key: Some("dp1.ws.con.00000000000000000000000000000000".into()),
    };
    assert!(check_material(&frozen, &wrong_media).is_err());
    assert!(check_material(&binding(), &material()).is_ok());
}

#[test]
fn door_codes_map_to_shared_vocabulary() {
    assert_eq!(
        door_refusal(409, "digest_mismatch", "m", false).code,
        "key_conflict"
    );
    assert_eq!(
        door_refusal(409, "content_mismatch", "m", false).code,
        "grant_binding_mismatch"
    );
    assert_eq!(
        door_refusal(403, "workspace_mismatch", "m", false).code,
        "cross_workspace"
    );
    assert_eq!(
        door_refusal(409, "send_disabled", "m", false).code,
        "send_disabled"
    );
    assert_eq!(
        door_refusal(404, "not_found", "m", true).code,
        "unknown_key"
    );
    assert_eq!(
        door_refusal(404, "not_found", "m", false).code,
        "wrong_connection"
    );
    assert_eq!(
        door_refusal(409, "grant_exhausted", "m", false).code,
        "grant_exhausted"
    );
    assert_eq!(
        door_refusal(409, "grant_revoked", "m", false).code,
        "grant_revoked"
    );
    // Unknown codes keep the door code verbatim with the door detail.
    let refusal = door_refusal(503, "weird_future_code", "boom", false);
    assert_eq!(refusal.code, "weird_future_code");
    assert!(refusal.detail.contains("weird_future_code"));
    assert!(refusal.detail.contains("boom"));
}

#[test]
fn execution_drift_and_forgery_are_ambiguity_not_refusal() {
    // The provider may still have posted under our key: reconcile,
    // never a terminal refusal, recovers the row — including when
    // the verdict document itself drifted versions.
    let binding = binding();
    let forged = json!({
        "version": "1",
        "result": {"key": binding.key, "decision": "approved",
            "executed": true, "status": "posted",
            "permalink": "https://example.test/p/1", "repeated": false},
        "destinationId": "999999999999999",
        "captionDigest": binding.caption_digest,
        "imageDigest": Value::Null,
    });
    assert!(matches!(
        execution_of(&binding, &forged),
        Err(Fault::Ambiguous)
    ));
    let drifted = json!({
        "version": "2",
        "result": {"key": binding.key, "decision": "approved",
            "executed": true, "status": "posted",
            "permalink": None::<String>, "repeated": false},
        "destinationId": binding.destination_id,
        "captionDigest": binding.caption_digest,
        "imageDigest": Value::Null,
    });
    assert!(matches!(
        execution_of(&binding, &drifted),
        Err(Fault::Ambiguous)
    ));
}

#[test]
fn preflight_decisions_gate_staging() {
    // Exactly `approved` stages; declined, pending and even granted
    // refuse with zero sends (AOS-94 permits only approved here).
    let binding = binding();
    let verdict = |decision: &str, executable: bool| {
        json!({
            "key": binding.key, "decision": decision, "executable": executable,
            "repeated": false, "destinationId": binding.destination_id,
            "captionDigest": binding.caption_digest, "imageDigest": Value::Null,
            "reason": Value::Null,
        })
    };
    assert_eq!(
        preflight_of(&binding, &verdict("approved", true)),
        Ok(false)
    );
    assert!(preflight_of(&binding, &verdict("granted", true)).is_err());
    assert!(preflight_of(&binding, &verdict("declined", false)).is_err());
    assert!(preflight_of(&binding, &verdict("pending", false)).is_err());
}
/// CAD-1291: the lookup is a read-only GET on the door's grants route,
/// scoped by destination; a malformed record fails closed.
#[test]
fn find_grant_reads_the_door_and_refuses_malformed_records() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let bodies = [
        r#"{"ok":true,"data":{"grants":[{"id":"dpq_ownergrant_001","kind":"standing","connectionId":"c","destinationId":"d","toolkit":"instagram","remainingToday":3,"revokedAt":null}]}}"#,
        r#"{"ok":true,"data":{"grants":[{"id":"nope"}]}}"#,
    ];
    let server = std::thread::spawn(move || {
        let mut lines = Vec::new();
        for body in bodies {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap();
            lines.push(
                String::from_utf8_lossy(&buf[..n])
                    .lines()
                    .next()
                    .unwrap()
                    .to_owned(),
            );
            let reply = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(reply.as_bytes()).unwrap();
        }
        lines
    });
    let sender = HttpPublishSender::new(
        &format!("http://127.0.0.1:{port}"),
        DeviceCredential::new("x".repeat(8)),
        test_resolver("c", None),
    )
    .unwrap();
    use super::super::publish::PublishSender;
    let found = sender.find_grant("1784").unwrap();
    assert_eq!(found[0].id, "dpq_ownergrant_001");
    assert_eq!(sender.find_grant("1784").unwrap_err().code, "refused");
    assert_eq!(
        sender.find_grant("a b/../x").unwrap_err().code,
        "bad_destination"
    );
    let lines = server.join().unwrap();
    assert!(
        lines[0].starts_with("GET /v1/runtime/connectors/publish/grants?destinationId=1784 "),
        "{}",
        lines[0]
    );
}
/// CAD-1291: a social draft effect freezes no grant id (the owner's
/// standing grant is found at send time), so the stored-material check
/// must not demand one; every other frozen field still has to match.
#[test]
fn social_draft_material_needs_no_frozen_grant_id() {
    let dir = tempfile::tempdir().unwrap();
    let install = "install-1";
    let effect_id = format!(
        "sfx_{}_{}",
        install
            .bytes()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
        "0".repeat(32)
    );
    let mut b = binding();
    b.source = super::super::publish::PublicationSource::SocialDraft {
        draft_id: "d1".into(),
        revision: 2,
    };
    b.cadence_effect_id = effect_id.clone();
    let frozen = json!({"idempotency_key": b.key, "effect_id": effect_id,
        "source":{"kind":"social_draft","draft_id":"d1","revision":2},
        "aos_connection_id": b.connection_id, "destination_id": b.destination_id,
        "caption_digest": b.caption_digest, "caption":"Harbour at dusk."});
    let path = crate::store::app_records::record_db_path(dir.path(), install).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE app_social_effects (effect_id TEXT, frozen_json TEXT, state TEXT, digest TEXT, media_key TEXT)",
    )
    .unwrap();
    db.execute(
        "INSERT INTO app_social_effects VALUES (?,?,?,?,NULL)",
        rusqlite::params![
            effect_id,
            frozen.to_string(),
            "approved",
            crate::store::app_runs::material_digest(&frozen)
        ],
    )
    .unwrap();
    let material = super::store_material(dir.path(), &b).unwrap();
    assert_eq!(material.caption, "Harbour at dusk.");
    // A drifted caption digest is still refused.
    let mut drifted = b.clone();
    drifted.caption_digest = "0".repeat(64);
    assert_eq!(
        super::store_material(dir.path(), &drifted)
            .unwrap_err()
            .code,
        "grant_binding_mismatch"
    );
}
