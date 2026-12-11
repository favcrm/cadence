//! Loopback device-door proofs for the approved CAD-979 contract. The
//! fake door speaks the real `POST /v1/runtime/connectors/media/import`
//! contract (raw bytes body, `connectionId`/`digest` query, bearer
//! `publish.send`, `200`+`{ok,data}` / error-status+`{ok,error}`
//! envelopes, magic-byte sniff, `readBack` echo). Nothing here is a live
//! call, real credential or provider fetch — and every named adversarial
//! case fails closed. The contract's six adversarial test names are the
//! ones below.

use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

const BEARER: &str = "cad979-device-secret";

fn sha_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn png_bytes() -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
    b.extend_from_slice(b"cad979-retained-image-bytes");
    b
}

fn jpeg_bytes() -> Vec<u8> {
    let mut b = b"\xff\xd8\xff\xe0".to_vec();
    b.extend_from_slice(b"cad979-jpeg");
    b
}

fn device_key(workspace: &str, connection: &str, digest: &str) -> String {
    format!("dp1.{workspace}.{connection}.{}", &digest[..32])
}

fn receipt(workspace: &str, connection: &str, mime: &str, bytes: &[u8]) -> Value {
    let digest = sha_hex(bytes);
    json!({
        "mediaKey": device_key(workspace, connection, &digest),
        "connectionId": connection,
        "digest": digest,
        "mime": mime,
        "sizeBytes": bytes.len(),
        "readBack": {"bytes": bytes.len(), "digest": digest},
    })
}

type DoorReply = tiny_http::Response<std::io::Cursor<Vec<u8>>>;

fn fail(status: u16, code: &str, message: &str) -> DoorReply {
    let body = json!({"ok": false, "error": {"code": code, "message": message}}).to_string();
    tiny_http::Response::from_string(body).with_status_code(status)
}

fn ok(data: &Value) -> DoorReply {
    tiny_http::Response::from_string(json!({"ok": true, "data": data}).to_string())
}

/// A raw body response the door controls fully — used for malformed and
/// oversized envelopes that are not well-formed JSON receipts.
fn raw(status: u16, body: &str) -> DoorReply {
    tiny_http::Response::from_string(body.to_string()).with_status_code(status)
}

