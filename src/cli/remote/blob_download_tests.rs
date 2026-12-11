use super::*;
use cadence_agent::{issue::Pm, wiki};
use std::io::Read;

fn plant(pm: &Pm, state: &std::path::Path, bytes: &[u8]) -> Value {
    let uploads = state.join(wiki::UPLOAD_DIR);
    std::fs::create_dir_all(&uploads).unwrap();
    let tmp = uploads.join("blob");
    std::fs::write(&tmp, bytes).unwrap();
    wiki::put_blob(
        pm,
        state,
        &wiki::Caller::Operator,
        "global/proof.bin",
        &tmp,
        None,
        None,
    )
    .unwrap()
}

#[test]
fn original_blob_bytes_are_assembled_and_verified_before_release() {
    for bytes in [
        Vec::new(),
        b"%PDF-1.4\nsynthetic original\n%%EOF\n".to_vec(),
        (0..100_000).map(|n| (n % 256) as u8).collect(),
    ] {
        let root = tempfile::tempdir().unwrap();
        let pm = Pm::init(&root.path().join("pm")).unwrap();
        let meta = plant(&pm, &root.path().join("state"), &bytes);
        let mut calls = 0;
        let mut spool = collect_remote_blob(&meta, |offset, rev| {
            calls += 1;
            wiki::read_range(
                &pm,
                &wiki::Caller::Operator,
                "global/proof.bin",
                wiki::BodyRange {
                    offset,
                    bytes: None,
                    rev: Some(rev),
                },
            )
        })
        .unwrap();
        let mut actual = Vec::new();
        spool.read_to_end(&mut actual).unwrap();
        assert_eq!(actual, bytes);
        if bytes.len() == 100_000 {
            assert!(calls > 1, "large binary must exercise continuation");
        }
    }
}

#[test]
fn corrupt_or_replaced_blob_cannot_be_released() {
    for replace_pointer in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let pm = Pm::init(&root.path().join("pm")).unwrap();
        let state = root.path().join("state");
        let bytes = vec![0xff; 100_000];
        let meta = plant(&pm, &state, &bytes);
        if !replace_pointer {
            let object = wiki::blobs_dir(&wiki::vault_dir(&pm).unwrap())
                .join(meta["sha256"].as_str().unwrap());
            std::fs::write(object, vec![0xfe; bytes.len()]).unwrap();
        }
        let mut calls = 0;
        let error = collect_remote_blob(&meta, |offset, rev| {
            if replace_pointer && calls == 1 {
                plant(&pm, &state, b"replacement");
            }
            calls += 1;
            wiki::read_range(
                &pm,
                &wiki::Caller::Operator,
                "global/proof.bin",
                wiki::BodyRange {
                    offset,
                    bytes: None,
                    rev: Some(rev),
                },
            )
        })
        .unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains(if replace_pointer {
                "revision"
            } else {
                "sha256"
            }),
            "{message}"
        );
    }
}

#[test]
fn oversized_range_with_valid_bytes_is_not_released() {
    use base64::Engine;
    let root = tempfile::tempdir().unwrap();
    let pm = Pm::init(&root.path().join("pm")).unwrap();
    let bytes = vec![0xff; 37_497];
    let meta = plant(&pm, &root.path().join("state"), &bytes);
    let error = collect_remote_blob(&meta, |offset, rev| {
        let mut page = wiki::read_range(
            &pm,
            &wiki::Caller::Operator,
            "global/proof.bin",
            wiki::BodyRange {
                offset,
                bytes: None,
                rev: Some(rev),
            },
        )?;
        // A peer ignores the native bound, but keeps the bytes and hash valid.
        page["data_base64"] = json!(base64::engine::general_purpose::STANDARD.encode(&bytes));
        page["range"]["end"] = json!(bytes.len());
        Ok(page)
    })
    .unwrap_err();
    assert!(error.to_string().contains("complete blob range"), "{error}");
}

#[test]
fn hosted_endpoint_routes_and_managed_refusal_hold() {
    let (verb, method, path, body) = endpoint_request_plan(&EndpointAction::Add {
        agent: "sales".into(),
        kind: "webhook".into(),
        slug: "orders".into(),
        project: None,
        workflow: None,
        target_kind: Some("inbox".into()),
        routine: None,
        auth_mode: Some("hmac_sha256".into()),
        allow_sender: vec![],
        rate_limit_rpm: Some(120),
        hold_capacity: None,
    })
    .unwrap();
    assert_eq!(verb, "endpoint add");
    assert_eq!(method, "POST");
    assert_eq!(path, "/api/endpoints");
    let payload = body.unwrap();
    assert_eq!(payload["agent_uid"], "sales");
    assert_eq!(payload["auth_mode"], "hmac_sha256");
    assert_eq!(payload["rate_limit_rpm"], 120);

    let (_, g_method, g_path, _) = endpoint_request_plan(&EndpointAction::Deliveries {
        id: "ep_abc123".into(),
        limit: 25,
    })
    .unwrap();
    assert_eq!(g_method, "GET");
    assert_eq!(g_path, "/api/endpoints/ep_abc123/deliveries?limit=25");

    let bad = endpoint_request_plan(&EndpointAction::Verify {
        id: "../escape".into(),
    })
    .unwrap_err();
    assert!(bad.to_string().contains("invalid endpoint id"), "{bad}");

    let target = RemoteTarget {
        org: "acme".into(),
        endpoint: "https://acme.cadencecloud.app".into(),
        org_id: "ws_1".into(),
        identity: Some(cadence_agent::remote_cli::CliIdentityPin {
            subject_id: "agt_1".into(),
            issuer: "https://api-v2.agenticos.hk".into(),
        }),
    };
    let managed = remote_endpoint(
        &target,
        &EndpointAction::List {
            agent: None,
            state: None,
        },
        10,
    )
    .unwrap_err();
    assert!(managed.to_string().contains("managed caller"), "{managed}");
}
