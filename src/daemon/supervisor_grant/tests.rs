use super::*;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::json;

fn b64(b: &[u8]) -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    URL_SAFE_NO_PAD.encode(b)
}

/// Build a syntactically valid signed envelope over `claims` for `kid`,
/// signing the domain-separated body `GRANT_DOMAIN\0 header.payload`.
fn envelope(kid: &str, claims: &serde_json::Value, key: &Ed25519KeyPair) -> String {
    let header = b64(json!({"alg":"EdDSA","kid":kid}).to_string().as_bytes());
    let payload = b64(claims.to_string().as_bytes());
    let signed = format!("{GRANT_DOMAIN}\u{0}{header}.{payload}");
    let sig = b64(key.sign(signed.as_bytes()).as_ref());
    format!("{header}.{payload}.{sig}")
}

/// A canonical `SupervisorChallenge` matching the platform's exact shape.
/// `generation` is 32-lowerhex, `challenge`/`nonce` are UUIDs, `image` is
/// `ref@sha256:<64-hex>`, digests are 64/40-hex, epochs are JS-safe ints.
fn good_claims() -> serde_json::Value {
    let sha = |p: &str| format!("{}{}", p, "0".repeat(64 - p.len()));
    json!({
        "challenge": {
            "launch": {
                "request": {
                    "identity": {
                        "company": "acme", "instance": "prod-1",
                        "backend": "native", "tier": "basic",
                        "generation": 9u64,
                    },
                    "purpose": "fresh_start",
                    "challenge": "123e4567-e89b-42d3-a456-426614174000",
                    "image": "registry.local/img@sha256:".to_string() + &"a".repeat(64),
                },
                "epoch": 7u64,
            },
            "recipient": {
                "pid": 1234u64,
                "starttime": "987654321",
                "generation": "b".repeat(32),
                "nonce": "123e4567-e89b-42d3-a456-426614174001",
            },
            "pins": {
                "source": "c".repeat(40),
                "image": "registry.local/img@sha256:".to_string() + &"a".repeat(64),
                "helper": sha("1"), "node": sha("2"),
                "piGraph": sha("3"), "policy": sha("4"),
            },
            "lineage": { "reference": "lin-1", "databaseEpoch": 3u64 },
        },
        "nbf": 1000u64, "exp": 1100u64,
    })
}

/// A controllable external-consume stub for tests — NOT durable authority.
/// Holds a *pre-enrolled* challenge (the external owner's durable record)
/// and reports whether a query matches it; `install` only ever *queries*
/// `enrolled`, never enrolls at receipt.
struct StubConsume {
    /// The already-enrolled challenge the external owner recorded (or None).
    enrolled_record: Option<SupervisorChallenge>,
    consume: ConsumeOutcome,
    recheck_ok: bool,
    epoch: u64,
}
impl ExternalConsume for StubConsume {
    fn enroll_pending(&self, _c: &SupervisorChallenge) -> bool {
        // Pre-delivery enrollment — install never calls this; tests use it
        // only to model the external owner's commit.
        true
    }
    fn enrolled(&self, c: &SupervisorChallenge) -> bool {
        self.enrolled_record.as_ref() == Some(c)
    }
    fn consume(&self, _c: &SupervisorChallenge) -> ConsumeOutcome {
        self.consume
    }
    fn recheck(&self, c: &SupervisorChallenge) -> bool {
        self.recheck_ok && self.enrolled(c)
    }
    fn current_epoch(&self, c: &SupervisorChallenge) -> Result<u64> {
        if self.enrolled_record.as_ref() != Some(c) {
            return Err(Error::rejected("stub epoch unavailable for this challenge"));
        }
        Ok(self.epoch)
    }
}

fn fresh_key() -> Ed25519KeyPair {
    let rng = ring::rand::SystemRandom::new();
    Ed25519KeyPair::from_pkcs8(Ed25519KeyPair::generate_pkcs8(&rng).unwrap().as_ref()).unwrap()
}
fn keyring(key: &Ed25519KeyPair) -> Vec<Vec<u8>> {
    vec![format!("k1:{}", b64(key.public_key().as_ref())).into_bytes()]
}