#[derive(Clone)]
enum Mode {
    /// Honest import: gate scope, validate query+body, mint a receipt.
    Ok,
    /// Stall the connection so the client times out (ambiguous).
    Drop,
    /// Answer a fixed `{ok:false,error}` document regardless of input.
    Fixed(u16, &'static str),
    /// Answer a fixed status carrying a success-shaped `{ok:true,data}`
    /// body — models a forged/confused peer returning a valid-looking
    /// receipt on a redirect or error status. Only a real 2xx may carry
    /// it; the client's status gate must refuse the rest.
    SuccessBodyOn(u16),
    /// Answer an untrusted error whose code/message smuggle the bearer,
    /// a provider URL and a long tail.
    HostileError,
    /// Answer a body that is not valid JSON on a success status.
    MalformedBody,
    /// Answer `{ok:true}` with no `data`, and `{ok:true,data}` missing
    /// `readBack`, on a 200 — structurally invalid success envelopes.
    MissingData,
    /// Answer a body larger than the 64 KiB response cap.
    OverCap,
}

#[derive(Default)]
struct DoorState {
    scopes: Vec<String>,
    connections: Vec<String>,
    mode: Option<Mode>,
    import_calls: usize,
    last_body_len: usize,
    last_query: String,
    last_body: Vec<u8>,
    receipt_override: Option<Value>,
}

struct FakeDoor {
    addr: String,
    state: Arc<Mutex<DoorState>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

enum Answer {
    Reply(DoorReply),
    Stall,
}

impl FakeDoor {
    fn start() -> Self {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap().to_string();
        let state = Arc::new(Mutex::new(DoorState {
            scopes: vec!["publish.send".to_string()],
            mode: Some(Mode::Ok),
            ..Default::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let worker_state = state.clone();
        let worker_stop = stop.clone();
        let worker = thread::spawn(move || {
            while !worker_stop.load(Ordering::SeqCst) {
                let Ok(Some(mut request)) = server.recv_timeout(Duration::from_millis(50)) else {
                    continue;
                };
                let url = request.url().to_owned();
                let auth = request
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("Authorization"))
                    .map(|h| h.value.to_string())
                    .unwrap_or_default();
                let mut body = Vec::new();
                request.as_reader().read_to_end(&mut body).unwrap_or(0);
                let (path, query) = url.split_once('?').unwrap_or((url.as_str(), ""));
                let answer = {
                    let mut guard = worker_state.lock().unwrap();
                    guard.last_body_len = body.len();
                    guard.last_body = body.clone();
                    guard.last_query = query.to_owned();
                    Self::answer(
                        &mut guard,
                        &auth,
                        request.method().as_str(),
                        path,
                        query,
                        &body,
                    )
                };
                match answer {
                    Answer::Reply(r) => {
                        request.respond(r).unwrap();
                    }
                    Answer::Stall => {
                        thread::sleep(Duration::from_millis(400));
                    }
                }
            }
        });
        Self {
            addr,
            state,
            stop,
            worker: Some(worker),
        }
    }

    fn answer(
        guard: &mut DoorState,
        auth: &str,
        method: &str,
        path: &str,
        query: &str,
        body: &[u8],
    ) -> Answer {
        if auth != format!("Bearer {BEARER}") {
            return Answer::Reply(fail(401, "unauthorized", "bad credential"));
        }
        if method != "POST" || path != "/v1/runtime/connectors/media/import" {
            return Answer::Reply(fail(404, "not_found", "No such route."));
        }
        if !guard.scopes.iter().any(|s| s == "publish.send") {
            return Answer::Reply(fail(403, "insufficient_scope", "needs publish.send"));
        }
        match guard.mode.clone().unwrap_or(Mode::Ok) {
            Mode::Drop => {
                guard.import_calls += 1;
                Answer::Stall
            }
            Mode::Fixed(status, code) => {
                guard.import_calls += 1;
                Answer::Reply(fail(status, code, "door refusal"))
            }
            Mode::SuccessBodyOn(status) => {
                guard.import_calls += 1;
                let bytes = png_bytes();
                let data = receipt("ws_target", "con_ig", "image/png", &bytes);
                Answer::Reply(ok(&data).with_status_code(status))
            }
            Mode::HostileError => {
                guard.import_calls += 1;
                Answer::Reply(fail(
                    403,
                    &format!("insufficient_scope_{BEARER}"),
                    &format!(
                        "refused by https://provider.example/upload for {BEARER} {}",
                        "x".repeat(512)
                    ),
                ))
            }
            Mode::MalformedBody => {
                guard.import_calls += 1;
                Answer::Reply(raw(200, "{not json at all"))
            }
            Mode::MissingData => {
                guard.import_calls += 1;
                Answer::Reply(raw(200, "{\"ok\":true}"))
            }
            Mode::OverCap => {
                guard.import_calls += 1;
                // A valid-looking success envelope padded past the cap.
                let data = receipt("ws_target", "con_ig", "image/png", &png_bytes());
                let mut body = json!({"ok":true,"data":data}).to_string();
                body.push_str(&" ".repeat((IMPORT_RESPONSE_CAP + 1024) as usize));
                Answer::Reply(raw(200, &body))
            }
            Mode::Ok => {
                guard.import_calls += 1;
                let mut conn = "";
                let mut dig = "";
                for pair in query.split('&') {
                    if let Some((k, v)) = pair.split_once('=') {
                        match k {
                            "connectionId" => conn = v,
                            "digest" => dig = v,
                            _ => {}
                        }
                    }
                }
                if conn.is_empty() || dig.len() != 64 {
                    return Answer::Reply(fail(400, "invalid_request", "need conn+digest"));
                }
                if !guard.connections.iter().any(|c| c == conn) {
                    return Answer::Reply(fail(404, "not_found", "No such connection."));
                }
                if sha_hex(body) != dig {
                    return Answer::Reply(fail(409, "digest_mismatch", "bytes != digest"));
                }
                let mime = if body.starts_with(b"\xff\xd8\xff") {
                    "image/jpeg"
                } else {
                    "image/png"
                };
                let data = guard
                    .receipt_override
                    .clone()
                    .unwrap_or_else(|| receipt("ws_target", conn, mime, body));
                Answer::Reply(ok(&data))
            }
        }
    }

    fn importer(&self) -> MediaImporter {
        MediaImporter::new(
            &format!("http://{}", self.addr),
            DeviceCredential::new(BEARER.into()),
        )
        .expect("loopback importer")
    }

    fn state(&self) -> std::sync::MutexGuard<'_, DoorState> {
        self.state.lock().unwrap()
    }
}

impl Drop for FakeDoor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

// ---------- the contract's six adversarial tests ----------

/// I2 — a receipt exists only on a real 2xx success status.
#[test]
fn cad979_import_success_body_requires_success_http_status() {
    // Happy path: a genuine 200 + well-formed receipt mints the key.
    let door = FakeDoor::start();
    door.state().connections.push("con_ig".into());
    let bytes = png_bytes();
    let r = door
        .importer()
        .import("con_ig", "image/png", &bytes)
        .unwrap();
    let digest = sha_hex(&bytes);
    assert_eq!(r.digest, digest);
    assert_eq!(r.media_key, device_key("ws_target", "con_ig", &digest));
    assert_eq!(door.state().import_calls, 1);

    // Forged success bodies on non-2xx statuses never mint a receipt:
    // a refusal status (403) is honoured as a refusal, a redirect (302)
    // is drift — both refuse, neither returns a key.
    for status in [403u16, 302u16] {
        let door = FakeDoor::start();
        door.state().connections.push("con_ig".into());
        door.state().mode = Some(Mode::SuccessBodyOn(status));
        let err = door
            .importer()
            .import("con_ig", "image/png", &png_bytes())
            .unwrap_err();
        // Without the status allowlist a forged `ok:true` body on 403/302
        // would have been returned as a receipt.
        assert_ne!(err.code, "", "status {status} must not mint a receipt");
        assert_eq!(door.state().import_calls, 1, "status {status}: one POST");
    }
}

/// I3 — upstream code/message text never enters a refusal; the bearer,
/// a provider URL and oversize text are all dropped.
#[test]
fn cad979_import_error_never_echoes_credential_url_or_text() {
    let door = FakeDoor::start();
    door.state().connections.push("con_ig".into());
    door.state().mode = Some(Mode::HostileError);
    let err = door
        .importer()
        .import("con_ig", "image/png", &png_bytes())
        .unwrap_err();
    assert_eq!(err.code, "refused", "unknown door code fails closed");
    for needle in [BEARER, "provider.example", "upload", "xxxxx"] {
        assert!(
            !err.code.contains(needle) && !err.detail.contains(needle),
            "refusal leaked untrusted door text: {needle}"
        );
    }
    // The fixed-vocabulary mapping still preserves the refusal's meaning:
    // a genuine insufficient_scope (bearer-unrelated) maps to grant_mismatch.
    let door2 = FakeDoor::start();
    door2.state().scopes = vec!["read".into()];
    door2.state().connections.push("con_ig".into());
    let err2 = door2
        .importer()
        .import("con_ig", "image/png", &png_bytes())
        .unwrap_err();
    assert_eq!(err2.code, "grant_mismatch");
    assert!(!err2.detail.contains(BEARER));
}

/// I1 — only bounded retained jpeg/png bytes with a matching signature
/// reach the wire; every other input refuses before a POST.
#[test]
fn cad979_import_bad_input_never_reaches_the_wire() {
    let door = FakeDoor::start();
    door.state().connections.push("con_ig".into());
    let importer = door.importer();
    for (mime, bytes, conn, want) in [
        // Declared type outside the jpeg/png allowlist.
        ("image/webp", png_bytes(), "con_ig", "bad_image_digest"),
        // Empty body.
        ("image/png", Vec::new(), "con_ig", "bad_image_digest"),
        // Over the retained-custody (2 MiB) bound.
        (
            "image/png",
            vec![0u8; IMPORT_MAX_BYTES + 1],
            "con_ig",
            "bad_image_digest",
        ),
        // Declared png over jpeg bytes — signature/label mismatch.
        ("image/png", jpeg_bytes(), "con_ig", "bad_image_digest"),
        // Declared jpeg over png bytes.
        ("image/jpeg", png_bytes(), "con_ig", "bad_image_digest"),
        // Declared png over arbitrary non-image bytes — no signature.
        (
            "image/png",
            b"not an image at all".to_vec(),
            "con_ig",
            "bad_image_digest",
        ),
        // Malformed connection id.
        ("image/png", png_bytes(), "con ig!!", "bad_connection"),
    ] {
        assert_eq!(
            importer.import(conn, mime, &bytes).unwrap_err().code,
            want,
            "input {mime}/{conn} must refuse before the door"
        );
    }
    assert_eq!(door.state().import_calls, 0, "invalid input never posted");
}

/// I2 — a receipt is refused when any echoed field (connection, digest,
/// mime, size, readBack, or the key binding) differs from the upload,
/// and the client never re-POSTs to "confirm".
#[test]
fn cad979_import_forged_receipt_fails_closed_single_post() {
    // Each forgery mutates the honest receipt; a plain enum + one
    // mutator keeps the cases readable and avoids an array of distinct
    // closure types.
    #[derive(Clone, Copy)]
    enum Forge {
        WrongConnection,
        WrongDigest,
        WrongMime,
        WrongSize,
        KeyOtherConnection,
        KeyOtherDigest,
        KeyNotDevice,
        ReadBackBytes,
        ReadBackDigest,
        MissingReadBack,
    }
    fn forge(receipt: &mut Value, which: Forge) {
        match which {
            Forge::WrongConnection => receipt["connectionId"] = json!("con_other"),
            Forge::WrongDigest => receipt["digest"] = json!("0".repeat(64)),
            Forge::WrongMime => receipt["mime"] = json!("image/gif"),
            Forge::WrongSize => receipt["sizeBytes"] = json!(1),
            Forge::KeyOtherConnection => {
                receipt["mediaKey"] =
                    json!("dp1.ws_target.con_other.9f86d081884c7d659a2feaa0c55ad01")
            }
            Forge::KeyOtherDigest => {
                receipt["mediaKey"] = json!("dp1.ws_target.con_ig.00000000000000000000000000000000")
            }
            Forge::KeyNotDevice => receipt["mediaKey"] = json!("r2://bucket/object with spaces"),
            Forge::ReadBackBytes => receipt["readBack"]["bytes"] = json!(1),
            Forge::ReadBackDigest => receipt["readBack"]["digest"] = json!("0".repeat(64)),
            Forge::MissingReadBack => {
                receipt.as_object_mut().unwrap().remove("readBack");
            }
        }
    }
    let cases = [
        ("wrong connection", Forge::WrongConnection),
        ("wrong digest echo", Forge::WrongDigest),
        ("wrong mime", Forge::WrongMime),
        ("wrong size", Forge::WrongSize),
        ("key names other connection", Forge::KeyOtherConnection),
        ("key names other digest", Forge::KeyOtherDigest),
        ("key not a device key", Forge::KeyNotDevice),
        ("readBack bytes drift", Forge::ReadBackBytes),
        ("readBack digest drift", Forge::ReadBackDigest),
        ("missing readBack", Forge::MissingReadBack),
    ];
    for (label, which) in cases {
        let door = FakeDoor::start();
        door.state().connections.push("con_ig".into());
        let bytes = png_bytes();
        let mut bad = receipt("ws_target", "con_ig", "image/png", &bytes);
        forge(&mut bad, which);
        door.state().receipt_override = Some(bad);
        let err = door
            .importer()
            .import("con_ig", "image/png", &bytes)
            .unwrap_err();
        assert!(
            matches!(
                err.code.as_str(),
                "grant_binding_mismatch" | "key_conflict" | "bad_image_digest" | "bad_effect"
            ),
            "{label} should refuse, got {}",
            err.code
        );
        assert_eq!(door.state().import_calls, 1, "{label}: one POST only");
    }
}

/// I2 — a malformed or structure-invalid success envelope never yields a
/// receipt; it surfaces as an uncertain refusal.
#[test]
fn cad979_import_malformed_envelope_never_yields_receipt() {
    for (label, mode) in [
        ("non-JSON body", Mode::MalformedBody),
        ("ok:true missing data", Mode::MissingData),
    ] {
        let door = FakeDoor::start();
        door.state().connections.push("con_ig".into());
        door.state().mode = Some(mode);
        let err = door
            .importer()
            .import("con_ig", "image/png", &png_bytes())
            .unwrap_err();
        assert_eq!(
            err.code, "refused",
            "{label}: malformed envelope stays an uncertain refusal"
        );
        assert!(
            err.detail.contains("uncertain"),
            "{label}: names an uncertain outcome, got {}",
            err.detail
        );
        assert_eq!(door.state().import_calls, 1, "{label}: one POST");
    }
    // A readBack-missing receipt also fails at receipt_of, not the
    // envelope reader — already covered by forged_receipt missing-readBack.
}

/// I2 — a body over the 64 KiB response cap never yields a receipt even
/// when it begins as a valid success envelope.
#[test]
fn cad979_import_response_over_cap_never_yields_receipt() {
    let door = FakeDoor::start();
    door.state().connections.push("con_ig".into());
    door.state().mode = Some(Mode::OverCap);
    let err = door
        .importer()
        .import("con_ig", "image/png", &png_bytes())
        .unwrap_err();
    // The cap makes the read fail; the outcome is an uncertain refusal,
    // not a receipt and not a parsed error.
    assert_eq!(err.code, "refused");
    assert!(err.detail.contains("uncertain"));
    assert_eq!(door.state().import_calls, 1);
}

// ---------- supporting (non-contract-named) proofs ----------

/// Ambiguity is never evidence and never a second POST: 5xx and stalls.
#[test]
fn cad979_import_5xx_and_stall_stay_ambiguous_single_shot() {
    let door = FakeDoor::start();
    door.state().connections.push("con_ig".into());
    door.state().mode = Some(Mode::Fixed(503, "capability_unavailable"));
    let err = door
        .importer()
        .import("con_ig", "image/png", &png_bytes())
        .unwrap_err();
    assert_eq!(err.code, "refused");
    assert!(err.detail.contains("uncertain"), "5xx stays ambiguous");
    assert_eq!(door.state().import_calls, 1, "no retry POST");

    let door2 = FakeDoor::start();
    door2.state().connections.push("con_ig".into());
    door2.state().mode = Some(Mode::Drop);
    let importer = MediaImporter::with_timeout(
        &format!("http://{}", door2.addr),
        DeviceCredential::new(BEARER.into()),
        Duration::from_millis(200),
    )
    .unwrap();
    let err = importer
        .import("con_ig", "image/png", &png_bytes())
        .unwrap_err();
    assert_eq!(err.code, "refused");
    assert!(err.detail.contains("uncertain"), "stall stays ambiguous");
}

/// A genuine wrong-scope and wrong-credential refusal, and the wire
/// carries no workspace field or secret outside the Authorization header.
#[test]
fn cad979_import_scope_credential_and_wire_hygiene() {
    // Wrong scope → definitive grant_mismatch refusal at the door.
    let door = FakeDoor::start();
    door.state().scopes = vec!["read".into()];
    door.state().connections.push("con_ig".into());
    let err = door
        .importer()
        .import("con_ig", "image/png", &png_bytes())
        .unwrap_err();
    assert_eq!(err.code, "grant_mismatch");

    // Unknown credential → 401 unauthorized → refused.
    let door2 = FakeDoor::start();
    door2.state().connections.push("con_ig".into());
    let bad = MediaImporter::new(
        &format!("http://{}", door2.addr),
        DeviceCredential::new("wrong-secret".into()),
    )
    .unwrap();
    assert_eq!(
        bad.import("con_ig", "image/png", &png_bytes())
            .unwrap_err()
            .code,
        "refused"
    );

    // A good import carries connectionId+digest as query and raw bytes as
    // body; the secret is only in Authorization, and no workspace field
    // exists anywhere.
    let door3 = FakeDoor::start();
    door3.state().connections.push("con_ig".into());
    door3
        .importer()
        .import("con_ig", "image/png", &png_bytes())
        .unwrap();
    let g = door3.state();
    assert!(!g.last_query.contains("workspace"), "no workspace in query");
    assert!(!g.last_query.contains(BEARER), "secret never in query");
    assert!(
        !String::from_utf8_lossy(&g.last_body).contains(BEARER),
        "secret never in body"
    );
}