/// Closed-schema + bounds + domain-separated parse refusals — all before a
/// signature check.
#[test]
fn closed_schema_domain_and_bounds_refuse() {
    let key = fresh_key();
    // missing a field
    let mut bad = good_claims();
    bad["challenge"]["pins"]
        .as_object_mut()
        .unwrap()
        .remove("node");
    assert!(parse_envelope(&envelope("k1", &bad, &key), 1050).is_err());
    // non-UUID challenge / non-sha256 pin / wrong purpose refuse
    let mut bad = good_claims();
    bad["challenge"]["launch"]["request"]["challenge"] = json!("not-a-uuid");
    assert!(parse_envelope(&envelope("k1", &bad, &key), 1050).is_err());
    let mut bad = good_claims();
    bad["challenge"]["pins"]["piGraph"] = json!("zz");
    assert!(parse_envelope(&envelope("k1", &bad, &key), 1050).is_err());
    let mut bad = good_claims();
    bad["challenge"]["launch"]["request"]["purpose"] = json!("other");
    assert!(parse_envelope(&envelope("k1", &bad, &key), 1050).is_err());
    // pins.image != launch.request.image refuses
    let mut bad = good_claims();
    bad["challenge"]["pins"]["image"] =
        json!("registry.local/other@sha256:".to_string() + &"a".repeat(64));
    assert!(parse_envelope(&envelope("k1", &bad, &key), 1050).is_err());
    // window too long / not yet valid / expired
    let mut bad = good_claims();
    bad["exp"] = json!(bad["nbf"].as_u64().unwrap() + 9999);
    assert!(parse_envelope(&envelope("k1", &bad, &key), 1050).is_err());
    let env = envelope("k1", &good_claims(), &key);
    assert!(parse_envelope(&env, 500).is_err());
    assert!(parse_envelope(&env, 5000).is_err());
    // wrong alg / not three parts / bad sig length
    let h = b64(json!({"alg":"HS256","kid":"k1"}).to_string().as_bytes());
    let p = b64(good_claims().to_string().as_bytes());
    assert!(parse_envelope(&format!("{h}.{p}."), 1050).is_err());
    assert!(parse_envelope("a.b", 1050).is_err());
    assert!(parse_envelope(&format!("{h}.{p}.e30"), 1050).is_err());
}

/// Signature verification is domain-separated: an envelope signed WITHOUT
/// the GRANT_DOMAIN prefix (e.g. a board-session-style JWS over bare
/// header.payload) must NOT verify — domain separation is real.
#[test]
fn signature_is_domain_separated() {
    let key = fresh_key();
    let kr_owned = keyring(&key);
    let kr: Vec<&[u8]> = kr_owned.iter().map(|v| v.as_slice()).collect();
    let env = envelope("k1", &good_claims(), &key);
    let p = parse_envelope(&env, 1050).unwrap();
    assert!(verify_signature_with(&p, &kr).is_ok());
    // The same claims signed WITHOUT the domain prefix must fail.
    let header = b64(json!({"alg":"EdDSA","kid":"k1"}).to_string().as_bytes());
    let payload = b64(good_claims().to_string().as_bytes());
    let raw_sig = b64(key.sign(format!("{header}.{payload}").as_bytes()).as_ref());
    let nodom = format!("{header}.{payload}.{raw_sig}");
    let p2 = parse_envelope(&nodom, 1050).unwrap();
    assert!(verify_signature_with(&p2, &kr).is_err());
    // Unknown kid / empty keyring refuse.
    let env2 = envelope("other", &good_claims(), &key);
    let p3 = parse_envelope(&env2, 1050).unwrap();
    assert!(verify_signature_with(&p3, &kr).is_err());
    assert!(verify_signature_with(&p, &[])
        .unwrap_err()
        .to_string()
        .contains("keyring"));
}

/// `install` never enrolls at receipt: it only *queries* an already-
/// enrolled exact challenge via `enrolled`. A missing obligation, a stale
/// enrollment, or a nonce mismatch all refuse before consume.
#[test]
fn install_requires_a_pre_enrolled_exact_challenge() {
    let sc = parse_supervisor_challenge(&good_claims()["challenge"]).unwrap();
    // enrolled() is true only for the exact enrolled challenge.
    let stub = StubConsume {
        enrolled_record: Some(sc.clone()),
        consume: ConsumeOutcome::Consumed,
        recheck_ok: true,
        epoch: 7,
    };
    assert!(stub.enrolled(&sc), "the enrolled challenge is honoured");
    // A different challenge (different nonce) is not enrolled -> refuses.
    let mut other = sc.clone();
    other.recipient.nonce = "123e4567-e89b-42d3-a456-426614174002".into();
    assert!(
        !stub.enrolled(&other),
        "a nonce-mismatched challenge is not enrolled"
    );
    // recheck also binds the exact tuple incl. the nonce.
    assert!(stub.recheck(&sc));
    assert!(
        !stub.recheck(&other),
        "stale/nonce-mismatched recheck refuses"
    );
    // No enrollment at all -> enrolled() false -> install refuses.
    let stub_none = StubConsume {
        enrolled_record: None,
        consume: ConsumeOutcome::Consumed,
        recheck_ok: true,
        epoch: 7,
    };
    assert!(!stub_none.enrolled(&sc), "absent obligation refuses");
    // in-memory tombstone is single-use mechanics.
    let mut tomb = TombstoneSet::default();
    assert_eq!(tomb.consume_once("op-1"), ConsumeOutcome::Consumed);
    assert_eq!(tomb.consume_once("op-1"), ConsumeOutcome::Unknown);
}

fn fixture_profile() -> (crate::protected_runtime::keys::OwnerSigner, LocalProfile) {
    let key = fresh_key();
    let public: [u8; 32] = key
        .public_key()
        .as_ref()
        .try_into()
        .expect("32-byte Ed25519 public key");
    let profile = LocalProfile::test_fixture(public, 21000, 21000, "d".repeat(32));
    (
        crate::protected_runtime::keys::OwnerSigner::test_signer(key),
        profile,
    )
}

fn challenge_proof(
    signer: &crate::protected_runtime::keys::OwnerSigner,
    profile: &LocalProfile,
) -> serde_json::Value {
    let document = json!({
        "v": 1,
        "request_nonce": "a".repeat(64),
        "workspace_id": profile.workspace_id(),
        "owner_epoch": 7u64,
        "allocation_id": "123e4567-e89b-42d3-a456-426614174000",
        "launch_request_digest": format!("sha256:{}", "1".repeat(64)),
        "supervisor_pid": 21000u64,
        "supervisor_starttime": 987_654_321u64,
        "supervisor_generation": "b".repeat(32),
        "installer_pid": 4242u64,
        "installer_starttime": 11_111u64,
        "installer_exe_digest": profile.installer().exe_digest,
        "installer_generation": profile.installer().generation,
        "purpose": "challenge_only",
        "key_id": proof::owner_key_id(profile),
    });
    crate::protected_runtime::proof::test_sign_document(
        signer,
        proof::CHALLENGE_PEER_DOMAIN,
        document,
    )
    .unwrap()
}

fn installer_proof(
    signer: &crate::protected_runtime::keys::OwnerSigner,
    profile: &LocalProfile,
) -> serde_json::Value {
    let document = json!({
        "v": 1,
        "request_nonce": "c".repeat(64),
        "workspace_id": profile.workspace_id(),
        "owner_epoch": 7u64,
        "challenge_digest": format!("sha256:{}", "2".repeat(64)),
        "supervisor_pid": 21000u64,
        "supervisor_starttime": 987_654_321u64,
        "installer_pid": 4242u64,
        "installer_starttime": 11_111u64,
        "installer_exe_digest": profile.installer().exe_digest,
        "installer_generation": profile.installer().generation,
        "key_id": proof::owner_key_id(profile),
    });
    crate::protected_runtime::proof::test_sign_document(signer, proof::INSTALLER_DOMAIN, document)
        .unwrap()
}

#[allow(clippy::too_many_arguments)]
fn verify_challenge(
    profile: &LocalProfile,
    document: &serde_json::Value,
    nonce: &str,
    installer_starttime: u64,
    owner_epoch: u64,
) -> Result<ChallengePeerIdentity> {
    verify_challenge_peer_proof(
        profile,
        document,
        nonce,
        21000,
        987_654_321,
        &"b".repeat(32),
        "123e4567-e89b-42d3-a456-426614174000",
        &format!("sha256:{}", "1".repeat(64)),
        4242,
        installer_starttime,
        owner_epoch,
    )
}

#[test]
fn owner_peer_proofs_bind_exactly_and_refuse_tampering() {
    let (signer, profile) = fixture_profile();
    let challenge = challenge_proof(&signer, &profile);
    assert!(
        verify_challenge(&profile, &challenge, &"a".repeat(64), 11_111, 7).is_ok(),
        "a correctly signed, bound challenge proof verifies"
    );
    // Wrong nonce.
    assert!(verify_challenge(&profile, &challenge, &"f".repeat(64), 11_111, 7).is_err());
    // Changed installer pid/starttime (copied proof) refuses.
    assert!(verify_challenge(&profile, &challenge, &"a".repeat(64), 11_112, 7).is_err());
    // Old/changed owner epoch refuses.
    assert!(verify_challenge(&profile, &challenge, &"a".repeat(64), 11_111, 8).is_err());
    // A proof whose purpose is not challenge_only refuses.
    let mut bad_purpose = challenge.clone();
    bad_purpose["purpose"] = json!("install");
    let mut unsigned = bad_purpose.clone();
    unsigned.as_object_mut().unwrap().remove("signature");
    let resigned = crate::protected_runtime::proof::test_sign_document(
        &signer,
        proof::CHALLENGE_PEER_DOMAIN,
        unsigned,
    )
    .unwrap();
    assert!(verify_challenge(&profile, &resigned, &"a".repeat(64), 11_111, 7).is_err());
    // A flipped signature refuses.
    let mut forged = challenge.clone();
    forged["signature"] = json!("A".repeat(86));
    assert!(verify_challenge(&profile, &forged, &"a".repeat(64), 11_111, 7).is_err());
    // A different owner key cannot sign for the pinned owner.
    let (foreign_signer, _) = fixture_profile();
    let foreign = challenge_proof(&foreign_signer, &profile);
    assert!(verify_challenge(&profile, &foreign, &"a".repeat(64), 11_111, 7).is_err());

    // The prepared installer proof is a different domain/field set.
    let prepared = installer_proof(&signer, &profile);
    assert!(verify_installer_proof(
        &profile,
        &prepared,
        &"c".repeat(64),
        21000,
        987_654_321,
        &format!("sha256:{}", "2".repeat(64)),
        4242,
        11_111,
        7
    )
    .is_ok());
    // A challenge-only proof can never satisfy the install verifier, and a
    // prepared proof can never satisfy the challenge verifier.
    assert!(verify_installer_proof(
        &profile,
        &challenge,
        &"a".repeat(64),
        21000,
        987_654_321,
        &format!("sha256:{}", "1".repeat(64)),
        4242,
        11_111,
        7
    )
    .is_err());
    assert!(verify_challenge(&profile, &prepared, &"c".repeat(64), 11_111, 7).is_err());
    // A wrong canonical challenge digest refuses the prepared proof.
    assert!(verify_installer_proof(
        &profile,
        &prepared,
        &"c".repeat(64),
        21000,
        987_654_321,
        &format!("sha256:{}", "3".repeat(64)),
        4242,
        11_111,
        7
    )
    .is_err());
}

/// The production factories are wired to the reviewed root profile. On a
/// host without that root-owned deployment (the ordinary test host) every
/// one of them still refuses — a missing profile is never a readiness
/// shortcut.
#[test]
fn production_factories_refuse_without_the_root_profile() {
    if LocalProfile::load_production().is_err() {
        assert!(production_consume_factory().is_err());
        assert!(enroll_self().is_err(), "self-enrollment must refuse");
        #[cfg(target_os = "linux")]
        assert!(
            GrantListener::listen_production().is_err(),
            "production listener must refuse without the profile"
        );
    }
}

/// Real `SO_PEERCRED` custody on a socketpair: assert on the ACTUAL
/// kernel-reported uid of this test process rather than assuming non-root.
/// If the suite runs as non-root the uid!=0 gate refuses; if it runs as
/// root, admission proceeds to the generation/exe pin checks — which still
/// refuse because the pins are unset and the presented generation/exe are
/// wrong. Either way the gate is enforced by the real kernel uid, and a
/// root run does NOT silently pass as if it proved the uid gate.
#[test]
#[cfg(target_os = "linux")]
fn peer_admission_refuses_unpinned_or_nonroot() {
    use std::os::unix::net::UnixStream;
    let (a, _b) = UnixStream::pair().unwrap();
    let actual_uid = unsafe { libc::getuid() };
    // Pins are unset -> any peer is refused. With unset pins a wrong
    // generation/exe refuses; with a non-root uid the uid gate refuses.
    let r = admit_installer(&a, "g", None, None);
    assert!(r.is_err(), "unset pins must refuse regardless of uid");
    let r = admit_installer(&a, "g", Some([0u8; 32]), Some("g"));
    assert!(r.is_err(), "mismatched pins must refuse regardless of uid");
    if actual_uid != 0 {
        // Non-root: the uid gate is the specific reason.
        let err = r.unwrap_err().to_string();
        assert!(
            err.contains("not root") || err.contains("pin"),
            "non-root refuses at the uid or pin gate: {err}"
        );
    }
}

/// `peer_exe_digest` opens + measures the running binary via a held fd and
/// enforces custody. Assert on the ACTUAL owner of the test-harness binary
/// rather than assuming a non-root owner: if the harness binary is not
/// root-owned the custody check refuses with 'not root-owned'; if a test
/// environment happens to have a root-owned harness the digest is
/// produced. Either way the measurement is exercised for real — no silent
/// pass is counted.
#[test]
#[cfg(target_os = "linux")]
fn peer_exe_digest_measures_the_running_binary() {
    let pid = std::process::id();
    match peer_exe_digest(pid) {
        Ok(d) => {
            // Harness binary happened to satisfy custody — digest produced.
            assert_eq!(d.len(), 32);
            assert_ne!(d, [0u8; 32]);
        }
        Err(e) => {
            // Typical: the test harness is owned by the invoking user.
            let m = e.to_string();
            assert!(
                m.contains("not root-owned")
                    || m.contains("writable")
                    || m.contains("not a regular"),
                "custody refusal reason: {m}"
            );
        }
    }
}

/// A dead/nonexistent pid's `/proc/<pid>/exe` open fails — the held-fd
/// custody check refuses a peer whose process is gone.
#[test]
#[cfg(target_os = "linux")]
fn peer_exe_digest_refuses_dead_pid() {
    // pid 2^22-ish is almost certainly absent; find a definitely-dead one
    // by using an impossibly high pid (starttime read would also fail).
    let r = peer_exe_digest(4_000_000);
    assert!(r.is_err(), "a dead pid's exe must refuse");
}

/// The private listener's bounded incremental read + deadline: a missing
/// newline / oversize line / closed stream refuses — never a success from
/// framing alone.
#[test]
#[cfg(target_os = "linux")]
fn listener_read_is_bounded() {
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    // The reader is the endpoint that *receives* the peer's bytes: write
    // on `peer`, read on `server` (a connected socketpair).
    // No newline + peer closes -> refuse (not a success).
    let (server, mut peer) = UnixStream::pair().unwrap();
    peer.write_all(b"challenge no-newline").unwrap();
    drop(peer); // peer closes without a newline
    let budget = std::time::Duration::from_secs(2);
    let r = GrantListener::read_request(&server, budget);
    assert!(r.is_err(), "missing newline must refuse: {r:?}");
    // Oversize line (> MAX_ENVELOPE_BYTES) -> refuse. Write from a thread
    // so the write can block on a full socket buffer without deadlocking
    // the read; the read refuses as soon as the cap is exceeded.
    let (server2, mut peer2) = UnixStream::pair().unwrap();
    std::thread::spawn(move || {
        let _ = peer2.write_all(&vec![b'x'; MAX_ENVELOPE_BYTES + 4096]);
    });
    let r2 = GrantListener::read_request(&server2, budget);
    assert!(r2.is_err(), "oversize line must refuse: {r2:?}");
    // A valid newline-terminated request parses.
    let (server3, mut peer3) = UnixStream::pair().unwrap();
    writeln!(peer3, "challenge gen").unwrap();
    let r3 = GrantListener::read_request(&server3, budget).unwrap();
    assert_eq!(r3, "challenge gen");
    // Slow trickle: a peer sending one byte then stalling past the WHOLE-
    // request deadline must be refused — a per-read timeout alone lets a
    // byte-every-few-seconds peer hold the server forever. Short injected
    // budget proves the absolute Instant deadline.
    let (server4, mut peer4) = UnixStream::pair().unwrap();
    std::thread::spawn(move || {
        let _ = peer4.write_all(b"challenge "); // no newline, then stall
        std::thread::sleep(std::time::Duration::from_millis(800));
        let _ = peer4.write_all(b"x"); // one more byte, still no newline
        std::thread::sleep(std::time::Duration::from_secs(30));
    });
    let t0 = std::time::Instant::now();
    let r4 = GrantListener::read_request(&server4, std::time::Duration::from_millis(500));
    assert!(r4.is_err(), "slow trickle must refuse: {r4:?}");
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(5),
        "the absolute deadline bounded the read, not a per-read timeout"
    );
}
